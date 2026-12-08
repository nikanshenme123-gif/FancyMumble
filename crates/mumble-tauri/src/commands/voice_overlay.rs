//! In-game voice overlay window: transparent, click-through, always-on-top
//! HUD pinned to a corner of the primary monitor so players can see who is
//! speaking without alt-tabbing out of a game.

use crate::state::AppState;

/// Stable window label used for the single desktop voice-overlay window.
#[cfg(not(target_os = "android"))]
pub(crate) const VOICE_OVERLAY_LABEL: &str = "voice-overlay";

#[cfg(not(target_os = "android"))]
const OVERLAY_WIDTH: f64 = 260.0;
#[cfg(not(target_os = "android"))]
const OVERLAY_HEIGHT: f64 = 360.0;
#[cfg(not(target_os = "android"))]
const OVERLAY_MARGIN: f64 = 16.0;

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
    /// Corner alignment: `top-left`, `top-right`, `bottom-left`, `bottom-right`.
    pub position: String,
}

/// Compute the logical `(x, y)` corner coordinates on the primary monitor.
#[cfg(not(target_os = "android"))]
fn compute_corner_position(app: &tauri::AppHandle, position: &str) -> (f64, f64) {
    let Some(mon) = app.primary_monitor().ok().flatten() else {
        return (OVERLAY_MARGIN, OVERLAY_MARGIN);
    };
    let scale = mon.scale_factor().max(0.5);
    let mw = f64::from(mon.size().width) / scale;
    let mh = f64::from(mon.size().height) / scale;
    let ox = f64::from(mon.position().x) / scale;
    let oy = f64::from(mon.position().y) / scale;

    match position {
        "top-right" => (ox + (mw - OVERLAY_WIDTH - OVERLAY_MARGIN).max(OVERLAY_MARGIN), oy + OVERLAY_MARGIN),
        "bottom-left" => (ox + OVERLAY_MARGIN, oy + (mh - OVERLAY_HEIGHT - OVERLAY_MARGIN).max(OVERLAY_MARGIN)),
        "bottom-right" => (
            ox + (mw - OVERLAY_WIDTH - OVERLAY_MARGIN).max(OVERLAY_MARGIN),
            oy + (mh - OVERLAY_HEIGHT - OVERLAY_MARGIN).max(OVERLAY_MARGIN),
        ),
        _ => (ox + OVERLAY_MARGIN, oy + OVERLAY_MARGIN),
    }
}

/// Open (or reposition) the transparent, click-through voice overlay window.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) async fn open_voice_overlay(
    app: tauri::AppHandle,
    position: Option<String>,
) -> Result<(), String> {
    use tauri::Manager;

    let pos_key = position.as_deref().unwrap_or("top-left");
    let (x, y) = compute_corner_position(&app, pos_key);

    if let Some(existing) = app.get_webview_window(VOICE_OVERLAY_LABEL) {
        let _ = existing.set_position(tauri::LogicalPosition::new(x, y));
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
    .inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
    .position(x, y)
    .build()
    .map_err(|e: tauri::Error| e.to_string())?;

    if let Err(e) = window.set_ignore_cursor_events(true) {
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
