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

/// One-line facts directly under a BSS heading.
fn top_level(bss: &mut Bss, name: &str, value: &str) {
    match name {
        "freq" => bss.freq = number::<f64>(value).unwrap_or(0.0) as u32,
        "signal" => bss.rssi = number::<f64>(value).map(|dbm| dbm.round() as i32),
        "beacon interval" => bss.interval = number(value),
        "capability" => bss.privacy = value.contains("Privacy"),
        "ssid" => bss.e.ssid = Some(unescape(value)),
        "ds parameter set" => bss.e.ds_channel = number(value),
        "country" => bss.e.country = value.get(..2).map(str::to_uppercase),
        "p2p" => bss.e.p2p = true,
        "supported rates" | "extended supported rates" => {
            let rates = value.split_whitespace().filter_map(|r| r.trim_end_matches('*').parse().ok());
            bss.e.legacy_rate = rates.chain(bss.e.legacy_rate).reduce(f64::max);
        }
        _ if name.starts_with("unknown") => {
            let (Some(id), body) = (number::<u8>(name), hex_bytes(value)) else { return };
            // extension elements travel as element 255 with their own ID in front
            let extended = name.contains("extension");
            let body = if extended { [&[id][..], &body].concat() } else { body };
            if let Ok(len) = u8::try_from(body.len()) {
                bss.raw.extend([if extended { 255 } else { id }, len]);
                bss.raw.extend(body);
            }
        }
        _ => {}
    }
}

fn hex_bytes(text: &str) -> Vec<u8> {
    text.split_whitespace().map_while(|h| u8::from_str_radix(h, 16).ok()).collect()
}

/// Bulleted details inside a section such as "HT operation".
fn nested(e: &mut Elements, section: &str, line: &str) {
    let (key, value) = line.split_once(':').unwrap_or((line, ""));
    let (key, value) = (key.trim().to_lowercase(), value.trim());
    match (section, key.as_str()) {
        ("bss load", "station count") => {
            let stations = number(value).unwrap_or(0);
            e.load = Some(BssLoad { stations, utilization: 0.0 });
        }
        ("bss load", "channel utilisation") => match (&mut e.load, number::<f32>(value)) {
            (Some(load), Some(raw)) => load.utilization = raw / 255.0 * 100.0,
            _ => e.load = None,
        },
        ("rsn", _) => suites(e.rsn.get_or_insert_default(), &key, value),
        ("wpa", _) => suites(e.wpa.get_or_insert_default(), &key, value),
        ("ht capabilities", "ht rx mcs rate indexes supported" | "ht tx/rx mcs rate indexes supported") => {
            // indexes run 0-7 for one stream, 8-15 for two, and so on up to 31
            let top = value.split([',', '-']).filter_map(|n| n.trim().parse::<u8>().ok());
            let streams = top.filter(|&n| n < 32).max().map(|n| n / 8 + 1);
            e.ht = Some(PhyCaps { streams, mcs: Some(7), ..Default::default() });
        }
        ("ht operation", "primary channel") => {
            e.ht_op.get_or_insert_default().primary = number(value).unwrap_or(0);
        }
        ("ht operation", "secondary channel offset") => {
            e.ht_op.get_or_insert_with(HtOp::default).secondary = match value {
                "above" => 1,
                "below" => -1,
                _ => 0,
            };
        }
        ("vht operation", "channel width") => {
            e.vht_op.get_or_insert_default().code = number(value).unwrap_or(0);
        }
        ("vht operation", "center freq segment 1") => {
            e.vht_op.get_or_insert_default().segment0 = number(value).unwrap_or(0);
        }
        ("vht operation", "center freq segment 2") => {
            e.vht_op.get_or_insert_default().segment1 = number(value).unwrap_or(0);
        }
        ("vht capabilities", _) => mcs_line(&mut e.vht, &key, value),
        // the 80 MHz receive map comes first; later maps must not overwrite it
        ("he capabilities", _) => mcs_line(&mut e.he, &key, value),
        ("eht capabilities", _) => eht_line(e.eht.get_or_insert_default(), &key, value),
        ("he operation", _) => he_operation(e.he_op.get_or_insert_default(), &key, value),
        _ => {}
    }
}

