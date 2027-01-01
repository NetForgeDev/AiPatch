use crate::config::ProxyConfig;
use crate::core::net;
use crate::core::sha256;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::fs;
use std::io::{Read, Write};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

// GitHub repository coordinates used for self-updates and prompt updates
pub const GITHUB_OWNER: &str = "NetForgeDev";
pub const GITHUB_REPO: &str = "AiPatch";

pub fn github_repo_url() -> String {
    format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}")
}

fn github_latest_release_api() -> String {
    format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest")
}

fn github_releases_list_api() -> String {
    format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases?per_page=20")
}

fn github_prompt_raw_url() -> String {
    format!("https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/main/PROMPT.md")
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub notes: String,
    pub html_url: String,
    pub prerelease: bool,
    pub exe_download_url: Option<String>,
    pub exe_asset_name: Option<String>,
    pub installer_download_url: Option<String>,
    pub installer_asset_name: Option<String>,
    pub sha256sums_url: Option<String>,
}

/// Returns a readable label for the active OS & architecture (shown in About & Updates).
pub fn current_platform_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows x64"
    } else if cfg!(target_os = "linux") {
        "Linux x64"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macOS Apple Silicon"
    } else if cfg!(target_os = "macos") {
        "macOS Intel"
    } else {
        std::env::consts::OS
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// Silently removes any leftover .old executable from a previous in-place update on startup
pub fn cleanup_old_exe() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old_path = with_appended_ext(&exe, "old");
    if !old_path.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..12 {
            if fs::remove_file(&old_path).is_ok() || !old_path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

fn with_appended_ext(path: &std::path::Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".");
    os.push(suffix);
    PathBuf::from(os)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreId {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreId {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (PreId::Numeric(a), PreId::Numeric(b)) => a.cmp(b),
            (PreId::Numeric(_), PreId::AlphaNum(_)) => Ordering::Less,
            (PreId::AlphaNum(_), PreId::Numeric(_)) => Ordering::Greater,
            (PreId::AlphaNum(a), PreId::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreId {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(s: &str) -> (u64, u64, u64, Option<Vec<PreId>>) {
    let clean = s.trim().trim_start_matches('v').trim_start_matches('V');
    let without_build = clean.split('+').next().unwrap_or(clean);
    let (core, pre_raw) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);

    let pre = pre_raw.filter(|p| !p.trim().is_empty()).map(|p| {
        p.split('.')
            .map(|tok| {
                let t = tok.trim();
                if let Ok(n) = t.parse::<u64>() {
                    PreId::Numeric(n)
                } else {
                    PreId::AlphaNum(t.to_ascii_lowercase())
                }
            })
            .collect()
    });
    (major, minor, patch, pre)
}

fn cmp_semver(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (ma1, mi1, p1, pre1) = parse_semver(a);
    let (ma2, mi2, p2, pre2) = parse_semver(b);
    match (ma1, mi1, p1).cmp(&(ma2, mi2, p2)) {
        Ordering::Equal => match (&pre1, &pre2) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(x), Some(y)) => {
                for (ix, iy) in x.iter().zip(y.iter()) {
                    match ix.cmp(iy) {
                        Ordering::Equal => continue,
                        ord => return ord,
                    }
                }
                x.len().cmp(&y.len())
            }
        },
        ord => ord,
    }
}

/// Returns true if a version string contains a SemVer pre-release tag (e.g. `2.7.0-beta.1`).
pub fn is_prerelease_version(version: &str) -> bool {
    parse_semver(version).3.is_some()
}

/// Full SemVer 2.0 comparison supporting pre-releases (`2.7.0 > 2.7.0-rc.1 > 2.7.0-beta.2 > 2.7.0-beta.1`).
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    cmp_semver(latest, current) == std::cmp::Ordering::Greater
}

fn release_to_info(rel: GhRelease) -> ReleaseInfo {
    let (exe_pair, installer_pair) = select_platform_assets(&rel.assets);
    let sha256sums_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone());

    ReleaseInfo {
        prerelease: rel.prerelease || is_prerelease_version(&rel.tag_name),
        version: rel.tag_name,
        notes: rel
            .body
            .unwrap_or_else(|| "No release notes provided.".into()),
        html_url: rel.html_url,
        exe_download_url: exe_pair.as_ref().map(|(u, _)| u.clone()),
        exe_asset_name: exe_pair.map(|(_, n)| n),
        installer_download_url: installer_pair.as_ref().map(|(u, _)| u.clone()),
        installer_asset_name: installer_pair.map(|(_, n)| n),
        sha256sums_url,
    }
}

/// Checks GitHub Releases for a newer version of AiPatch.
/// Pre-releases are included when opted in OR when already running a pre-release build
/// so testers smoothly progress from beta/rc to the final stable release.
pub fn check_app_update(
    proxy: &ProxyConfig,
    include_prereleases: bool,
) -> Result<Option<ReleaseInfo>, String> {
    let agent = net::build_http_agent(proxy, 12)?;
    let use_prereleases = include_prereleases || is_prerelease_version(APP_VERSION);
    let url = if use_prereleases {
        github_releases_list_api()
    } else {
        github_latest_release_api()
    };

    let body = agent
        .get(&url)
        .header("User-Agent", &format!("AiPatch/{APP_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| net::sanitize_error_text(&format!("GitHub check failed: {e}"), proxy))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed reading GitHub response: {e}"))?;

    if !use_prereleases {
        let rel: GhRelease =
            serde_json::from_str(&body).map_err(|e| format!("Invalid GitHub JSON: {e}"))?;
        if rel.draft || rel.prerelease || !is_newer_version(&rel.tag_name, APP_VERSION) {
            return Ok(None);
        }
        return Ok(Some(release_to_info(rel)));
    }

    let releases: Vec<GhRelease> =
        serde_json::from_str(&body).map_err(|e| format!("Invalid GitHub JSON: {e}"))?;
    let best = releases
        .into_iter()
        .filter(|r| !r.draft)
        .max_by(|a, b| cmp_semver(&a.tag_name, &b.tag_name));

    match best {
        Some(rel) if is_newer_version(&rel.tag_name, APP_VERSION) => Ok(Some(release_to_info(rel))),
        _ => Ok(None),
    }
}

type AssetRef = Option<(String, String)>;

fn select_platform_assets(assets: &[GhAsset]) -> (AssetRef, AssetRef) {
    let pair = |a: &GhAsset| (a.browser_download_url.clone(), a.name.clone());
    if cfg!(target_os = "windows") {
        let is_installer = |name: &str| {
            let lc = name.to_lowercase();
            lc.ends_with(".exe") && (lc.contains("setup") || lc.contains("installer"))
        };
        let portable = assets
            .iter()
            .find(|a| {
                let lc = a.name.to_lowercase();
                lc.ends_with(".exe") && lc.contains("portable")
            })
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_lowercase().ends_with(".exe") && !is_installer(&a.name))
            })
            .map(pair);
        let installer = assets.iter().find(|a| is_installer(&a.name)).map(pair);
        (portable, installer)
    } else if cfg!(target_os = "linux") {
        let linux_pkg = assets
            .iter()
            .find(|a| {
                let lc = a.name.to_lowercase();
                lc.contains("linux") && (lc.ends_with(".tar.gz") || lc.ends_with(".tgz"))
            })
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_lowercase().contains("linux"))
            })
            .map(pair);
        (linux_pkg, None)
    } else if cfg!(target_os = "macos") {
        let arch_hint = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let mac_pkg = assets
            .iter()
            .find(|a| {
                let lc = a.name.to_lowercase();
                lc.contains("macos") && lc.contains(arch_hint)
            })
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_lowercase().contains("macos"))
            })
            .map(pair);
        (mac_pkg, None)
    } else {
        (None, None)
    }
}

