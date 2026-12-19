//! System tray icon with voice-state indicator and quick actions.
//!
//! Shows the app icon in the GNOME top bar (or equivalent on other DEs).
//! The icon gains a green ring overlay while the user is transmitting audio.
//! Right-click menu provides Mute, Deafen, Disconnect, Show Window, and Quit.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use tauri::image::Image;
use tauri::menu::{
    CheckMenuItem, CheckMenuItemBuilder, MenuBuilder, MenuItem, MenuItemBuilder,
    PredefinedMenuItem,
};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Listener, Manager};
use tracing::{info, warn};

use crate::state::AppState;

/// Embedded app icon (compile-time).
const ICON_BYTES: &[u8] = include_bytes!("../../../icons/icon.png");

/// Tray icon ID so we can look it up later.
const TRAY_ID: &str = "main-tray";

// -- Menu item IDs --------------------------------------------------------

const ID_MUTE: &str = "tray-mute";
const ID_DEAFEN: &str = "tray-deafen";
const ID_DISCONNECT: &str = "tray-disconnect";
const ID_SHOW: &str = "tray-show";
const ID_QUIT: &str = "tray-quit";

/// Stored handles to menu items so we can update their state & labels at runtime.
static MUTE_ITEM: OnceLock<CheckMenuItem<tauri::Wry>> = OnceLock::new();
static DEAFEN_ITEM: OnceLock<CheckMenuItem<tauri::Wry>> = OnceLock::new();
static DISCONNECT_ITEM: OnceLock<MenuItem<tauri::Wry>> = OnceLock::new();
static SHOW_ITEM: OnceLock<MenuItem<tauri::Wry>> = OnceLock::new();
static QUIT_ITEM: OnceLock<MenuItem<tauri::Wry>> = OnceLock::new();

static IS_TALKING: AtomicBool = AtomicBool::new(false);
static IS_MUTED: AtomicBool = AtomicBool::new(false);
static IS_DEAFENED: AtomicBool = AtomicBool::new(false);
static IS_RECONNECTING: AtomicBool = AtomicBool::new(false);
static UNREAD_COUNT: AtomicU32 = AtomicU32::new(0);
static TRAY_TITLES: OnceLock<Mutex<(String, String)>> = OnceLock::new();

fn tray_titles() -> &'static Mutex<(String, String)> {
    TRAY_TITLES.get_or_init(|| {
        Mutex::new((
            "Fancy Mumble".to_string(),
            "Fancy Mumble ({{count}} unread)".to_string(),
        ))
    })
}

/// Localized labels for the desktop system tray menu & tooltip.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrayLocaleLabels {
    pub mute: String,
    pub deafen: String,
    pub disconnect: String,
    pub show_window: String,
    pub quit: String,
    pub app_title: String,
    pub unread_tooltip: String,
}

// -- Public API -----------------------------------------------------------

