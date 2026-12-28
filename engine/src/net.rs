//! Encrypted connections shared by IMAP, SMTP and one-click unsubscribe.
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub type Tls = StreamOwned<ClientConnection, TcpStream>;

/// How a plain connection asks to become encrypted.
#[derive(Clone, Copy, PartialEq)]
pub enum Start {
    Tls,
    Imap,
    Smtp,
}

fn config(loopback: bool) -> Arc<ClientConfig> {
    static WEB: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    static LOCAL: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    #[allow(deprecated)]
    let builder = ClientConfig::builder;
    if loopback {
        return LOCAL
            .get_or_init(|| {
                Arc::new(builder().dangerous().with_custom_certificate_verifier(Arc::new(local::AcceptAny)).with_no_client_auth())
            })
            .clone();
    }
    WEB.get_or_init(|| {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Arc::new(builder().with_root_certificates(roots).with_no_client_auth())
    })
    .clone()
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !(v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_multicast()
                || v.is_broadcast()
                || (v.octets()[0] == 100 && v.octets()[1] & 0xc0 == 64))
        }
        IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(v4) => is_public(v4.into()),
            None => {
                !(v.is_loopback()
                    || v.is_unspecified()
                    || v.is_multicast()
                    || v.segments()[0] & 0xfe00 == 0xfc00
                    || v.segments()[0] & 0xffc0 == 0xfe80)
            }
        },
    }
}

/// Opens an encrypted connection. `public_only` refuses addresses inside the home network, for
/// links that came from an email.
pub fn open(host: &str, port: u16, start: Start, public_only: bool) -> Result<Tls> {
    let mut last = Error::new(ErrorKind::NotFound, "no address found");
    let mut tcp = None;
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    for addr in &addrs {
        if public_only && !is_public(addr.ip()) {
            return Err(Error::new(ErrorKind::PermissionDenied, "address is not public"));
        }
        match TcpStream::connect_timeout(addr, Duration::from_secs(8)) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last = e,
        }
    }
    let Some(mut tcp) = tcp else { return Err(last) };
    let sock = socket2::SockRef::from(&tcp);
    sock.set_tcp_nodelay(true)?;
    // Notice a dead connection (sleep, Wi-Fi change) in about a minute instead of hours.
    sock.set_tcp_keepalive(
        &socket2::TcpKeepalive::new().with_time(Duration::from_secs(30)).with_interval(Duration::from_secs(10)).with_retries(3),
    )?;
    sock.set_tcp_user_timeout(Some(Duration::from_secs(40)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(30)))?;
    tcp.set_read_timeout(Some(Duration::from_secs(45)))?;
    let bad = |m: &str| Error::new(ErrorKind::InvalidData, m.to_string());
    match start {
        Start::Tls => {}
        Start::Imap => {
            plain_line(&mut tcp)?;
            tcp.write_all(b"K0 STARTTLS\r\n")?;
            loop {
                let l = plain_line(&mut tcp)?;
                if l.starts_with("K0 OK") {
                    break;
                }
                if l.starts_with("K0") {
                    return Err(bad("the server does not offer encryption"));
                }
            }
        }
        Start::Smtp => {
            let mut step = |say: &str, want: &str| -> Result<()> {
                if !say.is_empty() {
                    tcp.write_all(say.as_bytes())?;
                }
                loop {
                    let l = plain_line(&mut tcp)?;
                    if l.as_bytes().get(3) != Some(&b'-') {
                        return if l.starts_with(want) { Ok(()) } else { Err(bad("the server does not offer encryption")) };
                    }
                }
            };
            step("", "220")?;
            step("EHLO localhost\r\n", "250")?;
            step("STARTTLS\r\n", "220")?;
        }
    }
    let loopback = addrs.iter().all(|a| a.ip().is_loopback());
    let name = ServerName::try_from(host.to_string()).map_err(|e| bad(&e.to_string()))?;
    let conn = ClientConnection::new(config(loopback), name).map_err(|e| bad(&e.to_string()))?;
    Ok(StreamOwned::new(conn, tcp))
}

/// Reads one byte at a time so nothing past the line is swallowed before encryption starts.
fn plain_line(s: &mut TcpStream) -> Result<String> {
    let mut out = Vec::new();
    let mut b = [0u8];
    while out.len() < 4096 {
        s.read_exact(&mut b)?;
        if b[0] == b'\n' {
            break;
        }
        out.push(b[0]);
    }
    Ok(String::from_utf8_lossy(&out).trim_end().to_string())
}

