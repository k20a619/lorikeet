//! Lorikeet's background engine. The window talks to it over a private local socket with one
//! JSON object per line: requests carry an `id`, and pushed updates carry an `event`.
mod account;
mod ai;
mod compose;
mod db;
mod imap;
mod keep;
mod mime;
mod net;
mod oauth;
mod secret;
mod smtp;
mod view;

use account::Runner;
use compose::Draft;
use db::Db;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LORIKEET_DATA_DIR") {
        return d.into();
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("HOME is set")).join(".local/share"));
    base.join("lorikeet")
}

/// Attachments of one draft, copied here so the originals can move or change.
pub fn outbox_dir(id: i64) -> PathBuf {
    data_dir().join("outbox").join(id.to_string())
}

fn socket_path() -> PathBuf {
    match std::env::var_os("LORIKEET_SOCKET") {
        Some(p) => p.into(),
        None => PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR is set")).join("lorikeet.sock"),
    }
}

type Client = Arc<Mutex<UnixStream>>;

pub struct Hub {
    pub db: Db,
    clients: Mutex<Vec<Client>>,
    runners: Mutex<BTreeMap<i64, Arc<Runner>>>,
    change_pending: AtomicBool,
    /// The attempt number of the last sign-in someone cancelled.
    cancelled: AtomicI64,
}

