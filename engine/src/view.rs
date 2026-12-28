//! What the window asks the store for, and the changes it makes: lists, search, conversations,
//! queued actions with undo, snoozing, drafts and contacts.
use crate::compose::Draft;
use crate::db::{row_json, Db, Result, ROW, ROW_LEN};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value as Json};
use std::collections::HashSet;

pub const INBOX: i64 = -1;
pub const SNOOZED: i64 = -2;
pub const OUTBOX: i64 = -3;

pub struct Query {
    /// A folder id, or one of the combined views above.
    pub folder: i64,
    /// "", "unread", "people", "lists" or "starred".
    pub filter: String,
    pub before: Option<(i64, i64)>,
    pub limit: i64,
}
impl Default for Query {
    fn default() -> Self {
        Query { folder: INBOX, filter: String::new(), before: None, limit: 100 }
    }
}

pub struct Op {
    pub id: i64,
    pub folder: String,
    pub uidvalidity: i64,
    pub kind: String,
    pub arg: String,
    pub uids: Vec<u32>,
}

/// A draft on this PC and its copy on the mail server.
pub struct Saved {
    pub id: i64,
    pub draft: Draft,
    /// The draft as it is stored, for telling whether the server's copy is the same.
    pub text: String,
    pub updated: i64,
    pub remote: String,
    pub synced: String,
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

const NEXT_BATCH: &str = "SELECT COALESCE(MAX(seq), 0) + 1 FROM sqlite_sequence WHERE name = 'ops'";
const COUNTED: &str =
    "(SELECT COUNT(*) FROM messages x WHERE x.conv = m.conv AND EXISTS(SELECT 1 FROM placements y WHERE y.message_id = x.id)
   AND NOT EXISTS(SELECT 1 FROM placements y JOIN folders g ON g.id = y.folder_id WHERE y.message_id = x.id AND g.role = 'drafts')),
 EXISTS(SELECT 1 FROM messages x WHERE x.conv = m.conv AND x.seen = 0),
 EXISTS(SELECT 1 FROM messages x WHERE x.conv = m.conv AND x.flagged = 1)";

fn conv_json(r: &rusqlite::Row) -> Result<Json> {
    let mut v = row_json(r)?;
    v["count"] = json!(r.get::<_, i64>(ROW_LEN)?);
    v["seen"] = json!(!r.get::<_, bool>(ROW_LEN + 1)?);
    v["flagged"] = json!(r.get::<_, bool>(ROW_LEN + 2)?);
    Ok(v)
}

