//! The media server a Cast device fetches the live stream from
//! (docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md).
//!
//! It binds to the engine's address on the network that reaches the device, on a port
//! the system picks, and runs only while its [`MediaServer`] lives. A connection from
//! any address but the device's is closed before anything is read. A request is
//! HTTP/1.1 (or 1.0) `GET` or `HEAD`, with no body, under `/<token>/`, where the token is
//! 128 random bits made for this server; the rest of the path is looked up in the
//! [`LiveWindow`]. Anything else is answered with an error status and nothing from the
//! stream. The `Host` header must name the server's own address and port, so a page the
//! device loads can't reach it through a rebound name; `Origin` is not checked, since the
//! receiver app fetches from Google's origin, and every answer allows any origin.
//!
//! Each connection runs on its own thread, at most [`MAX_CONNECTIONS`] at once; a
//! request head over [`MAX_HEAD`] bytes, or one that doesn't arrive within
//! [`READ_TIMEOUT`], closes the connection.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use jstream_cast::hls::{Body, LiveWindow, PLAYLIST};

use super::CastError;

/// The most connections served at once; more are closed on arrival.
pub const MAX_CONNECTIONS: usize = 8;
/// The longest request head read, in bytes.
pub const MAX_HEAD: usize = 8 * 1024;
/// How long a connection may sit without sending a whole request.
pub const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// How long writing one answer may take.
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the accept loop looks at the stop flag.
const ACCEPT_POLL: Duration = Duration::from_millis(25);

/// The live stream, shared between the output thread that adds segments and the
/// server's connections.
pub type SharedWindow = Arc<Mutex<LiveWindow>>;

/// A running media server. Dropping it stops it.
#[derive(Debug)]
pub struct MediaServer {
    addr: SocketAddrV4,
    token: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl MediaServer {
    /// Starts serving `window` on `bind`, to `device` only.
    pub fn start(
        bind: Ipv4Addr,
        device: Ipv4Addr,
        window: SharedWindow,
    ) -> Result<Self, CastError> {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|_| CastError::Random)?;
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind((bind, 0))
            .map_err(|e| CastError::io("opening the cast media server", e))?;
        let SocketAddr::V4(addr) = listener
            .local_addr()
            .map_err(|e| CastError::io("reading the cast media server's address", e))?
        else {
            unreachable!("bound to an IPv4 address");
        };
        listener
            .set_nonblocking(true)
            .map_err(|e| CastError::io("setting up the cast media server", e))?;
        let stop = Arc::new(AtomicBool::new(false));
        let ctx = Arc::new(Ctx {
            host: addr.to_string(),
            prefix: format!("/{token}/"),
            window,
            active: AtomicUsize::new(0),
            stop: stop.clone(),
        });
        let thread = thread::Builder::new()
            .name("cast-media".into())
            .spawn(move || accept_loop(&listener, device, &ctx))
            .map_err(|e| CastError::io("starting the cast media server", e))?;
        tracing::info!(%addr, %device, "cast media server open");
        Ok(Self {
            addr,
            token,
            stop,
            thread: Some(thread),
        })
    }

    /// Where it listens.
    pub fn addr(&self) -> SocketAddrV4 {
        self.addr
    }

    /// The playlist's URL, as the device fetches it.
    pub fn playlist_url(&self) -> String {
        format!("http://{}/{}/{PLAYLIST}", self.addr, self.token)
    }
}

impl Drop for MediaServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        tracing::info!(addr = %self.addr, "cast media server closed");
    }
}

/// The engine's own address on the network that reaches `device`: the one the system
/// would send from. Nothing is sent.
pub fn local_addr_toward(device: Ipv4Addr) -> Result<Ipv4Addr, CastError> {
    let probe = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .map_err(|e| CastError::io("finding the address toward the Cast device", e))?;
    probe
        .connect((device, 9))
        .map_err(|e| CastError::io("finding the address toward the Cast device", e))?;
    match probe.local_addr() {
        Ok(SocketAddr::V4(a)) => Ok(*a.ip()),
        Ok(SocketAddr::V6(_)) => unreachable!("bound to an IPv4 address"),
        Err(e) => Err(CastError::io(
            "finding the address toward the Cast device",
            e,
        )),
    }
}

