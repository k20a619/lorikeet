//! "Sign in with Microsoft". The password is typed on Microsoft's own page; this app only gets a
//! renewal token, kept in the desktop wallet, and swaps it for short-lived access tokens.
use crate::net;
use crate::secret::{self, Lookup};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MAIL: &str = "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send";
pub const GRAPH: &str = "https://graph.microsoft.com/Mail.Send";
/// Only asked for when someone wants their Outlook address book here.
pub const CONTACTS: &str = "https://graph.microsoft.com/Contacts.Read";
/// Lorikeet's own registration with Microsoft, shared by everyone who uses the app. It isn't a secret:
/// desktop apps can't keep one, so the sign-in is protected by the one-time code challenge instead.
/// While this is empty, the sign-in window asks for an ID.
const APP_ID: &str = "6b38a250-34e3-4831-8fa8-447ea326a4b4";
const WAIT: Duration = Duration::from_secs(600);

fn login_base() -> String {
    test_server().unwrap_or("https://login.microsoftonline.com".into())
}
pub fn graph_base() -> String {
    test_server().unwrap_or("https://graph.microsoft.com".into())
}
fn test_server() -> Option<String> {
    if cfg!(feature = "testing") {
        std::env::var("LORIKEET_TEST_MICROSOFT").ok()
    } else {
        None
    }
}

pub fn built_in_app() -> String {
    if cfg!(feature = "testing") {
        if let Ok(id) = std::env::var("LORIKEET_TEST_APP_ID") {
            return id;
        }
    }
    APP_ID.into()
}

pub enum Fail {
    /// Microsoft withdrew the sign-in.
    Ended(String),
    Wallet,
    Net(String),
}

struct Flow {
    turn: u64,
    listeners: Vec<TcpListener>,
    client: String,
    verifier: String,
    state: String,
    redirect: String,
}
static FLOW: Mutex<Option<Flow>> = Mutex::new(None);
/// Goes up whenever a sign-in starts or is cancelled, so an older one stops waiting.
static TURN: AtomicU64 = AtomicU64::new(0);

type Cached = HashMap<(String, &'static str), (String, Instant)>;
static TOKENS: Mutex<Option<Cached>> = Mutex::new(None);

pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}
pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) => {
                out.push(v);
                i += 2;
            }
            None => out.push(if b[i] == b'+' { b' ' } else { b[i] }),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn random() -> Result<String, String> {
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| e.to_string())?;
    Ok(B64.encode(b))
}

