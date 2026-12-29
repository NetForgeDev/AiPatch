use crate::config::AppConfig;
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BackupEntryKind {
    OriginalFile { stored_name: String },
    DidNotExist,
    OriginalDir { stored_name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub relative_path: String,
    pub kind: BackupEntryKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationRecord {
    pub badge: String, // "NEW", "EDIT", "DEL", "MOV"
    pub target: String,
    pub added_lines: usize,
    pub removed_lines: usize,
    #[serde(default)]
    pub before_preview: Option<String>,
    #[serde(default)]
    pub after_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub id: String,
    pub timestamp_secs: u64,
    #[serde(default)]
    pub formatted_time: String,
    pub project_root: String,
    pub summary: String,
    #[serde(default = "default_status")]
    pub status: String, // "APPLIED", "PARTIAL", "RESTORED"
    #[serde(default)]
    pub raw_patch: String,
    #[serde(default)]
    pub operations: Vec<OperationRecord>,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub has_shell_commands: bool,
    pub entries: Vec<BackupEntry>,
}

fn default_status() -> String {
    "APPLIED".into()
}

#[derive(Debug, Clone)]
pub struct BackupRecord {
    pub dir: PathBuf,
    pub manifest: BackupManifest,
}

pub fn backups_root(cfg: &AppConfig) -> PathBuf {
    cfg.data_dir().join("backups")
}

/// Formats a Unix timestamp into human-readable local date and time
pub fn format_timestamp(secs: u64) -> String {
    if let Some(dt) = Local.timestamp_opt(secs as i64, 0).single() {
        dt.format("%Y-%m-%d  %H:%M:%S").to_string()
    } else {
        secs.to_string()
    }
}

/// Creates a full snapshot containing touched files, raw AI patch text, and before/after previews
pub fn create_snapshot(
    cfg: &AppConfig,
    project_root: &Path,
    touched_relative_paths: &[String],
    summary: String,
    raw_patch: String,
    operations: Vec<OperationRecord>,
    has_shell_commands: bool,
) -> Result<BackupRecord, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let id = format!("{}_{:03}", now.as_secs(), now.subsec_millis());
    let snap_dir = backups_root(cfg).join(&id);
    let files_dir = snap_dir.join("files");
    fs::create_dir_all(&files_dir)
        .map_err(|e| format!("Failed to create backup dir: {e}"))?;

    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for (idx, rel) in touched_relative_paths.iter().enumerate() {
        if !seen.insert(rel.clone()) {
            continue;
        }
        let abs = project_root.join(rel);
        if !abs.exists() {
            entries.push(BackupEntry {
                relative_path: rel.clone(),
                kind: BackupEntryKind::DidNotExist,
            });
        } else if abs.is_file() {
            let stored_name = format!("f_{idx}.bak");
            fs::copy(&abs, files_dir.join(&stored_name))
                .map_err(|e| format!("Failed to backup file '{rel}': {e}"))?;
            entries.push(BackupEntry {
                relative_path: rel.clone(),
                kind: BackupEntryKind::OriginalFile { stored_name },
            });
        } else if abs.is_dir() {
            let stored_name = format!("d_{idx}");
            copy_dir_recursive(&abs, &files_dir.join(&stored_name))
                .map_err(|e| format!("Failed to backup dir '{rel}': {e}"))?;
            entries.push(BackupEntry {
                relative_path: rel.clone(),
                kind: BackupEntryKind::OriginalDir { stored_name },
            });
        }
    }

    let manifest = BackupManifest {
        id,
        timestamp_secs: now.as_secs(),
        formatted_time: Local::now().format("%Y-%m-%d  %H:%M:%S").to_string(),
        project_root: project_root.to_string_lossy().to_string(),
        summary,
        status: "APPLIED".into(),
        raw_patch,
        operations,
        errors: Vec::new(),
        has_shell_commands,
        entries,
    };

    write_manifest(&snap_dir, &manifest)?;
    prune_old_backups(cfg, project_root);

    Ok(BackupRecord {
        dir: snap_dir,
        manifest,
    })
}

/// Updates a snapshot's persisted status (e.g. PARTIAL or RESTORED)
pub fn update_snapshot_status(
    record: &mut BackupRecord,
    status: &str,
    errors: Vec<String>,
) -> Result<(), String> {
    record.manifest.status = status.to_string();
    if !errors.is_empty() {
        record.manifest.errors = errors;
    }
    write_manifest(&record.dir, &record.manifest)
}

/// Persists updated operation details (e.g. download size or shell output) and final status.
pub fn update_snapshot_after_apply(
    record: &mut BackupRecord,
    status: &str,
    errors: Vec<String>,
    operations: Vec<OperationRecord>,
) -> Result<(), String> {
    record.manifest.status = status.to_string();
    record.manifest.errors = errors;
    record.manifest.operations = operations;
    write_manifest(&record.dir, &record.manifest)
}

/// Appends newly discovered file paths (e.g. archive members extracted into an existing folder)
/// to an active snapshot before those paths are overwritten on disk.
pub fn append_paths_to_snapshot(
    record: &mut BackupRecord,
    extra_relative_paths: &[String],
) -> Result<(), String> {
    let project_root = PathBuf::from(&record.manifest.project_root);
    let files_dir = record.dir.join("files");
    fs::create_dir_all(&files_dir)
        .map_err(|e| format!("Failed to prepare snapshot files dir: {e}"))?;

    let mut existing: std::collections::HashSet<String> = record
        .manifest
        .entries
        .iter()
        .map(|e| e.relative_path.replace('\\', "/").to_lowercase())
        .collect();

    let mut next_idx = record.manifest.entries.len();
    let mut changed = false;

    for raw_rel in extra_relative_paths {
        let rel = raw_rel.replace('\\', "/");
        let abs = project_root.join(&rel);
        if !abs.exists() {
            let target_rel = highest_nonexistent_rel_path(&project_root, &rel);
            if existing.insert(target_rel.to_lowercase()) {
                record.manifest.entries.push(BackupEntry {
                    relative_path: target_rel,
                    kind: BackupEntryKind::DidNotExist,
                });
                changed = true;
            }
        } else if abs.is_file() && existing.insert(rel.to_lowercase()) {
            let stored_name = format!("f_ext_{next_idx}.bak");
            fs::copy(&abs, files_dir.join(&stored_name))
                .map_err(|e| format!("Failed to backup extracted target '{rel}': {e}"))?;
            record.manifest.entries.push(BackupEntry {
                relative_path: rel,
                kind: BackupEntryKind::OriginalFile { stored_name },
            });
            next_idx += 1;
            changed = true;
        }
    }

    if changed {
        write_manifest(&record.dir, &record.manifest)?;
    }
    Ok(())
}

/// Finds the highest non-existent path component under `project_root` so Undo removes newly created parent subfolders cleanly.
fn highest_nonexistent_rel_path(project_root: &Path, rel_path: &str) -> String {
    let norm = rel_path.replace('\\', "/");
    let mut built = String::new();
    for part in norm.split('/').filter(|s| !s.is_empty()) {
        if !built.is_empty() {
            built.push('/');
        }
        built.push_str(part);
        if !project_root.join(&built).exists() {
            return built;
        }
    }
    norm
}

fn write_manifest(snap_dir: &Path, manifest: &BackupManifest) -> Result<(), String> {
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("Failed to serialize backup manifest: {e}"))?;
    fs::write(snap_dir.join("manifest.json"), json)
        .map_err(|e| format!("Failed to write backup manifest: {e}"))
}

