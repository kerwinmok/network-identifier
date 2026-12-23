//! Fallback for when the Native Wi-Fi API is unavailable: parses `netsh wlan` text.
//!
//! netsh does not report channel width, spatial streams or true dBm, so those stay
//! unknown (or are flagged as estimated) rather than being guessed.

use super::channel::{Band, freq_of};
use super::ie::{BssLoad, Elements};
use super::phy::Standard;
use super::scanner::{Link, ScanError};
use super::security::{Security, Strength};
use super::{Network, Sighting, parse_mac};

/// Splits `Key   : value`, tolerating colons inside the value.
fn field(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(" :").or_else(|| line.split_once(':'))?;
    Some((key.trim(), value.trim()))
}

/// Recognises the messages netsh prints instead of data.
pub fn diagnose(text: &str) -> Option<ScanError> {
    let lower = text.to_lowercase();
    if lower.contains("location permission") || lower.contains("privacy-location") {
        Some(ScanError::LocationDenied)
    } else if lower.contains("no wireless interface") {
        Some(ScanError::NoAdapter)
    } else if lower.contains("powered down") || lower.contains("software off") {
        Some(ScanError::RadioOff)
    } else {
        None
    }
}

#[derive(Default)]
struct Entry {
    mac: Option<[u8; 6]>,
    signal: Option<u8>,
    radio: Option<Standard>,
    band: Option<Band>,
    channel: Option<u32>,
    stations: Option<u16>,
    utilization: Option<f32>,
}

/// Parses `netsh wlan show networks mode=bssid`.
pub fn parse_networks(text: &str) -> Vec<Network> {
    let (mut ssid, mut auth, mut cipher) = (String::new(), String::new(), String::new());
    let mut entry = Entry::default();
    let mut found = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = field(line) else { continue };
        if key.starts_with("SSID ") {
            found.extend(finish(std::mem::take(&mut entry), &ssid, &auth, &cipher));
            (ssid, auth, cipher) = (value.to_string(), String::new(), String::new());
        } else if key.starts_with("BSSID ") {
            found.extend(finish(std::mem::take(&mut entry), &ssid, &auth, &cipher));
            entry.mac = parse_mac(value);
        } else {
            match key {
                "Authentication" => auth = value.into(),
                "Encryption" => cipher = value.into(),
                "Signal" => entry.signal = value.trim_end_matches('%').trim().parse().ok(),
                "Radio type" => entry.radio = standard(value),
                "Band" => entry.band = band(value),
                "Channel" => entry.channel = value.parse().ok(),
                "Connected Stations" => entry.stations = value.parse().ok(),
                "Channel Utilization" => entry.utilization = utilization(value),
                _ => {}
            }
        }
    }
    found.extend(finish(entry, &ssid, &auth, &cipher));
    found
}

fn finish(entry: Entry, ssid: &str, auth: &str, cipher: &str) -> Option<Network> {
    let (mac, signal, channel) = (entry.mac?, entry.signal?, entry.channel?);
    // older Windows versions leave the band out; it is only ambiguous below channel 15
    let band = entry.band.unwrap_or(if channel <= 14 { Band::Ghz2 } else { Band::Ghz5 });
    let seen = Sighting {
        mac,
        ssid: ssid.as_bytes(),
        // inverse of Windows' documented quality mapping
        rssi: i32::from(signal) / 2 - 100,
        quality: Some(signal),
        freq: freq_of(band, channel)?,
        ..Default::default()
    };
    let load = entry.stations.zip(entry.utilization);
    Some(Network {
        rssi_estimated: true,
        layout: None,
        standard: entry.radio.map(|s| if band == Band::Ghz6 { s.max(Standard::Wifi6e) } else { s }),
        max_rate: None,
        load: load.map(|(stations, utilization)| BssLoad { stations, utilization }),
        security: security(auth, cipher),
        ..Network::new(seen, &Elements::default())?
    })
}

fn standard(radio: &str) -> Option<Standard> {
    match radio.strip_prefix("802.11")? {
        "be" => Some(Standard::Wifi7),
        "ax" => Some(Standard::Wifi6),
        "ac" => Some(Standard::Wifi5),
        "n" => Some(Standard::Wifi4),
        "a" | "b" | "g" => Some(Standard::Legacy),
        _ => None,
    }
}

fn band(text: &str) -> Option<Band> {
    match text.split_whitespace().next()? {
        "2.4" => Some(Band::Ghz2),
        "5" => Some(Band::Ghz5),
        "6" => Some(Band::Ghz6),
        _ => None,
    }
}

/// `14 (5 %)` carries the raw 0-255 value first, which is the more precise one.
fn utilization(text: &str) -> Option<f32> {
    let raw: f32 = text.split_whitespace().next()?.parse().ok()?;
    Some(raw.min(255.0) / 255.0 * 100.0)
}

