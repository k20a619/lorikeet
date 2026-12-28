//! Local mail store. One writer and one reader connection, so syncing never blocks the window.
use crate::keep::{self, Rule};
use crate::mime::{Body, Head};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::{json, Value as Json};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

pub type Result<T> = rusqlite::Result<T>;

pub struct Db {
    write: Mutex<Connection>,
    read: Mutex<Connection>,
    /// For adding up sizes, which can take seconds and mustn't hold up reading.
    sizes: Mutex<Connection>,
}

#[derive(Clone, Debug)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub name: String,
    /// "gmail", "proton" or "imap".
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// The incoming connection starts plain and is then encrypted.
    pub starttls: bool,
    pub smtp_starttls: bool,
    /// What the servers know this account as. Empty when it's the email address.
    pub login: String,
}
impl Account {
    pub fn user(&self) -> &str {
        if self.login.is_empty() {
            &self.email
        } else {
            &self.login
        }
    }
}

#[derive(Clone, Debug)]
pub struct Folder {
    pub id: i64,
    pub path: String,
    pub role: String,
    pub uidvalidity: i64,
    pub uidnext: i64,
    pub modseq: i64,
    pub exists: i64,
    pub synced: bool,
}

pub struct Incoming {
    pub uid: u32,
    pub gmid: Option<i64>,
    pub thrid: Option<i64>,
    pub received: i64,
    pub size: i64,
    pub seen: bool,
    pub flagged: bool,
    pub head: Head,
}

