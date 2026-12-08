//! In-game voice overlay window: transparent, always-on-top HUD that defaults
//! to the left-middle area of the screen, auto-shows when the main client goes
//! to tray/background, and switches between horizontal (top/bottom) and vertical
//! (left/right) layouts based on where the user drags it.

use crate::state::AppState;

/// Stable window label used for the single desktop voice-overlay window.
#[cfg(not(target_os = "android"))]
pub(crate) const VOICE_OVERLAY_LABEL: &str = "voice-overlay";

#[cfg(not(target_os = "android"))]
const OVERLAY_V_WIDTH: f64 = 288.0;
#[cfg(not(target_os = "android"))]
const OVERLAY_V_HEIGHT: f64 = 340.0;
#[cfg(not(target_os = "android"))]
const OVERLAY_H_WIDTH: f64 = 760.0;
#[cfg(not(target_os = "android"))]
const OVERLAY_H_HEIGHT: f64 = 96.0;
#[cfg(not(target_os = "android"))]
const OVERLAY_MARGIN: f64 = 16.0;
#[cfg(not(target_os = "android"))]
const EDGE_ZONE_RATIO: f64 = 0.18;

fn default_locked() -> bool {
    true
}

fn default_layout() -> String {
    "vertical".to_string()
}

fn default_dock_edge() -> String {
    "left".to_string()
}

/// Single participant row rendered inside the voice overlay window.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct VoiceOverlayMember {
    /// Mumble session ID for the member.
    pub session: u32,
    /// Display name shown on the overlay pill.
    pub name: String,
    /// True while this member is actively transmitting voice.
    pub talking: bool,
    /// True if the member's microphone is muted locally or by server.
    pub muted: bool,
    /// True if the member is deafened.
    pub deafened: bool,
    /// True when this row represents the local user.
    pub is_self: bool,
}

/// Snapshot pushed from the main window to the voice overlay window.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct VoiceOverlayPayload {
    /// Current channel name shown as an optional subtle header.
    pub channel_name: String,
    /// Channel members to render in the overlay.
    pub members: Vec<VoiceOverlayMember>,
    /// When true, only active speakers (and self when muted) are shown.
    pub only_speaking: bool,
    /// Background pill opacity (0.3 - 0.95).
    pub opacity: f32,
    /// Alignment preset: `left-center`, `top-left`, `top-right`, `bottom-left`, `bottom-right`.
    pub position: String,
    /// When true, pointer clicks pass straight through the overlay window.
    #[serde(default = "default_locked")]
    pub locked: bool,
    /// Active layout orientation: `vertical` or `horizontal`.
    #[serde(default = "default_layout")]
    pub layout: String,
    /// Closest screen edge: `left`, `right`, `top`, or `bottom`.
    #[serde(default = "default_dock_edge")]
    pub dock_edge: String,
}

/// Notify the main window when its foreground visibility changes so the voice
/// overlay can automatically show or hide.
#[cfg(not(target_os = "android"))]
pub(crate) fn emit_main_foreground(app: &tauri::AppHandle, foreground: bool) {
    use tauri::{Emitter as _, Manager as _};

    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.emit(
            "main-window-foreground-changed",
            serde_json::json!({ "foreground": foreground }),
        );
    }
}

/// Choose `(width, height)` based on layout orientation.
#[cfg(not(target_os = "android"))]
fn window_dims(layout: Option<&str>) -> (f64, f64) {
    if layout == Some("horizontal") {
        (OVERLAY_H_WIDTH, OVERLAY_H_HEIGHT)
    } else {
        (OVERLAY_V_WIDTH, OVERLAY_V_HEIGHT)
    }
}

