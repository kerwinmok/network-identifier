//! Loopback-only HTTP server with one server-sent event stream per browser window.

use super::state::Shared;
use super::workers;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::Duration;

const MAX_CONNECTIONS: usize = 32;
const MAX_REQUEST: u64 = 8 * 1024;

const PAGE: &str = include_str!("static/index.html");
const STYLE: &str = include_str!("static/app.css");
/// Loaded by the page in this order; `start.js` runs last.
const SCRIPTS: [(&str, &str); 4] = [
    ("/app.js", include_str!("static/app.js")),
    ("/help.js", include_str!("static/help.js")),
    ("/radar.js", include_str!("static/radar.js")),
    ("/start.js", include_str!("static/start.js")),
];
const ICON: &str = include_str!("static/icon.svg");

/// The page may load only its own files and talk only to this server.
const HEADERS: &str = "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; \
    img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\
    X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\n";

#[derive(Debug, Default, PartialEq)]
struct Request {
    method: String,
    path: String,
    query: String,
    host: String,
    /// Carries our custom header, which other websites cannot add without a CORS
    /// preflight that this server never grants.
    trusted: bool,
}

fn read_request(input: impl BufRead) -> Option<Request> {
    let mut input = input.take(MAX_REQUEST);
    let mut line = String::new();
    input.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let (method, target) = (words.next()?.to_string(), words.next()?);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut request = Request { method, path: path.into(), query: query.into(), ..Default::default() };
    loop {
        line.clear();
        if input.read_line(&mut line).ok()? == 0 {
            return None; // cut off or over the size limit
        }
        if line.trim().is_empty() {
            return Some(request);
        }
        let (name, value) = line.split_once(':')?;
        match name.to_ascii_lowercase().as_str() {
            "host" => request.host = value.trim().into(),
            "x-wifi-identifier" => request.trusted = true,
            _ => {}
        }
    }
}

/// Rejects other names that resolve to 127.0.0.1, which would let a website read scan
/// results through DNS rebinding.
fn local_host(host: &str, port: u16) -> bool {
    host.strip_suffix(&format!(":{port}")).is_some_and(|name| name == "127.0.0.1" || name == "localhost")
}

fn reply(out: &mut impl Write, status: &str, kind: &str, body: &str) -> io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n{HEADERS}\r\n{body}",
        body.len()
    )?;
    out.flush()
}

pub fn serve(listener: TcpListener, shared: Arc<Shared>) {
    let open = Arc::new(AtomicUsize::new(0));
    let port = listener.local_addr().map_or(0, |a| a.port());
    for stream in listener.incoming().flatten() {
        if open.load(SeqCst) >= MAX_CONNECTIONS {
            continue; // dropping the socket closes it
        }
        open.fetch_add(1, SeqCst);
        let (shared, count) = (shared.clone(), open.clone());
        let handler = move || {
            // the only errors here are browsers hanging up
            let _ = handle(stream, port, &shared);
            count.fetch_sub(1, SeqCst);
        };
        if std::thread::Builder::new().stack_size(256 * 1024).spawn(handler).is_err() {
            open.fetch_sub(1, SeqCst);
        }
    }
}

fn handle(stream: TcpStream, port: u16, shared: &Arc<Shared>) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut out = stream.try_clone()?;
    let Some(request) = read_request(BufReader::new(stream)) else {
        return reply(&mut out, "400 Bad Request", "text/plain", "bad request");
    };
    if !local_host(&request.host, port) {
        return reply(&mut out, "403 Forbidden", "text/plain", "unexpected host");
    }
    let ok = "200 OK";
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") => reply(&mut out, ok, "text/html; charset=utf-8", PAGE),
        ("GET", "/app.css") => reply(&mut out, ok, "text/css; charset=utf-8", STYLE),
        ("GET", "/icon.svg") => reply(&mut out, ok, "image/svg+xml", ICON),
        ("GET", "/events") => {
            shared.client_joined();
            let result = stream_events(&mut out, shared);
            shared.client_left();
            result
        }
        ("GET", path) if let Some((_, script)) = SCRIPTS.iter().find(|(name, _)| *name == path) => {
            reply(&mut out, ok, "text/javascript; charset=utf-8", script)
        }
        ("POST", _) if !request.trusted => reply(&mut out, "403 Forbidden", "text/plain", "missing header"),
        ("POST", path) => match command(path, &request.query, shared) {
            true => reply(&mut out, ok, "application/json", "{}"),
            false => reply(&mut out, "404 Not Found", "text/plain", "unknown command"),
        },
        _ => reply(&mut out, "404 Not Found", "text/plain", "not found"),
    }
}

