//! How much of each account stays on this PC: which messages keep their text, and whether their
//! attachments are saved too. Senders, subjects and dates are always kept.
use crate::db::{Db, Folder};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// Larger messages are normally downloaded only when they're opened.
const USUAL_MAX: i64 = 1 << 20;
const LARGEST: i64 = 100 << 20;
/// How many of the newest messages per folder keep their text when nothing else was chosen.
const NEWEST: i64 = 5000;
/// Google blocks an account for a while after about 2.5 GB in a day, so catching up stays well below.
const GMAIL_DAILY: i64 = 1_000_000_000;
const DAY: i64 = 86_400;

#[derive(Clone, Copy)]
pub struct Rule {
    pub since: i64,
    pub newest: i64,
    pub max_size: i64,
    pub files: bool,
}
impl Rule {
    pub fn first(self, n: i64) -> Rule {
        Rule { newest: self.newest.min(n), ..self }
    }
    /// Mail outgrows a limit in months or years by itself.
    pub fn ages(&self) -> bool {
        self.since > 0
    }
}

pub fn rule(db: &Db, account: i64) -> Rule {
    let id = account.to_string();
    let files = db.setting("keepFiles")[&id].as_bool().unwrap_or(false);
    let (since, newest, all) = match db.setting("keep")[&id].as_str() {
        Some("3months") => (crate::view::now() - 92 * DAY, i64::MAX, false),
        Some("year") => (crate::view::now() - 366 * DAY, i64::MAX, false),
        Some("all") => (0, i64::MAX, true),
        _ => (0, NEWEST, false),
    };
    Rule { since, newest, max_size: if all || files { LARGEST } else { USUAL_MAX }, files }
}

pub fn choose(db: &Db, account: i64, keep: Option<&str>, files: Option<bool>) -> Result<(), String> {
    let id = account.to_string();
    let mut values = json!({});
    if let Some(k) = keep {
        if !["3months", "year", "newest", "all"].contains(&k) {
            return Err("Unknown choice.".into());
        }
        values["keep"] = with(db.setting("keep"), &id, json!(k));
    }
    if let Some(f) = files {
        values["keepFiles"] = with(db.setting("keepFiles"), &id, json!(f));
    }
    db.save_settings(&values).map_err(|e| e.to_string())
}
/// A later account may get the same number, and must not inherit these choices.
pub fn forget(db: &Db, account: i64) {
    let id = account.to_string();
    let mut values = json!({});
    for key in ["keep", "keepFiles", "aliases", "signatures"] {
        values[key] = with(db.setting(key), &id, Value::Null);
    }
    let mut rules = db.setting("rules");
    if let Some(r) = rules.as_array_mut() {
        r.retain(|r| r["account"].as_i64() != Some(account));
        values["rules"] = rules;
    }
    let _ = db.save_settings(&values);
    sweep(account, &HashSet::new());
}
fn with(old: Value, id: &str, v: Value) -> Value {
    let mut o = old.as_object().cloned().unwrap_or_default();
    if v.is_null() {
        o.remove(id);
    } else {
        o.insert(id.into(), v);
    }
    Value::Object(o)
}

/// Bytes this account may still download today while catching up.
pub fn left_today(db: &Db, account: i64, gmail: bool) -> i64 {
    let test =
        if cfg!(feature = "testing") { std::env::var("LORIKEET_TEST_DAILY").ok().and_then(|v| v.parse().ok()) } else { None };
    let Some(limit) = test.or(gmail.then_some(GMAIL_DAILY)) else { return i64::MAX };
    let v = db.setting(&format!("fetched{account}"));
    limit - if v["day"] == crate::view::now() / DAY { v["bytes"].as_i64().unwrap_or(0) } else { 0 }
}
pub fn spent(db: &Db, account: i64, bytes: i64) {
    let (key, day) = (format!("fetched{account}"), crate::view::now() / DAY);
    let v = db.setting(&key);
    let before = if v["day"] == day { v["bytes"].as_i64().unwrap_or(0) } else { 0 };
    let _ = db.save_settings(&json!({key: {"day": day, "bytes": before + bytes}}));
}

// ---- whole messages, for their attachments

fn dir() -> PathBuf {
    crate::data_dir().join("mail")
}
/// The date and size are in the name because message numbers can be used again.
pub fn file_name(account: i64, id: i64, date: i64, size: i64) -> String {
    format!("{account}-{id}-{date}-{size}.eml")
}
pub fn has(name: &str) -> bool {
    dir().join(name).exists()
}
pub fn read(name: &str) -> Option<Vec<u8>> {
    std::fs::read(dir().join(name)).ok()
}
pub fn write(name: &str, raw: &[u8]) -> std::io::Result<()> {
    let d = dir();
    if !d.is_dir() {
        std::fs::create_dir_all(&d)?;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
    }
    let part = d.join(format!("{name}.part"));
    std::fs::write(&part, raw)?;
    std::fs::rename(part, d.join(name))
}
fn files_of(account: i64) -> impl Iterator<Item = std::fs::DirEntry> {
    let start = format!("{account}-");
    std::fs::read_dir(dir()).into_iter().flatten().flatten().filter(move |e| e.file_name().to_string_lossy().starts_with(&start))
}
/// Deletes this account's saved messages except the named ones.
fn sweep(account: i64, wanted: &HashSet<String>) {
    for e in files_of(account) {
        if !wanted.contains(e.file_name().to_string_lossy().as_ref()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Folders whose mail is downloaded ahead of time.
pub fn counts(f: &Folder) -> bool {
    !matches!(f.role.as_str(), "spam" | "trash")
}

/// Clears what the rule no longer keeps. Returns how many messages lost their saved text.
pub fn trim(db: &Db, account: i64, r: Rule) -> rusqlite::Result<usize> {
    let mut wanted = HashSet::new();
    for f in db.folders(account)?.iter().filter(|f| counts(f)) {
        wanted.extend(db.in_range(f.id, r)?);
    }
    let gone: Vec<i64> = db.with_body(account)?.into_iter().filter(|id| !wanted.contains(id)).collect();
    // In small steps, so archiving and reading never wait long.
    for part in gone.chunks(200) {
        db.drop_bodies(part)?;
    }
    let names = if r.files {
        db.file_names(account)?.into_iter().filter(|(id, _)| wanted.contains(id)).map(|(_, n)| n).collect()
    } else {
        HashSet::new()
    };
    sweep(account, &names);
    Ok(gone.len())
}

pub fn storage(db: &Db, account: i64, gmail: bool) -> rusqlite::Result<Value> {
    let r = rule(db, account);
    let mut left = HashSet::new();
    for f in db.folders(account)?.iter().filter(|f| counts(f)) {
        left.extend(db.to_download(account, f.id, r)?.into_iter().map(|m| m.id));
    }
    let (messages, with_text, text) = db.text_size(account)?;
    let (n, bytes) = files_of(account).filter_map(|e| e.metadata().ok()).fold((0, 0), |(n, b), m| (n + 1, b + m.len()));
    Ok(json!({"messages": messages, "withText": with_text, "textBytes": text, "files": n, "fileBytes": bytes,
        "left": left.len(), "tomorrow": !left.is_empty() && left_today(db, account, gmail) <= 0}))
}
