//! Parses `iw` text into the same [`Elements`] the raw element parser produces, so
//! widths, rates and security go through one code path on every platform.

use crate::wifi::ie::{self, BssLoad, Elements, HeOp, HtOp, PhyCaps, Rsn, WideOp};
use crate::wifi::scanner::Link;
use crate::wifi::{Network, Sighting, mac_text, parse_mac, ssid_text};

/// First number in a string, ignoring anything around it.
fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    let start = text.find(|c: char| c.is_ascii_digit() || c == '-')?;
    let rest = &text[start..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || "-.".contains(c))).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// Undoes the `\xNN` escapes iw uses for non-printable SSID bytes.
fn unescape(text: &str) -> Vec<u8> {
    let raw = text.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(raw.len()), 0);
    while i < raw.len() {
        let hex = raw[i..].strip_prefix(b"\\x").and_then(|h| std::str::from_utf8(h.get(..2)?).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(raw[i]);
                i += 1;
            }
        }
    }
    out
}

#[derive(Default)]
struct Bss {
    mac: [u8; 6],
    freq: u32,
    rssi: Option<i32>,
    privacy: bool,
    interval: Option<u16>,
    e: Elements,
    /// Elements iw did not understand, rebuilt byte for byte for our own parser.
    raw: Vec<u8>,
}

/// Parses `iw dev <iface> scan -u` or `iw dev <iface> scan dump -u`.
pub fn parse_scan(text: &str) -> Vec<Network> {
    let mut found = Vec::new();
    let mut bss: Option<Bss> = None;
    let mut section = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("BSS ") {
            found.extend(bss.take().and_then(finish));
            let mac = rest.get(..17).and_then(parse_mac);
            bss = mac.map(|mac| Bss { mac, ..Default::default() });
            continue;
        }
        let Some(bss) = &mut bss else { continue };
        let indent = line.len() - line.trim_start().len();
        let mut body = line.trim();
        if indent == 1 {
            let (name, rest) = body.split_once(':').unwrap_or((body, ""));
            section = name.to_lowercase();
            top_level(bss, &section, rest.trim_start_matches([' ', '\t']));
            // "RSN:  * Version: 1" starts its list on the heading line
            body = rest.trim();
        }
        nested(&mut bss.e, &section, body.trim_start_matches("* "));
    }
    found.extend(bss.and_then(finish));
    found
}

fn finish(bss: Bss) -> Option<Network> {
    let raw = ie::parse(&bss.raw);
    let mut e = bss.e;
    e.he_op = raw.he_op.or(e.he_op);
    e.eht = raw.eht.or(e.eht);
    e.eht_op = raw.eht_op.or(e.eht_op);
    e.mlo |= raw.mlo;
    e.p2p |= raw.p2p;
    let seen = Sighting {
        mac: bss.mac,
        ssid: &[],
        rssi: bss.rssi?,
        quality: None,
        freq: bss.freq,
        privacy: bss.privacy,
        beacon_interval: bss.interval,
    };
    Network::new(seen, &e)
}
