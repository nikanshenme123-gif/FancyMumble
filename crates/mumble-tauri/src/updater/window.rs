//! Spawns the branded "bootstrapper" updater window.
//!
//! The window loads the same `index.html` as the main app, but with the
//! query string `?updater=1` so the React entry point routes to
//! `ui/src/updater/UpdaterWindow.tsx` instead of the regular app.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Emitter as _, Manager, WebviewUrl, WebviewWindowBuilder};

pub(crate) const UPDATER_WINDOW_LABEL: &str = "updater";
pub(crate) const MAIN_WINDOW_LABEL: &str = "main";

const SPLASH_WINDOW_WIDTH: f64 = 320.0;
const SPLASH_WINDOW_HEIGHT: f64 = 300.0;
const UPDATER_WINDOW_WIDTH: f64 = 460.0;
const UPDATER_WINDOW_HEIGHT: f64 = 500.0;

static MAIN_WINDOW_REVEALED: AtomicBool = AtomicBool::new(false);

/// Whether the main desktop window has been revealed after startup update
/// handling completed or was dismissed.
pub(crate) fn is_main_window_revealed() -> bool {
    MAIN_WINDOW_REVEALED.load(Ordering::SeqCst)
}

/// Mark the main window as revealed (used when it starts visible on launch)
/// so `is_main_window_revealed()` immediately returns `true` for auto-connect.
pub(crate) fn mark_main_window_revealed(app: &tauri::AppHandle) {
    let first_reveal = !MAIN_WINDOW_REVEALED.swap(true, Ordering::SeqCst);
    if first_reveal {
        let _ = app.emit("main-window-revealed", ());
    }
}

/// Reveal the main app window, focusing it if necessary.
pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        tracing::warn!("show_main_window: main window not found");
        return;
    };
    crate::leave_low_memory_mode(app);
    if let Err(e) = win.show() {
        tracing::warn!("show_main_window: failed to show: {e}");
    }
    mark_main_window_revealed(app);
    if win.is_minimized().unwrap_or(false) {
        let _ = win.unminimize();
    }
    let _ = win.set_focus();
}

/// Open the updater window, focusing an existing one if already present.
///
/// When `checking` is true, opens in compact Discord-style splash dimensions
/// with `&checking=1` so the bootstrapper immediately displays the checking UI.
/// When `auto_install` is true the window URL gets a `&auto=1` flag so
/// the React bootstrapper starts the download/install immediately once ready.
pub(crate) fn open_updater_window(
    app: &tauri::AppHandle,
    auto_install: bool,
    checking: bool,
) -> tauri::Result<()> {
    if let Some(existing) = app.get_webview_window(UPDATER_WINDOW_LABEL) {
        let _ = existing.set_focus();
        return Ok(());
    }

    let mut url = String::from("index.html?updater=1");
    if checking {
        url.push_str("&checking=1");
    }
    if auto_install {
        url.push_str("&auto=1");
    }
    let (width, height) = if checking {
        (SPLASH_WINDOW_WIDTH, SPLASH_WINDOW_HEIGHT)
    } else {
        (UPDATER_WINDOW_WIDTH, UPDATER_WINDOW_HEIGHT)
    };

    let _ = WebviewWindowBuilder::new(
        app,
        UPDATER_WINDOW_LABEL,
        WebviewUrl::App(url.into()),
    )
    .title("Fancy Mumble Updater")
    .inner_size(width, height)
    .min_inner_size(SPLASH_WINDOW_WIDTH, SPLASH_WINDOW_HEIGHT)
    .resizable(false)
    .maximizable(false)
    .minimizable(true)
    .decorations(false)
    .transparent(false)
    .center()
    .always_on_top(false)
    .skip_taskbar(false)
    .build()?;
    Ok(())
}

/// Resize the compact startup splash to full updater card dimensions when an
/// update is discovered.
pub(crate) fn expand_updater_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window(UPDATER_WINDOW_LABEL) {
        let _ = win.set_size(tauri::LogicalSize::new(
            UPDATER_WINDOW_WIDTH,
            UPDATER_WINDOW_HEIGHT,
        ));
        let _ = win.center();
        let _ = win.set_focus();
    }
}

/// Close the updater window cleanly if still open.
pub(crate) fn close_updater_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window(UPDATER_WINDOW_LABEL) {
        let _ = win.close();
    }
}