impl Db {
    /// One page of conversations, newest first; each appears once, as its latest message there.
    /// The first page starts with every pinned one, on top of its usual length.
    pub fn list(&self, q: &Query) -> Result<Vec<Json>> {
        if q.folder == OUTBOX {
            return self.outbox();
        }
        let c = self.r();
        let (date, id) = q.before.unwrap_or((i64::MAX, i64::MAX));
        let inboxes: Vec<i64> = c
            .prepare_cached("SELECT id FROM folders WHERE role = 'inbox'")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_>>()?;
        let snooze = match q.folder {
            SNOOZED => "AND m.conv IN (SELECT conv FROM snoozed)",
            f if f == INBOX || inboxes.contains(&f) => "AND m.conv NOT IN (SELECT conv FROM snoozed)",
            _ => "",
        };
        // Each folder is read in index order and merged, which stays fast in huge mailboxes.
        let folders = if q.folder > 0 { vec![q.folder] } else { inboxes };
        let filter = match q.filter.as_str() {
            "unread" => "AND EXISTS(SELECT 1 FROM messages x WHERE x.conv = m.conv AND x.seen = 0)",
            "starred" => "AND EXISTS(SELECT 1 FROM messages x WHERE x.conv = m.conv AND x.flagged = 1)",
            "people" => "AND m.bulk = 0",
            "lists" => "AND m.bulk = 1",
            _ => "",
        };
        let page = |pinned: bool, before: (i64, i64), limit: i64| {
            let pins = if pinned { "IN" } else { "NOT IN" };
            let mut s = c.prepare_cached(&format!(
                "SELECT {ROW}, {COUNTED}, p.date FROM placements p JOIN messages m ON m.id = p.message_id
             WHERE p.folder_id = ?4 {snooze} {filter} AND m.conv {pins} (SELECT conv FROM pinned)
             AND (p.date, p.message_id) < (?1, ?2)
             AND NOT EXISTS (SELECT 1 FROM messages n JOIN placements o ON o.message_id = n.id
               WHERE n.conv = m.conv AND o.folder_id = p.folder_id AND (o.date, o.message_id) > (p.date, p.message_id))
             ORDER BY p.date DESC, p.message_id DESC LIMIT ?3"
            ))?;
            let mut rows: Vec<Json> = Vec::new();
            for f in &folders {
                let v = s.query_map(params![before.0, before.1, limit, f], |r| {
                    let mut v = conv_json(r)?;
                    v["date"] = json!(r.get::<_, i64>(ROW_LEN + 3)?);
                    Ok(v)
                })?;
                for r in v {
                    rows.push(r?);
                }
            }
            if folders.len() > 1 {
                rows.sort_by_key(|r| std::cmp::Reverse((r["date"].as_i64(), r["id"].as_i64())));
                rows.truncate(limit as usize);
            }
            Ok::<_, rusqlite::Error>(rows)
        };
        let mut rows = if q.before.is_none() { page(true, (i64::MAX, i64::MAX), 500)? } else { vec![] };
        rows.extend(page(false, (date, id), q.limit)?);
        if q.folder == SNOOZED {
            let mut s = c.prepare_cached("SELECT until FROM snoozed WHERE conv = ?1")?;
            for r in &mut rows {
                r["until"] = json!(s.query_row([r["conv"].as_i64()], |x| x.get::<_, i64>(0)).optional()?);
            }
        }
        Ok(rows)
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Json>> {
        let (fts, wheres) = parse_search(query);
        if fts.is_empty() && wheres.is_empty() {
            return Ok(vec![]);
        }
        let c = self.r();
        let from = if fts.is_empty() {
            "messages m WHERE ?1 = ''"
        } else {
            "search JOIN messages m ON m.id = search.rowid WHERE search MATCH ?1"
        };
        let mut s = c.prepare(&format!(
            "SELECT {ROW}, {COUNTED} FROM {from} {} ORDER BY m.date DESC LIMIT 1500",
            wheres.iter().map(|w| format!("AND {w}")).collect::<Vec<_>>().join(" ")
        ))?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut rows = s.query([fts])?;
        while let Some(r) = rows.next()? {
            if seen.insert(r.get::<_, i64>(11)?) {
                out.push(conv_json(r)?);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Every message of a conversation, oldest first. Junk stays out unless it is all there is.
    pub fn conversation(&self, conv: i64, all: bool) -> Result<Vec<Json>> {
        let junk = if all {
            ""
        } else {
            "AND EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
             WHERE p.message_id = m.id AND f.role NOT IN ('spam', 'trash'))
             AND NOT EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
             WHERE p.message_id = m.id AND f.role = 'drafts')"
        };
        let rows: Vec<Json> = {
            let c = self.r();
            let mut s =
                c.prepare_cached(&format!("SELECT {ROW} FROM messages m WHERE m.conv = ?1 {junk} ORDER BY m.date, m.id"))?;
            let v = s.query_map([conv], row_json)?;
            v.collect::<Result<_>>()?
        };
        if rows.is_empty() && !all {
            self.conversation(conv, true)
        } else {
            Ok(rows)
        }
    }

    /// Reply details that the list doesn't carry: (message id, refs, reply-to, unsubscribe).
    pub fn envelope(&self, id: i64) -> Result<Option<(String, String, String, String)>> {
        self.r()
            .query_row("SELECT message_id, refs, reply_to, unsubscribe FROM messages WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
    }

    // ---- actions

    /// Applies an action to the local copy at once and queues it for the server.
    /// Returns a batch number that `undo` understands.
    pub fn act(&self, action: &str, convs: &[i64], view: i64, dest: Option<i64>, due: i64) -> std::result::Result<i64, String> {
        self.act_on(action, convs, view, dest, due, None)
    }
    /// The same for chosen messages of those conversations. Rules only touch the mail they matched.
    pub fn act_on(
        &self,
        action: &str,
        convs: &[i64],
        view: i64,
        dest: Option<i64>,
        due: i64,
        only: Option<&HashSet<i64>>,
    ) -> std::result::Result<i64, String> {
        let e = |e: rusqlite::Error| e.to_string();
        let mut c = self.w();
        let t = c.transaction().map_err(e)?;
        let batch: i64 = t.query_row(NEXT_BATCH, [], |r| r.get(0)).map_err(e)?;
        let flag = match action {
            "read" => Some(("seen", 1, "+FLAGS.SILENT (\\Seen)")),
            "unread" => Some(("seen", 0, "-FLAGS.SILENT (\\Seen)")),
            "star" => Some(("flagged", 1, "+FLAGS.SILENT (\\Flagged)")),
            "unstar" => Some(("flagged", 0, "-FLAGS.SILENT (\\Flagged)")),
            "archive" | "trash" | "spam" | "inbox" | "move" => None,
            _ => return Err(format!("Unknown action: {action}")),
        };
        // (account, folder id, role, uidvalidity) -> items
        type Group = ((i64, i64, String, i64), Vec<(u32, i64, i64)>);
        let mut groups: Vec<Group> = Vec::new();
        for conv in convs {
            let mut s = t
                .prepare_cached(
                    "SELECT m.account_id, p.folder_id, f.role, f.uidvalidity, p.uid, m.id, p.date, m.seen, m.flagged
                 FROM messages m JOIN placements p ON p.message_id = m.id JOIN folders f ON f.id = p.folder_id
                 WHERE m.conv = ?1 ORDER BY m.date DESC, m.id DESC, f.role = 'inbox' DESC, f.role = 'all' DESC",
                )
                .map_err(e)?;
            type Item = (i64, i64, String, i64, u32, i64, i64, bool, bool);
            let items: Vec<Item> = s
                .query_map([conv], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
                })
                .map_err(e)?
                .collect::<Result<_>>()
                .map_err(e)?;
            let items: Vec<Item> = items.into_iter().filter(|i| only.is_none_or(|o| o.contains(&i.5))).collect();
            let here = items.iter().any(|i| i.1 == view);
            let in_inbox = items.iter().any(|i| i.2 == "inbox");
            let mut done = HashSet::new();
            for (account, folder, role, valid, uid, id, date, seen, flagged) in items {
                let wanted = match flag {
                    Some(("seen", v, _)) => {
                        // Marking unread touches only the newest message, as in Gmail.
                        seen != (v == 1) && (v == 1 || done.is_empty() || only.is_some())
                    }
                    Some((_, v, _)) => flagged != (v == 1) && (v == 0 || done.is_empty() || only.is_some()),
                    None if action == "archive" => role == "inbox",
                    None if view > 0 && here => folder == view,
                    None if action == "inbox" => role != "inbox" && role != "sent" && role != "drafts",
                    None if in_inbox => role == "inbox",
                    None => role != "trash" && role != "spam",
                };
                if !wanted || (flag.is_some() || role != "inbox") && !done.insert(id) {
                    continue;
                }
                let key = (account, folder, role, valid);
                match groups.iter_mut().find(|g| g.0 == key) {
                    Some(g) => g.1.push((uid, id, date)),
                    None => groups.push((key, vec![(uid, id, date)])),
                }
            }
        }
        for ((account, folder, role, valid), items) in groups {
            let (kind, arg) = match flag {
                Some((_, _, change)) => ("flag", change.to_string()),
                None => {
                    let path: Option<String> = match action {
                        "move" => t.query_row("SELECT path FROM folders WHERE id = ?1 AND account_id = ?2", params![dest, account], |r| r.get(0)).optional(),
                        // Gmail has no archive folder: leaving the inbox for All Mail is archiving.
                        "archive" => t.query_row(
                            "SELECT path FROM folders WHERE account_id = ?1 AND role IN ('archive', 'all')
                             ORDER BY role = (SELECT iif(kind = 'gmail', 'all', 'archive') FROM accounts WHERE id = ?1) DESC LIMIT 1",
                            [account], |r| r.get(0)).optional(),
                        _ => t.query_row("SELECT path FROM folders WHERE account_id = ?1 AND role = ?2", params![account, action], |r| r.get(0)).optional(),
                    }.map_err(e)?;
                    let path = match path {
                        Some(p) => p,
                        None if action == "move" => return Err("Pick a folder in the same account.".into()),
                        None => new_folder(&t, account, action)
                            .map_err(e)?
                            .ok_or("The folder list is still loading. Try again in a moment.")?,
                    };
                    // Moving out of All Mail isn't possible, so labels are added by copying.
                    (if role == "all" && matches!(action, "inbox" | "move") { "copy" } else { "move" }, path)
                }
            };
            t.execute(
                "INSERT INTO ops(batch, account_id, folder_id, uidvalidity, kind, arg, due) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![batch, account, folder, valid, kind, arg, if flag.is_some() { 0 } else { due }],
            )
            .map_err(e)?;
            let op = t.last_insert_rowid();
            for (uid, id, date) in items {
                t.prepare_cached("INSERT INTO op_items(op_id, folder_id, uid, message_id, date) VALUES(?1,?2,?3,?4,?5)")
                    .and_then(|mut s| s.execute(params![op, folder, uid, id, date]))
                    .map_err(e)?;
                match flag {
                    Some((column, v, _)) => {
                        t.execute(&format!("UPDATE messages SET {column} = ?2 WHERE id = ?1"), params![id, v]).map_err(e)?;
                    }
                    None if kind == "move" => {
                        t.execute("DELETE FROM placements WHERE folder_id = ?1 AND uid = ?2", params![folder, uid]).map_err(e)?;
                    }
                    None => {}
                }
            }
        }
        t.commit().map_err(e)?;
        Ok(batch)
    }

    /// Conversations with unread mail in a folder, or in every inbox.
    pub fn unread_in(&self, folder: i64) -> Result<Vec<i64>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT DISTINCT m.conv FROM messages m JOIN placements p ON p.message_id = m.id JOIN folders f ON f.id = p.folder_id
             WHERE m.seen = 0 AND iif(?1 = -1, f.role = 'inbox', f.id = ?1)",
        )?;
        let v = s.query_map([folder], |r| r.get(0))?;
        v.collect()
    }
    /// Deletes everything in a Trash or Spam folder for good, once undo has run out.
    pub fn empty(&self, folder: i64, due: i64) -> std::result::Result<i64, String> {
        let e = |e: rusqlite::Error| e.to_string();
        let mut c = self.w();
        let t = c.transaction().map_err(e)?;
        let known = t
            .query_row("SELECT account_id, uidvalidity FROM folders WHERE id = ?1 AND role IN ('trash', 'spam')", [folder], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .optional()
            .map_err(e)?;
        let (account, valid) = known.ok_or("Only Trash and Spam can be emptied.")?;
        let batch: i64 = t.query_row(NEXT_BATCH, [], |r| r.get(0)).map_err(e)?;
        t.execute(
            "INSERT INTO ops(batch, account_id, folder_id, uidvalidity, kind, arg, due) VALUES(?1,?2,?3,?4,'delete','',?5)",
            params![batch, account, folder, valid, due],
        )
        .map_err(e)?;
        // Only messages this PC knows about, so mail that arrives meanwhile is safe.
        t.execute(
            "INSERT INTO op_items(op_id, folder_id, uid, message_id, date)
             SELECT ?1, folder_id, uid, message_id, date FROM placements WHERE folder_id = ?2",
            params![t.last_insert_rowid(), folder],
        )
        .map_err(e)?;
        t.execute("DELETE FROM placements WHERE folder_id = ?1", [folder]).map_err(e)?;
        t.commit().map_err(e)?;
        Ok(batch)
    }
    /// Whether a change is still waiting to go out of, or into, this folder.
    pub fn folder_busy(&self, account: i64, folder: i64, path: &str) -> Result<bool> {
        self.r().query_row(
            "SELECT EXISTS(SELECT 1 FROM ops WHERE folder_id = ?2 OR (account_id = ?1 AND arg = ?3))",
            params![account, folder, path],
            |r| r.get(0),
        )
    }
    /// Follows a rename on the server, so the folder keeps its mail, its place and its queued changes.
    pub fn renamed(&self, account: i64, from: &str, to: &str, sep: &str) -> Result<()> {
        let mut c = self.w();
        let t = c.transaction()?;
        for (table, column) in [("folders", "path"), ("ops", "arg")] {
            t.execute(
                &format!(
                    "UPDATE {table} SET {column} = ?3 || substr({column}, length(?2) + 1) WHERE account_id = ?1
                          AND ({column} = ?2 OR (?4 <> '' AND substr({column}, 1, length(?2 || ?4)) = ?2 || ?4))"
                ),
                params![account, from, to, sep],
            )?;
        }
        t.commit()
    }
    /// Some servers keep every folder below the inbox.
    pub fn folder_prefix(&self, account: i64) -> Result<&'static str> {
        Ok(prefix_of(&other_folders(&self.r(), account)?))
    }
    /// The path of the account's Trash, and whether it still has to be created.
    pub fn trash_path(&self, account: i64) -> Result<Option<(String, bool)>> {
        let c = self.r();
        let known = c
            .query_row("SELECT path FROM folders WHERE account_id = ?1 AND role = 'trash'", [account], |r| r.get(0))
            .optional()?;
        Ok(match known {
            Some(p) => Some((p, false)),
            None => new_folder(&c, account, "trash")?.map(|p| (p, true)),
        })
    }