/// Compute the logical `(x, y)` coordinates on the primary monitor for a preset.
#[cfg(not(target_os = "android"))]
fn compute_corner_position(app: &tauri::AppHandle, position: &str, w: f64, h: f64) -> (f64, f64) {
    let Some(mon) = app.primary_monitor().ok().flatten() else {
        return (8.0, 455.0);
    };
    let scale = mon.scale_factor().max(0.5);
    let mw = f64::from(mon.size().width) / scale;
    let mh = f64::from(mon.size().height) / scale;
    let ox = f64::from(mon.position().x) / scale;
    let oy = f64::from(mon.position().y) / scale;

    match position {
        "top-left" => (ox + OVERLAY_MARGIN, oy + OVERLAY_MARGIN),
        "top-right" => (
            ox + (mw - w - OVERLAY_MARGIN).max(OVERLAY_MARGIN),
            oy + OVERLAY_MARGIN,
        ),
        "bottom-left" => (
            ox + OVERLAY_MARGIN,
            oy + (mh - h - OVERLAY_MARGIN).max(OVERLAY_MARGIN),
        ),
        "bottom-right" => (
            ox + (mw - w - OVERLAY_MARGIN).max(OVERLAY_MARGIN),
            oy + (mh - h - OVERLAY_MARGIN).max(OVERLAY_MARGIN),
        ),
        _ => {
            // Left-middle proportional target:
            // (80, 605) @ 1920x1080, (107, 807) @ 2560x1440, (160, 1210) @ 3840x2160.
            let target_cx = ox + mw * (80.0 / 1920.0);
            let target_cy = oy + mh * (605.0 / 1080.0);
            let x = (target_cx - 74.0).max(ox + 8.0);
            let y = (target_cy - h * 0.5).clamp(oy + 8.0, oy + (mh - h - 8.0).max(8.0));
            (x, y)
        }
    }
}

/// Read the overlay window's current logical `(x, y)` coordinates.
#[cfg(not(target_os = "android"))]
fn read_logical_position(win: &tauri::WebviewWindow) -> Option<(f64, f64)> {
    let pos = win.outer_position().ok()?;
    let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
    Some((f64::from(pos.x) / scale, f64::from(pos.y) / scale))
}

/// Determine orientation (`vertical`/`horizontal`), nearest edge, and clamped
/// logical frame `(x, y, w, h)` after a user drags the overlay window.
#[cfg(not(target_os = "android"))]
fn detect_edge_and_layout(
    app: &tauri::AppHandle,
    win: &tauri::WebviewWindow,
) -> Option<(String, String, f64, f64, f64, f64)> {
    let pos = win.outer_position().ok()?;
    let size = win.outer_size().ok()?;
    let scale = win.scale_factor().unwrap_or(1.0).max(0.5);

    let cur_x = f64::from(pos.x) / scale;
    let cur_y = f64::from(pos.y) / scale;
    let cur_w = f64::from(size.width) / scale;
    let cur_h = f64::from(size.height) / scale;
    let cx = cur_x + cur_w * 0.5;
    let cy = cur_y + cur_h * 0.5;

    let mon = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let mon_scale = mon.scale_factor().max(0.5);
    let ox = f64::from(mon.position().x) / mon_scale;
    let oy = f64::from(mon.position().y) / mon_scale;
    let mw = (f64::from(mon.size().width) / mon_scale).max(320.0);
    let mh = (f64::from(mon.size().height) / mon_scale).max(240.0);

    let d_top = ((cy - oy) / mh).clamp(0.0, 1.0);
    let d_bottom = ((oy + mh - cy) / mh).clamp(0.0, 1.0);
    let d_left = ((cx - ox) / mw).clamp(0.0, 1.0);
    let d_right = ((ox + mw - cx) / mw).clamp(0.0, 1.0);

    let (layout, dock_edge, new_w, new_h) =
        if d_top < EDGE_ZONE_RATIO && d_top <= d_bottom && d_top < d_left && d_top < d_right {
            ("horizontal", "top", OVERLAY_H_WIDTH, OVERLAY_H_HEIGHT)
        } else if d_bottom < EDGE_ZONE_RATIO
            && d_bottom < d_top
            && d_bottom < d_left
            && d_bottom < d_right
        {
            ("horizontal", "bottom", OVERLAY_H_WIDTH, OVERLAY_H_HEIGHT)
        } else if d_right < d_left {
            ("vertical", "right", OVERLAY_V_WIDTH, OVERLAY_V_HEIGHT)
        } else {
            ("vertical", "left", OVERLAY_V_WIDTH, OVERLAY_V_HEIGHT)
        };

    let min_x = ox + 8.0;
    let max_x = (ox + mw - new_w - 8.0).max(min_x);
    let min_y = oy + 8.0;
    let max_y = (oy + mh - new_h - 8.0).max(min_y);
    let new_x = (cx - new_w * 0.5).clamp(min_x, max_x);
    let new_y = (cy - new_h * 0.5).clamp(min_y, max_y);

    Some((layout.to_string(), dock_edge.to_string(), new_x, new_y, new_w, new_h))
}

