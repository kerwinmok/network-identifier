//! Just enough HTTP/1.1 to move test bytes. The payload is throwaway, so this uses
//! plain HTTP and spares the binary a TLS stack.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a quiet read waits before looking at the stop flag again.
const READ_POLL: Duration = Duration::from_millis(200);
/// A stalled write cannot be resumed safely, so this one ends the connection.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Socket that gives up once `stop` is set. Shutting a socket down from another thread
/// does not wake a blocked read on Windows, so reads poll instead.
struct Stoppable<'a> {
    socket: TcpStream,
    stop: &'a AtomicBool,
}

impl Stoppable<'_> {
    fn check(&self) -> io::Result<()> {
        match self.stop.load(Relaxed) {
            true => Err(io::ErrorKind::ConnectionAborted.into()),
            false => Ok(()),
        }
    }
}

impl Read for Stoppable<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            self.check()?;
            match self.socket.read(buffer) {
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                result => return result,
            }
        }
    }
}

impl Write for Stoppable<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.socket.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

pub struct Connection<'a> {
    stream: BufReader<Stoppable<'a>>,
    host: &'a str,
}

pub struct Head {
    pub status: u16,
    pub length: Option<u64>,
}

impl<'a> Connection<'a> {
    pub fn open(addr: SocketAddr, host: &'a str, stop: &'a AtomicBool) -> io::Result<Connection<'a>> {
        let socket = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(READ_POLL))?;
        socket.set_write_timeout(Some(WRITE_TIMEOUT))?;
        Ok(Connection { stream: BufReader::with_capacity(16 * 1024, Stoppable { socket, stop }), host })
    }

    pub fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buffer)
    }

    pub fn get(&mut self, path: &str) -> io::Result<Head> {
        let request = format!("GET {path} HTTP/1.1\r\nHost: {}\r\nAccept: */*\r\n\r\n", self.host);
        self.stream.get_mut().write_all(request.as_bytes())?;
        self.head()
    }

    /// Sends `size` bytes from a repeating chunk and waits for the server's reply.
    pub fn post(&mut self, path: &str, size: u64, chunk: &[u8]) -> io::Result<Head> {
        let host = self.host;
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\n\r\n"
        );
        let out = self.stream.get_mut();
        out.write_all(request.as_bytes())?;
        let mut left = size;
        while left > 0 {
            let n = left.min(chunk.len() as u64) as usize;
            out.write_all(&chunk[..n])?;
            left -= n as u64;
        }
        let head = self.head()?;
        // drain the short reply so the connection can be reused
        if let Some(length) = head.length {
            io::copy(&mut (&mut self.stream).take(length), &mut io::sink())?;
        }
        Ok(head)
    }

    fn head(&mut self) -> io::Result<Head> {
        // a cap keeps a misbehaving server from feeding us endless headers
        let mut limited = (&mut self.stream).take(16 * 1024);
        let mut line = String::new();
        limited.read_line(&mut line)?;
        let status = line.split_whitespace().nth(1).and_then(|s| s.parse().ok());
        let status = status.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not an HTTP reply"))?;
        let mut length = None;
        loop {
            line.clear();
            if limited.read_line(&mut line)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if line.trim().is_empty() {
                return Ok(Head { status, length });
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().ok();
            }
        }
    }
}
