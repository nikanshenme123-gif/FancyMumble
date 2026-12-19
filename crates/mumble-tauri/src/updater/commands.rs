//! Tauri commands exposed to the bootstrapper window.

use super::manager::{CheckErrorInfo, UpdateInfo, UpdaterState};
use super::window;
use base64::Engine as _;
use futures_util::StreamExt as _;
use minisign_verify::{PublicKey, Signature};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

/// Event channel for download progress, emitted to the updater window only.
const PROGRESS_EVENT: &str = "updater://progress";

/// Event channel carrying startup check results once ready.
const CHECK_RESULT_EVENT: &str = "updater://check-result";

/// Event channel carrying startup check failures or timeouts.
const CHECK_ERROR_EVENT: &str = "updater://check-error";

/// Stop automatic download retries after this many failures.
const MAX_DOWNLOAD_FAILURES: usize = 3;

/// Connection + response-header timeout per download attempt.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Per-chunk stream read timeout during download.
const CHUNK_READ_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ProgressEvent {
    Started { total: Option<u64> },
    Chunk { downloaded: u64, total: Option<u64> },
    Finished,
}

#[derive(Debug, Clone, Copy)]
enum OpenMode {
    Append(u64),
    Truncate,
    AlreadyComplete,
}

/// Internal helper: perform an update check with a custom timeout and stash the result.
///
/// Returns `true` when an update is available *and* not on the user's
/// skip list. A skipped version is treated identically to "no update".
pub(super) async fn run_check_with_timeout(
    app: &tauri::AppHandle,
    timeout: Duration,
) -> Result<bool, CheckErrorInfo> {
    let updater = app.updater().map_err(|e| CheckErrorInfo {
        timed_out: false,
        message: e.to_string(),
    })?;
    let secs = timeout.as_secs();
    let check_res = tokio::time::timeout(timeout, updater.check())
        .await
        .map_err(|_| CheckErrorInfo {
            timed_out: true,
            message: format!("检测更新超时（{secs}s），请重试"),
        })?
        .map_err(|e| CheckErrorInfo {
            timed_out: false,
            message: e.to_string(),
        })?;
    match check_res {
        Some(update) => {
            let skipped = app
                .try_state::<UpdaterState>()
                .and_then(|s| s.skipped_version());
            let forced = super::is_force_update_required(
                &update.current_version,
                &update.version,
            );
            let is_skipped = skipped.as_deref() == Some(update.version.as_str());
            if let Some(state) = app.try_state::<UpdaterState>() {
                state.store(update);
                if let Some(info) = state.snapshot() {
                    emit_check_result(app, &info);
                }
            }
            if is_skipped && !forced {
                tracing::info!("Updater: skipped version kept for titlebar badge only");
                return Ok(false);
            }
            Ok(true)
        }
        None => {
            if let Some(state) = app.try_state::<UpdaterState>() {
                state.set_check_error(None);
            }
            Ok(false)
        }
    }
}

/// Internal helper: perform an update check using the default 25s timeout.
pub(super) async fn run_check(app: &tauri::AppHandle) -> Result<bool, String> {
    run_check_with_timeout(app, Duration::from_secs(25))
        .await
        .map_err(|e| e.message)
}

/// Force a fresh update check from the bootstrapper UI.
#[tauri::command]
pub(crate) async fn updater_check(app: tauri::AppHandle) -> Result<Option<UpdateInfo>, String> {
    let _ = run_check(&app).await?;
    Ok(app.try_state::<UpdaterState>().and_then(|s| s.snapshot()))
}

/// Return the cached update info without triggering a new check.
#[tauri::command]
pub(crate) fn updater_pending(state: tauri::State<'_, UpdaterState>) -> Option<UpdateInfo> {
    state.snapshot()
}

/// Return the latest startup check error or timeout, if any.
#[tauri::command]
pub(crate) fn updater_check_error(
    state: tauri::State<'_, UpdaterState>,
) -> Option<CheckErrorInfo> {
    state.check_error()
}