/// Create the system tray icon with context menu.
///
/// Call this inside `.setup()` after `AppState` has been managed.
pub fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let toggle_mute = CheckMenuItemBuilder::with_id(ID_MUTE, "Mute")
        .enabled(false)
        .build(app)?;
    let toggle_deafen = CheckMenuItemBuilder::with_id(ID_DEAFEN, "Deafen")
        .enabled(false)
        .build(app)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let disconnect = MenuItemBuilder::with_id(ID_DISCONNECT, "Disconnect")
        .enabled(false)
        .build(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let show_window = MenuItemBuilder::with_id(ID_SHOW, "Show Window").build(app)?;
    let quit = MenuItemBuilder::with_id(ID_QUIT, "Quit").build(app)?;

    // Store handles for later state sync.
    let _ = MUTE_ITEM.set(toggle_mute.clone());
    let _ = DEAFEN_ITEM.set(toggle_deafen.clone());
    let _ = DISCONNECT_ITEM.set(disconnect.clone());
    let _ = SHOW_ITEM.set(show_window.clone());
    let _ = QUIT_ITEM.set(quit.clone());

    let menu = MenuBuilder::new(app)
        .items(&[
            &toggle_mute,
            &toggle_deafen,
            &sep1,
            &disconnect,
            &sep2,
            &show_window,
            &quit,
        ])
        .build()?;

    let icon = Image::from_bytes(ICON_BYTES)?;

    let _tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("Fancy Mumble")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(handle_menu_event)
        .on_tray_icon_event(|tray, event| {
            // Left-click release or double-click: show and focus the main window.
            // Acting on MouseButtonState::Up avoids the Windows taskbar reclaiming
            // focus when the button is released.
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    crate::updater::show_main_window(tray.app_handle());
                }
                _ => {}
            }
        })
        .build(app)?;

    // Listen for connection events to enable/disable server-dependent items.
    let handle_conn = app.handle().clone();
    let _ = app.listen("server-connected", move |_event| {
        sync_tray_connection_state(&handle_conn);
    });
    let handle_disc = app.handle().clone();
    let _ = app.listen("server-disconnected", move |_event| {
        sync_tray_connection_state(&handle_disc);
    });

    // Listen for voice-state changes to sync the Mute/Deafen checkmarks.
    let handle = app.handle().clone();
    let _ = app.listen("voice-state-changed", move |_event| {
        sync_tray_checks(&handle);
    });

    // Listen for self-talking events to update the tray icon overlay.
    let handle2 = app.handle().clone();
    let _ = app.listen("user-talking", move |event| {
        // Payload is [session, talking] (a JSON tuple).
        // We only care about our own session.
        if let Ok(payload) = serde_json::from_str::<(u32, bool)>(event.payload()) {
            let state = handle2.state::<AppState>();
            let own = state.get_own_session();
            if own == Some(payload.0) {
                update_tray_icon(&handle2, payload.1);
            }
        }
    });

    info!("System tray icon created");
    Ok(())
}

/// Whether the desktop system tray icon is currently registered.
pub(crate) fn has_tray_icon(app: &AppHandle) -> bool {
    app.tray_by_id(TRAY_ID).is_some()
}

/// Update the tray icon to reflect the current talking state.
fn update_tray_icon(app: &AppHandle, talking: bool) {
    IS_TALKING.store(talking, Ordering::Relaxed);
    refresh_tray_icon(app);
}

/// Clear the tray talking indicator if currently active (used when tearing
/// down pipelines across server switches or disconnects where the aborted
/// task's `user-talking` event may no longer match the active session).
pub(crate) fn clear_tray_talking(app: &AppHandle) {
    if IS_TALKING.swap(false, Ordering::Relaxed) {
        refresh_tray_icon(app);
    }
}

/// Update localized tray menu labels and tooltip template.
pub(crate) fn update_tray_locale(_app: &AppHandle, labels: TrayLocaleLabels) {
    if let Some(item) = MUTE_ITEM.get() {
        let _ = item.set_text(&labels.mute);
    }
    if let Some(item) = DEAFEN_ITEM.get() {
        let _ = item.set_text(&labels.deafen);
    }
    if let Some(item) = DISCONNECT_ITEM.get() {
        let _ = item.set_text(&labels.disconnect);
    }
    if let Some(item) = SHOW_ITEM.get() {
        let _ = item.set_text(&labels.show_window);
    }
    if let Some(item) = QUIT_ITEM.get() {
        let _ = item.set_text(&labels.quit);
    }
    if let Ok(mut guard) = tray_titles().lock() {
        *guard = (labels.app_title, labels.unread_tooltip);
    }
    refresh_tray_tooltip(_app);
}

/// Update the tray unread count, tooltip, and unread indicator dot.
pub(crate) fn update_tray_unread(app: &AppHandle, count: u32) {
    let prev = UNREAD_COUNT.swap(count, Ordering::Relaxed);
    refresh_tray_tooltip(app);
    if (prev > 0) != (count > 0) {
        refresh_tray_icon(app);
    }
}