pub fn security(auth: &str, cipher: &str) -> Security {
    use Strength::*;
    match auth {
        "Open" if cipher.starts_with("WEP") => Security::new("WEP", Weak),
        "Open" => Security::new("Open", Open),
        "WPA-Personal" => Security::new("WPA-PSK", Weak),
        "WPA-Enterprise" => Security::new("WPA-Enterprise", Weak),
        "WPA2-Personal" => Security::new("WPA2-PSK", Good),
        "WPA2-Enterprise" => Security::new("WPA2-Enterprise", Strong),
        "WPA3-Personal" => Security::new("WPA3-SAE", Strong),
        "WPA3-Enterprise" => Security::new("WPA3-Enterprise", Strong),
        "WPA3-Enterprise 192 Bits" => Security::new("WPA3-Enterprise 192-bit", Strong),
        "OWE" | "Enhanced Open" => Security::new("OWE", Good),
        _ => Security::new("Unknown", Good),
    }
}

/// Parses `netsh wlan show interfaces`; `None` unless connected.
pub fn parse_link(text: &str) -> Option<Link> {
    let mut link = Link::default();
    let mut connected = false;
    for (key, value) in text.lines().filter_map(field) {
        match key {
            "State" => connected = value == "connected",
            "SSID" => link.ssid = value.into(),
            "BSSID" | "AP BSSID" => link.bssid = parse_mac(value).map(super::mac_text),
            "Receive rate (Mbps)" => link.rx_rate = value.parse().ok(),
            "Transmit rate (Mbps)" => link.tx_rate = value.parse().ok(),
            "Signal" => link.quality = value.trim_end_matches('%').trim().parse().ok(),
            "Rssi" => link.rssi = value.parse().ok(),
            _ => {}
        }
    }
    connected.then_some(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETWORKS: &str = r"
Interface name : Wi-Fi
There are 2 networks currently visible.

SSID 1 : home: upstairs
    Network type            : Infrastructure
    Authentication          : WPA2-Personal
    Encryption              : CCMP
    BSSID 1                 : 04:18:d6:00:00:01
         Signal             : 80%
         Radio type         : 802.11ax
         Band               : 5 GHz
         Channel            : 36
         Bss Load:
             Connected Stations:         3
             Channel Utilization:        51 (20 %)
             Medium Available Capacity:  29375 (940000 us/s)
         Basic rates (Mbps) : 6 12 24
    BSSID 2                 : 04:18:d6:00:00:02
         Signal             : 40%
         Radio type         : 802.11ax
         Band               : 6 GHz
         Channel            : 37

SSID 2 :
    Network type            : Infrastructure
    Authentication          : Open
    Encryption              : None
    BSSID 1                 : 02:00:00:00:00:03
         Signal             : 10%
         Radio type         : 802.11n
         Channel            : 11
";

    #[test]
    fn parses_networks_with_several_bssids() {
        let nets = parse_networks(NETWORKS);
        assert_eq!(nets.len(), 3);
        let n = &nets[0];
        assert_eq!((n.ssid.as_str(), n.channel, n.band), ("home: upstairs", 36, Band::Ghz5));
        assert_eq!((n.quality, n.rssi, n.rssi_estimated), (80, -60, true));
        assert_eq!(n.security.label, "WPA2-PSK");
        assert_eq!(n.load.map(|l| (l.stations, l.utilization.round())), Some((3, 20.0)));
        assert_eq!((nets[1].freq, nets[1].standard), (6135, Some(Standard::Wifi6e)));
        assert_eq!((nets[2].hidden, nets[2].channel, nets[2].security.label), (true, 11, "Open"));
    }

    #[test]
    fn leaves_what_netsh_hides_unknown() {
        let n = &parse_networks(NETWORKS)[0];
        assert_eq!((n.layout, n.streams, n.max_rate), (None, None, None));
        assert_eq!(parse_networks(NETWORKS)[2].load, None);
        assert!(parse_networks("").is_empty());
    }

    #[test]
    fn parses_the_active_link() {
        let text = "    Name                   : Wi-Fi\n    State                  : connected\n    SSID                   : lab\n    AP BSSID               : 04:18:D6:00:00:01\n    Receive rate (Mbps)    : 1201\n    Transmit rate (Mbps)   : 960.7\n    Signal                 : 91%\n    Rssi                   : -52\n";
        let link = parse_link(text).unwrap();
        assert_eq!(link.bssid.as_deref(), Some("04:18:d6:00:00:01"));
        assert_eq!((link.rx_rate, link.tx_rate), (Some(1201.0), Some(960.7)));
        assert_eq!((link.quality, link.rssi), (Some(91), Some(-52)));
        assert_eq!(parse_link("    State                  : disconnected\n"), None);
    }

    #[test]
    fn explains_why_there_is_no_data() {
        let denied = "Network shell commands need location permission to access WLAN information.";
        assert_eq!(diagnose(denied), Some(ScanError::LocationDenied));
        let none = "There is no wireless interface on the system.";
        assert_eq!(diagnose(none), Some(ScanError::NoAdapter));
        assert_eq!(diagnose(NETWORKS), None);
    }
}
