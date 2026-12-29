use crate::config::AppConfig;
use crate::core::applier::resolve_safe_path;
use crate::core::downloader::TransferControl;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use zip::result::ZipError;

const MAX_ARCHIVE_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    TarGz,
}

#[derive(Debug, Clone)]
pub struct ArchiveCompressOutcome {
    pub summary_note: String,
}

/// Detects archive format from magic bytes first, falling back to URL/file extension.
pub fn detect_archive_kind(path: &Path, name_hint: &str) -> Result<ArchiveKind, String> {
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

    detect_kind_by_name(name_hint)
}

/// Detects archive format purely from a filename or URL path.
pub fn detect_kind_by_name(name_hint: &str) -> Result<ArchiveKind, String> {
    let low = name_hint
        .split(['?', '#'])
        .next()
        .unwrap_or(name_hint)
        .to_lowercase();
    if low.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else if low.ends_with(".tar.gz") || low.ends_with(".tgz") {
        Ok(ArchiveKind::TarGz)
    } else {
        Err("Unsupported archive format. Supported formats: .zip, .tar.gz, .tgz.".into())
    }
}

/// Sanitizes an archive member path against Zip Slip traversal and absolute/drive prefixes.
pub fn sanitize_archive_entry_path(raw: &str) -> Result<String, String> {
    if raw.contains('\0') {
        return Err("Security: archive entry contains NUL byte.".into());
    }
    let normalized = raw.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "Security: blocked Zip Slip drive path '{raw}' inside archive."
        ));
    }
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
    Ok(segs.join("/"))
}