impl Hub {
    fn broadcast(&self, v: &Value) {
        let line = format!("{v}\n");
        let list = self.clients.lock().unwrap().clone();
        let dead: Vec<Client> = list.into_iter().filter(|c| c.lock().unwrap().write_all(line.as_bytes()).is_err()).collect();
        if !dead.is_empty() {
            self.clients.lock().unwrap().retain(|c| !dead.iter().any(|d| Arc::ptr_eq(c, d)));
        }
    }
    fn state(&self) -> Value {
        let mut list: Vec<Value> = self.runners.lock().unwrap().values().map(|r| r.state_json()).collect();
        // New accounts go last until someone moves them.
        let order = self.db.setting("accountOrder");
        list.sort_by_key(|a| order.as_array().and_then(|o| o.iter().position(|id| *id == a["id"])).unwrap_or(usize::MAX));
        json!({"event": "state", "accounts": list, "version": env!("CARGO_PKG_VERSION")})
    }
    pub fn send_state(&self) {
        self.broadcast(&self.state());
    }
    /// The store changed. Bursts are merged so a big sync doesn't flood the window.
    pub fn changed(self: &Arc<Self>) {
        if !self.change_pending.swap(true, Ordering::AcqRel) {
            let hub = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(60));
                hub.change_pending.store(false, Ordering::Release);
                hub.broadcast(&json!({"event": "changed"}));
            });
        }
    }
    pub fn new_mail(self: &Arc<Self>, account: i64, ids: &[i64]) {
        let rows: Vec<Value> = self.db.rows(ids).unwrap_or_default().into_iter().filter(|r| r["seen"] == false).collect();
        if rows.is_empty() {
            return;
        }
        self.broadcast(&json!({"event": "new", "account": account, "messages": rows}));
        let (rows, preview) = worth_a_notification(&self.db, account, rows);
        if rows.is_empty() {
            return;
        }
        if !preview {
            let title = if rows.len() == 1 { "New message".into() } else { format!("{} new messages", rows.len()) };
            self.notify(title, String::new(), rows[0]["id"].as_i64().filter(|_| rows.len() == 1), None);
        } else if rows.len() > 4 {
            self.notify(format!("{} new messages", rows.len()), String::new(), None, None);
        } else {
            for r in rows {
                let name = r["fromName"].as_str().filter(|s| !s.is_empty());
                let from = name.or(r["fromAddr"].as_str()).unwrap_or("New mail").to_string();
                let subject = r["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)");
                self.notify(from, subject.to_string(), r["id"].as_i64(), r["conv"].as_i64());
            }
        }
    }
    /// Asks the live connection to compare the inbox again after a refused change.
    pub fn resync(self: &Arc<Self>, account: i64) {
        if let Some(r) = self.runners.lock().unwrap().get(&account) {
            r.retry_now();
        }
        self.changed();
    }
    pub fn sent(self: &Arc<Self>, id: i64) {
        self.broadcast(&json!({"event": "sent", "draft": id}));
    }
    pub fn send_failed(self: &Arc<Self>, subject: &str, why: &str) {
        self.broadcast(&json!({"event": "send_failed", "subject": subject, "error": why}));
        self.notify(format!("Not sent: {subject}"), why.to_string(), None, None);
    }
    fn act(self: &Arc<Self>, action: &str, convs: &[i64], view: i64, dest: Option<i64>) -> Result<i64, String> {
        let hold = self.db.setting("undoSeconds").as_i64().unwrap_or(8).clamp(0, 60);
        let batch = self.db.act(action, convs, view, dest, view::now() + hold)?;
        self.wake_writers();
        self.changed();
        Ok(batch)
    }
    fn wake_writers(&self) {
        for id in self.db.accounts_with_work().unwrap_or_default() {
            if let Some(r) = self.runners.lock().unwrap().get(&id) {
                r.write_now();
            }
        }
    }
    /// Once a second: due actions and mail, snoozed conversations and unanswered messages.
    fn clock(self: Arc<Self>) {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            self.wake_writers();
            for id in self.db.purge_drafts().unwrap_or_default() {
                let _ = std::fs::remove_dir_all(outbox_dir(id));
            }
            for m in self.db.wake().unwrap_or_default() {
                let subject = m["subject"].as_str().unwrap_or_default().to_string();
                self.notify("Back in your inbox".into(), subject, m["id"].as_i64(), m["conv"].as_i64());
                self.changed();
            }
            for (subject, open) in self.db.unanswered().unwrap_or_default() {
                self.broadcast(&json!({"event": "no_reply", "subject": subject, "id": open}));
                self.notify("No reply yet".into(), subject, open, None);
            }
        }
    }
    fn notify(self: &Arc<Self>, title: String, text: String, id: Option<i64>, conv: Option<i64>) {
        if std::env::var_os("LORIKEET_NO_NOTIFY").is_some() {
            return;
        }
        let hub = self.clone();
        std::thread::spawn(move || {
            // Notification bodies accept markup, so mail content has to be escaped.
            let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            let mut n = notify_rust::Notification::new();
            if conv.is_some() {
                n.action("archive", "Archive").action("read", "Mark read");
            }
            let shown = n
                .appname("Lorikeet")
                .icon("lorikeet")
                .hint(notify_rust::Hint::DesktopEntry("lorikeet".into()))
                .hint(notify_rust::Hint::Category("email.arrived".into()))
                .summary(&title)
                .body(&text)
                .action("default", "Open")
                .show();
            if let Ok(h) = shown {
                h.wait_for_action(|a| match (a, conv) {
                    ("default", _) => hub.open_window(id),
                    ("archive" | "read", Some(c)) => {
                        let _ = hub.act(a, &[c], view::INBOX, None);
                    }
                    _ => {}
                });
            }
        });
    }
    fn open_window(&self, id: Option<i64>) {
        if !self.clients.lock().unwrap().is_empty() {
            self.broadcast(&json!({"event": "open", "id": id}));
            return;
        }
        let Some(exe) = std::env::current_exe().ok().map(|p| p.with_file_name("lorikeet")) else { return };
        // Started outside this service, so restarting the engine never closes the window.
        let mut cmd = std::process::Command::new("systemd-run");
        cmd.args(["--user", "--quiet", "--collect"]).arg(exe);
        if let Some(id) = id {
            cmd.args(["--message", &id.to_string()]);
        }
        if let Ok(mut child) = cmd.spawn() {
            let _ = child.wait();
        }
    }

    fn start(self: &Arc<Self>, a: db::Account) {
        let id = a.id;
        let r = Runner::start(a, self.clone());
        if let Some(old) = self.runners.lock().unwrap().insert(id, r) {
            old.stop();
        }
        self.send_state();
    }

    fn message(&self, id: i64) -> Result<Value, String> {
        let gone = || "This message is no longer here.".to_string();
        let m = self.db.message(id).map_err(|e| e.to_string())?.ok_or_else(gone)?;
        if m["ready"] == true {
            return Ok(m);
        }
        let raw = self.raw(id)?;
        self.db.save_bodies(&[(id, mime::body(&raw))]).map_err(|e| e.to_string())?;
        self.db.message(id).map_err(|e| e.to_string())?.ok_or_else(gone)
    }
    fn runner(&self, q: &Value) -> Result<Arc<Runner>, String> {
        self.runners.lock().unwrap().get(&q["account"].as_i64().unwrap_or(-1)).cloned().ok_or("No such account.".into())
    }
    fn raw(&self, id: i64) -> Result<Vec<u8>, String> {
        if let Some(raw) = self.db.file_name(id).map_err(|e| e.to_string())?.and_then(|n| keep::read(&n)) {
            return Ok(raw);
        }
        let (account, path, uid) =
            self.db.locate(id).map_err(|e| e.to_string())?.ok_or("This message is no longer on the server.")?;
        let r = self.runners.lock().unwrap().get(&account).cloned();
        r.ok_or("That account was removed.")?.download(&path, uid)
    }
    fn save_file(&self, id: i64, index: usize) -> Result<Value, String> {
        let raw = self.raw(id)?;
        let (name, data) = mime::attachment(&raw, index).ok_or("That file isn't in the message.")?;
        let dir = std::env::var_os("LORIKEET_DOWNLOADS").map(PathBuf::from).or_else(|| {
            let out = std::process::Command::new("xdg-user-dir").arg("DOWNLOAD").output().ok()?;
            Some(PathBuf::from(String::from_utf8(out.stdout).ok()?.trim()))
        });
        let dir = dir.filter(|d| d.is_dir()).ok_or("Your Downloads folder wasn't found.")?;
        let name = mime::safe_name(&name);
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
            _ => (name.clone(), String::new()),
        };
        for n in 0..1000 {
            let file = if n == 0 { name.clone() } else { format!("{stem} ({n}){ext}") };
            let path = dir.join(file);
            // create_new never overwrites a file or follows a planted link.
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    f.write_all(&data).map_err(|e| e.to_string())?;
                    return Ok(json!({"path": path}));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("Too many files with that name.".into())
    }

    /// Fails when the person cancelled this sign-in while it was being checked.
    fn still_wanted(&self, q: &Value) -> Result<(), String> {
        let n = q["attempt"].as_i64().unwrap_or(0);
        if n > 0 && self.cancelled.load(Ordering::SeqCst) == n {
            Err("The sign-in was cancelled.".into())
        } else {
            Ok(())
        }
    }

    fn add_account(self: &Arc<Self>, q: &Value) -> Result<Value, String> {
        let text = |k: &str| q[k].as_str().unwrap_or_default().trim().to_string();
        let kind = if text("kind").is_empty() { "gmail".to_string() } else { text("kind") };
        if kind == "outlook" {
            return self.add_outlook(q, &text("email").to_lowercase(), &text("name"));
        }
        let email = text("email").to_lowercase();
        let mut password = text("password");
        if kind == "gmail" {
            // Google shows app passwords in groups of four; the spaces are not part of them.
            password.retain(|c| !c.is_whitespace());
        }
        if !email.contains('@') || email.contains(char::is_whitespace) || password.is_empty() {
            return Err("Enter your email address and password.".into());
        }
        let port = |k: &str, d: u16| q[k].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(d);
        let flag = |k: &str| q[k].as_bool().unwrap_or(false);
        let server = |host: &str, imap, smtp_host: &str, smtp, tls: (bool, bool), login: String| db::Account {
            id: 0,
            email: email.clone(),
            name: text("name"),
            kind: kind.clone(),
            host: host.into(),
            port: imap,
            smtp_host: smtp_host.into(),
            smtp_port: smtp,
            starttls: tls.0,
            smtp_starttls: tls.1,
            login,
        };
        let mut a = match kind.as_str() {
            "gmail" => server("imap.gmail.com", 993, "smtp.gmail.com", 465, (false, false), String::new()),
            "proton" => server("127.0.0.1", port("port", 1143), "127.0.0.1", port("smtpPort", 1025), (true, true), String::new()),
            "imap" if !text("host").is_empty() && !text("smtpHost").is_empty() => {
                let tls = (flag("starttls"), flag("smtpStarttls"));
                let ports = (port("port", if tls.0 { 143 } else { 993 }), port("smtpPort", if tls.1 { 587 } else { 465 }));
                server(&text("host"), ports.0, &text("smtpHost"), ports.1, tls, text("login"))
            }
            _ => return Err("Enter the incoming and outgoing mail servers.".into()),
        };
        account::sign_in(&a, &password).map_err(|e| match (e, kind.as_str()) {
            (imap::Error::Auth(_), "gmail") => {
                "Google didn't accept that. Use an app password, not your normal Google password.".to_string()
            }
            (imap::Error::Auth(_), "proton") => {
                "Bridge didn't accept that. Use the password shown in Proton Mail Bridge, not your Proton password.".to_string()
            }
            (imap::Error::Auth(_), _) => "The mail server didn't accept that email address and password.".to_string(),
            (_, "proton") => "Couldn't reach Proton Mail Bridge. Check that it's running.".to_string(),
            (_, "gmail") => "Couldn't reach Google's mail server. Check your connection and try again.".to_string(),
            _ => format!("Couldn't reach {} on port {}. Check the incoming server and your connection.", a.host, a.port),
        })?;
        // The other providers' sending servers are known to go with their incoming ones.
        if kind == "imap" {
            // Most providers take mail on 465 or 587, so the second is tried when no port was given.
            let guess = q["smtpPort"].is_null() && !a.smtp_starttls;
            check_outgoing(&a, &password)
                .or_else(|e| match e {
                    smtp::Fail::Retry(_) if guess => {
                        let other = db::Account { smtp_port: 587, smtp_starttls: true, ..a.clone() };
                        check_outgoing(&other, &password).map(|_| a = other).map_err(|_| e)
                    }
                    e => Err(e),
                })
                .map_err(|e| match e {
                    smtp::Fail::Rejected(m) => format!("Incoming mail works, but the outgoing server refused the sign-in: {m}"),
                    _ => format!(
                        "Incoming mail works, but {} didn't answer on port {}. Check the outgoing server.",
                        a.smtp_host, a.smtp_port
                    ),
                })?;
        }
        self.still_wanted(q)?;
        secret::set(&email, &password).map_err(|e| format!("Your wallet couldn't save the password ({e})."))?;
        let a = self.db.add_account(&a).map_err(|e| e.to_string())?;
        let id = a.id;
        self.start(a);
        Ok(json!({"account": id}))
    }

    /// The second half of "Sign in with Microsoft": waits for the browser, then checks the mailbox.
    fn add_outlook(self: &Arc<Self>, q: &Value, expected: &str, name: &str) -> Result<Value, String> {
        let s = oauth::finish()?;
        if !expected.is_empty() && expected != s.email {
            return Err(format!("You signed in as {}, but this account is {expected}. Try again with that address.", s.email));
        }
        let (host, port) = match std::env::var("LORIKEET_TEST_OUTLOOK_IMAP") {
            Ok(p) if cfg!(feature = "testing") => ("127.0.0.1", p.parse().unwrap_or(0)),
            _ => ("outlook.office365.com", 993),
        };
        let a = db::Account {
            id: 0,
            email: s.email.clone(),
            name: name.into(),
            kind: "outlook".into(),
            host: host.into(),
            port,
            smtp_host: "smtp.office365.com".into(),
            smtp_port: 587,
            starttls: false,
            smtp_starttls: true,
            login: String::new(),
        };
        account::sign_in(&a, &s.access).map_err(|e| match e {
            imap::Error::Auth(_) => {
                "You're signed in, but the mailbox didn't open. In Outlook on the web, go to Settings > Mail > \
                Forwarding and IMAP, let devices and apps use IMAP, then try again."
                    .to_string()
            }
            _ => "Couldn't reach Outlook's mail server. Check your connection and try again.".to_string(),
        })?;
        self.still_wanted(q)?;
        secret::set(&s.email, &s.secret).map_err(|e| format!("Your wallet couldn't save the sign-in ({e})."))?;
        oauth::forget(&s.email);
        let a = self.db.add_account(&a).map_err(|e| e.to_string())?;
        let id = a.id;
        self.start(a);
        Ok(json!({"account": id}))
    }

    fn save_draft(&self, q: &Value) -> Result<i64, String> {
        let mut d: Draft = serde_json::from_value(q["draft"].clone()).map_err(|e| e.to_string())?;
        let id = self.db.save_draft(q["draftId"].as_i64(), &d)?;
        let kept = compose::keep_files(&d.files, &outbox_dir(id))?;
        if kept != d.files {
            d.files = kept;
            self.db.save_draft(Some(id), &d)?;
        }
        // Only pictures kept with this draft can be sent inside it.
        let home = outbox_dir(id);
        if compose::pictures(&d.html).iter().any(|(_, p)| !p.starts_with(&home) || p.components().any(|c| c.as_os_str() == ".."))
        {
            return Err("A picture in the message can't be used. Remove it and add it again.".into());
        }
        Ok(id)
    }

    /// Checks everything that can be checked now, then queues the message.
    fn send(self: &Arc<Self>, q: &Value) -> Result<Value, String> {
        let id = self.save_draft(q)?;
        let (d, ..) = self.db.draft(id).map_err(|e| e.to_string())?.ok_or("That draft is gone.")?;
        let account = self.db.accounts().map_err(|e| e.to_string())?.into_iter().find(|a| a.id == d.account);
        let account = account.ok_or("Pick an account to send from.")?;
        compose::build(&d, &account.name, &account.email)?;
        let hold = self.db.setting("undoSeconds").as_i64().unwrap_or(8).clamp(0, 60);
        let due = q["sendAt"].as_i64().filter(|t| *t > view::now()).unwrap_or(view::now() + hold);
        self.db.move_draft(id, &["draft"], "queued", due, "").map_err(|e| e.to_string())?;
        self.changed();
        Ok(json!({"draftId": id, "due": due}))
    }

    /// A ready-to-edit reply or forward.
    fn reply(&self, id: i64, mode: &str) -> Result<Value, String> {
        let m = self.message(id)?;
        let (mid, refs, reply_to, _) =
            self.db.envelope(id).map_err(|e| e.to_string())?.ok_or("This message is no longer here.")?;
        let t = |k: &str| m[k].as_str().unwrap_or_default();
        let me: Vec<String> = self.db.accounts().map_err(|e| e.to_string())?.into_iter().map(|a| a.email).collect();
        let mine = |a: &str| me.iter().any(|x| x.eq_ignore_ascii_case(a));
        let show = |(n, a): &(String, String)| {
            if n.is_empty() {
                a.clone()
            } else {
                format!("\"{}\" <{a}>", n.replace(['"', '\\'], ""))
            }
        };
        let from = (t("fromName").to_string(), t("fromAddr").to_string());
        let who = if from.0.is_empty() { from.1.clone() } else { from.0.clone() };
        let date = q_date(m["date"].as_i64().unwrap_or(0));
        let mut d = Draft { account: m["account"].as_i64().unwrap_or(0), ..Default::default() };
        if mode == "forward" {
            d.subject = compose::prefixed("Fwd:", t("subject"));
            d.quote = format!(
                "---------- Forwarded message ----------\nFrom: {}\nDate: {date}\nSubject: {}\nTo: {}\n\n{}",
                show(&from),
                t("subject"),
                t("to"),
                t("text")
            );
            if m["files"].as_array().is_some_and(|f| !f.is_empty()) {
                let raw = self.raw(id)?;
                let draft = self.db.save_draft(None, &d)?;
                for (n, f) in m["files"].as_array().unwrap().iter().enumerate() {
                    let Some((name, data)) = mime::attachment(&raw, f["index"].as_u64().unwrap_or(0) as usize) else { continue };
                    let dir = outbox_dir(draft).join(n.to_string());
                    let path = dir.join(mime::safe_name(&name));
                    std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, data)).map_err(|e| e.to_string())?;
                    d.files.push(path.to_string_lossy().into_owned());
                }
                self.db.save_draft(Some(draft), &d)?;
                return Ok(json!({"draft": d, "draftId": draft}));
            }
        } else {
            let others = compose::addresses(t("to")).unwrap_or_default();
            if mine(&from.1) {
                // Replying to your own message continues the conversation with the same people.
                d.to = others.iter().filter(|a| mode == "all" || !mine(&a.1)).map(show).collect::<Vec<_>>().join(", ");
            } else {
                let target = if reply_to.is_empty() { from.clone() } else { (String::new(), reply_to) };
                d.to = show(&target);
                if mode == "all" {
                    let cc = others.iter().filter(|a| !mine(&a.1) && !a.1.eq_ignore_ascii_case(&target.1));
                    d.cc = cc.map(show).collect::<Vec<_>>().join(", ");
                }
            }
            d.subject = compose::prefixed("Re:", t("subject"));
            d.quote = format!("On {date}, {who} wrote:\n{}", compose::quote(t("text")));
            d.references = format!("{refs} {mid}").trim().to_string();
            d.in_reply_to = mid;
        }
        Ok(json!({"draft": d}))
    }

    fn unsubscribe(self: &Arc<Self>, id: i64) -> Result<Value, String> {
        let (.., link) = self.db.envelope(id).map_err(|e| e.to_string())?.ok_or("This message is no longer here.")?;
        let links: Vec<&str> = link.split('<').skip(1).filter_map(|p| p.split_once('>')).map(|p| p.0.trim()).collect();
        let web = links.iter().find(|l| l.starts_with("https://"));
        if let (true, Some(u)) = (link.starts_with("post "), web) {
            net::unsubscribe(u)?;
            return Ok(json!({"done": true}));
        }
        if let Some(m) = links.iter().find_map(|l| l.strip_prefix("mailto:")) {
            let (to, query) = m.split_once('?').unwrap_or((m, ""));
            let subject = query.split('&').find_map(|p| p.strip_prefix("subject=")).unwrap_or("unsubscribe");
            let account = self.db.message(id).map_err(|e| e.to_string())?.map_or(0, |m| m["account"].as_i64().unwrap_or(0));
            let d = Draft {
                account,
                to: to.into(),
                subject: subject.replace("%20", " "),
                body: "Please unsubscribe me.".into(),
                ..Default::default()
            };
            self.send(&json!({"draft": d}))?;
            return Ok(json!({"done": true, "mailed": true}));
        }
        match web {
            Some(u) => Ok(json!({"url": u})),
            None => Err("This sender gives no way to unsubscribe. Marking it as spam works too.".into()),
        }
    }

    fn assist(&self, q: &Value) -> Result<Value, String> {
        let rows = self.db.conversation(q["conv"].as_i64().unwrap_or(0), false).map_err(|e| e.to_string())?;
        let mut parts = Vec::new();
        let mut room = 16000usize;
        // Newest first, so a long conversation loses its oldest part.
        for r in rows.iter().rev() {
            let m = self.message(r["id"].as_i64().unwrap_or(0))?;
            let text: String =
                m["text"].as_str().unwrap_or_default().lines().filter(|l| !l.starts_with('>')).collect::<Vec<_>>().join("\n");
            let text: String = text.trim().chars().take(room.min(6000)).collect();
            room = room.saturating_sub(text.len() + 100);
            parts.push(format!(
                "From: {} <{}>\nSubject: {}\n{text}",
                m["fromName"].as_str().unwrap_or(""),
                m["fromAddr"].as_str().unwrap_or(""),
                m["subject"].as_str().unwrap_or("")
            ));
            if room == 0 {
                break;
            }
        }
        parts.reverse();
        let account = rows.last().and_then(|r| r["account"].as_i64());
        let me = self.db.accounts().map_err(|e| e.to_string())?.into_iter().find(|a| Some(a.id) == account);
        let me = me.map(|a| if a.name.is_empty() { a.email } else { a.name }).unwrap_or_default();
        let model = ai::pick(self.db.setting("aiModel").as_str().unwrap_or(""), &ai::models())
            .ok_or("Your local AI (Ollama) isn't running.")?;
        let text = ai::ask(
            &model,
            q["kind"].as_str().unwrap_or("summary"),
            &me,
            &parts.join("\n\n---\n\n"),
            q["hint"].as_str().unwrap_or(""),
        )?;
        Ok(json!({"text": text, "model": model}))
    }

    /// Improves something already written, on this PC.
    fn rewrite(&self, q: &Value) -> Result<Value, String> {
        let model = ai::pick(self.db.setting("aiModel").as_str().unwrap_or(""), &ai::models())
            .ok_or("Your local AI (Ollama) isn't running.")?;
        let text = q["text"].as_str().unwrap_or_default().trim();
        if text.is_empty() {
            return Err("Write something first.".into());
        }
        if text.chars().count() > 12000 {
            return Err("That's too long for the local AI. Select a part of it.".into());
        }
        Ok(json!({"text": ai::rewrite(&model, q["how"].as_str().unwrap_or("fix"), text)?, "model": model}))
    }

    fn remove_account(self: &Arc<Self>, id: i64) -> Result<Value, String> {
        let r = self.runners.lock().unwrap().remove(&id).ok_or("No such account.")?;
        r.stop();
        self.db.remove_account(id).map_err(|e| e.to_string())?;
        keep::forget(&self.db, id);
        secret::delete(&r.account.email).ok();
        oauth::forget(&r.account.email);
        self.send_state();
        self.changed();
        Ok(json!({}))
    }

    fn answer(self: &Arc<Self>, q: &Value) -> Result<Value, String> {
        let e = |e: rusqlite::Error| e.to_string();
        let id = || q["message"].as_i64().ok_or("Missing message.".to_string());
        match q["cmd"].as_str().unwrap_or_default() {
            "state" => Ok(self.state()),
            "folders" => self.db.folders_json().map_err(e),
            "list" => {
                let query = view::Query {
                    folder: q["folder"].as_i64().unwrap_or(view::INBOX),
                    filter: q["filter"].as_str().unwrap_or_default().into(),
                    before: q["beforeDate"].as_i64().zip(q["beforeId"].as_i64()),
                    limit: q["limit"].as_i64().unwrap_or(100).clamp(1, 2000),
                };
                self.db.list(&query).map(Value::Array).map_err(e)
            }
            "conversation" => self.db.conversation(q["conv"].as_i64().unwrap_or(0), false).map(Value::Array).map_err(e),
            "act" => {
                let convs: Vec<i64> = q["convs"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                let folder = q["folder"].as_i64().unwrap_or(view::INBOX);
                let batch = self.act(q["action"].as_str().unwrap_or_default(), &convs, folder, q["dest"].as_i64())?;
                Ok(json!({"batch": batch}))
            }
            "read_all" => {
                let folder = q["folder"].as_i64().unwrap_or(view::INBOX);
                let convs = self.db.unread_in(folder).map_err(e)?;
                self.act("read", &convs, folder, None)?;
                Ok(json!({"count": convs.len()}))
            }
            "empty_folder" => {
                let hold = self.db.setting("undoSeconds").as_i64().unwrap_or(8).clamp(0, 60);
                let batch = self.db.empty(q["folder"].as_i64().unwrap_or(0), view::now() + hold)?;
                self.wake_writers();
                self.changed();
                Ok(json!({"batch": batch}))
            }
            "create_folder" | "rename_folder" | "delete_folder" => {
                let r = self.runners.lock().unwrap().get(&q["account"].as_i64().unwrap_or(0)).cloned();
                let what = q["cmd"].as_str().unwrap_or_default().trim_end_matches("_folder");
                r.ok_or("That account was removed.")?.change_folder(
                    what,
                    q["folder"].as_i64(),
                    q["name"].as_str().unwrap_or_default(),
                )?;
                Ok(json!({}))
            }
            "check" => {
                self.runners.lock().unwrap().values().for_each(|r| r.check_now());
                Ok(json!({}))
            }
            "undo" => {
                let ok = self.db.undo(q["batch"].as_i64().unwrap_or(0)).map_err(e)?;
                self.changed();
                if ok {
                    Ok(json!({}))
                } else {
                    Err("That already reached the server.".into())
                }
            }
            "snooze" => {
                let convs: Vec<i64> = q["convs"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                self.db.snooze(&convs, q["until"].as_i64().unwrap_or(0)).map_err(e)?;
                self.changed();
                Ok(json!({}))
            }
            "counts" => self.db.counts().map_err(e),
            "contacts" => self.db.contacts(q["typed"].as_str().unwrap_or_default(), 8).map(Value::Array).map_err(e),
            "settings" => self.db.settings().map_err(e).map(|mut s| {
                s["microsoftReady"] = json!(!oauth::built_in_app().is_empty());
                s
            }),
            "save_settings" => {
                self.db.save_settings(&q["values"]).map_err(e)?;
                if !q["values"]["accountOrder"].is_null() {
                    self.send_state();
                }
                Ok(json!({}))
            }
            "keep" => {
                let r = self.runner(q)?;
                keep::choose(&self.db, r.account.id, q["keep"].as_str(), q["files"].as_bool())?;
                r.keep_changed();
                Ok(json!({}))
            }
            "storage" => {
                let r = self.runner(q)?;
                keep::storage(&self.db, r.account.id, r.account.kind == "gmail").map_err(e)
            }
            "rename_account" => {
                let mut a = self
                    .db
                    .accounts()
                    .map_err(e)?
                    .into_iter()
                    .find(|a| Some(a.id) == q["account"].as_i64())
                    .ok_or("No such account.")?;
                a.name = q["name"].as_str().unwrap_or_default().trim().to_string();
                let a = self.db.add_account(&a).map_err(e)?;
                self.start(a);
                Ok(json!({}))
            }
            "reply" => self.reply(id()?, q["mode"].as_str().unwrap_or("reply")),
            "draft" => {
                let (d, state, due) =
                    self.db.draft(q["draftId"].as_i64().unwrap_or(0)).map_err(e)?.ok_or("That draft is gone.")?;
                Ok(json!({"draft": d, "state": state, "due": due}))
            }
            "save_draft" => {
                let id = self.save_draft(q)?;
                self.changed();
                let (d, ..) = self.db.draft(id).map_err(e)?.ok_or("That draft is gone.")?;
                Ok(json!({"draftId": id, "files": d.files}))
            }
            "keep_picture" => {
                let (id, path) = (q["draftId"].as_i64().ok_or("No draft.")?, q["path"].as_str().unwrap_or_default().to_string());
                self.db.draft(id).map_err(e)?.ok_or("That draft is gone.")?;
                if !compose::is_picture(&path) {
                    return Err("That isn't a picture Lorikeet can show. Attach it instead.".into());
                }
                Ok(json!({"path": compose::keep_files(&[path], &outbox_dir(id))?[0]}))
            }
            "send" => self.send(q),
            "cancel_send" => {
                let ok = self.db.move_draft(q["draftId"].as_i64().unwrap_or(0), &["queued"], "draft", 0, "").map_err(e)?;
                self.changed();
                if ok {
                    Ok(json!({}))
                } else {
                    Err("Too late, it's already on its way.".into())
                }
            }
            "delete_draft" => {
                let id = q["draftId"].as_i64().unwrap_or(0);
                let hold = self.db.setting("undoSeconds").as_i64().unwrap_or(8).clamp(0, 60);
                if !self.db.delete_draft(id, view::now() + hold).map_err(e)? {
                    return Err("It's already on its way.".into());
                }
                self.changed();
                Ok(json!({}))
            }
            "restore_draft" => {
                let ok = self.db.restore_draft(q["draftId"].as_i64().unwrap_or(0)).map_err(e)?;
                self.changed();
                if ok {
                    Ok(json!({}))
                } else {
                    Err("That draft is already deleted.".into())
                }
            }
            "unsubscribe" => self.unsubscribe(id()?),
            "assist" => self.assist(q),
            "rewrite" => self.rewrite(q),
            "ai_models" => ai::installed().map(|m| json!(m)).ok_or("Ollama isn't running.".into()),
            "search" => self.db.search(q["query"].as_str().unwrap_or_default(), 300).map(Value::Array).map_err(e),
            "message" => self.message(id()?),
            "save" => self.save_file(id()?, q["index"].as_u64().unwrap_or(0) as usize),
            "add_account" => self.add_account(q),
            "microsoft_start" => {
                let client = q["clientId"].as_str().unwrap_or_default().trim().to_lowercase();
                // Empty means Lorikeet's own registration.
                let app = if client.is_empty() { oauth::built_in_app() } else { client.clone() };
                let url = oauth::start(&app, q["email"].as_str().unwrap_or_default().trim())?;
                self.db.save_settings(&json!({"microsoftAppId": client})).map_err(e)?;
                Ok(json!({"url": url}))
            }
            "cancel_sign_in" => {
                self.cancelled.store(q["attempt"].as_i64().unwrap_or(0), Ordering::SeqCst);
                Ok(json!({}))
            }
            "microsoft_cancel" => {
                oauth::cancel();
                Ok(json!({}))
            }
            "remove_account" => self.remove_account(q["account"].as_i64().unwrap_or(-1)),
            "retry" => {
                self.runners.lock().unwrap().values().for_each(|r| r.retry_now());
                Ok(json!({}))
            }
            other => Err(format!("Unknown request: {other}")),
        }
    }
}

/// Signs in to the sending server, so a mistake shows now instead of with the first message.
fn check_outgoing(a: &db::Account, password: &str) -> Result<(), smtp::Fail> {
    let start = if a.smtp_starttls { net::Start::Smtp } else { net::Start::Tls };
    smtp::try_out(&smtp::Server { host: &a.smtp_host, port: a.smtp_port, start, user: a.user(), password, token: false })
}

/// Applies the notification settings: which messages to show, and whether to say what they are.
fn worth_a_notification(db: &Db, account: i64, mut rows: Vec<Value>) -> (Vec<Value>, bool) {
    let set = |k: &str, default: bool| db.setting(k).as_bool().unwrap_or(default);
    let muted = db.setting("mutedAccounts").as_array().is_some_and(|a| a.iter().any(|x| x.as_i64() == Some(account)));
    if muted || !set("notify", true) {
        rows.clear();
    }
    if set("notifyPeopleOnly", false) {
        rows.retain(|r| r["bulk"] == false);
    }
    (rows, set("notifyPreview", true))
}

/// "Friday 25 December 2026 at 10:00" in local time, for the line above a quoted message.
fn q_date(unix: i64) -> String {
    let mut out = [0u8; 80];
    // SAFETY: both structs are plain data owned by this call, and strftime is told the real size.
    let n = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&unix, &mut tm);
        libc::strftime(out.as_mut_ptr().cast(), out.len(), c"%A %-d %B %Y at %H:%M".as_ptr(), &tm)
    };
    String::from_utf8_lossy(&out[..n]).into_owned()
}

