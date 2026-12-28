//! What happens to new inbox mail before anyone is told about it: blocked senders, muted
//! conversations and the user's own rules. It only runs while this PC is on.
use crate::db::Db;
use crate::view::{Query, INBOX};
use serde_json::{json, Value};
use std::collections::HashSet;

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default().trim()
}

/// Entries are whole addresses, or "@example.com" for everyone there.
pub fn listed(list: &Value, addr: &str) -> bool {
    let addr = addr.trim().to_lowercase();
    list.as_array().into_iter().flatten().filter_map(Value::as_str).map(|x| x.trim().to_lowercase()).any(|x| {
        !x.is_empty()
            && (x == addr
                || x.starts_with('@') && (addr.ends_with(&x) || addr.ends_with(&format!(".{}", &x[1..])) && addr.contains('@')))
    })
}

fn matches(rule: &Value, m: &Value) -> bool {
    let want = text(rule, "text").to_lowercase();
    let account = rule["account"].as_i64().unwrap_or(0);
    if want.is_empty() || rule["off"] == true || account > 0 && m["account"].as_i64() != Some(account) {
        return false;
    }
    let has = |keys: &[&str]| keys.iter().any(|k| m[*k].as_str().unwrap_or_default().to_lowercase().contains(&want));
    match text(rule, "field") {
        "to" => has(&["to"]),
        "subject" => has(&["subject"]),
        _ => has(&["fromName", "fromAddr"]),
    }
}

/// Changes the given inbox messages as the rules say. Returns the ids that should still be announced and how
/// many messages were changed. `new` is false when rules are run over mail that is already there.
pub fn apply(db: &Db, ids: &[i64], new: bool) -> (Vec<i64>, usize) {
    let rows = db.rows(ids).unwrap_or_default();
    let (rules, blocked) = (db.setting("rules"), db.setting("blocked"));
    let rules: Vec<&Value> = rules.as_array().into_iter().flatten().collect();
    let mine = crate::alias::mine(db);
    // (action, folder path, messages, conversations)
    let mut jobs: Vec<(String, i64, HashSet<i64>, HashSet<i64>)> = Vec::new();
    let (mut announce, mut changed) = (Vec::new(), HashSet::new());
    for m in &rows {
        let (id, conv) = (m["id"].as_i64().unwrap_or(0), m["conv"].as_i64().unwrap_or(0));
        let from = m["fromAddr"].as_str().unwrap_or_default();
        let mut add = |action: &str, dest: i64| {
            changed.insert(id);
            match jobs.iter_mut().find(|j| j.0 == action && j.1 == dest) {
                Some(j) => {
                    j.2.insert(id);
                    j.3.insert(conv);
                }
                None => jobs.push((action.into(), dest, HashSet::from([id]), HashSet::from([conv]))),
            }
        };
        if listed(&blocked, from) && !mine.contains(&from.to_lowercase()) {
            add("spam", 0);
            continue;
        }
        if new && m["muted"] == true {
            add("archive", 0);
            continue;
        }
        let (mut moved, mut quiet) = (false, false);
        for r in rules.iter().filter(|r| matches(r, m)) {
            match text(r, "action") {
                a @ ("read" | "star") => {
                    add(a, 0);
                    quiet |= a == "read";
                }
                "quiet" => quiet = true,
                a @ ("archive" | "trash") if !moved => {
                    add(a, 0);
                    moved = true;
                    quiet = true;
                }
                "move" if !moved => {
                    // Checked now, because the folder may have been removed on another device.
                    let folders = db.folders(r["account"].as_i64().unwrap_or(0)).unwrap_or_default();
                    if let Some(f) =
                        folders.iter().find(|f| f.path == r["folder"].as_str().unwrap_or_default() && f.role != "inbox")
                    {
                        add("move", f.id);
                        moved = true;
                    }
                }
                _ => {}
            }
        }
        if !quiet {
            announce.push(id);
        }
    }
    // Flags first: a message that has left the inbox can't be found there any more.
    jobs.sort_by_key(|j| !matches!(j.0.as_str(), "read" | "star"));
    for (action, dest, only, convs) in jobs {
        let convs: Vec<i64> = convs.into_iter().collect();
        if let Err(e) = db.act_on(&action, &convs, INBOX, Some(dest).filter(|d| *d > 0), 0, Some(&only)) {
            eprintln!("a rule couldn't be applied: {e}");
        }
    }
    (announce, changed.len())
}