/// Case-insensitive normalized path comparison (handles Windows drive/slash differences cleanly)
pub fn paths_match(a: &Path, b: &Path) -> bool {
    crate::config::normalize_project_key(a) == crate::config::normalize_project_key(b)
}

/// Lists snapshots filtered to the active project (or all projects if `include_all` is true)
pub fn list_snapshots_for_project(
    cfg: &AppConfig,
    project_root: &Path,
    include_all: bool,
) -> Vec<BackupRecord> {
    let all = list_snapshots(cfg);
    if include_all {
        return all;
    }
    all.into_iter()
        .filter(|r| paths_match(Path::new(&r.manifest.project_root), project_root))
        .collect()
}

/// Clears only snapshots belonging to the specified project
pub fn clear_project_snapshots(cfg: &AppConfig, project_root: &Path) -> Result<usize, String> {
    let matching = list_snapshots_for_project(cfg, project_root, false);
    let mut removed = 0usize;
    for rec in matching {
        fs::remove_dir_all(&rec.dir)
            .map_err(|e| format!("Failed to delete snapshot '{}': {e}", rec.manifest.id))?;
        removed += 1;
    }
    Ok(removed)
}

pub fn list_snapshots(cfg: &AppConfig) -> Vec<BackupRecord> {
    let root = backups_root(cfg);
    let Ok(read_dir) = fs::read_dir(&root) else {
        return Vec::new();
    };

    let mut records = Vec::new();
    for entry in read_dir.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("manifest.json");
        if let Ok(raw) = fs::read_to_string(&manifest_path) {
            if let Ok(mut manifest) = serde_json::from_str::<BackupManifest>(&raw) {
                if manifest.formatted_time.is_empty() {
                    manifest.formatted_time = format_timestamp(manifest.timestamp_secs);
                }
                records.push(BackupRecord { dir, manifest });
            }
        }
    }

    records.sort_by(|a, b| {
        b.manifest
            .timestamp_secs
            .cmp(&a.manifest.timestamp_secs)
            .then_with(|| b.manifest.id.cmp(&a.manifest.id))
    });
    records
}