fn serve(hub: Arc<Hub>, stream: UnixStream) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Ok(write_half) = stream.try_clone() else { return };
    let client: Client = Arc::new(Mutex::new(write_half));
    hub.clients.lock().unwrap().push(client.clone());
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        match reader.by_ref().take(8 << 20).read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(q) = serde_json::from_str::<Value>(&line) else { continue };
        let slow = matches!(
            q["cmd"].as_str().unwrap_or_default(),
            "message"
                | "save"
                | "add_account"
                | "reply"
                | "save_draft"
                | "keep_picture"
                | "send"
                | "unsubscribe"
                | "assist"
                | "rewrite"
                | "ai_models"
                | "storage"
                | "create_folder"
                | "rename_folder"
                | "delete_folder"
        );
        let (hub, client) = (hub.clone(), client.clone());
        let work = move || {
            let reply = match hub.answer(&q) {
                Ok(v) => json!({"id": q["id"], "ok": v}),
                Err(e) => json!({"id": q["id"], "error": e}),
            };
            let _ = client.lock().unwrap().write_all(format!("{reply}\n").as_bytes());
        };
        // Anything that may touch the network gets its own thread, so lists stay instant.
        if slow {
            std::thread::spawn(work);
        } else {
            work();
        }
    }
    hub.clients.lock().unwrap().retain(|c| !Arc::ptr_eq(c, &client));
}