/// Open (or reposition/resize) the transparent voice overlay window.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn open_voice_overlay(
    app: tauri::AppHandle,
    position: Option<String>,
    custom_x: Option<f64>,
    custom_y: Option<f64>,
    locked: Option<bool>,
    layout: Option<String>,
    visible: Option<bool>,
) -> Result<(), String> {
    use tauri::Manager;

    let (w, h) = window_dims(layout.as_deref());
    let pos_key = position.as_deref().unwrap_or("left-center");
    let (x, y) = match (custom_x, custom_y) {
        (Some(cx), Some(cy)) => (cx, cy),
        _ => compute_corner_position(&app, pos_key, w, h),
    };
    let is_locked = locked.unwrap_or(true);
    let should_show = visible.unwrap_or(true);

    if let Some(existing) = app.get_webview_window(VOICE_OVERLAY_LABEL) {
        let _ = existing.set_size(tauri::LogicalSize::new(w, h));
        let _ = existing.set_position(tauri::LogicalPosition::new(x, y));
        if should_show {
            let _ = existing.show();
        } else {
            let _ = existing.hide();
        }
        let _ = existing.set_ignore_cursor_events(is_locked);
        return Ok(());
    }

    let window = tauri::WebviewWindowBuilder::new(
        &app,
        VOICE_OVERLAY_LABEL,
        tauri::WebviewUrl::App(std::path::PathBuf::from("index.html?voice-overlay=1")),
    )
    .title("")
    .decorations(false)
    .shadow(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .visible(should_show)
    .inner_size(w, h)
    .position(x, y)
    .build()
    .map_err(|e: tauri::Error| e.to_string())?;

    if let Err(e) = window.set_ignore_cursor_events(is_locked) {
        tracing::warn!("voice-overlay: set_ignore_cursor_events failed: {e}");
    }

    Ok(())
}

/// Android stub: voice overlay is a desktop-only feature.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) async fn open_voice_overlay(
    _app: tauri::AppHandle,
    _position: Option<String>,
    _custom_x: Option<f64>,
    _custom_y: Option<f64>,
    _locked: Option<bool>,
    _layout: Option<String>,
    _visible: Option<bool>,
) -> Result<(), String> {
    Ok(())
}

/// Close the desktop voice overlay window if it is currently open.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn close_voice_overlay(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;

    if let Some(existing) = app.get_webview_window(VOICE_OVERLAY_LABEL) {
        existing.close().map_err(|e: tauri::Error| e.to_string())?;
    }
    Ok(())
}

/// Android stub: voice overlay is a desktop-only feature.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) async fn close_voice_overlay(_app: tauri::AppHandle) -> Result<(), String> {
    Ok(())
}

/// Show or hide the existing voice overlay window without destroying it.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn set_voice_overlay_visible(
    app: tauri::AppHandle,
    visible: bool,
    locked: Option<bool>,
) -> Result<(), String> {
    use tauri::Manager;

    let Some(win) = app.get_webview_window(VOICE_OVERLAY_LABEL) else {
        return Ok(());
    };
    if visible {
        win.show().map_err(|e: tauri::Error| e.to_string())?;
        let _ = win.set_ignore_cursor_events(locked.unwrap_or(true));
    } else {
        win.hide().map_err(|e: tauri::Error| e.to_string())?;
    }
    Ok(())
}

/// Android stub: voice overlay is a desktop-only feature.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) async fn set_voice_overlay_visible(
    _app: tauri::AppHandle,
    _visible: bool,
    _locked: Option<bool>,
) -> Result<(), String> {
    Ok(())
}

/// Return true when the main desktop window is visible, unminimized, and focused.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) fn is_main_window_foreground(app: tauri::AppHandle) -> bool {
    use tauri::Manager;

    let Some(win) = app.get_webview_window("main") else {
        return false;
    };
    win.is_visible().unwrap_or(false)
        && !win.is_minimized().unwrap_or(false)
        && win.is_focused().unwrap_or(false)
}

/// Android stub: main window foreground check is desktop-only.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) fn is_main_window_foreground(_app: tauri::AppHandle) -> bool {
    true
}

/// Store the latest voice overlay snapshot and push it to the overlay window.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn update_voice_overlay(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    payload: VoiceOverlayPayload,
) -> Result<(), String> {
    use tauri::{Emitter, Manager};

    if let Ok(mut slot) = state.voice_overlay_state.lock() {
        *slot = Some(payload.clone());
    }
    if let Some(win) = app.get_webview_window(VOICE_OVERLAY_LABEL) {
        let _ = win.emit("voice-overlay-update", &payload);
    }
    Ok(())
}