pub fn is_app_id(s: &str) -> bool {
    s.len() == 36 && s.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// Prepares a sign-in and returns the page to open in the browser.
pub fn start(client: &str, email: &str, contacts: bool) -> Result<String, String> {
    if !is_app_id(client) {
        return Err("The application ID looks like 1a2b3c4d-1a2b-1a2b-1a2b-1a2b3c4d5e6f.".into());
    }
    let first = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = first.local_addr().map_err(|e| e.to_string())?.port();
    // Browsers may try either address for "localhost".
    let listeners: Vec<_> = std::iter::once(first).chain(TcpListener::bind(("::1", port)).ok()).collect();
    for l in &listeners {
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
    }
    let (verifier, state) = (random()?, random()?);
    let challenge = B64.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    let redirect = format!("http://localhost:{port}");
    let more = if contacts { format!(" {CONTACTS}") } else { String::new() };
    let scope = format!("openid email offline_access {MAIL} {GRAPH}{more}");
    let hint = if email.is_empty() { "&prompt=select_account".into() } else { format!("&login_hint={}", encode(email)) };
    let url = format!(
        "{}/common/oauth2/v2.0/authorize?client_id={client}&response_type=code&response_mode=query&redirect_uri={}&scope={}\
         &state={state}&code_challenge={challenge}&code_challenge_method=S256{hint}",
        login_base(),
        encode(&redirect),
        encode(&scope)
    );
    let turn = TURN.fetch_add(1, Ordering::SeqCst) + 1;
    *FLOW.lock().unwrap() = Some(Flow { turn, listeners, client: client.into(), verifier, state, redirect });
    Ok(url)
}
pub fn cancel() {
    TURN.fetch_add(1, Ordering::SeqCst);
    *FLOW.lock().unwrap() = None;
}

pub struct SignedIn {
    pub email: String,
    pub access: String,
    /// What goes in the wallet.
    pub secret: String,
}

/// Waits for the browser to come back, then finishes the sign-in.
pub fn finish() -> Result<SignedIn, String> {
    let f = FLOW.lock().unwrap().take().ok_or("Start the sign-in again.")?;
    let code = wait_for_code(&f)?;
    let body = format!(
        "client_id={}&grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}&scope={}",
        f.client,
        encode(&code),
        encode(&f.redirect),
        f.verifier,
        encode(&format!("openid email offline_access {MAIL}"))
    );
    let v = ask(&body).map_err(|e| match e {
        Fail::Ended(m) => format!("Microsoft didn't accept the sign-in: {m}"),
        _ => "Couldn't reach Microsoft. Check your connection and try again.".into(),
    })?;
    let text = |k: &str| v[k].as_str().map(str::to_string);
    let (Some(access), Some(refresh)) = (text("access_token"), text("refresh_token")) else {
        return Err("Microsoft didn't grant lasting access. Try again and accept the permissions.".into());
    };
    // This came straight from Microsoft over an encrypted connection, so it needs no signature check.
    let who: Value = text("id_token")
        .and_then(|t| B64.decode(t.split('.').nth(1)?).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let email = [&who["email"], &who["preferred_username"]].into_iter().filter_map(Value::as_str).find(|e| e.contains('@'));
    let email = email.ok_or("Microsoft didn't say which address this is.")?.to_lowercase();
    Ok(SignedIn { email, access, secret: json!({"client": f.client, "refresh": refresh}).to_string() })
}

fn wait_for_code(f: &Flow) -> Result<String, String> {
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        if TURN.load(Ordering::SeqCst) != f.turn {
            return Err("The sign-in was cancelled.".into());
        }
        for l in &f.listeners {
            if let Some(r) = l.accept().ok().and_then(|(s, _)| answer_browser(s, &f.state)) {
                return r;
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    Err("The sign-in took too long. Try again.".into())
}

/// None when the request isn't Microsoft's answer, such as a request for the page's icon.
fn answer_browser(mut s: TcpStream, state: &str) -> Option<Result<String, String>> {
    s.set_nonblocking(false).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut buf = Vec::new();
    let mut b = [0u8; 4096];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 65536 {
        match s.read(&mut b) {
            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&buf).into_owned();
    let r = read_answer(head.lines().next().unwrap_or(""), state);
    let (status, text) = match &r {
        Some(Ok(_)) => ("200 OK", "You can close this tab and go back to Lorikeet."),
        Some(Err(_)) => ("200 OK", "The sign-in didn't finish. Go back to Lorikeet to try again."),
        None => ("404 Not Found", "Not found"),
    };
    let page =
        format!("<!doctype html><meta charset=utf-8><title>Lorikeet</title><p style='font:18px sans-serif;margin:3em'>{text}");
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
    r
}
fn read_answer(line: &str, state: &str) -> Option<Result<String, String>> {
    let query = line.strip_prefix("GET /?")?.split(' ').next()?;
    let q: HashMap<&str, String> = query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k, decode(v))).collect();
    // Anything without our own random value could come from another web page.
    if q.get("state").map(String::as_str) != Some(state) {
        return None;
    }
    if let Some(code) = q.get("code") {
        return Some(Ok(code.clone()));
    }
    let why = q.get("error").map(String::as_str).unwrap_or("");
    let detail = q.get("error_description").and_then(|d| d.lines().next()).unwrap_or(why);
    Some(Err(if why == "access_denied" {
        "You didn't allow access, so nothing was added.".into()
    } else {
        format!("Microsoft said: {detail}")
    }))
}

fn ask(body: &str) -> Result<Value, Fail> {
    let url = format!("{}/common/oauth2/v2.0/token", login_base());
    let (status, body) =
        net::post(&url, "Content-Type: application/x-www-form-urlencoded\r\n", body.as_bytes()).map_err(|e| Fail::Net(e.why))?;
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    match status {
        200 => Ok(v),
        // Only these mean the user has to sign in again. Everything else may pass by itself.
        400 | 401
            if matches!(
                v["error"].as_str(),
                Some("invalid_grant" | "interaction_required" | "consent_required" | "unauthorized_client" | "invalid_client")
            ) =>
        {
            let why = v["error_description"].as_str().and_then(|d| d.lines().next()).or(v["error"].as_str()).unwrap_or_default();
            Err(Fail::Ended(why.to_string()))
        }
        _ => Err(Fail::Net(format!("Microsoft's sign-in service answered {status}: {}", v["error"].as_str().unwrap_or("")))),
    }
}

/// A current access token for this account, renewed when it is about to run out.
pub fn token(email: &str, scope: &'static str) -> Result<String, Fail> {
    // Held during the request, so several connections don't all renew at once.
    let mut g = TOKENS.lock().unwrap();
    let cache = g.get_or_insert_default();
    let key = (email.to_string(), scope);
    if let Some((t, until)) = cache.get(&key) {
        if Instant::now() < *until {
            return Ok(t.clone());
        }
    }
    let saved = match secret::get(email) {
        Lookup::Found(s) => s,
        Lookup::Missing => return Err(Fail::Ended("no saved sign-in".into())),
        Lookup::NotReady => return Err(Fail::Wallet),
    };
    let saved: Value = serde_json::from_str(&saved).map_err(|_| Fail::Ended("the saved sign-in is damaged".into()))?;
    let (client, refresh) = (saved["client"].as_str().unwrap_or(""), saved["refresh"].as_str().unwrap_or(""));
    let v = ask(&format!(
        "client_id={}&grant_type=refresh_token&refresh_token={}&scope={}",
        encode(client),
        encode(refresh),
        encode(&format!("offline_access {scope}"))
    ))?;
    let access = v["access_token"].as_str().ok_or_else(|| Fail::Net("no token in the answer".into()))?.to_string();
    if let Some(new) = v["refresh_token"].as_str().filter(|r| *r != refresh) {
        // The old one keeps working for a while, so a failed save is tried again next time.
        if let Err(e) = secret::set(email, &json!({"client": client, "refresh": new}).to_string()) {
            eprintln!("the renewed Microsoft sign-in wasn't saved: {e}");
        }
    }
    let secs = v["expires_in"].as_u64().unwrap_or(3600);
    cache.insert(key, (access.clone(), Instant::now() + Duration::from_secs(secs.saturating_sub(300))));
    Ok(access)
}
/// Drops cached tokens after a server refused one, or after a new sign-in.
pub fn forget(email: &str) {
    if let Some(c) = TOKENS.lock().unwrap().as_mut() {
        c.retain(|k, _| k.0 != email);
    }
}

/// The login line both mail protocols use with a token.
pub fn xoauth2(email: &str, token: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("user={email}\x01auth=Bearer {token}\x01\x01"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answers_from_the_browser() {
        assert_eq!(read_answer("GET /?code=a%2Fb&state=s1 HTTP/1.1", "s1"), Some(Ok("a/b".into())));
        assert_eq!(read_answer("GET /?code=a&state=other HTTP/1.1", "s1"), None, "a forged answer is ignored");
        assert_eq!(read_answer("GET /favicon.ico HTTP/1.1", "s1"), None);
        assert!(read_answer("GET /?error=access_denied&state=s1 HTTP/1.1", "s1").unwrap().unwrap_err().contains("allow"));
        assert_eq!(decode(&encode("a b+c/é%")), "a b+c/é%");
        assert_eq!(decode("%"), "%");
        assert!(is_app_id("1a2b3c4d-1a2b-1a2b-1a2b-1a2b3c4d5e6f") && !is_app_id("hello"));
        assert!(APP_ID.is_empty() || is_app_id(APP_ID));
    }
}