fn main() {
    #[allow(deprecated)] // ring keeps the build simple; only its key exchange is dated
    let tls = rustls::crypto::ring::default_provider();
    tls.install_default().expect("one TLS provider");
    let dir = data_dir();
    std::fs::create_dir_all(&dir).expect("data folder can be created");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("data folder is ours");
    // Shrinking the store needs a temporary copy, which may not fit where /tmp is kept in memory.
    std::env::set_var("SQLITE_TMPDIR", &dir);
    let sock = socket_path();
    if UnixStream::connect(&sock).is_ok() {
        eprintln!("already running");
        return;
    }
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).expect("socket can be created");
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600)).expect("socket is ours");
    let hub = Arc::new(Hub {
        db: Db::open(&dir.join("mail.db")).expect("mail store opens"),
        clients: Mutex::default(),
        runners: Mutex::default(),
        change_pending: AtomicBool::new(false),
        cancelled: AtomicI64::new(0),
    });
    hub.db.settle_interrupted().expect("outbox loads");
    let drafts = hub.db.draft_ids().expect("outbox loads");
    for d in std::fs::read_dir(dir.join("outbox")).into_iter().flatten().flatten() {
        let id = d.file_name().to_string_lossy().parse::<i64>();
        if id.is_ok_and(|id| !drafts.contains(&id)) {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
    for a in hub.db.accounts().expect("accounts load") {
        hub.start(a);
    }
    let clock = hub.clone();
    std::thread::spawn(move || clock.clock());
    eprintln!("ready, version {}", env!("CARGO_PKG_VERSION"));
    for s in listener.incoming().flatten() {
        let hub = hub.clone();
        std::thread::spawn(move || serve(hub, s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notification_settings() {
        let (d, a, ..) = db::tests::db();
        let count = |v: Value| {
            d.save_settings(&v).unwrap();
            let r = worth_a_notification(&d, a, vec![json!({"bulk": false}), json!({"bulk": true})]);
            (r.0.len(), r.1)
        };
        assert_eq!(count(json!({})), (2, true));
        assert_eq!(count(json!({"notifyPeopleOnly": true, "notifyPreview": false})), (1, false));
        assert_eq!(count(json!({"mutedAccounts": [a + 1]})), (1, false));
        assert_eq!(count(json!({"mutedAccounts": [a]})).0, 0);
        assert_eq!(count(json!({"mutedAccounts": [], "notify": false})).0, 0);
    }
}

/// Checks against the real desktop and the real server. Run with `cargo test -- --ignored`.
#[cfg(all(test, not(feature = "testing")))]
mod live {
    #[test]
    #[ignore = "writes and removes a dummy entry in the desktop wallet"]
    fn wallet_round_trip() {
        let who = "selftest@lorikeet.invalid";
        let read = || match super::secret::get(who) {
            super::secret::Lookup::Found(p) => p,
            super::secret::Lookup::Missing => "missing".into(),
            super::secret::Lookup::NotReady => "not ready".into(),
        };
        assert_eq!(read(), "missing");
        super::secret::set(who, "dummy-value").unwrap();
        let got = read();
        super::secret::delete(who).unwrap();
        assert_eq!(got, "dummy-value");
        assert_eq!(read(), "missing");
    }
    #[test]
    #[ignore = "asks the local AI about an invented email"]
    fn local_ai_summarises() {
        let model = super::ai::pick("", &super::ai::models()).unwrap();
        let mail = "From: Sam <sam@x.org>\nSubject: Friday\nCan you send me the budget by Friday noon? Lunch is moved to 1pm.";
        for kind in ["summary", "reply"] {
            let t = super::ai::ask(&model, kind, "Alex", mail, "").unwrap();
            println!("{kind} from {model}: {t}");
            assert!(!t.contains("<think>"));
        }
        let t = super::ai::rewrite(&model, "fix", "Hi Sam, i will sned the [budjet](link1) by **Friday**.").unwrap();
        println!("fixed: {t}");
        assert!(t.contains("send") && t.contains("[budget](link1)") && t.contains("Friday"), "{t}");
    }
    #[test]
    #[ignore = "opens encrypted connections to Proton Mail Bridge and Gmail's outgoing server without signing in"]
    fn other_servers_answer() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut c = super::imap::Conn::connect("127.0.0.1", 1143, super::net::Start::Imap).unwrap();
        c.run("CAPABILITY", |r| println!("bridge: {}", String::from_utf8_lossy(r).trim())).unwrap();
        super::net::open("127.0.0.1", 1025, super::net::Start::Smtp, false).unwrap();
        super::net::open("smtp.gmail.com", 465, super::net::Start::Tls, false).unwrap();
    }
    #[test]
    #[ignore = "connects to Outlook with a made-up token, which it has to refuse"]
    fn outlook_takes_tokens() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut c = super::imap::Conn::connect("outlook.office365.com", 993, super::net::Start::Tls).unwrap();
        let mut caps = String::new();
        c.run("CAPABILITY", |r| caps += &String::from_utf8_lossy(r)).unwrap();
        println!("{caps}");
        for need in ["AUTH=XOAUTH2", "SASL-IR", "IDLE", "MOVE", "UIDPLUS"] {
            assert!(caps.contains(need), "{need}");
        }
        assert!(matches!(c.login_token("nobody@example.com", "x"), Err(super::imap::Error::Auth(_))));
        super::net::open("smtp.office365.com", 587, super::net::Start::Smtp, false).unwrap();
        let r = super::net::post("https://graph.microsoft.com/v1.0/me/sendMail", "Content-Type: text/plain\r\n", b"eA==");
        assert_eq!(r.ok().map(|r| r.0), Some(401));
    }
    #[test]
    #[ignore = "connects to imap.gmail.com without signing in"]
    fn gmail_offers_what_we_need() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut c = super::imap::Conn::connect("imap.gmail.com", 993, super::net::Start::Tls).unwrap();
        let mut caps = String::new();
        c.run("CAPABILITY", |r| caps += &String::from_utf8_lossy(r)).unwrap();
        println!("{caps}");
        assert!(caps.contains(" IDLE") && caps.contains("X-GM-EXT-1"));
    }
}