/// Keeps rules pointing at a folder that was renamed here, or at the ones inside it.
pub fn renamed(db: &Db, account: i64, from: &str, to: &str, sep: &str) {
    let mut rules = db.setting("rules");
    for r in rules.as_array_mut().into_iter().flatten().filter(|r| r["account"].as_i64() == Some(account)) {
        let path = r["folder"].as_str().unwrap_or_default().to_string();
        if path == from {
            r["folder"] = json!(to);
        } else if let Some(rest) = path.strip_prefix(&format!("{from}{sep}")).filter(|_| !sep.is_empty()) {
            r["folder"] = json!(format!("{to}{sep}{rest}"));
        }
    }
    let _ = db.save_settings(&json!({"rules": rules}));
}

/// Runs the rules over everything in the inboxes now. Returns how many messages they changed.
pub fn run_all(db: &Db) -> usize {
    let ids: Vec<i64> = db.in_inbox().unwrap_or_default().into_iter().map(|x| x.1).collect();
    ids.chunks(500).map(|part| apply(db, part, false).1).sum()
}

/// The conversations of a sender that are in the inbox now.
pub fn from_sender(db: &Db, addr: &str) -> Vec<i64> {
    let rows = db.list(&Query { folder: INBOX, limit: 5000, ..Default::default() }).unwrap_or_default();
    rows.iter()
        .filter(|r| listed(&json!([addr]), r["fromAddr"].as_str().unwrap_or_default()))
        .filter_map(|r| r["conv"].as_i64())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{db, msg};

    #[test]
    fn who_is_listed() {
        let l = json!(["Bob@x.org", "@shop.com"]);
        assert!(listed(&l, "bob@X.org") && listed(&l, "a@shop.com") && listed(&l, "a@mail.shop.com"));
        assert!(!listed(&l, "bob@x.org.evil.com") && !listed(&l, "a@myshop.com") && !listed(&l, ""));
        assert!(!listed(&json!([""]), "a@b.c") && !listed(&Value::Null, "a@b.c"));
    }

    #[test]
    fn rules_sort_new_mail() {
        let (d, a, i, _) = db();
        d.set_folders(
            a,
            &["INBOX/inbox", "Bills/", "Archive/archive", "Junk/spam"].map(|f| {
                let (p, r) = f.split_once('/').unwrap();
                (p.to_string(), p.to_string(), r.to_string())
            }),
        )
        .unwrap();
        let mut spam = msg(4, None, "Win", false);
        spam.head.from_addr = "x@bad.com".into();
        let ids = d
            .insert(a, i, &[msg(1, None, "Your invoice", false), msg(2, None, "Hello", false), msg(3, None, "Loud", false), spam])
            .unwrap();
        d.mute(&[ids[2]], true).unwrap();
        d.save_settings(&json!({"blocked": ["@bad.com", "a@x.org"], "rules": [
            {"field": "subject", "text": "INVOICE", "action": "read"},
            {"field": "subject", "text": "invoice", "action": "move", "folder": "Bills", "account": a},
            {"field": "from", "text": "bob", "action": "move", "folder": "Gone", "account": a},
            {"field": "from", "text": "", "action": "trash"},
        ]}))
        .unwrap();
        assert_eq!(apply(&d, &ids, true), (vec![ids[1]], 3), "a rule for a missing folder leaves mail alone");
        let mut ops: Vec<_> = d.due_ops(a).unwrap().into_iter().map(|o| (o.kind, o.arg, o.uids)).collect();
        ops.sort();
        let want = |k: &str, a: &str, u: u32| (k.to_string(), a.to_string(), vec![u]);
        assert_eq!(
            ops,
            [
                want("flag", "+FLAGS.SILENT (\\Seen)", 1),
                want("move", "Archive", 3),
                want("move", "Bills", 1),
                want("move", "Junk", 4)
            ]
        );
        renamed(&d, a, "Bills", "Money", "/");
        assert_eq!(d.setting("rules")[1]["folder"], "Money");
        crate::keep::forget(&d, a);
        assert_eq!(d.setting("rules").as_array().unwrap().len(), 2, "rules for a removed account go with it");
    }
}
