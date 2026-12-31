use crate::config::AppConfig;
use crate::core::archive;
use crate::core::net;
use crate::updater::APP_VERSION;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Shared pause/cancel control handle for active downloads and archive extractions.
#[derive(Default)]
pub struct TransferControl {
    paused: AtomicBool,
    cancelled: AtomicBool,
}

impl TransferControl {
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancelled
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadPhase {
    Connecting,
    Downloading,
    Paused,
    Extracting,
    Done,
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub op_label: String,
    pub url: String,
    pub phase: DownloadPhase,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub extracted_files: usize,
    pub extracted_total: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct DownloadOutcome {
    pub summary_note: String,
}

/// Validates a download URL before planning (HTTP/HTTPS only, non-empty host, no whitespace).
pub fn validate_download_url(url: &str) -> Result<(), String> {
    let t = url.trim();
    if t.is_empty() {
        return Err("Download URL cannot be empty.".into());
    }
    if t.chars().any(|c| c.is_whitespace()) {
        return Err("Download URL cannot contain whitespace.".into());
    }
    let rest = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .ok_or_else(|| "Security: @@GET only supports https:// and http:// URLs.".to_string())?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return Err("Download URL is missing a valid host name.".into());
    }
    Ok(())
}

/// Downloads a file with pause/resume/cancel, proxy support, interactive size-limit confirmation,
/// optional archive extraction (including encrypted ZIP password prompts), and safe Undo hooks.
#[allow(clippy::too_many_arguments)]
pub fn execute_download<P, B, O, PW>(
    url: &str,
    rel_dest: &str,
    abs_dest: &Path,
    extract: bool,
    project_root: &Path,
    cfg: &AppConfig,
    control: &TransferControl,
    mut on_progress: P,
    mut on_before_extract_paths: B,
    mut on_confirm_oversize: O,
    mut on_request_password: PW,
) -> Result<DownloadOutcome, String>
where
    P: FnMut(DownloadProgress),
    B: FnMut(&[String]) -> Result<(), String>,
    O: FnMut(&str, u64, u64) -> bool,
    PW: FnMut(&str, Option<&str>) -> Option<String>,
{
    validate_download_url(url)?;

    let max_bytes = cfg.max_download_mb.max(1).saturating_mul(1024 * 1024);
    let temp_path = make_temp_download_path(abs_dest, extract)?;

    let emit = |on_progress: &mut P,
                phase: DownloadPhase,
                downloaded: u64,
                total: Option<u64>,
                speed: u64,
                ext_done: usize,
                ext_tot: Option<usize>| {
        on_progress(DownloadProgress {
            op_label: rel_dest.to_string(),
            url: url.to_string(),
            phase,
            downloaded_bytes: downloaded,
            total_bytes: total,
            speed_bps: speed,
            extracted_files: ext_done,
            extracted_total: ext_tot,
        });
    };

    emit(
        &mut on_progress,
        DownloadPhase::Connecting,
        0,
        None,
        0,
        0,
        None,
    );

    let download_res = stream_to_temp_file(
        url,
        &temp_path,
        max_bytes,
        cfg,
        control,
        &mut |phase, dl, tot, speed| {
            emit(&mut on_progress, phase, dl, tot, speed, 0, None);
        },
        &mut on_confirm_oversize,
    );

    let bytes_downloaded = match download_res {
        Ok(n) => n,
        Err(e) => {
            let _ = fs::remove_file(&temp_path);
            return Err(e);
        }
    };

    if !extract {
        if let Some(parent) = abs_dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                let _ = fs::remove_file(&temp_path);
                format!("Failed to create destination folder: {e}")
            })?;
        }
        move_temp_into_place(&temp_path, abs_dest)?;
        emit(
            &mut on_progress,
            DownloadPhase::Done,
            bytes_downloaded,
            Some(bytes_downloaded),
            0,
            0,
            None,
        );
        return Ok(DownloadOutcome {
            summary_note: format!("Downloaded {} ({} bytes)", rel_dest, bytes_downloaded),
        });
    }

    let dest_existed_before = abs_dest.exists();
    let max_extract_bytes = max_bytes
        .max(bytes_downloaded)
        .saturating_mul(5)
        .max(256 * 1024 * 1024);

    let extract_res = archive::extract_archive_safe(
        &temp_path,
        url,
        rel_dest,
        abs_dest,
        dest_existed_before,
        project_root,
        cfg,
        max_extract_bytes,
        control,
        &mut on_before_extract_paths,
        &mut |done, tot| {
            emit(
                &mut on_progress,
                DownloadPhase::Extracting,
                bytes_downloaded,
                Some(bytes_downloaded),
                0,
                done,
                tot,
            );
        },
        &mut on_request_password,
    );

    let _ = fs::remove_file(&temp_path);

    let extracted_count = extract_res?;
    emit(
        &mut on_progress,
        DownloadPhase::Done,
        bytes_downloaded,
        Some(bytes_downloaded),
        0,
        extracted_count,
        Some(extracted_count),
    );

    Ok(DownloadOutcome {
        summary_note: format!(
            "Downloaded {} bytes & extracted {} file(s) into {}",
            bytes_downloaded, extracted_count, rel_dest
        ),
    })
}

