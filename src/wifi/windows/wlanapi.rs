//! Thin safe wrapper around the Native Wi-Fi API (`wlanapi.dll`).

use crate::wifi::scanner::ScanError;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NDIS_DOT11_POWER_STATE_INVALID, HANDLE};
use windows_sys::Win32::NetworkManagement::WiFi::*;
use windows_sys::core::GUID;

/// Drivers must finish a scan within four seconds.
const SCAN_TIMEOUT: Duration = Duration::from_secs(4);

fn check(code: u32) -> Result<(), ScanError> {
    match code {
        0 => Ok(()),
        ERROR_ACCESS_DENIED => Err(ScanError::LocationDenied),
        ERROR_NDIS_DOT11_POWER_STATE_INVALID => Err(ScanError::RadioOff),
        code => Err(ScanError::Failed(std::io::Error::from_raw_os_error(code as i32).to_string())),
    }
}

/// Memory owned by the API, released on drop.
struct Buffer<T>(*mut T);

impl<T> std::ops::Deref for Buffer<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: only built from pointers a successful API call returned
        unsafe { &*self.0 }
    }
}

impl<T> Drop for Buffer<T> {
    fn drop(&mut self) {
        // SAFETY: the pointer came from the API and is freed exactly once
        unsafe { WlanFreeMemory(self.0.cast()) }
    }
}

#[derive(Default)]
struct ScanSignal {
    done: Mutex<bool>,
    changed: Condvar,
}

unsafe extern "system" fn on_notification(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    // SAFETY: Windows passes valid data, and the context outlives the open handle
    let (data, signal) = unsafe { (&*data, &*context.cast::<ScanSignal>()) };
    let code = data.NotificationCode as i32;
    if code == wlan_notification_acm_scan_complete || code == wlan_notification_acm_scan_fail {
        *signal.done.lock().unwrap() = true;
        signal.changed.notify_all();
    }
}

pub struct Client {
    handle: HANDLE,
    signal: Box<ScanSignal>,
}

// SAFETY: WLAN handles may be used from any thread
unsafe impl Send for Client {}

impl Client {
    pub fn open() -> Result<Client, ScanError> {
        let (mut version, mut handle) = (0, null_mut());
        // SAFETY: all out-pointers are valid for the duration of the call
        check(unsafe { WlanOpenHandle(2, null(), &mut version, &mut handle) })?;
        let client = Client { handle, signal: Box::default() };
        let context: *const ScanSignal = &*client.signal;
        // SAFETY: `signal` is boxed, so its address stays valid until the handle closes in Drop
        check(unsafe {
            WlanRegisterNotification(
                handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                0,
                Some(on_notification),
                context.cast(),
                null(),
                null_mut(),
            )
        })?;
        Ok(client)
    }

