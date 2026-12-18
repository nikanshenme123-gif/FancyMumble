//! On-demand download, version check, and loading of the external
//! `DeepFilterNet3` denoiser plugin (`fancy_deepfilter.dll`).
//!
//! Storing the plugin inside the user's app config directory ensures routine
//! UI/app updates never re-download the denoiser unless it is not yet
//! installed or a newer plugin version is published.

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

fn plugin_filename() -> &'static str {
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

/// Attempt to load an already-installed `DeepFilterNet3` plugin at startup.
pub(crate) fn try_load_installed_plugin(app: &AppHandle) {
    #[cfg(all(not(target_os = "android"), not(feature = "deepfilternet-denoiser")))]
    {
        let Some(dir) = plugin_dir(app) else { return };
        let dll = dir.join(plugin_filename());
        if !dll.is_file() {
            return;
        }
        if let Err(err) = register_path(&dll) {
            tracing::warn!("Failed to preload installed DeepFilterNet3 plugin: {err}");
        } else {
            tracing::info!("Loaded installed DeepFilterNet3 plugin from {}", dll.display());
        }
    }
    #[cfg(any(target_os = "android", feature = "deepfilternet-denoiser"))]
    {
        let _ = app;
    }
}

async fn fetch_remote_manifest(client: &reqwest::Client) -> Result<RemoteManifest, String> {
    let mut last_err = String::from("no manifest endpoint configured");
    for &url in MANIFEST_ENDPOINTS {
        match client.get(url).timeout(Duration::from_secs(8)).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<RemoteManifest>().await {
                Ok(manifest) => return Ok(manifest),
                Err(e) => last_err = format!("invalid manifest from {url}: {e}"),
            },
            Ok(resp) => last_err = format!("{url} returned HTTP {}", resp.status()),
            Err(e) => last_err = format!("{url}: {e}"),
        }
    }
    Err(last_err)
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
        let resp = match client.get(url).timeout(Duration::from_secs(120)).send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                last_err = format!("{url} returned HTTP {}", r.status());
                continue;
            }
            Err(e) => {
                last_err = format!("{url}: {e}");
                continue;
            }
        };

        let total = resp.content_length().or(expected_size);
        let _ = app.emit(PROGRESS_EVENT, DownloadProgress::Started { total });

        let mut file = std::fs::File::create(temp_path)
            .map_err(|e| format!("failed to create temp file: {e}"))?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut stream = resp.bytes_stream();
        let mut stream_ok = true;

        while let Some(chunk_res) = stream.next().await {
            match chunk_res {
                Ok(bytes) => {
                    if let Err(e) = file.write_all(&bytes) {
                        last_err = format!("write failed: {e}");
                        stream_ok = false;
                        break;
                    }
                    hasher.update(&bytes);
                    downloaded = downloaded.saturating_add(bytes.len() as u64);
                    let _ = app.emit(
                        PROGRESS_EVENT,
                        DownloadProgress::Chunk { downloaded, total },
                    );
                }
                Err(e) => {
                    last_err = format!("stream error from {url}: {e}");
                    stream_ok = false;
                    break;
                }
            }
        }

        if stream_ok {
            let _ = file.flush();
            let hex = format_hex(&hasher.finalize());
            let _ = app.emit(PROGRESS_EVENT, DownloadProgress::Finished);
            return Ok(hex);
        }
    }
    Err(last_err)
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
        let dll_exists = dir
            .as_ref()
            .is_some_and(|d| d.join(plugin_filename()).is_file());
        let meta = dir.as_deref().and_then(read_installed_meta);
        let installed_version = meta.as_ref().map(|m| m.version.clone());

        if dll_exists && !is_loaded() {
            if let Some(ref d) = dir {
                let _ = register_path(&d.join(plugin_filename()));
            }
        }

        let mut remote_version = None;
        let mut download_size = None;
        let mut update_available = false;

        if check_remote.unwrap_or(false) {
            if let Ok(client) = reqwest::Client::builder().build() {
                if let Ok(manifest) = fetch_remote_manifest(&client).await {
                    download_size = manifest.size;
                    update_available = dll_exists
                        && installed_version.as_deref() != Some(manifest.version.as_str());
                    remote_version = Some(manifest.version);
                }
            }
        }

        DeepFilterPluginStatus {
            installed: dll_exists,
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

    let temp_path = dir.join(format!("{}.part", plugin_filename()));
    let actual_sha =
        download_to_temp(&app, &client, &urls, &temp_path, manifest.size).await.map_err(|e| {
            let _ = std::fs::remove_file(&temp_path);
            format!("下载降噪插件失败: {e}")
        })?;

    if !manifest.sha256.is_empty() && !actual_sha.eq_ignore_ascii_case(&manifest.sha256) {
        let _ = std::fs::remove_file(&temp_path);
        return Err("降噪插件校验失败 (SHA-256 不匹配)，请重试".into());
    }

    let final_path = dir.join(plugin_filename());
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
    };
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = std::fs::write(dir.join("installed.json"), json);
    }

    register_path(&final_path)?;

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
