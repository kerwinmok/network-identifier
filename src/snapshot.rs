//! One complete scan result, shared by the dashboard, `--json` and `--cli`.

use crate::wifi::recommend::{Pick, recommend};
use crate::wifi::rf;
use crate::wifi::scanner::{Adapter, Link, ScanError, Scanner};
use crate::wifi::score::{Ranked, Winners, rank, winners};
use serde::Serialize;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    /// Unix time in milliseconds.
    pub time: u64,
    pub backend: &'static str,
    pub scan_ms: u64,
    pub error: Option<ScanError>,
    /// The same error in words.
    pub message: Option<String>,
    pub link: Option<Link>,
    pub adapter: Option<Adapter>,
    pub winners: Winners,
    pub channels: Vec<Pick>,
    pub networks: Vec<Ranked>,
}

pub fn take(scanner: &mut dyn Scanner) -> Snapshot {
    let started = Instant::now();
    let (found, error) = match scanner.scan() {
        Ok(networks) => (networks, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let radios = rf::radios(&found);
    let networks = rank(found, &radios);
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    Snapshot {
        time: time.as_millis() as u64,
        backend: scanner.backend(),
        scan_ms: started.elapsed().as_millis() as u64,
        message: error.as_ref().map(ToString::to_string),
        error,
        link: scanner.link().ok().flatten(),
        adapter: scanner.adapter(),
        winners: winners(&networks),
        channels: recommend(&radios),
        networks,
    }
}