    /// Takes back a queued move or delete. False when the server already has it.
    pub fn undo(&self, batch: i64) -> Result<bool> {
        let mut c = self.w();
        let t = c.transaction()?;
        let n = t.execute(
            "INSERT OR REPLACE INTO placements(folder_id, uid, message_id, date)
             SELECT i.folder_id, i.uid, i.message_id, i.date FROM op_items i JOIN ops o ON o.id = i.op_id
             WHERE o.batch = ?1 AND o.kind IN ('move', 'delete') AND o.due > ?2",
            params![batch, now()],
        )?;
        t.execute("DELETE FROM ops WHERE batch = ?1 AND due > ?2", params![batch, now()])?;
        t.commit()?;
        Ok(n > 0)
    }

    pub fn due_ops(&self, account: i64) -> Result<Vec<Op>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT o.id, f.path, o.uidvalidity, o.kind, o.arg FROM ops o JOIN folders f ON f.id = o.folder_id
             WHERE o.account_id = ?1 AND o.due <= ?2 ORDER BY o.id",
        )?;
        let mut ops = s
            .query_map(params![account, now()], |r| {
                Ok(Op { id: r.get(0)?, folder: r.get(1)?, uidvalidity: r.get(2)?, kind: r.get(3)?, arg: r.get(4)?, uids: vec![] })
            })?
            .collect::<Result<Vec<_>>>()?;
        let mut s = c.prepare_cached("SELECT uid FROM op_items WHERE op_id = ?1")?;
        for o in &mut ops {
            o.uids = s.query_map([o.id], |r| r.get(0))?.collect::<Result<_>>()?;
        }
        Ok(ops)
    }
    /// Marks an operation as started, so undo can no longer claim it.
    pub fn finish_op(&self, id: i64) -> Result<()> {
        self.w().execute("DELETE FROM ops WHERE id = ?1", [id])?;
        Ok(())
    }
    /// Forgets a folder's sync position, so the next pass compares everything again.
    pub fn recheck(&self, account: i64, path: &str) -> Result<()> {
        self.w()
            .execute("UPDATE folders SET synced = 0, modseq = 0 WHERE account_id = ?1 AND path = ?2", params![account, path])?;
        Ok(())
    }
    /// Messages in this folder with a change the server hasn't confirmed yet.
    pub fn pending(&self, folder: i64) -> Result<HashSet<u32>> {
        let c = self.r();
        let mut s = c.prepare_cached("SELECT uid FROM op_items WHERE folder_id = ?1")?;
        let v = s.query_map([folder], |r| r.get(0))?;
        v.collect()
    }
    /// Accounts with an action or a message that is due now.
    pub fn accounts_with_work(&self) -> Result<Vec<i64>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT account_id FROM ops WHERE due <= ?1 UNION SELECT account_id FROM outbox WHERE state = 'queued' AND due <= ?1",
        )?;
        let v = s.query_map([now()], |r| r.get(0))?;
        v.collect()
    }

    // ---- snooze and follow-ups

    pub fn snooze(&self, convs: &[i64], until: i64) -> Result<()> {
        let c = self.w();
        for conv in convs {
            if until > 0 {
                c.execute("INSERT OR REPLACE INTO snoozed(conv, until) VALUES(?1, ?2)", [*conv, until])?;
            } else {
                c.execute("DELETE FROM snoozed WHERE conv = ?1", [conv])?;
            }
        }
        Ok(())
    }
    /// Returns conversations whose time has come and puts them on top of the inbox.
    pub fn wake(&self) -> Result<Vec<Json>> {
        let due: Vec<i64> = {
            let c = self.r();
            let mut s = c.prepare_cached("SELECT conv FROM snoozed WHERE until <= ?1")?;
            let v = s.query_map([now()], |r| r.get(0))?;
            v.collect::<Result<_>>()?
        };
        let mut out = Vec::new();
        for conv in due {
            let c = self.w();
            c.execute("DELETE FROM snoozed WHERE conv = ?1", [conv])?;
            let n = c.execute(
                "UPDATE placements SET date = ?2 WHERE (folder_id, uid) IN (
                   SELECT p.folder_id, p.uid FROM placements p JOIN messages m ON m.id = p.message_id
                   JOIN folders f ON f.id = p.folder_id WHERE m.conv = ?1 AND f.role = 'inbox' ORDER BY p.date DESC LIMIT 1)",
                [conv, now()],
            )?;
            drop(c);
            if n > 0 {
                out.extend(self.conversation(conv, false)?.pop());
            }
        }
        Ok(out)
    }
    pub fn follow_up(&self, account: i64, message_id: &str, subject: &str, days: i64) -> Result<()> {
        self.w().execute(
            "INSERT INTO followups(account_id, message_id, subject, sent, due) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![account, message_id, subject, now(), now() + days * 86400],
        )?;
        Ok(())
    }
    /// Sent messages that asked for a reminder and still have no answer: (subject, message to open).
    pub fn unanswered(&self) -> Result<Vec<(String, Option<i64>)>> {
        let c = self.w();
        let mut s = c.prepare_cached(
            "SELECT f.id, f.subject, f.sent, a.email, a.id, t.conv,
               (SELECT m.id FROM messages m WHERE m.conv = t.conv ORDER BY m.date DESC LIMIT 1)
             FROM followups f JOIN accounts a ON a.id = f.account_id
             LEFT JOIN thread_ids t ON t.account_id = f.account_id AND t.ref = f.message_id
             WHERE f.due <= ?1",
        )?;
        type Due = (i64, String, i64, String, i64, Option<i64>, Option<i64>);
        let due: Vec<Due> = s
            .query_map([now()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
            .collect::<Result<_>>()?;
        let mut out = Vec::new();
        for (id, subject, sent, me, account, conv, open) in due {
            c.execute("DELETE FROM followups WHERE id = ?1", [id])?;
            let answered: bool = c.query_row(
                // Outlook may give a sent message a new id, so an answer with the same subject counts too.
                "SELECT EXISTS(SELECT 1 FROM messages WHERE date > ?2 AND from_addr <> ?3 COLLATE NOCASE
                   AND NOT EXISTS(SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id
                     WHERE p.message_id = messages.id AND f.role IN ('sent', 'drafts'))
                   AND (conv = ?1 OR (?1 IS NULL AND account_id = ?4 AND ?5 <> '' AND subject IN ('Re: ' || ?5, 'RE: ' || ?5, ?5))))",
                params![conv, sent, me, account, subject.trim()], |r| r.get(0))?;
            if !answered {
                out.push((subject, open));
            }
        }
        Ok(out)
    }

    pub fn pin(&self, convs: &[i64], on: bool) -> Result<()> {
        self.mark("pinned", convs, on)
    }
    pub fn mute(&self, convs: &[i64], on: bool) -> Result<()> {
        self.mark("muted", convs, on)
    }
    fn mark(&self, table: &str, convs: &[i64], on: bool) -> Result<()> {
        let c = self.w();
        for conv in convs {
            let how = if on {
                format!("INSERT OR IGNORE INTO {table}(conv) VALUES(?1)")
            } else {
                format!("DELETE FROM {table} WHERE conv = ?1")
            };
            c.execute(&how, [conv])?;
        }
        Ok(())
    }
    /// How well an address is known: (messages sent to it, messages from it).
    pub fn known(&self, addr: &str) -> Result<(i64, i64)> {
        let r = self
            .r()
            .query_row("SELECT sent, got FROM contacts WHERE addr = lower(?1)", [addr], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(r.unwrap_or((0, 0)))
    }
    /// The address of someone with this name you have written to.
    pub fn written_to(&self, name: &str) -> Result<Option<String>> {
        self.r()
            .query_row(
                "SELECT addr FROM contacts WHERE name = ?1 COLLATE NOCASE AND sent > 0 ORDER BY sent DESC LIMIT 1",
                [name],
                |r| r.get(0),
            )
            .optional()
    }
    /// Adds people from an address book. Returns how many are new.
    pub fn add_contacts(&self, list: &[(String, String)]) -> Result<usize> {
        let mut c = self.w();
        let t = c.transaction()?;
        let mut n = 0;
        for (name, addr) in list.iter().filter(|(_, a)| a.contains('@') && !a.contains(char::is_whitespace)) {
            n += t.execute("INSERT OR IGNORE INTO contacts(addr, name) VALUES(lower(?1), ?2)", params![addr, name])?;
            t.execute("UPDATE contacts SET name = ?2 WHERE addr = lower(?1) AND ?2 <> ''", params![addr, name])?;
        }
        t.commit()?;
        Ok(n)
    }
    /// Unread messages in every inbox.
    pub fn unread(&self) -> Result<i64> {
        self.r().query_row(
            "SELECT COUNT(*) FROM messages m JOIN placements p ON p.message_id = m.id JOIN folders f ON f.id = p.folder_id
             WHERE m.seen = 0 AND f.role = 'inbox'",
            [],
            |r| r.get(0),
        )
    }
    /// Everything in every inbox: message ids by account.
    pub fn in_inbox(&self) -> Result<Vec<(i64, i64)>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT f.account_id, p.message_id FROM placements p JOIN folders f ON f.id = p.folder_id WHERE f.role = 'inbox'",
        )?;
        let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        v.collect()
    }

    // ---- drafts and outgoing mail

    pub fn save_draft(&self, id: Option<i64>, d: &Draft) -> std::result::Result<i64, String> {
        let e = |e: rusqlite::Error| e.to_string();
        let text = serde_json::to_string(d).map_err(|e| e.to_string())?;
        let c = self.w();
        if let Some(id) = id {
            // The copy on the old account's server has to go when a draft changes accounts.
            c.execute(
                "INSERT OR IGNORE INTO stale_drafts(account_id, message_id)
                 SELECT account_id, remote FROM outbox WHERE id = ?1 AND remote <> '' AND account_id <> ?2",
                params![id, d.account],
            )
            .map_err(e)?;
            c.execute("UPDATE outbox SET remote = '', synced = '' WHERE id = ?1 AND account_id <> ?2", params![id, d.account])
                .map_err(e)?;
            let n = c.execute(
                "UPDATE outbox SET account_id = ?2, draft = ?3, updated = ?4, state = 'draft', error = '' WHERE id = ?1 AND state IN ('draft', 'failed', 'unsure')",
                params![id, d.account, text, now()]).map_err(e)?;
            return if n > 0 { Ok(id) } else { Err("This message is already on its way.".into()) };
        }
        c.execute(
            "INSERT INTO outbox(account_id, state, updated, draft) VALUES(?1, 'draft', ?2, ?3)",
            params![d.account, now(), text],
        )
        .map_err(e)?;
        Ok(c.last_insert_rowid())
    }
    pub fn draft(&self, id: i64) -> Result<Option<(Draft, String, i64)>> {
        self.r()
            .query_row("SELECT draft, state, due FROM outbox WHERE id = ?1", [id], |r| {
                Ok((serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or_default(), r.get(1)?, r.get(2)?))
            })
            .optional()
    }
    /// Changes state only if it is still what the caller expects, which makes undo race-free.
    pub fn move_draft(&self, id: i64, from: &[&str], to: &str, due: i64, error: &str) -> Result<bool> {
        let list = from.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(",");
        let n = self.w().execute(
            &format!("UPDATE outbox SET state = ?2, due = ?3, error = ?4, updated = ?5 WHERE id = ?1 AND state IN ({list})"),
            params![id, to, due, error, now()],
        )?;
        Ok(n > 0)
    }
    /// Hides a draft until `due`, when `purge_drafts` removes it. It remembers its old state,
    /// so a scheduled message that is brought back is still scheduled.
    pub fn delete_draft(&self, id: i64, due: i64) -> Result<bool> {
        Ok(self.w().execute(
            "UPDATE outbox SET state = 'gone-' || state, updated = ?2 WHERE id = ?1 AND state <> 'sending' AND state NOT LIKE 'gone-%'",
            [id, due])? > 0)
    }
    pub fn restore_draft(&self, id: i64) -> Result<bool> {
        Ok(self.w().execute(
            "UPDATE outbox SET state = substr(state, 6), updated = ?2 WHERE id = ?1 AND state LIKE 'gone-%'",
            [id, now()],
        )? > 0)
    }
    /// Removes deleted drafts whose undo time is over and returns their ids.
    pub fn purge_drafts(&self) -> Result<Vec<i64>> {
        let due: Vec<i64> = {
            let c = self.r();
            let mut s = c.prepare_cached("SELECT id FROM outbox WHERE state LIKE 'gone-%' AND updated <= ?1")?;
            let v = s.query_map([now()], |r| r.get(0))?;
            v.collect::<Result<_>>()?
        };
        let mut gone = Vec::new();
        for id in due {
            // Checked again, because an undo may have come in between.
            let mut c = self.w();
            let t = c.transaction()?;
            t.execute(
                "INSERT OR IGNORE INTO stale_drafts(account_id, message_id)
                 SELECT account_id, remote FROM outbox WHERE id = ?1 AND remote <> '' AND state LIKE 'gone-%' AND updated <= ?2",
                [id, now()],
            )?;
            if t.execute("DELETE FROM outbox WHERE id = ?1 AND state LIKE 'gone-%' AND updated <= ?2", [id, now()])? > 0 {
                gone.push(id);
            }
            t.commit()?;
        }
        Ok(gone)
    }
    pub fn sent(&self, id: i64) -> Result<()> {
        self.drop_draft(id, true)
    }
    /// Forgets a draft, and with `everywhere` its copy on the server too.
    pub fn drop_draft(&self, id: i64, everywhere: bool) -> Result<()> {
        let mut c = self.w();
        let t = c.transaction()?;
        if everywhere {
            t.execute(
                "INSERT OR IGNORE INTO stale_drafts(account_id, message_id)
                 SELECT account_id, remote FROM outbox WHERE id = ?1 AND remote <> ''",
                [id],
            )?;
        }
        t.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
        t.commit()
    }
    /// Drafts of an account: (id, draft, last change, Message-ID of the server's copy, what that copy holds).
    pub fn drafts_of(&self, account: i64) -> Result<Vec<Saved>> {
        let c = self.r();
        let mut s =
            c.prepare_cached("SELECT id, draft, updated, remote, synced FROM outbox WHERE account_id = ?1 AND state = 'draft'")?;
        let v = s.query_map([account], |r| {
            Ok(Saved {
                id: r.get(0)?,
                draft: serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default(),
                text: r.get(1)?,
                updated: r.get(2)?,
                remote: r.get(3)?,
                synced: r.get(4)?,
            })
        })?;
        v.collect()
    }
    /// The server now holds this draft as `remote`. The copy it replaces, or the new one when the draft
    /// went away in the meantime, is left for cleaning up.
    pub fn draft_uploaded(&self, id: i64, account: i64, remote: &str, synced: &str) -> Result<()> {
        let mut c = self.w();
        let t = c.transaction()?;
        t.execute(
            "INSERT OR IGNORE INTO stale_drafts(account_id, message_id)
             SELECT account_id, remote FROM outbox WHERE id = ?1 AND remote <> '' AND remote <> ?2",
            params![id, remote],
        )?;
        let n = t.execute(
            "UPDATE outbox SET remote = ?2, synced = ?3 WHERE id = ?1 AND account_id = ?4",
            params![id, remote, synced, account],
        )?;
        if n > 0 {
            t.execute("DELETE FROM stale_drafts WHERE account_id = ?1 AND message_id = ?2", params![account, remote])?;
        }
        t.commit()
    }
    /// Whether a message sits in a Drafts folder.
    pub fn is_draft(&self, id: i64) -> Result<bool> {
        self.r().query_row(
            "SELECT EXISTS(SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id WHERE p.message_id = ?1 AND f.role = 'drafts')",
            [id],
            |r| r.get(0),
        )
    }
    pub fn stale_drafts(&self, account: i64) -> Result<Vec<String>> {
        let c = self.r();
        let mut s = c.prepare_cached("SELECT message_id FROM stale_drafts WHERE account_id = ?1")?;
        let v = s.query_map([account], |r| r.get(0))?;
        v.collect()
    }
    pub fn stale_draft(&self, account: i64, message_id: &str, gone: bool) -> Result<()> {
        let how = if gone {
            "DELETE FROM stale_drafts WHERE account_id = ?1 AND message_id = ?2"
        } else {
            "INSERT OR IGNORE INTO stale_drafts(account_id, message_id) VALUES(?1, ?2)"
        };
        self.w().execute(how, params![account, message_id])?;
        Ok(())
    }
    pub fn draft_with(&self, account: i64, remote: &str) -> Result<Option<i64>> {
        self.r()
            .query_row(
                "SELECT id FROM outbox WHERE account_id = ?1 AND remote = ?2 AND remote <> '' AND state NOT LIKE 'gone-%'",
                params![account, remote],
                |r| r.get(0),
            )
            .optional()
    }
    /// Whether this Message-ID is in the account's Drafts folder as far as this PC knows.
    pub fn in_drafts(&self, account: i64, message_id: &str) -> Result<bool> {
        self.r().query_row(
            "SELECT EXISTS(SELECT 1 FROM messages m JOIN placements p ON p.message_id = m.id JOIN folders f ON f.id = p.folder_id
             WHERE m.account_id = ?1 AND m.message_id = ?2 AND f.role = 'drafts')",
            params![account, message_id],
            |r| r.get(0),
        )
    }
    pub fn due_mail(&self, account: i64) -> Result<Vec<(i64, Draft)>> {
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT id, draft FROM outbox WHERE account_id = ?1 AND state = 'queued' AND due <= ?2 ORDER BY id",
        )?;
        let v = s.query_map(params![account, now()], |r| {
            Ok((r.get(0)?, serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default()))
        })?;
        v.collect()
    }
    /// After a crash in the middle of sending, nobody knows if the message left.
    pub fn settle_interrupted(&self) -> Result<()> {
        self.w().execute("UPDATE outbox SET state = 'unsure', error = 'This may already have been sent. Check Sent before sending again.' WHERE state = 'sending'", [])?;
        Ok(())
    }
    pub fn draft_ids(&self) -> Result<Vec<i64>> {
        let c = self.r();
        let mut s = c.prepare("SELECT id FROM outbox")?;
        let v = s.query_map([], |r| r.get(0))?;
        v.collect()
    }
    fn outbox(&self) -> Result<Vec<Json>> {
        let c = self.r();
        let mut s = c.prepare_cached("SELECT id, account_id, state, due, updated, draft, error FROM outbox WHERE state NOT LIKE 'gone-%' ORDER BY updated DESC, id DESC")?;
        let v = s.query_map([], |r| {
            let d: Draft = serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default();
            let to = if d.to.trim().is_empty() { "(no recipient)".into() } else { d.to.clone() };
            let id: i64 = r.get(0)?;
            Ok(json!({"id": -id, "conv": -id, "draft": id, "account": r.get::<_, i64>(1)?, "state": r.get::<_, String>(2)?,
                "due": r.get::<_, i64>(3)?, "date": r.get::<_, i64>(4)?, "fromName": to, "fromAddr": "", "to": d.to,
                "subject": d.subject, "snippet": d.body.split_whitespace().take(30).collect::<Vec<_>>().join(" "),
                "error": r.get::<_, String>(6)?, "seen": true, "flagged": false, "hasFiles": !d.files.is_empty(), "count": 1}))
        })?;
        v.collect()
    }

    // ---- the rest

    pub fn counts(&self) -> Result<Json> {
        self.r().query_row(
            "SELECT (SELECT COUNT(*) FROM snoozed), (SELECT COUNT(*) FROM outbox WHERE state NOT LIKE 'gone-%'),
                    (SELECT COUNT(*) FROM outbox WHERE state IN ('failed', 'unsure'))",
            [],
            |r| Ok(json!({"snoozed": r.get::<_, i64>(0)?, "outbox": r.get::<_, i64>(1)?, "failed": r.get::<_, i64>(2)?})),
        )
    }
    pub fn contacts(&self, typed: &str, limit: i64) -> Result<Vec<Json>> {
        let like = format!("{}%", typed.trim().replace(['\\', '%', '_'], ""));
        let c = self.r();
        let mut s = c.prepare_cached(
            "SELECT addr, name FROM contacts WHERE addr LIKE ?1 OR name LIKE ?1 OR name LIKE '% ' || ?1
             ORDER BY sent * 5 + got DESC, addr LIMIT ?2",
        )?;
        let v =
            s.query_map(params![like, limit], |r| Ok(json!({"addr": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?})))?;
        v.collect()
    }
    pub fn setting(&self, key: &str) -> Json {
        self.r()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or(Json::Null)
    }
    pub fn settings(&self) -> Result<Json> {
        let c = self.r();
        let mut s = c.prepare_cached("SELECT key, value FROM settings")?;
        let mut out = json!({});
        let mut rows = s.query([])?;
        while let Some(r) = rows.next()? {
            out[r.get::<_, String>(0)?] = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or(Json::Null);
        }
        Ok(out)
    }
    pub fn save_settings(&self, v: &Json) -> Result<()> {
        let c = self.w();
        for (k, x) in v.as_object().into_iter().flatten() {
            c.execute("INSERT OR REPLACE INTO settings(key, value) VALUES(?1, ?2)", params![k, x.to_string()])?;
        }
        Ok(())
    }
}

