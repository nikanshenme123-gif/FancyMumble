//! On-demand download, version check, and loading of the external
//! `DeepFilterNet3` denoiser plugin (`fancy_deepfilter-<ver>.dll`).
//!
//! Storing the plugin inside the user's app config directory with a
//! versioned filename avoids Windows DLL file-lock errors during plugin
//! updates and ensures routine UI/app updates never re-download the denoiser
//! unless it is missing or a newer plugin version is published.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

const MANIFEST_ENDPOINTS: &[&str] = &[
    "https://turinxz.dadian.dpdns.org/fancymumble/releases/latest/download/deepfilter-manifest.json",
    "https://ghfast.top/https://github.com/nikanshenme123-gif/FancyMumble/releases/latest/download/deepfilter-manifest.json",
    "https://gh-proxy.com/https://github.com/nikanshenme123-gif/FancyMumble/releases/latest/download/deepfilter-manifest.json",
    "https://github.com/nikanshenme123-gif/FancyMumble/releases/latest/download/deepfilter-manifest.json",
];

const PROGRESS_EVENT: &str = "deepfilter://progress";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstalledMeta {
    version: String,
    sha256: String,
    #[serde(default)]
    filename: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RemoteManifest {
    version: String,
    sha256: String,
    size: Option<u64>,
    url: String,
    #[serde(default)]
    fallback_urls: Vec<String>,
}

/// Current installation and update status of the `DeepFilterNet3` plugin.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct DeepFilterPluginStatus {
    pub installed: bool,
    pub loaded: bool,
    pub installed_version: Option<String>,
    pub remote_version: Option<String>,
    pub update_available: bool,
    pub download_size: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DownloadProgress {
    Started { total: Option<u64> },
    Chunk { downloaded: u64, total: Option<u64> },
    Finished,
}

fn versioned_filename(version: &str) -> String {
    let safe_ver: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let suffix = if safe_ver.is_empty() { "current" } else { &safe_ver };
    #[cfg(target_os = "windows")]
    {
        format!("fancy_deepfilter-{suffix}.dll")
    }
    #[cfg(target_os = "macos")]
    {
        format!("libfancy_deepfilter-{suffix}.dylib")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        format!("libfancy_deepfilter-{suffix}.so")
    }
}

fn legacy_filename() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "fancy_deepfilter.dll"
    }
    #[cfg(target_os = "macos")]
    {
        "libfancy_deepfilter.dylib"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "libfancy_deepfilter.so"
    }
}

fn plugin_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|d| d.join("plugins").join("deepfilter"))
}

