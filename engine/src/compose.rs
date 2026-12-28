//! Builds outgoing messages, replies and forwards.
use mail_builder::{headers::content_type::ContentType, mime::MimePart, MessageBuilder};
use mail_parser::HeaderForm;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_FILES: u64 = 18 << 20; // Gmail allows 25 MB after encoding

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Draft {
    pub account: i64,
    /// One of the account's other addresses to send from. Empty means its own.
    pub from: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    /// What was written, as plain text.
    pub body: String,
    /// The same with formatting, from the message box. Empty means the plain text is formatted lightly.
    pub html: String,
    /// The earlier message under a reply or forward, kept apart from what was written.
    pub quote: String,
    pub in_reply_to: String,
    pub references: String,
    pub files: Vec<String>,
    /// Days to wait for an answer before a reminder; 0 means no reminder.
    pub remind_days: i64,
    /// An answer to an invitation, in the calendar format other mail apps read.
    pub calendar: String,
}

pub fn addresses(s: &str) -> Result<Vec<(String, String)>, String> {
    let clean: String = s.chars().map(|c| if c.is_control() || c == ';' { ',' } else { c }).collect();
    if clean.trim_matches([',', ' ']).is_empty() {
        return Ok(vec![]);
    }
    let raw = format!(" {}\r\n", clean.trim_matches([',', ' ']));
    let parsed = HeaderForm::Addresses.parse(raw.as_bytes());
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(list) = parsed.value().as_address() {
        for m in list.mailboxes() {
            let addr = m.address().unwrap_or_default().trim().to_string();
            let ok = addr.split_once('@').is_some_and(|(a, d)| !a.is_empty() && d.contains('.') || d == "localhost")
                && !addr.contains([' ', '<', '>', '"', ','])
                && addr.is_ascii();
            if !ok {
                return Err(format!(
                    "\"{}\" isn't a complete email address.",
                    if addr.is_empty() { m.name().unwrap_or(s) } else { &addr }
                ));
            }
            if !out.iter().any(|o| o.1.eq_ignore_ascii_case(&addr)) {
                out.push((m.name().unwrap_or_default().to_string(), addr));
            }
        }
    }
    if out.is_empty() {
        Err(format!("\"{}\" isn't a complete email address.", s.trim()))
    } else {
        Ok(out)
    }
}

pub struct Ready {
    pub recipients: Vec<String>,
    pub message_id: String,
    pub raw: Vec<u8>,
}

