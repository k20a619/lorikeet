//! Keeps one account in sync. A live connection waits on the inbox for pushed mail, a second
//! one fills in other folders and message text, and a third opens messages on demand.
use crate::db::{Account, Db, Folder, Incoming};
use crate::imap::{self, Conn, Error, Idle, Value};
use crate::net::Start;
use crate::secret::{self, Lookup};
use crate::{compose, keep, mime, net, oauth, smtp, view, Hub};
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Catching up pauses this often to look for changes in the other folders.
const FILL_TIME: Duration = Duration::from_secs(60);
/// Microsoft Graph takes requests up to 4 MB, and the message grows by a third on the way.
const GRAPH_MAX: usize = 2_900_000;
const HEADER_BATCH: usize = 250;

pub enum Trouble {
    Auth(String),
    Wallet,
    Net(String),
}
impl From<Error> for Trouble {
    fn from(e: Error) -> Self {
        match e {
            Error::Auth(m) => Trouble::Auth(m),
            other => Trouble::Net(other.to_string()),
        }
    }
}
impl From<oauth::Fail> for Trouble {
    fn from(e: oauth::Fail) -> Self {
        match e {
            oauth::Fail::Ended(m) => Trouble::Auth(m),
            oauth::Fail::Wallet => Trouble::Wallet,
            oauth::Fail::Net(m) => Trouble::Net(m),
        }
    }
}
impl From<rusqlite::Error> for Trouble {
    fn from(e: rusqlite::Error) -> Self {
        Trouble::Net(format!("local store: {e}"))
    }
}
pub type Res<T> = Result<T, Trouble>;

#[derive(Default)]
struct Signal {
    raised: Mutex<bool>,
    cv: Condvar,
}
impl Signal {
    fn raise(&self) {
        *self.raised.lock().unwrap() = true;
        self.cv.notify_all();
    }
    fn wait(&self, max: Duration) {
        let g = self.raised.lock().unwrap();
        let (mut g, _) = self.cv.wait_timeout_while(g, max, |r| !*r).unwrap();
        *g = false;
    }
}

