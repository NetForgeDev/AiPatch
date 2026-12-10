use crate::config::AppConfig;
use crate::core::applier::resolve_safe_path;
use crate::core::net;
use crate::updater::APP_VERSION;
use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_ARCHIVE_ENTRIES: usize = 10_000;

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

/// Downloads a file with pause/resume/cancel, proxy support, optional archive extraction,
/// and a pre-write backup hook for safe Undo when extracting into an existing folder.
pub fn execute_download<P, B>(
    url: &str,
    rel_dest: &str,
    abs_dest: &Path,
    extract: bool,
    project_root: &Path,
    cfg: &AppConfig,
    control: &TransferControl,
    mut on_progress: P,
    mut on_before_extract_paths: B,
) -> Result<DownloadOutcome, String>
where
    P: FnMut(DownloadProgress),
    B: FnMut(&[String]) -> Result<(), String>,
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

    // Archive extraction path (.zip or .tar.gz / .tgz)
    let dest_existed_before = abs_dest.exists();
    let max_extract_bytes = max_bytes.saturating_mul(5).max(256 * 1024 * 1024);

    let extract_res = extract_archive_safe(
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

fn stream_to_temp_file<F>(
    url: &str,
    temp_path: &Path,
    max_bytes: u64,
    cfg: &AppConfig,
    control: &TransferControl,
    on_tick: &mut F,
) -> Result<u64, String>
where
    F: FnMut(DownloadPhase, u64, Option<u64>, u64),
{
    let agent = net::build_download_agent(&cfg.proxy, 20)?;
    let mut downloaded: u64 = 0;
    let mut total_bytes: Option<u64> = None;
    let mut out_file =
        File::create(temp_path).map_err(|e| format!("Cannot create temporary download file: {e}"))?;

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
            // Server ignored Range header and restarted from byte 0; rewind temp file cleanly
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
                if full_len > max_bytes {
                    return Err(format!(
                        "File size ({:.1} MB) exceeds safety limit ({} MB — adjustable in Settings).",
                        full_len as f64 / 1_048_576.0,
                        cfg.max_download_mb
                    ));
                }
                total_bytes = Some(full_len);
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
                    on_tick(DownloadPhase::Downloading, downloaded, total_bytes, 0);
                    return Ok(downloaded);
                }
                Ok(n) => {
                    downloaded = downloaded.saturating_add(n as u64);
                    if downloaded > max_bytes {
                        return Err(format!(
                            "Download exceeded safety limit of {} MB (adjustable in Settings).",
                            cfg.max_download_mb
                        ));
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
                    // Allow transparent HTTP Range resume if the connection dropped mid-stream (e.g., long pause)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    TarGz,
}

fn detect_archive_kind(path: &Path, url: &str) -> Result<ArchiveKind, String> {
    let mut magic = [0u8; 4];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut magic))
        .unwrap_or(0);

    if n >= 4 && magic[0..2] == [0x50, 0x4B] {
        return Ok(ArchiveKind::Zip);
    }
    if n >= 2 && magic[0..2] == [0x1F, 0x8B] {
        return Ok(ArchiveKind::TarGz);
    }

    let low = url.split(['?', '#']).next().unwrap_or(url).to_lowercase();
    if low.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else if low.ends_with(".tar.gz") || low.ends_with(".tgz") {
        Ok(ArchiveKind::TarGz)
    } else {
        Err("Unsupported archive format. Supported formats for (extract): .zip, .tar.gz, .tgz."
            .into())
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_archive_safe<B, P>(
    archive_path: &Path,
    url: &str,
    rel_dest: &str,
    abs_dest: &Path,
    dest_existed_before: bool,
    project_root: &Path,
    cfg: &AppConfig,
    max_extract_bytes: u64,
    control: &TransferControl,
    on_before_extract_paths: &mut B,
    on_extract_tick: &mut P,
) -> Result<usize, String>
where
    B: FnMut(&[String]) -> Result<(), String>,
    P: FnMut(usize, Option<usize>),
{
    let kind = detect_archive_kind(archive_path, url)?;
    let clean_dest = rel_dest.trim_end_matches('/');

    match kind {
        ArchiveKind::Zip => {
            let file = File::open(archive_path)
                .map_err(|e| format!("Cannot open downloaded ZIP archive: {e}"))?;
            let mut archive = zip::ZipArchive::new(file)
                .map_err(|e| format!("Invalid ZIP archive: {e}"))?;

            let entry_count = archive.len();
            if entry_count > MAX_ARCHIVE_ENTRIES {
                return Err(format!(
                    "Security: archive has {entry_count} entries (limit: {MAX_ARCHIVE_ENTRIES})."
                ));
            }

            // Pass 1: Validate every entry against Zip Slip & collect relative paths for Undo backup
            let mut planned_rel_paths = Vec::new();
            for i in 0..entry_count {
                let entry = archive
                    .by_index(i)
                    .map_err(|e| format!("Corrupt ZIP entry #{i}: {e}"))?;
                let inner_rel = sanitize_archive_entry_path(entry.name())?;
                let full_rel = join_rel_posix(clean_dest, &inner_rel);
                resolve_safe_path(project_root, &full_rel, cfg)?;
                if !entry.is_dir() {
                    planned_rel_paths.push(full_rel);
                }
            }

            if dest_existed_before && !planned_rel_paths.is_empty() {
                on_before_extract_paths(&planned_rel_paths)?;
            }

            fs::create_dir_all(abs_dest)
                .map_err(|e| format!("Failed creating extraction folder: {e}"))?;

            // Pass 2: Extract safely with cumulative size limit (Zip Bomb protection)
            let mut total_written: u64 = 0;
            let mut files_done = 0usize;
            let total_files = Some(planned_rel_paths.len());

            for i in 0..entry_count {
                if control.is_cancelled() {
                    return Err("Extraction cancelled by user.".into());
                }
                while control.is_paused() {
                    if control.is_cancelled() {
                        return Err("Extraction cancelled by user.".into());
                    }
                    std::thread::sleep(Duration::from_millis(80));
                }

                let mut entry = archive
                    .by_index(i)
                    .map_err(|e| format!("Failed reading ZIP entry #{i}: {e}"))?;
                let inner_rel = sanitize_archive_entry_path(entry.name())?;
                let full_rel = join_rel_posix(clean_dest, &inner_rel);
                let out_path = resolve_safe_path(project_root, &full_rel, cfg)?;

                if entry.is_dir() {
                    fs::create_dir_all(&out_path)
                        .map_err(|e| format!("Failed creating dir '{full_rel}': {e}"))?;
                    continue;
                }

                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed creating parent for '{full_rel}': {e}"))?;
                }

                let mut out_f = File::create(&out_path)
                    .map_err(|e| format!("Failed writing extracted file '{full_rel}': {e}"))?;
                copy_bounded(&mut entry, &mut out_f, &mut total_written, max_extract_bytes)?;

                files_done += 1;
                if files_done % 10 == 0 || files_done == planned_rel_paths.len() {
                    on_extract_tick(files_done, total_files);
                }
            }

            Ok(files_done)
        }
        ArchiveKind::TarGz => {
            // Pass 1: Validate all paths in the .tar.gz archive before touching disk
            let planned_rel_paths = {
                let file = File::open(archive_path)
                    .map_err(|e| format!("Cannot open downloaded tar.gz archive: {e}"))?;
                let dec = GzDecoder::new(file);
                let mut tar = tar::Archive::new(dec);
                let mut rels = Vec::new();
                let mut count = 0usize;
                for entry_res in tar
                    .entries()
                    .map_err(|e| format!("Invalid tar.gz archive: {e}"))?
                {
                    count += 1;
                    if count > MAX_ARCHIVE_ENTRIES {
                        return Err(format!(
                            "Security: archive exceeds entry limit ({MAX_ARCHIVE_ENTRIES})."
                        ));
                    }
                    let entry = entry_res.map_err(|e| format!("Corrupt tar entry: {e}"))?;
                    let path_cow = entry
                        .path()
                        .map_err(|e| format!("Invalid tar entry path: {e}"))?;
                    let inner_rel = sanitize_archive_entry_path(&path_cow.to_string_lossy())?;
                    let full_rel = join_rel_posix(clean_dest, &inner_rel);
                    resolve_safe_path(project_root, &full_rel, cfg)?;
                    if entry.header().entry_type().is_file() {
                        rels.push(full_rel);
                    }
                }
                rels
            };

            if dest_existed_before && !planned_rel_paths.is_empty() {
                on_before_extract_paths(&planned_rel_paths)?;
            }

            fs::create_dir_all(abs_dest)
                .map_err(|e| format!("Failed creating extraction folder: {e}"))?;

            // Pass 2: Extract regular files and directories safely (ignore symlinks/hardlinks)
            let file = File::open(archive_path)
                .map_err(|e| format!("Cannot re-open tar.gz archive: {e}"))?;
            let dec = GzDecoder::new(file);
            let mut tar = tar::Archive::new(dec);

            let mut total_written: u64 = 0;
            let mut files_done = 0usize;
            let total_files = Some(planned_rel_paths.len());

            for entry_res in tar
                .entries()
                .map_err(|e| format!("Failed reading tar.gz entries: {e}"))?
            {
                if control.is_cancelled() {
                    return Err("Extraction cancelled by user.".into());
                }
                while control.is_paused() {
                    if control.is_cancelled() {
                        return Err("Extraction cancelled by user.".into());
                    }
                    std::thread::sleep(Duration::from_millis(80));
                }

                let mut entry = entry_res.map_err(|e| format!("Corrupt tar entry: {e}"))?;
                let etype = entry.header().entry_type();
                let path_str = entry
                    .path()
                    .map_err(|e| format!("Invalid tar entry path: {e}"))?
                    .to_string_lossy()
                    .to_string();
                let inner_rel = sanitize_archive_entry_path(&path_str)?;
                let full_rel = join_rel_posix(clean_dest, &inner_rel);
                let out_path = resolve_safe_path(project_root, &full_rel, cfg)?;

                if etype.is_dir() {
                    fs::create_dir_all(&out_path)
                        .map_err(|e| format!("Failed creating dir '{full_rel}': {e}"))?;
                } else if etype.is_file() {
                    if let Some(parent) = out_path.parent() {
                        fs::create_dir_all(parent)
                            .map_err(|e| format!("Failed creating parent for '{full_rel}': {e}"))?;
                    }
                    let mut out_f = File::create(&out_path)
                        .map_err(|e| format!("Failed writing extracted file '{full_rel}': {e}"))?;
                    copy_bounded(&mut entry, &mut out_f, &mut total_written, max_extract_bytes)?;

                    files_done += 1;
                    if files_done % 10 == 0 || files_done == planned_rel_paths.len() {
                        on_extract_tick(files_done, total_files);
                    }
                }
            }

            Ok(files_done)
        }
    }
}

fn copy_bounded<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    total_written: &mut u64,
    max_bytes: u64,
) -> Result<(), String> {
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Error reading archive stream: {e}"))?;
        if n == 0 {
            break;
        }
        *total_written = total_written.saturating_add(n as u64);
        if *total_written > max_bytes {
            return Err(format!(
                "Security: extracted archive size exceeded safety limit ({} MB — possible Zip Bomb).",
                max_bytes / (1024 * 1024)
            ));
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("Error writing extracted file: {e}"))?;
    }
    Ok(())
}

