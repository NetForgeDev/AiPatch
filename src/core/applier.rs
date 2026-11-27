use crate::config::AppConfig;
use crate::core::backup::{self, BackupRecord, OperationRecord};
use crate::core::model::{EditBlock, EditTarget, FindPattern, PatchDocument, PatchOp};
use crate::core::parser;
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    Context(String),
    Added(String),
    Removed(String),
}

#[derive(Debug, Clone)]
pub enum OpStatus {
    Ready { note: String },
    Error(String),
}

#[derive(Debug, Clone)]
pub enum PlannedAction {
    WriteFile {
        rel_path: String,
        abs_path: PathBuf,
        new_content: String,
    },
    DeletePath {
        rel_path: String,
        abs_path: PathBuf,
    },
    MovePath {
        from_rel: String,
        to_rel: String,
        from_abs: PathBuf,
        to_abs: PathBuf,
    },
}

#[derive(Debug, Clone)]
pub struct OpPreview {
    pub badge: &'static str, // "NEW", "EDIT", "DEL", "MOV"
    pub title: String,
    pub status: OpStatus,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub diff_lines: Vec<DiffLine>,
    pub action: Option<PlannedAction>,
}

#[derive(Debug, Clone)]
pub struct PatchPlan {
    pub previews: Vec<OpPreview>,
    pub warnings: Vec<String>,
    pub has_errors: bool,
}

#[derive(Debug, Clone)]
pub struct ApplyReport {
    pub applied_count: usize,
    pub backup: Option<BackupRecord>,
    pub errors: Vec<String>,
}

/// Builds a full in-memory dry-run preview without modifying any files on disk.
/// Maintains a virtual file overlay so multiple @@EDIT / @@NEW / @@MOV ops targeting the same file stack cleanly.
pub fn build_plan(doc: &PatchDocument, project_root: &Path, cfg: &AppConfig) -> PatchPlan {
    let mut previews = Vec::new();
    let mut has_errors = false;
    let mut virtual_files: HashMap<PathBuf, Option<String>> = HashMap::new();

    for op in &doc.operations {
        let preview = match op {
            PatchOp::NewFile { path, content } => {
                preview_new(path, content, project_root, cfg, &mut virtual_files)
            }
            PatchOp::EditFile { path, blocks } => {
                preview_edit(path, blocks, project_root, cfg, &mut virtual_files)
            }
            PatchOp::Delete { path } => {
                preview_delete(path, project_root, cfg, &mut virtual_files)
            }
            PatchOp::Move { from, to } => {
                preview_move(from, to, project_root, cfg, &mut virtual_files)
            }
        };
        if matches!(preview.status, OpStatus::Error(_)) {
            has_errors = true;
        }
        previews.push(preview);
    }

    PatchPlan {
        previews,
        warnings: doc.warnings.clone(),
        has_errors,
    }
}

fn truncate_preview(text: String) -> String {
    const MAX_PREVIEW_BYTES: usize = 64 * 1024;
    if text.len() <= MAX_PREVIEW_BYTES {
        return text;
    }
    let mut end = MAX_PREVIEW_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n\n... [truncated preview after 64 KB]",
        &text[..end]
    )
}

