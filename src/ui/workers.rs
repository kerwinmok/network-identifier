//! Background loops that feed the dashboard.

use super::state::{Shared, Test};
use crate::snapshot;
use crate::speedtest::latency::{Window, summarize};
use crate::speedtest::ping::Pinger;
use crate::speedtest::throughput::{self, Config};
use crate::wifi::scanner::{Adapter, platform};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

const INTERNET: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);

/// Scans on schedule or on request until the app quits.
pub fn scan_loop(shared: &Shared) {
    let mut scanner = platform();
    loop {
        let mut state = shared.lock();
        while !state.quit && !state.scan_due() {
            state = shared.wait(state, Duration::from_millis(500));
        }
        if state.quit {
            return;
        }
        drop(state);
        shared.update(|s| (s.scan_requested, s.live.scanning) = (false, true));
        let snapshot = snapshot::take(scanner.as_mut());
        let json = serde_json::to_string(&snapshot).unwrap_or_default();
        shared.update(|s| {
            s.live.scanning = false;
            s.next_scan = Instant::now() + Duration::from_secs(s.live.interval);
        });
        shared.publish_scan(json);
    }
}

fn first_ipv4(adapter: &Adapter) -> Option<Ipv4Addr> {
    adapter.ipv4.first()?.split('/').next()?.parse().ok()
}

/// Samples link rate, RSSI and latency about once a second.
pub fn live_loop(shared: &Shared) {
    let mut scanner = platform();
    let pinger = Pinger::new();
    let mut rssi = Window::new();
    let mut probes = [Window::new(), Window::new()];
    let mut adapter: Option<Adapter> = None;
    let mut last_bssid = None;
    for tick in 0u64.. {
        let started = Instant::now();
        let link = scanner.link().ok().flatten();
        let bssid = link.as_ref().and_then(|l| l.bssid.clone());
        // addresses rarely change, so refresh them on roaming and every ten seconds
        if bssid != last_bssid || tick % 10 == 0 {
            adapter = scanner.adapter();
        }
        if link.is_none() {
            rssi.clear();
            probes.iter_mut().for_each(Window::clear);
        }
        last_bssid = bssid;
        if let Some(dbm) = link.as_ref().and_then(|l| l.rssi) {
            rssi.push(dbm);
        }
        let source = link.as_ref().and(adapter.as_ref()).and_then(first_ipv4);
        let gateway = match adapter.as_ref().and_then(|a| a.gateway) {
            Some(IpAddr::V4(ip)) => Some(ip),
            _ => None,
        };
        let mut latency = Vec::new();
        for (target, probes) in [gateway, Some(INTERNET)].into_iter().zip(&mut probes) {
            if let (Some(pinger), Some(source), Some(target)) = (&pinger, source, target) {
                probes.push(pinger.echo(source, target));
                latency.push(summarize(&target.to_string(), &probes.to_vec()));
            }
        }
        shared.update(|s| {
            s.live.link = link;
            s.live.rssi = rssi.to_vec();
            s.live.latency = latency;
        });
        let mut state = shared.lock();
        while !state.quit && (!state.watched() || started.elapsed() < Duration::from_secs(1)) {
            state = shared.wait(state, Duration::from_millis(250));
        }
        if state.quit {
            return;
        }
    }
}

/// Starts a speed test unless one is already running.
pub fn start_test(shared: &Arc<Shared>) {
    let mut state = shared.lock();
    if state.live.test.running {
        return;
    }
    state.live.test = Test { running: true, ..Default::default() };
    drop(state);
    shared.cancel_test.store(false, Relaxed);
    let worker = shared.clone();
    std::thread::spawn(move || {
        let report = |phase, mbps| {
            worker.update(|s| (s.live.test.phase, s.live.test.mbps) = (Some(phase), mbps));
        };
        let result = throughput::run(&Config::default(), &worker.cancel_test, &report);
        let wifi = platform().adapter().and_then(|a| first_ipv4(&a));
        worker.update(|s| {
            s.live.test = match result {
                Ok(outcome) => Test {
                    via_wifi: Some(wifi.is_some_and(|ip| outcome.local_ip == IpAddr::V4(ip))),
                    result: Some(outcome),
                    ..Default::default()
                },
                Err(why) => Test { error: Some(why), ..Default::default() },
            }
        });
    });
}
