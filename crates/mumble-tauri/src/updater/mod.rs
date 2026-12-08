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

/// Install the shared [`UpdaterState`], immediately show the compact Discord-style
/// splash window while checking, and spawn the background check task.
pub(crate) fn init(app: &tauri::AppHandle) {
    let _ = app.manage(UpdaterState::default());
    load_persisted_prefs(app);
    let auto = app
        .try_state::<UpdaterState>()
        .map(|s| s.auto_install())
        .unwrap_or(false);
    if let Err(e) = window::open_updater_window(app, auto, true) {
        tracing::warn!("Failed to open updater window: {e}");
        show_main_window(app);
        return;
    }
    spawn_startup_check(app.clone());
}

/// Read `preferences.json` (written by `@tauri-apps/plugin-store`) and
/// hydrate the [`UpdaterState`] before the startup check runs. This
/// avoids a race where the JS in the main webview hasn't yet pushed
/// the user's preferences via the `updater_set_*` commands by the time
/// `spawn_startup_check` decides whether to auto-install.
fn load_persisted_prefs(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<UpdaterState>() else {
        return;
    };
    let candidate_dirs = [
        app.path().app_data_dir().ok(),
        app.path().app_config_dir().ok(),
    ];
    let Some(path) = candidate_dirs
        .into_iter()
        .flatten()
        .map(|dir| dir.join("preferences.json"))
        .find(|p| p.exists())
    else {
        tracing::debug!("Updater: no persisted preferences found in app data/config dir");
        return;
    };
    let Ok(bytes) = std::fs::read(&path) else {
        tracing::debug!("Updater: failed to read preferences at {}", path.display());
        return;
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        tracing::warn!("Updater: preferences.json is not valid JSON");
        return;
    };
    let prefs = json.get("preferences").unwrap_or(&json);
    if let Some(b) = prefs.get("autoUpdateOnStartup").and_then(serde_json::Value::as_bool) {
        state.set_auto_install(b);
        tracing::info!("Updater: auto-install on startup = {b}");
    }
    if let Some(v) = prefs.get("skippedUpdateVersion").and_then(|v| v.as_str()) {
        state.set_skipped_version(Some(v.to_string()));
    }
}

/// Run the background startup update check while the compact splash is shown.
///
/// * If an update is available and the splash is still open: expand the window
///   to full updater card size and push the update metadata into the UI.
/// * If no update is available: reveal the main window and close the splash.
/// * If checking fails or times out: keep the splash open and push the error
///   into the UI so the user can retry or explicitly skip.
pub(super) fn spawn_startup_check(app: tauri::AppHandle) {
    if let Some(state) = app.try_state::<UpdaterState>() {
        if !state.begin_check() {
            return;
        }
        state.set_check_error(None);
    }
    drop(tauri::async_runtime::spawn(async move {
        let result = commands::run_check_with_timeout(&app, STARTUP_CHECK_TIMEOUT).await;
        if let Some(state) = app.try_state::<UpdaterState>() {
            state.finish_check();
            if state.is_dismissed() {
                return;
            }
        }
        if app.get_webview_window(UPDATER_WINDOW_LABEL).is_none() {
            return;
        }
        match result {
            Ok(true) => {
                window::expand_updater_window(&app);
                if let Some(info) = app
                    .try_state::<UpdaterState>()
                    .and_then(|s| s.snapshot())
                {
                    commands::emit_check_result(&app, &info);
                }
            }
            Ok(false) => {
                tracing::debug!("Updater: no update available");
                show_main_window(&app);
                window::close_updater_window(&app);
            }
            Err(err) => {
                tracing::info!("Updater: startup check failed: {}", err.message);
                if let Some(state) = app.try_state::<UpdaterState>() {
                    state.set_check_error(Some(err.clone()));
                }
                commands::emit_check_error(&app, &err);
            }
        }
    }));
}
