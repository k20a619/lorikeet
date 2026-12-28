//! Keeps unfinished messages in the server's Drafts folder too, so they can be finished on another
//! device. This PC's copy stays the main one; the server's is replaced as a whole when it is old.
use crate::account::{Res, Runner, Trouble};
use crate::imap::{Conn, Error};
use crate::view::{now, Saved};
use crate::{alias, compose, mime, outbox_dir, Hub};
use serde_json::{json, Value};
use std::time::{Duration, Instant, SystemTime};

/// Whether this draft should go to the server now. While someone is typing it waits for a pause, and
/// for the window to close when there are files, so nothing big is sent again and again.
fn is_due(d: &Saved, open: bool, gmail: bool) -> bool {
    let x = &d.draft;
    let empty = [&x.to, &x.cc, &x.bcc, &x.subject, &x.body].iter().all(|s| s.trim().is_empty()) && x.files.is_empty();
    let wait = match (open, x.files.is_empty() && !x.html.contains("<img")) {
        (false, _) => 8,
        (true, true) if !gmail => 30,
        (true, true) => 120,
        (true, false) => 600,
    };
    !empty && d.synced != d.text && d.updated + wait <= now()
}

impl Runner {
    fn wants_drafts(&self) -> bool {
        self.db().setting("syncDrafts").as_bool().unwrap_or(true)
    }
    fn due_drafts(&self) -> rusqlite::Result<Vec<Saved>> {
        if !self.wants_drafts() {
            return Ok(vec![]);
        }
        let gmail = self.account.kind == "gmail";
        let all = self.db().drafts_of(self.account.id)?;
        Ok(all
            .into_iter()
            .filter(|d| {
                is_due(d, self.hub.is_open(d.id), gmail) && !self.drafts_left.lock().unwrap().contains(&(d.id, d.updated))
            })
            .collect())
    }
    /// Asked now and then by the clock.
    pub fn has_drafts_to_sync(&self) -> bool {
        Instant::now() >= *self.drafts_after.lock().unwrap()
            && (self.due_drafts().is_ok_and(|d| !d.is_empty())
                || self.db().stale_drafts(self.account.id).is_ok_and(|s| !s.is_empty()))
    }
    fn rest(&self, secs: u64) {
        *self.drafts_after.lock().unwrap() = Instant::now() + Duration::from_secs(secs);
    }

    pub fn sync_drafts(&self, slot: &mut Option<(Conn, SystemTime)>) {
        if !self.has_drafts_to_sync() {
            return;
        }
        match self.sync_drafts_now(slot) {
            Ok(()) => {}
            Err(t) => {
                *slot = None;
                self.rest(60);
                if let Trouble::Net(m) | Trouble::Auth(m) = t {
                    eprintln!("account {}: drafts wait: {m}", self.account.id);
                }
            }
        }
    }
    fn sync_drafts_now(&self, slot: &mut Option<(Conn, SystemTime)>) -> Res<()> {
        let (db, me) = (self.db(), self.account.id);
        let folders = db.folders(me)?;
        let path = |role: &str| folders.iter().find(|f| f.role == role).map(|f| f.path.clone());
        let Some(home) = path("drafts") else {
            self.rest(3600); // this mail service has nowhere to put them
            return Ok(());
        };
        let mut c = match slot.take() {
            Some((c, _)) => c,
            None => self.connect()?,
        };
        if !c.has("UIDPLUS") {
            self.rest(86_400); // an old copy could never be removed again
            return Ok(());
        }
        for d in self.due_drafts()? {
            // An address taken off since still has to leave the draft readable elsewhere.
            let (name, addr) = alias::sender(db, &self.account, &d.draft)
                .unwrap_or_else(|_| (self.account.name.clone(), self.account.email.clone()));
            let made = compose::new_id(&addr).and_then(|id| Ok((compose::unfinished(&d.draft, &name, &addr, &id)?, id)));
            let (raw, id) = match made {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("account {me}: a draft stays on this PC: {e}");
                    // Until it is changed. The others mustn't wait for it.
                    self.drafts_left.lock().unwrap().insert((d.id, d.updated));
                    continue;
                }
            };
            // Written down first, so a copy that arrives just before a crash is still cleaned up.
            db.stale_draft(me, &id, false)?;
            c.append(&home, &raw, "\\Draft \\Seen", None)?;
            c.select(&home)?;
            if c.with_id(&id)?.is_empty() {
                // It changes Message-IDs, so its copies couldn't be told apart.
                eprintln!("account {me}: this mail service can't keep drafts in step");
                self.rest(86_400);
                break;
            }
            db.draft_uploaded(d.id, me, &id, &d.text)?;
        }
        let trash = if self.account.kind == "gmail" { path("trash") } else { None };
        for id in db.stale_drafts(me)? {
            c.select(&home)?;
            let uids = c.with_id(&id)?;
            if !uids.is_empty() {
                match &trash {
                    // Deleting from a Gmail folder only takes the label off, so it has to go through Trash.
                    Some(t) => {
                        c.transfer(&uids, t, false)?;
                        c.select(t)?;
                        let uids = c.with_id(&id)?;
                        c.delete_forever(&uids)?;
                    }
                    None => c.delete_forever(&uids)?,
                }
            }
            db.stale_draft(me, &id, true)?;
        }
        *slot = Some((c, SystemTime::now()));
        self.work_now();
        self.hub.changed();
        Ok(())
    }

    /// Drops drafts whose copy was sent, changed or deleted on another device. Called after the Drafts
    /// folder was synced, so a newer version is already listed there.
    pub fn drop_finished_drafts(&self, c: &mut Conn) -> Res<()> {
        let (db, me) = (self.db(), self.account.id);
        let Some(home) = db.folders(me)?.into_iter().find(|f| f.role == "drafts").map(|f| f.path) else { return Ok(()) };
        for d in db.drafts_of(me)? {
            let quiet = d.updated + 60 < now() && !self.hub.is_open(d.id);
            if d.remote.is_empty() || d.synced != d.text || !quiet || db.in_drafts(me, &d.remote)? {
                continue;
            }
            c.examine(&home)?;
            if c.with_id(&d.remote)?.is_empty() && !self.hub.is_open(d.id) {
                eprintln!("account {me}: a draft was finished on another device");
                db.drop_draft(d.id, false)?;
                let _ = std::fs::remove_dir_all(outbox_dir(d.id));
                self.hub.changed();
            }
        }
        Ok(())
    }

    /// Adds messages to a folder on the server: (raw, date).
    pub fn add_mail(&self, folder: i64, mails: &[(Vec<u8>, i64)]) -> Result<(), String> {
        let f = self.db().folders(self.account.id).map_err(|e| e.to_string())?.into_iter().find(|f| f.id == folder);
        let f = f.ok_or("Pick a folder first.")?;
        let mut c = self.connect().map_err(|_| "You're offline. Try again once you're connected.".to_string())?;
        for (n, (raw, date)) in mails.iter().enumerate() {
            c.append(&f.path, raw, "\\Seen", Some(*date).filter(|d| *d > 0)).map_err(|e| {
                let why = match e {
                    Error::Refused(m) => format!("The mail server refused it: {m}"),
                    _ => "The connection dropped.".into(),
                };
                if n > 0 {
                    format!("{why} {n} were imported.")
                } else {
                    why
                }
            })?;
        }
        self.work_now();
        self.retry_now();
        if f.role == "inbox" {
            self.check_now();
        }
        Ok(())
    }
}

