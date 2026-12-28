//! Small blocking IMAP client. Syncing opens folders with EXAMINE and reads with BODY.PEEK, so it
//! cannot change anything. Only the queued actions use `select`, `store` and `transfer`.
use crate::net::{self, Start, Tls};
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum Error {
    /// The server rejected the credentials.
    Auth(String),
    /// The server answered NO/BAD to a command.
    Refused(String),
    /// Network trouble, timeouts and dropped connections.
    Net(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Auth(s) => write!(f, "sign-in rejected: {s}"),
            Error::Refused(s) => write!(f, "server refused: {s}"),
            Error::Net(s) => write!(f, "network: {s}"),
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Net(e.to_string())
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Atom(String),
    Str(Vec<u8>),
    List(Vec<Value>),
}
impl Value {
    pub fn text(&self) -> String {
        match self {
            Value::Atom(s) => s.clone(),
            Value::Str(b) => String::from_utf8_lossy(b).into_owned(),
            Value::List(_) => String::new(),
        }
    }
    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(v) => v,
            _ => &[],
        }
    }
    pub fn num(&self) -> Option<u64> {
        self.text().parse().ok()
    }
}

/// Splits one complete response (literals included) into values.
pub fn parse(input: &[u8]) -> Vec<Value> {
    let mut pos = 0;
    parse_until(input, &mut pos, 0)
}

fn parse_until(b: &[u8], pos: &mut usize, depth: usize) -> Vec<Value> {
    let mut out = Vec::new();
    while *pos < b.len() {
        match b[*pos] {
            b' ' | b'\r' | b'\n' => *pos += 1,
            b')' => {
                *pos += 1;
                if depth > 0 {
                    return out;
                }
            }
            b'(' if depth < 32 => {
                *pos += 1;
                out.push(Value::List(parse_until(b, pos, depth + 1)));
            }
            b'"' => {
                *pos += 1;
                let mut s = Vec::new();
                while *pos < b.len() && b[*pos] != b'"' {
                    if b[*pos] == b'\\' && *pos + 1 < b.len() {
                        *pos += 1;
                    }
                    s.push(b[*pos]);
                    *pos += 1;
                }
                *pos += 1;
                out.push(Value::Str(s));
            }
            b'{' => {
                let end = b[*pos..].windows(2).position(|w| w == b"\r\n").map(|i| *pos + i);
                let len = end.and_then(|e| literal_len(&b[*pos..e]));
                match (end, len) {
                    (Some(e), Some(n)) => {
                        let start = e + 2;
                        let stop = start.saturating_add(n).min(b.len());
                        out.push(Value::Str(b[start..stop].to_vec()));
                        *pos = stop;
                    }
                    _ => *pos = b.len(),
                }
            }
            _ => {
                let start = *pos;
                let mut bracket = false;
                while *pos < b.len() {
                    match b[*pos] {
                        b'[' => bracket = true,
                        b']' => bracket = false,
                        b'\r' | b'\n' => break,
                        b' ' | b'(' | b')' if !bracket => break,
                        _ => {}
                    }
                    *pos += 1;
                }
                if *pos == start {
                    *pos += 1;
                }
                out.push(Value::Atom(String::from_utf8_lossy(&b[start..*pos]).into_owned()));
            }
        }
    }
    out
}

/// `...{123}` or `...{123+}` at the end of a line announces a literal.
fn literal_len(line: &[u8]) -> Option<usize> {
    if line.last() != Some(&b'}') {
        return None;
    }
    let open = line.iter().rposition(|c| *c == b'{')?;
    let digits = std::str::from_utf8(&line[open + 1..line.len() - 1]).ok()?;
    digits.trim_end_matches('+').parse().ok()
}

/// Length of the first complete response in `b`, if all of it has arrived.
fn complete_len(b: &[u8]) -> Option<usize> {
    let mut from = 0;
    loop {
        let eol = from + b[from..].windows(2).position(|w| w == b"\r\n")?;
        match literal_len(&b[from..eol]) {
            Some(n) => {
                from = eol.checked_add(2)?.checked_add(n)?;
                if from > b.len() {
                    return None;
                }
            }
            None => return Some(eol + 2),
        }
    }
}