/// Parses a `SHA256SUMS.txt` file and returns the expected lowercase hex digest for `asset_name`.
pub fn parse_sha256sums_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        let clean_name = name.trim_start_matches('*');
        if clean_name.eq_ignore_ascii_case(asset_name)
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_lowercase());
        }
    }
    None
}

fn verify_asset_sha256(
    file_path: &std::path::Path,
    asset_name: Option<&str>,
    sha256sums_url: Option<&str>,
    proxy: &ProxyConfig,
) -> Result<(), String> {
    let (Some(name), Some(sums_url)) = (asset_name, sha256sums_url) else {
        return Ok(());
    };
    let agent = net::build_http_agent(proxy, 15)?;
    let sums_text = agent
        .get(sums_url)
        .header("User-Agent", &format!("AiPatch/{APP_VERSION}"))
        .call()
        .map_err(|e| {
            net::sanitize_error_text(&format!("Failed to download SHA256SUMS.txt: {e}"), proxy)
        })?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed reading SHA256SUMS.txt: {e}"))?;

    let Some(expected) = parse_sha256sums_for_asset(&sums_text, name) else {
        let _ = fs::remove_file(file_path);
        return Err(format!(
            "SHA256SUMS.txt does not contain a checksum entry for '{name}' (aborted safely)."
        ));
    };
    let actual = sha256::sha256_file_hex(file_path)
        .map_err(|e| format!("Failed computing SHA-256 checksum: {e}"))?;
    if actual != expected {
        let _ = fs::remove_file(file_path);
        return Err(format!(
            "SHA-256 checksum mismatch for '{name}' (aborted safely).\nExpected: {expected}\nActual:   {actual}"
        ));
    }
    Ok(())
}

