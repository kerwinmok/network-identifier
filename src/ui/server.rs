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
