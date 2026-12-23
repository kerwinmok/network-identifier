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

/// Uploads in growing requests and counts only what the server acknowledged: bytes
/// sitting in local socket buffers have not been sent yet. Returns this worker's Mbps.
fn upload_worker(shared: &Shared, deadline: Instant, live: &Mutex<f64>) -> Result<f64, String> {
    let chunk = [0x5au8; UPLOAD_CHUNK];
    let budget = shared.config.max_upload / shared.config.streams as u64;
    let mut connection = shared.connect().map_err(|e| e.to_string())?;
    let (mut size, mut sent, mut requests) = (128 * 1024u64, 0u64, 0u32);
    let (mut counted, mut seconds, mut rate) = (0u64, 0.0, 0.0);
    while !shared.stop.load(Relaxed) && sent < budget {
        size = size.min(budget - sent);
        let started = Instant::now();
        let head = match connection.post("/__up", size, &chunk) {
            Ok(head) => head,
            // a half-finished request is not evidence of anything; keep what was acknowledged
            Err(_) if requests > 0 => break,
            Err(e) => return Err(e.to_string()),
        };
        if head.status != 200 {
            return Err(format!("test server answered {}", head.status));
        }
        let took = started.elapsed().as_secs_f64();
        shared.bytes.fetch_add(size, Relaxed);
        sent += size;
        requests += 1;
        // the first request pays for connection ramp-up, so later ones replace it
        if requests == 2 {
            (counted, seconds) = (0, 0.0);
        }
        counted += size;
        seconds += took;
        let previous = std::mem::replace(&mut rate, mbps(counted, seconds));
        *live.lock().unwrap() += rate - previous;
        let left = deadline.saturating_duration_since(Instant::now()).as_secs_f64();
        if left <= 0.0 || head.length.is_none() {
            break;
        }
        // aim for about a second per request, and never more than fits before the deadline
        let per_second = size as f64 / took.max(0.001);
        size = (per_second * left.min(1.0)).clamp(64.0 * 1024.0, 16.0 * 1024.0 * 1024.0) as u64;
    }
    Ok(rate)
}

fn resolve(config: &Config) -> Result<(SocketAddr, IpAddr), String> {
    let addrs = (config.host.as_str(), config.port).to_socket_addrs();
    let addrs = addrs.map_err(|_| format!("could not look up {}; is there internet access?", config.host))?;
    let mut last = format!("no address found for {}", config.host);
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
            Ok(stream) => return Ok((addr, stream.local_addr().map_err(|e| e.to_string())?.ip())),
            Err(e) => last = format!("could not reach {}: {e}", config.host),
        }
    }
    Err(last)
}

/// Runs one phase, calling `report` with the current Mbps about ten times a second.
fn phase(
    kind: Phase,
    config: &Config,
    addr: SocketAddr,
    cancel: &AtomicBool,
    report: &dyn Fn(Phase, f64),
) -> Result<(f64, u64), String> {
    let shared = Shared {
        config,
        addr,
        stop: AtomicBool::new(false),
        bytes: AtomicU64::new(0),
        problem: Mutex::default(),
    };
    let live = Mutex::new(0.0);
    let started = Instant::now();
    let deadline = started + config.duration;
    let limit = if kind == Phase::Upload { deadline + config.grace } else { deadline };
    let mut samples = vec![(0.0, 0)];
    std::thread::scope(|scope| {
        let worker = || {
            let result = match kind {
                Phase::Download => download_worker(&shared),
                Phase::Upload => upload_worker(&shared, deadline, &live).map(drop),
            };
            result.unwrap_or_else(|why| shared.fail(why));
        };
        let spawn = |_| std::thread::Builder::new().stack_size(128 * 1024).spawn_scoped(scope, worker);
        let workers: Vec<_> = (0..config.streams).filter_map(|i| spawn(i).ok()).collect();
        while workers.iter().any(|w| !w.is_finished()) {
            std::thread::sleep(TICK);
            samples.push((started.elapsed().as_secs_f64(), shared.bytes.load(Relaxed)));
            let rate = match kind {
                Phase::Download => steady_rate(&samples[samples.len().saturating_sub(6)..]),
                Phase::Upload => *live.lock().unwrap(),
            };
            report(kind, rate);
            if cancel.load(Relaxed) || Instant::now() >= limit {
                shared.stop.store(true, Relaxed);
            }
        }
    });
    if cancel.load(Relaxed) {
        return Err("cancelled".into());
    }
    let bytes = shared.bytes.load(Relaxed);
    if bytes == 0 {
        let why = shared.problem.lock().unwrap().take();
        return Err(why.unwrap_or_else(|| "no data got through in time".into()));
    }
    let rate = match kind {
        Phase::Download => steady_rate(&samples),
        Phase::Upload => *live.lock().unwrap(),
    };
    Ok((rate, bytes))
}