/// Sanitizes an archive member path against Zip Slip traversal and absolute/drive prefixes.
pub fn sanitize_archive_entry_path(raw: &str) -> Result<String, String> {
    if raw.contains('\0') {
        return Err("Security: archive entry contains NUL byte.".into());
    }
    let normalized = raw.replace('\\', "/");
    let mut segs = Vec::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_string_lossy();
                if !s.is_empty() {
                    segs.push(s.to_string());
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "Security: blocked Zip Slip path '{raw}' inside archive."
                ));
            }
        }
    }
    if segs.is_empty() {
        return Ok(String::new());
    }
    Ok(segs.join("/"))
}

fn join_rel_posix(base: &str, inner: &str) -> String {
    if base.is_empty() {
        inner.to_string()
    } else if inner.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{inner}")
    }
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
    use std::io::Write;

    #[test]
    fn validates_urls_and_blocks_zip_slip() {
        assert!(validate_download_url("https://example.com/a.zip").is_ok());
        assert!(validate_download_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_download_url("https://example.com/bad url").is_err());

        assert_eq!(sanitize_archive_entry_path("sub/file.txt").unwrap(), "sub/file.txt");
        assert!(sanitize_archive_entry_path("../../evil.txt").is_err());
        assert!(sanitize_archive_entry_path("/etc/passwd").is_err());
        assert!(sanitize_archive_entry_path("C:\\evil.exe").is_err());
    }

    #[test]
    fn extracts_zip_safely_and_triggers_backup_hook_for_existing_dir() {
        let base = std::env::temp_dir().join(format!("aipatch_zip_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj = base.join("proj");
        let dest = proj.join("vendor");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep_me.txt"), "untouched").unwrap();

        // Create a real in-memory ZIP archive on disk
        let zip_path = base.join("sample.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("nested/hello.txt", opts).unwrap();
            zw.write_all(b"hello from zip").unwrap();
            zw.finish().unwrap();
        }

        let cfg = AppConfig::default();
        let ctrl = TransferControl::default();
        let mut backed_up = Vec::new();
        let count = extract_archive_safe(
            &zip_path,
            "https://example.com/sample.zip",
            "vendor",
            &dest,
            true,
            &proj,
            &cfg,
            10 * 1024 * 1024,
            &ctrl,
            &mut |paths| {
                backed_up.extend(paths.iter().cloned());
                Ok(())
            },
            &mut |_, _| {},
        )
        .unwrap();

        assert_eq!(count, 1);
        assert_eq!(backed_up, vec!["vendor/nested/hello.txt".to_string()]);
        assert_eq!(
            fs::read_to_string(dest.join("nested/hello.txt")).unwrap(),
            "hello from zip"
        );
        assert_eq!(fs::read_to_string(dest.join("keep_me.txt")).unwrap(), "untouched");

        let _ = fs::remove_dir_all(&base);
    }
}