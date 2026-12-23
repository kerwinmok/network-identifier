//! One ICMP echo at a time, without administrator rights.

use std::net::Ipv4Addr;
use std::time::Duration;

pub const TIMEOUT: Duration = Duration::from_millis(900);

/// Sends echoes from one local address, so replies measure the Wi-Fi path even when
/// another adapter holds the default route.
#[cfg(windows)]
pub struct Pinger(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Pinger {
    pub fn new() -> Option<Pinger> {
        // SAFETY: no arguments; an invalid handle is rejected below
        let handle = unsafe { windows_sys::Win32::NetworkManagement::IpHelper::IcmpCreateFile() };
        (handle != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE).then_some(Pinger(handle))
    }

    /// Round-trip time in milliseconds, or `None` if no reply came back in time.
    pub fn echo(&self, source: Ipv4Addr, target: Ipv4Addr) -> Option<f64> {
        use windows_sys::Win32::NetworkManagement::IpHelper::{ICMP_ECHO_REPLY, IcmpSendEcho2Ex};
        let payload = [0x61u8; 32];
        // room for one reply, the echoed payload and an ICMP error; u64 keeps it aligned
        let mut reply = [0u64; 32];
        let started = std::time::Instant::now();
        // SAFETY: the handle is open and every buffer length matches its buffer
        let replies = unsafe {
            IcmpSendEcho2Ex(
                self.0,
                std::ptr::null_mut(),
                None,
                std::ptr::null(),
                u32::from_ne_bytes(source.octets()),
                u32::from_ne_bytes(target.octets()),
                payload.as_ptr().cast(),
                payload.len() as u16,
                std::ptr::null(),
                reply.as_mut_ptr().cast(),
                size_of_val(&reply) as u32,
                TIMEOUT.as_millis() as u32,
            )
        };
        // Windows rounds its own figure to whole milliseconds, so time it here
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        // SAFETY: the buffer is large enough and aligned for the reply header
        let status = unsafe { (*reply.as_ptr().cast::<ICMP_ECHO_REPLY>()).Status };
        (replies > 0 && status == 0).then_some(elapsed)
    }
}

#[cfg(windows)]
impl Drop for Pinger {
    fn drop(&mut self) {
        // SAFETY: the handle came from IcmpCreateFile and is closed once
        unsafe { windows_sys::Win32::NetworkManagement::IpHelper::IcmpCloseHandle(self.0) };
    }
}

/// Raw ICMP needs privileges on Linux, so this borrows the setuid `ping` tool.
#[cfg(not(windows))]
pub struct Pinger;

#[cfg(not(windows))]
impl Pinger {
    pub fn new() -> Option<Pinger> {
        Some(Pinger)
    }

    pub fn echo(&self, source: Ipv4Addr, target: Ipv4Addr) -> Option<f64> {
        let (source, target) = (source.to_string(), target.to_string());
        let args = ["-n", "-c", "1", "-W", "1", "-I", &source, &target];
        let output = std::process::Command::new("ping").args(args).env("LC_ALL", "C").output().ok()?;
        parse_reply(&String::from_utf8_lossy(&output.stdout))
    }
}

#[cfg(any(not(windows), test))]
fn parse_reply(text: &str) -> Option<f64> {
    text.split_once("time=")?.1.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ping_output() {
        let text = "64 bytes from 192.0.2.1: icmp_seq=1 ttl=64 time=1.84 ms\n";
        assert_eq!(parse_reply(text), Some(1.84));
        assert_eq!(parse_reply("1 packets transmitted, 0 received, 100% packet loss"), None);
    }

    #[test]
    fn pings_loopback() {
        let Some(pinger) = Pinger::new() else { return };
        if let Some(ms) = pinger.echo(Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST) {
            assert!(ms < 500.0);
        }
    }
}
