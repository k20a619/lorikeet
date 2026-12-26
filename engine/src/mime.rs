//! Turns raw messages into what the store and the window need.
use base64::Engine;
use mail_parser::{MessageParser, MessagePart};
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone)]
pub struct Head {
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to: String,
    pub message_id: String,
    pub date: i64,
    pub reply_to: String,
    /// Ids of earlier messages in the conversation, oldest first.
    pub refs: Vec<String>,
    /// The raw List-Unsubscribe value, prefixed with "post " when one click is enough.
    pub unsubscribe: String,
    /// Newsletters, lists and automatic mail.
    pub bulk: bool,
}

/// One header's unfolded value from a raw header block.
fn raw_header(raw: &str, name: &str) -> String {
    let mut out: Option<String> = None;
    for line in raw.lines() {
        match &mut out {
            Some(v) if line.starts_with([' ', '\t']) => {
                v.push(' ');
                v.push_str(line.trim());
            }
            Some(_) => break,
            None => {
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case(name) {
                        out = Some(v.trim().to_string());
                    }
                }
            }
        }
    }
    out.unwrap_or_default()
}

fn ids(s: &str) -> Vec<String> {
    s.split('<')
        .skip(1)
        .filter_map(|p| p.split_once('>'))
        .map(|(i, _)| i.trim().to_string())
        .filter(|i| !i.is_empty() && i.len() < 500)
        .collect()
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Attachment {
    pub index: usize,
    pub name: String,
    pub mime: String,
    pub size: usize,
}

pub struct Body {
    pub text: String,
    pub html: String,
    pub snippet: String,
    pub attachments: Vec<Attachment>,
}

pub fn head(raw: &[u8]) -> Head {
    let Some(m) = MessageParser::default().parse_headers(raw) else { return Head::default() };
    let mut h = Head {
        subject: m.subject().unwrap_or_default().trim().to_string(),
        message_id: m.message_id().unwrap_or_default().to_string(),
        date: m.date().map(|d| d.to_timestamp()).unwrap_or(0),
        ..Default::default()
    };
    if let Some(f) = m.from().and_then(|l| l.mailboxes().next()) {
        h.from_name = f.name().unwrap_or_default().to_string();
        h.from_addr = f.address().unwrap_or_default().to_string();
    }
    let mut to = Vec::new();
    for list in [m.to(), m.cc()].into_iter().flatten() {
        for b in list.mailboxes() {
            let addr = b.address().unwrap_or_default();
            to.push(match b.name() {
                Some(n) if !n.is_empty() => format!("{n} <{addr}>"),
                _ => addr.to_string(),
            });
        }
    }
    h.to = to.join(", ");
    let text = String::from_utf8_lossy(raw);
    if let Some(r) = m.reply_to().and_then(|l| l.mailboxes().next()) {
        h.reply_to = r.address().unwrap_or_default().to_string();
    }
    h.refs = ids(&raw_header(&text, "References"));
    for i in ids(&raw_header(&text, "In-Reply-To")) {
        if !h.refs.contains(&i) {
            h.refs.push(i);
        }
    }
    // A malformed header can carry thousands of ids; the last ones matter most.
    let extra = h.refs.len().saturating_sub(50);
    h.refs.drain(..extra);
    h.unsubscribe = raw_header(&text, "List-Unsubscribe");
    let local = h.from_addr.split('@').next().unwrap_or("").to_lowercase().replace(['-', '_', '.'], "");
    let precedence = raw_header(&text, "Precedence").to_lowercase();
    h.bulk = !h.unsubscribe.is_empty()
        || !raw_header(&text, "List-Id").is_empty()
        || matches!(precedence.as_str(), "bulk" | "list" | "junk")
        || local.contains("noreply")
        || local.contains("donotreply");
    if raw_header(&text, "List-Unsubscribe-Post").to_lowercase().contains("one-click") && h.unsubscribe.contains("https://") {
        h.unsubscribe.insert_str(0, "post ");
    }
    h
}

fn mime_of(p: &MessagePart) -> String {
    p.content_type()
        .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")).to_lowercase())
        .unwrap_or_else(|| "application/octet-stream".into())
}

fn name_of(p: &MessagePart, index: usize) -> String {
    match p.attachment_name() {
        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
        _ if p.is_message() => format!("message-{}.eml", index + 1),
        _ => format!("attachment-{}", index + 1),
    }
}

const MAX_INLINE_IMAGES: usize = 12 << 20;

pub fn body(raw: &[u8]) -> Body {
    let empty = Body { text: String::new(), html: String::new(), snippet: String::new(), attachments: vec![] };
    let Some(m) = MessageParser::default().parse(raw) else { return empty };
    // Only treat it as HTML when the sender wrote HTML; plain text gets the native view.
    let mut html = String::new();
    if m.html_body().any(|p| p.is_content_type("text", "html")) {
        html = m.html_bodies().collect::<Vec<_>>().join("<hr>");
    }
    let text = m.text_bodies().collect::<Vec<_>>().join("\n");
    let mut attachments = Vec::new();
    let mut inlined = 0;
    for (index, p) in m.attachments().enumerate() {
        let mime = mime_of(&p);
        if let Some(cid) = p.content_id() {
            let reference = format!("cid:{}", cid.trim_matches(['<', '>']));
            if mime.starts_with("image/") && html.contains(&reference) {
                let data = p.decoded();
                if inlined + data.len() <= MAX_INLINE_IMAGES {
                    inlined += data.len();
                    let uri = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&data));
                    html = html.replace(&reference, &uri);
                    continue;
                }
            }
        }
        attachments.push(Attachment { index, name: name_of(&p, index), mime, size: p.decoded_len() });
    }
    let snippet = snippet(&text);
    Body { text, html, snippet, attachments }
}