/// "25-Dec-2026 10:00:00 +0000"
fn internal_date(unix: i64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let d = mail_parser::DateTime::from_timestamp(unix.max(0));
    let month = MONTHS[(d.month as usize).clamp(1, 12) - 1];
    format!("{:02}-{month}-{:04} {:02}:{:02}:{:02} +0000", d.day, d.year, d.hour, d.minute, d.second)
}

pub fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Compresses UIDs into an IMAP set such as `1:4,9`.
pub fn uid_set(uids: &[u32]) -> String {
    let mut v = uids.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        while j + 1 < v.len() && v[j + 1] == v[j] + 1 {
            j += 1;
        }
        out.push(if i == j { v[i].to_string() } else { format!("{}:{}", v[i], v[j]) });
        i = j + 1;
    }
    out.join(",")
}

/// Folder names travel in modified UTF-7.
pub fn decode_folder(s: &str) -> String {
    use base64::Engine;
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(end) = after.find('-') else {
            out.push_str(&rest[i..]);
            return out;
        };
        if end == 0 {
            out.push('&');
        } else {
            let raw = base64::engine::general_purpose::STANDARD_NO_PAD.decode(after[..end].replace(',', "/")).unwrap_or_default();
            let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
            out.push_str(&String::from_utf16_lossy(&units));
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

pub fn encode_folder(s: &str) -> String {
    use base64::Engine;
    let mut out = String::new();
    let mut odd: Vec<u8> = Vec::new();
    let flush = |odd: &mut Vec<u8>, out: &mut String| {
        if !odd.is_empty() {
            let b = base64::engine::general_purpose::STANDARD_NO_PAD.encode(&odd);
            out.push_str(&format!("&{}-", b.replace('/', ",")));
            odd.clear();
        }
    };
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut odd, &mut out);
            out.push(c);
            if c == '&' {
                out.push('-');
            }
        } else {
            odd.extend(c.encode_utf16(&mut [0; 2]).iter().flat_map(|u| u.to_be_bytes()));
        }
    }
    flush(&mut odd, &mut out);
    out
}

#[derive(Default, Debug, Clone)]
pub struct Selected {
    pub path: String,
    pub uidvalidity: i64,
    pub uidnext: i64,
    pub modseq: i64,
    pub exists: i64,
}

pub enum Idle {
    /// The server announced a change.
    Changed,
    /// Nothing happened for the whole period.
    Quiet,
    /// The computer slept or the caller asked to stop.
    Interrupted,
}

pub struct Conn {
    stream: Tls,
    buf: Vec<u8>,
    pos: usize,
    tag: u32,
    pub caps: String,
    pub selected: Option<Selected>,
    /// Set when the server mentions new or removed mail while we were doing something else.
    pub dirty: bool,
}

const REPLY_TIMEOUT: Duration = Duration::from_secs(45);
/// Messages named in one command, so it stays under every server's line limit.
const BATCH: usize = 500;

impl Conn {
    pub fn connect(host: &str, port: u16, start: Start) -> Result<Conn> {
        let mut c = Conn {
            stream: net::open(host, port, start, false)?,
            buf: Vec::new(),
            pos: 0,
            tag: 0,
            caps: String::new(),
            selected: None,
            dirty: false,
        };
        if start == Start::Imap {
            return Ok(c); // the greeting came before encryption started
        }
        let hello = c.next(REPLY_TIMEOUT)?.ok_or_else(|| Error::Net("no greeting".into()))?;
        if !hello.to_ascii_uppercase().starts_with(b"* OK") {
            return Err(Error::Net("server is not ready".into()));
        }
        Ok(c)
    }

    pub fn login(&mut self, user: &str, password: &str) -> Result<()> {
        let cmd = format!("LOGIN {} {}", quote(user), quote(password));
        match self.run(&cmd, |_| {}) {
            Err(Error::Refused(m)) => {
                // Only an explicit rejection counts as bad credentials. Rate limits,
                // maintenance and "too many connections" are temporary.
                let u = m.to_ascii_uppercase();
                let temporary =
                    ["UNAVAILABLE", "TOO MANY", "LIMIT", "INUSE", "SERVERBUG", "TRY AGAIN"].iter().any(|k| u.contains(k));
                return Err(if temporary { Error::Net(m) } else { Error::Auth(m) });
            }
            other => other?,
        }
        self.read_caps()
    }