    /// The connected interface if there is one, otherwise the first.
    pub fn interface(&self) -> Result<WLAN_INTERFACE_INFO, ScanError> {
        let mut list = null_mut();
        // SAFETY: valid handle and out-pointer
        check(unsafe { WlanEnumInterfaces(self.handle, null(), &mut list) })?;
        let list = Buffer(list);
        // SAFETY: the API reports how many entries follow the header
        let all = unsafe {
            std::slice::from_raw_parts(
                (&raw const (*list.0).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
                list.dwNumberOfItems as usize,
            )
        };
        let connected = all.iter().find(|i| i.isState == wlan_interface_state_connected);
        connected.or(all.first()).copied().ok_or(ScanError::NoAdapter)
    }

    /// Asks for a scan and waits until the driver reports it finished.
    pub fn scan(&self, interface: &GUID) -> Result<(), ScanError> {
        *self.signal.done.lock().unwrap() = false;
        // SAFETY: valid handle and GUID; optional arguments are null
        check(unsafe { WlanScan(self.handle, interface, null(), null(), null()) })?;
        let done = self.signal.done.lock().unwrap();
        // A timeout is fine: the BSS list still holds whatever was heard so far.
        drop(self.signal.changed.wait_timeout_while(done, SCAN_TIMEOUT, |done| !*done));
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: closes the handle once; Windows drains callbacks before returning
        unsafe { WlanCloseHandle(self.handle, null()) };
    }
}

/// One entry of the BSS list, with its raw information elements copied out.
pub struct Bss {
    pub ssid: Vec<u8>,
    pub mac: [u8; 6],
    pub rssi: i32,
    pub quality: u8,
    pub freq: u32,
    pub privacy: bool,
    pub beacon_interval: u16,
    pub ies: Vec<u8>,
}

fn ssid_bytes(ssid: &DOT11_SSID) -> &[u8] {
    &ssid.ucSSID[..(ssid.uSSIDLength as usize).min(32)]
}

impl Client {
    pub fn bss_list(&self, interface: &GUID) -> Result<Vec<Bss>, ScanError> {
        let mut list = null_mut();
        // SAFETY: valid handle, GUID and out-pointer
        check(unsafe {
            WlanGetNetworkBssList(self.handle, interface, null(), dot11_BSS_type_any, 0, null(), &mut list)
        })?;
        let list = Buffer(list);
        let base = list.0.cast::<u8>();
        let total = list.dwTotalSize as usize;
        let header = std::mem::offset_of!(WLAN_BSS_LIST, wlanBssEntries);
        let stride = size_of::<WLAN_BSS_ENTRY>();
        let mut out = Vec::with_capacity(list.dwNumberOfItems as usize);
        for i in 0..list.dwNumberOfItems as usize {
            let at = header + i * stride;
            if at + stride > total {
                break;
            }
            // SAFETY: the entry lies inside the buffer, checked just above
            let entry = unsafe { &*base.add(at).cast::<WLAN_BSS_ENTRY>() };
            let (start, len) = (at + entry.ulIeOffset as usize, entry.ulIeSize as usize);
            let ies = if start.checked_add(len).is_some_and(|end| end <= total) {
                // SAFETY: the element blob lies inside the buffer, checked just above
                unsafe { std::slice::from_raw_parts(base.add(start), len) }.to_vec()
            } else {
                Vec::new()
            };
            out.push(Bss {
                ssid: ssid_bytes(&entry.dot11Ssid).to_vec(),
                mac: entry.dot11Bssid,
                rssi: entry.lRssi,
                quality: entry.uLinkQuality.min(100) as u8,
                freq: entry.ulChCenterFrequency / 1000,
                privacy: entry.usCapabilityInformation & 0x0010 != 0,
                beacon_interval: entry.usBeaconPeriod,
                ies,
            });
        }
        Ok(out)
    }

    /// SSIDs that have a saved profile on this PC.
    pub fn saved_ssids(&self, interface: &GUID) -> Result<Vec<Vec<u8>>, ScanError> {
        let mut list = null_mut();
        // SAFETY: valid handle, GUID and out-pointer
        check(unsafe { WlanGetAvailableNetworkList(self.handle, interface, 0, null(), &mut list) })?;
        let list = Buffer(list);
        // SAFETY: the API reports how many entries follow the header
        let all = unsafe {
            std::slice::from_raw_parts(
                (&raw const (*list.0).Network).cast::<WLAN_AVAILABLE_NETWORK>(),
                list.dwNumberOfItems as usize,
            )
        };
        let saved = all.iter().filter(|n| n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0);
        Ok(saved.map(|n| ssid_bytes(&n.dot11Ssid).to_vec()).collect())
    }

    /// Reads one interface setting as a fixed-size struct.
    fn query<T: Copy>(&self, interface: &GUID, opcode: WLAN_INTF_OPCODE) -> Result<T, ScanError> {
        let (mut size, mut data) = (0, null_mut());
        // SAFETY: valid handle, GUID and out-pointers
        check(unsafe {
            WlanQueryInterface(self.handle, interface, opcode, null(), &mut size, &mut data, null_mut())
        })?;
        let data = Buffer(data.cast::<T>());
        if (size as usize) < size_of::<T>() {
            return Err(ScanError::Failed("short reply from the Wi-Fi driver".into()));
        }
        Ok(*data)
    }

    pub fn connection(&self, interface: &GUID) -> Result<WLAN_CONNECTION_ATTRIBUTES, ScanError> {
        self.query(interface, wlan_intf_opcode_current_connection)
    }

    pub fn rssi(&self, interface: &GUID) -> Result<i32, ScanError> {
        self.query(interface, wlan_intf_opcode_rssi)
    }

    /// PHY types the adapter supports, in driver order.
    pub fn phy_types(&self, interface: &GUID) -> Result<Vec<DOT11_PHY_TYPE>, ScanError> {
        let mut caps = null_mut();
        // SAFETY: valid handle, GUID and out-pointer
        check(unsafe { WlanGetInterfaceCapability(self.handle, interface, null(), &mut caps) })?;
        let caps = Buffer(caps);
        let count = (caps.dwNumberOfSupportedPhys as usize).min(caps.dot11PhyTypes.len());
        Ok(caps.dot11PhyTypes[..count].to_vec())
    }
}

/// Text of an SSID as the API returned it.
pub fn ssid_text(ssid: &DOT11_SSID) -> String {
    crate::wifi::ssid_text(ssid_bytes(ssid))
}
