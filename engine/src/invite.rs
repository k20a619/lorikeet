//! Calendar invitations: reads the event in a message and writes the answer to it.
use mail_parser::MessageParser;
use serde_json::{json, Value};

/// One line of the calendar format: NAME;KEY=VALUE:content
struct Line {
    name: String,
    keys: Vec<(String, String)>,
    value: String,
    raw: String,
}
impl Line {
    fn key(&self, k: &str) -> &str {
        self.keys.iter().find(|x| x.0 == k).map_or("", |x| &x.1)
    }
}

fn lines(ics: &str) -> Vec<Line> {
    let whole = ics.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    let mut out = Vec::new();
    for l in whole.lines().take(20_000) {
        // Colons and semicolons inside quotes don't separate anything.
        let (mut quoted, mut cuts, mut end) = (false, vec![], None);
        for (i, c) in l.char_indices() {
            match c {
                '"' => quoted = !quoted,
                ';' if !quoted => cuts.push(i),
                ':' if !quoted => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let Some(end) = end else { continue };
        let mut parts = Vec::new();
        let mut from = 0;
        for c in cuts.into_iter().chain([end]) {
            parts.push(&l[from..c]);
            from = c + 1;
        }
        let keys =
            parts[1..].iter().filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_uppercase(), v.trim_matches('"').to_string()));
        out.push(Line {
            name: parts[0].to_uppercase(),
            keys: keys.collect(),
            value: l[end + 1..].trim().to_string(),
            raw: l.to_string(),
        });
    }
    out
}
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match (c, c == '\\') {
            (_, true) => match it.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(x) => out.push(x),
                None => {}
            },
            (c, _) => out.push(c),
        }
    }
    out
}
fn address(l: &Line) -> String {
    let v = &l.value;
    let a = v.get(..7).filter(|p| p.eq_ignore_ascii_case("mailto:")).map_or(v.as_str(), |_| &v[7..]);
    if a.contains('@') {
        a.trim().to_string()
    } else {
        l.key("EMAIL").to_string()
    }
}

/// The calendar part of a message.
pub fn find(raw: &[u8]) -> Option<String> {
    let m = MessageParser::default().parse(raw)?;
    let part = m.parts().find(|p| p.is_content_type("text", "calendar") || p.is_content_type("application", "ics"))?;
    let text = part.text().map(|t| t.into_owned()).unwrap_or_else(|| String::from_utf8_lossy(&part.decoded()).into_owned());
    text.contains("BEGIN:VEVENT").then_some(text)
}

/// The first event: the lines of its own, without the ones of nested alarms.
fn event(all: &[Line]) -> Vec<&Line> {
    let (mut inside, mut nested, mut out) = (false, 0, Vec::new());
    for l in all {
        match (l.name.as_str(), l.value.to_uppercase().as_str()) {
            ("BEGIN", "VEVENT") => inside = true,
            ("END", "VEVENT") if inside => break,
            ("BEGIN", _) if inside => nested += 1,
            ("END", _) if inside => nested -= 1,
            _ if inside && nested == 0 => out.push(l),
            _ => {}
        }
    }
    out
}

/// What the window shows. Times stay as written, with their zone, because the window knows the zones.
pub fn read(ics: &str, mine: &[String]) -> Value {
    let all = lines(ics);
    let e = event(&all);
    let get = |n: &str| e.iter().find(|l| l.name == n).copied();
    let text = |n: &str| get(n).map(|l| plain(&l.value)).unwrap_or_default();
    let time = |n: &str| get(n).map(|l| json!({"value": l.value, "zone": l.key("TZID")}));
    let method = all.iter().find(|l| l.name == "METHOD").map(|l| l.value.to_uppercase()).unwrap_or_default();
    let guests: Vec<Value> = e
        .iter()
        .filter(|l| l.name == "ATTENDEE")
        .take(200)
        .map(|l| json!({"addr": address(l), "name": l.key("CN"), "answer": l.key("PARTSTAT").to_uppercase()}))
        .collect();
    let me = guests.iter().find(|g| mine.contains(&g["addr"].as_str().unwrap_or_default().to_lowercase())).cloned();
    json!({
        "method": method, "title": text("SUMMARY"), "place": text("LOCATION"), "notes": text("DESCRIPTION").chars().take(2000).collect::<String>(),
        "start": time("DTSTART"), "end": time("DTEND"), "lasts": text("DURATION"), "repeats": get("RRULE").is_some(),
        "cancelled": method == "CANCEL" || text("STATUS").eq_ignore_ascii_case("CANCELLED"),
        "organizer": get("ORGANIZER").map(|l| json!({"addr": address(l), "name": l.key("CN")})),
        "guests": guests, "me": me,
        // An answer needs somewhere to go and someone who was asked.
        "canAnswer": method == "REQUEST" && get("ORGANIZER").is_some_and(|l| address(l).contains('@')) && me.is_some(),
    })
}