/// Android stub: voice overlay is a desktop-only feature.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) async fn update_voice_overlay(
    _app: tauri::AppHandle,
    _state: tauri::State<'_, AppState>,
    _payload: VoiceOverlayPayload,
) -> Result<(), String> {
    Ok(())
}

/// Toggle whether the voice overlay ignores cursor events (locked) or is draggable (unlocked).
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn set_voice_overlay_locked(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    locked: bool,
) -> Result<Option<(f64, f64)>, String> {
    use tauri::{Emitter, Manager};

    let updated = if let Ok(mut slot) = state.voice_overlay_state.lock() {
        if let Some(ref mut payload) = *slot {
            payload.locked = locked;
            Some(payload.clone())
        } else {
            None
        }
    } else {
        None
    };

    let mut coords = None;
    if let Some(win) = app.get_webview_window(VOICE_OVERLAY_LABEL) {
        if let Err(e) = win.set_ignore_cursor_events(locked) {
            tracing::warn!("voice-overlay: set_ignore_cursor_events({locked}) failed: {e}");
        }
        if let Some(ref payload) = updated {
            let _ = win.emit("voice-overlay-update", payload);
        }
        coords = read_logical_position(&win);
    }

    if let Some(main_win) = app.get_webview_window("main") {
        let (x, y) = match coords {
            Some((lx, ly)) => (Some(lx), Some(ly)),
            None => (None, None),
        };
        let _ = main_win.emit(
            "voice-overlay-lock-changed",
            serde_json::json!({ "locked": locked, "x": x, "y": y }),
        );
    }

    Ok(coords)
}

/// Android stub: voice overlay is a desktop-only feature.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) async fn set_voice_overlay_locked(
    _app: tauri::AppHandle,
    _state: tauri::State<'_, AppState>,
    _locked: bool,
) -> Result<Option<(f64, f64)>, String> {
    Ok(None)
}

/// Capture the overlay window's current position after dragging, automatically
/// switch between horizontal/vertical layout near screen edges, and notify the main window.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn save_voice_overlay_position(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<(f64, f64)>, String> {
    use tauri::{Emitter, Manager};

    let Some(win) = app.get_webview_window(VOICE_OVERLAY_LABEL) else {
        return Ok(None);
    };

    if let Some((layout, dock_edge, x, y, w, h)) = detect_edge_and_layout(&app, &win) {
        let _ = win.set_size(tauri::LogicalSize::new(w, h));
        let _ = win.set_position(tauri::LogicalPosition::new(x, y));

        let updated = if let Ok(mut slot) = state.voice_overlay_state.lock() {
            if let Some(ref mut payload) = *slot {
                payload.layout = layout.clone();
                payload.dock_edge = dock_edge.clone();
                Some(payload.clone())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(ref payload) = updated {
            let _ = win.emit("voice-overlay-update", payload);
        }
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.emit(
                "voice-overlay-moved",
                serde_json::json!({ "x": x, "y": y, "layout": layout, "dock_edge": dock_edge }),
            );
        }
        return Ok(Some((x, y)));
    }

    let coords = read_logical_position(&win);
    if let (Some((x, y)), Some(main_win)) = (coords, app.get_webview_window("main")) {
        let _ = main_win.emit(
            "voice-overlay-moved",
            serde_json::json!({ "x": x, "y": y }),
        );
    }
    Ok(coords)
}

/// Android stub: voice overlay is a desktop-only feature.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) async fn save_voice_overlay_position(
    _app: tauri::AppHandle,
    _state: tauri::State<'_, AppState>,
) -> Result<Option<(f64, f64)>, String> {
    Ok(None)
}

/// Return the latest cached voice overlay payload for initial hydration.
#[tauri::command]
pub(crate) fn get_voice_overlay_state(
    state: tauri::State<'_, AppState>,
) -> Option<VoiceOverlayPayload> {
    state
        .voice_overlay_state
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
}

/// Return whether the voice overlay window is currently open.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) fn is_voice_overlay_open(app: tauri::AppHandle) -> bool {
    use tauri::Manager;
    app.get_webview_window(VOICE_OVERLAY_LABEL).is_some()
}

/// Android stub: voice overlay is a desktop-only feature.
#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) fn is_voice_overlay_open(_app: tauri::AppHandle) -> bool {
    false
}
