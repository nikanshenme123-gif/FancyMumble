//! Per-window constraints exposed to the frontend.
//!
//! These commands wrap the platform-specific helpers in
//! [`crate::platform::window`].  They operate on the calling window
//! (resolved automatically by Tauri via the `window` parameter), so
//! every webview window gets its own independent constraints.

use crate::platform::window::{WindowExt, WindowExtError};

/// Constrain (or release) the calling window's content aspect ratio.
///
/// Pass `Some(width / height)` to lock the ratio - native resize
/// gestures will be clamped without flicker.  Pass `None` (or omit
/// the field) to remove the constraint.
///
/// Returns:
/// - `Ok(true)`  - native constraint installed.
/// - `Ok(false)` - this platform has no native implementation; the
///   frontend should fall back to a JS resize handler.
/// - `Err(...)`  - the call reached the native layer but failed.
#[tauri::command]
pub(crate) fn set_window_aspect_ratio(
    window: tauri::WebviewWindow,
    ratio: Option<f64>,
) -> Result<bool, String> {
    match window.set_aspect_ratio(ratio) {
        Ok(()) => Ok(true),
        Err(WindowExtError::Unsupported) => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// Execute the user-selected main window close action (`"tray"` or `"quit"`).
///
/// Invoked when clicking the top-right titlebar close button (`X`) after
/// resolving the `closeAction` preference.  System/keyboard close requests
/// (`Alt+F4`, taskbar close) bypass this command and exit directly.
#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) fn execute_close_action(app: tauri::AppHandle, action: String) -> Result<(), String> {
    use tauri::Manager as _;

    match action.as_str() {
        "tray" => {
            if let Some(win) = app.get_webview_window("main") {
                win.hide().map_err(|e| e.to_string())?;
                crate::set_main_webview_memory_target(&app, true);
                if let Some(state) = app.try_state::<crate::state::AppState>() {
                    state.update_all_prefs(|p| p.app_focused = false);
                }
            }
            Ok(())
        }
        "quit" => {
            app.exit(0);
            Ok(())
        }
        other => Err(format!("Unsupported close action: {other}")),
    }
}

#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) fn execute_close_action(_app: tauri::AppHandle, _action: String) -> Result<(), String> {
    Ok(())
}