pub fn restore_snapshot(record: &BackupRecord) -> Result<usize, String> {
    if record.manifest.entries.is_empty() {
        return Err(format!(
            "Snapshot '{}' contains no recorded file entries to restore.",
            record.manifest.id
        ));
    }

    let project_root = PathBuf::from(&record.manifest.project_root);
    if !project_root.is_dir() {
        return Err(format!(
            "Project directory '{}' no longer exists.",
            project_root.display()
        ));
    }

    let files_dir = record.dir.join("files");
    let mut restored_count = 0;

    for entry in &record.manifest.entries {
        let target = validate_restore_target(&project_root, &entry.relative_path)?;
        match &entry.kind {
            BackupEntryKind::DidNotExist => {
                if target.is_file() {
                    fs::remove_file(&target).map_err(|e| {
                        format!("Failed to remove '{}': {e}", entry.relative_path)
                    })?;
                    restored_count += 1;
                } else if target.is_dir() {
                    fs::remove_dir_all(&target).map_err(|e| {
                        format!("Failed to remove dir '{}': {e}", entry.relative_path)
                    })?;
                    restored_count += 1;
                } else {
                    // Already absent on disk; count as consistent with pre-patch state
                    restored_count += 1;
                }
            }
            BackupEntryKind::OriginalFile { stored_name } => {
                if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(format!(
                        "Security: refusing to overwrite symlink '{}' during restore.",
                        entry.relative_path
                    ));
                }
                let backup_file = files_dir.join(stored_name);
                if !backup_file.is_file() {
                    return Err(format!(
                        "Backup payload missing for '{}' ({}).",
                        entry.relative_path, stored_name
                    ));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed to recreate parent dir: {e}"))?;
                }
                fs::copy(&backup_file, &target)
                    .map_err(|e| format!("Failed to restore '{}': {e}", entry.relative_path))?;
                restored_count += 1;
            }
            BackupEntryKind::OriginalDir { stored_name } => {
                let backup_dir = files_dir.join(stored_name);
                if !backup_dir.is_dir() {
                    return Err(format!(
                        "Backup directory payload missing for '{}' ({}).",
                        entry.relative_path, stored_name
                    ));
                }
                if target.exists() {
                    fs::remove_dir_all(&target).map_err(|e| {
                        format!("Failed to clear dir '{}': {e}", entry.relative_path)
                    })?;
                }
                copy_dir_recursive(&backup_dir, &target)
                    .map_err(|e| format!("Failed to restore dir '{}': {e}", entry.relative_path))?;
                restored_count += 1;
            }
        }
    }

    let mut updated = record.clone();
    update_snapshot_status(&mut updated, "RESTORED", Vec::new())?;

    Ok(restored_count)
}

