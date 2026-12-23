//! The embedded dashboard: starts the server, opens a window, and waits for it to close.

mod server;
mod state;
mod workers;

use state::Shared;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

pub struct Options {
    pub port: u16,
    pub interval: u64,
    pub open: bool,
    pub keep_alive: bool,
}

pub fn run(options: &Options) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", options.port))?;
    let url = format!("http://127.0.0.1:{}/", listener.local_addr()?.port());
    let shared = Arc::new(Shared::new(options.interval, options.keep_alive));
    println!("Dashboard: {url}");
    println!("Close the window or press Ctrl+C to stop.");
    let server = shared.clone();
    std::thread::spawn(move || server::serve(listener, server));
    let scans = shared.clone();
    let scan_thread = std::thread::spawn(move || workers::scan_loop(&scans));
    let live = shared.clone();
    let live_thread = std::thread::spawn(move || workers::live_loop(&live));
    if options.open {
        open_window(&url);
        #[cfg(windows)]
        drop_own_console();
    }
    shared.wait_until_idle();
    shared.cancel_test.store(true, std::sync::atomic::Ordering::Relaxed);
    // let both loops finish so the WLAN handles close properly
    let _ = scan_thread.join();
    let _ = live_thread.join();
    Ok(())
}

fn spawn(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> bool {
    let quiet = Command::new(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    quiet.is_ok()
}

/// Prefers a chromeless Chromium window and falls back to the default browser.
fn open_window(url: &str) {
    let app = format!("--app={url}");
    let args = [app.as_str(), "--window-size=1280,860"];
    if !browsers().iter().any(|browser| spawn(browser, &args)) {
        let opener = if cfg!(windows) { "explorer.exe" } else { "xdg-open" };
        spawn(opener, &[url]);
    }
}

#[cfg(windows)]
fn browsers() -> Vec<PathBuf> {
    let roots = ["ProgramFiles(x86)", "ProgramFiles", "LocalAppData"];
    let paths = [r"Microsoft\Edge\Application\msedge.exe", r"Google\Chrome\Application\chrome.exe"];
    let roots: Vec<PathBuf> = roots.iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    let all = paths.iter().flat_map(|path| roots.iter().map(move |root| root.join(path)));
    all.filter(|path| path.exists()).collect()
}

#[cfg(not(windows))]
fn browsers() -> Vec<PathBuf> {
    ["google-chrome", "chromium", "chromium-browser", "microsoft-edge"].map(PathBuf::from).to_vec()
}

/// Opens the Windows page that controls whether apps may see Wi-Fi details.
pub fn open_location_settings() -> bool {
    cfg!(windows) && spawn("explorer.exe", &["ms-settings:privacy-location"])
}

/// Started by double-click, Windows gives us a console window of our own that would
/// only sit behind the dashboard. A console shared with a shell is left alone.
#[cfg(windows)]
fn drop_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pids = [0u32; 2];
    // SAFETY: the count matches the array, and FreeConsole only detaches this process
    unsafe {
        if GetConsoleProcessList(pids.as_mut_ptr(), 2) == 1 {
            FreeConsole();
        }
    }
}