/// Applies a validated patch plan to disk with automatic snapshot backup (before/after + raw patch)
pub fn apply_plan(
    plan: &PatchPlan,
    raw_patch: &str,
    project_root: &Path,
    cfg: &AppConfig,
) -> Result<ApplyReport, String> {
    if plan.has_errors {
        return Err("Cannot apply patch: one or more operations have errors.".into());
    }

    let mut touched = Vec::new();
    let mut summary_parts = Vec::new();
    let mut op_records = Vec::new();

    for p in &plan.previews {
        if let Some(action) = &p.action {
            match action {
                PlannedAction::WriteFile {
                    rel_path,
                    abs_path,
                    new_content,
                } => {
                    touched.push(rel_path.clone());
                    summary_parts.push(format!("{} {}", p.badge, rel_path));
                    let before = if abs_path.is_file() {
                        fs::read_to_string(abs_path).ok().map(truncate_preview)
                    } else {
                        None
                    };
                    let after = Some(truncate_preview(new_content.replace("\r\n", "\n")));
                    op_records.push(OperationRecord {
                        badge: p.badge.to_string(),
                        target: rel_path.clone(),
                        added_lines: p.added_lines,
                        removed_lines: p.removed_lines,
                        before_preview: before,
                        after_preview: after,
                    });
                }
                PlannedAction::DeletePath { rel_path, abs_path } => {
                    touched.push(rel_path.clone());
                    summary_parts.push(format!("DEL {}", rel_path));
                    let before = if abs_path.is_file() {
                        fs::read_to_string(abs_path).ok().map(truncate_preview)
                    } else {
                        None
                    };
                    op_records.push(OperationRecord {
                        badge: "DEL".into(),
                        target: rel_path.clone(),
                        added_lines: 0,
                        removed_lines: before.as_ref().map(|s| s.lines().count()).unwrap_or(0),
                        before_preview: before,
                        after_preview: None,
                    });
                }
                PlannedAction::MovePath {
                    from_rel,
                    to_rel,
                    ..
                } => {
                    touched.push(from_rel.clone());
                    touched.push(to_rel.clone());
                    summary_parts.push(format!("MOV {} -> {}", from_rel, to_rel));
                    op_records.push(OperationRecord {
                        badge: "MOV".into(),
                        target: format!("{from_rel} -> {to_rel}"),
                        added_lines: 0,
                        removed_lines: 0,
                        before_preview: Some(format!("Old path: {from_rel}")),
                        after_preview: Some(format!("New path: {to_rel}")),
                    });
                }
            }
        }
    }

    let summary = if summary_parts.len() <= 3 {
        summary_parts.join(", ")
    } else {
        format!(
            "{} (+{} more)",
            summary_parts[..3].join(", "),
            summary_parts.len() - 3
        )
    };

    let mut backup = if cfg.enable_backup_undo && !touched.is_empty() {
        Some(backup::create_snapshot(
            cfg,
            project_root,
            &touched,
            summary,
            raw_patch.to_string(),
            op_records,
        )?)
    } else {
        None
    };

    let mut applied_count = 0;
    let mut errors = Vec::new();

    for p in &plan.previews {
        if let Some(action) = &p.action {
            match execute_planned_action(action) {
                Ok(()) => applied_count += 1,
                Err(e) => errors.push(format!("{}: {e}", p.title)),
            }
        }
    }

    if let Some(ref mut snap) = backup {
        if !errors.is_empty() {
            let _ = backup::update_snapshot_status(snap, "PARTIAL", errors.clone());
        }
    }

    Ok(ApplyReport {
        applied_count,
        backup,
        errors,
    })
}

fn execute_planned_action(action: &PlannedAction) -> Result<(), String> {
    match action {
        PlannedAction::WriteFile {
            abs_path,
            new_content,
            ..
        } => {
            if let Some(parent) = abs_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create folder: {e}"))?;
            }
            fs::write(abs_path, new_content).map_err(|e| format!("Failed to write file: {e}"))
        }
        PlannedAction::DeletePath { abs_path, .. } => {
            if abs_path.is_dir() {
                fs::remove_dir_all(abs_path).map_err(|e| format!("Failed to delete folder: {e}"))
            } else if abs_path.is_file() {
                fs::remove_file(abs_path).map_err(|e| format!("Failed to delete file: {e}"))
            } else {
                Ok(())
            }
        }
        PlannedAction::MovePath {
            from_abs, to_abs, ..
        } => {
            if let Some(parent) = to_abs.parent() {
                let _ = fs::create_dir_all(parent);
            }
            fs::rename(from_abs, to_abs).map_err(|e| format!("Failed to move/rename: {e}"))
        }
    }
}

