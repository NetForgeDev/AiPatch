use crate::config::AppConfig;
use crate::core::ResultCtx;
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    /// True once heavy fields (`raw_patch`, `before_preview`, `after_preview`) are loaded.
    #[serde(skip)]
    pub details_loaded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupDetails {
    #[serde(default)]
    raw_patch: String,
    #[serde(default)]
    operations: Vec<OperationRecord>,
}

/// Lightweight manifest header used when scanning history so multi-MB previews are skipped.
#[derive(Deserialize)]
struct SummaryOpRecord {
    badge: String,
    target: String,
    added_lines: usize,
    removed_lines: usize,
}

#[derive(Deserialize)]
struct BackupSummaryManifest {
    id: String,
    timestamp_secs: u64,
    #[serde(default)]
    formatted_time: String,
    project_root: String,
    summary: String,
    #[serde(default = "default_status")]
    status: String,
    #[serde(default)]
    operations: Vec<SummaryOpRecord>,
    #[serde(default)]
    errors: Vec<String>,
    #[serde(default)]
    has_shell_commands: bool,
    entries: Vec<BackupEntry>,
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
    fs::create_dir_all(&files_dir).ctx("Failed to create backup dir")?;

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
        details_loaded: true,
    };

    write_manifest_and_details(&snap_dir, &manifest)?;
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
    write_index_manifest(&record.dir, &record.manifest)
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
    record.manifest.details_loaded = true;
    write_manifest_and_details(&record.dir, &record.manifest)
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
        write_index_manifest(&record.dir, &record.manifest)?;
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

/// Writes a lightweight `manifest.json` index plus full `details.json` payload for fast lazy History loading.
fn write_manifest_and_details(snap_dir: &Path, manifest: &BackupManifest) -> Result<(), String> {
    write_index_manifest(snap_dir, manifest)?;
    let details = BackupDetails {
        raw_patch: manifest.raw_patch.clone(),
        operations: manifest.operations.clone(),
    };
    let djson = serde_json::to_string_pretty(&details).ctx("Failed to serialize backup details")?;
    fs::write(snap_dir.join("details.json"), djson).ctx("Failed to write backup details")
}

fn write_index_manifest(snap_dir: &Path, manifest: &BackupManifest) -> Result<(), String> {
    let compact_ops: Vec<OperationRecord> = manifest
        .operations
        .iter()
        .map(|op| OperationRecord {
            badge: op.badge.clone(),
            target: op.target.clone(),
            added_lines: op.added_lines,
            removed_lines: op.removed_lines,
            before_preview: None,
            after_preview: None,
        })
        .collect();
    let index = BackupManifest {
        id: manifest.id.clone(),
        timestamp_secs: manifest.timestamp_secs,
        formatted_time: manifest.formatted_time.clone(),
        project_root: manifest.project_root.clone(),
        summary: manifest.summary.clone(),
        status: manifest.status.clone(),
        raw_patch: String::new(),
        operations: compact_ops,
        errors: manifest.errors.clone(),
        has_shell_commands: manifest.has_shell_commands,
        entries: manifest.entries.clone(),
        details_loaded: false,
    };
    let json = serde_json::to_string_pretty(&index).ctx("Failed to serialize backup manifest")?;
    fs::write(snap_dir.join("manifest.json"), json).ctx("Failed to write backup manifest")
}

/// Lazily loads `raw_patch` and `before_preview`/`after_preview` from `details.json` (or legacy `manifest.json`).
pub fn ensure_snapshot_details(record: &mut BackupRecord) -> Result<(), String> {
    if record.manifest.details_loaded {
        return Ok(());
    }
    let details_path = record.dir.join("details.json");
    if details_path.is_file() {
        let raw = fs::read_to_string(&details_path).ctx("Failed to read backup details")?;
        let details: BackupDetails =
            serde_json::from_str(&raw).ctx("Failed to parse backup details")?;
        record.manifest.raw_patch = details.raw_patch;
        if !details.operations.is_empty() {
            record.manifest.operations = details.operations;
        }
        record.manifest.details_loaded = true;
        return Ok(());
    }

    // Legacy fallback for snapshots created before v2.6.1 where details lived inside `manifest.json`.
    let manifest_path = record.dir.join("manifest.json");
    let raw = fs::read_to_string(&manifest_path).ctx("Failed to read backup manifest")?;
    let full: BackupManifest = serde_json::from_str(&raw).ctx("Failed to parse backup manifest")?;
    record.manifest.raw_patch = full.raw_patch;
    record.manifest.operations = full.operations;
    record.manifest.details_loaded = true;
    Ok(())
}

