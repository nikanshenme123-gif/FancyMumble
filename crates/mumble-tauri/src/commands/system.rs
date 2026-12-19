//! Cross-cutting system commands: notifications, log level, badge count,
//! factory reset and clock format.

use crate::logging;
use crate::platform;
use crate::state::AppState;

/// Returns the OS-detected clock format for the "auto" time setting.
#[tauri::command]
pub(crate) fn get_system_clock_format() -> Option<&'static str> {
    platform::badge::system_clock_format()
}

/// Enable or disable native OS notifications.
#[tauri::command]
pub(crate) fn set_notifications_enabled(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    state.update_all_prefs(|p| p.notifications_enabled = enabled);
    Ok(())
}

/// Enable or disable dual-path sending for encrypted channels.
///
/// When disabled, the plain `TextMessage` body is replaced with a
/// placeholder so the server never sees the cleartext content.
#[tauri::command]
pub(crate) fn set_disable_dual_path(
    state: tauri::State<'_, AppState>,
    disabled: bool,
) -> Result<(), String> {
    state.update_all_prefs(|p| p.disable_dual_path = disabled);
    Ok(())
}

/// Change the log level filter at runtime.
///
/// Accepts a `tracing_subscriber::EnvFilter`-compatible string such as
/// `"debug"`, `"mumble_tauri=debug,mumble_protocol=debug,info"`, or
/// `"trace"`.  Returns the filter that was actually applied.
#[tauri::command]
pub(crate) fn set_log_level(filter: String) -> Result<String, String> {
    logging::set_log_level(&filter)
}

/// Enable or disable writing logs to a file in the OS log directory.
///
/// When enabling, this opens (creating if needed) the current day's log
/// file and, if auto-zip is on, compresses any day-old log files first.
#[tauri::command]
pub(crate) fn set_log_to_file(enabled: bool) -> Result<(), String> {
    logging::set_file_logging(enabled)
}

/// Enable or disable stdout (terminal) logging in release builds.
/// No effect in dev builds, where terminal logging is always on.
#[tauri::command]
pub(crate) fn set_terminal_logging(enabled: bool) -> Result<(), String> {
    logging::set_terminal_logging(enabled);
    Ok(())
}

/// Enable or disable automatic zstd-compression of log files older than
/// a day (applied whenever file logging is (re)enabled).
#[tauri::command]
pub(crate) fn set_auto_zip_logs(enabled: bool) -> Result<(), String> {
    logging::set_auto_zip(enabled);
    Ok(())
}

/// Return the directory where log files are stored, for "open folder".
///
/// Creates the directory if it does not exist yet (file logging may
/// never have been enabled), so the caller can always open it.
#[tauri::command]
pub(crate) fn get_log_directory() -> Result<String, String> {
    logging::ensure_log_dir().map(|p| p.to_string_lossy().into_owned())
}

/// Compress and export all saved logs into a single `.log.zst` file at
/// the user-chosen destination path.
#[tauri::command]
pub(crate) fn export_logs(dest_path: String) -> Result<(), String> {
    logging::export_logs(std::path::Path::new(&dest_path))
}

/// Reset all app data to factory defaults (preferences, saved servers, certs, identities).
#[tauri::command]
pub(crate) async fn reset_app_data(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    use tauri::Manager as _;

    const KNOWN_FILES: &[&str] = &[
        "preferences.json",
        "servers.json",
        "passwords.json",
        "shortcuts.json",
        "profile.json",
        "friends.json",
        "personalization.json",
        "translations.json",
        "dm-history.json",
        "dm-key.json",
        "pluginTrust.json",
        "hash_names.json",
    ];
    const KNOWN_DIRS: &[&str] = &["certs", "identities", "pchat"];

    let data_dir = crate::e2e_data_dir(&app)?;
    let mut dirs_to_clean = vec![data_dir.clone()];
    if let Ok(config_dir) = app.path().app_config_dir() {
        if config_dir != data_dir {
            dirs_to_clean.push(config_dir);
        }
    }

    for dir in &dirs_to_clean {
        for name in KNOWN_FILES {
            let path = dir.join(name);
            if path.exists() {
                std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
        }
    }
    for name in KNOWN_DIRS {
        let path = data_dir.join(name);
        if path.exists() {
            std::fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
        }
    }

    // Reset in-memory backend settings & logging to factory defaults so the
    // running process reflects the reset immediately without needing a restart.
    let defaults = crate::state::AudioSettings::default();
    let (needs_outbound, needs_inbound, _) = state
        .set_audio_settings(defaults)
        .unwrap_or((false, false, false));
    if needs_outbound {
        let _ = state.restart_outbound();
    }
    if needs_inbound {
        let _ = state.restart_inbound();
    }
    state.update_all_prefs(|p| {
        p.notifications_enabled = true;
        p.disable_dual_path = true;
    });
    let _ = logging::set_log_level("info");
    let _ = logging::set_file_logging(false);
    logging::set_terminal_logging(false);
    logging::set_auto_zip(false);

    Ok(())
}

/// Set the taskbar badge count and update the desktop system tray unread state.
///
/// On Windows this renders a small red overlay icon with the count (the native
/// `set_badge_count` API is not supported). On Linux/macOS it delegates to
/// the native badge-count API. On Android/iOS this is a no-op.
#[tauri::command]
pub(crate) fn update_badge_count(
    app: tauri::AppHandle,
    window: tauri::Window,
    count: Option<u32>,
) -> Result<(), String> {
    #[cfg(not(target_os = "android"))]
    platform::desktop::tray::update_tray_unread(&app, count.unwrap_or(0));
    #[cfg(target_os = "android")]
    let _ = app;
    platform::badge::set_badge(&window, count)
}

#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) fn set_tray_locale(
    app: tauri::AppHandle,
    labels: platform::desktop::tray::TrayLocaleLabels,
) {
    platform::desktop::tray::update_tray_locale(&app, labels);
}

#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) fn set_tray_locale(_app: tauri::AppHandle, _labels: serde_json::Value) {}

#[cfg(not(target_os = "android"))]
#[tauri::command]
pub(crate) fn set_tray_voice_status(
    app: tauri::AppHandle,
    muted: bool,
    deafened: bool,
    reconnecting: bool,
) {
    platform::desktop::tray::update_tray_voice_status(&app, muted, deafened, reconnecting);
}

#[cfg(target_os = "android")]
#[tauri::command]
pub(crate) fn set_tray_voice_status(
    _app: tauri::AppHandle,
    _muted: bool,
    _deafened: bool,
    _reconnecting: bool,
) {
}