fn suites(rsn: &mut Rsn, key: &str, value: &str) {
    match key {
        "authentication suites" => {
            // "IEEE 802.1X" and "FT/IEEE 802.1X" contain spaces, so match on substrings
            let known =
                [("SAE", 8), ("OWE", 18), ("SUITE-B-192", 12), ("SUITE-B", 11), ("802.1X", 1), ("PSK", 2)];
            rsn.akms = known.iter().filter(|(name, _)| value.contains(name)).map(|(_, akm)| *akm).collect();
        }
        "pairwise ciphers" => {
            rsn.ciphers = value.split_whitespace().map(|c| if c == "TKIP" { 2 } else { 4 }).collect();
        }
        "capabilities" => rsn.mfp_required = value.contains("MFP-required"),
        _ => {}
    }
}

/// `2 streams: MCS 0-9`, listed from one stream up until "not supported".
fn mcs_line(caps: &mut Option<PhyCaps>, key: &str, value: &str) {
    let Some(streams) = key.strip_suffix(" streams").and_then(|n| n.parse::<u8>().ok()) else { return };
    let Some(mcs) = value.rsplit_once('-').and_then(|(_, top)| top.trim().parse().ok()) else { return };
    let caps = caps.get_or_insert_default();
    if caps.streams.unwrap_or(0) < streams {
        (caps.streams, caps.mcs) = (Some(streams), Some(mcs));
    }
}

/// Printed by newer iw releases; older ones hand us the raw bytes instead.
fn he_operation(op: &mut HeOp, key: &str, value: &str) {
    match (key, &mut op.wide6) {
        ("primary channel", _) => op.primary6 = number(value),
        ("channel width", wide) => {
            let code = match number::<u32>(value) {
                Some(20) => 0,
                Some(40) => 1,
                Some(80) if !value.contains("160") => 2,
                Some(80 | 160) => 3,
                _ => return,
            };
            *wide = Some(WideOp { code, ..Default::default() });
        }
        ("center frequency segment 0", Some(wide)) => wide.segment0 = number(value).unwrap_or(0),
        ("center frequency segment 1", Some(wide)) => wide.segment1 = number(value).unwrap_or(0),
        _ => {}
    }
}

/// `EHT bw <= 80 MHz, max NSS for MCS 0-9: Rx=2, Tx=2`. The heading alone already proves
/// Wi-Fi 7, so streams stay unknown if this line ever changes shape.
fn eht_line(caps: &mut PhyCaps, key: &str, value: &str) {
    let Some((_, range)) = key.split_once("max nss for mcs ") else { return };
    let mcs = range.rsplit_once('-').and_then(|(_, top)| top.parse().ok());
    let streams = value.strip_prefix("Rx=").and_then(number::<u8>).filter(|&n| n > 0);
    if streams.is_some() && caps.streams.unwrap_or(0) <= streams.unwrap_or(0) {
        (caps.streams, caps.mcs) = (streams, mcs.max(caps.mcs));
    }
}