/// Safely extracts a `.zip` (including password-protected ZIPs) or `.tar.gz`/`.tgz` archive
/// into `abs_dest` with Zip Slip, Zip Bomb, pause/cancel, and pre-write Undo backup protection.
#[allow(clippy::too_many_arguments)]
pub fn extract_archive_safe<B, P, PW>(
    archive_path: &Path,
    name_hint: &str,
    rel_dest: &str,
    abs_dest: &Path,
    dest_existed_before: bool,
    project_root: &Path,
    cfg: &AppConfig,
    max_extract_bytes: u64,
    control: &TransferControl,
    on_before_extract_paths: &mut B,
    on_extract_tick: &mut P,
    on_request_password: &mut PW,
) -> Result<usize, String>
where
    B: FnMut(&[String]) -> Result<(), String>,
    P: FnMut(usize, Option<usize>),
    PW: FnMut(&str, Option<&str>) -> Option<String>,
{
    let kind = detect_archive_kind(archive_path, name_hint)?;
    let clean_dest = rel_dest.trim_end_matches('/');

    match kind {
        ArchiveKind::Zip => extract_zip_safe(
            archive_path,
            name_hint,
            clean_dest,
            abs_dest,
            dest_existed_before,
            project_root,
            cfg,
            max_extract_bytes,
            control,
            on_before_extract_paths,
            on_extract_tick,
            on_request_password,
        ),
        ArchiveKind::TarGz => extract_targz_safe(
            archive_path,
            clean_dest,
            abs_dest,
            dest_existed_before,
            project_root,
            cfg,
            max_extract_bytes,
            control,
            on_before_extract_paths,
            on_extract_tick,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_zip_safe<B, P, PW>(
    archive_path: &Path,
    name_hint: &str,
    clean_dest: &str,
    abs_dest: &Path,
    dest_existed_before: bool,
    project_root: &Path,
    cfg: &AppConfig,
    max_extract_bytes: u64,
    control: &TransferControl,
    on_before_extract_paths: &mut B,
    on_extract_tick: &mut P,
    on_request_password: &mut PW,
) -> Result<usize, String>
where
    B: FnMut(&[String]) -> Result<(), String>,
    P: FnMut(usize, Option<usize>),
    PW: FnMut(&str, Option<&str>) -> Option<String>,
{
    let file = File::open(archive_path).map_err(|e| format!("Cannot open ZIP archive: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid ZIP archive: {e}"))?;

    let entry_count = archive.len();
    if entry_count > MAX_ARCHIVE_ENTRIES {
        return Err(format!(
            "Security: archive has {entry_count} entries (limit: {MAX_ARCHIVE_ENTRIES})."
        ));
    }

    // Pass 1: Read raw headers (works on encrypted entries without password) to validate paths and detect encryption
    let mut planned_rel_paths = Vec::new();
    let mut first_encrypted_idx: Option<usize> = None;
    let mut probe_candidate: Option<(usize, u64)> = None;

    for i in 0..entry_count {
        let raw_entry = archive
            .by_index_raw(i)
            .map_err(|e| format!("Corrupt ZIP entry #{i}: {e}"))?;
        let inner_rel = sanitize_archive_entry_path(raw_entry.name())?;
        let full_rel = join_rel_posix(clean_dest, &inner_rel);
        resolve_safe_path(project_root, &full_rel, cfg)?;
        if !raw_entry.is_dir() {
            planned_rel_paths.push(full_rel);
            if raw_entry.encrypted() {
                if first_encrypted_idx.is_none() {
                    first_encrypted_idx = Some(i);
                }
                let sz = raw_entry.size();
                if sz > 0 && probe_candidate.is_none_or(|(_, best)| sz < best) {
                    probe_candidate = Some((i, sz));
                }
            }
        }
    }

    // Probe the smallest non-empty encrypted entry (up to 1 MB) so ZipCrypto CRC32 and AES HMAC verify before disk writes.
    let mut password: Option<String> = None;
    if let Some(enc_idx) = probe_candidate.map(|(i, _)| i).or(first_encrypted_idx) {
        let mut last_err: Option<String> = None;
        loop {
            if control.is_cancelled() {
                return Err("Extraction cancelled by user.".into());
            }
            let Some(candidate) = on_request_password(name_hint, last_err.as_deref()) else {
                return Err("Extraction cancelled (password required for encrypted ZIP).".into());
            };
            match archive.by_index_decrypt(enc_idx, candidate.as_bytes()) {
                Ok(mut probe) => {
                    let mut sink = [0u8; 8192];
                    let mut read_total = 0usize;
                    let max_probe = 1024 * 1024;
                    let mut probe_ok = true;
                    loop {
                        match probe.read(&mut sink) {
                            Ok(0) => break,
                            Ok(n) => {
                                read_total += n;
                                if read_total >= max_probe {
                                    break;
                                }
                            }
                            Err(_) => {
                                probe_ok = false;
                                break;
                            }
                        }
                    }
                    if probe_ok {
                        password = Some(candidate);
                        break;
                    }
                    last_err = Some("Incorrect password or corrupted encrypted entry.".into());
                }
                Err(ZipError::InvalidPassword) => {
                    last_err = Some("Incorrect password — please try again.".into());
                }
                Err(e) => {
                    return Err(format!("Cannot decrypt ZIP archive: {e}"));
                }
            }
        }
    }

    if dest_existed_before && !planned_rel_paths.is_empty() {
        on_before_extract_paths(&planned_rel_paths)?;
    }

    fs::create_dir_all(abs_dest).map_err(|e| format!("Failed creating extraction folder: {e}"))?;

    // Pass 2: Extract entries safely with Zip Bomb protection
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

        let is_encrypted = archive
            .by_index_raw(i)
            .map(|r| r.encrypted())
            .unwrap_or(false);

        let mut entry = if is_encrypted {
            let pw = password.as_deref().unwrap_or("");
            archive
                .by_index_decrypt(i, pw.as_bytes())
                .map_err(|e| format!("Failed decrypting ZIP entry #{i}: {e}"))?
        } else {
            archive
                .by_index(i)
                .map_err(|e| format!("Failed reading ZIP entry #{i}: {e}"))?
        };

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
        copy_bounded(
            &mut entry,
            &mut out_f,
            &mut total_written,
            max_extract_bytes,
        )?;

        files_done += 1;
        if files_done.is_multiple_of(10) || files_done == planned_rel_paths.len() {
            on_extract_tick(files_done, total_files);
        }
    }

    Ok(files_done)
}

#[allow(clippy::too_many_arguments)]
fn extract_targz_safe<B, P>(
    archive_path: &Path,
    clean_dest: &str,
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
    let planned_rel_paths = {
        let file =
            File::open(archive_path).map_err(|e| format!("Cannot open tar.gz archive: {e}"))?;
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

    fs::create_dir_all(abs_dest).map_err(|e| format!("Failed creating extraction folder: {e}"))?;

    let file =
        File::open(archive_path).map_err(|e| format!("Cannot re-open tar.gz archive: {e}"))?;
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
            copy_bounded(
                &mut entry,
                &mut out_f,
                &mut total_written,
                max_extract_bytes,
            )?;

            files_done += 1;
            if files_done.is_multiple_of(10) || files_done == planned_rel_paths.len() {
                on_extract_tick(files_done, total_files);
            }
        }
    }

    Ok(files_done)
}

/// Compresses a local file or directory into a `.zip` or `.tar.gz`/`.tgz` archive atomically.
pub fn compress_to_archive(
    src_abs: &Path,
    dst_abs: &Path,
    rel_dst: &str,
    cfg: &AppConfig,
) -> Result<ArchiveCompressOutcome, String> {
    let kind = detect_kind_by_name(rel_dst)?;
    if !src_abs.exists() {
        return Err(format!("Source '{}' does not exist.", src_abs.display()));
    }
    if let Some(parent) = dst_abs.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create output folder: {e}"))?;
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let temp_path =
        dst_abs.with_file_name(format!(".aipatch_zip_{}_{}.tmp", std::process::id(), stamp));

    let mut files_to_pack: Vec<(PathBuf, String)> = Vec::new();
    let skip_dst_key = crate::config::normalize_project_key(dst_abs);
    let skip_tmp_key = crate::config::normalize_project_key(&temp_path);

    if src_abs.is_file() {
        let name = src_abs
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        files_to_pack.push((src_abs.to_path_buf(), name));
    } else {
        collect_files_for_archive(
            src_abs,
            src_abs,
            cfg,
            &skip_dst_key,
            &skip_tmp_key,
            &mut files_to_pack,
        )?;
    }

    let write_res = match kind {
        ArchiveKind::Zip => write_zip_file(&temp_path, &files_to_pack),
        ArchiveKind::TarGz => write_targz_file(&temp_path, &files_to_pack),
    };

    if let Err(e) = write_res {
        let _ = fs::remove_file(&temp_path);
        return Err(e);
    }

    let bytes_written = fs::metadata(&temp_path).map(|m| m.len()).unwrap_or(0);
    if dst_abs.exists() {
        let _ = fs::remove_file(dst_abs);
    }
    if fs::rename(&temp_path, dst_abs).is_err() {
        fs::copy(&temp_path, dst_abs).map_err(|e| {
            let _ = fs::remove_file(&temp_path);
            format!("Failed moving archive into place: {e}")
        })?;
        let _ = fs::remove_file(&temp_path);
    }

    Ok(ArchiveCompressOutcome {
        summary_note: format!(
            "Compressed {} file(s) into '{}' ({} bytes)",
            files_to_pack.len(),
            rel_dst,
            bytes_written
        ),
    })
}

fn collect_files_for_archive(
    root: &Path,
    dir: &Path,
    cfg: &AppConfig,
    skip_dst_key: &str,
    skip_tmp_key: &str,
    out: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed reading directory '{}': {e}", dir.display()))?;

    for entry in entries.flatten() {
        if out.len() >= MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "Archive limit reached ({MAX_ARCHIVE_ENTRIES} files)."
            ));
        }
        let path = entry.path();
        if cfg.is_internal_data_path(&path) {
            continue;
        }
        let key = crate::config::normalize_project_key(&path);
        if key == skip_dst_key || key == skip_tmp_key {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_files_for_archive(root, &path, cfg, skip_dst_key, skip_tmp_key, out)?;
        } else if ft.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_posix = rel.to_string_lossy().replace('\\', "/");
                out.push((path, rel_posix));
            }
        }
    }
    Ok(())
}

