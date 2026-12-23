//! Loopback-only HTTP server with one server-sent event stream per browser window.

use super::state::Shared;
use super::workers;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::Duration;

const MAX_CONNECTIONS: usize = 32;
const MAX_REQUEST: u64 = 8 * 1024;

const PAGE: &str = include_str!("static/index.html");
const STYLE: &str = include_str!("static/app.css");
const SCRIPT: &str = include_str!("static/app.js");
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
        ("GET", "/app.js") => reply(&mut out, ok, "text/javascript; charset=utf-8", SCRIPT),
        ("GET", "/icon.svg") => reply(&mut out, ok, "image/svg+xml", ICON),
        ("GET", "/events") => {
            shared.client_joined();
            let result = stream_events(&mut out, shared);
            shared.client_left();
            result
        }
        ("POST", _) if !request.trusted => reply(&mut out, "403 Forbidden", "text/plain", "missing header"),
        ("POST", path) => match command(path, &request.query, shared) {
            true => reply(&mut out, ok, "application/json", "{}"),
            false => reply(&mut out, "404 Not Found", "text/plain", "unknown command"),
        },
        _ => reply(&mut out, "404 Not Found", "text/plain", "not found"),
    }
}