/// Sends the one-click unsubscribe request from RFC 8058. No cookies, no redirects followed.
pub fn unsubscribe(url: &str) -> std::result::Result<(), String> {
    let fail = || "The sender's unsubscribe service didn't answer.".to_string();
    let rest = url.strip_prefix("https://").ok_or("That unsubscribe link isn't secure.")?;
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(cut);
    let path = path.split('#').next().unwrap_or("");
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    let (name, port) = match host.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| fail())?),
        None => (host, 443),
    };
    if name.is_empty() || host.contains('@') || url.chars().any(|c| c.is_control() || c == ' ') {
        return Err(fail());
    }
    let mut s = open(name, port, Start::Tls, true).map_err(|_| fail())?;
    let body = "List-Unsubscribe=One-Click";
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mail\r\nContent-Type: application/x-www-form-urlencoded\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .and_then(|_| s.flush())
    .map_err(|_| fail())?;
    let mut b = [0u8; 12];
    s.read_exact(&mut b).map_err(|_| fail())?;
    if b[9] == b'2' || b[9] == b'3' {
        Ok(())
    } else {
        Err(fail())
    }
}

pub struct PostFail {
    /// The request may have arrived even though no answer came back.
    pub sent: bool,
    pub why: String,
}

/// Sends one HTTPS request to a fixed service. `headers` holds complete lines.
pub fn post(url: &str, headers: &str, body: &[u8]) -> std::result::Result<(u16, Vec<u8>), PostFail> {
    request("POST", url, headers, body)
}
pub fn get(url: &str, headers: &str) -> std::result::Result<(u16, Vec<u8>), PostFail> {
    request("GET", url, headers, b"")
}
fn request(how: &str, url: &str, headers: &str, body: &[u8]) -> std::result::Result<(u16, Vec<u8>), PostFail> {
    let fail = |sent: bool| move |e: Error| PostFail { sent, why: e.to_string() };
    let bad = || PostFail { sent: false, why: "bad address".into() };
    let (host, path) = url.strip_prefix("https://").and_then(|r| r.split_once('/')).ok_or_else(bad)?;
    let (name, port) = match host.split_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| bad())?),
        None => (host, 443),
    };
    let mut s = open(name, port, Start::Tls, false).map_err(fail(false))?;
    let head = format!(
        "{how} /{path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mail\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).and_then(|_| s.flush()).map_err(fail(false))?;
    s.write_all(body).and_then(|_| s.flush()).map_err(fail(true))?;
    let mut out = Vec::new();
    let mut b = [0u8; 8192];
    loop {
        if let Some(r) = answer(&out, false) {
            return Ok(r);
        }
        match s.read(&mut b) {
            Ok(n) if n > 0 && out.len() < 4 << 20 => out.extend_from_slice(&b[..n]),
            // Some servers just close the connection at the end.
            _ => return answer(&out, true).ok_or(PostFail { sent: true, why: "no complete answer".into() }),
        }
    }
}

/// Reads a finished HTTP answer, or None while more is on its way.
fn answer(raw: &[u8], closed: bool) -> Option<(u16, Vec<u8>)> {
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&raw[..at]).to_ascii_lowercase();
    let status = head.split(' ').nth(1)?.parse().ok()?;
    let mut rest = &raw[at..];
    let field = |k: &str| head.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
    if field("transfer-encoding:").is_some_and(|v| v.contains("chunked")) {
        let mut out = Vec::new();
        loop {
            let i = rest.windows(2).position(|w| w == b"\r\n")?;
            let size = std::str::from_utf8(&rest[..i]).ok()?.split(';').next()?.trim();
            let n = usize::from_str_radix(size, 16).ok()?;
            if n == 0 {
                return Some((status, out));
            }
            out.extend_from_slice(rest.get(i + 2..(i + 2).checked_add(n)?)?);
            rest = rest.get(i + 2 + n + 2..)?;
        }
    }
    match field("content-length:").and_then(|v| v.parse::<usize>().ok()) {
        Some(n) => rest.get(..n).map(|b| (status, b.to_vec())),
        None => (closed || status == 204).then(|| (status, rest.to_vec())),
    }
}

/// Proton Mail Bridge and other helpers on this PC use self-made certificates, so those are
/// accepted for loopback addresses only.
mod local {
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, Error, SignatureScheme};

    #[derive(Debug)]
    pub struct AcceptAny;
    impl ServerCertVerifier for AcceptAny {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<ServerCertVerified, Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        #[allow(deprecated)]
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_http_answers() {
        let r = |s: &str, closed| answer(s.as_bytes(), closed);
        assert_eq!(r("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi", false), Some((200, b"hi".to_vec())));
        assert_eq!(r("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhi", true), None, "cut short");
        assert_eq!(
            r("HTTP/1.1 400 Bad\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n1\r\n!\r\n0\r\n\r\n", false),
            Some((400, b"hi!".to_vec()))
        );
        assert_eq!(r("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhi", true), None);
        assert_eq!(r("HTTP/1.1 202 Accepted\r\n\r\n", false), None);
        assert_eq!(r("HTTP/1.1 202 Accepted\r\n\r\n", true), Some((202, vec![])));
    }
    #[test]
    fn home_network_is_not_public() {
        for ip in
            ["127.0.0.1", "10.0.0.4", "192.168.1.1", "100.72.0.1", "169.254.1.1", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1"]
        {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_public("8.8.8.8".parse().unwrap()));
        assert!(unsubscribe("https://127.0.0.1/x").is_err());
        assert!(unsubscribe("http://example.com/x").is_err());
    }
}