struct Ctx {
    host: String,
    prefix: String,
    window: SharedWindow,
    active: AtomicUsize,
    stop: Arc<AtomicBool>,
}

fn accept_loop(listener: &TcpListener, device: Ipv4Addr, ctx: &Arc<Ctx>) {
    while !ctx.stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                if peer.ip() != IpAddr::V4(device) {
                    tracing::warn!(%peer, "cast media server: closing a connection from another address");
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                if ctx.active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    ctx.active.fetch_sub(1, Ordering::AcqRel);
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                let conn_ctx = ctx.clone();
                let spawned =
                    thread::Builder::new()
                        .name("cast-media-conn".into())
                        .spawn(move || {
                            if let Err(e) = serve(stream, &conn_ctx) {
                                tracing::debug!(error = %e, "cast media connection ended");
                            }
                            conn_ctx.active.fetch_sub(1, Ordering::AcqRel);
                        });
                if spawned.is_err() {
                    ctx.active.fetch_sub(1, Ordering::AcqRel);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
            Err(e) => {
                tracing::warn!(error = %e, "cast media server accept");
                thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

/// A parsed request head.
#[derive(Debug, PartialEq, Eq)]
struct Request {
    head_only: bool,
    path: String,
    host: Option<String>,
    keep_alive: bool,
    has_body: bool,
}

/// Why a head isn't a request we serve: the status to answer with.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    BadRequest,
    MethodNotAllowed,
}

fn parse_head(head: &str) -> Result<Request, Refusal> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (first.next(), first.next(), first.next(), first.next())
    else {
        return Err(Refusal::BadRequest);
    };
    let http11 = match version {
        "HTTP/1.1" => true,
        "HTTP/1.0" => false,
        _ => return Err(Refusal::BadRequest),
    };
    let head_only = match method {
        "GET" => false,
        "HEAD" => true,
        _ => return Err(Refusal::MethodNotAllowed),
    };
    let mut req = Request {
        head_only,
        path: target.to_owned(),
        host: None,
        keep_alive: http11,
        has_body: false,
    };
    for line in lines.filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(Refusal::BadRequest)?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => {
                if req.host.is_some() {
                    return Err(Refusal::BadRequest);
                }
                req.host = Some(value.to_ascii_lowercase());
            }
            "connection" => {
                for token in value.split(',').map(|t| t.trim().to_ascii_lowercase()) {
                    match token.as_str() {
                        "close" => req.keep_alive = false,
                        "keep-alive" => req.keep_alive = true,
                        _ => {}
                    }
                }
            }
            "content-length" => req.has_body |= value != "0",
            "transfer-encoding" => req.has_body = true,
            _ => {}
        }
    }
    Ok(req)
}

/// The answer to one request: status, and the body if it is from the stream.
fn answer(req: &Request, ctx: &Ctx) -> (u16, Option<Body>) {
    if req.has_body || req.host.as_deref() != Some(ctx.host.as_str()) {
        return (400, None);
    }
    let Some(rest) = req.path.strip_prefix(&ctx.prefix) else {
        return (404, None);
    };
    let body = ctx.window.lock().ok().and_then(|w| w.get(rest));
    match body {
        Some(b) => (200, Some(b)),
        None => (404, None),
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    }
}