fn read_installed_meta(dir: &Path) -> Option<InstalledMeta> {
    let raw = std::fs::read_to_string(dir.join("installed.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

fn resolve_installed_dll(dir: &Path, meta: Option<&InstalledMeta>) -> Option<PathBuf> {
    if let Some(m) = meta {
        if !m.filename.is_empty() {
            let p = dir.join(&m.filename);
            if p.is_file() {
                return Some(p);
            }
        }
        let versioned = dir.join(versioned_filename(&m.version));
        if versioned.is_file() {
            return Some(versioned);
        }
    }
    let legacy = dir.join(legacy_filename());
    legacy.is_file().then_some(legacy)
}

fn cleanup_stale_plugins(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || path.file_name().is_some_and(|n| n == "installed.json") {
            continue;
        }
        let _ = std::fs::remove_file(&path);
    }
}

fn format_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn is_loaded() -> bool {
    #[cfg(all(not(target_os = "android"), not(feature = "deepfilternet-denoiser")))]
    {
        mumble_protocol::audio::filter::denoiser::is_deepfilter_plugin_loaded()
    }
    #[cfg(any(target_os = "android", feature = "deepfilternet-denoiser"))]
    {
        true
    }
}

fn register_path(path: &Path) -> Result<(), String> {
    #[cfg(all(not(target_os = "android"), not(feature = "deepfilternet-denoiser")))]
    {
        mumble_protocol::audio::filter::denoiser::register_deepfilter_plugin_path(path)
    }
    #[cfg(any(target_os = "android", feature = "deepfilternet-denoiser"))]
    {
        let _ = path;
        Ok(())
    }
}

fn rebuild_outbound_if_deepfilter_active(app: &AppHandle) {
    let app_clone = app.clone();
    let _ = tauri::async_runtime::spawn(async move {
        let Some(state) = app_clone.try_state::<crate::state::AppState>() else {
            return;
        };
        let active_with_df = state.voice_state() == crate::state::VoiceState::Active
            && state.audio_settings().denoiser_algorithm
                == mumble_protocol::audio::filter::denoiser::NoiseSuppressionAlgorithm::DeepFilterNet;
        if !active_with_df {
            return;
        }
        tracing::info!(
            "DeepFilterNet3 plugin ready while voice is active; rebuilding outbound pipeline"
        );
        if let Err(err) = state.restart_outbound() {
            tracing::warn!(
                "Failed to rebuild outbound pipeline after DeepFilterNet3 plugin load: {err}"
            );
        }
    });
}

/// Attempt to load an already-installed `DeepFilterNet3` plugin at startup
/// and clean up any leftover DLLs from older plugin versions.
pub(crate) fn try_load_installed_plugin(app: &AppHandle) {
    #[cfg(all(not(target_os = "android"), not(feature = "deepfilternet-denoiser")))]
    {
        let Some(dir) = plugin_dir(app) else { return };
        let meta = read_installed_meta(&dir);
        let Some(dll) = resolve_installed_dll(&dir, meta.as_ref()) else {
            return;
        };
        cleanup_stale_plugins(&dir, &dll);
        if let Err(err) = register_path(&dll) {
            tracing::warn!("Failed to preload installed DeepFilterNet3 plugin: {err}");
        } else {
            tracing::info!("Loaded installed DeepFilterNet3 plugin from {}", dll.display());
            rebuild_outbound_if_deepfilter_active(app);
        }
    }
    #[cfg(any(target_os = "android", feature = "deepfilternet-denoiser"))]
    {
        let _ = app;
    }
}

async fn fetch_single_manifest(
    client: &reqwest::Client,
    url: &str,
) -> Result<RemoteManifest, String> {
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(6))
        .send()
        .await
        .map_err(|e| format!("{url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{url} returned HTTP {}", resp.status()));
    }
    resp.json::<RemoteManifest>()
        .await
        .map_err(|e| format!("invalid manifest from {url}: {e}"))
}

async fn fetch_remote_manifest(client: &reqwest::Client) -> Result<RemoteManifest, String> {
    let futures: Vec<_> = MANIFEST_ENDPOINTS
        .iter()
        .map(|&url| Box::pin(fetch_single_manifest(client, url)))
        .collect();
    if futures.is_empty() {
        return Err(String::from("no manifest endpoint configured"));
    }
    match futures_util::future::select_ok(futures).await {
        Ok((manifest, _rest)) => Ok(manifest),
        Err(last_err) => Err(last_err),
    }
}