/// Lists snapshots filtered to the active project using lightweight index headers and canonicalization caching.
pub fn list_snapshots_for_project(
    cfg: &AppConfig,
    project_root: &Path,
    include_all: bool,
) -> Vec<BackupRecord> {
    let root = backups_root(cfg);
    let Ok(read_dir) = fs::read_dir(&root) else {
        return Vec::new();
    };

    let target_key = if include_all {
        String::new()
    } else {
        crate::config::normalize_project_key(project_root)
    };
    let mut key_cache: HashMap<String, String> = HashMap::new();
    let mut records = Vec::new();

    for entry in read_dir.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("manifest.json");
        let Ok(raw) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(summary) = serde_json::from_str::<BackupSummaryManifest>(&raw) else {
            continue;
        };
        if !include_all {
            let norm_key = key_cache
                .entry(summary.project_root.clone())
                .or_insert_with(|| {
                    crate::config::normalize_project_key(Path::new(&summary.project_root))
                });
            if *norm_key != target_key {
                continue;
            }
        }

        let formatted_time = if summary.formatted_time.is_empty() {
            format_timestamp(summary.timestamp_secs)
        } else {
            summary.formatted_time
        };
        let ops = summary
            .operations
            .into_iter()
            .map(|o| OperationRecord {
                badge: o.badge,
                target: o.target,
                added_lines: o.added_lines,
                removed_lines: o.removed_lines,
                before_preview: None,
                after_preview: None,
            })
            .collect();

        records.push(BackupRecord {
            dir,
            manifest: BackupManifest {
                id: summary.id,
                timestamp_secs: summary.timestamp_secs,
                formatted_time,
                project_root: summary.project_root,
                summary: summary.summary,
                status: summary.status,
                raw_patch: String::new(),
                operations: ops,
                errors: summary.errors,
                has_shell_commands: summary.has_shell_commands,
                entries: summary.entries,
                details_loaded: false,
            },
        });
    }

    records.sort_by(|a, b| {
        b.manifest
            .timestamp_secs
            .cmp(&a.manifest.timestamp_secs)
            .then_with(|| b.manifest.id.cmp(&a.manifest.id))
    });
    records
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
                    fs::remove_file(&target)
                        .map_err(|e| format!("Failed to remove '{}': {e}", entry.relative_path))?;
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
            fs::copy(&abs, files_dir.join(&stored_name)).map_err(|e| {
                format!(
                    "Failed to refresh backup for '{}': {e}",
                    entry.relative_path
                )
            })?;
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
    write_index_manifest(&record.dir, &record.manifest)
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

    #[test]
    fn lazy_snapshot_splits_index_from_details_and_loads_on_demand() {
        let base = std::env::temp_dir().join(format!("aipatch_lazy_bak_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj = base.join("proj");
        fs::create_dir_all(&proj).unwrap();
        fs::write(proj.join("demo.txt"), "before").unwrap();

        let cfg = AppConfig {
            storage_location: crate::config::StorageLocation::CustomFolder(
                base.join("store").to_string_lossy().to_string(),
            ),
            ..Default::default()
        };

        let ops = vec![OperationRecord {
            badge: "EDIT".into(),
            target: "demo.txt".into(),
            added_lines: 1,
            removed_lines: 1,
            before_preview: Some("before".into()),
            after_preview: Some("after".into()),
        }];
        let snap = create_snapshot(
            &cfg,
            &proj,
            &["demo.txt".into()],
            "EDIT demo.txt".into(),
            "@@EDIT demo.txt\n@@SUB before @@> after\n@@END".into(),
            ops,
            false,
        )
        .unwrap();
        assert!(snap.dir.join("details.json").is_file());

        let mut listed = list_snapshots_for_project(&cfg, &proj, false);
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].manifest.details_loaded);
        assert!(listed[0].manifest.raw_patch.is_empty());
        assert!(listed[0].manifest.operations[0].before_preview.is_none());

        ensure_snapshot_details(&mut listed[0]).unwrap();
        assert!(listed[0].manifest.details_loaded);
        assert!(listed[0].manifest.raw_patch.contains("@@EDIT demo.txt"));
        assert_eq!(
            listed[0].manifest.operations[0].before_preview.as_deref(),
            Some("before")
        );

        let _ = fs::remove_dir_all(&base);
    }
}