/// Retry the startup update check from the splash UI after a failure or timeout.
#[tauri::command]
pub(crate) fn updater_retry_startup_check(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(state) = app.try_state::<UpdaterState>() {
        state.set_check_error(None);
    }
    super::spawn_startup_check(app);
    Ok(())
}

/// Parse an HTTP `Content-Range` header value (e.g. `bytes 100-199/200` or
/// `bytes */200`) into `(start_offset, total_length)`.
fn parse_content_range(header: &str) -> Option<(Option<u64>, Option<u64>)> {
    let trimmed = header.trim();
    let prefix = trimmed.get(..6)?;
    if !prefix.eq_ignore_ascii_case("bytes ") {
        return None;
    }
    let rest = trimmed.get(6..)?.trim();
    let (range_spec, total_spec) = rest.split_once('/')?;
    let total = if total_spec.trim() == "*" {
        None
    } else {
        Some(total_spec.trim().parse::<u64>().ok()?)
    };
    let start = if range_spec.trim() == "*" {
        None
    } else {
        let (start_str, end_str) = range_spec.split_once('-')?;
        let start_num = start_str.trim().parse::<u64>().ok()?;
        let _end_num = end_str.trim().parse::<u64>().ok()?;
        Some(start_num)
    };
    Some((start, total))
}

fn header_content_length(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn prepare_response_target(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    existing_len: u64,
    part_path: &Path,
) -> Result<(OpenMode, Option<u64>), String> {
    let content_len = header_content_length(headers);
    let content_range = headers
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range);

    match status {
        reqwest::StatusCode::PARTIAL_CONTENT => {
            if let Some((Some(start), cr_total)) = content_range {
                if start != existing_len {
                    let _ = std::fs::remove_file(part_path);
                    return Err(format!(
                        "断点偏移不匹配（本地 {existing_len} 字节，服务端从 {start} 开始）"
                    ));
                }
                let total = cr_total.or_else(|| content_len.map(|n| existing_len.saturating_add(n)));
                return Ok((OpenMode::Append(existing_len), total));
            }
            if existing_len == 0 {
                return Ok((OpenMode::Append(0), content_len));
            }
            Err("服务端返回 206 但缺少有效的 Content-Range 头".to_string())
        }
        reqwest::StatusCode::OK => Ok((OpenMode::Truncate, content_len)),
        reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
            if let Some((_, Some(total))) = content_range {
                if existing_len > 0 && existing_len == total {
                    return Ok((OpenMode::AlreadyComplete, Some(total)));
                }
            }
            let _ = std::fs::remove_file(part_path);
            Err("HTTP 416 Range 失效，已重置局部缓存".to_string())
        }
        _ => Err(format!("HTTP {status}")),
    }
}

