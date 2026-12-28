//! Other addresses an account can send from. The mail service has to know them; this only fills in "From".
use crate::compose::{self, Draft};
use crate::db::{Account, Db};
use crate::mime;

/// (name, address) of each extra address of an account.
fn of(db: &Db, account: i64) -> Vec<(String, String)> {
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().trim().to_string();
    let all = db.setting("aliases");
    let list = all[account.to_string()].as_array().cloned().unwrap_or_default();
    list.iter()
        .map(|a| (text(&a["name"]), text(&a["addr"])))
        .filter(|(_, a)| compose::addresses(a).is_ok_and(|l| l.len() == 1 && l[0].1 == *a))
        .collect()
}

/// Who a message comes from: (name, address).
pub fn sender(db: &Db, a: &Account, d: &Draft) -> Result<(String, String), String> {
    if d.from.is_empty() || d.from.eq_ignore_ascii_case(&a.email) {
        return Ok((a.name.clone(), a.email.clone()));
    }
    let found = of(db, a.id).into_iter().find(|x| x.1.eq_ignore_ascii_case(&d.from));
    let (name, addr) = found.ok_or_else(|| format!("{} is no longer one of your addresses. Pick another under From.", d.from))?;
    Ok((if name.is_empty() { a.name.clone() } else { name }, addr))
}

/// Every address that is yours, in lower case.
pub fn mine(db: &Db) -> Vec<String> {
    let mut out = Vec::new();
    for a in db.accounts().unwrap_or_default() {
        out.push(a.email.to_lowercase());
        out.extend(of(db, a.id).into_iter().map(|x| x.1.to_lowercase()));
    }
    out
}

/// The extra address of this account a message was sent to, if it wasn't its main one.
pub fn addressed(db: &Db, account: i64, email: &str, recipients: &str) -> String {
    let to = compose::addresses(recipients).unwrap_or_default();
    let has = |x: &str| to.iter().any(|t| t.1.eq_ignore_ascii_case(x));
    if has(email) {
        return String::new();
    }
    of(db, account).into_iter().map(|a| a.1).find(|a| has(a)).unwrap_or_default()
}

/// Turns a message from the server's Drafts folder back into one that can be edited. Files and
/// pictures are handed over separately, because they first need a place on this PC.
pub fn reopen(db: &Db, account: &Account, raw: &[u8]) -> (Draft, mime::Parts) {
    let (mut d, parts) = mime::draft(raw);
    d.account = account.id;
    let known = of(db, account.id).iter().any(|a| a.1.eq_ignore_ascii_case(&d.from));
    if !known {
        d.from.clear();
    }
    (d, parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_configured_addresses_can_send() {
        let (db, id, ..) = crate::db::tests::db();
        let a = db.accounts().unwrap().remove(0);
        let from = |f: &str| sender(&db, &a, &Draft { from: f.into(), ..Default::default() });
        assert_eq!(from("").unwrap().1, "a@x.org");
        assert!(from("shop@x.org").is_err());
        db.save_settings(&json!({"aliases": {id.to_string(): [{"name": "", "addr": "Shop@x.org"}, {"name": "x", "addr": "bad\r\nBcc: z@z.org"}]}}))
            .unwrap();
        assert_eq!(from("shop@x.org").unwrap(), ("A".into(), "Shop@x.org".into()));
        assert_eq!(mine(&db), ["a@x.org", "shop@x.org"]);
        assert_eq!(addressed(&db, id, "a@x.org", "Me <shop@x.org>"), "Shop@x.org");
        assert_eq!(addressed(&db, id, "a@x.org", "shop@x.org, a@x.org"), "");
    }
}
