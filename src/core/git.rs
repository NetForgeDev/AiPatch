use crate::config::ProxyConfig;
use crate::core::net;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct CloneRequest {
    pub url: String,
    pub parent_dir: PathBuf,
    pub folder_name: String,
    pub branch: String,
    pub shallow: bool,
}

fn git_command() -> Command {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("git");
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        Command::new("git")
    }
}

/// Checks whether `git` is installed and accessible in PATH (without flashing a console window)
pub fn is_git_installed() -> bool {
    git_command()
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Validates and normalizes any Git URL (GitHub, GitLab, Bitbucket, Codeberg, Gitea, SSH, or `owner/repo` shorthand)
pub fn normalize_repo_url(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("Repository URL cannot be empty.".into());
    }
    if t.starts_with('-') {
        return Err("Invalid repository URL (cannot start with '-').".into());
    }
    if t.chars().any(|c| c.is_whitespace()) {
        return Err("Repository URL cannot contain whitespace.".into());
    }

    // Standard full URLs (HTTPS / HTTP / SSH / git:// / file://) or SCP-style SSH (git@host:user/repo)
    if t.contains("://") || (t.contains('@') && t.contains(':')) {
        return Ok(t.to_string());
    }

    // Convenience shorthand: `owner/repo` -> GitHub HTTPS URL
    let parts: Vec<&str> = t.trim_matches('/').split('/').collect();
    if parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty() {
        let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
        return Ok(format!("https://github.com/{}/{}.git", parts[0], repo));
    }

    Err("Enter a full Git URL (https://..., git@...) or GitHub shorthand (owner/repo).".into())
}

/// Extracts a clean default directory name from any Git URL
pub fn suggest_folder_name(raw_url: &str) -> String {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let last_seg = trimmed
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .strip_suffix(".git")
        .unwrap_or_else(|| trimmed.rsplit(['/', ':']).next().unwrap_or(""));

    last_seg
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect()
}

/// Clones any Git repository into `parent_dir/folder_name` safely in a hidden process
pub fn clone_repository(req: &CloneRequest, proxy: &ProxyConfig) -> Result<PathBuf, String> {
    if !is_git_installed() {
        return Err(
            "Git is not installed or not found in PATH. Install Git from https://git-scm.com/downloads and restart AiPatch."
                .into(),
        );
    }

    let url = normalize_repo_url(&req.url)?;

    if !req.parent_dir.is_dir() {
        return Err(format!(
            "Destination folder '{}' does not exist.",
            req.parent_dir.display()
        ));
    }

    let folder = req.folder_name.trim();
    if folder.is_empty()
        || folder == "."
        || folder == ".."
        || folder.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
    {
        return Err("Invalid target folder name.".into());
    }

    let target = req.parent_dir.join(folder);
    if target.exists() {
        if !target.is_dir() {
            return Err(format!(
                "A file named '{}' already exists at destination.",
                target.display()
            ));
        }
        let is_empty = std::fs::read_dir(&target)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !is_empty {
            return Err(format!(
                "Target folder '{}' already exists and is not empty.",
                target.display()
            ));
        }
    }

    let branch = req.branch.trim();
    if branch.starts_with('-') {
        return Err("Invalid branch name.".into());
    }

    let mut cmd = git_command();
    if let Some(proxy_url) = net::proxy_url_for_tools(proxy)? {
        cmd.args(["-c", &format!("http.proxy={proxy_url}")]);
    }
    net::apply_proxy_env(&mut cmd, proxy);
    cmd.arg("clone");
    if req.shallow {
        cmd.args(["--depth", "1"]);
    }
    if !branch.is_empty() {
        cmd.args(["--branch", branch]);
    }
    cmd.arg("--").arg(&url).arg(&target);

    let output = cmd
        .output()
        .map_err(|e| format!("Failed to launch git: {e}"))?;

    if output.status.success() {
        Ok(target)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("git exited with status {}", output.status)
        } else {
            net::sanitize_error_text(&stderr, proxy)
        };
        // Clean up empty folder if git created it before failing
        let _ = remove_if_empty(&target);
        Err(format!("Git clone failed:\n{detail}"))
    }
}

fn remove_if_empty(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_urls_from_any_git_host_and_blocks_flag_injection() {
        assert_eq!(
            normalize_repo_url("https://gitlab.com/team/app.git").unwrap(),
            "https://gitlab.com/team/app.git"
        );
        assert_eq!(
            normalize_repo_url("git@bitbucket.org:org/repo.git").unwrap(),
            "git@bitbucket.org:org/repo.git"
        );
        assert_eq!(
            normalize_repo_url("NetForgeDev/AiPatch").unwrap(),
            "https://github.com/NetForgeDev/AiPatch.git"
        );
        assert!(normalize_repo_url("--upload-pack=evil").is_err());
    }

    #[test]
    fn extracts_clean_folder_names() {
        assert_eq!(
            suggest_folder_name("https://github.com/NetForgeDev/AiPatch.git"),
            "AiPatch"
        );
        assert_eq!(
            suggest_folder_name("https://gitlab.com/my-group/cool-app/"),
            "cool-app"
        );
        assert_eq!(suggest_folder_name("git@codeberg.org:u/demo.git"), "demo");
    }
}