/// The calendar text of an answer: ACCEPTED, TENTATIVE or DECLINED.
pub fn answer(ics: &str, me: &str, name: &str, how: &str, now: i64) -> Option<String> {
    let all = lines(ics);
    let e = event(&all);
    let d = mail_parser::DateTime::from_timestamp(now);
    let mut out =
        vec!["BEGIN:VCALENDAR".to_string(), "PRODID:-//Lorikeet//Mail//EN".into(), "VERSION:2.0".into(), "METHOD:REPLY".into()];
    // The zone's rules have to come along, or the times in the answer mean nothing.
    let mut zone = false;
    for l in &all {
        let v = l.value.to_uppercase();
        zone |= l.name == "BEGIN" && v == "VTIMEZONE";
        if zone {
            out.push(l.raw.clone());
        }
        zone &= !(l.name == "END" && v == "VTIMEZONE");
    }
    out.push("BEGIN:VEVENT".into());
    e.iter().find(|l| l.name == "UID")?;
    for l in e.iter().filter(|l| {
        ["UID", "SEQUENCE", "ORGANIZER", "DTSTART", "DTEND", "DURATION", "SUMMARY", "RECURRENCE-ID"].contains(&l.name.as_str())
    }) {
        out.push(l.raw.clone());
    }
    out.push(format!("DTSTAMP:{:04}{:02}{:02}T{:02}{:02}{:02}Z", d.year, d.month, d.day, d.hour, d.minute, d.second));
    let name: String = name.chars().filter(|c| !c.is_control() && *c != '"').collect();
    let name = if name.is_empty() { String::new() } else { format!(";CN=\"{name}\"") };
    out.push(format!("ATTENDEE;PARTSTAT={how}{name}:mailto:{me}"));
    out.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
    Some(out.iter().map(|l| fold(l)).collect())
}
/// Lines may be 75 bytes long at most; the rest goes on the next line after a space.
fn fold(l: &str) -> String {
    let (mut out, mut n) = (String::new(), 0);
    for c in l.chars() {
        if n + c.len_utf8() > 74 {
            out.push_str("\r\n ");
            n = 1;
        }
        out.push(c);
        n += c.len_utf8();
    }
    out + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    const ICS: &str = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:Australia/Sydney\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
BEGIN:VEVENT\r\nUID:u1@x\r\nSEQUENCE:2\r\nSUMMARY:Lunch\\, then a\r\n  walk\r\nDTSTART;TZID=Australia/Sydney:20270105T120000\r\nDTEND;TZID=Australia/Sydney:20270105T130000\r\n\
ORGANIZER;CN=\"Lee: Sam\":mailto:sam@x.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;CN=Me:MAILTO:Me@x.org\r\nBEGIN:VALARM\r\nDESCRIPTION:Beep\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn reads_an_invitation() {
        let v = read(ICS, &["me@x.org".into()]);
        assert_eq!((v["title"].as_str(), v["notes"].as_str()), (Some("Lunch, then a walk"), Some("")));
        assert_eq!(v["start"], json!({"value": "20270105T120000", "zone": "Australia/Sydney"}));
        assert_eq!(v["organizer"], json!({"addr": "sam@x.org", "name": "Lee: Sam"}));
        assert_eq!((v["canAnswer"].as_bool(), v["me"]["answer"].as_str()), (Some(true), Some("NEEDS-ACTION")));
        assert_eq!(read(ICS, &[])["canAnswer"], false, "nobody here was invited");
        let raw = format!("Subject: x\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\nContent-Type: text/calendar; method=REQUEST; charset=utf-8\r\n\r\n{ICS}\r\n--b--\r\n");
        assert!(find(raw.as_bytes()).unwrap().contains("UID:u1@x"));
        let b = crate::mime::body(raw.as_bytes());
        assert!(
            b.text.trim() == "hi" && b.attachments.iter().any(|a| a.mime == "text/calendar"),
            "{:?} {:?}",
            b.text,
            b.attachments
        );
        assert!(find(b"Subject: x\r\n\r\nhi").is_none());
    }

    #[test]
    fn answers_it() {
        let a = answer(ICS, "me@x.org", "Me \"M\" é", "ACCEPTED", 1798153200).unwrap();
        for want in [
            "METHOD:REPLY",
            "UID:u1@x",
            "SEQUENCE:2",
            "TZID:Australia/Sydney",
            "ATTENDEE;PARTSTAT=ACCEPTED;CN=\"Me M é\":mailto:me@x.org",
            "DTSTAMP:20261224T230000Z",
        ] {
            assert!(a.contains(want), "{want} missing in {a}");
        }
        assert!(a.lines().all(|l| l.len() <= 75) && !a.contains("VALARM"));
        assert!(answer("BEGIN:VEVENT\nEND:VEVENT", "a@b.c", "", "ACCEPTED", 0).is_none());
    }
}
