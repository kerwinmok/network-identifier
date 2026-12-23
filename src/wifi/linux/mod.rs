//! Linux backend: `iw` for full detail, `nmcli` when `iw` is missing or empty.

pub mod iw;
pub mod nmcli;

use super::scanner::{Adapter, Link, ScanError, Scanner, dedupe, mark_active, subnet_mask};
use super::{Network, channel::Band};
use std::path::Path;
use std::process::Command;

/// Runs a tool and returns stdout, or stderr's text on failure.
fn run(tool: &str, args: &[&str]) -> Result<String, String> {
    // a fixed locale keeps the output parseable
    let output = Command::new(tool).args(args).env("LC_ALL", "C").output();
    let output = output.map_err(|e| format!("{tool}: {e}"))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(format!("{tool}: {}", String::from_utf8_lossy(&output.stderr).trim())),
    }
}

pub struct LinuxScanner {
    interface: Option<String>,
    used_nmcli: bool,
}

impl LinuxScanner {
    pub fn new() -> LinuxScanner {
        let entries = std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten();
        let mut wifi = entries.filter(|e| e.path().join("phy80211").exists());
        let interface = wifi.next().map(|e| e.file_name().to_string_lossy().into_owned());
        LinuxScanner { interface, used_nmcli: false }
    }

    fn interface(&self) -> Result<String, ScanError> {
        self.interface.clone().ok_or(ScanError::NoAdapter)
    }
}

impl Scanner for LinuxScanner {
    fn backend(&self) -> &'static str {
        if self.used_nmcli { "nmcli" } else { "iw" }
    }

    fn scan(&mut self) -> Result<Vec<Network>, ScanError> {
        let dev = self.interface()?;
        // Triggering a scan needs root. Without it, NetworkManager can trigger one for us
        // and iw may still read the cached results.
        let text = run("iw", &["dev", &dev, "scan", "-u"]).or_else(|_| {
            let _ = run("nmcli", &["device", "wifi", "rescan", "ifname", &dev]);
            run("iw", &["dev", &dev, "scan", "dump", "-u"])
        });
        let mut networks = text.as_deref().map(iw::parse_scan).unwrap_or_default();
        self.used_nmcli = networks.is_empty();
        if self.used_nmcli {
            let args = ["-t", "-f", nmcli::FIELDS, "device", "wifi", "list", "ifname", &dev];
            networks = match (run("nmcli", &args), text) {
                (Ok(list), _) => nmcli::parse_list(&list),
                (Err(_), Ok(_)) => Vec::new(), // iw worked and simply heard nothing
                (Err(nm), Err(iw)) if iw.contains("Network is down") || nm.contains("Wi-Fi is disabled") => {
                    return Err(ScanError::RadioOff);
                }
                (Err(nm), Err(iw)) => return Err(ScanError::Failed(format!("{iw}; {nm}"))),
            };
        }
        let mut networks = dedupe(networks);
        if let Ok(link) = self.link() {
            mark_active(&mut networks, link.as_ref());
        }
        Ok(networks)
    }

    fn link(&mut self) -> Result<Option<Link>, ScanError> {
        let dev = self.interface()?;
        let text = run("iw", &["dev", &dev, "link"]).map_err(ScanError::Failed)?;
        Ok(iw::parse_link(&text))
    }

    fn adapter(&mut self) -> Option<Adapter> {
        let dev = self.interface.as_deref()?;
        let sys = Path::new("/sys/class/net").join(dev);
        let driver = std::fs::read_link(sys.join("device/driver")).ok();
        let mut adapter = Adapter {
            name: dev.to_string(),
            description: "Linux wireless interface".into(),
            mac: std::fs::read_to_string(sys.join("address")).ok().map(|m| m.trim().to_string()),
            driver: driver.and_then(|d| Some(d.file_name()?.to_string_lossy().into_owned())),
            ..Default::default()
        };
        addresses(&mut adapter, &run("ip", &["-o", "addr", "show", "dev", dev]).unwrap_or_default());
        let route = run("ip", &["route", "show", "default", "dev", dev]).unwrap_or_default();
        adapter.gateway = word_after(&route, "via").and_then(|ip| ip.parse().ok());
        let resolv = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        let servers = resolv.lines().filter_map(|l| l.strip_prefix("nameserver")?.trim().parse().ok());
        adapter.dns = servers.collect();
        Some(adapter)
    }
}

fn word_after<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.split_whitespace().skip_while(|w| *w != key).nth(1)
}

/// Reads `ip -o addr` lines: `3: wlan0    inet 192.0.2.5/24 brd ...`.
fn addresses(adapter: &mut Adapter, text: &str) {
    for line in text.lines() {
        if let Some(ip) = word_after(line, "inet") {
            adapter.ipv4.push(ip.into());
            let prefix = ip.split_once('/').and_then(|(_, p)| p.parse().ok());
            adapter.subnet = adapter.subnet.take().or(prefix.map(subnet_mask));
        } else if let Some(ip) = word_after(line, "inet6") {
            adapter.ipv6.push(ip.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ip_addresses() {
        let mut a = Adapter::default();
        addresses(
            &mut a,
            "3: wlan0    inet 192.0.2.5/24 brd 192.0.2.255 scope global wlan0\\ valid_lft\n3: wlan0    inet6 fe80::1/64 scope link \\ valid_lft\n",
        );
        assert_eq!((a.ipv4, a.ipv6), (vec!["192.0.2.5/24".to_string()], vec!["fe80::1/64".to_string()]));
        assert_eq!(a.subnet.as_deref(), Some("255.255.255.0"));
        assert_eq!(word_after("default via 192.0.2.1 proto dhcp", "via"), Some("192.0.2.1"));
        assert_eq!(word_after("", "via"), None);
    }
}