impl Hub {
    pub fn is_open(&self, draft: i64) -> bool {
        self.open_drafts.lock().unwrap().contains(&draft)
    }

    /// Opens a message from the Drafts folder for writing. Returns the draft on this PC.
    pub fn edit_draft(&self, id: i64) -> Result<Value, String> {
        let e = |e: rusqlite::Error| e.to_string();
        let m = self.db.message(id).map_err(e)?.ok_or("This draft is no longer here.")?;
        let (remote, ..) = self.db.envelope(id).map_err(e)?.ok_or("This draft is no longer here.")?;
        let account =
            self.db.accounts().map_err(e)?.into_iter().find(|a| Some(a.id) == m["account"].as_i64()).ok_or("No such account.")?;
        if let Some(d) = self.db.draft_with(account.id, &remote).map_err(e)? {
            return Ok(json!({"draftId": d}));
        }
        let raw = self.raw(id)?;
        let (mut d, parts) = alias::reopen(&self.db, &account, &raw);
        let draft = self.db.save_draft(None, &d).map_err(|e| e.to_string())?;
        let keep = |slot: String, name: &str, data: &[u8]| {
            let dir = outbox_dir(draft).join(slot);
            let path = dir.join(mime::safe_name(name));
            std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, data)).map_err(|e| e.to_string())?;
            Ok::<_, String>(path.to_string_lossy().into_owned())
        };
        for (n, (name, data)) in parts.files.iter().enumerate() {
            d.files.push(keep(n.to_string(), name, data)?);
        }
        for (n, (cid, name, data)) in parts.pictures.iter().enumerate() {
            let path = keep(format!("p{n}"), name, data)?;
            let url = format!("file://{}", path.split('/').map(crate::oauth::encode).collect::<Vec<_>>().join("/"));
            d.html = d.html.replace(&format!("cid:{cid}"), &url);
        }
        self.db.save_draft(Some(draft), &d)?;
        // It is the same as the server's until something is changed.
        if !remote.is_empty() {
            if let Some(s) = self.db.drafts_of(account.id).map_err(e)?.into_iter().find(|s| s.id == draft) {
                self.db.draft_uploaded(draft, account.id, &remote, &s.text).map_err(e)?;
            }
        }
        Ok(json!({"draftId": draft}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::Draft;
    #[test]
    fn drafts_wait_for_a_pause() {
        let d = |ago: i64, files: &[&str], body: &str| Saved {
            id: 1,
            draft: Draft { body: body.into(), files: files.iter().map(|f| f.to_string()).collect(), ..Default::default() },
            text: "new".into(),
            updated: now() - ago,
            remote: String::new(),
            synced: String::new(),
        };
        assert!(is_due(&d(10, &[], "x"), false, false) && !is_due(&d(2, &[], "x"), false, false));
        assert!(is_due(&d(40, &[], "x"), true, false) && !is_due(&d(40, &[], "x"), true, true));
        assert!(!is_due(&d(300, &["a"], "x"), true, false) && is_due(&d(10, &["a"], ""), false, false));
        assert!(!is_due(&d(900, &[], " \n"), false, false), "nothing in it");
        assert!(!is_due(&Saved { synced: "new".into(), ..d(900, &[], "x") }, false, false));
    }
}
