//! IP configuration and driver details for the Wi-Fi adapter.

use crate::wifi::scanner::{Adapter, subnet_mask};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::NetworkManagement::WiFi::*;
use windows_sys::Win32::Networking::WinSock::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::core::GUID;

/// Fills in what the IP helper API and the registry know about the adapter `guid`.
pub fn details(guid: &GUID) -> Adapter {
    let id = guid_text(guid);
    let mut adapter = Adapter { driver: driver(&id), ..Default::default() };
    let Some(buffer) = adapter_table() else { return adapter };
    let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: the API links every node inside `buffer`, which outlives this loop, and all
    // strings are NUL-terminated
    while let Some(a) = unsafe { next.as_ref() } {
        if unsafe { ansi(a.AdapterName) }.eq_ignore_ascii_case(&id) {
            unsafe { fill(&mut adapter, a) };
            break;
        }
        next = a.Next;
    }
    adapter
}

/// Fetches the adapter table, growing the buffer if adapters appear in between.
/// `u64` elements keep it aligned for the structs inside.
fn adapter_table() -> Option<Vec<u64>> {
    let mut size = 16 * 1024u32;
    for _ in 0..3 {
        let mut buffer = vec![0u64; size.div_ceil(8) as usize];
        // SAFETY: `size` matches the buffer length in bytes
        let code = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST,
                null(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match code {
            0 => return Some(buffer),
            ERROR_BUFFER_OVERFLOW => continue,
            _ => return None,
        }
    }
    None
}

/// SAFETY: `a` must be a node from a live `GetAdaptersAddresses` buffer.
unsafe fn fill(out: &mut Adapter, a: &IP_ADAPTER_ADDRESSES_LH) {
    unsafe {
        out.name = wide(a.FriendlyName);
        out.description = wide(a.Description);
        if a.PhysicalAddressLength == 6 {
            let m = a.PhysicalAddress;
            out.mac = Some(crate::wifi::mac_text([m[0], m[1], m[2], m[3], m[4], m[5]]));
        }
        // a disconnected adapter keeps stale addresses around
        if a.OperStatus != IfOperStatusUp {
            return;
        }
        let mut unicast = a.FirstUnicastAddress;
        while let Some(u) = unicast.as_ref() {
            match address(&u.Address) {
                Some(IpAddr::V4(ip)) => {
                    out.ipv4.push(format!("{ip}/{}", u.OnLinkPrefixLength));
                    out.subnet.get_or_insert_with(|| subnet_mask(u.OnLinkPrefixLength));
                }
                Some(IpAddr::V6(ip)) => out.ipv6.push(format!("{ip}/{}", u.OnLinkPrefixLength)),
                None => {}
            }
            unicast = u.Next;
        }
        let mut gateway = a.FirstGatewayAddress;
        while let Some(g) = gateway.as_ref() {
            // prefer IPv4: it is what the latency probe can reach everywhere
            let ip = address(&g.Address);
            if out.gateway.is_none() || ip.is_some_and(|ip| ip.is_ipv4()) {
                out.gateway = ip.or(out.gateway);
            }
            gateway = g.Next;
        }
        let mut dns = a.FirstDnsServerAddress;
        while let Some(d) = dns.as_ref() {
            out.dns.extend(address(&d.Address));
            dns = d.Next;
        }
    }
}

/// SAFETY: `s` must describe a live socket address.
unsafe fn address(s: &SOCKET_ADDRESS) -> Option<IpAddr> {
    unsafe {
        match s.lpSockaddr.as_ref()?.sa_family {
            AF_INET => {
                let v4 = &*s.lpSockaddr.cast::<SOCKADDR_IN>();
                Some(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()).into())
            }
            AF_INET6 => {
                let v6 = &*s.lpSockaddr.cast::<SOCKADDR_IN6>();
                Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}

/// SAFETY: `s` must be null or NUL-terminated.
unsafe fn wide(s: *const u16) -> String {
    if s.is_null() {
        return String::new();
    }
    let len = (0..).take_while(|&i| unsafe { *s.add(i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s, len) })
}

/// SAFETY: `s` must be null or NUL-terminated.
unsafe fn ansi(s: *const u8) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(s.cast()) }.to_string_lossy().into_owned()
}

fn guid_text(g: &GUID) -> String {
    let d = g.data4;
    let tail: String = d[2..].iter().map(|b| format!("{b:02X}")).collect();
    format!("{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{tail}}}", g.data1, g.data2, g.data3, d[0], d[1])
}

/// Registry class key that lists every network adapter's driver.
const NET_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";

/// Driver vendor, version and date for the adapter with this GUID.
fn driver(id: &str) -> Option<String> {
    let slot = (0..200).map(|i| format!(r"{NET_CLASS}\{i:04}")).find(|key| {
        reg_string(key, "NetCfgInstanceId").is_some_and(|found| found.eq_ignore_ascii_case(id))
    })?;
    let parts = ["ProviderName", "DriverVersion", "DriverDate"];
    let text: Vec<String> = parts.iter().filter_map(|name| reg_string(&slot, name)).collect();
    (!text.is_empty()).then(|| text.join(" "))
}

fn reg_string(key: &str, name: &str) -> Option<String> {
    let nul = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (nul(key), nul(name));
    let mut value = [0u16; 128];
    let mut size = size_of_val(&value) as u32;
    // SAFETY: strings are NUL-terminated and `size` matches the value buffer
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let len = value.iter().position(|&c| c == 0)?;
    (code == 0).then(|| String::from_utf16_lossy(&value[..len]))
}

/// Newest Wi-Fi generation in the adapter's PHY list.
pub fn phy_label(types: &[DOT11_PHY_TYPE]) -> Option<&'static str> {
    let generations = [
        (dot11_phy_type_eht, "Wi-Fi 7 (be)"),
        (dot11_phy_type_he, "Wi-Fi 6 (ax)"),
        (dot11_phy_type_vht, "Wi-Fi 5 (ac)"),
        (dot11_phy_type_ht, "Wi-Fi 4 (n)"),
    ];
    generations.iter().find(|(kind, _)| types.contains(kind)).map(|(_, label)| *label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_guids_like_the_ip_helper_api() {
        let guid = GUID::from_u128(0x01234567_89ab_cdef_0123_456789abcdef);
        assert_eq!(guid_text(&guid), "{01234567-89AB-CDEF-0123-456789ABCDEF}");
    }

    #[test]
    fn names_the_newest_phy() {
        assert_eq!(phy_label(&[dot11_phy_type_ht, dot11_phy_type_he]), Some("Wi-Fi 6 (ax)"));
        assert_eq!(phy_label(&[]), None);
    }
}
