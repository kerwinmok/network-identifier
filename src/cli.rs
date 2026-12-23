//! Terminal output: a table for people, JSON for scripts.

use crate::args::{Args, Mode};
use crate::snapshot::{self, Snapshot};
use crate::speedtest::throughput::{self, Config, Phase};
use crate::wifi::scanner::{ScanError, platform};
use crate::wifi::score::Ranked;
use std::fmt::Write as _;
use std::io::{IsTerminal, Write as _};
use std::time::Duration;

/// Prints without panicking when the reader (say, `head`) has already quit.
fn print(text: &str) {
    let mut out = std::io::stdout();
    if out.write_all(text.as_bytes()).and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

/// Scans once, or forever with `--watch`. Returns whether the last scan worked.
pub fn scan(args: &Args) -> bool {
    let mut scanner = platform();
    let clear = args.watch && args.mode == Mode::Table && std::io::stdout().is_terminal();
    loop {
        let snapshot = snapshot::take(scanner.as_mut());
        let text = match (args.mode, args.watch) {
            (Mode::Json, true) => serde_json::to_string(&snapshot).unwrap_or_default() + "\n",
            (Mode::Json, false) => serde_json::to_string_pretty(&snapshot).unwrap_or_default() + "\n",
            _ => table(&snapshot, args.band.as_deref()),
        };
        // home and clear, so a refreshed table replaces the old one
        print(&if clear { format!("\x1b[H\x1b[2J{text}") } else { text });
        if let Some(message) = &snapshot.message {
            eprintln!("{message}");
            if snapshot.error == Some(ScanError::LocationDenied) {
                eprintln!("Run `wifi-identifier --location-settings` to open the right page.");
            }
        }
        if !args.watch {
            return snapshot.error.is_none();
        }
        std::thread::sleep(Duration::from_secs(args.interval));
    }
}

fn or<T>(value: Option<T>, format: impl Fn(T) -> String) -> String {
    value.map_or("—".into(), format)
}

fn cells(r: &Ranked) -> [String; 15] {
    let n = &r.net;
    let name = if n.hidden { "(hidden)" } else { &n.ssid };
    let short: String = name.chars().take(24).collect();
    let tilde = if n.rssi_estimated { "~" } else { "" };
    let standard = or(n.standard, |s| <&str>::from(s).split(" (").next().unwrap_or_default().to_string());
    [
        format!("{}{short}", if n.active { "* " } else { "  " }),
        n.bssid.clone(),
        or(n.vendor, |v| format!("{}{v}", if n.vendor_inferred { "~" } else { "" })),
        format!("{tilde}{} dBm", n.rssi),
        format!("{:.0} m", r.distance_m.max(1.0)),
        n.band.label().into(),
        n.channel.to_string(),
        or(n.layout, |l| if l.second.is_some() { "80+80".into() } else { l.width.to_string() }),
        standard,
        or(n.streams, |s| format!("{s}x{s}")),
        or(n.max_rate, |r| format!("{r:.0}")),
        or(r.expected_rate, |r| format!("{r:.0}")),
        format!("{}/{}", r.co_channel, r.overlapping),
        or(n.load, |l| format!("{:.0}%", l.utilization)),
        format!("{:<16} {:>5}", n.security.label, r.score.total),
    ]
}

const HEAD: [&str; 15] = [
    "  SSID",
    "BSSID",
    "Vendor",
    "Signal",
    "Est.",
    "GHz",
    "Ch",
    "MHz",
    "Standard",
    "MIMO",
    "Max PHY",
    "Est. Mbps",
    "Co/adj",
    "Load",
    "Security         Score",
];
/// Columns that read better right-aligned.
const RIGHT: [bool; 15] =
    [false, false, false, true, true, true, true, true, false, true, true, true, true, true, false];

fn table(s: &Snapshot, band: Option<&str>) -> String {
    let mut out = String::new();
    let shown: Vec<&Ranked> =
        s.networks.iter().filter(|r| band.is_none_or(|b| r.net.band.label() == b)).collect();
    summary(&mut out, s);
    let rows: Vec<[String; 15]> = shown.iter().map(|r| cells(r)).collect();
    let head = HEAD.map(String::from);
    let width = |i: usize| rows.iter().chain([&head]).map(|r| r[i].chars().count()).max().unwrap_or(0);
    let widths: [usize; 15] = std::array::from_fn(width);
    for row in [&head].into_iter().chain(&rows) {
        let line: Vec<String> = (0..15)
            .map(|i| match RIGHT[i] {
                true => format!("{:>w$}", row[i], w = widths[i]),
                false => format!("{:<w$}", row[i], w = widths[i]),
            })
            .collect();
        let _ = writeln!(out, "{}", line.join("  ").trim_end());
    }
    let _ = writeln!(out, "\n{} access points via {} in {} ms", shown.len(), s.backend, s.scan_ms);
    out
}

/// The headline picks, one per line.
fn summary(out: &mut String, s: &Snapshot) {
    let pick = |id: &Option<String>| s.networks.iter().find(|r| Some(&r.id) == id.as_ref());
    let name = |r: &Ranked| if r.net.hidden { "(hidden)".to_string() } else { r.net.ssid.clone() };
    if let Some(r) = pick(&s.winners.closest) {
        let _ = writeln!(
            out,
            "Closest AP     {}, {} dBm, est. {:.1} m line of sight",
            name(r),
            r.net.rssi,
            r.distance_m
        );
    }
    if let Some(r) = pick(&s.winners.widest) {
        let (width, standard) =
            (or(r.net.layout, |l| l.width.to_string()), or(r.net.standard, |s| <&str>::from(s).into()));
        let _ =
            writeln!(out, "Bandwidth      {}, {width} MHz, {standard}, {} GHz", name(r), r.net.band.label());
    }
    if let Some(r) = pick(&s.winners.best) {
        let rate = or(r.expected_rate, |r| format!("{r:.0} Mbps"));
        let _ = writeln!(
            out,
            "Best expected  {}, score {}, est. {rate} (not a measurement)",
            name(r),
            r.score.total
        );
    }
    match &s.link {
        Some(l) => {
            let rate = |r: Option<f64>| or(r, |r| format!("{r:.0}"));
            let _ = writeln!(
                out,
                "Connected      {}, link rate {} down / {} up Mbps",
                l.ssid,
                rate(l.rx_rate),
                rate(l.tx_rate)
            );
        }
        None => out.push_str("Connected      no Wi-Fi connection\n"),
    }
    for c in &s.channels {
        let radar = if c.dfs { ", shared with radar" } else { "" };
        let _ = writeln!(
            out,
            "Best channel   {} GHz: {} ({} MHz), {} neighbors{radar}",
            c.band.label(),
            c.channel,
            c.width,
            c.neighbours
        );
    }
    out.push('\n');
}

pub fn speed_test(json: bool) -> bool {
    let progress = !json && std::io::stderr().is_terminal();
    let report = |phase, mbps: f64| {
        if progress {
            let label = if phase == Phase::Download { "Download" } else { "Upload  " };
            eprint!("\r{label} {mbps:7.0} Mbps");
        }
    };
    let result = throughput::run(&Config::default(), &false.into(), &report);
    if progress {
        eprint!("\r{:24}\r", "");
    }
    match result {
        Ok(outcome) if json => print(&(serde_json::to_string_pretty(&outcome).unwrap_or_default() + "\n")),
        Ok(o) => {
            let ip = o.local_ip.to_string();
            let wifi = platform()
                .adapter()
                .is_some_and(|a| a.ipv4.iter().any(|cidr| cidr.starts_with(&format!("{ip}/"))));
            let path = if wifi { "over Wi-Fi" } else { "over another adapter, not Wi-Fi" };
            print(&format!(
                "Download {:.0} Mbps, upload {:.0} Mbps, {path} ({:.0} MB used)\n",
                o.down_mbps,
                o.up_mbps,
                o.bytes as f64 / 1e6
            ));
        }
        Err(why) => {
            eprintln!("Speed test failed: {why}");
            return false;
        }
    }
    true
}