/// Splits what someone types into a full-text query and exact conditions. Supports from:, to:,
/// subject:, is:unread, is:read, is:starred, has:attachment, before:DATE and after:DATE.
fn parse_search(input: &str) -> (String, Vec<String>) {
    let (mut out, mut wheres) = (Vec::new(), Vec::new());
    for word in input.split_whitespace() {
        let (key, value) = word.split_once(':').map_or((String::new(), word), |(k, v)| (k.to_lowercase(), v));
        let column = match (key.as_str(), value.to_lowercase().as_str()) {
            ("is", "unread") => {
                wheres.push("m.seen = 0".into());
                continue;
            }
            ("is", "read") => {
                wheres.push("m.seen = 1".into());
                continue;
            }
            ("is", "starred") => {
                wheres.push("m.flagged = 1".into());
                continue;
            }
            ("is", "pinned" | "muted") => {
                wheres.push(format!("m.conv IN (SELECT conv FROM {})", value.to_lowercase()));
                continue;
            }
            ("has", v) if v.starts_with("attach") || v == "file" => {
                wheres.push("m.has_files = 1".into());
                continue;
            }
            ("before" | "after", v) => {
                // Digits and dashes only, so this text is safe inside the query.
                if v.len() == 10 && v.chars().all(|c| c.is_ascii_digit() || c == '-') {
                    let sign = if key == "before" { "<" } else { ">=" };
                    wheres.push(format!("m.date {sign} COALESCE(unixepoch('{v}', 'utc'), 0)"));
                }
                continue;
            }
            ("from", _) => "sender : ",
            ("to", _) => "recipients : ",
            ("subject", _) => "subject : ",
            _ => "",
        };
        let term = if column.is_empty() { word } else { value };
        if term.chars().any(char::is_alphanumeric) {
            out.push(format!("{column}\"{}\"*", term.replace('"', "\"\"")));
        }
    }
    (out.join(" AND "), wheres)
}