/// Safely re-applies a RESTORED snapshot by validating its raw_patch against current disk files
pub fn reapply_snapshot(record: &BackupRecord, cfg: &AppConfig) -> Result<usize, String> {
    if record.manifest.raw_patch.trim().is_empty() {
        return Err(format!(
            "Snapshot '{}' cannot be re-applied because it was created by an older version without raw_patch data.",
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

    let doc = parser::parse_patch(&record.manifest.raw_patch, cfg.block_lazy_placeholders)
        .map_err(|e| {
            format!(
                "Failed to parse stored patch for snapshot '{}': {e}",
                record.manifest.id
            )
        })?;

    let plan = build_plan(&doc, &project_root, cfg);
    if plan.previews.is_empty() {
        return Err("Stored patch contains no operations to re-apply.".into());
    }

    if plan.has_errors {
        let reasons: Vec<String> = plan
            .previews
            .iter()
            .filter_map(|p| match &p.status {
                OpStatus::Error(err) => Some(format!("[{}] {}: {err}", p.badge, p.title)),
                _ => None,
            })
            .collect();
        return Err(format!(
            "Cannot re-apply '{}' because project files changed or no longer match:\n{}",
            record.manifest.summary,
            reasons.join("\n")
        ));
    }

    let mut updated = record.clone();
    backup::refresh_snapshot_files(&mut updated)?;

    let mut applied_count = 0usize;
    let mut errors = Vec::new();
    for p in &plan.previews {
        if let Some(action) = &p.action {
            match execute_planned_action(action) {
                Ok(()) => applied_count += 1,
                Err(e) => errors.push(format!("{}: {e}", p.title)),
            }
        }
    }

    if errors.is_empty() {
        backup::update_snapshot_status(&mut updated, "APPLIED", Vec::new())?;
        Ok(applied_count)
    } else {
        let _ = backup::update_snapshot_status(&mut updated, "PARTIAL", errors.clone());
        Err(format!(
            "Partially re-applied '{}' ({applied_count} ok), errors:\n{}",
            record.manifest.summary,
            errors.join("\n")
        ))
    }
}

/// Validates that a relative path stays strictly inside the project sandbox and protects the executable
pub fn resolve_safe_path(
    project_root: &Path,
    rel_path: &str,
    cfg: &AppConfig,
) -> Result<PathBuf, String> {
    let p = Path::new(rel_path);
    if p.is_absolute() {
        return Err(format!("Security: absolute path '{rel_path}' is forbidden."));
    }
    for comp in p.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "Security: path traversal ('{rel_path}') is forbidden."
                ));
            }
            _ => {}
        }
    }

    let abs = project_root.join(p);

    if cfg.is_internal_data_path(&abs) {
        return Err("Security: cannot modify internal .aipatch data folder.".into());
    }

    if cfg.protect_self_executable {
        if let Ok(exe) = std::env::current_exe() {
            if same_path_loose(&abs, &exe) {
                return Err("Security: cannot modify or delete the running aipatch executable.".into());
            }
        }
    }

    Ok(abs)
}