/// A new Message-ID for mail from this address.
pub fn new_id(from: &str) -> Result<String, String> {
    let mut seed = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut seed))
        .map_err(|e| e.to_string())?;
    let domain = from.rsplit('@').next().unwrap_or("localhost");
    Ok(format!("{}@{domain}", seed.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

pub fn build(d: &Draft, from_name: &str, from: &str) -> Result<Ready, String> {
    let (to, cc, bcc) = (addresses(&d.to)?, addresses(&d.cc)?, addresses(&d.bcc)?);
    let mut recipients: Vec<String> = Vec::new();
    for (_, a) in to.iter().chain(&cc).chain(&bcc) {
        if !recipients.iter().any(|r| r.eq_ignore_ascii_case(a)) {
            recipients.push(a.clone());
        }
    }
    if recipients.is_empty() {
        return Err("Add at least one recipient.".into());
    }
    let message_id = new_id(from)?;
    let raw = write(d, from_name, from, &message_id, to, cc)?;
    Ok(Ready { recipients, message_id, raw })
}

/// An unfinished message for the server's Drafts folder. Half-typed addresses are left out.
pub fn unfinished(d: &Draft, from_name: &str, from: &str, message_id: &str) -> Result<Vec<u8>, String> {
    let known = |s: &str| {
        addresses(s).unwrap_or_else(|_| s.split([',', ';']).filter_map(|p| addresses(p).ok()).flatten().collect::<Vec<_>>())
    };
    let raw = write(d, from_name, from, message_id, known(&d.to), known(&d.cc))?;
    let bcc: Vec<String> = known(&d.bcc).into_iter().map(|a| a.1).collect();
    with_bcc(&raw, &bcc.join(", "))
}

type People = Vec<(String, String)>;
fn write(d: &Draft, from_name: &str, from: &str, message_id: &str, to: People, cc: People) -> Result<Vec<u8>, String> {
    let one_line = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    let mut m = MessageBuilder::new()
        .from((one_line(from_name), from.to_string()))
        .message_id(message_id.to_string())
        .subject(one_line(d.subject.trim()));
    let text = plain(&if d.quote.is_empty() { d.body.clone() } else { format!("{}\n\n{}", d.body.trim_end(), d.quote) });
    let mut html = page(d);
    if !to.is_empty() {
        m = m.to(to);
    }
    // Bcc recipients are only named to the server, never in the message.
    if !cc.is_empty() {
        m = m.cc(cc);
    }
    if !d.in_reply_to.is_empty() {
        m = m.in_reply_to(d.in_reply_to.clone());
        let refs: Vec<String> = d.references.split_whitespace().map(str::to_string).collect();
        m = m.references(if refs.is_empty() { vec![d.in_reply_to.clone()] } else { refs });
    }
    let mut total = 0;
    let mut read = |p: &Path| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let data = std::fs::read(p).map_err(|_| format!("\"{name}\" can't be read any more."))?;
        total += data.len() as u64;
        if total > MAX_FILES {
            return Err("The attachments and pictures are over 18 MB, which most mail servers refuse.".to_string());
        }
        Ok((name, data))
    };
    // Pictures in the text travel beside the HTML, which names them by an ID.
    let mut shown = Vec::new();
    for (n, (src, path)) in pictures(&d.html).into_iter().enumerate() {
        let (name, data) = read(&path)?;
        let cid = format!("picture{n}.{message_id}");
        html = html.replace(&format!("src=\"{src}\""), &format!("src=\"cid:{cid}\""));
        shown.push(MimePart::new(mime_type(&name), data).inline().cid(cid));
    }
    let mut body = MimePart::new("text/html", html);
    if !shown.is_empty() {
        shown.insert(0, body);
        body = MimePart::new("multipart/related", shown);
    }
    let mut versions = vec![MimePart::new("text/plain", text), body];
    if !d.calendar.is_empty() {
        versions.push(MimePart::new(ContentType::new("text/calendar").attribute("method", "REPLY"), d.calendar.as_str()));
    }
    body = MimePart::new("multipart/alternative", versions);
    if !d.files.is_empty() {
        let mut parts = vec![body];
        for f in &d.files {
            let (name, data) = read(Path::new(f))?;
            parts.push(MimePart::new(mime_type(&name), data).attachment(name));
        }
        body = MimePart::new("multipart/mixed", parts);
    }
    m = m.body(body);
    m.write_to_vec().map_err(|e| e.to_string())
}

/// For services that read the recipients from the message itself. They remove this line before delivery.
pub fn with_bcc(raw: &[u8], bcc: &str) -> Result<Vec<u8>, String> {
    let list: Vec<String> = addresses(bcc)?.into_iter().map(|(_, a)| format!("<{a}>")).collect();
    if list.is_empty() {
        return Ok(raw.to_vec());
    }
    let mut out = format!("Bcc: {}\r\n", list.join(",\r\n ")).into_bytes();
    out.extend_from_slice(raw);
    Ok(out)
}

/// Copies attachments next to the draft, so moving or deleting the original changes nothing.
pub fn keep_files(files: &[String], dir: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for f in files {
        let p = PathBuf::from(f);
        if p.starts_with(dir) {
            out.push(f.clone());
            continue;
        }
        let name = crate::mime::safe_name(&p.file_name().unwrap_or_default().to_string_lossy());
        let meta = std::fs::metadata(&p).map_err(|_| format!("\"{name}\" can't be opened."))?;
        if !meta.is_file() {
            return Err(format!("\"{name}\" is a folder. Attach files instead."));
        }
        if meta.len() > MAX_FILES {
            return Err(format!("\"{name}\" is over 18 MB, which most mail servers refuse."));
        }
        let slot = (0..).map(|n| dir.join(n.to_string())).find(|d| !d.exists()).unwrap();
        std::fs::create_dir_all(&slot).map_err(|e| e.to_string())?;
        std::fs::copy(&p, slot.join(&name)).map_err(|e| e.to_string())?;
        out.push(slot.join(&name).to_string_lossy().into_owned());
    }
    Ok(out)
}

/// The pictures inside a message being written: how the HTML names each one, and its file.
pub fn pictures(html: &str) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for part in html.split("<img src=\"").skip(1) {
        let src = part.split('"').next().unwrap_or_default();
        if let (Some(path), false) = (src.strip_prefix("file://"), out.iter().any(|o| o.0 == src)) {
            out.push((src.to_string(), PathBuf::from(unescape(&path.replace("&amp;", "&")))));
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(c)) => {
                out.push(c);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn is_picture(path: &str) -> bool {
    mime_type(path).starts_with("image/")
}

pub fn mime_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "txt" | "md" | "log" => "text/plain",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn plain(body: &str) -> String {
    body.replace("\r\n", "\n")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Bold, italics and links inside one line that is already escaped.
fn inline(s: &str) -> String {
    let mut words = Vec::new();
    for w in s.split(' ') {
        let end = w.trim_end_matches(['.', ',', ')', '!', '?', ';', ':']);
        if (end.starts_with("https://") || end.starts_with("http://")) && end.len() > 10 {
            words.push(format!("<a href=\"{end}\">{end}</a>{}", &w[end.len()..]));
        } else {
            words.push(w.to_string());
        }
    }
    let mut out = words.join(" ");
    for (mark, tag) in [("**", "b"), ("*", "i")] {
        let mut from = 0;
        while let Some(a) = out[from..].find(mark).map(|i| i + from) {
            let start = a + mark.len();
            let Some(len) = out[start..].find(mark) else { break };
            let inner = out[start..start + len].to_string();
            // "2 * 3 * 4" is arithmetic, not emphasis.
            if inner.is_empty() || inner.starts_with(' ') || inner.ends_with(' ') || inner.contains("://") {
                from = start;
                continue;
            }
            let new = format!("<{tag}>{inner}</{tag}>");
            out.replace_range(a..start + len + mark.len(), &new);
            from = a + new.len();
        }
    }
    out
}

fn page(d: &Draft) -> String {
    let mut out = String::from("<div style=\"font-family:sans-serif;font-size:14px;line-height:1.4\">");
    out.push_str(&if d.html.is_empty() { html(&d.body) } else { d.html.clone() });
    if !d.quote.is_empty() {
        out.push_str("<br>\n");
        out.push_str(&html(&d.quote));
    }
    out.push_str("</div>");
    out
}

/// Light formatting: **bold**, *italic*, links, "- " lists and quoted replies.
fn html(body: &str) -> String {
    let mut out = String::new();
    let (mut depth, mut list) = (0usize, false);
    for line in plain(body).lines() {
        let mut rest = line;
        let mut level = 0;
        while let Some(r) = rest.strip_prefix('>') {
            level += 1;
            rest = r.strip_prefix(' ').unwrap_or(r);
        }
        let item = rest.strip_prefix("- ");
        if list && (item.is_none() || level != depth) {
            out.push_str("</ul>");
            list = false;
        }
        while depth < level {
            out.push_str("<blockquote style=\"margin:0 0 0 8px;padding-left:12px;border-left:2px solid #bbb;color:#555\">");
            depth += 1;
        }
        while depth > level {
            out.push_str("</blockquote>");
            depth -= 1;
        }
        if let Some(i) = item {
            if !list {
                out.push_str("<ul>");
                list = true;
            }
            out.push_str(&format!("<li>{}</li>", inline(&escape(i))));
        } else {
            out.push_str(&inline(&escape(rest)));
            out.push_str("<br>\n");
        }
    }
    if list {
        out.push_str("</ul>");
    }
    out.push_str(&"</blockquote>".repeat(depth));
    out
}

pub fn quote(text: &str) -> String {
    text.trim_end()
        .lines()
        .map(|l| if l.is_empty() || l.starts_with('>') { format!(">{l}") } else { format!("> {l}") })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn prefixed(prefix: &str, subject: &str) -> String {
    let has = subject.get(..prefix.len()).is_some_and(|s| s.eq_ignore_ascii_case(prefix));
    if has {
        subject.to_string()
    } else {
        format!("{prefix} {subject}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_recipients_for_outlook() {
        assert_eq!(with_bcc(b"To: a@x", "").unwrap(), b"To: a@x");
        assert_eq!(with_bcc(b"To: a@x", "Bo <b@x.org>, c@x.org").unwrap(), b"Bcc: <b@x.org>,\r\n <c@x.org>\r\nTo: a@x");
    }
    #[test]
    fn addresses_are_checked() {
        let a = addresses("Zoë B <zoe@x.org>, sam@y.org; ZOE@x.org").unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(a[0], ("Zoë B".into(), "zoe@x.org".into()));
        assert!(addresses("sam").is_err());
        assert!(addresses("sam@y.org, bob").is_err());
        assert!(addresses(" , ").unwrap().is_empty());
        assert!(addresses("a@b.org\r\nBcc: evil@z.org").map_or(true, |v| v.iter().all(|a| !a.1.contains(['\r', '\n']))));
    }
    #[test]
    fn builds_a_threaded_reply_without_naming_bcc() {
        let d = Draft {
            to: "Bob <bob@x.org>".into(),
            bcc: "secret@z.org".into(),
            subject: "Re: Hi\r\nX-Evil: 1".into(),
            body: "Hello **there** <b>\n> old".into(),
            in_reply_to: "a@b".into(),
            references: "r@b a@b".into(),
            ..Default::default()
        };
        let r = build(&d, "Me", "me@x.org").unwrap();
        let t = String::from_utf8(r.raw).unwrap();
        assert_eq!(r.recipients, ["bob@x.org", "secret@z.org"]);
        assert!(!t.contains("secret@z.org") && !t.contains("\nX-Evil"), "{t}");
        assert!(t.contains("In-Reply-To: <a@b>") && t.contains("<r@b>"), "{t}");
    }
    #[test]
    fn unfinished_messages_keep_what_is_known() {
        let d = Draft { to: "bob@x.org, sa".into(), bcc: "z@x.org".into(), subject: "Half".into(), ..Default::default() };
        let t = String::from_utf8(unfinished(&d, "Me", "me@x.org", "id@x.org").unwrap()).unwrap();
        assert!(t.contains("bob@x.org") && t.contains("Bcc: <z@x.org>") && t.contains("Message-ID: <id@x.org>"), "{t}");
        assert!(unfinished(&Draft::default(), "", "me@x.org", "id@x.org").is_ok());
        let d = Draft { to: "b@x.org".into(), calendar: "BEGIN:VCALENDAR".into(), ..Default::default() };
        let t = String::from_utf8(build(&d, "Me", "me@x.org").unwrap().raw).unwrap();
        assert!(t.contains("text/calendar; method=\"REPLY\"") || t.contains("text/calendar; method=REPLY"), "{t}");
    }
    #[test]
    fn formatted_text_and_the_earlier_message_go_out_together() {
        let d = Draft {
            to: "b@x.org".into(),
            body: "Hi Bo\n".into(),
            html: "<div>Hi <b>Bo</b></div>".into(),
            quote: "On Monday, Bo wrote:\n> <old>".into(),
            ..Default::default()
        };
        let p = page(&d);
        assert!(p.contains("Hi <b>Bo</b>") && p.contains("<blockquote") && p.contains("&lt;old&gt;"), "{p}");
        let t = String::from_utf8(build(&d, "Me", "me@x.org").unwrap().raw).unwrap().replace('\r', "");
        assert!(t.contains("Hi Bo\n\nOn Monday, Bo wrote:\n> <old>"), "{t}");
    }
    #[test]
    fn pictures_in_the_text_are_sent_with_it() {
        let dir = std::env::temp_dir().join(format!("lorikeet-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("My cat & dog.png");
        std::fs::write(&file, b"not really a picture").unwrap();
        let src = format!("file://{}/My%20cat%20&amp;%20dog.png", dir.display());
        let mut d = Draft {
            to: "b@x.org".into(),
            body: "[cat]".into(),
            html: format!("<div><img src=\"{src}\" width=\"5\"></div>"),
            ..Default::default()
        };
        assert_eq!(pictures(&d.html), [(src, file.clone())]);
        let sent = |d: &Draft| String::from_utf8(build(d, "Me", "me@x.org").unwrap().raw).unwrap();
        let t = sent(&d);
        assert!(
            t.contains("multipart/related")
                && t.contains("cid:picture0.")
                && t.contains("Content-ID: <picture0.")
                && !t.contains("file://")
                && !t.contains("multipart/mixed"),
            "{t}"
        );
        d.files = vec![file.to_string_lossy().into_owned()];
        assert!(sent(&d).contains("multipart/mixed"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(build(&d, "Me", "me@x.org").is_err(), "a missing picture is reported");
    }
    #[test]
    fn formatting() {
        let h = html("**a** *b* 2 * 3 * 4\n- x\n- y\nsee https://e.org/a?b=1&c=2.\n> q <s>\n>> deep");
        for want in [
            "<b>a</b> <i>b</i> 2 * 3 * 4",
            "<ul><li>x</li><li>y</li></ul>",
            "<a href=\"https://e.org/a?b=1&amp;c=2\">",
            "q &lt;s&gt;",
        ] {
            assert!(h.contains(want), "{want} missing in {h}");
        }
        assert_eq!(h.matches("<blockquote").count(), h.matches("</blockquote>").count());
        assert_eq!(quote("a\n\n> b"), "> a\n>\n>> b");
        assert_eq!(prefixed("Re:", "RE: x"), "RE: x");
    }
}