    /// Signs in with a Microsoft access token instead of a password.
    pub fn login_token(&mut self, user: &str, token: &str) -> Result<()> {
        self.tag += 1;
        let tag = format!("K{}", self.tag);
        self.send(&format!("{tag} AUTHENTICATE XOAUTH2 {}", crate::oauth::xoauth2(user, token)))?;
        loop {
            let r = self.next(REPLY_TIMEOUT)?.ok_or_else(|| Error::Net("server stopped answering".into()))?;
            if r.starts_with(b"+") {
                self.send("")?; // the reason for a refusal; an empty line asks for the final answer
            } else if r.starts_with(tag.as_bytes()) {
                let text = String::from_utf8_lossy(&r[tag.len()..]).trim().to_string();
                if text.to_ascii_uppercase().starts_with("OK") {
                    break;
                }
                return Err(Error::Auth(text));
            } else if r.to_ascii_uppercase().starts_with(b"* BYE") {
                return Err(Error::Net("server closed the session".into()));
            }
        }
        self.read_caps()
    }

    fn read_caps(&mut self) -> Result<()> {
        let mut caps = String::new();
        self.run("CAPABILITY", |r| {
            if r.to_ascii_uppercase().starts_with(b"* CAPABILITY") {
                caps = String::from_utf8_lossy(r).to_uppercase();
            }
        })?;
        self.caps = caps;
        Ok(())
    }

    pub fn has(&self, cap: &str) -> bool {
        self.caps.split_whitespace().any(|c| c == cap)
    }

