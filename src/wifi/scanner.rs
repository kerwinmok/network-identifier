//! The interface every platform backend implements.

use super::Network;
use serde::Serialize;
use std::net::IpAddr;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum ScanError {
    /// Windows 11 24H2+ hides Wi-Fi details while Location Services is off.
    LocationDenied,
    NoAdapter,
    RadioOff,
    Failed(String),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ScanError::LocationDenied => write!(
                f,
                "Windows is hiding Wi-Fi details because location access is off. Turn on \
                 \"Location services\" and \"Let desktop apps access your location\"."
            ),
            ScanError::NoAdapter => write!(f, "No Wi-Fi adapter was found."),
            ScanError::RadioOff => write!(f, "Wi-Fi is turned off. Turn it on to scan."),
            ScanError::Failed(why) => write!(f, "Scan failed: {why}"),
        }
    }
}

/// The active Wi-Fi association.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Link {
    pub ssid: String,
    pub bssid: Option<String>,
    pub rssi: Option<i32>,
    pub quality: Option<u8>,
    /// Negotiated link rates in Mbps, not internet speed.
    pub tx_rate: Option<f64>,
    pub rx_rate: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Adapter {
    pub name: String,
    pub description: String,
    pub mac: Option<String>,
    pub driver: Option<String>,
    /// Newest Wi-Fi generation the adapter itself supports.
    pub phy: Option<&'static str>,
    /// Addresses in CIDR form.
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub subnet: Option<String>,
    pub gateway: Option<IpAddr>,
    pub dns: Vec<IpAddr>,
}

pub trait Scanner: Send {
    /// Name of the data source in use, shown so users can judge its precision.
    fn backend(&self) -> &'static str;
    /// Runs a fresh scan. Blocks for up to a few seconds.
    fn scan(&mut self) -> Result<Vec<Network>, ScanError>;
    /// Cheap query for live link stats; `None` when not associated.
    fn link(&mut self) -> Result<Option<Link>, ScanError>;
    fn adapter(&mut self) -> Option<Adapter>;
}

/// The backend for this operating system.
pub fn platform() -> Box<dyn Scanner> {
    #[cfg(windows)]
    return Box::new(super::windows::WindowsScanner::new());
    #[cfg(target_os = "linux")]
    return Box::new(super::linux::LinuxScanner::new());
    #[cfg(not(any(windows, target_os = "linux")))]
    compile_error!("only Windows and Linux are supported");
}

pub fn subnet_mask(prefix: u8) -> String {
    let bits = u32::MAX.checked_shl(32 - u32::from(prefix.min(32))).unwrap_or(0);
    std::net::Ipv4Addr::from(bits).to_string()
}

/// Drops duplicate entries for one BSSID and channel, keeping the strongest.
pub fn dedupe(mut networks: Vec<Network>) -> Vec<Network> {
    networks.sort_by_key(|n| (n.mac, n.freq, std::cmp::Reverse(n.rssi)));
    networks.dedup_by_key(|n| (n.mac, n.freq));
    networks
}

/// Flags the BSS we are associated with.
pub fn mark_active(networks: &mut [Network], link: Option<&Link>) {
    let Some(link) = link else { return };
    for n in networks {
        n.active = link.bssid.as_deref() == Some(n.bssid.as_str());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::testing::ap;

    #[test]
    fn converts_prefixes_to_masks() {
        assert_eq!(subnet_mask(24), "255.255.255.0");
        assert_eq!(subnet_mask(22), "255.255.252.0");
        assert_eq!(subnet_mask(32), "255.255.255.255");
        assert_eq!(subnet_mask(0), "0.0.0.0");
    }

    #[test]
    fn dedupes_and_marks_the_active_bss() {
        let mut nets = dedupe(vec![ap(1, -70, 5180, 80), ap(2, -60, 5180, 80), ap(1, -50, 5180, 80)]);
        assert_eq!(nets.iter().map(|n| n.rssi).collect::<Vec<_>>(), [-50, -60]);
        let link = Link { bssid: Some(nets[1].bssid.clone()), ..Default::default() };
        mark_active(&mut nets, Some(&link));
        assert_eq!(nets.iter().map(|n| n.active).collect::<Vec<_>>(), [false, true]);
    }
}