pub struct Runner {
    pub account: Account,
    pub(crate) hub: Arc<Hub>,
    stop: AtomicBool,
    state: Mutex<(&'static str, String)>,
    retry: Signal,
    work: Signal,
    write: Signal,
    fetcher: Mutex<Option<(Conn, SystemTime)>>,
    check: AtomicBool,
    /// What to keep on this PC was changed.
    rekeep: AtomicBool,
    trimmed: Mutex<Option<Instant>>,
    /// Drafts aren't sent to the server before this.
    pub(crate) drafts_after: Mutex<Instant>,
    /// Drafts that can't be sent there as they are now: (id, last change).
    pub(crate) drafts_left: Mutex<HashSet<(i64, i64)>>,
    /// What separates nested folder names on this server.
    separator: Mutex<String>,
}

fn idle_time() -> Duration {
    let test =
        if cfg!(feature = "testing") { std::env::var("LORIKEET_TEST_IDLE").ok().and_then(|v| v.parse().ok()) } else { None };
    Duration::from_secs(test.unwrap_or(240))
}

/// Connects and signs in once. Also used to check a new account before saving it.
pub fn sign_in(a: &Account, password: &str) -> Result<Conn, Error> {
    let mut c = Conn::connect(&a.host, a.port, if a.starttls { Start::Imap } else { Start::Tls })?;
    if a.kind == "outlook" {
        c.login_token(&a.email, password)?
    } else {
        c.login(a.user(), password)?
    }
    Ok(c)
}

impl Runner {
    pub fn start(account: Account, hub: Arc<Hub>) -> Arc<Runner> {
        let r = Arc::new(Runner {
            account,
            hub,
            stop: AtomicBool::new(false),
            state: Mutex::new(("connecting", String::new())),
            retry: Signal::default(),
            work: Signal::default(),
            write: Signal::default(),
            fetcher: Mutex::new(None),
            check: AtomicBool::new(false),
            rekeep: AtomicBool::new(false),
            trimmed: Mutex::default(),
            drafts_after: Mutex::new(Instant::now()),
            drafts_left: Mutex::default(),
            separator: Mutex::default(),
        });
        let (a, b, c) = (r.clone(), r.clone(), r.clone());
        std::thread::spawn(move || a.live_loop());
        std::thread::spawn(move || b.background_loop());
        std::thread::spawn(move || c.write_loop());
        r
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.retry.raise();
        self.work.raise();
        self.write.raise();
    }
    pub fn retry_now(&self) {
        self.retry.raise();
    }
    /// Looks for changes in every folder without waiting for the server to announce them.
    pub fn check_now(&self) {
        self.check.store(true, Ordering::Relaxed);
        self.retry.raise();
    }
    pub fn keep_changed(&self) {
        self.rekeep.store(true, Ordering::Release);
        self.work.raise();
    }
    /// Something is queued for the server.
    pub fn write_now(&self) {
        self.write.raise();
    }
    /// Has the other folders looked at soon.
    pub fn work_now(&self) {
        self.work.raise();
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    pub fn state_json(&self) -> serde_json::Value {
        let s = self.state.lock().unwrap();
        json!({"id": self.account.id, "email": self.account.email, "name": self.account.name,
            "kind": self.account.kind, "state": s.0, "detail": s.1,
            "servers": {"host": self.account.host, "port": self.account.port, "starttls": self.account.starttls,
                "smtpHost": self.account.smtp_host, "smtpPort": self.account.smtp_port, "smtpStarttls": self.account.smtp_starttls,
                "login": self.account.login},
            "separator": *self.separator.lock().unwrap()})
    }
    fn set_state(&self, state: &'static str, detail: &str) {
        {
            let mut s = self.state.lock().unwrap();
            if s.0 == state && s.1 == detail {
                return;
            }
            *s = (state, detail.to_string());
        }
        eprintln!("account {}: {state} {detail}", self.account.id);
        if !self.stopped() {
            self.hub.send_state();
        }
    }
    pub(crate) fn db(&self) -> &Db {
        &self.hub.db
    }

    pub(crate) fn connect(&self) -> Res<Conn> {
        if self.account.kind == "outlook" {
            let r = sign_in(&self.account, &oauth::token(&self.account.email, oauth::MAIL)?);
            if let Err(Error::Auth(_)) = r {
                oauth::forget(&self.account.email); // the next try gets a new token
            }
            return Ok(r?);
        }
        let password = match secret::get(&self.account.email) {
            Lookup::Found(p) => p,
            Lookup::Missing => return Err(Trouble::Auth("no saved password".into())),
            Lookup::NotReady => return Err(Trouble::Wallet),
        };
        Ok(sign_in(&self.account, &password)?)
    }

    fn live_loop(&self) {
        let mut fails = 0usize;
        let mut rejected = 0usize;
        while !self.stopped() {
            let mut was_live = false;
            let trouble = self.live_session(&mut was_live);
            if self.stopped() {
                return;
            }
            if was_live {
                fails = 0;
                rejected = 0;
            }
            let pause = match trouble {
                Ok(()) => {
                    // Woke from sleep: reconnect straight away.
                    self.set_state("connecting", "");
                    fails = 0;
                    0
                }
                Err(Trouble::Wallet) => {
                    self.set_state("waiting", "Waiting for your wallet to unlock");
                    5
                }
                Err(Trouble::Net(m)) => {
                    eprintln!("account {}: {m}", self.account.id);
                    self.set_state("offline", "Reconnecting");
                    fails += 1;
                    [1, 2, 4, 8, 15, 30][(fails - 1).min(5)]
                }
                Err(Trouble::Auth(m)) => {
                    // One odd rejection is not proof. Ask for a new sign-in only after three in
                    // a row, and keep checking quietly in case the server recovers.
                    eprintln!("account {}: {m}", self.account.id);
                    rejected += 1;
                    if rejected >= 3 {
                        self.set_state("reconnect", "The mail server no longer accepts this sign-in");
                        1800
                    } else {
                        self.set_state("offline", "Reconnecting");
                        if cfg!(feature = "testing") {
                            1
                        } else {
                            [20, 60][rejected - 1]
                        }
                    }
                }
            };
            if pause > 0 {
                self.retry.wait(Duration::from_secs(pause));
            }
        }
    }

    fn live_session(&self, was_live: &mut bool) -> Res<()> {
        self.check.store(false, Ordering::Relaxed);
        let mut c = self.connect()?;
        self.refresh_folders(&mut c)?;
        let mut first = true;
        loop {
            let mut inbox = self
                .db()
                .folders(self.account.id)?
                .into_iter()
                .find(|f| f.role == "inbox")
                .ok_or_else(|| Trouble::Net("the account has no inbox".into()))?;
            let had_mail = inbox.synced;
            if !first {
                // Fast path: ask only for what just arrived, before reconciling the rest.
                let next = self.db().uids(inbox.id)?.into_iter().max().unwrap_or(0) + 1;
                let fresh = self.fetch_headers(&mut c, &inbox, &format!("{next}:*"), next)?;
                self.announce(&mut c, &fresh)?;
            }
            loop {
                let fresh = self.sync_folder(&mut c, &mut inbox)?;
                if had_mail {
                    self.announce(&mut c, &fresh)?;
                }
                if !c.dirty || self.stopped() {
                    break;
                }
            }
            if first {
                self.set_state("live", "");
                *was_live = true;
                first = false;
            }
            self.work.raise();
            if self.db().folders(self.account.id)?.iter().any(|f| f.role == "inbox" && !f.synced) {
                continue; // a refused change asked for a fresh comparison
            }
            if !c.has("IDLE") {
                self.retry.wait(Duration::from_secs(30));
                continue;
            }
            loop {
                if self.stopped() {
                    return Ok(());
                }
                // Renewed often so routers and servers never drop a silent connection.
                match c.idle(idle_time(), || self.stopped() || self.check.load(Ordering::Relaxed))? {
                    Idle::Changed => break,
                    // Renewing can bring up mail the server failed to announce.
                    Idle::Quiet if c.dirty => break,
                    Idle::Quiet => {}
                    // The connection is mid-command, so asking again needs a new one.
                    Idle::Interrupted => return Ok(()),
                }
            }
        }
    }

    fn background_loop(&self) {
        while !self.stopped() {
            self.work.wait(Duration::from_secs(300));
            if self.stopped() {
                return;
            }
            // Clearing needs no connection.
            if let Err(e) = self.tidy() {
                eprintln!("account {}: clearing: {e}", self.account.id);
            }
            if self.state.lock().unwrap().0 != "live" {
                continue;
            }
            // The live loop owns all error reporting; this one just tries again later.
            if let Err(Trouble::Net(m)) = self.background_pass() {
                eprintln!("account {}: background: {m}", self.account.id);
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }

    /// Clears saved text and attachments that no longer belong here.
    fn tidy(&self) -> rusqlite::Result<()> {
        let asked = self.rekeep.swap(false, Ordering::AcqRel);
        let r = keep::rule(self.db(), self.account.id);
        let mut last = self.trimmed.lock().unwrap();
        let due = last.is_none_or(|t| t.elapsed() > Duration::from_secs(86_400));
        if asked || due && (r.ages() || r.files) {
            let n = keep::trim(self.db(), self.account.id, r)?;
            *last = Some(Instant::now());
            if n > 0 {
                eprintln!("account {}: cleared the saved text of {n} messages", self.account.id);
                self.db().shrink()?;
                self.hub.changed();
            }
        }
        Ok(())
    }

    fn background_pass(&self) -> Res<()> {
        let rule = keep::rule(self.db(), self.account.id);
        let mut c = self.connect()?;
        let strays = self.db().strays(self.account.id)?;
        let folders = self.db().folders(self.account.id)?;
        if let Some(inbox) = folders.iter().find(|f| f.role == "inbox") {
            self.fill_bodies(&mut c, inbox, rule.first(300), None)?;
        }
        for f in &folders {
            if self.stopped() {
                return Ok(());
            }
            if f.role != "inbox" {
                self.sync_folder(&mut c, &mut f.clone())?;
            }
        }
        self.drop_finished_drafts(&mut c)?;
        let end = Instant::now() + FILL_TIME;
        for f in folders.iter().filter(|f| keep::counts(f)) {
            self.fill_bodies(&mut c, f, rule, Some(end))?;
        }
        if Instant::now() >= end {
            self.work.raise(); // there's more, after another look at the folders
        }
        if self.db().prune(&strays)? > 0 {
            self.hub.changed();
        }
        let _ = c.run("LOGOUT", |_| {});
        Ok(())
    }

    /// Sends queued changes and mail, in order, as soon as they are due.
    fn write_loop(&self) {
        let mut conn: Option<(Conn, SystemTime)> = None;
        while !self.stopped() {
            self.write.wait(Duration::from_secs(300));
            if self.stopped() {
                return;
            }
            // Idle connections may be dead without knowing it, so old ones are not trusted.
            conn = conn.filter(|(_, t)| t.elapsed().is_ok_and(|d| d < Duration::from_secs(60)));
            if let Err(t) = self.write_ops(&mut conn) {
                conn = None;
                if let Trouble::Net(m) | Trouble::Auth(m) = t {
                    eprintln!("account {}: waiting to apply changes: {m}", self.account.id);
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            self.send_mail(&mut conn);
            self.sync_drafts(&mut conn);
        }
    }

    fn write_ops(&self, slot: &mut Option<(Conn, SystemTime)>) -> Res<()> {
        let ops = self.db().due_ops(self.account.id)?;
        if ops.is_empty() {
            return Ok(());
        }
        let mut c = match slot.take() {
            Some((c, _)) => c,
            None => self.connect()?,
        };
        let mut open = String::new();
        let (mut moved, mut created) = (false, false);
        for op in ops {
            let done = (|| -> Result<bool, Error> {
                if open != op.folder {
                    open.clear();
                    let s = c.select(&op.folder)?;
                    if s.uidvalidity != op.uidvalidity {
                        return Ok(false); // the numbers now mean other messages
                    }
                    open = op.folder.clone();
                }
                match op.kind.as_str() {
                    "flag" => c.store(&op.uids, &op.arg)?,
                    "delete" => c.delete_forever(&op.uids)?,
                    kind => match c.transfer(&op.uids, &op.arg, kind == "copy") {
                        // The server says the folder doesn't exist yet.
                        Err(Error::Refused(m)) if m.to_ascii_uppercase().contains("[TRYCREATE]") => {
                            c.create(&op.arg)?;
                            created = true;
                            c.transfer(&op.uids, &op.arg, kind == "copy")?
                        }
                        r => r?,
                    },
                }
                Ok(true)
            })();
            moved |= op.kind != "flag";
            match done {
                Ok(true) => {
                    // A new folder has to be known before its first message counts as moved.
                    let listed = if std::mem::take(&mut created) { self.refresh_folders(&mut c) } else { Ok(()) };
                    self.db().finish_op(op.id)?;
                    listed?
                }
                Err(Error::Net(m)) => return Err(Trouble::Net(m)),
                Ok(false) | Err(_) => {
                    // The server refused: show its version again instead of pretending.
                    eprintln!("account {}: the server refused a change", self.account.id);
                    self.db().finish_op(op.id)?;
                    self.db().recheck(self.account.id, &op.folder)?;
                    self.retry.raise();
                    self.hub.resync(self.account.id);
                }
            }
        }
        if created {
            self.refresh_folders(&mut c)?;
        }
        *slot = Some((c, SystemTime::now()));
        if moved {
            self.work.raise();
        }
        Ok(())
    }

    fn send_mail(&self, slot: &mut Option<(Conn, SystemTime)>) {
        for (id, d) in self.db().due_mail(self.account.id).unwrap_or_default() {
            // Claimed first, so undo, a second engine or a crash can never cause a double send.
            if !self.db().move_draft(id, &["queued"], "sending", 0, "").unwrap_or(false) {
                continue;
            }
            self.hub.changed();
            let later = |why: &str| {
                eprintln!("account {}: sending later: {why}", self.account.id);
                let _ = self.db().move_draft(id, &["sending"], "queued", view::now() + 15, "Waiting for a connection");
            };
            let failed = |state: &str, why: &str| {
                let _ = self.db().move_draft(id, &["sending"], state, 0, why);
                self.hub.send_failed(&d.subject, why);
            };
            let password = if self.account.kind == "outlook" {
                String::new() // it signs in with tokens instead
            } else {
                match secret::get(&self.account.email) {
                    Lookup::Found(p) => p,
                    Lookup::NotReady => {
                        later("wallet");
                        continue;
                    }
                    Lookup::Missing => {
                        failed("failed", "Sign in to this account again, then send it.");
                        continue;
                    }
                }
            };
            let sender = crate::alias::sender(self.db(), &self.account, &d);
            let ready = match sender.and_then(|s| Ok((compose::build(&d, &s.0, &s.1)?, s.1))) {
                Ok(r) => r,
                Err(e) => {
                    failed("failed", &e);
                    continue;
                }
            };
            let server = smtp::Server {
                host: &self.account.smtp_host,
                port: self.account.smtp_port,
                start: if self.account.smtp_starttls { Start::Smtp } else { Start::Tls },
                user: self.account.user(),
                password: &password,
                token: false,
            };
            let (ready, from) = ready;
            let result = if self.account.kind == "outlook" {
                self.send_outlook(server, &ready, &d.bcc)
            } else {
                smtp::send(&server, &from, &ready.recipients, &ready.raw)
            };
            match result {
                Ok(()) => {
                    if d.remind_days > 0 {
                        let _ = self.db().follow_up(self.account.id, &ready.message_id, &d.subject, d.remind_days);
                    }
                    let _ = self.db().sent(id);
                    let _ = std::fs::remove_dir_all(crate::outbox_dir(id));
                    self.hub.sent(id);
                    // Gmail, Proton and Outlook file sent mail themselves; other servers need a copy.
                    if self.account.kind == "imap" {
                        if let Err(e) = self.keep_sent_copy(slot, &ready.raw) {
                            eprintln!("account {}: no copy in Sent: {e}", self.account.id);
                        }
                    }
                    self.work.raise();
                }
                Err(smtp::Fail::Retry(m)) => later(&m),
                Err(smtp::Fail::Rejected(m)) => failed("failed", &format!("The mail server refused it: {m}")),
                Err(smtp::Fail::Unknown) => {
                    failed("unsure", "The connection dropped while sending. Check Sent before sending it again.")
                }
            }
            self.hub.changed();
        }
    }

    /// Microsoft turns the usual sending route off for many accounts, so its web service comes first.
    /// That service only takes small requests; larger messages have to use the usual route.
    fn send_outlook(&self, server: smtp::Server, ready: &compose::Ready, bcc: &str) -> Result<(), smtp::Fail> {
        use base64::Engine;
        let me = &self.account.email;
        let token = |scope| {
            oauth::token(me, scope).map_err(|e| match e {
                oauth::Fail::Ended(_) => smtp::Fail::Rejected("Sign in to this account again, then send it.".into()),
                oauth::Fail::Wallet => smtp::Fail::Retry("wallet".into()),
                oauth::Fail::Net(m) => smtp::Fail::Retry(m),
            })
        };
        if ready.raw.len() > GRAPH_MAX {
            let access = token(oauth::MAIL)?;
            let server = smtp::Server { start: Start::Smtp, password: &access, token: true, ..server };
            return smtp::send(&server, me, &ready.recipients, &ready.raw).map_err(|e| match e {
                smtp::Fail::Rejected(m) if m.contains("5.7.139") => smtp::Fail::Rejected(
                    "Microsoft only lets this account send up to about 3 MB from other apps. Send a smaller file or a link."
                        .into(),
                ),
                other => other,
            });
        }
        let raw = compose::with_bcc(&ready.raw, bcc).map_err(smtp::Fail::Rejected)?;
        let body = base64::engine::general_purpose::STANDARD.encode(raw);
        let headers = format!("Authorization: Bearer {}\r\nContent-Type: text/plain\r\n", token(oauth::GRAPH)?);
        match net::post(&format!("{}/v1.0/me/sendMail", oauth::graph_base()), &headers, body.as_bytes()) {
            Ok((200..=299, _)) => Ok(()),
            Ok((401, _)) => {
                oauth::forget(me);
                Err(smtp::Fail::Retry("the access token was refused".into()))
            }
            Ok((s @ (429 | 503), _)) => Err(smtp::Fail::Retry(format!("Microsoft is busy ({s})"))),
            Ok((s @ 400..=499, b)) => {
                let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or_default();
                Err(smtp::Fail::Rejected(v["error"]["message"].as_str().map_or(format!("error {s}"), str::to_string)))
            }
            Ok(_) => Err(smtp::Fail::Unknown),
            Err(e) if e.sent => Err(smtp::Fail::Unknown),
            Err(e) => Err(smtp::Fail::Retry(e.why)),
        }
    }

    fn keep_sent_copy(&self, slot: &mut Option<(Conn, SystemTime)>, raw: &[u8]) -> Result<(), String> {
        let sent = self.db().folders(self.account.id).map_err(|e| e.to_string())?.into_iter().find(|f| f.role == "sent");
        let path = sent.ok_or("the account has no Sent folder")?.path;
        let mut c = match slot.take() {
            Some((c, _)) => c,
            None => self.connect().map_err(|_| "no connection".to_string())?,
        };
        c.append(&path, raw, "\\Seen", None).map_err(|e| e.to_string())?;
        *slot = Some((c, SystemTime::now()));
        Ok(())
    }

    fn refresh_folders(&self, c: &mut Conn) -> Res<()> {
        match c.separator() {
            Ok(s) => *self.separator.lock().unwrap() = s,
            Err(Error::Refused(_)) => {} // only needed for renaming
            Err(e) => return Err(e.into()),
        }
        let list: Vec<_> = c
            .folders()?
            .into_iter()
            // Outlook also lists folders that hold no mail.
            .filter(|(path, _)| {
                self.account.kind != "outlook" || !["Calendar", "Contacts", "Journal", "Tasks", "Outbox"].contains(&path.as_str())
            })
            .map(|(path, attrs)| {
                let role = role_of(&path, &attrs);
                let name = match role {
                    "inbox" => "Inbox".into(),
                    "sent" => "Sent".into(),
                    "drafts" => "Drafts".into(),
                    "all" => "All mail".into(),
                    "spam" => "Spam".into(),
                    "trash" => "Trash".into(),
                    "archive" => "Archive".into(),
                    "starred" => "Starred".into(),
                    "important" => "Important".into(),
                    _ => imap::decode_folder(&path),
                };
                (path, name, role.to_string())
            })
            .collect();
        self.db().set_folders(self.account.id, &list)?;
        self.hub.changed();
        Ok(())
    }

    /// Creates, renames or deletes a folder on the server, then shows the result.
    pub fn change_folder(&self, what: &str, folder: Option<i64>, name: &str) -> Result<(), String> {
        let mut c =
            self.connect().map_err(|_| "You're offline. Folders can be changed once you're connected again.".to_string())?;
        let done = self.change_folder_with(&mut c, what, folder, name);
        // Also after a refusal: show what the server really has.
        let _ = self.refresh_folders(&mut c);
        self.work.raise();
        done
    }
    fn change_folder_with(&self, c: &mut Conn, what: &str, folder: Option<i64>, name: &str) -> Result<(), String> {
        let (db, me) = (self.db(), self.account.id);
        let store = |e: rusqlite::Error| e.to_string();
        let said = |e: Error| match e {
            Error::Refused(m) => {
                // "K7 NO [ALREADYEXISTS] Mailbox already exists" -> the readable part
                let m = m.splitn(3, ' ').nth(2).unwrap_or(&m).to_string();
                let m = if m.starts_with('[') { m.split_once("] ").map_or(m.clone(), |x| x.1.to_string()) } else { m };
                format!("The mail server refused: {m}")
            }
            _ => "The connection dropped. Try again.".to_string(),
        };
        let sep = c.separator().map_err(said)?;
        let folders = db.folders(me).map_err(store)?;
        let chosen = match folder {
            Some(id) => Some(folders.iter().find(|f| f.id == id).ok_or("That folder is gone.")?),
            None => None,
        };
        if chosen.is_some_and(|f| !f.role.is_empty()) {
            return Err("The mail service needs this folder, so it can't be changed.".into());
        }
        let name = name.trim();
        let bad = name.is_empty()
            || name.chars().any(|c| c.is_control() || "*%".contains(c))
            || (!sep.is_empty() && name.contains(&sep));
        if what != "delete" && bad {
            return Err(format!("A folder name can't be empty or contain {sep} * or %."));
        }
        match (what, chosen) {
            ("create", parent) => {
                let path = match parent {
                    Some(_) if sep.is_empty() => return Err("This mail service doesn't allow folders inside folders.".into()),
                    Some(p) => format!("{}{sep}{}", p.path, imap::encode_folder(name)),
                    None => format!("{}{}", db.folder_prefix(me).map_err(store)?, imap::encode_folder(name)),
                };
                c.create(&path).map_err(said)
            }
            ("rename", Some(f)) => {
                let above = if sep.is_empty() { "" } else { f.path.rfind(&sep).map_or("", |i| &f.path[..i + sep.len()]) };
                let to = format!("{above}{}", imap::encode_folder(name));
                if to == f.path {
                    return Ok(());
                }
                c.rename(&f.path, &to).map_err(said)?;
                crate::rules::renamed(db, me, &f.path, &to, &sep);
                db.renamed(me, &f.path, &to, &sep).map_err(store)
            }
            ("delete", Some(f)) => {
                if !sep.is_empty() && folders.iter().any(|x| x.path.starts_with(&format!("{}{sep}", f.path))) {
                    return Err("Delete or move the folders inside it first.".into());
                }
                if db.folder_busy(me, f.id, &f.path).map_err(store)? {
                    return Err("Some mail is still being moved. Try again in a few seconds.".into());
                }
                // Gmail folders are labels, and their mail stays in All mail. Elsewhere the mail would go too.
                if self.account.kind != "gmail" && c.select(&f.path).map_err(said)?.exists > 0 {
                    if !c.has("MOVE") && !c.has("UIDPLUS") {
                        return Err("This mail service can't move the mail out first, so empty the folder yourself.".into());
                    }
                    let (trash, missing) =
                        db.trash_path(me).map_err(store)?.ok_or("This account has no Trash for the mail inside.")?;
                    if missing {
                        c.create(&trash).map_err(said)?;
                    }
                    let uids = c.all_uids().map_err(said)?;
                    c.transfer(&uids, &trash, false).map_err(said)?;
                    if c.select(&f.path).map_err(said)?.exists > 0 {
                        return Err("Some mail couldn't be moved to Trash, so the folder was kept.".into());
                    }
                }
                c.examine("INBOX").map_err(said)?; // some servers won't delete the open folder
                c.delete_folder(&f.path).map_err(said)
            }
            _ => Err("Pick a folder first.".into()),
        }
    }

    /// Brings one folder up to date and returns ids of messages never seen before.
    fn sync_folder(&self, c: &mut Conn, f: &mut Folder) -> Res<Vec<i64>> {
        let sel = c.examine(&f.path)?;
        if sel.uidvalidity != f.uidvalidity {
            self.db().clear_folder(f.id)?;
            *f = Folder { uidvalidity: sel.uidvalidity, uidnext: 0, modseq: 0, exists: -1, synced: false, ..f.clone() };
            self.db().save_folder_state(f)?;
        }
        if f.synced && sel.modseq > 0 && sel.modseq == f.modseq && sel.exists == f.exists && sel.uidnext == f.uidnext {
            return Ok(vec![]);
        }
        // Changes still on their way to the server win over what the server says right now.
        let mut pending = self.db().pending(f.id)?;
        let server: HashSet<u32> = if sel.exists == 0 { HashSet::new() } else { c.all_uids()?.into_iter().collect() };
        pending.extend(self.db().pending(f.id)?);
        let local: HashSet<u32> = self.db().uids(f.id)?.into_iter().collect();
        let gone: Vec<u32> = local.difference(&server).copied().collect();
        if !gone.is_empty() {
            self.db().remove_uids(f.id, &gone)?;
            self.hub.changed();
        }
        if local.len() > gone.len() {
            let since = if f.synced && f.modseq > 0 && c.has("CONDSTORE") {
                format!(" (CHANGEDSINCE {})", f.modseq)
            } else {
                String::new()
            };
            let mut flags = Vec::new();
            c.fetch("1:*", &format!("(FLAGS){since}"), |p| {
                let uid = get(&p, "UID").and_then(Value::num).unwrap_or(0) as u32;
                let (seen, flagged) = read_flags(get(&p, "FLAGS"));
                flags.push((uid, seen, flagged));
            })?;
            flags.retain(|x| !pending.contains(&x.0));
            if self.db().set_flags(f.id, &flags)? {
                self.hub.changed();
            }
        }
        // Newest first, so the top of the list is usable straight away.
        let mut missing: Vec<u32> = server.difference(&local).copied().filter(|u| !pending.contains(u)).collect();
        missing.sort_unstable_by(|a, b| b.cmp(a));
        let mut fresh = Vec::new();
        for chunk in missing.chunks(HEADER_BATCH) {
            if self.stopped() {
                return Ok(fresh);
            }
            fresh.extend(self.fetch_headers(c, f, &imap::uid_set(chunk), 0)?);
        }
        f.uidnext = sel.uidnext;
        f.modseq = sel.modseq;
        f.exists = sel.exists;
        f.synced = true;
        self.db().save_folder_state(f)?;
        Ok(fresh)
    }

    fn fetch_headers(&self, c: &mut Conn, f: &Folder, set: &str, min_uid: u32) -> Res<Vec<i64>> {
        let gm = if c.has("X-GM-EXT-1") { "X-GM-MSGID X-GM-THRID " } else { "" };
        let items = format!(
            "(UID FLAGS INTERNALDATE RFC822.SIZE {gm}BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID \
             REFERENCES IN-REPLY-TO REPLY-TO LIST-ID LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST PRECEDENCE)])"
        );
        let pending = self.db().pending(f.id)?;
        let mut batch = Vec::new();
        c.fetch(set, &items, |p| {
            let Some(uid) = get(&p, "UID").and_then(Value::num) else { return };
            // "n:*" always returns the last message, even when it is older than n.
            if (uid as u32) < min_uid || pending.contains(&(uid as u32)) {
                return;
            }
            let Some((_, Value::Str(raw))) = p.iter().find(|(k, _)| k.starts_with("BODY[")) else { return };
            let head = mime::head(raw);
            let (seen, flagged) = read_flags(get(&p, "FLAGS"));
            batch.push(Incoming {
                uid: uid as u32,
                gmid: get(&p, "X-GM-MSGID").and_then(Value::num).map(|n| n as i64),
                thrid: get(&p, "X-GM-THRID").and_then(Value::num).map(|n| n as i64),
                received: get(&p, "INTERNALDATE").and_then(|v| internal_date(&v.text())).unwrap_or(head.date),
                size: get(&p, "RFC822.SIZE").and_then(Value::num).unwrap_or(0) as i64,
                seen,
                flagged,
                head,
            });
        })?;
        if batch.is_empty() {
            return Ok(vec![]);
        }
        let fresh = self.db().insert(self.account.id, f.id, &batch)?;
        self.hub.changed();
        Ok(fresh)
    }

    /// Tells the desktop about new mail, then downloads its text right away.
    fn announce(&self, c: &mut Conn, ids: &[i64]) -> Res<()> {
        if ids.is_empty() {
            return Ok(());
        }
        // Rules, blocked senders and muted conversations come first, so those never make a sound.
        let (ids, changed) = crate::rules::apply(self.db(), ids, true);
        if changed > 0 {
            self.hub.changed();
            self.write_now();
        }
        self.hub.new_mail(self.account.id, &ids);
        let inbox = self.db().folders(self.account.id)?.into_iter().find(|f| f.role == "inbox");
        if let (Some(f), true) = (inbox, ids.len() <= 20) {
            self.fill_bodies(c, &f, keep::rule(self.db(), self.account.id).first(ids.len() as i64), None)?;
        }
        Ok(())
    }

    /// Downloads what the rule keeps. With an end time this is catching up, which has a daily limit.
    fn fill_bodies(&self, c: &mut Conn, f: &Folder, rule: keep::Rule, end: Option<Instant>) -> Res<()> {
        let mut todo = self.db().to_download(self.account.id, f.id, rule)?.into_iter().peekable();
        if todo.peek().is_none() {
            return Ok(());
        }
        if c.selected.as_ref().map(|s| &s.path) != Some(&f.path) {
            c.examine(&f.path)?;
        }
        while todo.peek().is_some() && !self.stopped() && !self.rekeep.load(Ordering::Acquire) {
            if end.is_some_and(|e| {
                Instant::now() >= e || keep::left_today(self.db(), self.account.id, self.account.kind == "gmail") <= 0
            }) {
                break;
            }
            let (mut batch, mut bytes) = (Vec::new(), 0);
            while let Some(m) = todo.next_if(|m| batch.is_empty() || (batch.len() < 50 && bytes + m.size < 4 << 20)) {
                bytes += m.size;
                batch.push(m);
            }
            let uids: Vec<u32> = batch.iter().map(|m| m.uid).collect();
            let mut bodies = Vec::new();
            c.fetch(&imap::uid_set(&uids), "(UID BODY.PEEK[])", |p| {
                let uid = get(&p, "UID").and_then(Value::num).unwrap_or(0) as u32;
                if let (Some(m), Some(Value::Str(raw))) = (batch.iter().find(|m| m.uid == uid), get(&p, "BODY[]")) {
                    let body = mime::body(raw);
                    if rule.files && !body.attachments.is_empty() {
                        if let Err(e) = keep::write(&m.name, raw) {
                            eprintln!("account {}: attachments not saved: {e}", self.account.id);
                            return;
                        }
                    }
                    bodies.push((m.id, body));
                }
            })?;
            keep::spent(self.db(), self.account.id, bytes);
            self.db().save_bodies(&bodies)?;
            self.hub.changed();
        }
        Ok(())
    }

    /// Downloads one whole message for reading or saving a file from it.
    pub fn download(&self, path: &str, uid: u32) -> Result<Vec<u8>, String> {
        let mut slot = self.fetcher.lock().unwrap_or_else(|e| e.into_inner());
        // An old connection may be silently dead, and finding out is slower than reconnecting.
        let recent = |t: &SystemTime| t.elapsed().is_ok_and(|d| d < Duration::from_secs(120));
        let mut conn = slot.take().filter(|(_, t)| recent(t)).map(|(c, _)| c);
        let started = Instant::now();
        loop {
            let reused = conn.is_some();
            let mut c = match conn.take() {
                Some(c) => c,
                None => self.connect().map_err(|t| match t {
                    Trouble::Wallet => "Your wallet is locked.".to_string(),
                    _ => "You're offline, and this message isn't saved on this PC yet.".to_string(),
                })?,
            };
            let mut raw = None;
            let got = (|| -> Result<(), Error> {
                if c.selected.as_ref().map(|s| s.path.as_str()) != Some(path) {
                    c.examine(path)?;
                }
                c.fetch(&uid.to_string(), "(UID BODY.PEEK[])", |mut p| {
                    if let Some(i) = p.iter().position(|(k, _)| k == "BODY[]") {
                        if let Value::Str(b) = p.swap_remove(i).1 {
                            raw = Some(b);
                        }
                    }
                })
            })();
            match (got, raw) {
                (Ok(()), Some(b)) => {
                    *slot = Some((c, SystemTime::now()));
                    return Ok(b);
                }
                (Ok(()), None) => {
                    *slot = Some((c, SystemTime::now()));
                    return Err("This message is no longer on the server.".into());
                }
                (Err(_), _) if reused && started.elapsed() < Duration::from_secs(60) => continue,
                (Err(_), _) => return Err("The message couldn't be downloaded. Try again in a moment.".into()),
            }
        }
    }
}

fn get<'a>(p: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    p.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn read_flags(v: Option<&Value>) -> (bool, bool) {
    let has = |f: &str| v.is_some_and(|v| v.list().iter().any(|x| x.text().eq_ignore_ascii_case(f)));
    (has("\\Seen"), has("\\Flagged"))
}

fn internal_date(s: &str) -> Option<i64> {
    let s = format!(" {}\r\n", s.trim().replacen('-', " ", 2));
    let d = mail_parser::HeaderForm::Date.parse(s.as_bytes());
    let t = d.value().as_datetime().map(|d| d.to_timestamp());
    t
}

fn role_of(path: &str, attrs: &[String]) -> &'static str {
    if path.eq_ignore_ascii_case("INBOX") {
        return "inbox";
    }
    for (attr, role) in [
        ("\\sent", "sent"),
        ("\\drafts", "drafts"),
        ("\\all", "all"),
        ("\\junk", "spam"),
        ("\\trash", "trash"),
        ("\\flagged", "starred"),
        ("\\important", "important"),
        ("\\archive", "archive"),
    ] {
        if attrs.iter().any(|a| a == attr) {
            return role;
        }
    }
    if path.eq_ignore_ascii_case("Archive") {
        return "archive";
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_and_roles() {
        assert_eq!(internal_date("25-Dec-2026 10:00:00 +1100"), Some(1798153200));
        assert_eq!(internal_date(" 5-Jan-2026 00:00:00 -0800"), Some(1767600000));
        assert_eq!(role_of("[Gmail]/All Mail", &["\\all".into()]), "all");
        assert_eq!(role_of("inbox", &[]), "inbox");
    }
}
