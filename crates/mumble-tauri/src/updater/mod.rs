//! Self-contained Tauri auto-updater integration.
//!
//! Everything related to checking for, downloading and installing
//! application updates lives in this module. The rest of the app only
//! interacts with it through:
//!
//! * [`register_plugins`] - call once when building the [`tauri::Builder`].
//! * [`commands`] - re-exported `#[tauri::command]` handlers to register.
//! * [`spawn_startup_check`] - kicks off a background update check on launch
//!   and opens the branded bootstrapper window when an update is available.
//!
//! The branded bootstrapper UI lives in `ui/src/updater/` and is loaded
//! into a dedicated [`tauri::WebviewWindow`] with the label
//! [`UPDATER_WINDOW_LABEL`].

#![cfg(not(target_os = "android"))]

pub(crate) mod commands;
mod manager;
mod window;

pub(crate) use manager::UpdaterState;
pub(crate) use window::{
    is_main_window_revealed, show_main_window, MAIN_WINDOW_LABEL, UPDATER_WINDOW_LABEL,
};

use tauri::{Manager, Wry};

/// Register the `updater` and `process` Tauri plugins on the builder.
///
/// `process` is needed so the bootstrapper UI can call `relaunch()`
/// after a successful update on macOS / Linux (Windows relaunches
/// automatically as part of the installer flow).
pub(crate) fn register_plugins(builder: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
}

/// Maximum wait for the startup update splash check before reporting a timeout.
const STARTUP_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Install the shared [`UpdaterState`], mark the already-visible main window
/// as revealed, and spawn a silent background update check without opening a
/// second `WebView2` splash window on launch.
pub(crate) fn init(app: &tauri::AppHandle, prefs: Option<&serde_json::Value>) {
    let _ = app.manage(UpdaterState::default());
    hydrate_updater_prefs(app, prefs);
    window::mark_main_window_revealed(app);
    spawn_startup_check(app.clone());
}

/// Apply persisted updater preferences already parsed by `lib.rs` so
/// `preferences.json` is only read once at startup.
fn hydrate_updater_prefs(app: &tauri::AppHandle, prefs: Option<&serde_json::Value>) {
    let (Some(state), Some(prefs)) = (app.try_state::<UpdaterState>(), prefs) else {
        return;
    };
    if let Some(b) = prefs
        .get("autoUpdateOnStartup")
        .and_then(serde_json::Value::as_bool)
    {
        state.set_auto_install(b);
        tracing::info!("Updater: auto-install on startup = {b}");
    }
    if let Some(v) = prefs.get("skippedUpdateVersion").and_then(|v| v.as_str()) {
        state.set_skipped_version(Some(v.to_string()));
    }
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let cleaned = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim());
    let base = cleaned.split(['-', '+']).next()?;
    let mut parts = base.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn is_force_update_required(current: &str, remote: &str) -> bool {
    let (Some(cur), Some(rem)) = (parse_semver(current), parse_semver(remote)) else {
        return false;
    };
    if rem.0 != cur.0 {
        return rem.0 > cur.0;
    }
    if rem.1 != cur.1 {
        return rem.1 > cur.1;
    }
    rem.2.saturating_sub(cur.2) >= 2
}

/// Run the background startup update check silently while the main window is
/// already open. Always emits `updater://check-result` so the titlebar badge
/// updates, and opens the updater window automatically when auto-install or
/// forced update is required.
pub(super) fn spawn_startup_check(app: tauri::AppHandle) {
    if let Some(state) = app.try_state::<UpdaterState>() {
        if !state.begin_check() {
            return;
        }
        state.set_check_error(None);
    }
    drop(tauri::async_runtime::spawn(async move {
        let result = commands::run_check_with_timeout(&app, STARTUP_CHECK_TIMEOUT).await;
        let (dismissed, auto_install) = match app.try_state::<UpdaterState>() {
            Some(state) => {
                state.finish_check();
                (state.is_dismissed(), state.auto_install())
            }
            None => (false, false),
        };
        let info = match result {
            Ok(true) => app.try_state::<UpdaterState>().and_then(|s| s.snapshot()),
            Ok(false) => {
                tracing::debug!("Updater: no update available");
                if app.get_webview_window(UPDATER_WINDOW_LABEL).is_some() {
                    window::close_updater_window(&app);
                }
                None
            }
            Err(err) => {
                tracing::info!("Updater: startup check failed: {}", err.message);
                if let Some(state) = app.try_state::<UpdaterState>() {
                    state.set_check_error(Some(err.clone()));
                }
                if app.get_webview_window(UPDATER_WINDOW_LABEL).is_some() {
                    commands::emit_check_error(&app, &err);
                }
                None
            }
        };
        let Some(info) = info else {
            return;
        };
        commands::emit_check_result(&app, &info);
        let forced = is_force_update_required(&info.current_version, &info.version);
        if (!dismissed && auto_install) || forced {
            if let Err(e) = window::open_updater_window(&app, auto_install, false) {
                tracing::warn!("Failed to open updater window: {e}");
            } else {
                window::expand_updater_window(&app);
            }
        }
    }));
}