pub fn attachment(raw: &[u8], index: usize) -> Option<(String, Vec<u8>)> {
    let m = MessageParser::default().parse(raw)?;
    let p = m.attachments().nth(index)?;
    let data = if p.is_message() { p.raw_body().to_vec() } else { p.decoded().into_owned() };
    Some((name_of(&p, index), data))
}

fn snippet(text: &str) -> String {
    let mut out = String::new();
    for w in text.lines().filter(|l| !l.trim_start().starts_with('>')).flat_map(str::split_whitespace) {
        // Newsletters pad previews with invisible characters and long links.
        let w: String = w
            .chars()
            .filter(|c| !matches!(*c, '\u{34f}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{ad}'))
            .collect();
        if w.is_empty() || w.starts_with("http://") || w.starts_with("https://") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&w);
        if out.len() > 200 {
            break;
        }
    }
    out.chars().take(200).collect()
}

/// A safe file name: no folders, no hidden files, no control characters.
pub fn safe_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    let clean: String = clean.trim().trim_start_matches('.').chars().take(120).collect();
    if clean.is_empty() {
        "attachment".into()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIXED: &[u8] = b"From: =?utf-8?q?Zo=C3=AB?= <zoe@example.com>\r\nTo: a@example.com\r\nCc: B <b@example.com>\r\n\
Subject: =?utf-8?b?SGVsbG8g8J+Riw==?=\r\nDate: Fri, 25 Dec 2026 10:00:00 +1100\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: multipart/related; boundary=r\r\n\r\n\
--r\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hi there</p><img src=\"cid:pic@x\">\r\n\
--r\r\nContent-Type: image/png\r\nContent-ID: <pic@x>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--r--\r\n\
--m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"../bill.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\r\nJVBERg==\r\n--m--\r\n";

    #[test]
    fn reads_headers() {
        let h = head(MIXED);
        assert_eq!((h.from_name.as_str(), h.from_addr.as_str()), ("Zoë", "zoe@example.com"));
        assert_eq!(h.subject, "Hello 👋");
        assert_eq!(h.to, "a@example.com, B <b@example.com>");
    }

    #[test]
    fn reads_threading_and_lists() {
        let h = head(
            b"From: No Reply <no-reply@shop.com>\r\nReferences: <a@x>\r\n <b@x>\r\nIn-Reply-To: <b@x>\r\n\
List-Unsubscribe: <mailto:u@shop.com>,\r\n <https://shop.com/u?x=1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\n",
        );
        assert_eq!(h.refs, ["a@x", "b@x"]);
        assert!(h.bulk);
        assert_eq!(h.unsubscribe, "post <mailto:u@shop.com>, <https://shop.com/u?x=1>");
        assert!(!head(MIXED).bulk);
    }

    #[test]
    fn inlines_images_and_lists_files() {
        let b = body(MIXED);
        assert!(b.html.contains("src=\"data:image/png;base64,iVBORw0KGgo=\""), "{}", b.html);
        assert_eq!(b.attachments.len(), 1);
        assert_eq!(b.snippet, "Hi there");
        let (name, data) = attachment(MIXED, b.attachments[0].index).unwrap();
        assert_eq!(data, b"%PDF");
        assert_eq!(safe_name(&name), "_bill.pdf");
    }

    #[test]
    fn plain_text_is_not_html() {
        let b = body(b"Subject: x\r\n\r\nhello <b>\r\n> quoted\r\n");
        assert_eq!(b.html, "");
        assert_eq!(b.snippet, "hello <b>");
        assert_eq!(safe_name("../../.bashrc"), "_.._.bashrc");
    }
}
