//! Attachments and whole messages as files: opening, previewing, saving, exporting and importing.
use crate::{account::Runner, compose, mime, Hub};
use base64::Engine;
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

type Res<T> = Result<T, String>;

pub fn downloads() -> Res<PathBuf> {
    let dir = std::env::var_os("LORIKEET_DOWNLOADS").map(PathBuf::from).or_else(|| {
        let out = std::process::Command::new("xdg-user-dir").arg("DOWNLOAD").output().ok()?;
        Some(PathBuf::from(String::from_utf8(out.stdout).ok()?.trim()))
    });
    dir.filter(|d| d.is_dir()).ok_or("Your Downloads folder wasn't found.".into())
}

/// Saves under a free name in a folder. An existing file is never overwritten, nor a planted link followed.
fn save_new(dir: &Path, name: &str, data: &[u8]) -> Res<PathBuf> {
    let name = mime::safe_name(name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    for n in 0..1000 {
        let path = dir.join(if n == 0 { name.clone() } else { format!("{stem} ({n}){ext}") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(data).map_err(|e| e.to_string())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Too many files with that name.".into())
}

/// Where the user chose to save. The file dialog has already asked about replacing.
fn save_to(path: &str, data: &[u8]) -> Res<PathBuf> {
    let p = PathBuf::from(path);
    if !p.is_absolute() {
        return Err("Pick a place to save it.".into());
    }
    std::fs::write(&p, data).map_err(|e| format!("It couldn't be saved there: {e}"))?;
    Ok(p)
}

/// Files that could run something when opened. Those are only ever saved.
fn could_run(name: &str, data: &[u8]) -> bool {
    const KINDS: &[&str] = &[
        "desktop",
        "sh",
        "bash",
        "zsh",
        "fish",
        "csh",
        "run",
        "bin",
        "appimage",
        "exe",
        "msi",
        "bat",
        "cmd",
        "com",
        "scr",
        "pif",
        "js",
        "jse",
        "jar",
        "jnlp",
        "py",
        "pyw",
        "pl",
        "rb",
        "php",
        "ps1",
        "vbs",
        "vbe",
        "wsf",
        "hta",
        "lnk",
        "url",
        "deb",
        "rpm",
        "flatpak",
        "flatpakref",
        "flatpakrepo",
        "snap",
        "so",
        "elf",
        "service",
        "kwinscript",
        "plasmoid",
        "html",
        "htm",
        "xhtml",
        "svg",
        "mht",
        "mhtml",
        "reg",
        "cpl",
        "iso",
    ];
    let ext = name.trim_end_matches(['.', ' ']).rsplit_once('.').map_or(String::new(), |x| x.1.to_lowercase());
    KINDS.contains(&ext.as_str())
        || data.starts_with(b"#!")
        || data.starts_with(b"\x7fELF")
        || data.starts_with(b"MZ")
        || data.trim_ascii_start().starts_with(b"[Desktop Entry]")
}

fn open_dir() -> PathBuf {
    crate::data_dir().join("open")
}
/// Copies made for opening are cleared the next time the engine starts, once they are a day old.
pub fn clear_opened() {
    for d in std::fs::read_dir(open_dir()).into_iter().flatten().flatten() {
        let old = d.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 86_400));
        if old {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
}
/// A private, read-only copy for another app to open.
fn for_opening(name: &str, data: &[u8]) -> Res<PathBuf> {
    let e = |e: std::io::Error| e.to_string();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = open_dir().join(stamp.to_string());
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(e)?;
    let path = dir.join(mime::safe_name(name));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .open(&path)
        .and_then(|mut f| f.write_all(data))
        .map_err(e)?;
    Ok(path)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
/// Many senders label a PDF as something else, so the name counts too. Some put a few bytes before the start.
fn is_pdf(name: &str, mime: &str, data: &[u8]) -> bool {
    (mime.ends_with("pdf") || name.to_lowercase().ends_with(".pdf")) && data.windows(5).take(1024).any(|w| w == b"%PDF-")
}
/// A page showing a picture or text, for the same locked-down view that shows mail.
fn page(name: &str, mime: &str, data: &[u8]) -> Option<String> {
    let kind = if mime == "application/octet-stream" { compose::mime_type(name) } else { mime };
    if ["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&kind) && data.len() <= 20 << 20 {
        let b = base64::engine::general_purpose::STANDARD.encode(data);
        return Some(format!("<div style=\"text-align:center\"><img src=\"data:{kind};base64,{b}\"></div>"));
    }
    if kind.starts_with("text/") && !["text/html", "text/calendar"].contains(&kind) && data.len() <= 1 << 20 {
        return Some(format!("<pre style=\"white-space:pre-wrap\">{}</pre>", escape(&String::from_utf8_lossy(data))));
    }
    None
}

/// Names and addresses from an address book file.
pub fn read_vcards(text: &str) -> Vec<(String, String)> {
    // Old files break lines with "=" at the end, newer ones with a space at the start.
    let text = text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "").replace("=\n", "");
    let (mut out, mut name, mut mails) = (Vec::new(), String::new(), Vec::new());
    for l in text.lines() {
        let Some((key, value)) = l.split_once(':') else { continue };
        let up = key.to_uppercase();
        let field = up.split(';').next().unwrap_or("").rsplit('.').next().unwrap_or("").to_string();
        let value = if up.contains("QUOTED-PRINTABLE") {
            let bytes = value.replace('=', "%");
            crate::oauth::decode(&bytes.replace('+', "%2B"))
        } else {
            value.replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
        };
        match field.as_str() {
            "BEGIN" => (name, mails) = (String::new(), Vec::new()),
            "FN" => name = value.trim().to_string(),
            "EMAIL" => mails.push(value.trim().to_string()),
            "END" => out.extend(mails.drain(..).map(|m| (name.clone(), m))),
            _ => {}
        }
    }
    out
}

impl Hub {
    fn part(&self, id: i64, index: usize) -> Res<(String, Vec<u8>)> {
        mime::attachment(&self.raw(id)?, index).ok_or("That file isn't in the message.".into())
    }
    /// Saves one attachment to Downloads, or to the place that was picked.
    pub fn save_file(&self, id: i64, index: usize, to: Option<&str>) -> Res<Value> {
        let (name, data) = self.part(id, index)?;
        let path = match to {
            Some(p) => save_to(p, &data)?,
            None => save_new(&downloads()?, &name, &data)?,
        };
        Ok(json!({"path": path}))
    }
    pub fn save_all(&self, id: i64) -> Res<Value> {
        let (raw, dir) = (self.raw(id)?, downloads()?);
        let mut last = None;
        let mut count = 0;
        for f in mime::body(&raw).attachments {
            if let Some((name, data)) = mime::attachment(&raw, f.index) {
                last = Some(save_new(&dir, &name, &data)?);
                count += 1;
            }
        }
        Ok(json!({"path": last.ok_or("This message has no files.")?, "count": count}))
    }
    pub fn open_file(&self, id: i64, index: usize) -> Res<Value> {
        let (name, data) = self.part(id, index)?;
        if could_run(&name, &data) {
            return Ok(json!({"unsafe": true, "name": name}));
        }
        Ok(json!({"path": for_opening(&name, &data)?}))
    }
    pub fn preview(&self, id: i64, index: usize) -> Res<Value> {
        let raw = self.raw(id)?;
        let kind = mime::body(&raw).attachments.into_iter().find(|a| a.index == index).map(|a| a.mime).unwrap_or_default();
        let (name, data) = mime::attachment(&raw, index).ok_or("That file isn't in the message.")?;
        if is_pdf(&name, &kind, &data) {
            return Ok(json!({"pdf": for_opening("preview.pdf", &data)?, "name": name}));
        }
        page(&name, &kind, &data)
            .map(|h| json!({"html": h, "name": name}))
            .ok_or("This kind of file can't be previewed. Open it instead.".into())
    }
    /// The complete headers, for people who want to see how a message travelled.
    pub fn headers(&self, id: i64) -> Res<Value> {
        let raw = self.raw(id)?;
        Ok(json!({"text": String::from_utf8_lossy(mime::header_block(&raw)).replace("\r\n", "\n")}))
    }
    pub fn export(&self, id: i64, to: &str) -> Res<Value> {
        Ok(json!({"path": save_to(to, &self.raw(id)?)?}))
    }
    /// Puts email files into a folder on the mail server.
    pub fn import(&self, r: Arc<Runner>, folder: i64, paths: &[String]) -> Res<Value> {
        let mut mails = Vec::new();
        for p in paths {
            let name = Path::new(p).file_name().unwrap_or_default().to_string_lossy().into_owned();
            let size = std::fs::metadata(p).map_err(|_| format!("\"{name}\" can't be opened."))?.len();
            if size > 40 << 20 {
                return Err(format!("\"{name}\" is over 40 MB, which mail servers refuse."));
            }
            let raw = std::fs::read(p).map_err(|_| format!("\"{name}\" can't be opened."))?;
            let head = mime::head(&raw);
            if head.from_addr.is_empty() && head.message_id.is_empty() {
                return Err(format!("\"{name}\" isn't an email file."));
            }
            // Mail servers insist on complete line endings.
            let mut out = Vec::with_capacity(raw.len() + 1024);
            for (i, b) in raw.iter().enumerate() {
                if *b == b'\n' && (i == 0 || raw[i - 1] != b'\r') {
                    out.push(b'\r');
                }
                out.push(*b);
            }
            mails.push((out, head.date));
        }
        r.add_mail(folder, &mails)?;
        Ok(json!({"count": mails.len()}))
    }
    pub fn import_contacts(&self, path: &str) -> Res<Value> {
        let raw = std::fs::read(path).map_err(|_| "That file can't be opened.")?;
        let list = read_vcards(&String::from_utf8_lossy(&raw));
        if list.is_empty() {
            return Err("There are no email addresses in that file. Export your contacts as vCard (.vcf).".into());
        }
        let new = self.db.add_contacts(&list).map_err(|e| e.to_string())?;
        Ok(json!({"count": list.len(), "new": new}))
    }
    /// A copy of the invitation for the calendar app.
    pub fn invite_file(&self, id: i64) -> Res<Value> {
        let ics = crate::invite::find(&self.raw(id)?).ok_or("There is no invitation in this message.")?;
        Ok(json!({"path": for_opening("invitation.ics", ics.as_bytes())?}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn programs_are_not_opened() {
        for n in ["a.desktop", "A.SH", "x.pdf.exe", "page.html", "x.exe. "] {
            assert!(could_run(n, b"x"), "{n}");
        }
        assert!(
            could_run("photo.jpg", b"#!/bin/sh")
                && could_run("notes", b"\n[Desktop Entry]\nExec=x")
                && could_run("a.pdf", b"\x7fELF")
        );
        assert!(!could_run("bill.pdf", b"%PDF") && !could_run("x.docx", b"PK") && !could_run("README", b"hi"));
    }
    #[test]
    fn previews_are_harmless() {
        assert!(page("a.txt", "text/plain", b"<script>x</script>").unwrap().contains("&lt;script&gt;"));
        assert!(page("a.png", "application/octet-stream", b"x").unwrap().contains("data:image/png;base64,eA=="));
        for (n, m) in [
            ("a.svg", "image/svg+xml"),
            ("a.html", "text/html"),
            ("a.pdf", "application/pdf"),
            ("a.png", "image/png\" onload=\"x"),
        ] {
            assert!(page(n, m, b"x").is_none(), "{n}");
        }
    }
    #[test]
    fn address_books() {
        let v = read_vcards(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zoë Lee\\, Dr\r\nitem1.EMAIL;TYPE=work:zoe@x.\r\n org\r\nEMAIL:z@y.org\r\nEND:VCARD\r\nBEGIN:VCARD\r\n\
             FN;ENCODING=QUOTED-PRINTABLE;CHARSET=UTF-8:J=C3=B6rg=\r\n A\r\nEMAIL;INTERNET:j@x.org\r\nEND:VCARD\r\nBEGIN:VCARD\r\nFN:No mail\r\nEND:VCARD\r\n",
        );
        assert_eq!(v[0], ("Zoë Lee, Dr".into(), "zoe@x.org".into()));
        assert_eq!((v[1].1.as_str(), v.len()), ("z@y.org", 3));
        assert!(v[2].0.starts_with("Jörg"), "{v:?}");
    }
}