fn stream_download_to_file<F>(
    download_url: &str,
    dest_path: &std::path::Path,
    proxy: &ProxyConfig,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let agent = net::build_http_agent(proxy, 180)?;
    let resp = agent
        .get(download_url)
        .header("User-Agent", &format!("AiPatch/{APP_VERSION}"))
        .call()
        .map_err(|e| net::sanitize_error_text(&format!("Download failed: {e}"), proxy))?;

    let total_bytes = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());

    let mut reader = resp.into_body().into_reader();
    let mut out_file = fs::File::create(dest_path)
        .map_err(|e| format!("Cannot create temporary update file: {e}"))?;
    let mut buf = [0u8; 32 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_reported: u64 = 0;
    on_progress(0, total_bytes);

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Failed while downloading update: {e}"))?;
        if n == 0 {
            break;
        }
        out_file
            .write_all(&buf[..n])
            .map_err(|e| format!("Failed writing update file: {e}"))?;
        downloaded += n as u64;
        if downloaded.saturating_sub(last_reported) >= 64 * 1024
            || total_bytes.is_some_and(|t| downloaded >= t)
        {
            on_progress(downloaded, total_bytes);
            last_reported = downloaded;
        }
    }
    on_progress(downloaded, total_bytes);
    Ok(())
}

#[cfg(windows)]
fn download_verified_pe<F>(
    download_url: &str,
    dest_path: &std::path::Path,
    proxy: &ProxyConfig,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    stream_download_to_file(download_url, dest_path, proxy, on_progress)?;

    let meta = fs::metadata(dest_path).map_err(|e| format!("Cannot verify update file: {e}"))?;
    let mut magic = [0u8; 2];
    let mut f =
        fs::File::open(dest_path).map_err(|e| format!("Cannot read downloaded file: {e}"))?;
    let n = f.read(&mut magic).unwrap_or(0);
    if meta.len() < 100_000 || n < 2 || &magic != b"MZ" {
        let _ = fs::remove_file(dest_path);
        return Err("Downloaded file is not a valid Windows executable (aborted safely).".into());
    }
    Ok(())
}

/// Atomically swaps the running binary with rollback on error, then relaunches the new binary.
fn swap_and_relaunch(
    current_exe: &std::path::Path,
    new_bin: &std::path::Path,
    old_bin: &std::path::Path,
) -> Result<(), String> {
    let _ = fs::remove_file(old_bin);
    fs::rename(current_exe, old_bin).map_err(|e| {
        let _ = fs::remove_file(new_bin);
        format!("Cannot replace running executable (permission issue?): {e}")
    })?;
    if let Err(e) = fs::rename(new_bin, current_exe) {
        let _ = fs::rename(old_bin, current_exe);
        let _ = fs::remove_file(new_bin);
        return Err(format!("Failed to finalize update: {e}"));
    }
    Command::new(current_exe)
        .spawn()
        .map_err(|e| format!("Updated successfully, but failed to relaunch automatically: {e}"))?;
    Ok(())
}

