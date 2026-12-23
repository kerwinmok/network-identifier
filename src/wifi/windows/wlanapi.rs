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