fn stream_to_temp_file<F, O>(
    url: &str,
    temp_path: &Path,
    max_bytes: u64,
    cfg: &AppConfig,
    control: &TransferControl,
    on_tick: &mut F,
    on_confirm_oversize: &mut O,
) -> Result<u64, String>
where
    F: FnMut(DownloadPhase, u64, Option<u64>, u64),
    O: FnMut(&str, u64, u64) -> bool,
{
    let agent = net::build_download_agent(&cfg.proxy, 20)?;
    let mut downloaded: u64 = 0;
    let mut total_bytes: Option<u64> = None;
    let mut oversize_approved = false;
    let mut out_file = File::create(temp_path)
        .map_err(|e| format!("Cannot create temporary download file: {e}"))?;

    let mut attempt = 0u8;
    loop {
        if control.is_cancelled() {
            return Err("Download cancelled by user.".into());
        }

        let mut req = agent
            .get(url)
            .header("User-Agent", &format!("AiPatch/{APP_VERSION}"));
        if downloaded > 0 {
            req = req.header("Range", &format!("bytes={downloaded}-"));
        }

        let resp = req.call().map_err(|e| {
            net::sanitize_error_text(&format!("Download request failed: {e}"), &cfg.proxy)
        })?;

        let status = resp.status().as_u16();
        if downloaded > 0 && status != 206 {
            downloaded = 0;
            out_file = File::create(temp_path)
                .map_err(|e| format!("Cannot reset temporary download file: {e}"))?;
        }

        if total_bytes.is_none() {
            if let Some(len) = resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
            {
                let full_len = if status == 206 { downloaded + len } else { len };
                total_bytes = Some(full_len);
                if full_len > max_bytes && !oversize_approved {
                    on_tick(DownloadPhase::Paused, downloaded, total_bytes, 0);
                    if !on_confirm_oversize(url, full_len, max_bytes) {
                        return Err(format!(
                            "Download cancelled: file size ({:.1} MB) exceeded limit ({} MB).",
                            full_len as f64 / 1_048_576.0,
                            cfg.max_download_mb
                        ));
                    }
                    oversize_approved = true;
                }
            }
        }

        let mut reader = resp.into_body().into_reader();
        let mut buf = [0u8; 32 * 1024];
        let mut last_report = Instant::now();
        let mut window_bytes: u64 = 0;
        let mut paused_notified = false;

        on_tick(DownloadPhase::Downloading, downloaded, total_bytes, 0);

        loop {
            if control.is_cancelled() {
                return Err("Download cancelled by user.".into());
            }

            if control.is_paused() {
                if !paused_notified {
                    on_tick(DownloadPhase::Paused, downloaded, total_bytes, 0);
                    paused_notified = true;
                }
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
            if paused_notified {
                paused_notified = false;
                last_report = Instant::now();
                window_bytes = 0;
                on_tick(DownloadPhase::Downloading, downloaded, total_bytes, 0);
            }

            match reader.read(&mut buf) {
                Ok(0) => {
                    out_file
                        .flush()
                        .map_err(|e| format!("Failed flushing download file: {e}"))?;
                    if is_download_incomplete(downloaded, total_bytes) {
                        if attempt < 2 && !control.is_cancelled() {
                            attempt += 1;
                            break;
                        }
                        let expected = total_bytes.unwrap_or(0);
                        return Err(format!(
                            "Download incomplete: connection closed at {downloaded} / {expected} bytes."
                        ));
                    }
                    on_tick(DownloadPhase::Downloading, downloaded, total_bytes, 0);
                    return Ok(downloaded);
                }
                Ok(n) => {
                    downloaded = downloaded.saturating_add(n as u64);
                    if downloaded > max_bytes && !oversize_approved {
                        on_tick(DownloadPhase::Paused, downloaded, total_bytes, 0);
                        if !on_confirm_oversize(url, downloaded, max_bytes) {
                            return Err(format!(
                                "Download cancelled: exceeded safety limit of {} MB.",
                                cfg.max_download_mb
                            ));
                        }
                        oversize_approved = true;
                        last_report = Instant::now();
                        window_bytes = 0;
                        on_tick(DownloadPhase::Downloading, downloaded, total_bytes, 0);
                    }
                    out_file
                        .write_all(&buf[..n])
                        .map_err(|e| format!("Failed writing download file: {e}"))?;
                    window_bytes += n as u64;

                    let dt = last_report.elapsed();
                    if dt >= Duration::from_millis(120) {
                        let speed = ((window_bytes as f64) / dt.as_secs_f64().max(0.001)) as u64;
                        on_tick(DownloadPhase::Downloading, downloaded, total_bytes, speed);
                        last_report = Instant::now();
                        window_bytes = 0;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    if downloaded > 0 && attempt < 2 && !control.is_cancelled() {
                        attempt += 1;
                        break;
                    }
                    return Err(net::sanitize_error_text(
                        &format!("Download stream error: {e}"),
                        &cfg.proxy,
                    ));
                }
            }
        }
    }
}

fn is_download_incomplete(downloaded: u64, total_bytes: Option<u64>) -> bool {
    total_bytes.is_some_and(|expected| downloaded < expected)
}

fn make_temp_download_path(abs_dest: &Path, extract: bool) -> Result<PathBuf, String> {
    let parent = if extract {
        abs_dest.parent().unwrap_or(abs_dest)
    } else {
        abs_dest.parent().unwrap_or_else(|| Path::new("."))
    };
    fs::create_dir_all(parent).map_err(|e| format!("Cannot prepare download directory: {e}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    Ok(parent.join(format!(".aipatch_dl_{}_{}.tmp", std::process::id(), stamp)))
}

fn move_temp_into_place(temp_path: &Path, abs_dest: &Path) -> Result<(), String> {
    if abs_dest.is_dir() {
        let _ = fs::remove_file(temp_path);
        return Err(format!(
            "Destination '{}' is a directory. Provide a file path or add (extract).",
            abs_dest.display()
        ));
    }
    if abs_dest.exists() {
        let _ = fs::remove_file(abs_dest);
    }
    if fs::rename(temp_path, abs_dest).is_err() {
        fs::copy(temp_path, abs_dest).map_err(|e| {
            let _ = fs::remove_file(temp_path);
            format!("Failed placing downloaded file: {e}")
        })?;
        let _ = fs::remove_file(temp_path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_urls_strictly() {
        assert!(validate_download_url("https://example.com/a.zip").is_ok());
        assert!(validate_download_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_download_url("https://example.com/bad url").is_err());
    }

    #[test]
    fn detects_premature_download_eof() {
        assert!(is_download_incomplete(512, Some(1024)));
        assert!(!is_download_incomplete(1024, Some(1024)));
        assert!(!is_download_incomplete(512, None));
    }
}