/// Parses `iw dev <iface> link`; `None` when not associated.
pub fn parse_link(text: &str) -> Option<Link> {
    let mac = parse_mac(text.strip_prefix("Connected to ")?.get(..17)?)?;
    let mut link = Link { bssid: Some(mac_text(mac)), ..Default::default() };
    for (key, value) in text.lines().filter_map(|l| l.trim().split_once(':')) {
        match key {
            "SSID" => link.ssid = ssid_text(&unescape(value.trim())),
            "signal" => link.rssi = number(value),
            "rx bitrate" => link.rx_rate = number(value),
            "tx bitrate" => link.tx_rate = number(value),
            _ => {}
        }
    }
    link.quality = link.rssi.map(crate::wifi::quality);
    Some(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::phy::{Layout, Standard};

    const SCAN: &str = "BSS 04:18:d6:00:00:01(on wlan0) -- associated
\tfreq: 5180.0
\tbeacon interval: 100 TUs
\tcapability: ESS Privacy SpectrumMgmt (0x0111)
\tsignal: -45.00 dBm
\tlast seen: 120 ms ago
\tSSID: caf\\xc3\\xa9
\tSupported rates: 6.0* 9.0 12.0* 18.0 24.0* 36.0 48.0 54.0
\tCountry: CA\tEnvironment: Indoor/Outdoor
\tBSS Load:
\t\t * station count: 3
\t\t * channel utilisation: 51/255
\tRSN:\t * Version: 1
\t\t * Group cipher: CCMP
\t\t * Pairwise ciphers: CCMP
\t\t * Authentication suites: PSK SAE
\t\t * Capabilities: 16-PTKSA-RC 1-GTKSA-RC MFP-capable (0x0080)
\tHT capabilities:
\t\tHT RX MCS rate indexes supported: 0-15
\tHT operation:
\t\t * primary channel: 36
\t\t * secondary channel offset: above
\tVHT capabilities:
\t\tVHT RX MCS set:
\t\t\t1 streams: MCS 0-9
\t\t\t2 streams: MCS 0-9
\t\t\t3 streams: not supported
\tVHT operation:
\t\t * channel width: 1 (80 MHz)
\t\t * center freq segment 1: 42
\t\t * center freq segment 2: 0
\tHE capabilities:
\t\tHE RX MCS and NSS set <= 80 MHz
\t\t\t1 streams: MCS 0-11
\t\t\t2 streams: MCS 0-11
\t\t\t3 streams: not supported
BSS 04:18:d6:00:00:02(on wlan0)
\tfreq: 5975
\tcapability: ESS Privacy (0x0011)
\tsignal: -61.50 dBm
\tSSID:
\tUnknown Extension ID (36): 00 00 02 0c fc ff 05 02 07 00 06
\tHE capabilities:
\t\tHE RX MCS and NSS set <= 80 MHz
\t\t\t1 streams: MCS 0-9
\tEHT capabilities:
\t\tEHT bw <= 80 MHz, max NSS for MCS 0-9: Rx=4, Tx=4
\t\tEHT bw <= 80 MHz, max NSS for MCS 12-13: Rx=4, Tx=4
";

    #[test]
    fn parses_a_full_wifi6_entry() {
        let nets = parse_scan(SCAN);
        assert_eq!(nets.len(), 2);
        let n = &nets[0];
        assert_eq!((n.ssid.as_str(), n.rssi, n.channel), ("caf\u{e9}", -45, 36));
        assert_eq!(n.layout, Some(Layout::new(80, 5210)));
        assert_eq!((n.standard, n.streams, n.mcs), (Some(Standard::Wifi6), Some(2), Some(11)));
        assert_eq!(n.load.map(|l| (l.stations, l.utilization.round())), Some((3, 20.0)));
        assert_eq!((n.security.label, n.country.as_deref()), ("WPA2/WPA3", Some("CA")));
        assert_eq!(n.beacon_interval, Some(100));
    }

    #[test]
    fn decodes_elements_iw_prints_as_raw_bytes() {
        let n = &parse_scan(SCAN)[1];
        assert_eq!((n.hidden, n.rssi, n.channel, n.bss_color), (true, -62, 5, Some(12)));
        assert_eq!(n.layout, Some(Layout::new(80, 5985)));
        assert_eq!((n.standard, n.streams, n.mcs), (Some(Standard::Wifi7), Some(4), Some(13)));
    }

    #[test]
    fn six_ghz_width_stays_unknown_when_not_reported() {
        let text =
            "BSS 04:18:d6:00:00:02(on wlan0)\n\tfreq: 5975\n\tsignal: -60.00 dBm\n\tEHT capabilities:\n";
        let n = &parse_scan(text)[0];
        assert_eq!((n.layout, n.standard, n.max_rate), (None, Some(Standard::Wifi7), None));
    }

    #[test]
    fn parses_the_link() {
        let text = "Connected to 04:18:d6:00:00:01 (on wlan0)\n\tSSID: lab\n\tfreq: 5180\n\tsignal: -52 dBm\n\trx bitrate: 1200.9 MBit/s 80MHz HE-MCS 11 HE-NSS 2\n\ttx bitrate: 960.7 MBit/s\n";
        let link = parse_link(text).unwrap();
        assert_eq!((link.ssid.as_str(), link.rssi, link.quality), ("lab", Some(-52), Some(96)));
        assert_eq!((link.rx_rate, link.tx_rate), (Some(1200.9), Some(960.7)));
        assert_eq!(parse_link("Not connected.\n"), None);
    }
}