/// Downloads with live progress callback, verifies SHA-256 (when available) and executable magic, swaps in place, and relaunches.
pub fn download_and_replace_exe<F>(
    download_url: &str,
    asset_name: Option<&str>,
    sha256sums_url: Option<&str>,
    proxy: &ProxyConfig,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    #[cfg(windows)]
    {
        let current_exe = std::env::current_exe()
            .map_err(|e| format!("Cannot locate current executable: {e}"))?;
        let new_exe = with_appended_ext(&current_exe, "new");
        let old_exe = with_appended_ext(&current_exe, "old");
        download_verified_pe(download_url, &new_exe, proxy, &mut on_progress)?;
        verify_asset_sha256(&new_exe, asset_name, sha256sums_url, proxy)?;
        swap_and_relaunch(&current_exe, &new_exe, &old_exe)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        download_and_replace_unix(
            download_url,
            asset_name,
            sha256sums_url,
            proxy,
            &mut on_progress,
        )
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn download_and_replace_unix<F>(
    download_url: &str,
    asset_name: Option<&str>,
    sha256sums_url: Option<&str>,
    proxy: &ProxyConfig,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Cannot locate current executable: {e}"))?;
    let archive_path = with_appended_ext(&current_exe, "tar.gz");
    let new_bin = with_appended_ext(&current_exe, "new");
    let old_bin = with_appended_ext(&current_exe, "old");

    stream_download_to_file(download_url, &archive_path, proxy, on_progress)?;
    verify_asset_sha256(&archive_path, asset_name, sha256sums_url, proxy)?;

    let extract_res = (|| -> Result<(), String> {
        let f = fs::File::open(&archive_path)
            .map_err(|e| format!("Cannot open downloaded update archive: {e}"))?;
        let dec = GzDecoder::new(f);
        let mut tar = tar::Archive::new(dec);
        let mut found = false;

        for entry_res in tar
            .entries()
            .map_err(|e| format!("Invalid update archive: {e}"))?
        {
            let mut entry = entry_res.map_err(|e| format!("Corrupt update entry: {e}"))?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry
                .path()
                .map_err(|e| format!("Invalid archive path: {e}"))?;
            let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if fname.eq_ignore_ascii_case("AiPatch") {
                let mut out = fs::File::create(&new_bin)
                    .map_err(|e| format!("Cannot write extracted binary: {e}"))?;
                std::io::copy(&mut entry, &mut out)
                    .map_err(|e| format!("Failed extracting binary: {e}"))?;
                found = true;
                break;
            }
        }

        if !found {
            return Err("Update archive did not contain an AiPatch executable.".into());
        }

        let meta =
            fs::metadata(&new_bin).map_err(|e| format!("Cannot verify update binary: {e}"))?;
        let mut magic = [0u8; 4];
        let mut bf =
            fs::File::open(&new_bin).map_err(|e| format!("Cannot read update binary: {e}"))?;
        let n = bf.read(&mut magic).unwrap_or(0);
        let valid_magic = if cfg!(target_os = "linux") {
            n == 4 && magic == [0x7F, b'E', b'L', b'F']
        } else {
            // Mach-O 64-bit / Universal (little or big endian)
            n == 4
                && matches!(
                    magic,
                    [0xCF, 0xFA, 0xED, 0xFE]
                        | [0xFE, 0xED, 0xFA, 0xCF]
                        | [0xCA, 0xFE, 0xBA, 0xBE]
                        | [0xBE, 0xBA, 0xFE, 0xCA]
                )
        };
        if meta.len() < 100_000 || !valid_magic {
            return Err(
                "Downloaded binary is not a valid native executable (aborted safely).".into(),
            );
        }

        let mut perms = meta.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&new_bin, perms)
            .map_err(|e| format!("Failed to mark binary executable: {e}"))?;
        Ok(())
    })();

    let _ = fs::remove_file(&archive_path);
    if let Err(e) = extract_res {
        let _ = fs::remove_file(&new_bin);
        return Err(e);
    }

    swap_and_relaunch(&current_exe, &new_bin, &old_bin)
}

/// Downloads `AiPatch-Setup.exe` into `%TEMP%` and launches a silent upgrade that relaunches AiPatch afterward.
/// Used automatically when AiPatch is installed in a protected folder (e.g. `C:\Program Files\AiPatch`).
pub fn download_and_run_installer<F>(
    download_url: &str,
    asset_name: Option<&str>,
    sha256sums_url: Option<&str>,
    proxy: &ProxyConfig,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    #[cfg(windows)]
    {
        let temp_setup =
            std::env::temp_dir().join(format!("AiPatch-Setup-{}.exe", std::process::id()));
        download_verified_pe(download_url, &temp_setup, proxy, &mut on_progress)?;
        verify_asset_sha256(&temp_setup, asset_name, sha256sums_url, proxy)?;

        let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let file: Vec<u16> = temp_setup
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let params: Vec<u16> = "/SILENT /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS /relaunch=1"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let res = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                std::ptr::null(),
                1,
            )
        };
        if res <= 32 {
            return Err("Installer launch was cancelled or blocked by Windows UAC.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (download_url, asset_name, sha256sums_url, proxy);
        on_progress(0, None);
        Err("Windows installer updates are only supported on Windows.".into())
    }
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: isize,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

/// Checks GitHub (PROMPT.md on main) for an updated Magic System Prompt
pub fn check_prompt_update(
    current_prompt: &str,
    proxy: &ProxyConfig,
) -> Result<Option<String>, String> {
    let agent = net::build_http_agent(proxy, 12)?;
    let remote = agent
        .get(&github_prompt_raw_url())
        .header("User-Agent", &format!("AiPatch/{APP_VERSION}"))
        .call()
        .map_err(|e| {
            net::sanitize_error_text(
                &format!("Failed to fetch PROMPT.md from GitHub: {e}"),
                proxy,
            )
        })?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed to read PROMPT.md: {e}"))?;

    let remote_norm = remote.replace("\r\n", "\n").trim().to_string();
    let current_norm = current_prompt.replace("\r\n", "\n").trim().to_string();

    if !remote_norm.contains("@@NEW") || !remote_norm.contains("@@EDIT") {
        return Err("Remote PROMPT.md does not look like a valid AiPatch prompt.".into());
    }

    if remote_norm == current_norm {
        Ok(None)
    } else {
        Ok(Some(remote_norm))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sha256sums_for_matching_asset() {
        let sample = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  AiPatch-Windows-x64-Portable.exe\n";
        assert_eq!(
            parse_sha256sums_for_asset(sample, "AiPatch-Windows-x64-Portable.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(parse_sha256sums_for_asset(sample, "missing.exe").is_none());
    }

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("v1.0.1", "1.0.0"));
        assert!(is_newer_version("v1.2.0", "1.0.9"));
        assert!(is_newer_version("2.0.0", "1.9.9"));
        assert!(!is_newer_version("v1.0.0", "1.0.0"));
        assert!(!is_newer_version("v0.9.9", "1.0.0"));
    }

    #[test]
    fn semver_prerelease_ordering_works() {
        assert!(is_prerelease_version("2.7.0-beta.1"));
        assert!(!is_prerelease_version("2.7.0"));
        assert!(is_newer_version("v2.7.0-beta.1", "2.6.9"));
        assert!(is_newer_version("v2.7.0-beta.2", "2.7.0-beta.1"));
        assert!(is_newer_version("v2.7.0-beta.10", "2.7.0-beta.2"));
        assert!(is_newer_version("v2.7.0-rc.1", "2.7.0-beta.10"));
        assert!(is_newer_version("v2.7.0", "2.7.0-rc.1"));
        assert!(!is_newer_version("v2.7.0-beta.1", "2.7.0"));
        assert!(!is_newer_version("v2.6.9", "2.7.0-beta.1"));
        assert!(!is_newer_version("v2.7.0-beta.1", "2.7.0-beta.1"));
    }
}
