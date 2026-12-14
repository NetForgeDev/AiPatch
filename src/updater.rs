use serde::Deserialize;
use crate::config::ProxyConfig;
use crate::core::net;
use std::fs;
use std::io::{Read, Write};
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

fn github_prompt_raw_url() -> String {
    format!("https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/main/PROMPT.md")
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub notes: String,
    pub html_url: String,
    pub exe_download_url: Option<String>,
    pub installer_download_url: Option<String>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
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

/// Standard SemVer comparison (e.g. v1.0.1 > 1.0.0)
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    let parse = |s: &str| -> (u64, u64, u64) {
        let clean = s.trim().trim_start_matches('v').trim_start_matches('V');
        let clean = clean.split('-').next().unwrap_or(clean);
        let mut parts = clean.split('.');
        let major = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        let minor = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        let patch = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        (major, minor, patch)
    };
    parse(latest) > parse(current)
}

/// Checks GitHub Releases for a newer version of AiPatch
pub fn check_app_update(proxy: &ProxyConfig) -> Result<Option<ReleaseInfo>, String> {
    if GITHUB_OWNER == "YOUR_GITHUB_USERNAME" {
        return Err("Set your GITHUB_OWNER in src/updater.rs before checking updates.".into());
    }

    let agent = net::build_http_agent(proxy, 12)?;
    let body = agent
        .get(&github_latest_release_api())
        .header("User-Agent", &format!("AiPatch/{APP_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| net::sanitize_error_text(&format!("GitHub check failed: {e}"), proxy))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed reading GitHub response: {e}"))?;

    let rel: GhRelease =
        serde_json::from_str(&body).map_err(|e| format!("Invalid GitHub JSON: {e}"))?;

    if !is_newer_version(&rel.tag_name, APP_VERSION) {
        return Ok(None);
    }

    let is_installer = |name: &str| {
        let lc = name.to_lowercase();
        lc.ends_with(".exe") && (lc.contains("setup") || lc.contains("installer"))
    };

    let exe_download_url = rel
        .assets
        .iter()
        .find(|a| {
            let lc = a.name.to_lowercase();
            lc.ends_with(".exe") && lc.contains("portable")
        })
        .or_else(|| {
            rel.assets
                .iter()
                .find(|a| a.name.to_lowercase().ends_with(".exe") && !is_installer(&a.name))
        })
        .map(|a| a.browser_download_url.clone());

    let installer_download_url = rel
        .assets
        .iter()
        .find(|a| is_installer(&a.name))
        .map(|a| a.browser_download_url.clone());

    Ok(Some(ReleaseInfo {
        version: rel.tag_name,
        notes: rel.body.unwrap_or_else(|| "No release notes provided.".into()),
        html_url: rel.html_url,
        exe_download_url,
        installer_download_url,
    }))
}

fn download_verified_pe<F>(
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

    {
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
    }

    // Verify the downloaded payload is a valid Windows PE executable (MZ header)
    let meta = fs::metadata(dest_path).map_err(|e| format!("Cannot verify update file: {e}"))?;
    let mut magic = [0u8; 2];
    let mut f = fs::File::open(dest_path).map_err(|e| format!("Cannot read downloaded file: {e}"))?;
    let n = f.read(&mut magic).unwrap_or(0);
    if meta.len() < 100_000 || n < 2 || &magic != b"MZ" {
        let _ = fs::remove_file(dest_path);
        return Err("Downloaded file is not a valid Windows executable (aborted safely).".into());
    }
    Ok(())
}

/// Downloads with live progress callback, verifies PE magic bytes, performs a zero-.bat in-place EXE swap, and relaunches
pub fn download_and_replace_exe<F>(
    download_url: &str,
    proxy: &ProxyConfig,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Cannot locate current executable: {e}"))?;
    let new_exe = with_appended_ext(&current_exe, "new");
    let old_exe = with_appended_ext(&current_exe, "old");

    download_verified_pe(download_url, &new_exe, proxy, &mut on_progress)?;

    // Clean up any stale .old executable before swapping
    let _ = fs::remove_file(&old_exe);

    // 1. Rename the currently running executable (permitted natively on Windows)
    fs::rename(&current_exe, &old_exe).map_err(|e| {
        let _ = fs::remove_file(&new_exe);
        format!("Cannot swap running executable (permission issue?): {e}")
    })?;

    // 2. Move the verified new executable into place
    if let Err(e) = fs::rename(&new_exe, &current_exe) {
        // Roll back immediately on failure
        let _ = fs::rename(&old_exe, &current_exe);
        let _ = fs::remove_file(&new_exe);
        return Err(format!("Failed to finalize update: {e}"));
    }

    // 3. Launch the updated executable (config and backups remain untouched)
    Command::new(&current_exe)
        .spawn()
        .map_err(|e| format!("Updated successfully, but failed to relaunch automatically: {e}"))?;

    Ok(())
}

/// Downloads `AiPatch-Setup.exe` into `%TEMP%` and launches a silent upgrade that relaunches AiPatch afterward.
/// Used automatically when AiPatch is installed in a protected folder (e.g. `C:\Program Files\AiPatch`).
pub fn download_and_run_installer<F>(
    download_url: &str,
    proxy: &ProxyConfig,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let temp_setup = std::env::temp_dir().join(format!(
        "AiPatch-Setup-{}.exe",
        std::process::id()
    ));
    download_verified_pe(download_url, &temp_setup, proxy, &mut on_progress)?;

    #[cfg(windows)]
    {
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
        let _ = temp_setup;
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
    if GITHUB_OWNER == "YOUR_GITHUB_USERNAME" {
        return Err("Set your GITHUB_OWNER in src/updater.rs before checking prompt updates.".into());
    }

    let agent = net::build_http_agent(proxy, 12)?;
    let remote = agent
        .get(&github_prompt_raw_url())
        .header("User-Agent", &format!("AiPatch/{APP_VERSION}"))
        .call()
        .map_err(|e| {
            net::sanitize_error_text(&format!("Failed to fetch PROMPT.md from GitHub: {e}"), proxy)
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
    fn semver_comparison_works() {
        assert!(is_newer_version("v1.0.1", "1.0.0"));
        assert!(is_newer_version("v1.2.0", "1.0.9"));
        assert!(is_newer_version("2.0.0", "1.9.9"));
        assert!(!is_newer_version("v1.0.0", "1.0.0"));
        assert!(!is_newer_version("v0.9.9", "1.0.0"));
    }
}