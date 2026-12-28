//! Points out senders and links that aren't what they seem. It only ever warns: a message without a
//! warning hasn't been proven genuine, so nothing here says that it has.
use crate::db::Db;
use serde_json::{json, Value};

/// The part of a host name someone had to register: "mail.shop.co.uk" -> "shop.co.uk".
fn site(host: &str) -> String {
    let host = host.trim_end_matches('.').to_lowercase();
    let parts: Vec<&str> = host.split('.').collect();
    let n = parts.len();
    let second = n > 2
        && parts[n - 1].len() == 2
        && ["co", "com", "org", "net", "gov", "edu", "ac", "id", "asn", "ne", "or"].contains(&parts[n - 2]);
    parts[n.saturating_sub(if second { 3 } else { 2 })..].join(".")
}
fn domain(addr: &str) -> String {
    site(addr.rsplit_once('@').map_or("", |x| x.1))
}

/// An address written inside some text, such as a display name.
fn address_in(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || "<>()[]\"',;:".contains(c))
        .find(|w| w.split_once('@').is_some_and(|(a, d)| !a.is_empty() && d.contains('.') && !d.starts_with('.')))
        .map(|w| w.trim_end_matches('.').to_string())
}

/// What is odd about who a message says it's from. Each has a `kind` the window puts into words.
pub fn warnings(db: &Db, m: &Value, reply_to: &str, mine: &[String]) -> Vec<Value> {
    let t = |k: &str| m[k].as_str().unwrap_or_default();
    let (name, addr) = (t("fromName").trim(), t("fromAddr"));
    let mut out = Vec::new();
    if t("auth") == "fail" {
        out.push(json!({"kind": "forged", "addr": addr}));
    }
    if mine.contains(&addr.to_lowercase()) {
        return out;
    }
    if let Some(shown) = address_in(name).filter(|a| domain(a) != domain(addr)) {
        out.push(json!({"kind": "name", "shown": shown, "addr": addr}));
    } else if name.contains(' ') && m["bulk"] == false {
        // Full names only: many people share a first name.
        let (sent, got) = db.known(addr).unwrap_or_default();
        if sent == 0 && got <= 2 {
            if let Some(usual) = db.written_to(name).ok().flatten().filter(|u| !u.eq_ignore_ascii_case(addr)) {
                out.push(json!({"kind": "other", "name": name, "usual": usual, "addr": addr}));
            }
        }
    }
    if !reply_to.is_empty() && m["bulk"] == false && domain(reply_to) != domain(addr) {
        out.push(json!({"kind": "reply", "addr": reply_to}));
    }
    out
}

fn unescape(s: &str) -> String {
    let s = s.replace("&nbsp;", " ").replace("&#160;", " ").replace("&quot;", "\"").replace("&#39;", "'");
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&#64;", "@").replace("&#46;", ".").replace("&amp;", "&")
}
fn host_of(url: &str) -> Option<String> {
    let rest = url.trim().split_once("://").filter(|(s, _)| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"))?.1;
    let host = rest.split(['/', '?', '#', '\\']).next()?;
    // Everything before "@" is a user name, which is a well-known way to fake an address.
    let host = host.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_lowercase())
}
/// The site a link's visible text claims to be, if it reads like an address.
fn claimed(text: &str) -> Option<String> {
    let t = text.trim();
    if t.contains(char::is_whitespace) || t.contains('@') {
        return None;
    }
    if t.contains("://") {
        return host_of(t);
    }
    let host = t.split(['/', '?', '#', ':']).next()?.to_lowercase();
    let known = [
        "com", "org", "net", "au", "uk", "io", "co", "gov", "edu", "nz", "ca", "de", "fr", "es", "it", "nl", "eu", "us", "app",
        "dev", "info", "biz", "me",
    ];
    let last = host.rsplit('.').next()?;
    let good = host.contains('.') && !host.starts_with('.') && host.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-');
    (good && (host.starts_with("www.") || known.contains(&last))).then_some(host)
}

