//! Sends one message. The result separates "safe to retry" from "may already have been sent",
//! so a message is never sent twice by accident.
use crate::net::{self, Start, Tls};
use base64::Engine;
use std::io::{Read, Write};

#[derive(Debug)]
pub enum Fail {
    /// Nothing was handed over; trying again is safe.
    Retry(String),
    /// The server said no.
    Rejected(String),
    /// The connection dropped after the message was handed over.
    Unknown,
}

struct Smtp {
    s: Tls,
    buf: Vec<u8>,
}
impl Smtp {
    fn reply(&mut self) -> std::io::Result<(u16, String)> {
        let mut text = String::new();
        loop {
            while let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                let line = String::from_utf8_lossy(&line).trim_end().to_string();
                text.push_str(line.get(4..).unwrap_or(""));
                text.push(' ');
                if line.as_bytes().get(3) != Some(&b'-') {
                    let code = line.get(..3).and_then(|c| c.parse().ok()).unwrap_or(0);
                    return Ok((code, text.trim().to_string()));
                }
            }
            let mut b = [0u8; 4096];
            let n = self.s.read(&mut b)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            self.buf.extend_from_slice(&b[..n]);
        }
    }
    fn say(&mut self, line: &str) -> std::io::Result<(u16, String)> {
        self.s.write_all(format!("{line}\r\n").as_bytes())?;
        self.s.flush()?;
        self.reply()
    }
}

pub struct Server<'a> {
    pub host: &'a str,
    pub port: u16,
    pub start: Start,
    pub user: &'a str,
    pub password: &'a str,
    /// The password is a Microsoft access token.
    pub token: bool,
}

fn net(e: std::io::Error) -> Fail {
    Fail::Retry(e.to_string())
}
fn check((code, text): (u16, String)) -> Result<(), Fail> {
    match code {
        200..=399 => Ok(()),
        400..=499 | 0 => Err(Fail::Retry(text)),
        _ => Err(Fail::Rejected(text)),
    }
}
fn sign_in(srv: &Server) -> Result<Smtp, Fail> {
    let mut c = Smtp { s: net::open(srv.host, srv.port, srv.start, false).map_err(net)?, buf: Vec::new() };
    if srv.start == Start::Tls {
        check(c.reply().map_err(net)?)?;
    }
    check(c.say("EHLO localhost").map_err(net)?)?;
    let plain = base64::engine::general_purpose::STANDARD.encode(format!("\0{}\0{}", srv.user, srv.password));
    let auth = if srv.token {
        format!("AUTH XOAUTH2 {}", crate::oauth::xoauth2(srv.user, srv.password))
    } else {
        format!("AUTH PLAIN {plain}")
    };
    let mut r = c.say(&auth).map_err(net)?;
    if r.0 == 334 {
        r = c.say("").map_err(net)?; // asks for the real answer after a refusal
    }
    check(r)?;
    Ok(c)
}

/// Signs in and leaves again without sending anything.
pub fn try_out(srv: &Server) -> Result<(), Fail> {
    let _ = sign_in(srv)?.say("QUIT");
    Ok(())
}

pub fn send(srv: &Server, from: &str, to: &[String], raw: &[u8]) -> Result<(), Fail> {
    let mut c = sign_in(srv)?;
    check(c.say(&format!("MAIL FROM:<{from}>")).map_err(net)?)?;
    for t in to {
        check(c.say(&format!("RCPT TO:<{t}>")).map_err(net)?).map_err(|e| match e {
            Fail::Rejected(m) => Fail::Rejected(format!("{t}: {m}")),
            other => other,
        })?;
    }
    check(c.say("DATA").map_err(net)?)?;
    let body = stuffed(raw);
    if c.s.write_all(&body).and_then(|_| c.s.flush()).is_err() {
        // Without the final dot the server must discard the message, but the last write may
        // have carried it, so this is not treated as safe to repeat.
        return Err(Fail::Unknown);
    }
    let r = c.reply().map_err(|_| Fail::Unknown)?;
    check(r)?;
    let _ = c.say("QUIT");
    Ok(())
}

/// CRLF line endings, leading dots doubled, and the closing dot.
fn stuffed(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 64);
    let mut lines = raw.split(|b| *b == b'\n').peekable();
    while let Some(l) = lines.next() {
        if lines.peek().is_none() && l.is_empty() {
            break;
        }
        if l.starts_with(b".") {
            out.push(b'.');
        }
        out.extend_from_slice(l.strip_suffix(b"\r").unwrap_or(l));
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn dots_and_line_ends() {
        assert_eq!(super::stuffed(b"a\n.b\r\n..\n"), b"a\r\n..b\r\n...\r\n.\r\n");
        assert_eq!(super::stuffed(b"a"), b"a\r\n.\r\n");
    }
}
