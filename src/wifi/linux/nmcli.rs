//! Parses `nmcli -t device wifi list`. Like netsh, it hides widths and true dBm.

use crate::wifi::ie::Elements;
use crate::wifi::security::{Security, Strength};
use crate::wifi::{Network, Sighting, parse_mac};

pub const FIELDS: &str = "BSSID,FREQ,SIGNAL,SECURITY,SSID";

/// Splits a terse line on `:`, honouring nmcli's `\:` and `\\` escapes.
fn split(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => fields.last_mut().unwrap().extend(chars.next()),
            ':' => fields.push(String::new()),
            c => fields.last_mut().unwrap().push(c),
        }
    }
    fields
}

pub fn parse_list(text: &str) -> Vec<Network> {
    text.lines().filter_map(parse_line).collect()
}

fn parse_line(line: &str) -> Option<Network> {
    let fields = split(line);
    let [mac, freq, signal, security, ssid] = fields.as_slice() else { return None };
    let signal: u8 = signal.parse().ok()?;
    let seen = Sighting {
        mac: parse_mac(mac)?,
        ssid: ssid.as_bytes(),
        // NetworkManager maps -90..-20 dBm onto 30..100 %
        rssi: i32::from(signal.min(100)) - 120,
        quality: Some(signal),
        freq: freq.split_whitespace().next()?.parse().ok()?,
        ..Default::default()
    };
    Some(Network {
        rssi_estimated: true,
        layout: None,
        standard: None,
        max_rate: None,
        security: label(security),
        ..Network::new(seen, &Elements::default())?
    })
}

fn label(text: &str) -> Security {
    use Strength::*;
    let has = |s: &str| text.contains(s);
    if has("802.1X") {
        Security::new(if has("WPA3") { "WPA3-Enterprise" } else { "WPA2-Enterprise" }, Strong)
    } else if has("WPA3") {
        Security::new(if has("WPA2") { "WPA2/WPA3" } else { "WPA3-SAE" }, Strong)
    } else if has("WPA2") {
        Security::new(if has("WPA1") { "WPA/WPA2-PSK" } else { "WPA2-PSK" }, Good)
    } else if has("OWE") {
        Security::new("OWE", Good)
    } else if has("WPA1") {
        Security::new("WPA-PSK", Weak)
    } else if has("WEP") {
        Security::new("WEP", Weak)
    } else {
        Security::new("Open", Open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::channel::Band;

    #[test]
    fn parses_escaped_terse_lines() {
        let nets = parse_list(
            "04\\:18\\:D6\\:00\\:00\\:01:5180 MHz:75:WPA2 WPA3:home\\: up\n02\\:00\\:00\\:00\\:00\\:02:2412 MHz:40::\nbroken\n",
        );
        assert_eq!(nets.len(), 2);
        let n = &nets[0];
        assert_eq!((n.ssid.as_str(), n.band, n.channel), ("home: up", Band::Ghz5, 36));
        assert_eq!((n.rssi, n.rssi_estimated, n.security.label), (-45, true, "WPA2/WPA3"));
        assert_eq!((n.layout, n.standard), (None, None));
        assert_eq!((nets[1].hidden, nets[1].security.label), (true, "Open"));
    }
}
