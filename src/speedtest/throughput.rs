//! Timed download and upload with a handful of parallel connections.

use super::http::Connection;
use serde::Serialize;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Limits that keep a test short on slow links and cheap on fast ones.
#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub streams: usize,
    pub duration: Duration,
    /// Extra time for the last upload to be acknowledged.
    pub grace: Duration,
    /// Also the size of each request; the public server refuses 100 MB and up.
    pub max_download: u64,
    pub max_upload: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            host: "speed.cloudflare.com".into(),
            port: 80,
            streams: 4,
            duration: Duration::from_secs(6),
            grace: Duration::from_secs(4),
            max_download: 90_000_000,
            max_upload: 50_000_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Download,
    Upload,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Outcome {
    pub down_mbps: f64,
    pub up_mbps: f64,
    pub bytes: u64,
    /// Local address the test left from, which reveals the adapter it used.
    pub local_ip: IpAddr,
}

const CHUNK: usize = 64 * 1024;
/// Small enough that even a very slow link moves one within the write timeout.
const UPLOAD_CHUNK: usize = 16 * 1024;
const TICK: Duration = Duration::from_millis(100);

fn mbps(bytes: u64, seconds: f64) -> f64 {
    if seconds > 0.0 { bytes as f64 * 8.0 / 1e6 / seconds } else { 0.0 }
}

/// Average rate after the first fifth, which TCP spends ramping up.
/// `samples` are (seconds, total bytes) pairs in time order.
fn steady_rate(samples: &[(f64, u64)]) -> f64 {
    let Some(&(end, total)) = samples.last() else { return 0.0 };
    let warm = samples.iter().find(|s| s.0 >= end * 0.2 && end - s.0 >= 0.3);
    let (start, before) = warm.copied().unwrap_or((0.0, 0));
    mbps(total - before, end - start)
}

/// State shared by the workers of one phase.
struct Shared<'a> {
    config: &'a Config,
    addr: SocketAddr,
    stop: AtomicBool,
    bytes: AtomicU64,
    problem: Mutex<Option<String>>,
}

impl Shared<'_> {
    fn connect(&self) -> std::io::Result<Connection<'_>> {
        Connection::open(self.addr, &self.config.host, &self.stop)
    }

    fn fail(&self, why: String) {
        // errors after a deliberate stop are just the workers being told to quit
        if !self.stop.load(Relaxed) {
            self.problem.lock().unwrap().get_or_insert(why);
        }
    }
}

/// Every worker asks for the whole budget, and all stop together once it is used up,
/// so no connection sits idle and drags the average down.
fn download_worker(shared: &Shared) -> Result<(), String> {
    let budget = shared.config.max_download;
    let mut buffer = vec![0u8; CHUNK];
    let mut connection = shared.connect().map_err(|e| e.to_string())?;
    let head = connection.get(&format!("/__down?bytes={budget}")).map_err(|e| e.to_string())?;
    if head.status != 200 {
        return Err(format!("test server answered {}", head.status));
    }
    while !shared.stop.load(Relaxed) {
        let n = connection.read(&mut buffer).map_err(|e| e.to_string())? as u64;
        if n == 0 {
            break;
        }
        if shared.bytes.fetch_add(n, Relaxed) + n >= budget {
            shared.stop.store(true, Relaxed);
        }
    }
    Ok(())
}