async fn stream_response_to_file<F>(
    response: reqwest::Response,
    file: &mut std::fs::File,
    downloaded: &mut u64,
    total: Option<u64>,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(ProgressEvent),
{
    let mut stream = response.bytes_stream();
    loop {
        let next = tokio::time::timeout(CHUNK_READ_TIMEOUT, stream.next()).await;
        match next {
            Err(_) => {
                let _ = file.flush();
                return Err("下载数据流读取超时".to_string());
            }
            Ok(Some(Err(e))) => {
                let _ = file.flush();
                return Err(e.to_string());
            }
            Ok(Some(Ok(chunk))) => {
                if let Err(e) = file.write_all(&chunk) {
                    let _ = file.flush();
                    return Err(format!("写入更新缓存文件失败: {e}"));
                }
                *downloaded = downloaded.saturating_add(chunk.len() as u64);
                on_progress(ProgressEvent::Chunk {
                    downloaded: *downloaded,
                    total,
                });
            }
            Ok(None) => break,
        }
    }
    if let Err(e) = file.flush() {
        return Err(format!("刷新更新缓存文件失败: {e}"));
    }
    if let Some(expected) = total {
        let got = *downloaded;
        if got < expected {
            return Err(format!("连接提前断开（已下载 {got}/{expected} 字节）"));
        }
    }
    Ok(())
}

async fn attempt_resume_once<F>(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    started_emitted: &mut bool,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(ProgressEvent),
{
    let existing_len = std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
    let mut req = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/octet-stream");
    if existing_len > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={existing_len}-"));
    }

    let response = tokio::time::timeout(CONNECT_TIMEOUT, req.send())
        .await
        .map_err(|_| "连接更新服务器超时".to_string())?
        .map_err(|e| e.to_string())?;

    let (mode, total) =
        prepare_response_target(response.status(), response.headers(), existing_len, part_path)?;

    if matches!(mode, OpenMode::AlreadyComplete) {
        if !*started_emitted {
            on_progress(ProgressEvent::Started { total });
            *started_emitted = true;
        }
        on_progress(ProgressEvent::Chunk {
            downloaded: existing_len,
            total,
        });
        return Ok(());
    }

    let (mut file, mut downloaded) = match mode {
        OpenMode::Append(offset) => {
            let f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(part_path)
                .map_err(|e| format!("打开断点缓存失败: {e}"))?;
            (f, offset)
        }
        OpenMode::Truncate => {
            let f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(part_path)
                .map_err(|e| format!("创建更新缓存失败: {e}"))?;
            (f, 0)
        }
        OpenMode::AlreadyComplete => unreachable!(),
    };

    if !*started_emitted {
        on_progress(ProgressEvent::Started { total });
        *started_emitted = true;
    }
    if downloaded > 0 {
        on_progress(ProgressEvent::Chunk { downloaded, total });
    }

    stream_response_to_file(response, &mut file, &mut downloaded, total, on_progress).await
}

/// Known release download base prefixes used for mirror fallback when
/// downloading installer artifacts.
const RELEASE_MIRROR_PREFIXES: &[&str] = &[
    "https://turinxz.dadian.dpdns.org/fancymumble/releases/download/",
    "https://ghfast.top/https://github.com/nikanshenme123-gif/FancyMumble/releases/download/",
    "https://gh-proxy.com/https://github.com/nikanshenme123-gif/FancyMumble/releases/download/",
    "https://github.com/nikanshenme123-gif/FancyMumble/releases/download/",
];

/// Build an ordered list of download URLs starting with `primary_url` and
/// appending matching release mirrors as fallbacks.
fn build_download_candidates(primary_url: &str) -> Vec<String> {
    let mut candidates = vec![primary_url.to_string()];
    let Some(rel_path) = RELEASE_MIRROR_PREFIXES
        .iter()
        .find_map(|prefix| primary_url.strip_prefix(prefix))
    else {
        return candidates;
    };
    for prefix in RELEASE_MIRROR_PREFIXES {
        let alt = format!("{prefix}{rel_path}");
        if !candidates.contains(&alt) {
            candidates.push(alt);
        }
    }
    candidates
}

/// Try each mirror URL in order using resumable HTTP Range downloads and verify
/// the minisign signature per mirror; if a mirror fails or returns a corrupted
/// payload, clear the partial file and fall back to the next mirror.
async fn download_with_mirrors<F>(
    client: &reqwest::Client,
    urls: &[String],
    part_path: &Path,
    max_failures_per_mirror: usize,
    signature_b64: &str,
    pubkey_b64: &str,
    mut on_progress: F,
) -> Result<Vec<u8>, String>
where
    F: FnMut(ProgressEvent),
{
    let mut last_err = String::from("缺少有效更新下载地址");
    let total = urls.len();
    for (idx, url) in urls.iter().enumerate() {
        let mirror_no = idx + 1;
        let bytes = match download_with_resume(
            client,
            url,
            part_path,
            max_failures_per_mirror,
            &mut on_progress,
        )
        .await
        {
            Ok(b) => b,
            Err(err) => {
                tracing::warn!(
                    "Updater: mirror {mirror_no}/{total} failed ({url}): {err}"
                );
                last_err = err;
                continue;
            }
        };
        match verify_minisign_signature(&bytes, signature_b64, pubkey_b64) {
            Ok(()) => return Ok(bytes),
            Err(err) => {
                let _ = std::fs::remove_file(part_path);
                tracing::warn!(
                    "Updater: mirror {mirror_no}/{total} signature check failed ({url}): {err}"
                );
                last_err = err;
            }
        }
    }
    Err(last_err)
}

/// Download `url` into `part_path` using HTTP `Range` resumption, stopping
/// after `max_failures` errors and preserving partial bytes on disk so a later
/// manual retry can continue from the saved offset.
async fn download_with_resume<F>(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    max_failures: usize,
    mut on_progress: F,
) -> Result<Vec<u8>, String>
where
    F: FnMut(ProgressEvent),
{
    if let Some(parent) = part_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建更新缓存目录失败: {e}"))?;
    }

    let limit = max_failures.max(1);
    let mut failures: usize = 0;
    let mut started_emitted = false;

    loop {
        match attempt_resume_once(client, url, part_path, &mut started_emitted, &mut on_progress).await {
            Ok(()) => {
                return std::fs::read(part_path)
                    .map_err(|e| format!("读取已下载安装包失败: {e}"));
            }
            Err(err) => {
                failures += 1;
                let saved = std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
                tracing::warn!(
                    "Updater: download attempt {failures}/{limit} failed at {saved} bytes: {err}"
                );
                if failures >= limit {
                    return Err(format!(
                        "下载失败已达 {limit} 次，已停止（已保留 {saved} 字节断点缓存）：{err}"
                    ));
                }
                tokio::time::sleep(Duration::from_secs(failures as u64)).await;
            }
        }
    }
}