/// Where a missing Archive, Trash or Spam folder will be created, once the server is asked to use it.
/// None while the folder list isn't known yet, and for Gmail, which always has its own.
fn new_folder(c: &rusqlite::Connection, account: i64, action: &str) -> Result<Option<String>> {
    let gmail: bool = c.query_row("SELECT kind = 'gmail' FROM accounts WHERE id = ?1", [account], |r| r.get(0))?;
    let paths = other_folders(c, account)?;
    if gmail || paths.is_empty() {
        return Ok(None);
    }
    let name = match action {
        "archive" => "Archive",
        "trash" => "Trash",
        "spam" => "Junk",
        _ => return Ok(None),
    };
    Ok(Some(format!("{}{name}", prefix_of(&paths))))
}
fn other_folders(c: &rusqlite::Connection, account: i64) -> Result<Vec<String>> {
    c.prepare_cached("SELECT path FROM folders WHERE account_id = ?1 AND role != 'inbox'")?
        .query_map([account], |r| r.get(0))?
        .collect()
}
fn prefix_of(paths: &[String]) -> &'static str {
    let all = |p: &&str| !paths.is_empty() && paths.iter().all(|x| x.starts_with(p));
    ["INBOX.", "INBOX/"].into_iter().find(all).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{db, msg};

    fn inbox(d: &Db) -> Vec<Json> {
        d.list(&Query::default()).unwrap()
    }
    fn conv(v: &Json) -> i64 {
        v["conv"].as_i64().unwrap()
    }

    #[test]
    fn archive_and_undo() {
        let (d, a, i, _) = db();
        d.insert(a, i, &[msg(1, None, "one", false), msg(2, None, "two", false)]).unwrap();
        let c = conv(&inbox(&d)[0]);
        let b = d.act("archive", &[c], INBOX, None, now() + 60).unwrap();
        assert_eq!(inbox(&d).len(), 1);
        assert_eq!(d.pending(i).unwrap(), HashSet::from([2]));
        assert!(d.due_ops(a).unwrap().is_empty(), "held back while undo is possible");
        assert_eq!(d.strays(a).unwrap().len(), 0, "a message waiting for undo is kept");
        assert!(d.undo(b).unwrap());
        assert_eq!(inbox(&d).len(), 2);
        assert!(d.pending(i).unwrap().is_empty());
        let b = d.act("archive", &[c], INBOX, None, 0).unwrap();
        assert!(!d.undo(b).unwrap(), "too late once it is due");
        let op = d.due_ops(a).unwrap().remove(0);
        assert_eq!((op.kind.as_str(), op.arg.as_str(), op.uids), ("move", "Archive", vec![2]));
    }

    #[test]
    fn missing_folders_are_created() {
        let (d, a, i, _) = db();
        d.insert(a, i, &[msg(1, None, "one", false)]).unwrap();
        let c = conv(&inbox(&d)[0]);
        let f = |p: &str, r: &str| (p.to_string(), p.to_string(), r.to_string());
        let goes_to = || {
            d.act("archive", &[c], INBOX, None, now() + 60).map(|b| {
                let arg: String = d.r().query_row("SELECT arg FROM ops WHERE batch = ?1", [b], |r| r.get(0)).unwrap();
                d.undo(b).unwrap();
                arg
            })
        };
        d.set_folders(a, &[f("INBOX", "inbox"), f("Sent", "sent")]).unwrap();
        assert_eq!(goes_to().unwrap(), "Archive");
        d.set_folders(a, &[f("INBOX", "inbox"), f("INBOX.Sent", "sent")]).unwrap();
        assert_eq!(goes_to().unwrap(), "INBOX.Archive");
        d.set_folders(a, &[f("INBOX", "inbox")]).unwrap();
        assert!(goes_to().is_err(), "the folder list isn't known yet");
        assert_eq!(inbox(&d).len(), 1, "a refused action changes nothing");
    }

    #[test]
    fn emptying_can_be_undone_until_it_is_due() {
        let (d, a, i, _) = db();
        assert!(d.empty(i, 0).is_err(), "never the inbox");
        d.w().execute("UPDATE folders SET role = 'trash' WHERE id = ?1", [i]).unwrap();
        d.insert(a, i, &[msg(1, None, "one", false), msg(2, None, "two", true)]).unwrap();
        let there = || d.list(&Query { folder: i, ..Default::default() }).unwrap().len();
        assert_eq!(d.unread_in(i).unwrap().len(), 1);
        let b = d.empty(i, now() + 60).unwrap();
        assert_eq!(there(), 0);
        assert!(d.due_ops(a).unwrap().is_empty());
        assert!(d.undo(b).unwrap());
        assert_eq!(there(), 2);
        d.empty(i, 0).unwrap();
        let mut op = d.due_ops(a).unwrap().remove(0);
        op.uids.sort();
        assert_eq!((op.kind.as_str(), op.uids), ("delete", vec![1, 2]));
    }

    #[test]
    fn renames_keep_folders_and_queued_moves() {
        let (d, a, i, _) = db();
        let f = |p: &str, r: &str| (p.to_string(), p.to_string(), r.to_string());
        d.set_folders(a, &[f("INBOX", "inbox"), f("Work", ""), f("Work/A", ""), f("Workshop", "")]).unwrap();
        d.insert(a, i, &[msg(1, None, "one", false)]).unwrap();
        let find = |p: &str| d.folders(a).unwrap().into_iter().find(|f| f.path == p).map(|f| f.id);
        let (work, sub) = (find("Work").unwrap(), find("Work/A").unwrap());
        d.act("move", &[conv(&inbox(&d)[0])], INBOX, Some(sub), 0).unwrap();
        assert!(d.folder_busy(a, sub, "Work/A").unwrap() && !d.folder_busy(a, work, "Work").unwrap());
        d.renamed(a, "Work", "Jobs", "/").unwrap();
        assert_eq!((find("Jobs"), find("Jobs/A")), (Some(work), Some(sub)));
        assert!(find("Workshop").is_some(), "a similar name is another folder");
        assert_eq!(d.due_ops(a).unwrap()[0].arg, "Jobs/A");
    }

    #[test]
    fn gmail_archives_to_all_mail() {
        let (d, a, i, all) = db();
        d.w().execute("UPDATE accounts SET kind = 'gmail'", []).unwrap();
        d.insert(a, i, &[msg(1, Some(5), "x", false)]).unwrap();
        d.insert(a, all, &[msg(8, Some(5), "x", false)]).unwrap();
        let c = conv(&inbox(&d)[0]);
        d.act("archive", &[c], INBOX, None, 0).unwrap();
        d.act("inbox", &[c], all, None, 0).unwrap();
        let ops = d.due_ops(a).unwrap();
        assert_eq!((ops[0].kind.as_str(), ops[0].folder.as_str(), ops[0].arg.as_str()), ("move", "INBOX", "All"));
        assert_eq!((ops[1].kind.as_str(), ops[1].folder.as_str(), ops[1].arg.as_str()), ("copy", "All", "INBOX"));
        assert_eq!(d.list(&Query { folder: all, ..Default::default() }).unwrap().len(), 1);
    }

    #[test]
    fn flags_snooze_and_filters() {
        let (d, a, i, _) = db();
        let mut news = msg(3, None, "news", false);
        news.head.bulk = true;
        d.insert(a, i, &[msg(1, None, "one", false), news]).unwrap();
        let get = |f: &str| d.list(&Query { filter: f.into(), ..Default::default() }).unwrap();
        assert_eq!((get("people").len(), get("lists").len(), get("unread").len()), (1, 1, 2));
        let c = conv(&get("people")[0]);
        d.act("read", &[c], INBOX, None, 0).unwrap();
        d.act("star", &[c], INBOX, None, 0).unwrap();
        assert_eq!((get("unread").len(), get("starred").len()), (1, 1));
        d.snooze(&[c], now() + 50).unwrap();
        assert_eq!(inbox(&d).len(), 1);
        assert!(d.list(&Query { folder: SNOOZED, ..Default::default() }).unwrap()[0]["until"].as_i64() > Some(now()));
        assert!(d.wake().unwrap().is_empty());
        d.snooze(&[c], now() - 1).unwrap();
        assert_eq!(d.wake().unwrap().len(), 1);
        assert_eq!(conv(&inbox(&d)[0]), c, "it comes back on top");
    }

    #[test]
    fn pins_stay_on_top_and_muted_ones_are_marked() {
        let (d, a, i, _) = db();
        d.insert(a, i, &(1..=5).map(|n| msg(n, None, &format!("m{n}"), false)).collect::<Vec<_>>()).unwrap();
        let old = conv(&inbox(&d)[4]);
        d.pin(&[old], true).unwrap();
        d.mute(&[old], true).unwrap();
        let q = |before| Query { limit: 2, before, ..Default::default() };
        let p1 = d.list(&q(None)).unwrap();
        let names = |v: &[Json]| v.iter().map(|r| r["subject"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(&p1), ["m1", "m5", "m4"]);
        assert!(p1[0]["pinned"] == true && p1[0]["muted"] == true && p1[1]["pinned"] == false);
        let p2 = d.list(&q(Some((p1[2]["date"].as_i64().unwrap(), p1[2]["id"].as_i64().unwrap())))).unwrap();
        assert_eq!(names(&p2), ["m3", "m2"], "a pinned one isn't repeated further down");
        assert_eq!(names(&d.search("is:pinned", 9).unwrap()), ["m1"]);
        d.w().execute("DELETE FROM messages WHERE conv = ?1", [old]).unwrap();
        let left: i64 =
            d.r().query_row("SELECT (SELECT COUNT(*) FROM pinned) + (SELECT COUNT(*) FROM muted)", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "a later conversation with the same number must not inherit them");
    }

    #[test]
    fn rules_only_touch_the_messages_they_matched() {
        let (d, a, i, _) = db();
        let make = |uid, mid: &str| {
            let mut m = msg(uid, None, "Plan", false);
            m.head.message_id = mid.into();
            m.head.refs = vec!["root".into()];
            m
        };
        let ids = d.insert(a, i, &[make(1, "a"), make(2, "b")]).unwrap();
        let c = conv(&inbox(&d)[0]);
        d.act_on("archive", &[c], INBOX, None, 0, Some(&HashSet::from([ids[1]]))).unwrap();
        assert_eq!(d.due_ops(a).unwrap()[0].uids, vec![2]);
        assert_eq!(inbox(&d)[0]["id"], ids[0]);
    }

    #[test]
    fn copies_of_drafts_are_cleaned_up() {
        let (d, a, ..) = db();
        let draft = Draft { account: a, subject: "x".into(), ..Default::default() };
        let id = d.save_draft(None, &draft).unwrap();
        d.stale_draft(a, "one", false).unwrap();
        d.draft_uploaded(id, a, "one", "h1").unwrap();
        assert!(d.stale_drafts(a).unwrap().is_empty(), "the copy in use is not stale");
        assert_eq!(d.draft_with(a, "one").unwrap(), Some(id));
        d.draft_uploaded(id, a, "two", "h2").unwrap();
        assert_eq!(d.stale_drafts(a).unwrap(), ["one"]);
        d.stale_draft(a, "one", true).unwrap();
        d.sent(id).unwrap();
        assert_eq!(d.stale_drafts(a).unwrap(), ["two"], "sending removes the draft everywhere");
        d.stale_draft(a, "three", false).unwrap();
        d.draft_uploaded(id, a, "three", "h3").unwrap();
        assert!(d.stale_drafts(a).unwrap().contains(&"three".to_string()), "sent while it was being saved");
        let id = d.save_draft(None, &draft).unwrap();
        d.draft_uploaded(id, a, "four", "h").unwrap();
        d.delete_draft(id, now()).unwrap();
        d.purge_drafts().unwrap();
        assert!(d.stale_drafts(a).unwrap().contains(&"four".to_string()));
    }

    #[test]
    fn sending_can_only_be_undone_before_it_starts() {
        let (d, a, ..) = db();
        let id = d.save_draft(None, &Draft { account: a, to: "b@x.org".into(), ..Default::default() }).unwrap();
        assert!(d.move_draft(id, &["draft"], "queued", 0, "").unwrap());
        assert!(d.save_draft(Some(id), &Draft::default()).is_err(), "autosave can't pull back a queued message");
        assert_eq!(d.due_mail(a).unwrap().len(), 1);
        assert!(d.move_draft(id, &["queued"], "sending", 0, "").unwrap());
        assert!(!d.move_draft(id, &["queued"], "draft", 0, "").unwrap());
        assert!(!d.delete_draft(id, 0).unwrap());
        d.settle_interrupted().unwrap();
        assert_eq!(d.list(&Query { folder: OUTBOX, ..Default::default() }).unwrap()[0]["state"], "unsure");
    }

    #[test]
    fn deleted_drafts_can_come_back_until_they_are_due() {
        let (d, a, ..) = db();
        let shown = || d.list(&Query { folder: OUTBOX, ..Default::default() }).unwrap();
        let id = d.save_draft(None, &Draft { account: a, to: "b@x.org".into(), ..Default::default() }).unwrap();
        let later = now() + 500;
        assert!(d.move_draft(id, &["draft"], "queued", later, "").unwrap());
        assert!(d.delete_draft(id, now() + 60).unwrap());
        assert!(!d.delete_draft(id, 0).unwrap(), "deleting twice can't shorten the wait");
        assert!(shown().is_empty() && d.counts().unwrap()["outbox"] == 0);
        assert!(d.purge_drafts().unwrap().is_empty());
        assert!(d.restore_draft(id).unwrap());
        assert_eq!((shown()[0]["state"].as_str(), shown()[0]["due"].as_i64()), (Some("queued"), Some(later)));
        d.move_draft(id, &["queued"], "queued", 0, "").unwrap();
        d.delete_draft(id, now()).unwrap();
        assert!(d.due_mail(a).unwrap().is_empty(), "a deleted message is never sent");
        assert_eq!(d.purge_drafts().unwrap(), [id]);
        assert!(!d.restore_draft(id).unwrap());
    }

    #[test]
    fn follow_ups_notice_answers() {
        let (d, a, i, _) = db();
        for (mid, subject) in [("s1@x", "quiet"), ("s2@x", "answered"), ("s3@x", "renamed")] {
            d.follow_up(a, mid, subject, 0).unwrap();
        }
        d.w().execute("UPDATE followups SET sent = 500", []).unwrap();
        let mut m = msg(1, None, "Re: answered", false);
        m.head.message_id = "r@y".into();
        m.head.refs = vec!["s2@x".into()];
        let mut other = msg(2, None, "RE: renamed", false);
        other.head.message_id = "q@y".into();
        other.head.refs = vec!["new-id@outlook".into()];
        d.insert(a, i, &[m, other]).unwrap();
        let v = d.unanswered().unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, "quiet");
        assert!(d.unanswered().unwrap().is_empty());
    }
}
