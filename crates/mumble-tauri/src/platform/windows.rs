//! Windows platform: single-instance activation and deep-link IPC.
//!
//! Uses a kernel-level Win32 named mutex (`Local\FancyMumble.SingleInstance`)
//! so double-clicking the executable while Fancy Mumble is hidden in the system
//! tray can never spawn a second window, even if loopback IPC is temporarily
//! busy or slow. A loopback TCP listener forwards activation requests and
//! `fancy://` deep-link URLs to the primary instance and restores its window
//! on the main UI thread.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use tauri::{Emitter, Manager};
use tracing::info;

/// Loopback port used for single-instance & deep-link IPC.
const DEEP_LINK_PORT: u16 = 58_722;

/// Handshake payload sent when activating an already-running instance.
const ACTIVATE_MSG: &str = "FANCYMUMBLE_ACTIVATE";

/// Acknowledgement returned by the primary Fancy Mumble listener.
const ACK_MSG: &str = "FANCYMUMBLE_OK";

/// Timeout when dialling an existing instance.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);

/// Number of IPC dial retries when another instance holds the mutex.
const CONNECT_RETRIES: usize = 5;

/// Delay between IPC dial retries.
const RETRY_DELAY: Duration = Duration::from_millis(120);

/// Timeout for exchanging the single-instance handshake.
const IO_TIMEOUT: Duration = Duration::from_secs(2);

fn ipc_addr() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], DEEP_LINK_PORT))
}

#[allow(
    unsafe_code,
    reason = "AllowSetForegroundWindow grants the existing instance permission to take focus on Windows"
)]
fn allow_existing_instance_foreground() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    // SAFETY: stateless Win32 API call allowing the running Fancy Mumble
    // process to restore its window to the foreground from the system tray.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Acquire the per-session single-instance mutex.
/// Returns `true` if another instance already holds it.
#[allow(
    unsafe_code,
    reason = "Win32 CreateMutexW guarantees deterministic single-instance detection even if IPC fails"
)]
fn acquire_instance_mutex() -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = OsStr::new("Local\\FancyMumble.SingleInstance")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: `name` is null-terminated UTF-16 and lives across the call.
    // The returned handle is intentionally leaked for the process lifetime so
    // Windows keeps the mutex alive until this process exits.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    unsafe { GetLastError() == ERROR_ALREADY_EXISTS }
}

fn send_ipc_payload(payload: &str) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&ipc_addr(), CONNECT_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    allow_existing_instance_foreground();

    let line = format!("{payload}\n");
    if stream.write_all(line.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }

    let mut ack = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut ack).is_ok() && ack.trim() == ACK_MSG
}

/// If a running Fancy Mumble instance is already active, forward any
/// `fancy://` deep-link URL or bring the existing window to the foreground.
///
/// Returns `true` when this secondary process should exit immediately.
pub fn try_forward_deep_link() -> bool {
    let deep_link = std::env::args().nth(1).filter(|a| a.starts_with("fancy://"));
    let allow_multi =
        cfg!(debug_assertions) || std::env::var_os("FANCY_ALLOW_MULTI_INSTANCE").is_some();

    let payload = match deep_link.as_deref() {
        Some(url) => url,
        None if !allow_multi => ACTIVATE_MSG,
        None => return false,
    };

    let already_running = !allow_multi && acquire_instance_mutex();

    let attempts = if already_running { CONNECT_RETRIES } else { 1 };
    for attempt in 0..attempts {
        if send_ipc_payload(payload) {
            if deep_link.is_some() {
                info!("deep-link: forwarded {payload:?} to running instance, exiting");
            } else {
                info!("single-instance: activated running instance, exiting");
            }
            return true;
        }
        if attempt + 1 < attempts {
            std::thread::sleep(RETRY_DELAY);
        }
    }

    if already_running {
        info!("single-instance: mutex already held by running instance, exiting");
        return true;
    }

    if deep_link.is_some() {
        info!("deep-link: no running instance found, handling locally");
    }
    false
}

/// Bind the single-instance & deep-link IPC listener port.
pub fn start_deep_link_listener(handle: tauri::AppHandle) {
    let Ok(listener) = TcpListener::bind(ipc_addr()) else {
        return;
    };

    info!("single-instance: IPC listener bound on {}", ipc_addr());

    let _ = std::thread::Builder::new()
        .name("deep-link-ipc".into())
        .spawn(move || run_listener(handle, listener));
}

fn run_listener(handle: tauri::AppHandle, listener: TcpListener) {
    for stream in listener.incoming() {
        let Ok(mut s) = stream else { continue };
        let _ = s.set_read_timeout(Some(IO_TIMEOUT));
        let _ = s.set_write_timeout(Some(IO_TIMEOUT));

        let mut line = String::new();
        let read_ok = {
            let mut reader = BufReader::new(&s);
            reader.read_line(&mut line).is_ok()
        };
        if !read_ok {
            continue;
        }

        let msg = line.trim();
        let is_deep_link = msg.starts_with("fancy://");
        if msg != ACTIVATE_MSG && !is_deep_link {
            continue;
        }

        let ack = format!("{ACK_MSG}\n");
        let _ = s.write_all(ack.as_bytes());
        let _ = s.flush();

        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || focus_active_window(&h));
        if is_deep_link {
            let _ = handle.emit("deep-link-open", msg.to_owned());
        }
    }
}

fn focus_active_window(handle: &tauri::AppHandle) {
    if let Some(updater) = handle.get_webview_window(crate::updater::UPDATER_WINDOW_LABEL) {
        if updater.is_minimized().unwrap_or(false) {
            let _ = updater.unminimize();
        }
        let _ = updater.show();
        let _ = updater.set_focus();
        return;
    }
    crate::updater::show_main_window(handle);
}