fn decode_base64_utf8(encoded: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| format!("Base64 解码失败: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("UTF-8 解码失败: {e}"))
}

fn verify_minisign_signature(data: &[u8], signature_b64: &str, pubkey_b64: &str) -> Result<(), String> {
    let pubkey_str = decode_base64_utf8(pubkey_b64)?;
    let public_key =
        PublicKey::decode(&pubkey_str).map_err(|e| format!("更新公钥解析失败: {e}"))?;
    let sig_str = decode_base64_utf8(signature_b64)?;
    let signature =
        Signature::decode(&sig_str).map_err(|e| format!("更新签名解析失败: {e}"))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| format!("安装包签名校验失败: {e}"))
}

fn configured_updater_pubkey(app: &tauri::AppHandle) -> Result<String, String> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|v| v.get("pubkey"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .ok_or_else(|| "缺少更新器签名公钥配置".to_string())
}

fn partial_update_path(app: &tauri::AppHandle, version: &str) -> PathBuf {
    let sanitized: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("updater")
        .join(format!("FancyMumble-{sanitized}.part"))
}

/// Remove leftover `.part` download caches from other versions so skipping
/// versions does not accumulate stale partial installers on disk.
fn cleanup_stale_partial_updates(current_part_path: &Path) {
    let Some(dir) = current_part_path.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == current_part_path {
            continue;
        }
        let is_stale_part = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with("FancyMumble-") && name.ends_with(".part"));
        if is_stale_part {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Download and install the cached update using HTTP Range resumption (up to
/// 3 failures before stopping), then verify its minisign signature before
/// launching the installer. On Windows the app exits before the installer
/// runs; on macOS / Linux the bootstrapper UI calls `relaunch()`.
#[tauri::command]
pub(crate) async fn updater_download_and_install(
    app: tauri::AppHandle,
    state: tauri::State<'_, UpdaterState>,
) -> Result<(), String> {
    if cfg!(debug_assertions) {
        tracing::warn!("Updater: skipping install in debug/dev build (simulating progress)");
        const FAKE_TOTAL: u64 = 1_000_000;
        const STEPS: u64 = 10;
        let total: Option<u64> = Some(FAKE_TOTAL);
        emit_progress(&app, ProgressEvent::Started { total });
        for i in 1..=STEPS {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let downloaded = FAKE_TOTAL * i / STEPS;
            emit_progress(&app, ProgressEvent::Chunk { downloaded, total });
        }
        emit_progress(&app, ProgressEvent::Finished);
        return Ok(());
    }
    let update = state.take().ok_or_else(|| "no pending update".to_string())?;
    let pubkey = match configured_updater_pubkey(&app) {
        Ok(pk) => pk,
        Err(e) => {
            state.store(update);
            return Err(e);
        }
    };
    let client = match reqwest::Client::builder()
        .user_agent("FancyMumble-Updater")
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            state.store(update);
            return Err(format!("创建下载客户端失败: {e}"));
        }
    };

    let part_path = partial_update_path(&app, &update.version);
    cleanup_stale_partial_updates(&part_path);
    let app_for_progress = app.clone();
    let candidates = build_download_candidates(update.download_url.as_str());
    let per_mirror = if candidates.len() > 1 {
        2
    } else {
        MAX_DOWNLOAD_FAILURES
    };
    let bytes = match download_with_mirrors(
        &client,
        &candidates,
        &part_path,
        per_mirror,
        &update.signature,
        &pubkey,
        move |event| emit_progress(&app_for_progress, event),
    )
    .await
    {
        Ok(b) => b,
        Err(e) => {
            state.store(update);
            return Err(e);
        }
    };

    let _ = std::fs::remove_file(&part_path);
    emit_progress(&app, ProgressEvent::Finished);

    if let Err(e) = update.install(&bytes) {
        state.store(update);
        return Err(e.to_string());
    }
    Ok(())
}