fn serve(mut stream: TcpStream, ctx: &Ctx) -> io::Result<()> {
    // The listener is non-blocking so the accept loop can see `stop`; on Windows an
    // accepted socket inherits that, and a read with nothing yet would fail at once
    // (WSAEWOULDBLOCK) and drop the device's request. Its timeouts bound it instead.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    stream.set_nodelay(true)?;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        // Read one head.
        let end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at;
            }
            if buf.len() > MAX_HEAD || ctx.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        if end > MAX_HEAD {
            return Ok(());
        }
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        buf.drain(..end + 4);
        let (status, body, keep_alive, head_only) = match parse_head(&head) {
            Ok(req) => {
                let (status, body) = answer(&req, ctx);
                (status, body, req.keep_alive && status == 200, req.head_only)
            }
            Err(Refusal::BadRequest) => (400, None, false, false),
            Err(Refusal::MethodNotAllowed) => (405, None, false, false),
        };
        write_answer(&mut stream, status, body.as_ref(), keep_alive, head_only)?;
        if !keep_alive {
            let _ = stream.shutdown(Shutdown::Write);
            return Ok(());
        }
    }
}

fn write_answer(
    stream: &mut TcpStream,
    status: u16,
    body: Option<&Body>,
    keep_alive: bool,
    head_only: bool,
) -> io::Result<()> {
    let (content_type, bytes): (&str, &[u8]) = match body {
        Some(b) => (b.content_type, &b.bytes),
        None => ("text/plain", b""),
    };
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-cache\r\nAccess-Control-Allow-Origin: *\r\n",
        reason(status),
        bytes.len()
    );
    if status == 405 {
        head.push_str("Allow: GET, HEAD\r\n");
    }
    head.push_str(if keep_alive {
        "Connection: keep-alive\r\n\r\n"
    } else {
        "Connection: close\r\n\r\n"
    });
    stream.write_all(head.as_bytes())?;
    if !head_only {
        stream.write_all(bytes)?;
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use std::time::Duration as D;

    use super::*;

    fn server() -> (MediaServer, SharedWindow) {
        let mut w = LiveWindow::new(3);
        w.set_init(vec![0xAA; 10]);
        w.push_segment(vec![1, 2, 3], D::from_secs(1));
        let window = Arc::new(Mutex::new(w));
        let s =
            MediaServer::start(Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST, window.clone()).unwrap();
        (s, window)
    }

    fn request(s: &MediaServer, raw: &str) -> String {
        let mut c = TcpStream::connect(s.addr()).unwrap();
        c.set_read_timeout(Some(D::from_secs(5))).unwrap();
        c.write_all(raw.as_bytes()).unwrap();
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    fn get(s: &MediaServer, path: &str) -> String {
        request(
            s,
            &format!(
                "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                s.addr()
            ),
        )
    }

    fn token_path(s: &MediaServer, name: &str) -> String {
        let url = s.playlist_url();
        let token = url.split('/').nth(3).unwrap().to_owned();
        format!("/{token}/{name}")
    }

    #[test]
    fn the_playlist_and_segments_are_served_under_the_token() {
        let (s, _) = server();
        assert!(
            s.playlist_url()
                .starts_with(&format!("http://{}/", s.addr()))
        );
        assert_eq!(s.playlist_url().split('/').nth(3).unwrap().len(), 32);
        let r = get(&s, &token_path(&s, "live.m3u8"));
        assert!(r.starts_with("HTTP/1.1 200 OK\r\n"), "{r}");
        assert!(r.contains("Content-Type: application/vnd.apple.mpegurl\r\n"));
        assert!(r.contains("Access-Control-Allow-Origin: *\r\n"));
        assert!(r.ends_with("seg0.m4s\n"));
        let r = get(&s, &token_path(&s, "seg0.m4s"));
        assert!(r.contains("Content-Length: 3\r\n"));
        assert!(r.ends_with("\r\n\r\n\u{1}\u{2}\u{3}"));
    }

    #[test]
    fn keep_alive_serves_several_requests_on_one_connection() {
        let (s, _) = server();
        let one = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\n\r\n",
            token_path(&s, "init.mp4"),
            s.addr()
        );
        let head = format!(
            "HEAD {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            token_path(&s, "init.mp4"),
            s.addr()
        );
        let r = request(&s, &(one + &head));
        assert_eq!(r.matches("HTTP/1.1 200 OK").count(), 2, "{r}");
        // The HEAD answer has the length but no body.
        assert!(r.ends_with("Content-Length: 10\r\nCache-Control: no-cache\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n"));
    }

    #[test]
    fn everything_else_is_refused() {
        let (s, _) = server();
        assert!(get(&s, "/live.m3u8").starts_with("HTTP/1.1 404"));
        assert!(get(&s, &format!("/{}/live.m3u8", "0".repeat(32))).starts_with("HTTP/1.1 404"));
        assert!(get(&s, &token_path(&s, "seg9.m4s")).starts_with("HTTP/1.1 404"));
        assert!(get(&s, &token_path(&s, "../../etc/passwd")).starts_with("HTTP/1.1 404"));
        let p = token_path(&s, "live.m3u8");
        let post = request(
            &s,
            &format!("POST {p} HTTP/1.1\r\nHost: {}\r\n\r\n", s.addr()),
        );
        assert!(post.starts_with("HTTP/1.1 405") && post.contains("Allow: GET, HEAD"));
        let wrong_host = request(
            &s,
            &format!("GET {p} HTTP/1.1\r\nHost: evil.example\r\n\r\n"),
        );
        assert!(wrong_host.starts_with("HTTP/1.1 400"));
        let no_host = request(&s, &format!("GET {p} HTTP/1.1\r\n\r\n"));
        assert!(no_host.starts_with("HTTP/1.1 400"));
        let body = request(
            &s,
            &format!(
                "GET {p} HTTP/1.1\r\nHost: {}\r\nContent-Length: 4\r\n\r\nabcd",
                s.addr()
            ),
        );
        assert!(body.starts_with("HTTP/1.1 400"));
        assert!(request(&s, "garbage\r\n\r\n").starts_with("HTTP/1.1 400"));
        let huge = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD));
        assert_eq!(request(&s, &huge), "");
    }

    #[test]
    fn other_addresses_are_closed_unread() {
        let mut w = LiveWindow::new(3);
        w.push_segment(vec![1], D::from_secs(1));
        // Admit only an address the test can't connect from.
        let s = MediaServer::start(
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(192, 0, 2, 1),
            Arc::new(Mutex::new(w)),
        )
        .unwrap();
        assert_eq!(get(&s, &token_path(&s, "live.m3u8")), "");
    }

    #[test]
    fn new_segments_show_up_and_dropping_the_server_closes_it() {
        let (s, window) = server();
        window
            .lock()
            .unwrap()
            .push_segment(vec![7], D::from_secs(1));
        assert!(get(&s, &token_path(&s, "live.m3u8")).contains("seg1.m4s"));
        let addr = s.addr();
        drop(s);
        assert!(TcpStream::connect_timeout(&addr.into(), D::from_millis(200)).is_err());
    }

    #[test]
    fn the_address_toward_loopback_is_loopback() {
        assert_eq!(
            local_addr_toward(Ipv4Addr::LOCALHOST).unwrap(),
            Ipv4Addr::LOCALHOST
        );
    }

    #[test]
    fn heads_parse() {
        let r = parse_head("GET /a HTTP/1.0\r\nHOST: X:1\r\nConnection: Keep-Alive").unwrap();
        assert_eq!(
            (r.host.as_deref(), r.keep_alive, r.head_only),
            (Some("x:1"), true, false)
        );
        assert_eq!(parse_head("GET /a HTTP/2"), Err(Refusal::BadRequest));
        assert_eq!(parse_head("GET /a b HTTP/1.1"), Err(Refusal::BadRequest));
        assert_eq!(
            parse_head("DELETE /a HTTP/1.1"),
            Err(Refusal::MethodNotAllowed)
        );
        assert_eq!(
            parse_head("GET /a HTTP/1.1\r\nHost: a\r\nHost: b"),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse_head("GET /a HTTP/1.1\r\nnocolon"),
            Err(Refusal::BadRequest)
        );
    }
}
