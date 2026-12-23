//! Wi-Fi scanning, 802.11 parsing and ranking.

pub mod channel;
pub mod ie;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod linux;
#[cfg(any(windows, test))]
pub mod netsh;
pub mod oui;
pub mod phy;
pub mod recommend;
pub mod rf;
pub mod scanner;
pub mod score;
pub mod security;
#[cfg(windows)]
pub mod windows;

use channel::Band;
use ie::{BssLoad, Elements, Roaming};
use phy::{Layout, Standard};
use security::Security;
use serde::Serialize;

/// One access point radio (BSSID). `None` always means "not advertised", never a guess.
#[derive(Clone, Debug, Serialize)]
pub struct Network {
    pub ssid: String,
    pub hidden: bool,
    pub bssid: String,
    #[serde(skip)]
    pub mac: [u8; 6],
    pub vendor: Option<&'static str>,
    pub vendor_inferred: bool,
    pub rssi: i32,
    /// RSSI was derived from a quality percentage because the backend hides dBm.
    pub rssi_estimated: bool,
    pub quality: u8,
    pub band: Band,
    pub channel: u32,
    pub freq: u32,
    pub layout: Option<Layout>,
    pub standard: Option<Standard>,
    pub streams: Option<u8>,
    pub mcs: Option<u8>,
    pub max_rate: Option<f64>,
    pub load: Option<BssLoad>,
    pub security: Security,
    pub country: Option<String>,
    pub roaming: Roaming,
    pub bss_color: Option<u8>,
    pub mlo: bool,
    pub wifi_direct: bool,
    pub beacon_interval: Option<u16>,
    pub saved: bool,
    pub active: bool,
}

/// What every backend knows about a BSS before its elements are looked at.
#[derive(Clone, Debug, Default)]
pub struct Sighting<'a> {
    pub mac: [u8; 6],
    pub ssid: &'a [u8],
    pub rssi: i32,
    pub quality: Option<u8>,
    pub freq: u32,
    pub privacy: bool,
    pub beacon_interval: Option<u16>,
}

impl Network {
    /// Returns `None` for frequencies outside the Wi-Fi bands.
    pub fn new(seen: Sighting, e: &Elements) -> Option<Network> {
        let band = Band::of(seen.freq)?;
        // Beacons leak into neighbouring channels, so the channel the AP names wins
        // over the one the radio happened to be tuned to.
        let named = match band {
            Band::Ghz6 => e.he_op.and_then(|op| op.primary6),
            _ => e.ht_op.map(|op| op.primary).or(e.ds_channel),
        };
        let freq = named.and_then(|ch| channel::freq_of(band, ch.into())).unwrap_or(seen.freq);
        // 6 GHz has no older element to fall back on, so a missing width is unknown, not 20 MHz
        let known = band != Band::Ghz6 || e.eht_op.is_some() || e.he_op.is_some_and(|op| op.wide6.is_some());
        let layout = known.then(|| phy::layout(e, band, freq));
        let mut radio = phy::describe(e, band, layout.map_or(20, |l| l.width));
        if layout.is_none() {
            radio.max_rate = None;
        }
        let ssid = e.ssid.as_deref().filter(|s| !s.is_empty()).unwrap_or(seen.ssid);
        let vendor = oui::vendor(seen.mac);
        Some(Network {
            ssid: ssid_text(ssid),
            hidden: ssid.iter().all(|&b| b == 0),
            bssid: mac_text(seen.mac),
            mac: seen.mac,
            vendor: vendor.map(|v| v.0),
            vendor_inferred: vendor.is_some_and(|v| v.1),
            rssi: seen.rssi,
            rssi_estimated: false,
            quality: seen.quality.unwrap_or_else(|| quality(seen.rssi)),
            band,
            channel: channel::channel_of(freq)?,
            freq,
            layout,
            standard: Some(radio.standard),
            streams: radio.streams,
            mcs: radio.mcs,
            max_rate: radio.max_rate,
            load: e.load,
            security: security::classify(e, seen.privacy),
            country: e.country.clone(),
            roaming: e.roaming,
            bss_color: e.he_op.and_then(|op| op.bss_color),
            mlo: e.mlo,
            wifi_direct: e.p2p || ssid.starts_with(b"DIRECT-"),
            beacon_interval: seen.beacon_interval,
            saved: false,
            active: false,
        })
    }
}

/// Windows' own mapping: -100 dBm is 0 %, -50 dBm and up is 100 %.
pub fn quality(rssi: i32) -> u8 {
    (2 * (rssi + 100)).clamp(0, 100) as u8
}

pub fn mac_text(mac: [u8; 6]) -> String {
    mac.map(|b| format!("{b:02x}")).join(":")
}

pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let mut mac = [0; 6];
    let mut parts = text.trim().split([':', '-']);
    for byte in &mut mac {
        *byte = u8::from_str_radix(parts.next().filter(|p| p.len() == 2)?, 16).ok()?;
    }
    parts.next().is_none().then_some(mac)
}

