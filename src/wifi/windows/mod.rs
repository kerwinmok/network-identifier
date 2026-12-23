//! Windows backend: Native Wi-Fi API first, `netsh` when that is not available.

mod adapter;
mod wlanapi;

use super::scanner::{Adapter, Link, ScanError, Scanner, dedupe, mark_active};
use super::{Network, Sighting, ie, mac_text, netsh};
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows_sys::Win32::NetworkManagement::WiFi::wlan_interface_state_connected;
use wlanapi::Client;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct WindowsScanner {
    /// `None` when `wlanapi.dll` or the WLAN service is missing.
    api: Option<Client>,
}

impl WindowsScanner {
    pub fn new() -> WindowsScanner {
        WindowsScanner { api: Client::open().ok() }
    }
}

impl Scanner for WindowsScanner {
    fn backend(&self) -> &'static str {
        if self.api.is_some() { "Native Wi-Fi API" } else { "netsh" }
    }

    fn scan(&mut self) -> Result<Vec<Network>, ScanError> {
        let Some(api) = &self.api else { return netsh_scan() };
        match native_scan(api) {
            // unusual driver errors are worth a second opinion
            Err(ScanError::Failed(why)) => netsh_scan().map_err(|_| ScanError::Failed(why)),
            result => result,
        }
    }

    fn link(&mut self) -> Result<Option<Link>, ScanError> {
        match &self.api {
            Some(api) => native_link(api),
            None => Ok(netsh::parse_link(&run_netsh(&["wlan", "show", "interfaces"])?)),
        }
    }

    fn adapter(&mut self) -> Option<Adapter> {
        let api = self.api.as_ref()?;
        let interface = api.interface().ok()?;
        let phys = api.phy_types(&interface.InterfaceGuid).unwrap_or_default();
        Some(Adapter { phy: adapter::phy_label(&phys), ..adapter::details(&interface.InterfaceGuid) })
    }
}

fn native_scan(api: &Client) -> Result<Vec<Network>, ScanError> {
    let guid = api.interface()?.InterfaceGuid;
    api.scan(&guid)?;
    let heard = api.bss_list(&guid)?;
    // Some builds answer with blanked entries instead of an error when location is off.
    if !heard.is_empty() && heard.iter().all(|b| b.mac == [0; 6]) {
        return Err(ScanError::LocationDenied);
    }
    let saved = api.saved_ssids(&guid).unwrap_or_default();
    let networks = heard.iter().filter_map(|bss| {
        let seen = Sighting {
            mac: bss.mac,
            ssid: &bss.ssid,
            rssi: bss.rssi,
            quality: Some(bss.quality),
            freq: bss.freq,
            privacy: bss.privacy,
            beacon_interval: Some(bss.beacon_interval),
        };
        let mut n = Network::new(seen, &ie::parse(&bss.ies))?;
        n.saved = !n.hidden && saved.contains(&bss.ssid);
        Some(n)
    });
    let mut networks = dedupe(networks.collect());
    mark_active(&mut networks, native_link(api).ok().flatten().as_ref());
    Ok(networks)
}

fn native_link(api: &Client) -> Result<Option<Link>, ScanError> {
    let interface = api.interface()?;
    if interface.isState != wlan_interface_state_connected {
        return Ok(None);
    }
    let link = api.connection(&interface.InterfaceGuid)?.wlanAssociationAttributes;
    let mbps = |kbps: u32| (kbps > 0).then(|| f64::from(kbps) / 1000.0);
    Ok(Some(Link {
        ssid: wlanapi::ssid_text(&link.dot11Ssid),
        bssid: Some(mac_text(link.dot11Bssid)),
        rssi: api.rssi(&interface.InterfaceGuid).ok().filter(|&dbm| dbm < 0),
        quality: Some(link.wlanSignalQuality.min(100) as u8),
        tx_rate: mbps(link.ulTxRate),
        rx_rate: mbps(link.ulRxRate),
    }))
}

fn run_netsh(args: &[&str]) -> Result<String, ScanError> {
    let output = Command::new("netsh").args(args).creation_flags(CREATE_NO_WINDOW).output();
    let output = output.map_err(|e| ScanError::Failed(format!("could not run netsh: {e}")))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    match netsh::diagnose(&text) {
        Some(problem) if !output.status.success() => Err(problem),
        _ => Ok(text),
    }
}

fn netsh_scan() -> Result<Vec<Network>, ScanError> {
    let text = run_netsh(&["wlan", "show", "networks", "mode=bssid"])?;
    let mut networks = dedupe(netsh::parse_networks(&text));
    if networks.is_empty()
        && let Some(problem) = netsh::diagnose(&text)
    {
        return Err(problem);
    }
    let link = run_netsh(&["wlan", "show", "interfaces"]).ok().and_then(|t| netsh::parse_link(&t));
    mark_active(&mut networks, link.as_ref());
    Ok(networks)
}