/// Close the updater window without installing and reveal the main window.
#[tauri::command]
pub(crate) fn updater_dismiss(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(state) = app.try_state::<UpdaterState>() {
        state.mark_dismissed();
    }
    window::show_main_window(&app);
    if let Some(win) = app.get_webview_window(window::UPDATER_WINDOW_LABEL) {
        win.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Re-open (or focus) the updater window from the main window's update badge.
#[tauri::command]
pub(crate) fn updater_open(app: tauri::AppHandle) -> Result<(), String> {
    window::open_updater_window(&app, false, false).map_err(|e| e.to_string())
}

/// Persist the user's auto-install preference into the in-process
/// updater state. Called by the main webview during startup.
#[tauri::command]
pub(crate) fn updater_set_auto_install(
    enabled: bool,
    state: tauri::State<'_, UpdaterState>,
) {
    state.set_auto_install(enabled);
}

/// Persist the user's "skip this version" choice into the in-process
/// updater state. Pass `None` to clear it.
#[tauri::command]
pub(crate) fn updater_set_skipped_version(
    version: Option<String>,
    state: tauri::State<'_, UpdaterState>,
) {
    state.set_skipped_version(version);
}

fn emit_progress(app: &tauri::AppHandle, event: ProgressEvent) {
    if let Some(win) = app.get_webview_window(window::UPDATER_WINDOW_LABEL) {
        let _ = win.emit(PROGRESS_EVENT, event);
    }
}

pub(super) fn emit_check_result(app: &tauri::AppHandle, info: &UpdateInfo) {
    if let Some(win) = app.get_webview_window(window::UPDATER_WINDOW_LABEL) {
        let _ = win.emit(CHECK_RESULT_EVENT, info);
    }
}

pub(super) fn emit_check_error(app: &tauri::AppHandle, err: &CheckErrorInfo) {
    if let Some(win) = app.get_webview_window(window::UPDATER_WINDOW_LABEL) {
        let _ = win.emit(CHECK_ERROR_EVENT, err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn parse_content_range_variants() {
        assert_eq!(
            parse_content_range("bytes 100-199/200"),
            Some((Some(100), Some(200)))
        );
        assert_eq!(
            parse_content_range("bytes 0-9/*"),
            Some((Some(0), None))
        );
        assert_eq!(
            parse_content_range("bytes */200"),
            Some((None, Some(200)))
        );
        assert_eq!(parse_content_range("items 0-9/10"), None);
        assert_eq!(parse_content_range("bytes bad"), None);
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let mut buf = [0u8; 2048];
        let mut req = String::new();
        while !req.contains("\r\n\r\n") {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => req.push_str(&String::from_utf8_lossy(&buf[..n])),
            }
        }
        req
    }

    fn serve_resume_once(
        mut stream: std::net::TcpStream,
        attempt: usize,
        split: usize,
        payload: &[u8],
    ) {
        let req = read_http_request(&mut stream);
        if attempt == 0 {
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&payload[..split]);
        } else {
            let expected_range = format!("range: bytes={split}-");
            assert!(
                req.to_ascii_lowercase().contains(&expected_range),
                "expected {expected_range} in request:\n{req}"
            );
            let rest = &payload[split..];
            let total = payload.len();
            let last_byte = total - 1;
            let hdr = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {split}-{last_byte}/{total}\r\nConnection: close\r\n\r\n",
                rest.len(),
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(rest);
        }
        let _ = stream.flush();
    }

    fn serve_503_once(mut stream: std::net::TcpStream) {
        let _ = read_http_request(&mut stream);
        let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    }

    #[tokio::test]
    async fn resumes_download_after_midstream_drop() -> Result<(), Box<dyn std::error::Error>> {
        let payload: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
        let split = payload.len() / 2;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_srv = Arc::clone(&calls);
        let payload_srv = payload.clone();

        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().take(2).flatten() {
                let attempt = calls_srv.fetch_add(1, Ordering::SeqCst);
                serve_resume_once(stream, attempt, split, &payload_srv);
            }
        });

        let dir = tempfile::tempdir()?;
        let part_path = dir.path().join("update.part");
        let client = reqwest::Client::builder().no_proxy().build()?;
        let url = format!("http://{addr}/setup.exe");

        let result = download_with_resume(&client, &url, &part_path, 3, |_| {})
            .await
            .map_err(std::io::Error::other)?;

        let _ = handle.join();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(result, payload);
        Ok(())
    }

    #[tokio::test]
    async fn stops_after_three_failures() -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_srv = Arc::clone(&calls);

        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().take(3).flatten() {
                let _ = calls_srv.fetch_add(1, Ordering::SeqCst);
                serve_503_once(stream);
            }
        });

        let dir = tempfile::tempdir()?;
        let part_path = dir.path().join("update.part");
        let client = reqwest::Client::builder().no_proxy().build()?;
        let url = format!("http://{addr}/setup.exe");

        let outcome = download_with_resume(&client, &url, &part_path, 3, |_| {}).await;
        let _ = handle.join();
        let Err(err) = outcome else {
            return Err("must stop after 3 failures".into());
        };
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(err.contains("3 次"), "unexpected error: {err}");
        Ok(())
    }

    #[test]
    fn builds_mirror_fallback_candidates() {
        let us = "https://turinxz.dadian.dpdns.org/fancymumble/releases/download/v0.3.4/setup.exe";
        let list = build_download_candidates(us);
        assert_eq!(list.len(), 4);
        assert_eq!(list[0], us);
        assert_eq!(
            list[3],
            "https://github.com/nikanshenme123-gif/FancyMumble/releases/download/v0.3.4/setup.exe"
        );

        let gh = "https://github.com/nikanshenme123-gif/FancyMumble/releases/download/v0.3.4/setup.exe";
        let gh_list = build_download_candidates(gh);
        assert_eq!(gh_list.len(), 4);
        assert_eq!(gh_list[0], gh);
        assert_eq!(gh_list[1], us);

        let custom = "http://127.0.0.1:8080/setup.exe";
        assert_eq!(build_download_candidates(custom), vec![custom.to_string()]);
    }

    #[test]
    fn cleans_up_stale_partial_updates_only() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let stale = dir.path().join("FancyMumble-0.3.4.part");
        let current = dir.path().join("FancyMumble-0.3.6.part");
        let unrelated = dir.path().join("other.txt");

        std::fs::write(&stale, b"old")?;
        std::fs::write(&current, b"cur")?;
        std::fs::write(&unrelated, b"keep")?;

        cleanup_stale_partial_updates(&current);

        assert!(!stale.exists(), "stale partial update should be removed");
        assert!(current.exists(), "current partial update must be preserved");
        assert!(unrelated.exists(), "unrelated files must be preserved");
        Ok(())
    }
}