/// A message to download, and the name its file gets if it's saved whole.
pub struct Wanted {
    pub id: i64,
    pub uid: u32,
    pub size: i64,
    pub name: String,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS accounts(
  id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, host TEXT NOT NULL, port INTEGER NOT NULL,
  name TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL DEFAULT 'gmail',
  smtp_host TEXT NOT NULL DEFAULT 'smtp.gmail.com', smtp_port INTEGER NOT NULL DEFAULT 465,
  starttls INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS folders(
  id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  path TEXT NOT NULL, name TEXT NOT NULL, role TEXT NOT NULL,
  uidvalidity INTEGER NOT NULL DEFAULT 0, uidnext INTEGER NOT NULL DEFAULT 0,
  modseq INTEGER NOT NULL DEFAULT 0, exists_count INTEGER NOT NULL DEFAULT -1,
  synced INTEGER NOT NULL DEFAULT 0, UNIQUE(account_id, path));
CREATE TABLE IF NOT EXISTS messages(
  id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  gmid INTEGER, conv INTEGER NOT NULL DEFAULT 0, message_id TEXT NOT NULL, refs TEXT NOT NULL,
  subject TEXT NOT NULL, from_name TEXT NOT NULL, from_addr TEXT NOT NULL, reply_to TEXT NOT NULL,
  recipients TEXT NOT NULL, date INTEGER NOT NULL, size INTEGER NOT NULL, seen INTEGER NOT NULL,
  flagged INTEGER NOT NULL, bulk INTEGER NOT NULL, unsubscribe TEXT NOT NULL,
  snippet TEXT NOT NULL DEFAULT '', has_files INTEGER NOT NULL DEFAULT 0,
  has_body INTEGER NOT NULL DEFAULT 0, UNIQUE(account_id, gmid));
CREATE INDEX IF NOT EXISTS messages_unseen ON messages(id) WHERE seen = 0;
CREATE INDEX IF NOT EXISTS messages_conv ON messages(conv, date);
CREATE INDEX IF NOT EXISTS messages_mid ON messages(account_id, message_id);
CREATE INDEX IF NOT EXISTS messages_date ON messages(date DESC);
CREATE TABLE IF NOT EXISTS thread_ids(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, ref TEXT NOT NULL,
  conv INTEGER NOT NULL, PRIMARY KEY(account_id, ref)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS thread_ids_conv ON thread_ids(conv);
CREATE TABLE IF NOT EXISTS placements(
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE, uid INTEGER NOT NULL,
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE, date INTEGER NOT NULL,
  PRIMARY KEY(folder_id, uid)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS placements_date ON placements(folder_id, date DESC, message_id DESC);
CREATE INDEX IF NOT EXISTS placements_message ON placements(message_id);
CREATE TABLE IF NOT EXISTS bodies(
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  text TEXT NOT NULL, html TEXT NOT NULL, files TEXT NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(
  subject, sender, recipients, body, content='', contentless_delete=1,
  tokenize='unicode61 remove_diacritics 2', prefix='2 3');
CREATE TRIGGER IF NOT EXISTS messages_gone AFTER DELETE ON messages
  BEGIN DELETE FROM search WHERE rowid = old.id; END;
CREATE TABLE IF NOT EXISTS ops(
  id INTEGER PRIMARY KEY AUTOINCREMENT, batch INTEGER NOT NULL,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE, uidvalidity INTEGER NOT NULL,
  kind TEXT NOT NULL, arg TEXT NOT NULL, due INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS op_items(
  op_id INTEGER NOT NULL REFERENCES ops(id) ON DELETE CASCADE, folder_id INTEGER NOT NULL,
  uid INTEGER NOT NULL, message_id INTEGER NOT NULL, date INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS op_items_op ON op_items(op_id);
CREATE INDEX IF NOT EXISTS op_items_folder ON op_items(folder_id);
CREATE TABLE IF NOT EXISTS snoozed(conv INTEGER PRIMARY KEY, until INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS pinned(conv INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS muted(conv INTEGER PRIMARY KEY);
CREATE TRIGGER IF NOT EXISTS conv_gone AFTER DELETE ON messages
  WHEN NOT EXISTS (SELECT 1 FROM messages WHERE conv = old.conv)
  BEGIN DELETE FROM pinned WHERE conv = old.conv; DELETE FROM muted WHERE conv = old.conv; END;
CREATE TABLE IF NOT EXISTS stale_drafts(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, message_id TEXT NOT NULL,
  PRIMARY KEY(account_id, message_id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS outbox(
  id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  state TEXT NOT NULL, due INTEGER NOT NULL DEFAULT 0, updated INTEGER NOT NULL, draft TEXT NOT NULL,
  error TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS followups(
  id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  message_id TEXT NOT NULL, subject TEXT NOT NULL, sent INTEGER NOT NULL, due INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS contacts(
  addr TEXT PRIMARY KEY, name TEXT NOT NULL, sent INTEGER NOT NULL DEFAULT 0, got INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
PRAGMA user_version = 2;";

/// Version 1 held only a copy of mail from the server, so that part is simply downloaded again.
const UPGRADE_1: &str = "
DROP TRIGGER IF EXISTS messages_gone; DROP TABLE IF EXISTS search; DROP TABLE IF EXISTS bodies;
DROP TABLE IF EXISTS placements; DROP TABLE IF EXISTS messages; DROP TABLE IF EXISTS folders;
ALTER TABLE accounts ADD COLUMN name TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN kind TEXT NOT NULL DEFAULT 'gmail';
ALTER TABLE accounts ADD COLUMN smtp_host TEXT NOT NULL DEFAULT 'smtp.gmail.com';
ALTER TABLE accounts ADD COLUMN smtp_port INTEGER NOT NULL DEFAULT 465;
ALTER TABLE accounts ADD COLUMN starttls INTEGER NOT NULL DEFAULT 0;";

pub(crate) const ROW: &str = "m.id, m.subject, m.from_name, m.from_addr, m.recipients, m.date, m.seen, \
m.flagged, m.snippet, m.has_files, m.account_id, m.conv, m.bulk, m.unsubscribe <> '', \
EXISTS(SELECT 1 FROM pinned WHERE conv = m.conv), EXISTS(SELECT 1 FROM muted WHERE conv = m.conv)";
/// How many columns that is, for what is read after them.
pub(crate) const ROW_LEN: usize = 16;

pub(crate) fn row_json(r: &Row) -> Result<Json> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "subject": r.get::<_, String>(1)?,
        "fromName": r.get::<_, String>(2)?, "fromAddr": r.get::<_, String>(3)?,
        "to": r.get::<_, String>(4)?, "date": r.get::<_, i64>(5)?,
        "seen": r.get::<_, bool>(6)?, "flagged": r.get::<_, bool>(7)?,
        "snippet": r.get::<_, String>(8)?, "hasFiles": r.get::<_, bool>(9)?,
        "account": r.get::<_, i64>(10)?, "conv": r.get::<_, i64>(11)?,
        "bulk": r.get::<_, bool>(12)?, "canUnsubscribe": r.get::<_, bool>(13)?,
        "pinned": r.get::<_, bool>(14)?, "muted": r.get::<_, bool>(15)?,
    }))
}

fn open(path: &Path) -> Result<Connection> {
    let c = Connection::open(path)?;
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    c.execute_batch(
        "PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;
         PRAGMA cache_size=-32000; PRAGMA mmap_size=268435456; PRAGMA temp_store=MEMORY;",
    )?;
    c.set_prepared_statement_cache_capacity(64);
    Ok(c)
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let w = open(path)?;
        let version: i64 = w.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 1 {
            w.execute_batch("PRAGMA foreign_keys=OFF")?;
            w.execute_batch(&format!("BEGIN; {UPGRADE_1} COMMIT;"))?;
            w.execute_batch("PRAGMA foreign_keys=ON")?;
        }
        w.execute_batch(SCHEMA)?;
        // Added in 0.9.0. Before that, one switch covered both directions.
        let has: bool =
            w.query_row("SELECT COUNT(*) FROM pragma_table_info('accounts') WHERE name = 'login'", [], |r| r.get(0))?;
        if !has {
            w.execute_batch(
                "BEGIN; ALTER TABLE accounts ADD COLUMN smtp_starttls INTEGER;
                 ALTER TABLE accounts ADD COLUMN login TEXT NOT NULL DEFAULT ''; COMMIT;",
            )?;
        }
        // Added in 0.12.0: the draft's copy on the server, what was in it, and who the mail service says sent a message.
        for (table, column) in [("outbox", "remote"), ("outbox", "synced"), ("bodies", "auth")] {
            let has: bool =
                w.query_row("SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2", [table, column], |r| r.get(0))?;
            if !has {
                w.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT NOT NULL DEFAULT ''"))?;
            }
        }
        Ok(Db { write: Mutex::new(w), read: Mutex::new(open(path)?), sizes: Mutex::new(open(path)?) })
    }
    pub(crate) fn w(&self) -> MutexGuard<'_, Connection> {
        self.write.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn r(&self) -> MutexGuard<'_, Connection> {
        self.read.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT id, email, name, kind, host, port, smtp_host, smtp_port, starttls, COALESCE(smtp_starttls, starttls), login
             FROM accounts ORDER BY id",
        )?;
        let v = s.query_map([], |r| {
            Ok(Account {
                id: r.get(0)?,
                email: r.get(1)?,
                name: r.get(2)?,
                kind: r.get(3)?,
                host: r.get(4)?,
                port: r.get(5)?,
                smtp_host: r.get(6)?,
                smtp_port: r.get(7)?,
                starttls: r.get(8)?,
                smtp_starttls: r.get(9)?,
                login: r.get(10)?,
            })
        })?;
        v.collect()
    }
    /// Saves an account; its id is filled in by the store.
    pub fn add_account(&self, a: &Account) -> Result<Account> {
        self.w().execute(
            "INSERT INTO accounts(email, name, kind, host, port, smtp_host, smtp_port, starttls, smtp_starttls, login)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(email) DO UPDATE SET name = iif(?2 = '', name, ?2), kind = ?3, host = ?4, port = ?5,
               smtp_host = ?6, smtp_port = ?7, starttls = ?8, smtp_starttls = ?9, login = ?10",
            params![a.email, a.name, a.kind, a.host, a.port, a.smtp_host, a.smtp_port, a.starttls, a.smtp_starttls, a.login],
        )?;
        Ok(self.accounts()?.into_iter().find(|x| x.email == a.email).expect("account just saved"))
    }
    pub fn remove_account(&self, id: i64) -> Result<()> {
        self.w().execute("DELETE FROM accounts WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Makes the local folder list match the server's.
    pub fn set_folders(&self, account: i64, list: &[(String, String, String)]) -> Result<()> {
        let mut c = self.w();
        let t = c.transaction()?;
        for (path, name, role) in list {
            t.execute(
                "INSERT INTO folders(account_id, path, name, role) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(account_id, path) DO UPDATE SET name = ?3, role = ?4",
                params![account, path, name, role],
            )?;
        }
        let old: Vec<(i64, String)> = t
            .prepare("SELECT id, path FROM folders WHERE account_id = ?1")?
            .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_>>()?;
        for (id, path) in old {
            if !list.iter().any(|f| f.0 == path) {
                t.execute("DELETE FROM folders WHERE id = ?1", [id])?;
            }
        }
        t.commit()
    }
    pub fn folders(&self, account: i64) -> Result<Vec<Folder>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT id, path, role, uidvalidity, uidnext, modseq, exists_count, synced
             FROM folders WHERE account_id = ?1
             ORDER BY CASE role WHEN 'inbox' THEN 0 WHEN 'sent' THEN 1 WHEN 'drafts' THEN 2
               WHEN 'all' THEN 3 WHEN 'spam' THEN 8 WHEN 'trash' THEN 9 ELSE 5 END, path",
        )?;
        let v = s.query_map([account], |r| {
            Ok(Folder {
                id: r.get(0)?,
                path: r.get(1)?,
                role: r.get(2)?,
                uidvalidity: r.get(3)?,
                uidnext: r.get(4)?,
                modseq: r.get(5)?,
                exists: r.get(6)?,
                synced: r.get(7)?,
            })
        })?;
        v.collect()
    }
    pub fn folders_json(&self) -> Result<Json> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT f.id, f.account_id, f.name, f.role, COALESCE(u.n, 0), f.path
             FROM folders f LEFT JOIN (
               SELECT p.folder_id, COUNT(*) AS n FROM messages m
               JOIN placements p ON p.message_id = m.id WHERE m.seen = 0 GROUP BY p.folder_id
             ) u ON u.folder_id = f.id ORDER BY f.account_id,
               CASE f.role WHEN 'inbox' THEN 0 WHEN 'starred' THEN 1 WHEN 'important' THEN 2
               WHEN 'sent' THEN 3 WHEN 'drafts' THEN 4 WHEN 'archive' THEN 5 WHEN 'all' THEN 6
               WHEN 'spam' THEN 7 WHEN 'trash' THEN 8 ELSE 10 END, f.name COLLATE NOCASE",
        )?;
        let v: Vec<Json> = s
            .query_map([], |r| {
                Ok(json!({"id": r.get::<_, i64>(0)?, "account": r.get::<_, i64>(1)?,
                    "name": r.get::<_, String>(2)?, "role": r.get::<_, String>(3)?,
                    "unread": r.get::<_, i64>(4)?, "path": r.get::<_, String>(5)?}))
            })?
            .collect::<Result<_>>()?;
        Ok(Json::Array(v))
    }
    pub fn save_folder_state(&self, f: &Folder) -> Result<()> {
        self.w().execute(
            "UPDATE folders SET uidvalidity=?2, uidnext=?3, modseq=?4, exists_count=?5, synced=?6
             WHERE id=?1",
            params![f.id, f.uidvalidity, f.uidnext, f.modseq, f.exists, f.synced],
        )?;
        Ok(())
    }
    pub fn clear_folder(&self, folder: i64) -> Result<()> {
        self.w().execute("DELETE FROM placements WHERE folder_id = ?1", [folder])?;
        Ok(())
    }
    pub fn uids(&self, folder: i64) -> Result<Vec<u32>> {
        let c = self.r();
        let mut s = c.prepare_cached("SELECT uid FROM placements WHERE folder_id = ?1")?;
        let v = s.query_map([folder], |r| r.get(0))?;
        v.collect()
    }
    pub fn remove_uids(&self, folder: i64, uids: &[u32]) -> Result<()> {
        let mut c = self.w();
        let t = c.transaction()?;
        {
            let mut s = t.prepare("DELETE FROM placements WHERE folder_id = ?1 AND uid = ?2")?;
            for u in uids {
                s.execute(params![folder, u])?;
            }
        }
        t.commit()
    }

    /// Stores a batch and returns the ids that were not known before.
    pub fn insert(&self, account: i64, folder: i64, batch: &[Incoming]) -> Result<Vec<i64>> {
        let mut c = self.w();
        let t = c.transaction()?;
        let mut fresh = Vec::new();
        let role: String = t.query_row("SELECT role FROM folders WHERE id = ?1", [folder], |r| r.get(0))?;
        for m in batch {
            let mut known: Option<i64> = match m.gmid {
                Some(g) => t
                    .prepare_cached("SELECT id FROM messages WHERE account_id = ?1 AND gmid = ?2")?
                    .query_row(params![account, g], |r| r.get(0))
                    .optional()?,
                None => t
                    .prepare_cached("SELECT message_id FROM placements WHERE folder_id=?1 AND uid=?2")?
                    .query_row(params![folder, m.uid], |r| r.get(0))
                    .optional()?,
            };
            // Servers without Gmail's ids show the same message in several folders. Size and sender
            // must match too, so a forged Message-ID can't hide another message.
            if known.is_none() && m.gmid.is_none() && !m.head.message_id.is_empty() {
                known = t
                    .prepare_cached(
                        "SELECT id FROM messages WHERE account_id = ?1 AND message_id = ?2 AND size = ?3
                         AND from_addr = ?4 AND subject = ?5 LIMIT 1",
                    )?
                    .query_row(params![account, m.head.message_id, m.size, m.head.from_addr, m.head.subject], |r| r.get(0))
                    .optional()?;
            }
            let id = match known {
                Some(id) => {
                    t.prepare_cached("UPDATE messages SET seen = ?2, flagged = ?3 WHERE id = ?1")?
                        .execute(params![id, m.seen, m.flagged])?;
                    id
                }
                None => {
                    let h = &m.head;
                    t.prepare_cached(
                        "INSERT INTO messages(account_id, gmid, message_id, refs, subject, from_name, from_addr,
                         reply_to, recipients, date, size, seen, flagged, bulk, unsubscribe)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                    )?
                    .execute(params![
                        account,
                        m.gmid,
                        h.message_id,
                        h.refs.join(" "),
                        h.subject,
                        h.from_name,
                        h.from_addr,
                        h.reply_to,
                        h.to,
                        m.received,
                        m.size,
                        m.seen,
                        m.flagged,
                        h.bulk,
                        h.unsubscribe
                    ])?;
                    let id = t.last_insert_rowid();
                    let conv = conversation(&t, account, id, m)?;
                    t.prepare_cached("UPDATE messages SET conv = ?2 WHERE id = ?1")?.execute(params![id, conv])?;
                    if role == "inbox" {
                        // A new answer brings a snoozed conversation back at once.
                        t.prepare_cached("DELETE FROM snoozed WHERE conv = ?1")?.execute([conv])?;
                    }
                    if role == "sent" {
                        for (name, addr) in crate::compose::addresses(&h.to).unwrap_or_default() {
                            meet(&t, &name, &addr, 1, 0)?;
                        }
                    } else if !h.bulk && !matches!(role.as_str(), "spam" | "trash" | "drafts") {
                        meet(&t, &h.from_name, &h.from_addr, 0, 1)?;
                    }
                    t.prepare_cached(
                        "INSERT INTO search(rowid, subject, sender, recipients, body)
                         VALUES(?1, ?2, ?3, ?4, '')",
                    )?
                    .execute(params![
                        id,
                        m.head.subject,
                        format!("{} {}", m.head.from_name, m.head.from_addr),
                        m.head.to
                    ])?;
                    fresh.push(id);
                    id
                }
            };
            t.prepare_cached(
                "INSERT OR REPLACE INTO placements(folder_id, uid, message_id, date)
                 VALUES(?1, ?2, ?3, ?4)",
            )?
            .execute(params![folder, m.uid, id, m.received])?;
        }
        t.commit()?;
        Ok(fresh)
    }

    /// Applies flag changes and reports whether anything really changed.
    pub fn set_flags(&self, folder: i64, flags: &[(u32, bool, bool)]) -> Result<bool> {
        let mut c = self.w();
        let t = c.transaction()?;
        let mut changed = 0;
        {
            let mut s = t.prepare(
                "UPDATE messages SET seen = ?3, flagged = ?4 WHERE id =
                 (SELECT message_id FROM placements WHERE folder_id = ?1 AND uid = ?2)
                 AND (seen <> ?3 OR flagged <> ?4)",
            )?;
            for (uid, seen, flagged) in flags {
                changed += s.execute(params![folder, uid, seen, flagged])?;
            }
        }
        t.commit()?;
        Ok(changed > 0)
    }

    /// Messages that are in no folder and have no change waiting. A message that was just moved is here too,
    /// until its new folder is synced.
    pub fn strays(&self, account: i64) -> Result<Vec<i64>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT id FROM messages WHERE account_id = ?1 AND id NOT IN (SELECT message_id FROM placements)
             AND id NOT IN (SELECT message_id FROM op_items)",
        )?;
        let v = s.query_map([account], |r| r.get(0))?;
        v.collect()
    }
    /// Drops the given messages unless they have turned up in a folder since. `strays` has to come from before
    /// a sync of every folder, or messages on their way to another folder would be lost.
    pub fn prune(&self, strays: &[i64]) -> Result<usize> {
        let mut c = self.w();
        let t = c.transaction()?;
        let mut dropped = 0;
        {
            let mut s = t.prepare(
                "DELETE FROM messages WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM placements WHERE message_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM op_items WHERE message_id = ?1)",
            )?;
            for id in strays {
                dropped += s.execute([id])?;
            }
        }
        t.commit()?;
        Ok(dropped)
    }

    /// Messages in a folder that the rule keeps but that aren't all here yet, newest first.
    pub fn to_download(&self, account: i64, folder: i64, r: Rule) -> Result<Vec<Wanted>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT id, uid, size, has_body, date FROM (
               SELECT m.id, p.uid, m.size, m.has_body, m.has_files, m.date FROM placements p
               JOIN messages m ON m.id = p.message_id
               WHERE p.folder_id = ?1 AND p.date >= ?3 ORDER BY p.date DESC LIMIT ?4)
             WHERE (has_body = 0 OR (?5 AND has_files = 1)) AND size <= ?2",
        )?;
        let v = s.query_map(params![folder, r.max_size, r.since, r.newest, r.files], |x| {
            let (id, size) = (x.get(0)?, x.get(2)?);
            Ok((x.get::<_, bool>(3)?, Wanted { id, uid: x.get(1)?, size, name: keep::file_name(account, id, x.get(4)?, size) }))
        })?;
        let v: Vec<_> = v.collect::<Result<_>>()?;
        Ok(v.into_iter().filter(|(has_body, w)| !has_body || !keep::has(&w.name)).map(|(_, w)| w).collect())
    }
    pub fn in_range(&self, folder: i64, r: Rule) -> Result<Vec<i64>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT message_id FROM placements WHERE folder_id = ?1 AND date >= ?2 ORDER BY date DESC LIMIT ?3",
        )?;
        let v = s.query_map(params![folder, r.since, r.newest], |x| x.get(0))?;
        v.collect()
    }
    pub fn with_body(&self, account: i64) -> Result<Vec<i64>> {
        let c = self.r();
        let mut s = c.prepare_cached("SELECT id FROM messages WHERE account_id = ?1 AND has_body = 1")?;
        let v = s.query_map([account], |x| x.get(0))?;
        v.collect()
    }
    pub fn file_names(&self, account: i64) -> Result<Vec<(i64, String)>> {
        let c = self.r();
        let mut s = c.prepare_cached("SELECT id, date, size FROM messages WHERE account_id = ?1 AND has_files = 1")?;
        let v = s.query_map([account], |x| {
            let id = x.get(0)?;
            Ok((id, keep::file_name(account, id, x.get(1)?, x.get(2)?)))
        })?;
        v.collect()
    }
    pub fn file_name(&self, id: i64) -> Result<Option<String>> {
        self.r()
            .query_row("SELECT account_id, date, size FROM messages WHERE id = ?1", [id], |x| {
                Ok(keep::file_name(x.get(0)?, id, x.get(1)?, x.get(2)?))
            })
            .optional()
    }
    /// Messages, how many have their text here, and how much room that takes.
    pub fn text_size(&self, account: i64) -> Result<(i64, i64, i64)> {
        self.sizes.lock().unwrap_or_else(|e| e.into_inner()).query_row(
            "SELECT COUNT(*), COUNT(b.message_id), COALESCE(SUM(octet_length(b.text) + octet_length(b.html)), 0)
             FROM messages m LEFT JOIN bodies b ON b.message_id = m.id WHERE m.account_id = ?1",
            [account],
            |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)),
        )
    }
    /// Forgets the text of these messages. They stay listed, and search still finds who and what.
    pub fn drop_bodies(&self, ids: &[i64]) -> Result<()> {
        let mut c = self.w();
        let t = c.transaction()?;
        for id in ids {
            t.prepare_cached("DELETE FROM bodies WHERE message_id = ?1")?.execute([id])?;
            t.prepare_cached("UPDATE messages SET has_body = 0 WHERE id = ?1")?.execute([id])?;
            t.prepare_cached("DELETE FROM search WHERE rowid = ?1")?.execute([id])?;
            t.prepare_cached(
                "INSERT INTO search(rowid, subject, sender, recipients, body)
                 SELECT id, subject, from_name || ' ' || from_addr, recipients, '' FROM messages WHERE id = ?1",
            )?
            .execute([id])?;
        }
        t.commit()
    }
    /// Gives freed room back to the disk. Older stores need one complete rewrite before that works.
    pub fn shrink(&self) -> Result<()> {
        let number = |c: &Connection, q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0));
        if number(&self.w(), "PRAGMA auto_vacuum")? != 2 {
            let c = self.w();
            c.execute_batch("PRAGMA temp_store=FILE; PRAGMA auto_vacuum=INCREMENTAL; VACUUM; PRAGMA temp_store=MEMORY;")?;
        } else {
            while number(&self.w(), "PRAGMA freelist_count")? > 0 {
                let c = self.w();
                let mut s = c.prepare("PRAGMA incremental_vacuum(2000)")?;
                let mut rows = s.query([])?;
                while rows.next()?.is_some() {}
            }
        }
        self.w().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
    }
    pub fn save_bodies(&self, list: &[(i64, Body)]) -> Result<()> {
        let mut c = self.w();
        let t = c.transaction()?;
        for (id, b) in list {
            let head: Option<(String, String, String)> = t
                .prepare_cached("SELECT subject, from_name || ' ' || from_addr, recipients FROM messages WHERE id = ?1")?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?;
            let Some((subject, sender, to)) = head else { continue };
            let files = serde_json::to_string(&b.attachments).unwrap_or_else(|_| "[]".into());
            t.prepare_cached("INSERT OR REPLACE INTO bodies(message_id, text, html, files, auth) VALUES(?1,?2,?3,?4,?5)")?
                .execute(params![id, b.text, b.html, files, b.auth])?;
            t.prepare_cached("UPDATE messages SET has_body = 1, snippet = ?2, has_files = ?3 WHERE id = ?1")?
                .execute(params![id, b.snippet, !b.attachments.is_empty()])?;
            t.prepare_cached("DELETE FROM search WHERE rowid = ?1")?.execute([id])?;
            t.prepare_cached("INSERT INTO search(rowid, subject, sender, recipients, body) VALUES(?1,?2,?3,?4,?5)")?
                .execute(params![id, subject, sender, to, b.text])?;
        }
        t.commit()
    }

    pub fn rows(&self, ids: &[i64]) -> Result<Vec<Json>> {
        let c = self.r();
        let marks = vec!["?"; ids.len()].join(",");
        let mut s = c.prepare(&format!("SELECT {ROW} FROM messages m WHERE m.id IN ({marks}) ORDER BY m.date"))?;
        let v = s.query_map(params_from_iter(ids), row_json)?;
        v.collect()
    }

    /// Full message for the reading pane. `ready` is false until its text has been downloaded.
    pub fn message(&self, id: i64) -> Result<Option<Json>> {
        let c = self.r();
        let head =
            c.prepare_cached(&format!("SELECT {ROW} FROM messages m WHERE m.id = ?1"))?.query_row([id], row_json).optional()?;
        let Some(mut m) = head else { return Ok(None) };
        let body: Option<(String, String, String, String)> = c
            .prepare_cached("SELECT text, html, files, auth FROM bodies WHERE message_id = ?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?;
        m["ready"] = json!(body.is_some());
        if let Some((text, html, files, auth)) = body {
            m["auth"] = json!(auth);
            m["text"] = json!(text);
            m["html"] = json!(html);
            m["files"] = serde_json::from_str(&files).unwrap_or(json!([]));
        }
        Ok(Some(m))
    }
    /// Where to download a message from: (account, folder path, uid).
    pub fn locate(&self, id: i64) -> Result<Option<(i64, String, u32)>> {
        self.r()
            .query_row(
                "SELECT f.account_id, f.path, p.uid FROM placements p JOIN folders f ON f.id = p.folder_id
                 WHERE p.message_id = ?1 ORDER BY f.role = 'all' DESC LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
    }
}

/// Finds or creates the conversation a message belongs to, joining two when it links them.
fn conversation(t: &Connection, account: i64, id: i64, m: &Incoming) -> Result<i64> {
    let mut keys: Vec<String> = m.head.refs.clone();
    if !m.head.message_id.is_empty() {
        keys.push(m.head.message_id.clone());
    }
    if let Some(g) = m.thrid {
        keys = vec![format!("gmail:{g}")];
    }
    let mut found: Vec<i64> = Vec::new();
    for k in &keys {
        let c: Option<i64> = t
            .prepare_cached("SELECT conv FROM thread_ids WHERE account_id = ?1 AND ref = ?2")?
            .query_row(params![account, k], |r| r.get(0))
            .optional()?;
        if let Some(c) = c.filter(|c| !found.contains(c)) {
            found.push(c);
        }
    }
    let conv = found.iter().copied().min().unwrap_or(id);
    for old in found.into_iter().filter(|c| *c != conv) {
        t.prepare_cached("UPDATE messages SET conv = ?2 WHERE conv = ?1")?.execute([old, conv])?;
        t.prepare_cached("UPDATE thread_ids SET conv = ?2 WHERE conv = ?1")?.execute([old, conv])?;
        for table in ["snoozed", "pinned", "muted"] {
            t.prepare_cached(&format!("UPDATE OR IGNORE {table} SET conv = ?2 WHERE conv = ?1"))?.execute([old, conv])?;
            t.prepare_cached(&format!("DELETE FROM {table} WHERE conv = ?1"))?.execute([old])?;
        }
    }
    for k in &keys {
        t.prepare_cached("INSERT OR IGNORE INTO thread_ids(account_id, ref, conv) VALUES(?1, ?2, ?3)")?
            .execute(params![account, k, conv])?;
    }
    if m.thrid.is_some() && !m.head.message_id.is_empty() {
        // Lets a follow-up reminder find the conversation of a message we sent.
        t.prepare_cached("INSERT OR IGNORE INTO thread_ids(account_id, ref, conv) VALUES(?1, ?2, ?3)")?.execute(params![
            account,
            m.head.message_id,
            conv
        ])?;
    }
    Ok(conv)
}

fn meet(t: &Connection, name: &str, addr: &str, sent: i64, got: i64) -> Result<()> {
    if !addr.contains('@') {
        return Ok(());
    }
    t.prepare_cached(
        "INSERT INTO contacts(addr, name, sent, got) VALUES(lower(?1), ?2, ?3, ?4)
         ON CONFLICT(addr) DO UPDATE SET sent = sent + ?3, got = got + ?4, name = iif(name = '', ?2, name)",
    )?
    .execute(params![addr, name, sent, got])?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::view::Query;

    pub fn msg(uid: u32, gmid: Option<i64>, subject: &str, seen: bool) -> Incoming {
        Incoming {
            uid,
            gmid,
            thrid: None,
            received: 1000 + uid as i64,
            size: 10,
            seen,
            flagged: false,
            head: Head { subject: subject.into(), from_name: "Bob".into(), from_addr: "bob@x.org".into(), ..Default::default() },
        }
    }
    pub fn db() -> (Db, i64, i64, i64) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("lorikeet-test-{}-{n}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let d = Db::open(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        let acc = Account {
            id: 0,
            email: "a@x.org".into(),
            name: "A".into(),
            kind: "imap".into(),
            host: "h".into(),
            port: 993,
            smtp_host: "h".into(),
            smtp_port: 465,
            starttls: false,
            smtp_starttls: false,
            login: String::new(),
        };
        let a = d.add_account(&acc).unwrap().id;
        let f = |p: &str, r: &str| (p.to_string(), p.to_string(), r.to_string());
        d.set_folders(a, &[f("INBOX", "inbox"), f("All", "all"), f("Archive", "archive"), f("Trash", "trash")]).unwrap();
        let v = d.folders(a).unwrap();
        let id = |r: &str| v.iter().find(|f| f.role == r).unwrap().id;
        (d, a, id("inbox"), id("all"))
    }
    fn inbox(d: &Db) -> Vec<Json> {
        d.list(&Query::default()).unwrap()
    }

    #[test]
    fn same_message_in_two_folders_is_stored_once() {
        let (d, a, inbox_id, all) = db();
        assert_eq!(d.insert(a, inbox_id, &[msg(1, Some(7), "hi", false)]).unwrap().len(), 1);
        assert_eq!(d.insert(a, all, &[msg(9, Some(7), "hi", true)]).unwrap().len(), 0);
        assert_eq!(inbox(&d)[0]["seen"], true);
        d.remove_uids(inbox_id, &[1]).unwrap();
        assert!(d.strays(a).unwrap().is_empty());
        d.remove_uids(all, &[9]).unwrap();
        assert_eq!(d.prune(&d.strays(a).unwrap()).unwrap(), 1);
        assert!(d.search("hi", 5).unwrap().is_empty());
        // Without Gmail ids, only a true copy is merged.
        let mut m = msg(2, None, "copy", false);
        m.head.message_id = "x@y".into();
        let id = d.insert(a, inbox_id, &[m]).unwrap();
        let mut same = msg(3, None, "copy", false);
        same.head.message_id = "x@y".into();
        assert!(d.insert(a, all, &[same]).unwrap().is_empty());
        let mut forged = msg(4, None, "copy", false);
        forged.head.message_id = "x@y".into();
        forged.size = 99;
        assert_ne!(d.insert(a, inbox_id, &[forged]).unwrap(), id);
    }

    #[test]
    fn a_message_between_folders_is_kept() {
        let (d, a, inbox_id, all) = db();
        let make = |uid| {
            let mut m = msg(uid, None, "moving", false);
            m.head.message_id = "m@x".into();
            m
        };
        let id = d.insert(a, inbox_id, &[make(1)]).unwrap()[0];
        let before = d.strays(a).unwrap();
        d.remove_uids(inbox_id, &[1]).unwrap();
        assert_eq!(d.prune(&before).unwrap(), 0, "it left its folder after the sync began");
        let before = d.strays(a).unwrap();
        assert_eq!(before, [id]);
        assert!(d.insert(a, all, &[make(5)]).unwrap().is_empty(), "it is recognised in its new folder");
        assert_eq!(d.prune(&before).unwrap(), 0);
    }

    #[test]
    fn replies_join_even_when_they_arrive_first() {
        let (d, a, inbox_id, _) = db();
        let make = |uid, mid: &str, refs: &[&str]| {
            let mut m = msg(uid, None, "Plan", uid != 3);
            m.head.message_id = mid.into();
            m.head.refs = refs.iter().map(|s| s.to_string()).collect();
            m
        };
        d.insert(a, inbox_id, &[make(3, "c", &["b"]), make(4, "z", &[]), make(1, "a", &[])]).unwrap();
        assert_eq!(inbox(&d).len(), 3);
        d.insert(a, inbox_id, &[make(2, "b", &["a"])]).unwrap();
        let v = inbox(&d);
        assert_eq!(v.len(), 2, "a, b and c are one conversation");
        let plan = v.iter().find(|r| r["count"] == 3).unwrap();
        assert_eq!(plan["seen"], false, "one unread message makes the conversation unread");
        assert_eq!(d.conversation(plan["conv"].as_i64().unwrap(), false).unwrap().len(), 3);
    }

    #[test]
    fn pages_and_searches() {
        let (d, a, inbox_id, _) = db();
        let batch: Vec<_> = (1..=5).map(|i| msg(i, None, &format!("Invoice {i}"), i == 2)).collect();
        let ids = d.insert(a, inbox_id, &batch).unwrap();
        let q = |before| Query { folder: inbox_id, before, limit: 2, ..Default::default() };
        let p1 = d.list(&q(None)).unwrap();
        let last = &p1[1];
        let p2 = d.list(&q(Some((last["date"].as_i64().unwrap(), last["id"].as_i64().unwrap())))).unwrap();
        assert_eq!(p2[0]["subject"], "Invoice 3");
        let b = Body {
            text: "the café opens".into(),
            html: String::new(),
            snippet: "s".into(),
            attachments: vec![],
            auth: String::new(),
        };
        d.save_bodies(&[(ids[0], b)]).unwrap();
        assert_eq!(d.search("cafe inv", 5).unwrap().len(), 1);
        assert_eq!(d.search("from:bob subject:invoice", 9).unwrap().len(), 5);
        assert_eq!(d.search("invoice is:unread", 9).unwrap().len(), 4);
        assert_eq!(d.search("is:read", 9).unwrap().len(), 1);
        assert_eq!(d.search("invoice after:2020-01-01", 9).unwrap().len(), 0);
        assert_eq!(d.search("\" OR * ( NEAR", 9).unwrap().len(), 0);
        assert_eq!(d.folders_json().unwrap()[0]["unread"], 4);
        d.set_flags(inbox_id, &[(1, true, false)]).unwrap();
        assert_eq!(d.folders_json().unwrap()[0]["unread"], 3);
        assert_eq!(d.contacts("bo", 5).unwrap()[0]["addr"], "bob@x.org");
    }

    #[test]
    fn upgrades_version_one() {
        let p = std::env::temp_dir().join(format!("lorikeet-v1-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        Connection::open(&p).unwrap().execute_batch(
            "CREATE TABLE accounts(id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, host TEXT NOT NULL, port INTEGER NOT NULL);
             CREATE TABLE messages(id INTEGER PRIMARY KEY, thrid INTEGER); CREATE TABLE folders(id INTEGER PRIMARY KEY);
             INSERT INTO accounts(email, host, port) VALUES('a@gmail.com', 'imap.gmail.com', 993); PRAGMA user_version = 1;").unwrap();
        let a = Db::open(&p).unwrap().accounts().unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!((a[0].kind.as_str(), a[0].smtp_port, a[0].user(), a[0].smtp_starttls), ("gmail", 465, "a@gmail.com", false));
    }
}