fn write_zip_file(temp_path: &Path, files: &[(PathBuf, String)]) -> Result<(), String> {
    let out_f =
        File::create(temp_path).map_err(|e| format!("Cannot create temporary ZIP file: {e}"))?;
    let mut zw = zip::ZipWriter::new(out_f);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    for (abs, rel) in files {
        zw.start_file(rel, opts)
            .map_err(|e| format!("Failed adding '{rel}' to ZIP: {e}"))?;
        let mut src = File::open(abs).map_err(|e| format!("Cannot read '{rel}': {e}"))?;
        std::io::copy(&mut src, &mut zw)
            .map_err(|e| format!("Failed writing '{rel}' to ZIP: {e}"))?;
    }
    zw.finish()
        .map_err(|e| format!("Failed finalizing ZIP archive: {e}"))?;
    Ok(())
}

fn write_targz_file(temp_path: &Path, files: &[(PathBuf, String)]) -> Result<(), String> {
    let out_f =
        File::create(temp_path).map_err(|e| format!("Cannot create temporary tar.gz file: {e}"))?;
    let enc = GzEncoder::new(out_f, Compression::default());
    let mut builder = tar::Builder::new(enc);

    for (abs, rel) in files {
        builder
            .append_path_with_name(abs, rel)
            .map_err(|e| format!("Failed adding '{rel}' to tar.gz: {e}"))?;
    }
    let enc = builder
        .into_inner()
        .map_err(|e| format!("Failed finalizing tar archive: {e}"))?;
    enc.finish()
        .map_err(|e| format!("Failed finalizing gzip stream: {e}"))?;
    Ok(())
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

fn join_rel_posix(base: &str, inner: &str) -> String {
    if base.is_empty() {
        inner.to_string()
    } else if inner.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{inner}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_zip_slip_paths() {
        assert_eq!(
            sanitize_archive_entry_path("sub/file.txt").unwrap(),
            "sub/file.txt"
        );
        assert!(sanitize_archive_entry_path("../../evil.txt").is_err());
        assert!(sanitize_archive_entry_path("/etc/passwd").is_err());
        assert!(sanitize_archive_entry_path("C:\\evil.exe").is_err());
    }

    #[test]
    fn compresses_and_extracts_zip_and_targz_roundtrip() {
        let base = std::env::temp_dir().join(format!("aipatch_arch_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj = base.join("proj");
        let src_dir = proj.join("src_data");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        fs::write(src_dir.join("a.txt"), "alpha").unwrap();
        fs::write(src_dir.join("sub/b.txt"), "beta").unwrap();

        let cfg = AppConfig::default();
        let ctrl = TransferControl::default();

        // ZIP roundtrip
        let zip_out = proj.join("bundle.zip");
        compress_to_archive(&src_dir, &zip_out, "bundle.zip", &cfg).unwrap();
        assert!(zip_out.is_file());

        let unzip_dest = proj.join("out_zip");
        let count = extract_archive_safe(
            &zip_out,
            "bundle.zip",
            "out_zip",
            &unzip_dest,
            false,
            &proj,
            &cfg,
            10 * 1024 * 1024,
            &ctrl,
            &mut |_| Ok(()),
            &mut |_, _| {},
            &mut |_, _| None,
        )
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(
            fs::read_to_string(unzip_dest.join("sub/b.txt")).unwrap(),
            "beta"
        );

        // tar.gz roundtrip
        let tgz_out = proj.join("bundle.tar.gz");
        compress_to_archive(&src_dir, &tgz_out, "bundle.tar.gz", &cfg).unwrap();
        assert!(tgz_out.is_file());

        let untgz_dest = proj.join("out_tgz");
        let count2 = extract_archive_safe(
            &tgz_out,
            "bundle.tar.gz",
            "out_tgz",
            &untgz_dest,
            false,
            &proj,
            &cfg,
            10 * 1024 * 1024,
            &ctrl,
            &mut |_| Ok(()),
            &mut |_, _| {},
            &mut |_, _| None,
        )
        .unwrap();
        assert_eq!(count2, 2);
        assert_eq!(
            fs::read_to_string(untgz_dest.join("a.txt")).unwrap(),
            "alpha"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
