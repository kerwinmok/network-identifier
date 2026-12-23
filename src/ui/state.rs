//! State shared between the scan loop, the live-stats loop and browser connections.

use crate::speedtest::latency::Latency;
use crate::speedtest::throughput::{Outcome, Phase};
use crate::wifi::scanner::Link;
use serde::Serialize;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A page reload drops and reopens its connection, so wait this long before quitting.
const RELOAD_GRACE: Duration = Duration::from_secs(4);
/// Quit if no browser ever shows up.
const FIRST_VISIT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Default, Serialize)]
pub struct Test {
    pub running: bool,
    pub phase: Option<Phase>,
    pub mbps: f64,
    pub result: Option<Outcome>,
    /// Whether the traffic really left through the Wi-Fi adapter.
    pub via_wifi: Option<bool>,
    pub error: Option<String>,
}