/// SSIDs are arbitrary bytes chosen by strangers. Strip control and text-direction
/// characters so a name cannot inject terminal escapes or disguise itself.
pub fn ssid_text(raw: &[u8]) -> String {
    if raw.iter().all(|&b| b == 0) {
        return String::new();
    }
    String::from_utf8_lossy(raw)
        .chars()
        .map(|c| match c {
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

/// Shared test fixtures.
#[cfg(test)]
pub mod testing {
    use super::*;

    /// A two-stream Wi-Fi 6 WPA2/WPA3 access point.
    pub fn ap(id: u8, rssi: i32, freq: u32, width: u32) -> Network {
        let band = Band::of(freq).unwrap();
        let caps = ie::PhyCaps { streams: Some(2), mcs: Some(11), ..Default::default() };
        let rsn = ie::Rsn { akms: vec![2, 8], ciphers: vec![4], mfp_required: false };
        let e = Elements { he: Some(caps), rsn: Some(rsn), ..Default::default() };
        let ssid = format!("net{id}");
        let seen = Sighting {
            mac: [4, 0x18, 0xd6, 0, id, 0],
            ssid: ssid.as_bytes(),
            rssi,
            freq,
            ..Default::default()
        };
        let mut n = Network::new(seen, &e).unwrap();
        let center = channel::block_center(band, freq, width).unwrap();
        n.layout = Some(Layout::new(width, center));
        n.max_rate = phy::rate(n.standard.unwrap(), width, 2, 11);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_network_from_raw_elements() {
        let ies = [
            &[0, 3, b'l', b'a', b'b'][..],
            &[11, 5, 4, 0, 128, 0, 0],
            &[45, 26, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &[61, 3, 36, 5, 0],
        ]
        .concat();
        let seen = Sighting { mac: [4, 0x18, 0xd6, 1, 2, 3], rssi: -60, freq: 5180, ..Default::default() };
        let n = Network::new(seen, &ie::parse(&ies)).unwrap();
        assert_eq!((n.ssid.as_str(), n.hidden, n.bssid.as_str()), ("lab", false, "04:18:d6:01:02:03"));
        assert_eq!((n.quality, n.channel, n.streams), (80, 36, Some(2)));
        assert_eq!(n.layout, Some(Layout::new(40, 5190)));
        assert_eq!(n.max_rate, Some(300.0));
        assert_eq!(n.security.label, "Open");
        assert!(
            Network::new(Sighting { freq: 60_480, ..Default::default() }, &Elements::default()).is_none()
        );
    }

    #[test]
    fn trusts_the_channel_the_ap_names() {
        let e = ie::parse(&[3, 1, 6]);
        let seen = Sighting { freq: 2432, rssi: -70, ..Default::default() }; // heard while on ch 5
        assert_eq!(Network::new(seen, &e).unwrap().channel, 6);
    }

    #[test]
    fn cleans_hostile_ssids() {
        assert_eq!(ssid_text(b"caf\xc3\xa9"), "caf\u{e9}");
        assert_eq!(ssid_text(b"\x1b[31mred"), "\u{fffd}[31mred");
        assert_eq!(ssid_text("a\u{202e}b".as_bytes()), "a\u{fffd}b");
        assert_eq!(ssid_text(&[0; 8]), "");
    }

    #[test]
    fn parses_mac_addresses() {
        assert_eq!(parse_mac("04:18:D6:01:02:ff"), Some([4, 0x18, 0xd6, 1, 2, 0xff]));
        assert_eq!(parse_mac("04-18-d6-01-02-ff"), Some([4, 0x18, 0xd6, 1, 2, 0xff]));
        assert_eq!(parse_mac("04:18:d6:01:02"), None);
        assert_eq!(parse_mac("04:18:d6:01:02:ff:00"), None);
    }

    /// Beacons come from anyone in radio range, so no byte sequence may cause a panic.
    #[test]
    fn survives_random_elements() {
        const IDS: [u8; 14] = [0, 1, 3, 7, 11, 45, 48, 61, 127, 191, 192, 221, 255, 255];
        const EXTENSIONS: [u8; 5] = [35, 36, 106, 107, 108];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as usize
        };
        for _ in 0..20_000 {
            let mut bytes = Vec::new();
            for _ in 0..random() % 6 {
                let (id, len) = (IDS[random() % IDS.len()], random() % 40);
                bytes.extend([id, len as u8]);
                bytes.extend((0..len).map(|_| random() as u8));
                if id == 255 && len > 0 {
                    let at = bytes.len() - len;
                    bytes[at] = EXTENSIONS[random() % EXTENSIONS.len()];
                }
            }
            bytes.truncate(bytes.len().saturating_sub(random() % 3));
            let freq = [2412, 2484, 5180, 5885, 5935, 5955, 7115][random() % 7];
            let seen = Sighting { rssi: -(random() as i32 % 100), freq, ..Default::default() };
            let nets: Vec<Network> = Network::new(seen, &ie::parse(&bytes)).into_iter().collect();
            let radios = rf::radios(&nets);
            for r in score::rank(nets, &radios) {
                assert!(r.score.total <= 100);
            }
            recommend::recommend(&radios);
        }
    }
}
