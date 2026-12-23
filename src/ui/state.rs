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

/// Small once-a-second update, kept apart from the much larger scan result.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Live {
    pub auto: bool,
    pub interval: u64,
    pub scanning: bool,
    pub link: Option<Link>,
    pub rssi: Vec<i32>,
    pub latency: Vec<Latency>,
    pub test: Test,
}

pub struct State {
    pub live: Live,
    pub live_seq: u64,
    pub scan: Arc<str>,
    pub scan_seq: u64,
    pub scan_requested: bool,
    pub next_scan: Instant,
    pub quit: bool,
    clients: usize,
    /// When the last browser left, or when we started waiting for the first.
    alone_since: Instant,
    visited: bool,
}

pub struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    pub cancel_test: AtomicBool,
    keep_alive: bool,
}

impl Shared {
    pub fn new(interval: u64, keep_alive: bool) -> Shared {
        let now = Instant::now();
        let state = State {
            live: Live { auto: true, interval, ..Default::default() },
            live_seq: 1,
            scan: "".into(),
            scan_seq: 0,
            scan_requested: true,
            next_scan: now,
            quit: false,
            clients: 0,
            alone_since: now,
            visited: false,
        };
        Shared {
            state: Mutex::new(state),
            changed: Condvar::new(),
            cancel_test: AtomicBool::new(false),
            keep_alive,
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Changes the live state and wakes everyone who shows it.
    pub fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        change(&mut state);
        state.live_seq += 1;
        self.changed.notify_all();
    }

    pub fn publish_scan(&self, json: String) {
        self.update(|s| {
            s.scan = json.into();
            s.scan_seq += 1;
        });
    }

    /// Releases the lock until something changes or `timeout` passes.
    pub fn wait<'a>(&self, guard: MutexGuard<'a, State>, timeout: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(guard, timeout).unwrap().0
    }

    pub fn client_joined(&self) {
        self.update(|s| {
            s.clients += 1;
            s.visited = true;
        });
    }

    pub fn client_left(&self) {
        self.update(|s| {
            s.clients -= 1;
            s.alone_since = Instant::now();
        });
    }

    /// Blocks until the last browser window has been closed for a while.
    pub fn wait_until_idle(&self) {
        let mut state = self.lock();
        loop {
            let patience = if state.visited { RELOAD_GRACE } else { FIRST_VISIT };
            if !self.keep_alive && state.clients == 0 && state.alone_since.elapsed() > patience {
                state.quit = true;
                self.changed.notify_all();
                return;
            }
            state = self.wait(state, Duration::from_secs(1));
        }
    }
}

impl State {
    /// Work only happens while somebody is looking.
    pub fn watched(&self) -> bool {
        self.clients > 0
    }

    pub fn scan_due(&self) -> bool {
        // scanning steals airtime, which would skew a running speed test
        let scheduled = self.live.auto && self.watched() && Instant::now() >= self.next_scan;
        !self.live.test.running && (self.scan_requested || scheduled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_only_when_watched_and_not_testing() {
        let shared = Shared::new(5, false);
        assert!(shared.lock().scan_due(), "the first scan runs before any browser connects");
        shared.update(|s| s.scan_requested = false);
        assert!(!shared.lock().scan_due());
        shared.client_joined();
        assert!(shared.lock().scan_due());
        shared.update(|s| s.live.test.running = true);
        assert!(!shared.lock().scan_due());
        shared.update(|s| (s.live.test.running, s.live.auto) = (false, false));
        assert!(!shared.lock().scan_due());
        shared.client_left();
        assert!(!shared.lock().watched());
    }

    #[test]
    fn publishing_bumps_sequence_numbers() {
        let shared = Shared::new(5, false);
        let before = shared.lock().live_seq;
        shared.publish_scan("{}".into());
        let state = shared.lock();
        assert_eq!((state.scan_seq, state.live_seq, &*state.scan), (1, before + 1, "{}"));
    }
}