/// Measures download, then upload. Returns early with an error when `cancel` is set.
pub fn run(config: &Config, cancel: &AtomicBool, report: &dyn Fn(Phase, f64)) -> Result<Outcome, String> {
    let (addr, local_ip) = resolve(config)?;
    let (down_mbps, received) = phase(Phase::Download, config, addr, cancel, report)?;
    let (up_mbps, sent) = phase(Phase::Upload, config, addr, cancel, report)?;
    Ok(Outcome { down_mbps, up_mbps, bytes: received + sent, local_ip })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// A tiny stand-in for the public test server.
    fn serve(status: &'static str) -> Config {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || answer(stream, status));
            }
        });
        Config {
            host: "127.0.0.1".into(),
            port,
            streams: 2,
            duration: Duration::from_millis(600),
            grace: Duration::from_millis(500),
            max_download: 4_000_000,
            max_upload: 2_000_000,
        }
    }

    fn answer(stream: TcpStream, status: &str) -> Option<()> {
        let mut out = stream.try_clone().ok()?;
        let mut input = BufReader::new(stream);
        loop {
            let (mut first, mut line, mut length) = (String::new(), String::new(), 0u64);
            input.read_line(&mut first).ok().filter(|&n| n > 0)?;
            while line != "\r\n" {
                line.clear();
                input.read_line(&mut line).ok().filter(|&n| n > 0)?;
                if let Some(v) = line.strip_prefix("Content-Length: ") {
                    length = v.trim().parse().ok()?;
                }
            }
            std::io::copy(&mut (&mut input).take(length), &mut std::io::sink()).ok()?;
            let size: usize = match first.split_once("bytes=") {
                Some((_, rest)) => rest.split(' ').next()?.parse().ok()?,
                None => 2,
            };
            write!(out, "HTTP/1.1 {status}\r\nContent-Length: {size}\r\n\r\n").ok()?;
            out.write_all(&vec![0; size]).ok()?;
        }
    }

    #[test]
    fn measures_both_directions() {
        let config = serve("200 OK");
        let phases = Mutex::new(Vec::new());
        let report = |phase, _| phases.lock().unwrap().push(phase);
        let out = run(&config, &AtomicBool::new(false), &report).unwrap();
        assert!(out.down_mbps > 0.0 && out.up_mbps > 0.0, "{out:?}");
        assert!(out.bytes >= 4_000_000);
        assert_eq!(out.local_ip, IpAddr::from([127, 0, 0, 1]));
        assert!(phases.lock().unwrap().contains(&Phase::Upload));
    }

    #[test]
    fn stops_when_cancelled() {
        let config = Config { duration: Duration::from_secs(30), max_download: u64::MAX / 2, ..stall() };
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                cancel.store(true, Relaxed);
            });
            run(&config, &cancel, &|_, _| {})
        });
        assert_eq!(result, Err("cancelled".into()));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    /// A server that accepts and then never says a word.
    fn stall() -> Config {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || listener.incoming().collect::<Vec<_>>());
        Config { host: "127.0.0.1".into(), port, streams: 2, ..Default::default() }
    }

    #[test]
    fn times_out_and_reports_refusals() {
        let config = Config { duration: Duration::from_millis(300), ..stall() };
        let result = run(&config, &AtomicBool::new(false), &|_, _| {});
        assert_eq!(result, Err("no data got through in time".into()));
        let result = run(&serve("429 Too Many"), &AtomicBool::new(false), &|_, _| {});
        assert_eq!(result, Err("test server answered 429".into()));
    }

    #[test]
    fn ignores_the_ramp_up() {
        // 1 MB in the slow first second, then 10 MB each second
        let samples = [(0.0, 0), (1.0, 1_000_000), (2.0, 11_000_000), (3.0, 21_000_000), (4.0, 31_000_000)];
        assert_eq!(steady_rate(&samples), 80.0);
        assert_eq!(steady_rate(&[]), 0.0);
    }
}