/// Update the tray tooltip with current voice mute/deafen/reconnect state.
pub(crate) fn update_tray_voice_status(
    app: &AppHandle,
    muted: bool,
    deafened: bool,
    reconnecting: bool,
) {
    let changed = IS_MUTED.swap(muted, Ordering::Relaxed) != muted
        || IS_DEAFENED.swap(deafened, Ordering::Relaxed) != deafened
        || IS_RECONNECTING.swap(reconnecting, Ordering::Relaxed) != reconnecting;
    if changed {
        refresh_tray_tooltip(app);
    }
}

fn refresh_tray_tooltip(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let count = UNREAD_COUNT.load(Ordering::Relaxed);
    let mut tooltip = if let Ok(guard) = tray_titles().lock() {
        if count > 0 {
            guard.1.replace("{{count}}", &count.to_string())
        } else {
            guard.0.clone()
        }
    } else if count > 0 {
        format!("Fancy Mumble ({count})")
    } else {
        "Fancy Mumble".to_string()
    };

    let status_suffix = if IS_RECONNECTING.load(Ordering::Relaxed) {
        Some("正在重连…")
    } else if IS_DEAFENED.load(Ordering::Relaxed) {
        Some("已拒听")
    } else if IS_MUTED.load(Ordering::Relaxed) {
        Some("已静音")
    } else {
        None
    };
    if let Some(suffix) = status_suffix {
        tooltip.push_str(" · ");
        tooltip.push_str(suffix);
    }
    let _ = tray.set_tooltip(Some(tooltip));
}

fn refresh_tray_icon(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let talking = IS_TALKING.load(Ordering::Relaxed);
    let has_unread = UNREAD_COUNT.load(Ordering::Relaxed) > 0;
    let icon_bytes = if talking || has_unread {
        render_tray_icon(talking, has_unread)
    } else {
        ICON_BYTES.to_vec()
    };

    match Image::from_bytes(&icon_bytes) {
        Ok(img) => {
            let _ = tray.set_icon(Some(img));
        }
        Err(e) => warn!("Failed to update tray icon: {e}"),
    }
}

/// Sync the Mute / Deafen check-menu items to the current `VoiceState`.
fn sync_tray_checks(app: &AppHandle) {
    let state = app.state::<AppState>();
    let vs = state.voice_state();
    let muted = matches!(vs, crate::state::VoiceState::Muted);
    let deafened = matches!(vs, crate::state::VoiceState::Inactive);

    if let Some(item) = MUTE_ITEM.get() {
        let _ = item.set_checked(muted);
    }
    if let Some(item) = DEAFEN_ITEM.get() {
        let _ = item.set_checked(deafened);
    }
}

/// Sync connection-dependent tray menu items & checkmark/talking state
/// against the currently active session in [`AppState`].
pub(crate) fn sync_tray_connection_state(app: &AppHandle) {
    let connected = app.state::<AppState>().is_active_connected();
    set_connection_items_enabled(connected);
    if connected {
        sync_tray_checks(app);
    } else {
        if let Some(item) = MUTE_ITEM.get() {
            let _ = item.set_checked(false);
        }
        if let Some(item) = DEAFEN_ITEM.get() {
            let _ = item.set_checked(false);
        }
        update_tray_icon(app, false);
    }
}

/// Enable or disable the Mute / Deafen / Disconnect items based on
/// whether we are connected to a server.
fn set_connection_items_enabled(enabled: bool) {
    if let Some(item) = MUTE_ITEM.get() {
        let _ = item.set_enabled(enabled);
    }
    if let Some(item) = DEAFEN_ITEM.get() {
        let _ = item.set_enabled(enabled);
    }
    if let Some(item) = DISCONNECT_ITEM.get() {
        let _ = item.set_enabled(enabled);
    }
}

// -- Menu event handler ---------------------------------------------------