fn command(path: &str, query: &str, shared: &Arc<Shared>) -> bool {
    match path {
        "/api/scan" => shared.update(|s| s.scan_requested = true),
        "/api/auto" => shared.update(|s| s.live.auto = query == "on=1"),
        "/api/interval" => {
            let seconds = query.strip_prefix("s=").and_then(|s| s.parse::<u64>().ok());
            let Some(seconds) = seconds.filter(|s| (2..=300).contains(s)) else { return false };
            shared.update(|s| s.live.interval = seconds);
        }
        "/api/test/start" => workers::start_test(shared),
        "/api/test/stop" => shared.cancel_test.store(true, SeqCst),
        "/api/location" => return super::open_location_settings(),
        _ => return false,
    }
    true
}

/// Pushes `scan` and `live` events until the browser goes away or the app quits.
fn stream_events(out: &mut TcpStream, shared: &Shared) -> io::Result<()> {
    write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n{HEADERS}\r\n")?;
    let (mut scan_seen, mut live_seen) = (0, 0);
    loop {
        let mut state = shared.lock();
        if state.scan_seq == scan_seen && state.live_seq == live_seen {
            state = shared.wait(state, Duration::from_secs(1));
        }
        if state.quit {
            return Ok(());
        }
        let scan = (state.scan_seq != scan_seen).then(|| state.scan.clone());
        let live = (state.live_seq != live_seen).then(|| serde_json::to_string(&state.live));
        (scan_seen, live_seen) = (state.scan_seq, state.live_seq);
        drop(state); // never hold the lock while a slow browser reads
        if let Some(Ok(json)) = &live {
            write!(out, "event: live\ndata: {json}\n\n")?;
        }
        if let Some(json) = &scan {
            write!(out, "event: scan\ndata: {json}\n\n")?;
        }
        if live.is_none() && scan.is_none() {
            write!(out, ": still here\n\n")?; // also how a closed window gets noticed
        }
        out.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn parses_requests() {
        let raw = "POST /api/interval?s=9 HTTP/1.1\r\nHost: 127.0.0.1:80\r\nX-Wifi-Identifier: 1\r\n\r\n";
        let request = read_request(raw.as_bytes()).unwrap();
        assert_eq!((request.method.as_str(), request.path.as_str()), ("POST", "/api/interval"));
        assert_eq!((request.query.as_str(), request.trusted), ("s=9", true));
        assert_eq!(read_request("GET / HTTP/1.1\r\nHost: x".as_bytes()), None);
        assert_eq!(read_request(format!("GET /{} HTTP/1.1\r\n", "a".repeat(9000)).as_bytes()), None);
    }

    #[test]
    fn accepts_only_loopback_names() {
        assert!(local_host("127.0.0.1:8080", 8080));
        assert!(local_host("localhost:8080", 8080));
        assert!(!local_host("evil.example:8080", 8080));
        assert!(!local_host("127.0.0.1:9", 8080));
        assert!(!local_host("", 8080));
    }

    fn exchange(request: &str) -> (String, Arc<Shared>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared::new(5, true));
        let server = shared.clone();
        std::thread::spawn(move || serve(listener, server));
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.replace("PORT", &port.to_string()).as_bytes()).unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        (text, shared)
    }

    #[test]
    fn serves_the_page_and_guards_commands() {
        let (page, _) = exchange("GET / HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n");
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("Content-Security-Policy"));
        for (path, _) in SCRIPTS {
            assert!(page.contains(&format!("src=\"{path}\"")), "{path} is not loaded");
            let (script, _) = exchange(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n"));
            assert!(script.contains("text/javascript") && script.contains("'use strict'"), "{path}");
        }
        let (rebound, _) = exchange("GET / HTTP/1.1\r\nHost: evil.example:PORT\r\n\r\n");
        assert!(rebound.starts_with("HTTP/1.1 403"));
        let (forged, shared) = exchange("POST /api/interval?s=9 HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\n\r\n");
        assert!(forged.starts_with("HTTP/1.1 403"));
        assert_eq!(shared.lock().live.interval, 5);
        let ours = "POST /api/interval?s=9 HTTP/1.1\r\nHost: 127.0.0.1:PORT\r\nX-Wifi-Identifier: 1\r\n\r\n";
        let (accepted, shared) = exchange(ours);
        assert!(accepted.starts_with("HTTP/1.1 200"));
        assert_eq!(shared.lock().live.interval, 9);
    }
}
