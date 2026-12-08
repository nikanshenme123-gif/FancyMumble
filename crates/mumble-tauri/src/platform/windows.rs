//! Windows platform: single-instance activation and deep-link IPC.
//!
//! When the user launches Fancy Mumble again while an instance is already
//! running (for example when it is hidden in the system tray) or clicks a
//! `fancy://` link in the browser, Windows spawns a fresh process instead
//! of activating the running one. We coordinate instances over a loopback
//! TCP listener with a verified line handshake:
//!
//! - The first instance binds `127.0.0.1:DEEP_LINK_PORT` and replies with
//!   [`ACK_MSG`] to valid requests.
//! - A secondary process (a `fancy://` launch, or a plain release launch
//!   unless `FANCY_ALLOW_MULTI_INSTANCE` is set) connects, grants
//!   foreground focus permission via `AllowSetForegroundWindow(ASFW_ANY)`,
//!   sends either the `fancy://` URL or [`ACTIVATE_MSG`], waits for
//!   [`ACK_MSG`], and exits cleanly so the existing window wakes up.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use tauri::{Emitter, Manager};
use tracing::info;

/// Loopback port used for single-instance & deep-link IPC.
///
/// Chosen to be specific to this app and unlikely to conflict.
/// Falls in the IANA dynamic/private port range (49152-65535).
const DEEP_LINK_PORT: u16 = 58_722;

/// Handshake payload sent when activating an already-running instance.
const ACTIVATE_MSG: &str = "FANCYMUMBLE_ACTIVATE";

/// Acknowledgement returned by the primary Fancy Mumble listener so a
/// secondary launch never exits if another unrelated app holds the port.
const ACK_MSG: &str = "FANCYMUMBLE_OK";

/// Timeout when dialling an existing instance.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);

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

    // SAFETY: `AllowSetForegroundWindow(ASFW_ANY)` is a stateless Win32 API
    // call allowing the running Fancy Mumble process to bring its window to
    // the foreground when woken up from the tray.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// If a running Fancy Mumble instance is already listening, forward any
/// `fancy://` deep-link URL or bring the existing window to the foreground.
///
/// Returns `true` when an existing instance acknowledged the request (the
/// caller should exit immediately). Returns `false` when no running
/// instance handled the request (or in debug/multi-instance launches
/// without a `fancy://` URL).
pub fn try_forward_deep_link() -> bool {
    let deep_link = std::env::args().nth(1).filter(|a| a.starts_with("fancy://"));
    let allow_multi = cfg!(debug_assertions) || std::env::var_os("FANCY_ALLOW_MULTI_INSTANCE").is_some();

    let payload = match deep_link.as_deref() {
        Some(url) => url,
        None if !allow_multi => ACTIVATE_MSG,
        None => return false,
    };

    let Ok(mut stream) = TcpStream::connect_timeout(&ipc_addr(), CONNECT_TIMEOUT) else {
        if deep_link.is_some() {
            info!("deep-link: no running instance found, handling locally");
        }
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
    if reader.read_line(&mut ack).is_err() || ack.trim() != ACK_MSG {
        return false;
    }

    if deep_link.is_some() {
        info!("deep-link: forwarded {payload:?} to running instance, exiting");
    } else {
        info!("single-instance: activated running instance, exiting");
    }
    true
}

/// Attempt to bind the single-instance & deep-link IPC listener port.
///
/// If the bind succeeds this instance becomes the primary listener:
/// activation requests wake up the updater or main window (leaving tray
/// low-memory mode if needed), and `fancy://` URLs are also emitted as
/// `deep-link-open` Tauri events.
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
        focus_active_window(&handle);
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