    /// Next complete response, or None if nothing complete arrived in time.
    /// Partial data stays buffered, so a timeout never loses anything.
    fn next(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        let mut quiet_since = Instant::now();
        let mut chunk = [0u8; 65536];
        loop {
            if let Some(n) = complete_len(&self.buf[self.pos..]) {
                let r = self.buf[self.pos..self.pos + n].to_vec();
                self.pos += n;
                if self.pos == self.buf.len() {
                    self.buf.clear();
                    self.pos = 0;
                } else if self.pos > 1 << 20 {
                    self.buf.drain(..self.pos);
                    self.pos = 0;
                }
                return Ok(Some(r));
            }
            let left = wait.saturating_sub(quiet_since.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            self.stream.sock.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(Error::Net("connection closed".into())),
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    quiet_since = Instant::now();
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn send(&mut self, line: &str) -> Result<()> {
        self.stream.write_all(line.as_bytes())?;
        self.stream.write_all(b"\r\n")?;
        self.stream.flush()?;
        Ok(())
    }

    pub fn run(&mut self, cmd: &str, mut on: impl FnMut(&[u8])) -> Result<()> {
        self.tag += 1;
        let tag = format!("K{}", self.tag);
        self.send(&format!("{tag} {cmd}"))?;
        self.finish(&tag, &mut on)
    }

    fn finish(&mut self, tag: &str, on: &mut impl FnMut(&[u8])) -> Result<()> {
        loop {
            let r = self.next(REPLY_TIMEOUT)?.ok_or_else(|| Error::Net("server stopped answering".into()))?;
            if r.starts_with(b"* ") {
                if is_mailbox_change(&r) {
                    self.dirty = true;
                }
                if r.to_ascii_uppercase().starts_with(b"* BYE") {
                    return Err(Error::Net("server closed the session".into()));
                }
                on(&r);
            } else if r.starts_with(tag.as_bytes()) {
                let text = String::from_utf8_lossy(&r[tag.len()..]).trim().to_string();
                return if text.to_ascii_uppercase().starts_with("OK") { Ok(()) } else { Err(Error::Refused(text)) };
            }
        }
    }

    /// Opens a folder read-only.
    pub fn examine(&mut self, path: &str) -> Result<Selected> {
        self.open(path, "EXAMINE")
    }
    /// Opens a folder for changes.
    pub fn select(&mut self, path: &str) -> Result<Selected> {
        self.open(path, "SELECT")
    }
    pub fn store(&mut self, uids: &[u32], change: &str) -> Result<()> {
        for part in uids.chunks(BATCH) {
            self.run(&format!("UID STORE {} {change}", uid_set(part)), |_| {})?;
        }
        Ok(())
    }
    /// Moves or copies messages out of the selected folder.
    pub fn transfer(&mut self, uids: &[u32], dest: &str, keep: bool) -> Result<()> {
        let dest = quote(dest);
        let how = if !keep && self.has("MOVE") { "MOVE" } else { "COPY" };
        for part in uids.chunks(BATCH) {
            self.run(&format!("UID {how} {} {dest}", uid_set(part)), |_| {})?;
            if !keep && how == "COPY" {
                self.store(part, "+FLAGS.SILENT (\\Deleted)")?;
                if self.has("UIDPLUS") {
                    self.expunge(part)?;
                }
            }
        }
        Ok(())
    }
    /// Deletes messages of the selected folder for good.
    pub fn delete_forever(&mut self, uids: &[u32]) -> Result<()> {
        if !self.has("UIDPLUS") {
            return Err(Error::Refused("the server can't delete chosen messages".into()));
        }
        for part in uids.chunks(BATCH) {
            self.store(part, "+FLAGS.SILENT (\\Deleted)")?;
            self.expunge(part)?;
        }
        Ok(())
    }
    // A plain EXPUNGE could remove mail deleted by other apps, so it is never used.
    fn expunge(&mut self, uids: &[u32]) -> Result<()> {
        self.run(&format!("UID EXPUNGE {}", uid_set(uids)), |_| {})
    }
    pub fn create(&mut self, path: &str) -> Result<()> {
        self.run(&format!("CREATE {}", quote(path)), |_| {})?;
        self.subscribe("SUBSCRIBE", path)
    }
    /// Renames a folder together with everything inside it.
    pub fn rename(&mut self, path: &str, to: &str) -> Result<()> {
        self.run(&format!("RENAME {} {}", quote(path), quote(to)), |_| {})?;
        self.subscribe("UNSUBSCRIBE", path)?;
        self.subscribe("SUBSCRIBE", to)
    }
    pub fn delete_folder(&mut self, path: &str) -> Result<()> {
        self.run(&format!("DELETE {}", quote(path)), |_| {})?;
        self.subscribe("UNSUBSCRIBE", path)
    }
    /// Other mail apps only show subscribed folders. Servers without subscriptions may refuse.
    fn subscribe(&mut self, how: &str, path: &str) -> Result<()> {
        match self.run(&format!("{how} {}", quote(path)), |_| {}) {
            Err(Error::Refused(_)) => Ok(()),
            r => r,
        }
    }
    /// What separates a folder from the one it is in, usually "/" or ".". Empty when folders can't nest.
    pub fn separator(&mut self) -> Result<String> {
        let mut out = String::new();
        self.run("LIST \"\" \"\"", |r| {
            let v = parse(r);
            if v.len() >= 4 && v[1].text().eq_ignore_ascii_case("LIST") && !v[3].text().eq_ignore_ascii_case("NIL") {
                out = v[3].text();
            }
        })?;
        Ok(out)
    }

    /// Adds a message to a folder. `date` is when it counts as received; None means now.
    pub fn append(&mut self, path: &str, raw: &[u8], flags: &str, date: Option<i64>) -> Result<()> {
        self.tag += 1;
        let tag = format!("K{}", self.tag);
        let date = date.map(|d| format!("\"{}\" ", internal_date(d))).unwrap_or_default();
        self.send(&format!("{tag} APPEND {} ({flags}) {date}{{{}}}", quote(path), raw.len()))?;
        loop {
            let r = self.next(REPLY_TIMEOUT)?.ok_or_else(|| Error::Net("server stopped answering".into()))?;
            if r.starts_with(b"+") {
                break;
            }
            if r.starts_with(tag.as_bytes()) {
                return Err(Error::Refused(String::from_utf8_lossy(&r).trim().to_string()));
            }
        }
        self.stream.write_all(raw)?;
        self.send("")?;
        self.finish(&tag, &mut |_| {})
    }

    fn open(&mut self, path: &str, how: &str) -> Result<Selected> {
        let mut s = Selected { path: path.to_string(), ..Default::default() };
        self.selected = None;
        let ext = if self.has("CONDSTORE") { " (CONDSTORE)" } else { "" };
        self.run(&format!("{how} {}{ext}", quote(path)), |r| {
            let t = String::from_utf8_lossy(r).to_uppercase();
            let code = |key: &str| -> Option<i64> {
                let i = t.find(&format!("[{key} "))? + key.len() + 2;
                t[i..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
            };
            if let Some(v) = code("UIDVALIDITY") {
                s.uidvalidity = v
            }
            if let Some(v) = code("UIDNEXT") {
                s.uidnext = v
            }
            if let Some(v) = code("HIGHESTMODSEQ") {
                s.modseq = v
            }
            let mut w = t.split_whitespace().skip(1);
            if let (Some(n), Some("EXISTS")) = (w.next(), w.next()) {
                s.exists = n.parse().unwrap_or(0)
            }
        })?;
        self.dirty = false;
        self.selected = Some(s.clone());
        Ok(s)
    }

    /// (path, attributes) for every folder that can be opened.
    pub fn folders(&mut self) -> Result<Vec<(String, Vec<String>)>> {
        let mut out = Vec::new();
        self.run("LIST \"\" \"*\"", |r| {
            let v = parse(r);
            if v.len() >= 5 && v[1].text().eq_ignore_ascii_case("LIST") {
                let attrs: Vec<String> = v[2].list().iter().map(|a| a.text().to_ascii_lowercase()).collect();
                if !attrs.iter().any(|a| a == "\\noselect" || a == "\\nonexistent") {
                    out.push((v[4].text(), attrs));
                }
            }
        })?;
        Ok(out)
    }

    pub fn all_uids(&mut self) -> Result<Vec<u32>> {
        self.find("ALL")
    }
    /// Messages of the open folder with this Message-ID.
    pub fn with_id(&mut self, message_id: &str) -> Result<Vec<u32>> {
        self.find(&format!("HEADER MESSAGE-ID {}", quote(message_id)))
    }
    fn find(&mut self, what: &str) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        self.run(&format!("UID SEARCH {what}"), |r| {
            let t = String::from_utf8_lossy(r);
            let mut w = t.split_whitespace().skip(1);
            if w.next().is_some_and(|k| k.eq_ignore_ascii_case("SEARCH")) {
                out.extend(w.filter_map(|n| n.parse::<u32>().ok()));
            }
        })?;
        Ok(out)
    }

    /// Runs a UID FETCH and hands over each message's attributes as (name, value) pairs.
    pub fn fetch(&mut self, set: &str, items: &str, mut on: impl FnMut(Vec<(String, Value)>)) -> Result<()> {
        self.run(&format!("UID FETCH {set} {items}"), |r| {
            let mut v = parse(r);
            if v.len() >= 4 && v[2].text().eq_ignore_ascii_case("FETCH") {
                if let Value::List(items) = v.swap_remove(3) {
                    let mut pairs = Vec::new();
                    let mut it = items.into_iter();
                    while let (Some(k), Some(val)) = (it.next(), it.next()) {
                        pairs.push((k.text().to_ascii_uppercase(), val));
                    }
                    on(pairs);
                }
            }
        })
    }

    /// Waits for the server to push a change.
    pub fn idle(&mut self, max: Duration, stop: impl Fn() -> bool) -> Result<Idle> {
        self.tag += 1;
        let tag = format!("K{}", self.tag);
        self.send(&format!("{tag} IDLE"))?;
        let start = Instant::now();
        let mut result = Idle::Quiet;
        let mut clock = (Instant::now(), std::time::SystemTime::now());
        while start.elapsed() < max {
            if stop() {
                return Ok(Idle::Interrupted);
            }
            match self.next(Duration::from_secs(5).min(max))? {
                Some(r) if r.starts_with(b"* ") => {
                    let u = String::from_utf8_lossy(&r).to_uppercase();
                    if u.starts_with("* BYE") {
                        return Err(Error::Net("server closed the session".into()));
                    }
                    if is_mailbox_change(&r) || u.contains(" FETCH ") {
                        result = Idle::Changed;
                        break;
                    }
                }
                Some(r) if r.starts_with(tag.as_bytes()) => {
                    return Err(Error::Refused(String::from_utf8_lossy(&r).trim().to_string()))
                }
                Some(_) => {}
                None => {
                    // The monotonic clock stops during sleep; the wall clock does not.
                    let mono = clock.0.elapsed();
                    let wall = clock.1.elapsed().unwrap_or(mono);
                    if wall > mono + Duration::from_secs(10) {
                        return Ok(Idle::Interrupted);
                    }
                    clock = (Instant::now(), std::time::SystemTime::now());
                }
            }
        }
        self.send("DONE")?;
        self.finish(&tag, &mut |_| {})?;
        Ok(result)
    }
}

fn is_mailbox_change(r: &[u8]) -> bool {
    let mut w = r.split(|c| *c == b' ' || *c == b'\r');
    let (_, n, k) = (w.next(), w.next(), w.next());
    match (n, k) {
        (Some(n), Some(k)) if n.iter().all(u8::is_ascii_digit) => {
            k.eq_ignore_ascii_case(b"EXISTS") || k.eq_ignore_ascii_case(b"EXPUNGE")
        }
        (Some(n), _) => n.eq_ignore_ascii_case(b"VANISHED"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gmail_fetch() {
        let raw = b"* 7 FETCH (X-GM-THRID 1278455344230334865 X-GM-MSGID 1278455344230334866 \
X-GM-LABELS (\"\\\\Inbox\" \"a (b)\") UID 42 FLAGS (\\Seen \\Flagged) \
BODY[HEADER.FIELDS (FROM SUBJECT)] {12}\r\nSubject: )(\n FLAGS ())\r\n";
        let v = parse(raw);
        let items = v[3].list();
        assert_eq!(items[3].num(), Some(1278455344230334866));
        assert_eq!(items[5].list()[0].text(), "\\Inbox");
        assert_eq!(items[7].num(), Some(42));
        assert_eq!(items[10].text(), "BODY[HEADER.FIELDS (FROM SUBJECT)]");
        assert_eq!(items[11].text(), "Subject: )(\n");
    }

    #[test]
    fn waits_for_whole_literal() {
        assert_eq!(complete_len(b"* 1 FETCH (BODY[] {5}\r\nab"), None);
        assert_eq!(complete_len(b"* 1 FETCH (BODY[] {4}\r\na\r\nb"), None);
        let full = b"* 1 FETCH (BODY[] {4}\r\na\r\nb)\r\n* 2 EXISTS\r\n";
        assert_eq!(complete_len(full), Some(30));
        assert_eq!(complete_len(b"* OK {99999999999999999999}\r\n"), Some(29));
    }

    #[test]
    fn sets_and_folder_names() {
        assert_eq!(uid_set(&[9, 1, 2, 3, 4, 2]), "1:4,9");
        assert_eq!(decode_folder("R&AOk-sum&AOk- &- co"), "Résumé & co");
        for name in ["Résumé & co", "日本語", "🦜 birds", "plain", "ÿ/ÿ"] {
            assert_eq!(decode_folder(&encode_folder(name)), name);
        }
        assert_eq!(encode_folder("Résumé & co"), "R&AOk-sum&AOk- &- co");
        assert_eq!(internal_date(1798153200), "24-Dec-2026 23:00:00 +0000");
        assert_eq!(quote("a\"b\\"), "\"a\\\"b\\\\\"");
    }

    #[test]
    fn spots_changes() {
        assert!(is_mailbox_change(b"* 23 EXISTS\r\n"));
        assert!(is_mailbox_change(b"* 4 EXPUNGE\r\n"));
        assert!(!is_mailbox_change(b"* OK Still here\r\n"));
    }
}