/// Links whose text names one site while they open another: [{"url", "shows", "opens"}].
pub fn false_links(html: &str) -> Vec<Value> {
    let lower = html.to_ascii_lowercase(); // same length, so positions match
    let mut out: Vec<Value> = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<a").map(|i| i + from) {
        from = i + 2;
        if !lower[from..].starts_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        let Some(end) = lower[from..].find('>').map(|e| e + from) else { break };
        let close = lower[end..].find("</a").map_or(html.len(), |c| c + end);
        let tag = &html[from..end];
        let Some(at) = lower[from..end].find("href") else { continue };
        let value = tag[at + 4..].trim_start().strip_prefix('=').unwrap_or("").trim_start();
        let url = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next().unwrap_or(""),
            _ => value.split_ascii_whitespace().next().unwrap_or(""),
        };
        let mut text = String::new();
        let mut inside = false;
        for c in html[end + 1..close.max(end + 1)].chars() {
            match c {
                '<' => inside = true,
                '>' if inside => inside = false,
                c if !inside => text.push(c),
                _ => {}
            }
        }
        from = end + 1;
        let url = unescape(url.trim());
        if let (Some(opens), Some(shows)) = (host_of(&url), claimed(&unescape(&text))) {
            if site(&opens) != site(&shows) && out.len() < 200 {
                out.push(json!({"url": url, "shows": shows, "opens": opens}));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{db, msg};

    #[test]
    fn sites() {
        assert_eq!(site("www.mail.shop.co.uk"), "shop.co.uk");
        assert_eq!(site("a.b.example.com"), "example.com");
        assert_eq!(site("x.com.au"), "x.com.au");
        assert_eq!(site("localhost"), "localhost");
    }

    #[test]
    fn links_that_lie() {
        let f = |h: &str| false_links(h).into_iter().map(|v| v["opens"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(f("<p><A class=x HREF=\"https://evil.ru/a?b=1&amp;c\"> <b>www.bank.com</b> </A>"), ["evil.ru"]);
        assert_eq!(f("<a href='http://bank.com@evil.ru/'>https://bank.com/login</a>"), ["evil.ru"]);
        assert!(f("<a href=https://click.bank.com/x>bank.com</a>").is_empty());
        assert!(f("<a href=\"https://evil.ru\">Click here</a><a href=\"https://x.io\">report.pdf</a>").is_empty());
        assert!(f("<a href=\"https://x.org").is_empty() && f("<abbr>é</abbr><a").is_empty() && f("<a>bank.com</a>").is_empty());
        assert_eq!(false_links("<a href=\"https://e.ru/?a=1&amp;b=2\">bank.com</a>")[0]["url"], "https://e.ru/?a=1&b=2");
    }

    #[test]
    fn senders_that_lie() {
        let (d, a, i, _) = db();
        d.insert(a, i, &[msg(1, None, "hi", false)]).unwrap();
        d.w().execute("INSERT INTO contacts(addr, name, sent) VALUES('sam.lee@work.com', 'Sam Lee', 3)", []).unwrap();
        let w = |name: &str, addr: &str, reply: &str, auth: &str, bulk: bool| {
            let m = json!({"fromName": name, "fromAddr": addr, "bulk": bulk, "auth": auth});
            warnings(&d, &m, reply, &["me@x.org".into()])
                .iter()
                .map(|v| v["kind"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert!(w("Bob", "bob@x.org", "bob@mail.x.org", "", false).is_empty());
        assert_eq!(w("support@bank.com", "x@evil.ru", "", "fail", false), ["forged", "name"]);
        assert_eq!(w("sam lee", "sam@evil.ru", "", "", false), ["other"]);
        assert!(w("Sam Lee", "sam.lee@work.com", "", "", false).is_empty());
        assert_eq!(w("Bob", "bob@x.org", "b@other.net", "", false), ["reply"]);
        assert!(w("Shop", "a@shop.com", "b@helpdesk.net", "", true).is_empty(), "newsletters do this all the time");
        assert!(w("me@old.org", "me@x.org", "", "", false).is_empty());
    }
}