/// Refreshes a snapshot's stored backup files from disk before re-applying it
pub fn refresh_snapshot_files(record: &mut BackupRecord) -> Result<(), String> {
    let project_root = PathBuf::from(&record.manifest.project_root);
    let files_dir = record.dir.join("files");
    if files_dir.exists() {
        let _ = fs::remove_dir_all(&files_dir);
    }
    fs::create_dir_all(&files_dir)
        .map_err(|e| format!("Failed to prepare backup files dir: {e}"))?;

    let mut new_entries = Vec::with_capacity(record.manifest.entries.len());
    for (idx, entry) in record.manifest.entries.iter().enumerate() {
        let abs = project_root.join(&entry.relative_path);
        if !abs.exists() {
            new_entries.push(BackupEntry {
                relative_path: entry.relative_path.clone(),
                kind: BackupEntryKind::DidNotExist,
            });
        } else if abs.is_file() {
            let stored_name = format!("f_{idx}.bak");
            fs::copy(&abs, files_dir.join(&stored_name))
                .map_err(|e| format!("Failed to refresh backup for '{}': {e}", entry.relative_path))?;
            new_entries.push(BackupEntry {
                relative_path: entry.relative_path.clone(),
                kind: BackupEntryKind::OriginalFile { stored_name },
            });
        } else if abs.is_dir() {
            let stored_name = format!("d_{idx}");
            copy_dir_recursive(&abs, &files_dir.join(&stored_name)).map_err(|e| {
                format!(
                    "Failed to refresh dir backup for '{}': {e}",
                    entry.relative_path
                )
            })?;
            new_entries.push(BackupEntry {
                relative_path: entry.relative_path.clone(),
                kind: BackupEntryKind::OriginalDir { stored_name },
            });
        }
    }

    record.manifest.entries = new_entries;
    write_manifest(&record.dir, &record.manifest)
}

pub fn delete_snapshot(record: &BackupRecord) -> Result<(), String> {
    fs::remove_dir_all(&record.dir).map_err(|e| format!("Failed to delete snapshot: {e}"))
}

pub fn clear_all_snapshots(cfg: &AppConfig) -> Result<(), String> {
    let root = backups_root(cfg);
    if root.exists() {
        fs::remove_dir_all(&root).map_err(|e| format!("Failed to clear history: {e}"))?;
    }
    Ok(())
}

fn prune_old_backups(cfg: &AppConfig, project_root: &Path) {
    let records = list_snapshots_for_project(cfg, project_root, false);
    if records.len() > cfg.max_backup_history {
        for old in &records[cfg.max_backup_history..] {
            let _ = fs::remove_dir_all(&old.dir);
        }
    }
}

fn validate_restore_target(project_root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel_path);
    if p.is_absolute() {
        return Err(format!(
            "Security: refusing to restore absolute path '{rel_path}'."
        ));
    }
    for comp in p.components() {
        if matches!(
            comp,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        ) {
            return Err(format!(
                "Security: refusing to restore traversal path '{rel_path}'."
            ));
        }
    }
    let target = project_root.join(p);
    if let Ok(canon_root) = fs::canonicalize(project_root) {
        let mut check = target.as_path();
        while !check.exists() {
            match check.parent() {
                Some(parent) => check = parent,
                None => break,
            }
        }
        if let Ok(canon_anc) = fs::canonicalize(check) {
            if !canon_anc.starts_with(&canon_root) {
                return Err(format!(
                    "Security: refusing to restore '{rel_path}' outside project root."
                ));
            }
        }
    }
    Ok(target)
}

pub(crate) fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_target_validator_blocks_traversal_and_absolute_paths() {
        let root = std::env::temp_dir().join(format!("aipatch_bak_sec_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        assert!(validate_restore_target(&root, "src/main.rs").is_ok());
        assert!(validate_restore_target(&root, "../outside.txt").is_err());
        assert!(validate_restore_target(&root, "/etc/passwd").is_err());

        let _ = fs::remove_dir_all(&root);
    }
}