async fn download_single_url(
    app: &AppHandle,
    client: &reqwest::Client,
    url: &str,
    temp_path: &Path,
    expected_size: Option<u64>,
) -> Result<String, String> {
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(|e| format!("{url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{url} returned HTTP {}", resp.status()));
    }

    let total = resp.content_length().or(expected_size);
    let _ = app.emit(PROGRESS_EVENT, DownloadProgress::Started { total });

    let mut file = std::fs::File::create(temp_path)
        .map_err(|e| format!("failed to create temp file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();

    while let Some(chunk_res) = stream.next().await {
        let bytes = chunk_res.map_err(|e| format!("stream error from {url}: {e}"))?;
        file.write_all(&bytes)
            .map_err(|e| format!("write failed: {e}"))?;
        hasher.update(&bytes);
        downloaded = downloaded.saturating_add(bytes.len() as u64);
        let _ = app.emit(
            PROGRESS_EVENT,
            DownloadProgress::Chunk { downloaded, total },
        );
    }

    let _ = file.flush();
    let hex = format_hex(&hasher.finalize());
    let _ = app.emit(PROGRESS_EVENT, DownloadProgress::Finished);
    Ok(hex)
}

async fn download_to_temp(
    app: &AppHandle,
    client: &reqwest::Client,
    urls: &[String],
    temp_path: &Path,
    expected_size: Option<u64>,
) -> Result<String, String> {
    let mut last_err = String::from("no download URL available");
    for url in urls {
        match download_single_url(app, client, url, temp_path, expected_size).await {
            Ok(hex) => return Ok(hex),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

async fn query_remote_info() -> Option<RemoteManifest> {
    let client = reqwest::Client::builder().build().ok()?;
    fetch_remote_manifest(&client).await.ok()
}

/// Inspect local installation status of `DeepFilterNet3` and optionally check
/// the remote manifest to see whether the denoiser plugin itself was updated.
#[tauri::command]
pub(crate) async fn deepfilter_plugin_status(
    app: AppHandle,
    check_remote: Option<bool>,
) -> DeepFilterPluginStatus {
    #[cfg(any(target_os = "android", feature = "deepfilternet-denoiser"))]
    {
        let _ = (app, check_remote);
        return DeepFilterPluginStatus {
            installed: true,
            loaded: true,
            installed_version: Some("bundled".into()),
            remote_version: None,
            update_available: false,
            download_size: None,
        };
    }

    #[cfg(all(not(target_os = "android"), not(feature = "deepfilternet-denoiser")))]
    {
        let dir = plugin_dir(&app);
        let meta = dir.as_deref().and_then(read_installed_meta);
        let dll = dir
            .as_deref()
            .and_then(|d| resolve_installed_dll(d, meta.as_ref()));
        let installed = dll.is_some();
        let installed_version = meta.as_ref().map(|m| m.version.clone());

        if let Some(ref path) = dll {
            if !is_loaded() && register_path(path).is_ok() {
                rebuild_outbound_if_deepfilter_active(&app);
            }
        }

        let remote = if check_remote.unwrap_or(false) {
            query_remote_info().await
        } else {
            None
        };
        let download_size = remote.as_ref().and_then(|m| m.size);
        let update_available = remote.as_ref().is_some_and(|m| {
            installed && installed_version.as_deref() != Some(m.version.as_str())
        });
        let remote_version = remote.map(|m| m.version);

        DeepFilterPluginStatus {
            installed,
            loaded: is_loaded(),
            installed_version,
            remote_version,
            update_available,
            download_size,
        }
    }
}

/// Download (or update), verify SHA-256, and load the `DeepFilterNet3` plugin.
#[tauri::command]
pub(crate) async fn deepfilter_plugin_install(
    app: AppHandle,
) -> Result<DeepFilterPluginStatus, String> {
    let dir = plugin_dir(&app).ok_or_else(|| "cannot resolve app config directory".to_string())?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create plugin directory: {e}"))?;

    let client = reqwest::Client::builder()
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let manifest = fetch_remote_manifest(&client)
        .await
        .map_err(|e| format!("获取降噪插件信息失败: {e}"))?;

    let mut urls = Vec::with_capacity(1 + manifest.fallback_urls.len());
    urls.push(manifest.url.clone());
    urls.extend(manifest.fallback_urls.iter().cloned());

    let filename = versioned_filename(&manifest.version);
    let temp_path = dir.join(format!("{filename}.part"));
    let actual_sha = download_to_temp(&app, &client, &urls, &temp_path, manifest.size)
        .await
        .map_err(|e| {
            let _ = std::fs::remove_file(&temp_path);
            format!("下载降噪插件失败: {e}")
        })?;

    if !manifest.sha256.is_empty() && !actual_sha.eq_ignore_ascii_case(&manifest.sha256) {
        let _ = std::fs::remove_file(&temp_path);
        return Err("降噪插件校验失败 (SHA-256 不匹配)，请重试".into());
    }

    let final_path = dir.join(&filename);
    if final_path.exists() {
        let _ = std::fs::remove_file(&final_path);
    }
    std::fs::rename(&temp_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&temp_path);
        format!("保存降噪插件失败: {e}")
    })?;

    let meta = InstalledMeta {
        version: manifest.version.clone(),
        sha256: if manifest.sha256.is_empty() {
            actual_sha
        } else {
            manifest.sha256
        },
        filename,
    };
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = std::fs::write(dir.join("installed.json"), json);
    }

    register_path(&final_path)?;
    rebuild_outbound_if_deepfilter_active(&app);

    Ok(DeepFilterPluginStatus {
        installed: true,
        loaded: is_loaded(),
        installed_version: Some(manifest.version.clone()),
        remote_version: Some(manifest.version),
        update_available: false,
        download_size: manifest.size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            format_hex(&Sha256::digest(b"hello")),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }
}