fn same_path_loose(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn preview_new(
    rel_path: &str,
    content: &str,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) -> OpPreview {
    match resolve_safe_path(project_root, rel_path, cfg) {
        Err(e) => OpPreview {
            badge: "NEW",
            title: rel_path.into(),
            status: OpStatus::Error(e),
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        },
        Ok(abs_path) => {
            let (exists, old_text) = match virtual_files.get(&abs_path) {
                Some(Some(cached)) => (true, cached.clone()),
                Some(None) => (false, String::new()),
                None => {
                    let ex = abs_path.exists();
                    let txt = if ex {
                        fs::read_to_string(&abs_path).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    (ex, txt)
                }
            };

            let is_crlf = cfg.preserve_line_endings && old_text.contains("\r\n");
            let final_content = if is_crlf {
                content.replace('\n', "\r\n")
            } else {
                content.to_string()
            };

            let diff = compute_diff(&old_text.replace("\r\n", "\n"), content);
            let added = diff.iter().filter(|l| matches!(l, DiffLine::Added(_))).count();
            let removed = diff.iter().filter(|l| matches!(l, DiffLine::Removed(_))).count();

            virtual_files.insert(abs_path.clone(), Some(final_content.clone()));

            OpPreview {
                badge: "NEW",
                title: rel_path.into(),
                status: OpStatus::Ready {
                    note: if exists {
                        "Will overwrite existing file".into()
                    } else {
                        "Will create new file".into()
                    },
                },
                added_lines: added,
                removed_lines: removed,
                diff_lines: diff,
                action: Some(PlannedAction::WriteFile {
                    rel_path: rel_path.into(),
                    abs_path,
                    new_content: final_content,
                }),
            }
        }
    }
}

fn preview_edit(
    rel_path: &str,
    blocks: &[EditBlock],
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) -> OpPreview {
    let abs_path = match resolve_safe_path(project_root, rel_path, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "EDIT",
                title: rel_path.into(),
                status: OpStatus::Error(e),
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
    };

    let raw_old = match virtual_files.get(&abs_path) {
        Some(Some(cached)) => cached.clone(),
        Some(None) => {
            return OpPreview {
                badge: "EDIT",
                title: rel_path.into(),
                status: OpStatus::Error(
                    "File was deleted by an earlier operation in this patch.".into(),
                ),
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
        None => match fs::read_to_string(&abs_path) {
            Ok(s) => s,
            Err(e) => {
                return OpPreview {
                    badge: "EDIT",
                    title: rel_path.into(),
                    status: OpStatus::Error(format!("Cannot read file: {e}")),
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                }
            }
        },
    };

    let was_crlf = cfg.preserve_line_endings && raw_old.contains("\r\n");
    let old_lf = raw_old.replace("\r\n", "\n");

    match apply_blocks_in_memory(&old_lf, blocks, cfg.enable_fuzzy_matching) {
        Ok((new_lf, strategies)) => {
            let final_content = if was_crlf {
                new_lf.replace('\n', "\r\n")
            } else {
                new_lf.clone()
            };
            let diff = compute_diff(&old_lf, &new_lf);
            let added = diff.iter().filter(|l| matches!(l, DiffLine::Added(_))).count();
            let removed = diff.iter().filter(|l| matches!(l, DiffLine::Removed(_))).count();

            virtual_files.insert(abs_path.clone(), Some(final_content.clone()));

            OpPreview {
                badge: "EDIT",
                title: rel_path.into(),
                status: OpStatus::Ready {
                    note: format!("{} edit(s) [{}]", blocks.len(), strategies.join(", ")),
                },
                added_lines: added,
                removed_lines: removed,
                diff_lines: diff,
                action: Some(PlannedAction::WriteFile {
                    rel_path: rel_path.into(),
                    abs_path,
                    new_content: final_content,
                }),
            }
        }
        Err(err) => OpPreview {
            badge: "EDIT",
            title: rel_path.into(),
            status: OpStatus::Error(err),
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        },
    }
}

fn preview_delete(
    rel_path: &str,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) -> OpPreview {
    if !cfg.allow_file_deletion {
        return OpPreview {
            badge: "DEL",
            title: rel_path.into(),
            status: OpStatus::Error("Blocked by settings: file deletion is disabled.".into()),
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
    }
    match resolve_safe_path(project_root, rel_path, cfg) {
        Err(e) => OpPreview {
            badge: "DEL",
            title: rel_path.into(),
            status: OpStatus::Error(e),
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        },
        Ok(abs_path) => {
            let exists = match virtual_files.get(&abs_path) {
                Some(Some(_)) => true,
                Some(None) => false,
                None => abs_path.exists(),
            };
            if !exists {
                return OpPreview {
                    badge: "DEL",
                    title: rel_path.into(),
                    status: OpStatus::Error("Target file/folder does not exist.".into()),
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            let is_dir = abs_path.is_dir();
            virtual_files.insert(abs_path.clone(), None);

            OpPreview {
                badge: "DEL",
                title: rel_path.into(),
                status: OpStatus::Ready {
                    note: if is_dir {
                        "Will delete directory".into()
                    } else {
                        "Will delete file".into()
                    },
                },
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: Some(PlannedAction::DeletePath {
                    rel_path: rel_path.into(),
                    abs_path,
                }),
            }
        }
    }
}

fn preview_move(
    from: &str,
    to: &str,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) -> OpPreview {
    let title = format!("{from} -> {to}");
    if !cfg.allow_file_move {
        return OpPreview {
            badge: "MOV",
            title,
            status: OpStatus::Error("Blocked by settings: file move/rename is disabled.".into()),
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
    }

    let from_abs = match resolve_safe_path(project_root, from, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "MOV",
                title,
                status: OpStatus::Error(e),
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
    };
    let to_abs = match resolve_safe_path(project_root, to, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "MOV",
                title,
                status: OpStatus::Error(e),
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
    };

    let cached_content = match virtual_files.get(&from_abs) {
        Some(Some(txt)) => Some(txt.clone()),
        Some(None) => {
            return OpPreview {
                badge: "MOV",
                title,
                status: OpStatus::Error(format!(
                    "Source '{from}' was deleted by an earlier operation."
                )),
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
        None => {
            if !from_abs.exists() {
                return OpPreview {
                    badge: "MOV",
                    title,
                    status: OpStatus::Error(format!("Source '{from}' does not exist.")),
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            if from_abs.is_file() {
                fs::read_to_string(&from_abs).ok()
            } else {
                None
            }
        }
    };

    virtual_files.insert(from_abs.clone(), None);
    if let Some(txt) = cached_content {
        virtual_files.insert(to_abs.clone(), Some(txt));
    }

    OpPreview {
        badge: "MOV",
        title,
        status: OpStatus::Ready {
            note: "Will move/rename".into(),
        },
        added_lines: 0,
        removed_lines: 0,
        diff_lines: vec![],
        action: Some(PlannedAction::MovePath {
            from_rel: from.into(),
            to_rel: to.into(),
            from_abs,
            to_abs,
        }),
    }
}

/// Applies all edit blocks to an in-memory file buffer
fn apply_blocks_in_memory(
    original: &str,
    blocks: &[EditBlock],
    enable_fuzzy: bool,
) -> Result<(String, Vec<&'static str>), String> {
    let mut content = original.to_string();
    let mut strategies = Vec::new();

    // Separate @@LINE edits so they can be applied bottom-to-top without shifting line numbers
    let mut line_blocks: Vec<(usize, usize, &str)> = Vec::new();
    let mut find_blocks: Vec<(&FindPattern, &str)> = Vec::new();

    for b in blocks {
        match &b.target {
            EditTarget::LineRange { start, end } => {
                line_blocks.push((*start, *end, b.replacement.as_str()));
            }
            EditTarget::Find(pat) => {
                find_blocks.push((pat, b.replacement.as_str()));
            }
        }
    }

    // 1. Apply @@LINE edits in descending order (bottom to top)
    if !line_blocks.is_empty() {
        line_blocks.sort_by(|a, b| b.0.cmp(&a.0));
        // Reject overlapping line ranges
        for w in line_blocks.windows(2) {
            if w[1].1 >= w[0].0 {
                return Err(format!(
                    "Overlapping @@LINE ranges: {}-{} and {}-{}",
                    w[1].0, w[1].1, w[0].0, w[0].1
                ));
            }
        }

        let had_trailing_nl = content.ends_with('\n');
        let mut lines: Vec<String> = if content.is_empty() {
            Vec::new()
        } else {
            let trimmed = content.strip_suffix('\n').unwrap_or(&content);
            trimmed.split('\n').map(String::from).collect()
        };

        for (start, end, replacement) in line_blocks {
            if end > lines.len() {
                return Err(format!(
                    "@@LINE {start}-{end} is out of bounds (file has {} lines).",
                    lines.len()
                ));
            }
            let rep_lines: Vec<String> = if replacement.is_empty() {
                Vec::new()
            } else {
                replacement.split('\n').map(String::from).collect()
            };
            lines.splice((start - 1)..end, rep_lines);
            strategies.push("LineRange");
        }

        content = lines.join("\n");
        if had_trailing_nl && !content.is_empty() {
            content.push('\n');
        }
    }

    // 2. Apply @@FIND edits (exact match, @@... wildcard range, and fuzzy fallback)
    for (idx, (pattern, replacement)) in find_blocks.into_iter().enumerate() {
        let block_no = idx + 1;
        let preview_hint = match pattern {
            FindPattern::Exact(s) => s.lines().next().unwrap_or("").trim(),
            FindPattern::Range { start, .. } => start.lines().next().unwrap_or("").trim(),
        };
        let short_hint: String = preview_hint.chars().take(48).collect();
        match pattern {
            FindPattern::Exact(needle) => {
                let (updated, strat) =
                    replace_exact_or_fuzzy(&content, needle, replacement, enable_fuzzy)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                content = updated;
                strategies.push(strat);
            }
            FindPattern::Range { start, end } => {
                let (updated, strat) =
                    replace_wildcard_range(&content, start, end, replacement, enable_fuzzy)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                content = updated;
                strategies.push(strat);
            }
        }
    }

    Ok((content, strategies))
}

fn replace_exact_or_fuzzy(
    content: &str,
    needle: &str,
    replacement: &str,
    enable_fuzzy: bool,
) -> Result<(String, &'static str), String> {
    let matches: Vec<usize> = content.match_indices(needle).map(|(idx, _)| idx).collect();
    if matches.len() == 1 {
        let start = matches[0];
        let end = start + needle.len();
        return Ok((splice_span(content, start, end, replacement), "Exact"));
    }
    if matches.len() > 1 {
        return Err(format!(
            "Ambiguous @@FIND: matched {} places. Add 1-2 more unique context lines.",
            matches.len()
        ));
    }

    if !enable_fuzzy {
        return Err(format!(
            "@@FIND block not found (exact match failed).{}",
            suggest_closest_line(content, needle)
        ));
    }

    // Fallback: line-trimmed whitespace-tolerant fuzzy matching
    let content_lines: Vec<&str> = content.split('\n').collect();
    let needle_lines: Vec<&str> = needle.split('\n').collect();
    let n = needle_lines.len();
    if n == 0 || n > content_lines.len() {
        return Err("@@FIND block not found in file.".into());
    }

    let mut fuzzy_hits = Vec::new();
    for i in 0..=(content_lines.len() - n) {
        let all_match = (0..n).all(|j| content_lines[i + j].trim() == needle_lines[j].trim());
        if all_match {
            fuzzy_hits.push(i);
        }
    }

    match fuzzy_hits.len() {
        1 => {
            let hit = fuzzy_hits[0];
            let mut out: Vec<String> = content_lines[..hit].iter().map(|s| s.to_string()).collect();
            if !replacement.is_empty() {
                for l in replacement.split('\n') {
                    out.push(l.to_string());
                }
            }
            for l in &content_lines[hit + n..] {
                out.push(l.to_string());
            }
            Ok((out.join("\n"), "Fuzzy"))
        }
        0 => Err(format!(
            "@@FIND block not found (even with fuzzy whitespace matching).{}",
            suggest_closest_line(content, needle)
        )),
        k => Err(format!(
            "Ambiguous fuzzy @@FIND: matched {k} places. Add more context."
        )),
    }
}

/// Replaces a code span using start/end anchors (@@...) without repeating intermediate lines
fn replace_wildcard_range(
    content: &str,
    start_anchor: &str,
    end_anchor: &str,
    replacement: &str,
    enable_fuzzy: bool,
) -> Result<(String, &'static str), String> {
    // Locate the start anchor
    let start_hits: Vec<usize> = content
        .match_indices(start_anchor)
        .map(|(idx, _)| idx)
        .collect();

    if start_hits.len() == 1 {
        let s_idx = start_hits[0];
        let after_start = s_idx + start_anchor.len();
        let rest = &content[after_start..];

        // Locate the first line-aligned end anchor after the start anchor
        if let Some(rel_end) = find_end_anchor_line_aligned(rest, end_anchor) {
            let e_idx = after_start + rel_end + end_anchor.len();
            return Ok((splice_span(content, s_idx, e_idx, replacement), "Range @@..."));
        }
    } else if start_hits.len() > 1 {
        return Err(format!(
            "Ambiguous @@... start anchor: matched {} places.",
            start_hits.len()
        ));
    }

    if !enable_fuzzy {
        return Err(format!(
            "@@... range anchors could not be matched exactly.{}",
            suggest_closest_line(content, start_anchor)
        ));
    }

    // Fuzzy line-trimmed fallback for start and end anchors
    let lines: Vec<&str> = content.split('\n').collect();
    let s_lines: Vec<&str> = start_anchor.split('\n').collect();
    let e_lines: Vec<&str> = end_anchor.split('\n').collect();

    let s_hits = find_trimmed_sequence(&lines, &s_lines, 0);
    if s_hits.len() != 1 {
        let hint = if s_hits.is_empty() {
            suggest_closest_line(content, start_anchor)
        } else {
            String::new()
        };
        return Err(format!(
            "@@... start anchor matched {} places (expected 1).{}",
            s_hits.len(),
            hint
        ));
    }
    let s_pos = s_hits[0];
    let search_from = s_pos + s_lines.len();
    let e_hits = find_trimmed_sequence(&lines, &e_lines, search_from);
    if e_hits.is_empty() {
        return Err(format!(
            "@@... end anchor not found after start anchor (line {}).",
            s_pos + 1
        ));
    }
    let e_pos = e_hits[0]; // Nearest matching end anchor after start

    let mut out: Vec<String> = lines[..s_pos].iter().map(|s| s.to_string()).collect();
    if !replacement.is_empty() {
        for l in replacement.split('\n') {
            out.push(l.to_string());
        }
    }
    for l in &lines[e_pos + e_lines.len()..] {
        out.push(l.to_string());
    }
    Ok((out.join("\n"), "Fuzzy Range @@..."))
}

/// Suggests the closest matching line in the target file when @@FIND fails (helps AI recover fast)
fn suggest_closest_line(content: &str, needle: &str) -> String {
    let query = needle
        .lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if query.len() < 3 {
        return String::new();
    }

    let q_tokens: Vec<&str> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| t.len() >= 3)
        .collect();

    let mut best_score = 0usize;
    let mut best_line_no = 0usize;
    let mut best_text = "";

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut score = 0usize;
        if trimmed.contains(query) || query.contains(trimmed) {
            score += 50;
        }
        for tok in &q_tokens {
            if trimmed.contains(tok) {
                score += tok.len();
            }
        }
        if score > best_score {
            best_score = score;
            best_line_no = idx + 1;
            best_text = trimmed;
        }
    }

    if best_score >= 4 {
        let short: String = best_text.chars().take(55).collect();
        format!(" Closest line ~L{best_line_no}: `{short}` (file may have changed; use 'Copy File & Error for AI').")
    } else {
        " File may have changed since AI last read it — click 'Copy File & Error for AI' to fix.".into()
    }
}

/// Finds the end anchor aligned to full line boundaries to preserve indentation accuracy
fn find_end_anchor_line_aligned(rest: &str, end_anchor: &str) -> Option<usize> {
    for (idx, _) in rest.match_indices(end_anchor) {
        let starts_at_line = idx == 0 || rest.as_bytes()[idx - 1] == b'\n';
        let after = idx + end_anchor.len();
        let ends_at_line = after == rest.len() || rest.as_bytes()[after] == b'\n';
        if starts_at_line && ends_at_line {
            return Some(idx);
        }
    }
    rest.find(end_anchor)
}

fn find_trimmed_sequence(lines: &[&str], needle: &[&str], from: usize) -> Vec<usize> {
    let n = needle.len();
    if n == 0 || from + n > lines.len() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for i in from..=(lines.len() - n) {
        if (0..n).all(|j| lines[i + j].trim() == needle[j].trim()) {
            hits.push(i);
        }
    }
    hits
}

/// Splices a byte span cleanly without leaving stray blank lines when deleting full lines
fn splice_span(content: &str, start: usize, end: usize, replacement: &str) -> String {
    if replacement.is_empty() {
        let mut s = start;
        let mut e = end;
        let starts_line = s == 0 || content.as_bytes()[s - 1] == b'\n';
        let ends_line = e == content.len() || content.as_bytes()[e] == b'\n';
        if starts_line && ends_line {
            if e < content.len() && content.as_bytes()[e] == b'\n' {
                e += 1;
            } else if s > 0 && content.as_bytes()[s - 1] == b'\n' {
                s -= 1;
            }
        }
        let mut res = String::with_capacity(content.len());
        res.push_str(&content[..s]);
        res.push_str(&content[e..]);
        res
    } else {
        let mut res = String::with_capacity(content.len() + replacement.len());
        res.push_str(&content[..start]);
        res.push_str(replacement);
        res.push_str(&content[end..]);
        res
    }
}

/// Generates a compact multi-hunk line-by-line diff for the UI preview
fn compute_diff(old: &str, new: &str) -> Vec<DiffLine> {
    let old_lines: Vec<&str> = if old.is_empty() {
        vec![]
    } else {
        old.lines().collect()
    };
    let new_lines: Vec<&str> = if new.is_empty() {
        vec![]
    } else {
        new.lines().collect()
    };

    let mut raw: Vec<DiffLine> = Vec::new();
    let mut i = 0;
    let mut j = 0;
    const WINDOW: usize = 40;

    while i < old_lines.len() && j < new_lines.len() {
        if old_lines[i] == new_lines[j] {
            raw.push(DiffLine::Context(old_lines[i].to_string()));
            i += 1;
            j += 1;
        } else {
            let mut best: Option<(usize, usize)> = None;
            let max_di = WINDOW.min(old_lines.len() - i);
            let max_dj = WINDOW.min(new_lines.len() - j);

            'search: for dist in 1..=(max_di + max_dj) {
                for di in 0..=dist.min(max_di) {
                    let dj = dist - di;
                    if dj > max_dj {
                        continue;
                    }
                    if i + di < old_lines.len()
                        && j + dj < new_lines.len()
                        && old_lines[i + di] == new_lines[j + dj]
                    {
                        best = Some((di, dj));
                        break 'search;
                    }
                }
            }

            if let Some((di, dj)) = best {
                for l in &old_lines[i..i + di] {
                    raw.push(DiffLine::Removed((*l).to_string()));
                }
                for l in &new_lines[j..j + dj] {
                    raw.push(DiffLine::Added((*l).to_string()));
                }
                i += di;
                j += dj;
            } else {
                raw.push(DiffLine::Removed(old_lines[i].to_string()));
                raw.push(DiffLine::Added(new_lines[j].to_string()));
                i += 1;
                j += 1;
            }
        }
    }

    for l in &old_lines[i..] {
        raw.push(DiffLine::Removed((*l).to_string()));
    }
    for l in &new_lines[j..] {
        raw.push(DiffLine::Added((*l).to_string()));
    }

    let is_change = |idx: usize| !matches!(raw[idx], DiffLine::Context(_));
    let mut keep = vec![false; raw.len()];
    for idx in 0..raw.len() {
        if is_change(idx) {
            let from = idx.saturating_sub(2);
            let to = (idx + 2).min(raw.len() - 1);
            for k in from..=to {
                keep[k] = true;
            }
        }
    }

    let mut out = Vec::new();
    let mut skipped = false;
    for (idx, line) in raw.into_iter().enumerate() {
        if keep[idx] {
            if skipped && !out.is_empty() {
                out.push(DiffLine::Context("···".into()));
            }
            skipped = false;
            out.push(line);
        } else {
            skipped = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::parser::parse_patch;

    fn temp_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aipatch_test_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn range_wildcard_replaces_large_function_without_repeating_body() {
        let dir = temp_test_dir("range");
        let file = dir.join("demo.rs");
        fs::write(
            &file,
            "fn keep() {}\n\nfn big() {\n    if true {\n        return;\n    }\n    println!(\"old\");\n}\n\nfn tail() {}\n",
        )
        .unwrap();

        let patch = r#"@@EDIT demo.rs
@@FIND
fn big() {
@@...
}
@@WITH
fn big() {
    println!("new!");
}
@@END"#;

        let doc = parse_patch(patch, true).unwrap();
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Plan errors: {:?}", plan.previews);
        apply_plan(&plan, patch, &dir, &cfg).unwrap();

        let result = fs::read_to_string(&file).unwrap();
        assert!(result.contains("fn keep() {}"));
        assert!(result.contains("println!(\"new!\");"));
        assert!(result.contains("fn tail() {}"));
        assert!(!result.contains("println!(\"old\");"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_range_multiple_edits_apply_bottom_to_top() {
        let dir = temp_test_dir("lines");
        let file = dir.join("nums.txt");
        fs::write(&file, "L1\nL2\nL3\nL4\nL5\n").unwrap();

        let patch = r#"@@EDIT nums.txt
@@LINE 1-2
@@WITH
NEW_1
NEW_2A
NEW_2B
@@LINE 4-5
@@WITH
NEW_4_5
@@END"#;

        let doc = parse_patch(patch, true).unwrap();
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors);
        apply_plan(&plan, patch, &dir, &cfg).unwrap();

        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "NEW_1\nNEW_2A\nNEW_2B\nL3\nNEW_4_5\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_path_traversal_attack() {
        let dir = temp_test_dir("sec");
        let patch = "@@DEL ../../Windows/system.ini";
        let doc = parse_patch(patch, true).unwrap();
        let cfg = AppConfig::default();
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(plan.has_errors);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_backup_and_undo_restores_everything() {
        let dir = temp_test_dir("undo");
        let f1 = dir.join("a.txt");
        fs::write(&f1, "original").unwrap();

        let patch = r#"@@EDIT a.txt
@@FIND
original
@@WITH
modified
@@END
@@NEW b.txt
brand new
@@END"#;

        let doc = parse_patch(patch, true).unwrap();
        let mut cfg = AppConfig::default();
        cfg.storage_location = crate::config::StorageLocation::SystemAppData;

        let plan = build_plan(&doc, &dir, &cfg);
        let report = apply_plan(&plan, patch, &dir, &cfg).unwrap();
        assert_eq!(fs::read_to_string(&f1).unwrap(), "modified");
        assert!(dir.join("b.txt").exists());

        // Restore everything via Undo
        let snap = report.backup.expect("backup should exist");
        backup::restore_snapshot(&snap).unwrap();

        assert_eq!(fs::read_to_string(&f1).unwrap(), "original");
        assert!(!dir.join("b.txt").exists());

        // Re-apply and verify it restores back to modified + detects drift conflicts
        let refreshed_snap = BackupRecord {
            dir: snap.dir.clone(),
            manifest: serde_json::from_str(
                &fs::read_to_string(snap.dir.join("manifest.json")).unwrap(),
            )
            .unwrap(),
        };
        assert_eq!(refreshed_snap.manifest.status, "RESTORED");
        reapply_snapshot(&refreshed_snap, &cfg).unwrap();
        assert_eq!(fs::read_to_string(&f1).unwrap(), "modified");
        assert!(dir.join("b.txt").exists());

        // Simulate manual edit causing conflict on re-apply after restore
        backup::restore_snapshot(&refreshed_snap).unwrap();
        fs::write(&f1, "completely_different_code").unwrap();
        let err = reapply_snapshot(&refreshed_snap, &cfg).unwrap_err();
        assert!(err.contains("no longer match"));

        let _ = fs::remove_dir_all(&snap.dir);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multiple_edit_ops_on_same_file_keep_all_edits() {
        let dir = temp_test_dir("multi_same_file");
        let file = dir.join("app.js");
        fs::write(&file, "const a = 1;\nconst b = 2;\nconst c = 3;\n").unwrap();

        let patch = [
            "@@EDIT app.js",
            "@@FIND",
            "const a = 1;",
            "@@WITH",
            "const a = 10;",
            "const isUserScrolling = false;",
            "@@END",
            "",
            "@@EDIT app.js",
            "@@FIND",
            "const c = 3;",
            "@@WITH",
            "const c = 30;",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();

        let final_txt = fs::read_to_string(&file).unwrap();
        assert!(final_txt.contains("const a = 10;"));
        assert!(final_txt.contains("const isUserScrolling = false;"));
        assert!(final_txt.contains("const c = 30;"));

        let _ = fs::remove_dir_all(&dir);
    }
}