fn handle_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    match event.id().as_ref() {
        ID_MUTE => {
            let handle = app.clone();
            drop(tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                if let Err(e) = state.toggle_mute().await {
                    warn!("Tray: toggle mute failed: {e}");
                }
                sync_tray_checks(&handle);
            }));
        }
        ID_DEAFEN => {
            let handle = app.clone();
            drop(tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                if let Err(e) = state.toggle_deafen().await {
                    warn!("Tray: toggle deafen failed: {e}");
                }
                sync_tray_checks(&handle);
            }));
        }
        ID_DISCONNECT => {
            let handle = app.clone();
            drop(tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                if let Err(e) = state.disconnect().await {
                    warn!("Tray: disconnect failed: {e}");
                }
            }));
        }
        ID_SHOW => {
            crate::updater::show_main_window(app);
        }
        ID_QUIT => {
            app.exit(0);
        }
        _ => {}
    }
}

// -- Tray icon rendering --------------------------------------------------

/// Render the app icon with optional talking (green bottom-right) and
/// unread (red top-right) dot overlays.
fn render_tray_icon(talking: bool, has_unread: bool) -> Vec<u8> {
    render_tray_icon_inner(talking, has_unread).unwrap_or_else(|| ICON_BYTES.to_vec())
}

fn draw_dot(
    buf: &mut [u8],
    width: usize,
    height: usize,
    cx: f64,
    cy: f64,
    radius: f64,
    rgb: [u8; 3],
) {
    for y in 0..height {
        for x in 0..width {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius {
                let i = (y * width + x) * 4;
                if i + 3 < buf.len() {
                    buf[i] = rgb[0];
                    buf[i + 1] = rgb[1];
                    buf[i + 2] = rgb[2];
                    buf[i + 3] = 255;
                }
            } else if dist <= radius + 1.5 {
                let i = (y * width + x) * 4;
                if i + 3 < buf.len() {
                    let alpha = ((radius + 1.5 - dist) / 1.5 * 255.0) as u8;
                    buf[i] = 255;
                    buf[i + 1] = 255;
                    buf[i + 2] = 255;
                    buf[i + 3] = alpha;
                }
            }
        }
    }
}

/// Inner implementation that can fail gracefully.
fn render_tray_icon_inner(talking: bool, has_unread: bool) -> Option<Vec<u8>> {
    // Decode the base icon.
    let decoder = png::Decoder::new(std::io::Cursor::new(ICON_BYTES));
    let mut reader = decoder.read_info().ok()?;
    let buf_size = reader.output_buffer_size()?;
    let mut buf = vec![0u8; buf_size];
    let info = reader.next_frame(&mut buf).ok()?;
    let width = info.width as usize;
    let height = info.height as usize;
    buf.truncate(info.buffer_size());

    let radius = (width.min(height) as f64) * 0.15;
    if talking {
        let cx = width as f64 - radius - 2.0;
        let cy = height as f64 - radius - 2.0;
        draw_dot(&mut buf, width, height, cx, cy, radius, [76, 175, 80]);
    }
    if has_unread {
        let cx = width as f64 - radius - 2.0;
        let cy = radius + 2.0;
        draw_dot(&mut buf, width, height, cx, cy, radius, [239, 68, 68]);
    }

    // Re-encode as PNG.
    let mut out = Vec::new();
    {
        let mut encoder =
            png::Encoder::new(std::io::Cursor::new(&mut out), width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&buf).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talking_icon_is_valid_png() {
        let data = render_tray_icon(true, false);
        // PNG magic bytes.
        assert_eq!(&data[..4], &[0x89, b'P', b'N', b'G']);
        assert!(data.len() > 100);
    }

    #[test]
    fn talking_icon_differs_from_base() {
        let talking = render_tray_icon(true, false);
        assert_ne!(talking.as_slice(), ICON_BYTES);
    }

    #[test]
    fn unread_icon_is_valid_png_and_differs_from_base() {
        let unread = render_tray_icon(false, true);
        assert_eq!(&unread[..4], &[0x89, b'P', b'N', b'G']);
        assert_ne!(unread.as_slice(), ICON_BYTES);
    }
}
