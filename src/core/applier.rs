use crate::config::AppConfig;
use crate::core::archive;
use crate::core::backup::{self, BackupRecord, OperationRecord};
use crate::core::diff::compute_diff;
pub use crate::core::diff::DiffLine;
use crate::core::downloader::{self, DownloadProgress, TransferControl};
use crate::core::model::{
    CommandShell, EditBlock, EditTarget, FormatMode, PackRequestItem, PatchDocument,
    PatchOp,
};
use crate::core::packer;
use crate::core::parser;
use crate::core::runner::{self, CommandOutputChunk, CommandRunConfig};
use crate::core::transforms;
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;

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
    CopyPath {
        from_rel: String,
        to_rel: String,
        from_abs: PathBuf,
        to_abs: PathBuf,
    },
    DownloadFile {
        url: String,
        rel_path: String,
        abs_path: PathBuf,
        extract: bool,
    },
    RunCommand {
        command: String,
        shell: CommandShell,
        cwd_rel: Option<String>,
        cwd_abs: PathBuf,
    },
    ArchivePath {
        from_rel: String,
        to_rel: String,
        from_abs: PathBuf,
        to_abs: PathBuf,
    },
    ExtractPath {
        from_rel: String,
        to_rel: String,
        from_abs: PathBuf,
        to_abs: PathBuf,
    },
    PackContext {
        items: Vec<PackRequestItem>,
        include_tree: bool,
        include_line_numbers: bool,
        outline_only: bool,
    },
}

#[derive(Debug, Clone)]
pub struct OpPreview {
    pub badge: &'static str, // "NEW", "EDIT", "DEL", "MOV", "CPY", "GET", "RUN", "ZIP", "UNZIP", "PACK"
    pub title: String,
    pub status: OpStatus,
    pub danger_warning: Option<String>,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub diff_lines: Vec<DiffLine>,
    pub action: Option<PlannedAction>,
}

impl OpPreview {
    /// DRY constructor for failed operation previews.
    fn error(badge: &'static str, title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            badge,
            title: title.into(),
            status: OpStatus::Error(message.into()),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: Vec::new(),
            action: None,
        }
    }

    fn error_with_danger(
        badge: &'static str,
        title: impl Into<String>,
        message: impl Into<String>,
        danger_warning: Option<String>,
        diff_lines: Vec<DiffLine>,
    ) -> Self {
        Self {
            badge,
            title: title.into(),
            status: OpStatus::Error(message.into()),
            danger_warning,
            added_lines: 0,
            removed_lines: 0,
            diff_lines,
            action: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ApplyLiveEvent {
    DownloadProgress(DownloadProgress),
    CommandStarted {
        command: String,
        shell_label: String,
        cwd: String,
    },
    CommandOutput(CommandOutputChunk),
    CommandFinished {
        exit_code: Option<i32>,
        success: bool,
        timed_out: bool,
        cancelled: bool,
        duration_ms: u64,
    },
    CommandTimeoutReached {
        command: String,
        elapsed_secs: u64,
    },
    CommandStdinReady(mpsc::Sender<String>),
    OversizeDownloadPrompt {
        url: String,
        size_bytes: u64,
        limit_bytes: u64,
        reply_tx: mpsc::Sender<bool>,
    },
    ArchivePasswordPrompt {
        archive_name: String,
        error_msg: Option<String>,
        reply_tx: mpsc::Sender<Option<String>>,
    },
}

/// Returns true when the plan contains at least one shell command (always requires manual Apply).
pub fn plan_has_shell_commands(plan: &PatchPlan) -> bool {
    plan.previews
        .iter()
        .any(|p| matches!(p.action, Some(PlannedAction::RunCommand { .. })))
}

/// Returns true when all ready actions in the plan are read-only `@@PACK` context requests.
pub fn plan_is_pack_only(plan: &PatchPlan) -> bool {
    !plan.previews.is_empty()
        && plan
            .previews
            .iter()
            .all(|p| matches!(p.action, Some(PlannedAction::PackContext { .. })))
}

/// Returns true when the plan contains at least one `@@PACK` context request alongside other operations.
pub fn plan_has_pack_requests(plan: &PatchPlan) -> bool {
    plan.previews
        .iter()
        .any(|p| matches!(p.action, Some(PlannedAction::PackContext { .. })))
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
    pub succeeded_indices: Vec<usize>,
    pub failed_indices: Vec<usize>,
    pub pending_indices: Vec<usize>,
    pub backup: Option<BackupRecord>,
    pub errors: Vec<String>,
    pub packed_context: Option<(String, Vec<String>)>,
    pub tokens_saved_est: u64,
}

/// Returns true when an error message came from a disabled settings safety toggle.
pub fn op_is_blocked_by_settings(err_msg: &str) -> bool {
    err_msg.starts_with("Blocked by settings:")
}

/// Builds a full in-memory dry-run preview without modifying any files on disk.
/// Maintains a virtual file overlay so multiple @@EDIT / @@NEW / @@MOV ops targeting the same file stack cleanly.
pub fn build_plan(doc: &PatchDocument, project_root: &Path, cfg: &AppConfig) -> PatchPlan {
    build_plan_with_overlay(doc, project_root, cfg).0
}

pub(crate) fn build_plan_with_overlay(
    doc: &PatchDocument,
    project_root: &Path,
    cfg: &AppConfig,
) -> (PatchPlan, HashMap<PathBuf, Option<String>>) {
    let mut previews = Vec::new();
    let mut warnings = doc.warnings.clone();
    let mut has_errors = false;
    let mut virtual_files: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut virtual_binary: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();

    for op in &doc.operations {
        let preview = match op {
            PatchOp::NewFile { path, content } => {
                preview_new(path, content, project_root, cfg, &mut virtual_files)
            }
            PatchOp::EditFile { path, blocks } => preview_edit(
                path,
                blocks,
                project_root,
                cfg,
                &mut virtual_files,
                &mut warnings,
            ),
            PatchOp::Delete { path } => {
                preview_delete(path, project_root, cfg, &mut virtual_files, &mut virtual_binary)
            }
            PatchOp::Move { from, to } => {
                preview_move(from, to, project_root, cfg, &mut virtual_files, &mut virtual_binary)
            }
            PatchOp::Copy {
                from,
                to,
                line_range,
            } => preview_copy(
                from,
                to,
                *line_range,
                project_root,
                cfg,
                &mut virtual_files,
                &mut virtual_binary,
            ),
            PatchOp::Download { url, to, extract } => {
                preview_download(url, to, *extract, project_root, cfg, &mut virtual_files)
            }
            PatchOp::RunCommand {
                command,
                shell,
                cwd,
            } => preview_run(command, *shell, cwd.as_deref(), project_root, cfg),
            PatchOp::Archive { from, to } => {
                preview_archive(from, to, project_root, cfg, &mut virtual_files, &virtual_binary)
            }
            PatchOp::Extract { from, to } => {
                preview_extract(from, to, project_root, cfg, &mut virtual_files, &virtual_binary)
            }
            PatchOp::PackRequest {
                items,
                include_tree,
                include_line_numbers,
                outline_only,
            } => preview_pack_request(
                items,
                *include_tree,
                *include_line_numbers,
                *outline_only,
                project_root,
                cfg,
                &virtual_files,
            ),
        };
        if matches!(preview.status, OpStatus::Error(_)) {
            has_errors = true;
        }
        previews.push(preview);
    }

    (
        PatchPlan {
            previews,
            warnings,
            has_errors,
        },
        virtual_files,
    )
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
#[cfg(test)]
pub fn apply_plan(
    plan: &PatchPlan,
    raw_patch: &str,
    project_root: &Path,
    cfg: &AppConfig,
) -> Result<ApplyReport, String> {
    let ctrl = TransferControl::default();
    apply_plan_with_callbacks(plan, raw_patch, project_root, cfg, &ctrl, |_| {})
}

/// Applies a validated patch plan with live download progress, pause/cancel control, and streaming shell output.
pub fn apply_plan_with_callbacks<F>(
    plan: &PatchPlan,
    raw_patch: &str,
    project_root: &Path,
    cfg: &AppConfig,
    control: &TransferControl,
    on_event: F,
) -> Result<ApplyReport, String>
where
    F: Fn(ApplyLiveEvent),
{
    if plan.has_errors {
        return Err("Cannot apply patch: one or more operations have errors.".into());
    }

    let mut touched = Vec::new();
    let mut summary_parts = Vec::new();
    let mut op_records = Vec::new();
    let mut preview_to_record: Vec<Option<usize>> = vec![None; plan.previews.len()];
    let mut has_shell_commands = false;

    for (p_idx, p) in plan.previews.iter().enumerate() {
        if let Some(action) = &p.action {
            let rec_idx = op_records.len();
            preview_to_record[p_idx] = Some(rec_idx);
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
                PlannedAction::CopyPath {
                    from_rel,
                    to_rel,
                    ..
                } => {
                    touched.push(to_rel.clone());
                    summary_parts.push(format!("CPY {} -> {}", from_rel, to_rel));
                    op_records.push(OperationRecord {
                        badge: "CPY".into(),
                        target: format!("{from_rel} -> {to_rel}"),
                        added_lines: 0,
                        removed_lines: 0,
                        before_preview: None,
                        after_preview: Some(format!("Copied from: {from_rel}")),
                    });
                }
                PlannedAction::DownloadFile {
                    url,
                    rel_path,
                    abs_path,
                    extract,
                } => {
                    // For extraction into a new folder, record the folder as DidNotExist;
                    // for existing folders, downloader backs up exact archive members before writing.
                    if !*extract || !abs_path.exists() {
                        touched.push(rel_path.clone());
                    }
                    let label = if *extract {
                        format!("GET {rel_path} (extract)")
                    } else {
                        format!("GET {rel_path}")
                    };
                    summary_parts.push(label);
                    op_records.push(OperationRecord {
                        badge: "GET".into(),
                        target: p.title.clone(),
                        added_lines: 0,
                        removed_lines: 0,
                        before_preview: Some(format!("URL: {url}")),
                        after_preview: Some("Pending download...".into()),
                    });
                }
                PlannedAction::RunCommand {
                    command,
                    shell,
                    cwd_rel,
                    ..
                } => {
                    has_shell_commands = true;
                    let sh = runner::resolve_shell_label(*shell, cfg.default_shell);
                    let first_line: String = command
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim()
                        .chars()
                        .take(36)
                        .collect();
                    summary_parts.push(format!("RUN {first_line}"));
                    let cwd_note = cwd_rel
                        .as_deref()
                        .map(|d| format!("\nWorking directory: {d}"))
                        .unwrap_or_default();
                    op_records.push(OperationRecord {
                        badge: "RUN".into(),
                        target: p.title.clone(),
                        added_lines: 0,
                        removed_lines: 0,
                        before_preview: Some(format!("Shell: {sh}{cwd_note}\n\n{command}")),
                        after_preview: Some("Pending execution...".into()),
                    });
                }
                PlannedAction::ArchivePath {
                    from_rel, to_rel, ..
                } => {
                    touched.push(to_rel.clone());
                    summary_parts.push(format!("ZIP {from_rel} -> {to_rel}"));
                    op_records.push(OperationRecord {
                        badge: "ZIP".into(),
                        target: p.title.clone(),
                        added_lines: 0,
                        removed_lines: 0,
                        before_preview: Some(format!("Source: {from_rel}")),
                        after_preview: Some("Pending compression...".into()),
                    });
                }
                PlannedAction::ExtractPath {
                    from_rel,
                    to_rel,
                    to_abs,
                    ..
                } => {
                    if !to_abs.exists() {
                        touched.push(to_rel.clone());
                    }
                    summary_parts.push(format!("UNZIP {from_rel} -> {to_rel}"));
                    op_records.push(OperationRecord {
                        badge: "UNZIP".into(),
                        target: p.title.clone(),
                        added_lines: 0,
                        removed_lines: 0,
                        before_preview: Some(format!("Archive: {from_rel}")),
                        after_preview: Some("Pending extraction...".into()),
                    });
                }
                PlannedAction::PackContext { .. } => {}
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

    let mut backup = if cfg.enable_backup_undo && !op_records.is_empty() {
        Some(backup::create_snapshot(
            cfg,
            project_root,
            &touched,
            summary,
            raw_patch.to_string(),
            op_records.clone(),
            has_shell_commands,
        )?)
    } else {
        None
    };

    let mut applied_count = 0;
    let mut succeeded_indices = Vec::new();
    let mut failed_indices = Vec::new();
    let mut pending_indices = Vec::new();
    let mut errors = Vec::new();
    let mut records_updated = false;
    let mut packed_context: Option<(String, Vec<String>)> = None;
    let mut stop_after_idx: Option<usize> = None;
    let mut edit_bytes_before: u64 = 0;

    for (p_idx, p) in plan.previews.iter().enumerate() {
        if control.is_cancelled() {
            errors.push("Operation cancelled by user.".into());
            for (rem_idx, rem) in plan.previews.iter().enumerate().skip(p_idx) {
                if rem.action.is_some() {
                    pending_indices.push(rem_idx);
                }
            }
            break;
        }
        let Some(action) = &p.action else {
            continue;
        };
        let rec_idx = preview_to_record[p_idx];
        let has_later_run = plan.previews[p_idx + 1..]
            .iter()
            .any(|next| matches!(next.action, Some(PlannedAction::RunCommand { .. })));

        match action {
            PlannedAction::DownloadFile {
                url,
                rel_path,
                abs_path,
                extract,
            } => {
                records_updated = true;
                let res = downloader::execute_download(
                    url,
                    rel_path,
                    abs_path,
                    *extract,
                    project_root,
                    cfg,
                    control,
                    |prog| on_event(ApplyLiveEvent::DownloadProgress(prog)),
                    |paths| {
                        if let Some(ref mut snap) = backup {
                            backup::append_paths_to_snapshot(snap, paths)
                        } else {
                            Ok(())
                        }
                    },
                    |dl_url, size_bytes, limit_bytes| {
                        let (reply_tx, reply_rx) = mpsc::channel();
                        on_event(ApplyLiveEvent::OversizeDownloadPrompt {
                            url: dl_url.to_string(),
                            size_bytes,
                            limit_bytes,
                            reply_tx,
                        });
                        wait_for_ui_reply(&reply_rx, control, false)
                    },
                    |arch_name, err_msg| {
                        let (reply_tx, reply_rx) = mpsc::channel();
                        on_event(ApplyLiveEvent::ArchivePasswordPrompt {
                            archive_name: arch_name.to_string(),
                            error_msg: err_msg.map(String::from),
                            reply_tx,
                        });
                        wait_for_ui_reply(&reply_rx, control, None)
                    },
                );
                match res {
                    Ok(outcome) => {
                        applied_count += 1;
                        succeeded_indices.push(p_idx);
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(outcome.summary_note);
                        }
                    }
                    Err(e) => {
                        failed_indices.push(p_idx);
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
                        if control.is_cancelled() || has_later_run {
                            stop_after_idx = Some(p_idx);
                            break;
                        }
                    }
                }
            }
            PlannedAction::RunCommand {
                command,
                shell,
                cwd_abs,
                ..
            } => {
                records_updated = true;
                if !cwd_abs.is_dir() {
                    let msg = format!(
                        "Working directory '{}' does not exist.",
                        cwd_abs.display()
                    );
                    failed_indices.push(p_idx);
                    if let Some(idx) = rec_idx {
                        op_records[idx].after_preview = Some(format!("Error: {msg}"));
                    }
                    errors.push(format!("{}: {msg}", p.title));
                    stop_after_idx = Some(p_idx);
                    break;
                }

                let sh_label = runner::resolve_shell_label(*shell, cfg.default_shell).to_string();
                on_event(ApplyLiveEvent::CommandStarted {
                    command: command.clone(),
                    shell_label: sh_label.clone(),
                    cwd: cwd_abs.to_string_lossy().to_string(),
                });

                let (stdin_tx, stdin_rx) = mpsc::channel::<String>();
                on_event(ApplyLiveEvent::CommandStdinReady(stdin_tx));

                let run_cfg = CommandRunConfig {
                    command: command.clone(),
                    shell: *shell,
                    default_shell: cfg.default_shell,
                    cwd: cwd_abs.clone(),
                    timeout_secs: cfg.command_timeout_secs,
                    auto_kill_on_timeout: cfg.auto_kill_on_timeout,
                    proxy: cfg.proxy.clone(),
                };

                let cmd_for_timeout = command.clone();
                match runner::execute_command(
                    &run_cfg,
                    control.cancel_flag(),
                    Some(stdin_rx),
                    |chunk| on_event(ApplyLiveEvent::CommandOutput(chunk)),
                    |elapsed_secs| {
                        on_event(ApplyLiveEvent::CommandTimeoutReached {
                            command: cmd_for_timeout.clone(),
                            elapsed_secs,
                        });
                    },
                ) {
                    Ok(res) => {
                        on_event(ApplyLiveEvent::CommandFinished {
                            exit_code: res.exit_code,
                            success: res.success,
                            timed_out: res.timed_out,
                            cancelled: res.cancelled,
                            duration_ms: res.duration_ms,
                        });

                        let status_hdr = if res.cancelled {
                            format!("CANCELLED after {} ms", res.duration_ms)
                        } else if res.timed_out {
                            format!(
                                "TIMED OUT after {}s ({} ms)",
                                cfg.command_timeout_secs, res.duration_ms
                            )
                        } else {
                            format!(
                                "Exit code: {} ({} ms)",
                                res.exit_code
                                    .map(|c| c.to_string())
                                    .unwrap_or_else(|| "?".into()),
                                res.duration_ms
                            )
                        };

                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(truncate_preview(format!(
                                "{status_hdr}\n\n{}",
                                res.combined_output
                            )));
                        }

                        if res.success {
                            applied_count += 1;
                            succeeded_indices.push(p_idx);
                        } else {
                            failed_indices.push(p_idx);
                            errors.push(format!("{}: {status_hdr}", p.title));
                            // Stop remaining steps on non-zero exit so dependent steps do not run on failed builds/tests.
                            stop_after_idx = Some(p_idx);
                            break;
                        }
                    }
                    Err(e) => {
                        failed_indices.push(p_idx);
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
                        stop_after_idx = Some(p_idx);
                        break;
                    }
                }
            }
            PlannedAction::ArchivePath {
                from_abs,
                to_abs,
                to_rel,
                ..
            } => {
                records_updated = true;
                match archive::compress_to_archive(from_abs, to_abs, to_rel, cfg) {
                    Ok(outcome) => {
                        applied_count += 1;
                        succeeded_indices.push(p_idx);
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(outcome.summary_note);
                        }
                    }
                    Err(e) => {
                        failed_indices.push(p_idx);
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
                        if has_later_run {
                            stop_after_idx = Some(p_idx);
                            break;
                        }
                    }
                }
            }
            PlannedAction::ExtractPath {
                from_rel,
                to_rel,
                from_abs,
                to_abs,
            } => {
                records_updated = true;
                let max_extract_bytes = cfg
                    .max_download_mb
                    .max(100)
                    .saturating_mul(5)
                    .saturating_mul(1024 * 1024);
                let dest_existed = to_abs.exists();
                let res = archive::extract_archive_safe(
                    from_abs,
                    from_rel,
                    to_rel,
                    to_abs,
                    dest_existed,
                    project_root,
                    cfg,
                    max_extract_bytes,
                    control,
                    &mut |paths| {
                        if let Some(ref mut snap) = backup {
                            backup::append_paths_to_snapshot(snap, paths)
                        } else {
                            Ok(())
                        }
                    },
                    &mut |_, _| {},
                    &mut |arch_name, err_msg| {
                        let (reply_tx, reply_rx) = mpsc::channel();
                        on_event(ApplyLiveEvent::ArchivePasswordPrompt {
                            archive_name: arch_name.to_string(),
                            error_msg: err_msg.map(String::from),
                            reply_tx,
                        });
                        wait_for_ui_reply(&reply_rx, control, None)
                    },
                );
                match res {
                    Ok(count) => {
                        applied_count += 1;
                        succeeded_indices.push(p_idx);
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!(
                                "Extracted {count} file(s) from '{from_rel}' into '{to_rel}'"
                            ));
                        }
                    }
                    Err(e) => {
                        failed_indices.push(p_idx);
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
                        if has_later_run {
                            stop_after_idx = Some(p_idx);
                            break;
                        }
                    }
                }
            }
            PlannedAction::PackContext {
                items,
                include_tree,
                include_line_numbers,
                outline_only,
            } => {
                match packer::pack_requested_context(
                    project_root,
                    items,
                    *include_tree,
                    *include_line_numbers,
                    *outline_only,
                    cfg,
                ) {
                    Ok((text, paths, _tokens)) => {
                        applied_count += 1;
                        succeeded_indices.push(p_idx);
                        if let Some((ref mut prev_txt, ref mut prev_paths)) = packed_context {
                            prev_txt.push('\n');
                            prev_txt.push_str(&text);
                            for path in paths {
                                if !prev_paths
                                    .iter()
                                    .any(|p| p.eq_ignore_ascii_case(&path))
                                {
                                    prev_paths.push(path);
                                }
                            }
                        } else {
                            packed_context = Some((text, paths));
                        }
                    }
                    Err(e) => {
                        failed_indices.push(p_idx);
                        errors.push(format!("{}: {e}", p.title));
                    }
                }
            }
            other => {
                let edit_size_before = if p.badge == "EDIT" {
                    if let PlannedAction::WriteFile { abs_path, .. } = other {
                        fs::metadata(abs_path).map(|m| m.len()).unwrap_or(0)
                    } else {
                        0
                    }
                } else {
                    0
                };
                match execute_planned_action(other) {
                    Ok(()) => {
                        applied_count += 1;
                        succeeded_indices.push(p_idx);
                        edit_bytes_before = edit_bytes_before.saturating_add(edit_size_before);
                    }
                    Err(e) => {
                        failed_indices.push(p_idx);
                        errors.push(format!("{}: {e}", p.title));
                        if has_later_run {
                            stop_after_idx = Some(p_idx);
                            break;
                        }
                    }
                }
            }
        }
    }

    if let Some(stop_idx) = stop_after_idx {
        for (rem_idx, rem) in plan.previews.iter().enumerate().skip(stop_idx + 1) {
            if rem.action.is_some() {
                pending_indices.push(rem_idx);
            }
        }
    }

    if let Some(ref mut snap) = backup {
        if !errors.is_empty() || records_updated {
            let st = if errors.is_empty() {
                "APPLIED"
            } else {
                "PARTIAL"
            };
            let _ = backup::update_snapshot_after_apply(snap, st, errors.clone(), op_records);
        }
    }

    let tokens_saved_est = edit_bytes_before.saturating_sub(raw_patch.len() as u64) / 4;

    Ok(ApplyReport {
        applied_count,
        succeeded_indices,
        failed_indices,
        pending_indices,
        backup,
        errors,
        packed_context,
        tokens_saved_est,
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
        PlannedAction::CopyPath {
            from_abs, to_abs, ..
        } => {
            if from_abs.is_dir() {
                backup::copy_dir_recursive(from_abs, to_abs)
                    .map_err(|e| format!("Failed to copy folder: {e}"))
            } else {
                if let Some(parent) = to_abs.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed to create folder: {e}"))?;
                }
                fs::copy(from_abs, to_abs)
                    .map(|_| ())
                    .map_err(|e| format!("Failed to copy file: {e}"))
            }
        }
        PlannedAction::DownloadFile { .. }
        | PlannedAction::RunCommand { .. }
        | PlannedAction::ArchivePath { .. }
        | PlannedAction::ExtractPath { .. }
        | PlannedAction::PackContext { .. } => {
            Err("Internal: network, archive, pack, and shell actions require streaming execution.".into())
        }
    }
}

/// Safely re-applies a RESTORED snapshot by validating its raw_patch against current disk files.
#[cfg(test)]
pub fn reapply_snapshot(record: &BackupRecord, cfg: &AppConfig) -> Result<usize, String> {
    reapply_snapshot_with_password(record, cfg, |_, _| None)
}

/// Safely re-applies a RESTORED snapshot with an optional interactive password prompt for encrypted archives.
pub fn reapply_snapshot_with_password<PW>(
    record: &BackupRecord,
    cfg: &AppConfig,
    mut on_request_password: PW,
) -> Result<usize, String>
where
    PW: FnMut(&str, Option<&str>) -> Option<String>,
{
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

    let ctrl = TransferControl::default();
    let mut applied_count = 0usize;
    let mut errors = Vec::new();
    for p in &plan.previews {
        let Some(action) = &p.action else {
            continue;
        };
        match action {
            PlannedAction::DownloadFile {
                url,
                rel_path,
                abs_path,
                extract,
            } => {
                match downloader::execute_download(
                    url,
                    rel_path,
                    abs_path,
                    *extract,
                    &project_root,
                    cfg,
                    &ctrl,
                    |_| {},
                    |paths| backup::append_paths_to_snapshot(&mut updated, paths),
                    |_, _, _| false,
                    &mut on_request_password,
                ) {
                    Ok(_) => applied_count += 1,
                    Err(e) => errors.push(format!("{}: {e}", p.title)),
                }
            }
            PlannedAction::ArchivePath {
                from_abs,
                to_abs,
                to_rel,
                ..
            } => match archive::compress_to_archive(from_abs, to_abs, to_rel, cfg) {
                Ok(_) => applied_count += 1,
                Err(e) => errors.push(format!("{}: {e}", p.title)),
            },
            PlannedAction::ExtractPath {
                from_rel,
                to_rel,
                from_abs,
                to_abs,
            } => {
                let max_extract_bytes = cfg
                    .max_download_mb
                    .max(100)
                    .saturating_mul(5)
                    .saturating_mul(1024 * 1024);
                match archive::extract_archive_safe(
                    from_abs,
                    from_rel,
                    to_rel,
                    to_abs,
                    to_abs.exists(),
                    &project_root,
                    cfg,
                    max_extract_bytes,
                    &ctrl,
                    &mut |paths| backup::append_paths_to_snapshot(&mut updated, paths),
                    &mut |_, _| {},
                    &mut on_request_password,
                ) {
                    Ok(_) => applied_count += 1,
                    Err(e) => errors.push(format!("{}: {e}", p.title)),
                }
            }
            PlannedAction::PackContext { .. } => {
                applied_count += 1;
            }
            PlannedAction::RunCommand {
                command,
                shell,
                cwd_abs,
                ..
            } => {
                let run_cfg = CommandRunConfig {
                    command: command.clone(),
                    shell: *shell,
                    default_shell: cfg.default_shell,
                    cwd: cwd_abs.clone(),
                    timeout_secs: cfg.command_timeout_secs,
                    auto_kill_on_timeout: cfg.auto_kill_on_timeout,
                    proxy: cfg.proxy.clone(),
                };
                match runner::execute_command(&run_cfg, ctrl.cancel_flag(), None, |_| {}, |_| {}) {
                    Ok(res) if res.success => applied_count += 1,
                    Ok(res) => {
                        errors.push(format!(
                            "{}: command exited with {:?}",
                            p.title, res.exit_code
                        ));
                        break;
                    }
                    Err(e) => {
                        errors.push(format!("{}: {e}", p.title));
                        break;
                    }
                }
            }
            other => match execute_planned_action(other) {
                Ok(()) => applied_count += 1,
                Err(e) => errors.push(format!("{}: {e}", p.title)),
            },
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

    if !path_stays_within_root(project_root, &abs) {
        return Err(format!(
            "Security: path '{rel_path}' escapes project root via symlink."
        ));
    }

    if let Ok(meta) = fs::symlink_metadata(&abs) {
        if meta.file_type().is_symlink() {
            if let Ok(link_target) = fs::read_link(&abs) {
                let resolved_link = if link_target.is_absolute() {
                    link_target
                } else {
                    abs.parent().unwrap_or(project_root).join(link_target)
                };
                if !path_stays_within_root(project_root, &resolved_link) {
                    return Err(format!(
                        "Security: symlink '{rel_path}' points outside project root."
                    ));
                }
            }
        }
    }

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

fn path_stays_within_root(project_root: &Path, candidate: &Path) -> bool {
    if !project_root.exists() {
        return true;
    }
    let root_key = crate::config::normalize_project_key(project_root);
    let root_prefix = format!("{root_key}/");
    let mut check = candidate;
    while !check.exists() {
        match check.parent() {
            Some(parent) => check = parent,
            None => return false,
        }
    }
    let check_key = crate::config::normalize_project_key(check);
    check_key == root_key || check_key.starts_with(&root_prefix)
}

enum VfsFileState {
    Exists(String),
    Deleted,
    Missing,
}

fn is_descendant_of_deleted_dir(
    virtual_files: &HashMap<PathBuf, Option<String>>,
    abs_path: &Path,
    project_root: &Path,
) -> bool {
    for anc in abs_path.ancestors().skip(1) {
        if !anc.starts_with(project_root) || anc == project_root {
            break;
        }
        match virtual_files.get(anc) {
            Some(None) => return true,
            Some(Some(_)) => return false,
            None => {}
        }
    }
    false
}

fn has_virtual_children(
    virtual_files: &HashMap<PathBuf, Option<String>>,
    dir_abs: &Path,
) -> bool {
    virtual_files
        .iter()
        .any(|(k, v)| v.is_some() && k != dir_abs && k.starts_with(dir_abs))
}

fn vfs_read_file_text(
    virtual_files: &HashMap<PathBuf, Option<String>>,
    abs_path: &Path,
    project_root: &Path,
) -> Result<VfsFileState, String> {
    if let Some(entry) = virtual_files.get(abs_path) {
        return Ok(match entry {
            Some(txt) => VfsFileState::Exists(txt.clone()),
            None => VfsFileState::Deleted,
        });
    }
    if is_descendant_of_deleted_dir(virtual_files, abs_path, project_root) {
        return Ok(VfsFileState::Deleted);
    }
    if !abs_path.exists() {
        return Ok(VfsFileState::Missing);
    }
    match fs::read_to_string(abs_path) {
        Ok(s) => Ok(VfsFileState::Exists(s)),
        Err(e) => Err(format!("Cannot read file: {e}")),
    }
}

/// Collects UTF-8 text files under a directory on disk without exceeding safety limits.
fn collect_disk_text_files(
    dir: &Path,
    out: &mut Vec<(PathBuf, String)>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_disk_text_files(&path, out, limit);
        } else if ft.is_file() {
            if let Ok(meta) = entry.metadata() {
                if meta.len() <= 2 * 1024 * 1024 {
                    if let Ok(txt) = fs::read_to_string(&path) {
                        out.push((path, txt));
                    }
                }
            }
        }
    }
}

fn remap_dir_in_vfs(
    from_abs: &Path,
    to_abs: &Path,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) {
    const MAX_VFS_DIR_FILES: usize = 2_000;

    let mut disk_files = Vec::new();
    if from_abs.is_dir() && virtual_files.get(from_abs) != Some(&None) {
        collect_disk_text_files(from_abs, &mut disk_files, MAX_VFS_DIR_FILES);
    }

    // 1. Remap pre-existing VFS entries under `from_abs` to `to_abs` first
    let existing_keys: Vec<PathBuf> = virtual_files
        .keys()
        .filter(|k| *k != from_abs && k.starts_with(from_abs))
        .cloned()
        .collect();
    let mut handled_sources = std::collections::HashSet::with_capacity(existing_keys.len());
    for old_key in existing_keys {
        handled_sources.insert(old_key.clone());
        if let Some(val) = virtual_files.insert(old_key.clone(), None) {
            if let Ok(rel) = old_key.strip_prefix(from_abs) {
                let new_key = to_abs.join(rel);
                virtual_files.insert(new_key, val);
            }
        }
    }

    // 2. Snapshot untouched disk text files under `from_abs` into `to_abs`
    for (old_file, txt) in disk_files {
        if handled_sources.contains(&old_file) {
            continue;
        }
        if let Ok(rel) = old_file.strip_prefix(from_abs) {
            let new_file = to_abs.join(rel);
            virtual_files.insert(old_file, None);
            virtual_files.insert(new_file, Some(txt));
        }
    }

    virtual_files.insert(from_abs.to_path_buf(), None);
}

fn copy_dir_in_vfs(
    from_abs: &Path,
    to_abs: &Path,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) {
    const MAX_VFS_DIR_FILES: usize = 2_000;

    if from_abs.is_dir() && virtual_files.get(from_abs) != Some(&None) {
        let mut disk_files = Vec::new();
        collect_disk_text_files(from_abs, &mut disk_files, MAX_VFS_DIR_FILES);
        for (src_file, txt) in disk_files {
            if virtual_files.get(&src_file) == Some(&None) {
                continue;
            }
            if let Ok(rel) = src_file.strip_prefix(from_abs) {
                let dst_file = to_abs.join(rel);
                virtual_files.entry(dst_file).or_insert(Some(txt));
            }
        }
    }

    let existing_entries: Vec<(PathBuf, Option<String>)> = virtual_files
        .iter()
        .filter(|(k, _)| *k != from_abs && k.starts_with(from_abs))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (src_key, val) in existing_entries {
        if let Ok(rel) = src_key.strip_prefix(from_abs) {
            virtual_files.insert(to_abs.join(rel), val);
        }
    }
}

fn mark_dir_deleted_in_vfs(
    dir_abs: &Path,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) {
    let keys: Vec<PathBuf> = virtual_files
        .keys()
        .filter(|k| *k == dir_abs || k.starts_with(dir_abs))
        .cloned()
        .collect();
    for k in keys {
        virtual_files.insert(k, None);
    }
    virtual_files.insert(dir_abs.to_path_buf(), None);
}

fn preview_new(
    rel_path: &str,
    content: &str,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
) -> OpPreview {
    match resolve_safe_path(project_root, rel_path, cfg) {
        Err(e) => OpPreview::error("NEW", rel_path, e),
        Ok(abs_path) => {
            let (exists, old_text) =
                match vfs_read_file_text(virtual_files, &abs_path, project_root) {
                    Ok(VfsFileState::Exists(txt)) => (true, txt),
                    _ => (false, String::new()),
                };

            let old_lf = old_text.replace("\r\n", "\n");
            let expanded_lf = match expand_from_directives(
                content,
                rel_path,
                if exists { Some(&old_lf) } else { None },
                project_root,
                cfg,
                virtual_files,
            ) {
                Ok(s) => s,
                Err(e) => return OpPreview::error("NEW", rel_path, e),
            };

            let is_crlf = cfg.preserve_line_endings && old_text.contains("\r\n");
            let final_content = if is_crlf {
                expanded_lf.replace('\n', "\r\n")
            } else {
                expanded_lf.clone()
            };

            let diff = compute_diff(&old_lf, &expanded_lf);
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
                danger_warning: None, diff_lines: diff,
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
    warnings: &mut Vec<String>,
) -> OpPreview {
    let abs_path = match resolve_safe_path(project_root, rel_path, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("EDIT", rel_path, e),
    };

    let raw_old = match vfs_read_file_text(virtual_files, &abs_path, project_root) {
        Ok(VfsFileState::Exists(s)) => s,
        Ok(VfsFileState::Deleted) => {
            return OpPreview::error(
                "EDIT",
                rel_path,
                "File (or its parent folder) was moved or deleted by an earlier operation in this patch.",
            );
        }
        Ok(VfsFileState::Missing) => {
            return OpPreview::error(
                "EDIT",
                rel_path,
                format!("Cannot read file '{rel_path}': file does not exist."),
            );
        }
        Err(e) => return OpPreview::error("EDIT", rel_path, e),
    };

    let was_crlf = cfg.preserve_line_endings && raw_old.contains("\r\n");
    let old_lf = raw_old.replace("\r\n", "\n");

    // Pre-resolve all @@FROM references against the pre-edit snapshot so moving blocks within the same file never shifts or loses lines
    let mut resolved_blocks = Vec::with_capacity(blocks.len());
    for b in blocks {
        let expanded = match expand_from_directives(
            &b.replacement,
            rel_path,
            Some(&old_lf),
            project_root,
            cfg,
            virtual_files,
        ) {
            Ok(s) => s,
            Err(e) => return OpPreview::error("EDIT", rel_path, e),
        };
        resolved_blocks.push(EditBlock {
            target: b.target.clone(),
            replacement: expanded,
        });
    }

    // Respect explicit @@FMT lf / @@FMT crlf overrides when choosing final line endings
    let explicit_crlf = resolved_blocks.iter().rev().find_map(|b| match b.target {
        EditTarget::Format(FormatMode::Crlf) => Some(true),
        EditTarget::Format(FormatMode::Lf) => Some(false),
        _ => None,
    });
    let target_crlf = explicit_crlf.unwrap_or(was_crlf);

    match apply_blocks_in_memory(&old_lf, &resolved_blocks, cfg.enable_fuzzy_matching) {
        Ok((new_lf, strategies)) => {
            if let Some(delim_warn) = check_delimiter_balance_warning(rel_path, &old_lf, &new_lf) {
                warnings.push(delim_warn);
            }
            let final_content = transforms::convert_line_endings(&new_lf, target_crlf);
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
                danger_warning: None, diff_lines: diff,
                action: Some(PlannedAction::WriteFile {
                    rel_path: rel_path.into(),
                    abs_path,
                    new_content: final_content,
                }),
            }
        }
        Err(err) => OpPreview::error("EDIT", rel_path, err),
    }
}

fn preview_delete(
    rel_path: &str,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
    virtual_binary: &mut std::collections::HashSet<PathBuf>,
) -> OpPreview {
    if !cfg.allow_file_deletion {
        return OpPreview::error(
            "DEL",
            rel_path,
            "Blocked by settings: file deletion is disabled.",
        );
    }
    match resolve_safe_path(project_root, rel_path, cfg) {
        Err(e) => OpPreview::error("DEL", rel_path, e),
        Ok(abs_path) => {
            let has_v_children = has_virtual_children(virtual_files, &abs_path);
            let exists = virtual_binary.contains(&abs_path)
                || match virtual_files.get(&abs_path) {
                    Some(Some(_)) => true,
                    Some(None) => has_v_children,
                    None => {
                        has_v_children
                            || (!is_descendant_of_deleted_dir(virtual_files, &abs_path, project_root)
                                && abs_path.exists())
                    }
                };
            if !exists {
                return OpPreview::error("DEL", rel_path, "Target file/folder does not exist.");
            }
            let is_dir = abs_path.is_dir() || has_v_children;
            if is_dir {
                mark_dir_deleted_in_vfs(&abs_path, virtual_files);
                virtual_binary.retain(|p| *p != abs_path && !p.starts_with(&abs_path));
            } else {
                virtual_binary.remove(&abs_path);
                virtual_files.insert(abs_path.clone(), None);
            }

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
                danger_warning: None, diff_lines: vec![],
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
    virtual_binary: &mut std::collections::HashSet<PathBuf>,
) -> OpPreview {
    let title = format!("{from} -> {to}");
    if !cfg.allow_file_move {
        return OpPreview::error(
            "MOV",
            title,
            "Blocked by settings: file move/rename is disabled.",
        );
    }

    let from_abs = match resolve_safe_path(project_root, from, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("MOV", title, e),
    };
    let to_abs = match resolve_safe_path(project_root, to, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("MOV", title, e),
    };

    let has_v_children = has_virtual_children(virtual_files, &from_abs);
    let is_v_binary = virtual_binary.contains(&from_abs);
    let (is_dir, cached_content) = if is_v_binary {
        (false, None)
    } else {
        match virtual_files.get(&from_abs) {
        Some(Some(txt)) => (false, Some(txt.clone())),
        Some(None) if has_v_children => (true, None),
        Some(None) => {
            return OpPreview {
                badge: "MOV",
                title,
                status: OpStatus::Error(format!(
                    "Source '{from}' was moved or deleted by an earlier operation."
                )),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
        None => {
            if is_descendant_of_deleted_dir(virtual_files, &from_abs, project_root) {
                return OpPreview {
                    badge: "MOV",
                    title,
                    status: OpStatus::Error(format!(
                        "Source '{from}' was moved or deleted by an earlier operation."
                    )),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            if !from_abs.exists() && !has_v_children {
                return OpPreview {
                    badge: "MOV",
                    title,
                    status: OpStatus::Error(format!("Source '{from}' does not exist.")),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            if from_abs.is_dir() || has_v_children {
                (true, None)
            } else {
                (false, fs::read_to_string(&from_abs).ok())
            }
        }
    }
    };

    if is_dir {
        if to_abs != from_abs && to_abs.starts_with(&from_abs) {
            return OpPreview::error(
                "MOV",
                title,
                format!("Cannot move directory '{from}' inside itself ('{to}')."),
            );
        }
        remap_dir_in_vfs(&from_abs, &to_abs, virtual_files);
        let moved_bins: Vec<PathBuf> = virtual_binary
            .iter()
            .filter(|p| *p != &from_abs && p.starts_with(&from_abs))
            .cloned()
            .collect();
        for old_b in moved_bins {
            virtual_binary.remove(&old_b);
            if let Ok(rel) = old_b.strip_prefix(&from_abs) {
                virtual_binary.insert(to_abs.join(rel));
            }
        }
    } else {
        virtual_binary.remove(&from_abs);
        virtual_files.insert(from_abs.clone(), None);
        if let Some(txt) = cached_content {
            virtual_binary.remove(&to_abs);
            virtual_files.insert(to_abs.clone(), Some(txt));
        } else {
            virtual_binary.insert(to_abs.clone());
        }
    }

    OpPreview {
        badge: "MOV",
        title,
        status: OpStatus::Ready {
            note: "Will move/rename".into(),
        },
        added_lines: 0,
        removed_lines: 0,
        danger_warning: None, diff_lines: vec![],
        action: Some(PlannedAction::MovePath {
            from_rel: from.into(),
            to_rel: to.into(),
            from_abs,
            to_abs,
        }),
    }
}

fn preview_copy(
    from: &str,
    to: &str,
    line_range: Option<(usize, usize)>,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
    virtual_binary: &mut std::collections::HashSet<PathBuf>,
) -> OpPreview {
    let title = match line_range {
        Some((s, e)) => format!("{from}:{s}-{e} -> {to}"),
        None => format!("{from} -> {to}"),
    };

    let from_abs = match resolve_safe_path(project_root, from, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("CPY", title, e),
    };
    let to_abs = match resolve_safe_path(project_root, to, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("CPY", title, e),
    };

    // Check source availability (virtual overlay first, then disk)
    let has_v_children = has_virtual_children(virtual_files, &from_abs);
    let is_v_binary = virtual_binary.contains(&from_abs);
    let (is_dir_src, source_text) = if is_v_binary {
        (false, None)
    } else {
        match virtual_files.get(&from_abs) {
        Some(Some(txt)) => (false, Some(txt.clone())),
        Some(None) if has_v_children => (true, None),
        Some(None) => {
            return OpPreview {
                badge: "CPY",
                title,
                status: OpStatus::Error(format!(
                    "Source '{from}' was moved or deleted by an earlier operation."
                )),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
        None => {
            if is_descendant_of_deleted_dir(virtual_files, &from_abs, project_root) {
                return OpPreview {
                    badge: "CPY",
                    title,
                    status: OpStatus::Error(format!(
                        "Source '{from}' was moved or deleted by an earlier operation."
                    )),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            if !from_abs.exists() && !has_v_children {
                return OpPreview {
                    badge: "CPY",
                    title,
                    status: OpStatus::Error(format!("Source '{from}' does not exist.")),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            if from_abs.is_dir() || has_v_children {
                (true, None)
            } else {
                (false, fs::read_to_string(&from_abs).ok())
            }
        }
    }
    };

    // Binary file or directory copy (only allowed when no line slice is requested)
    if source_text.is_none() {
        if line_range.is_some() {
            return OpPreview::error(
                "CPY",
                title,
                format!("Cannot extract line slice from directory or non-UTF8 file '{from}'."),
            );
        }
        if is_dir_src {
            copy_dir_in_vfs(&from_abs, &to_abs, virtual_files);
        } else {
            virtual_binary.insert(to_abs.clone());
        }
        return OpPreview {
            badge: "CPY",
            title,
            status: OpStatus::Ready {
                note: if is_dir_src {
                    "Will copy directory".into()
                } else {
                    "Will copy binary file".into()
                },
            },
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: Some(PlannedAction::CopyPath {
                from_rel: from.into(),
                to_rel: to.into(),
                from_abs,
                to_abs,
            }),
        };
    }

    let src_raw = source_text.unwrap();
    let was_crlf = cfg.preserve_line_endings && src_raw.contains("\r\n");
    let src_lf = src_raw.replace("\r\n", "\n");

    let copied_lf = if let Some((start, end)) = line_range {
        let lines: Vec<&str> = src_lf.lines().collect();
        if end > lines.len() {
            return OpPreview::error(
                "CPY",
                title,
                format!(
                    "Line slice {start}-{end} is out of bounds ('{from}' has {} lines).",
                    lines.len()
                ),
            );
        }
        let mut slice = lines[(start - 1)..end].join("\n");
        slice.push('\n');
        slice
    } else {
        src_lf
    };

    let final_content = if was_crlf {
        copied_lf.replace('\n', "\r\n")
    } else {
        copied_lf.clone()
    };

    let old_dst = match virtual_files.get(&to_abs) {
        Some(Some(c)) => c.replace("\r\n", "\n"),
        Some(None) => String::new(),
        None => fs::read_to_string(&to_abs)
            .unwrap_or_default()
            .replace("\r\n", "\n"),
    };

    let diff = compute_diff(&old_dst, &copied_lf);
    let added = diff.iter().filter(|l| matches!(l, DiffLine::Added(_))).count();
    let removed = diff.iter().filter(|l| matches!(l, DiffLine::Removed(_))).count();

    virtual_files.insert(to_abs.clone(), Some(final_content.clone()));

    let note = match line_range {
        Some((s, e)) => format!("Will copy lines {s}-{e} from '{from}'"),
        None => format!("Will copy full file from '{from}'"),
    };

    OpPreview {
        badge: "CPY",
        title,
        status: OpStatus::Ready { note },
        added_lines: added,
        removed_lines: removed,
        danger_warning: None, diff_lines: diff,
        action: Some(PlannedAction::WriteFile {
            rel_path: to.into(),
            abs_path: to_abs,
            new_content: final_content,
        }),
    }
}

fn preview_download(
    url: &str,
    to: &str,
    extract: bool,
    project_root: &Path,
    cfg: &AppConfig,
    _virtual_files: &mut HashMap<PathBuf, Option<String>>,
) -> OpPreview {
    let title = if extract {
        format!("{to} (extract)")
    } else {
        to.to_string()
    };

    if !cfg.allow_network_downloads {
        return OpPreview::error(
            "GET",
            title,
            "Blocked by settings: network downloads (@@GET) are disabled. Enable in Settings -> Patch Engine & Safety.",
        );
    }

    if let Err(e) = downloader::validate_download_url(url) {
        return OpPreview::error("GET", title, e);
    }

    let clean_to = to.trim_end_matches('/');
    if clean_to.is_empty() {
        return OpPreview::error("GET", title, "Destination path cannot be empty.");
    }

    let abs_path = match resolve_safe_path(project_root, clean_to, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("GET", title, e),
    };

    if !extract && (to.ends_with('/') || abs_path.is_dir()) {
        return OpPreview::error(
            "GET",
            title,
            "Destination is a directory. Specify a file path or add `(extract)` for archives.",
        );
    }

    let note = if extract {
        if abs_path.exists() {
            format!("Will download {url} and extract (.zip/.tar.gz) into existing folder '{clean_to}'")
        } else {
            format!("Will download {url} and extract (.zip/.tar.gz) into new folder '{clean_to}'")
        }
    } else if abs_path.exists() {
        format!("Will download {url} (overwrites existing file; limit {} MB)", cfg.max_download_mb)
    } else {
        format!("Will download {url} (limit {} MB)", cfg.max_download_mb)
    };

    OpPreview {
        badge: "GET",
        title,
        status: OpStatus::Ready { note },
        danger_warning: None,
        added_lines: 0,
        removed_lines: 0,
        diff_lines: vec![DiffLine::Context(format!("URL: {url}"))],
        action: Some(PlannedAction::DownloadFile {
            url: url.to_string(),
            rel_path: clean_to.to_string(),
            abs_path,
            extract,
        }),
    }
}

fn preview_run(
    command: &str,
    shell: CommandShell,
    cwd: Option<&str>,
    project_root: &Path,
    cfg: &AppConfig,
) -> OpPreview {
    let sh_label = runner::resolve_shell_label(shell, cfg.default_shell);
    let first_line: String = command
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(command)
        .trim()
        .chars()
        .take(64)
        .collect();
    let multi_suffix = if command.lines().count() > 1 {
        format!(" (+{} lines)", command.lines().count() - 1)
    } else {
        String::new()
    };
    let cwd_suffix = cwd.map(|d| format!("  [in {d}]")).unwrap_or_default();
    let title = format!("{first_line}{multi_suffix}{cwd_suffix}");

    if !cfg.allow_shell_commands {
        return OpPreview::error_with_danger(
            "RUN",
            title,
            "Blocked by settings: shell commands (@@RUN) are disabled by default for safety. Enable in Settings -> Patch Engine & Safety.",
            runner::detect_danger_warning(command).map(String::from),
            command
                .lines()
                .map(|l| DiffLine::Context(l.to_string()))
                .collect(),
        );
    }

    let cwd_abs = if let Some(rel) = cwd {
        match resolve_safe_path(project_root, rel, cfg) {
            Ok(p) => p,
            Err(e) => {
                return OpPreview::error_with_danger(
                    "RUN",
                    title,
                    e,
                    runner::detect_danger_warning(command).map(String::from),
                    Vec::new(),
                );
            }
        }
    } else {
        project_root.to_path_buf()
    };

    let danger_warning = runner::detect_danger_warning(command).map(String::from);
    let timeout_desc = if cfg.auto_kill_on_timeout {
        format!("auto-stop after {}s", cfg.command_timeout_secs)
    } else {
        format!("warn after {}s", cfg.command_timeout_secs)
    };
    let note = format!(
        "[{sh_label}] Runs in Terminal ({timeout_desc}) — manual review required; shell side effects cannot be auto-undone"
    );

    OpPreview {
        badge: "RUN",
        title,
        status: OpStatus::Ready { note },
        danger_warning,
        added_lines: 0,
        removed_lines: 0,
        diff_lines: command
            .lines()
            .map(|l| DiffLine::Context(l.to_string()))
            .collect(),
        action: Some(PlannedAction::RunCommand {
            command: command.to_string(),
            shell,
            cwd_rel: cwd.map(String::from),
            cwd_abs,
        }),
    }
}

fn preview_archive(
    from: &str,
    to: &str,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
    virtual_binary: &std::collections::HashSet<PathBuf>,
) -> OpPreview {
    let title = format!("{from} -> {to}");
    if let Err(e) = archive::detect_kind_by_name(to) {
        return OpPreview::error("ZIP", title, e);
    }

    let from_abs = match resolve_safe_path(project_root, from, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("ZIP", title, e),
    };
    let to_abs = match resolve_safe_path(project_root, to, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("ZIP", title, e),
    };

    let exists = virtual_binary.contains(&from_abs)
        || match virtual_files.get(&from_abs) {
            Some(Some(_)) => true,
            Some(None) => false,
            None => from_abs.exists(),
        };
    if !exists {
        return OpPreview::error("ZIP", title, format!("Source '{from}' does not exist."));
    }

    let note = if to_abs.exists() {
        format!("Will compress '{from}' into '{to}' (overwrites existing archive)")
    } else {
        format!("Will compress '{from}' into '{to}'")
    };

    OpPreview {
        badge: "ZIP",
        title,
        status: OpStatus::Ready { note },
        danger_warning: None,
        added_lines: 0,
        removed_lines: 0,
        diff_lines: vec![],
        action: Some(PlannedAction::ArchivePath {
            from_rel: from.to_string(),
            to_rel: to.to_string(),
            from_abs,
            to_abs,
        }),
    }
}

fn preview_extract(
    from: &str,
    to: &str,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &mut HashMap<PathBuf, Option<String>>,
    virtual_binary: &std::collections::HashSet<PathBuf>,
) -> OpPreview {
    let clean_to = to.trim_end_matches('/');
    let title = format!("{from} -> {clean_to}/");

    let from_abs = match resolve_safe_path(project_root, from, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("UNZIP", title, e),
    };
    if clean_to.is_empty() {
        return OpPreview::error("UNZIP", title, "Destination folder cannot be empty.");
    }
    let to_abs = match resolve_safe_path(project_root, clean_to, cfg) {
        Ok(p) => p,
        Err(e) => return OpPreview::error("UNZIP", title, e),
    };

    let exists = virtual_binary.contains(&from_abs)
        || match virtual_files.get(&from_abs) {
            Some(Some(_)) => true,
            Some(None) => false,
            None => from_abs.is_file(),
        };
    if !exists {
        return OpPreview::error(
            "UNZIP",
            title,
            format!("Archive file '{from}' does not exist."),
        );
    }

    if let Err(e) = archive::detect_archive_kind(&from_abs, from) {
        return OpPreview::error("UNZIP", title, e);
    }

    let note = if to_abs.exists() {
        format!("Will extract '{from}' into existing folder '{clean_to}' (pre-existing files stay protected on Undo)")
    } else {
        format!("Will extract '{from}' into new folder '{clean_to}'")
    };

    OpPreview {
        badge: "UNZIP",
        title,
        status: OpStatus::Ready { note },
        danger_warning: None,
        added_lines: 0,
        removed_lines: 0,
        diff_lines: vec![],
        action: Some(PlannedAction::ExtractPath {
            from_rel: from.to_string(),
            to_rel: clean_to.to_string(),
            from_abs,
            to_abs,
        }),
    }
}

fn preview_pack_request(
    items: &[PackRequestItem],
    include_tree: bool,
    include_line_numbers: bool,
    outline_only: bool,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &HashMap<PathBuf, Option<String>>,
) -> OpPreview {
    let title = if items.len() == 1 {
        match items[0].line_range {
            Some((s, e)) => format!("{}:{s}-{e}", items[0].path),
            None => items[0].path.clone(),
        }
    } else {
        format!("{} requested file(s)", items.len())
    };

    let mut diff_lines = Vec::new();
    let mut est_tokens = 0usize;

    for item in items {
        let abs = match resolve_safe_path(project_root, &item.path, cfg) {
            Ok(p) => p,
            Err(e) => return OpPreview::error("PACK", title, e),
        };

        let content = match vfs_read_file_text(virtual_files, &abs, project_root) {
            Ok(VfsFileState::Exists(s)) => s,
            Ok(VfsFileState::Deleted) => {
                return OpPreview::error(
                    "PACK",
                    title,
                    format!(
                        "Requested file '{}' was moved or deleted by an earlier operation in this patch.",
                        item.path
                    ),
                );
            }
            Ok(VfsFileState::Missing) => {
                return OpPreview::error(
                    "PACK",
                    title,
                    format!("Cannot read requested file '{}': file does not exist.", item.path),
                );
            }
            Err(e) => return OpPreview::error("PACK", title, e),
        };

        let total_lines = content.lines().count();
        if let Some((start, end)) = item.line_range {
            if start == 0 || end < start || start > total_lines {
                return OpPreview::error(
                    "PACK",
                    title,
                    format!(
                        "Requested slice {start}-{end} is out of bounds ('{}' has {total_lines} lines).",
                        item.path
                    ),
                );
            }
            let clamped_end = end.min(total_lines);
            let clamp_note = if clamped_end < end {
                format!(" [clamped to {total_lines}]")
            } else {
                String::new()
            };
            let slice_bytes: usize = content
                .lines()
                .skip(start - 1)
                .take(clamped_end - start + 1)
                .map(|l| l.len() + 4)
                .sum();
            est_tokens += slice_bytes / 4;
            diff_lines.push(DiffLine::Context(format!(
                "{}:{start}-{clamped_end} ({total_lines} lines total{clamp_note})",
                item.path
            )));
        } else {
            est_tokens += content.len() / if outline_only { 16 } else { 4 };
            diff_lines.push(DiffLine::Context(format!(
                "{} ({total_lines} lines)",
                item.path
            )));
        }
    }

    let mode_note = if outline_only {
        "outline"
    } else if include_line_numbers {
        "numbered"
    } else {
        "plain"
    };
    let tree_note = if include_tree { " + tree" } else { "" };

    OpPreview {
        badge: "PACK",
        title,
        status: OpStatus::Ready {
            note: format!(
                "Read-only: selects {} file(s) in Context Pack & copies ~{est_tokens} tok ({mode_note}{tree_note}) for AI",
                items.len()
            ),
        },
        danger_warning: None,
        added_lines: 0,
        removed_lines: 0,
        diff_lines,
        action: Some(PlannedAction::PackContext {
            items: items.to_vec(),
            include_tree,
            include_line_numbers,
            outline_only,
        }),
    }
}

fn wait_for_ui_reply<T>(
    rx: &mpsc::Receiver<T>,
    control: &TransferControl,
    default_on_cancel: T,
) -> T {
    loop {
        if control.is_cancelled() {
            return default_on_cancel;
        }
        match rx.recv_timeout(std::time::Duration::from_millis(80)) {
            Ok(val) => return val,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return default_on_cancel,
        }
    }
}

/// Expands `@@FROM path[:start-end]` (or `@@FROM :start-end` for the same file) inside @@WITH / @@NEW bodies
pub(crate) fn expand_from_directives(
    text: &str,
    current_rel_path: &str,
    current_snapshot_lf: Option<&str>,
    project_root: &Path,
    cfg: &AppConfig,
    virtual_files: &HashMap<PathBuf, Option<String>>,
) -> Result<String, String> {
    if !text.contains("@@FROM ") {
        return Ok(text.to_string());
    }

    let mut out_lines: Vec<String> = Vec::new();
    for line in text.split('\n') {
        if let Some(raw_spec) = line.trim().strip_prefix("@@FROM ") {
            let spec = raw_spec
                .trim()
                .trim_matches('`')
                .trim_matches('"')
                .trim_matches('\'');
            if spec.is_empty() {
                return Err("@@FROM directive cannot be empty.".into());
            }

            let (src_text_lf, line_range, label) = if let Some(range_part) = spec.strip_prefix(':') {
                let (s, e) = parse_from_range(range_part)?;
                let snap = current_snapshot_lf.ok_or_else(|| {
                    format!(
                        "@@FROM :{range_part} cannot reference '{current_rel_path}' because it does not exist yet."
                    )
                })?;
                (snap.to_string(), Some((s, e)), current_rel_path.to_string())
            } else {
                let (src_rel, range) = parse_from_path_and_range(spec)?;
                let src_rel_norm = src_rel.replace('\\', "/");
                let src_abs = resolve_safe_path(project_root, &src_rel_norm, cfg)?;

                let content_lf = if src_rel_norm == current_rel_path {
                    if let Some(snap) = current_snapshot_lf {
                        snap.to_string()
                    } else {
                        return Err(format!(
                            "@@FROM '{src_rel_norm}' cannot reference a file that does not exist yet."
                        ));
                    }
                } else {
                    match vfs_read_file_text(virtual_files, &src_abs, project_root) {
                        Ok(VfsFileState::Exists(txt)) => txt.replace("\r\n", "\n"),
                        Ok(VfsFileState::Deleted) => {
                            return Err(format!(
                                "@@FROM source '{src_rel_norm}' was moved or deleted by an earlier operation."
                            ))
                        }
                        Ok(VfsFileState::Missing) => {
                            return Err(format!(
                                "@@FROM source '{src_rel_norm}' does not exist."
                            ))
                        }
                        Err(e) => return Err(format!("@@FROM cannot read '{src_rel_norm}': {e}")),
                    }
                };
                (content_lf, range, src_rel_norm)
            };

            if let Some((start, end)) = line_range {
                let src_lines: Vec<&str> = src_text_lf.lines().collect();
                if end > src_lines.len() {
                    return Err(format!(
                        "@@FROM {label}:{start}-{end} is out of bounds ('{label}' has {} lines).",
                        src_lines.len()
                    ));
                }
                for l in &src_lines[(start - 1)..end] {
                    out_lines.push((*l).to_string());
                }
            } else {
                let trimmed = src_text_lf.strip_suffix('\n').unwrap_or(&src_text_lf);
                if !trimmed.is_empty() {
                    for l in trimmed.split('\n') {
                        out_lines.push(l.to_string());
                    }
                }
            }
        } else {
            out_lines.push(line.to_string());
        }
    }

    Ok(out_lines.join("\n"))
}

fn parse_from_path_and_range(spec: &str) -> Result<(String, Option<(usize, usize)>), String> {
    if let Some((path_part, range_part)) = spec.rsplit_once(':') {
        let looks_like_range = !range_part.is_empty()
            && range_part
                .chars()
                .all(|c| c.is_ascii_digit() || c == '-' || c.is_whitespace());
        if looks_like_range && !path_part.is_empty() {
            return Ok((path_part.trim().to_string(), Some(parse_from_range(range_part)?)));
        }
    }
    Ok((spec.trim().to_string(), None))
}

fn parse_from_range(input: &str) -> Result<(usize, usize), String> {
    let t = input.trim();
    if let Some((a, b)) = t.split_once('-') {
        let start: usize = a
            .trim()
            .parse()
            .map_err(|_| format!("Invalid start line in '@@FROM' range '{t}'."))?;
        let end: usize = b
            .trim()
            .parse()
            .map_err(|_| format!("Invalid end line in '@@FROM' range '{t}'."))?;
        if start == 0 || end < start {
            return Err(format!(
                "Invalid @@FROM line range {start}-{end} (must be 1-based and start <= end)."
            ));
        }
        Ok((start, end))
    } else {
        let single: usize = t
            .parse()
            .map_err(|_| format!("Invalid line number in '@@FROM' range '{t}'."))?;
        if single == 0 {
            return Err("@@FROM line number must be >= 1.".into());
        }
        Ok((single, single))
    }
}

pub use crate::core::applier_fix::{
    build_multi_error_context_for_fix, build_smart_error_context_for_fix,
    extract_failing_block_indices, merge_fixes_into_document, split_document_by_exclusions,
    FixTargetSpec,
};
#[cfg(test)]
use crate::core::applier_fix::{build_smart_error_context, merge_fix_into_document};
use crate::core::applier_match::{apply_blocks_in_memory, check_delimiter_balance_warning};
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
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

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
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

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
        let cfg = AppConfig { storage_location: crate::config::StorageLocation::SystemAppData, ..Default::default() };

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
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();

        let final_txt = fs::read_to_string(&file).unwrap();
        assert!(final_txt.contains("const a = 10;"));
        assert!(final_txt.contains("const isUserScrolling = false;"));
        assert!(final_txt.contains("const c = 30;"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn insert_after_and_before_adds_lines_without_repeating_anchor() {
        let dir = temp_test_dir("after_before");
        let file = dir.join("cfg.rs");
        fs::write(
            &file,
            "struct Cfg {\n    pub font_size: u32,\n    pub opacity: u8,\n    pub colors: Colors,\n}\n",
        )
        .unwrap();

        let patch = [
            "@@EDIT cfg.rs",
            "@@AFTER",
            "    pub opacity: u8,",
            "@@WITH",
            "    pub check_updates: bool,",
            "@@BEFORE",
            "    pub font_size: u32,",
            "@@WITH",
            "    pub enabled: bool,",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();

        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "struct Cfg {\n    pub enabled: bool,\n    pub font_size: u32,\n    pub opacity: u8,\n    pub check_updates: bool,\n    pub colors: Colors,\n}\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cpy_line_slice_and_followup_edit_in_same_patch() {
        let dir = temp_test_dir("cpy_slice");
        fs::write(dir.join("big.rs"), "L1\nfn helper() {\n    1 + 1\n}\nL5\n").unwrap();

        let patch = [
            "@@CPY big.rs:2-4 -> helper.rs",
            "@@EDIT helper.rs",
            "@@BEFORE",
            "fn helper() {",
            "@@WITH",
            "// extracted",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();

        assert_eq!(
            fs::read_to_string(dir.join("helper.rs")).unwrap(),
            "// extracted\nfn helper() {\n    1 + 1\n}\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn smart_error_context_sends_compact_window_for_huge_file() {
        let dir = temp_test_dir("smart_err");
        let mut big = String::new();
        for i in 1..=1200 {
            big.push_str(&format!("let line_{i} = {i};\n"));
        }
        fs::write(dir.join("huge.rs"), &big).unwrap();

        let err = "Block #2 ('let line_1050 = 999;'): @@FIND block not found. Closest line ~L1050: `let line_1050 = 1050;`";
        let ctx = build_smart_error_context(&dir, "huge.rs", err);
        assert!(ctx.contains("1050| let line_1050 = 1050;"));
        assert!(!ctx.contains("1| let line_1 = 1;"));
        assert!(ctx.lines().count() < 70);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn from_directive_moves_block_within_same_file_and_across_files() {
        let dir = temp_test_dir("from_move");
        fs::write(
            dir.join("app.rs"),
            "// top\nfn helper() {\n    42\n}\n// mid\n// helpers:\n",
        )
        .unwrap();
        fs::write(dir.join("other.rs"), "// target:\nfn keep() {}\n").unwrap();

        let patch = [
            "@@EDIT other.rs",
            "@@AFTER",
            "// target:",
            "@@WITH",
            "@@FROM app.rs:2-4",
            "@@END",
            "",
            "@@EDIT app.rs",
            "@@AFTER",
            "// helpers:",
            "@@WITH",
            "@@FROM :2-4",
            "@@LINE 2-4",
            "@@WITH",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();

        assert_eq!(
            fs::read_to_string(dir.join("other.rs")).unwrap(),
            "// target:\nfn helper() {\n    42\n}\nfn keep() {}\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("app.rs")).unwrap(),
            "// top\n// mid\n// helpers:\nfn helper() {\n    42\n}\n"
        );

        // Security check: @@FROM must block path traversal outside project root
        let evil = [
            "@@EDIT other.rs",
            "@@AFTER",
            "// target:",
            "@@WITH",
            "@@FROM ../../secret.txt:1-2",
            "@@END",
        ]
        .join("\n");
        let evil_doc = parse_patch(&evil, true).unwrap();
        let evil_plan = build_plan(&evil_doc, &dir, &cfg);
        assert!(evil_plan.has_errors);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sub_and_sub_all_replace_values_and_identifiers_compactly() {
        let dir = temp_test_dir("sub_inline");
        fs::write(
            dir.join("Cargo.toml"),
            "name = \"nanoping\"\nversion = \"1.3.2\"\n",
        )
        .unwrap();
        fs::write(
            dir.join("win.rs"),
            "fn calc() -> i32 {\n    let client_w = px(290);\n    let old_v = 1;\n    let sum = old_v + old_v;\n    sum\n}\n",
        )
        .unwrap();

        let patch = [
            "@@EDIT Cargo.toml",
            "@@SUB 1.3.2 @@> 1.3.3",
            "@@END",
            "@@EDIT win.rs",
            "@@SUB fn calc() -> i32 @@> fn calc() -> i64",
            "@@SUB px(290) @@> px(330)",
            "@@SUB* old_v @@> new_v",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();

        assert_eq!(
            fs::read_to_string(dir.join("Cargo.toml")).unwrap(),
            "name = \"nanoping\"\nversion = \"1.3.3\"\n"
        );
        let win = fs::read_to_string(dir.join("win.rs")).unwrap();
        assert!(win.contains("fn calc() -> i64"));
        assert!(win.contains("px(330)"));
        assert!(!win.contains("old_v"));
        assert_eq!(win.matches("new_v").count(), 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_fix_replaces_only_failing_block_and_preserves_other_files() {
        let base_patch = [
            "@@EDIT a.rs",
            "@@SUB 1 @@> 2",
            "@@END",
            "@@EDIT b.rs",
            "@@SUB good_old @@> good_new",
            "@@SUB bad_typo @@> fixed",
            "@@END",
        ]
        .join("\n");

        let fix_patch = [
            "@@EDIT b.rs",
            "@@SUB real_old @@> fixed",
            "@@END",
        ]
        .join("\n");

        let base_doc = parser::parse_patch(&base_patch, true).unwrap();
        let fix_doc = parser::parse_patch(&fix_patch, true).unwrap();

        let (merged, msg) = merge_fix_into_document(&base_doc, 1, Some(1), &fix_doc).unwrap();
        assert!(msg.contains("Block #2"));
        assert_eq!(merged.operations.len(), 2);

        match &merged.operations[1] {
            PatchOp::EditFile { blocks, .. } => {
                assert_eq!(blocks.len(), 2);
                assert_eq!(
                    blocks[0].target,
                    EditTarget::Sub {
                        old: "good_old".into(),
                        replace_all: false
                    }
                );
                assert_eq!(
                    blocks[1].target,
                    EditTarget::Sub {
                        old: "real_old".into(),
                        replace_all: false
                    }
                );
            }
            _ => panic!("Expected EditFile"),
        }
    }

    #[test]
    fn merge_multi_fixes_and_companion_file_preserves_valid_ops() {
        let base_patch = [
            "@@EDIT valid.rs",
            "@@SUB ok1 @@> ok2",
            "@@END",
            "@@EDIT fail_a.rs",
            "@@SUB wrong_a @@> fixed_a",
            "@@END",
            "@@EDIT fail_b.rs",
            "@@SUB keep_b @@> kept_b",
            "@@SUB wrong_b @@> fixed_b",
            "@@END",
        ]
        .join("\n");

        let fix_patch = [
            "@@EDIT fail_a.rs",
            "@@SUB real_a @@> fixed_a",
            "@@END",
            "@@EDIT fail_b.rs",
            "@@SUB real_b @@> fixed_b",
            "@@END",
            "@@NEW helper.rs",
            "pub fn extra() {}",
            "@@END",
            "@@EDIT valid.rs",
            "@@AFTER",
            "ok2",
            "@@WITH",
            "use crate::helper;",
            "@@END",
        ]
        .join("\n");

        let base_doc = parser::parse_patch(&base_patch, true).unwrap();
        let fix_doc = parser::parse_patch(&fix_patch, true).unwrap();

        let targets = vec![
            FixTargetSpec {
                op_idx: 1,
                path: "fail_a.rs".into(),
                failing_block_indices: vec![0],
            },
            FixTargetSpec {
                op_idx: 2,
                path: "fail_b.rs".into(),
                failing_block_indices: vec![1],
            },
        ];

        let (merged, remaining, msg) =
            merge_fixes_into_document(&base_doc, &targets, &fix_doc).unwrap();
        assert!(remaining.is_empty());
        assert!(msg.contains("2 file(s)"));
        assert!(msg.contains("+2 companion"));
        assert_eq!(merged.operations.len(), 5);

        // fail_b.rs kept its first valid block and replaced only block #2
        match &merged.operations[2] {
            PatchOp::EditFile { blocks, .. } => {
                assert_eq!(blocks.len(), 2);
                assert_eq!(
                    blocks[0].target,
                    EditTarget::Sub {
                        old: "keep_b".into(),
                        replace_all: false
                    }
                );
                assert_eq!(
                    blocks[1].target,
                    EditTarget::Sub {
                        old: "real_b".into(),
                        replace_all: false
                    }
                );
            }
            _ => panic!("Expected EditFile"),
        }
    }

    #[test]
    fn split_document_preserves_skipped_ops_and_remaps_fix_targets() {
        let patch = [
            "@@EDIT a.rs",
            "@@SUB 1 @@> 2",
            "@@END",
            "@@EDIT b.rs",
            "@@SUB 3 @@> 4",
            "@@END",
            "@@EDIT c.rs",
            "@@SUB bad @@> fixed",
            "@@END",
        ]
        .join("\n");

        let doc = parser::parse_patch(&patch, true).unwrap();
        let mut excluded = std::collections::HashSet::new();
        excluded.insert(2); // skip c.rs (index 2)

        let targets = vec![FixTargetSpec {
            op_idx: 2,
            path: "c.rs".into(),
            failing_block_indices: vec![0],
        }];

        let (applied, remaining, remapped) =
            split_document_by_exclusions(&doc, &excluded, &targets);

        assert_eq!(applied.operations.len(), 2);
        let rem = remaining.expect("skipped op should be preserved");
        assert_eq!(rem.operations.len(), 1);
        assert_eq!(remapped.len(), 1);
        assert_eq!(remapped[0].op_idx, 0);
        assert_eq!(remapped[0].path, "c.rs");
    }

    #[test]
    fn transform_directives_regex_dedup_sort_trim_apply_end_to_end() {
        let dir = temp_test_dir("transforms_e2e");
        let file = dir.join("items.txt");
        fs::write(&file, "px(30)  \npx(10)\npx(30)  \n\n\npx(20)\n").unwrap();

        let patch = [
            "@@EDIT items.txt",
            "@@TRIM",
            "@@REGEX* px\\((\\d+)\\) @@> scaled($1)",
            "@@DEDUP",
            "@@SORT",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();

        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "\nscaled(10)\nscaled(20)\nscaled(30)\n"
        );

        // Test @@TRIM empty, @@WRAP (prefix+suffix & suffix-only), @@CASE snake, @@FMT json & crlf
        let list_file = dir.join("names.txt");
        fs::write(&list_file, "fooBar\n\nbarBaz\n").unwrap();
        let p2 = [
            "@@EDIT names.txt",
            "@@TRIM empty",
            "@@CASE snake",
            "@@WRAP \" @@> \",",
            "@@FMT crlf",
            "@@END",
        ]
        .join("\n");
        let doc2 = parse_patch(&p2, true).unwrap();
        let plan2 = build_plan(&doc2, &dir, &cfg);
        assert!(!plan2.has_errors, "Errors: {:?}", plan2.previews);
        apply_plan(&plan2, &p2, &dir, &cfg).unwrap();
        assert_eq!(
            fs::read_to_string(&list_file).unwrap(),
            "\"foo_bar\",\r\n\"bar_baz\",\r\n"
        );

        let json_file = dir.join("data.json");
        fs::write(&json_file, "{\"b\":2,\"a\":1}\n").unwrap();
        let p3 = "@@EDIT data.json\n@@FMT json\n@@END";
        let doc3 = parse_patch(p3, true).unwrap();
        let plan3 = build_plan(&doc3, &dir, &cfg);
        assert!(!plan3.has_errors);
        apply_plan(&plan3, p3, &dir, &cfg).unwrap();
        assert!(fs::read_to_string(&json_file).unwrap().contains("{\n  \"a\": 1,"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlapping_line_error_cites_both_blocks_and_error_context_lists_sibling_blocks() {
        let dir = temp_test_dir("overlap_diag");
        let mut lines = String::new();
        for i in 1..=20 {
            lines.push_str(&format!("line {i}\n"));
        }
        fs::write(dir.join("README.md"), &lines).unwrap();

        let patch = [
            "@@EDIT README.md",
            "@@LINE 15-16",
            "@@WITH",
            "new 15-16",
            "@@LINE 15-15",
            "@@WITH",
            "new 15",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig::default();
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(plan.has_errors);

        let err = match &plan.previews[0].status {
            OpStatus::Error(e) => e.clone(),
            _ => panic!("Expected overlap error"),
        };
        assert!(err.contains("Block #2 ('@@LINE 15-15')"), "Err: {err}");
        assert!(err.contains("with Block #1 ('@@LINE 15-16')"), "Err: {err}");

        let ctx = build_smart_error_context_for_fix(
            &dir,
            "README.md",
            &err,
            2,
            0,
            doc.operations.first(),
            Some(&doc),
            0,
            &cfg,
        );
        assert!(ctx.contains("Current blocks in `@@EDIT README.md`:"));
        assert!(ctx.contains("Block #1: @@LINE 15-16"));
        assert!(ctx.contains("Block #2 [FAILED]: @@LINE 15-15"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_guards_run_by_default_and_executes_when_enabled() {
        let dir = temp_test_dir("run_guard");
        let patch = "@@RUN echo hello_aipatch";
        let doc = parse_patch(patch, true).unwrap();

        // Disabled by default for safety
        let mut cfg = AppConfig {
            enable_backup_undo: false,
            ..Default::default()
        };
        let blocked = build_plan(&doc, &dir, &cfg);
        assert!(blocked.has_errors);

        // Enabled explicitly
        cfg.allow_shell_commands = true;
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors);
        assert!(plan_has_shell_commands(&plan));

        let streamed = std::cell::RefCell::new(String::new());
        let ctrl = TransferControl::default();
        let report = apply_plan_with_callbacks(&plan, patch, &dir, &cfg, &ctrl, |ev| {
            if let ApplyLiveEvent::CommandOutput(c) = ev {
                streamed.borrow_mut().push_str(&c.text);
            }
        })
        .unwrap();
        assert_eq!(report.applied_count, 1);
        assert!(report.errors.is_empty());
        assert!(streamed.borrow().contains("hello_aipatch"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_and_unzip_ops_work_with_undo_preserving_existing_files() {
        let dir = temp_test_dir("zip_unzip_undo");
        fs::create_dir_all(dir.join("data/sub")).unwrap();
        fs::write(dir.join("data/sub/hello.txt"), "packed_ok").unwrap();
        fs::create_dir_all(dir.join("mix")).unwrap();
        fs::write(dir.join("mix/keep_me.txt"), "safe_forever").unwrap();

        let cfg = AppConfig { storage_location: crate::config::StorageLocation::SystemAppData, ..Default::default() };

        // 1. Compress data/ -> bundle.zip
        let zip_patch = "@@ZIP data -> bundle.zip";
        let doc1 = parse_patch(zip_patch, true).unwrap();
        let plan1 = build_plan(&doc1, &dir, &cfg);
        assert!(!plan1.has_errors, "Errors: {:?}", plan1.previews);
        let rep1 = apply_plan(&plan1, zip_patch, &dir, &cfg).unwrap();
        assert!(dir.join("bundle.zip").is_file());

        // 2. Extract bundle.zip into existing mix/ folder
        let unzip_patch = "@@UNZIP bundle.zip -> mix/";
        let doc2 = parse_patch(unzip_patch, true).unwrap();
        let plan2 = build_plan(&doc2, &dir, &cfg);
        assert!(!plan2.has_errors, "Errors: {:?}", plan2.previews);
        let rep2 = apply_plan(&plan2, unzip_patch, &dir, &cfg).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("mix/sub/hello.txt")).unwrap(),
            "packed_ok"
        );

        // 3. Undo extraction: sub/ disappears completely while keep_me.txt stays untouched
        let snap2 = rep2.backup.expect("extract into existing dir must create backup");
        backup::restore_snapshot(&snap2).unwrap();
        assert!(!dir.join("mix/sub").exists());
        assert_eq!(
            fs::read_to_string(dir.join("mix/keep_me.txt")).unwrap(),
            "safe_forever"
        );

        if let Some(s1) = rep1.backup {
            let _ = fs::remove_dir_all(&s1.dir);
        }
        let _ = fs::remove_dir_all(&snap2.dir);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_request_selects_and_slices_lines_safely() {
        let dir = temp_test_dir("pack_req");
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/a.rs"), "L1\nL2\nL3\nL4\nL5\n").unwrap();

        let patch = "@@PACK lines\nsrc/a.rs:2-4\n@@END";
        let doc = parse_patch(patch, true).unwrap();
        let cfg = AppConfig::default();
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        assert!(plan_is_pack_only(&plan));

        let rep = apply_plan(&plan, patch, &dir, &cfg).unwrap();
        assert!(rep.backup.is_none());
        let (txt, paths) = rep.packed_context.expect("packed context should be produced");
        assert_eq!(paths, vec!["src/a.rs".to_string()]);
        assert!(txt.contains("2| L2"));
        assert!(txt.contains("4| L4"));
        assert!(!txt.contains("1| L1"));

        // Must block traversal outside project root
        let evil_doc = parse_patch("@@PACK ../../etc/passwd:1-2", true).unwrap();
        let evil_plan = build_plan(&evil_doc, &dir, &cfg);
        assert!(evil_plan.has_errors);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn error_context_reflects_earlier_valid_block_edits_and_shifted_lines() {
        let dir = temp_test_dir("staged_err_ctx");
        let mut orig = String::new();
        for i in 1..=95 {
            if i == 40 {
                orig.push_str("createSkyDome(40, this.oldTex, false);\n");
            } else {
                orig.push_str(&format!("const line_{i} = {i};\n"));
            }
        }
        fs::write(dir.join("SkyAtmosphere.ts"), &orig).unwrap();

        let patch = [
            "@@EDIT SkyAtmosphere.ts",
            "@@FIND",
            "const line_5 = 5;",
            "@@WITH",
            "const line_5 = 5;",
            "const extra_a = 1;",
            "const extra_b = 2;",
            "const extra_c = 3;",
            "const extra_d = 4;",
            "const extra_e = 5;",
            "@@FIND",
            "createSkyDome(40, this.oldTex, false);",
            "@@WITH",
            "createSkyDome(80, this.cloudTex, true);",
            "@@FIND",
            "createSkyDome(80, this.cloudTex, MISSING);",
            "@@WITH",
            "// unreachable",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig::default();
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(plan.has_errors);

        let err = match &plan.previews[0].status {
            OpStatus::Error(e) => e.clone(),
            _ => panic!("Expected Block #3 failure"),
        };
        assert!(err.contains("Block #3"), "Err: {err}");
        assert!(err.contains("~L45"), "Expected shifted ~L45 in err: {err}");

        let ctx = build_smart_error_context_for_fix(
            &dir,
            "SkyAtmosphere.ts",
            &err,
            3,
            0,
            doc.operations.first(),
            Some(&doc),
            0,
            &cfg,
        );
        // Excerpt must show the staged line 45 matching Closest line ~L45, NOT the unedited disk state
        assert!(
            ctx.contains("45| createSkyDome(80, this.cloudTex, true);"),
            "Ctx:\n{ctx}"
        );
        assert!(ctx.contains("avoid @@LINE"), "Ctx:\n{ctx}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_directory_remaps_children_in_vfs_for_subsequent_edits_and_undo() {
        let dir = temp_test_dir("mov_dir_vfs");
        fs::create_dir_all(dir.join("src/dir/nested")).unwrap();
        fs::write(dir.join("src/dir/file.rs"), "pub fn v() -> u32 { 1 }\n").unwrap();
        fs::write(dir.join("src/dir/nested/keep.rs"), "pub const K: u32 = 7;\n").unwrap();

        let patch = [
            "@@MOV src/dir -> sub/src/dir",
            "@@EDIT sub/src/dir/file.rs",
            "@@SUB -> u32 { 1 } @@> -> u32 { 2 }",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig { storage_location: crate::config::StorageLocation::SystemAppData, ..Default::default() };

        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);

        let report = apply_plan(&plan, &patch, &dir, &cfg).unwrap();
        assert!(!dir.join("src/dir").exists());
        assert_eq!(
            fs::read_to_string(dir.join("sub/src/dir/file.rs")).unwrap(),
            "pub fn v() -> u32 { 2 }\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("sub/src/dir/nested/keep.rs")).unwrap(),
            "pub const K: u32 = 7;\n"
        );

        // Undo must restore the original directory and remove the moved subtree cleanly
        let snap = report.backup.expect("backup should exist");
        backup::restore_snapshot(&snap).unwrap();
        assert!(!dir.join("sub/src/dir").exists());
        assert_eq!(
            fs::read_to_string(dir.join("src/dir/file.rs")).unwrap(),
            "pub fn v() -> u32 { 1 }\n"
        );

        // Editing the old path after moving the parent directory must fail cleanly in VFS
        let bad_after_undo = [
            "@@MOV src/dir -> other/dir",
            "@@EDIT src/dir/file.rs",
            "@@SUB 1 @@> 2",
            "@@END",
        ]
        .join("\n");
        let bad_doc = parse_patch(&bad_after_undo, true).unwrap();
        let bad_plan = build_plan(&bad_doc, &dir, &cfg);
        assert!(bad_plan.has_errors);

        let _ = fs::remove_dir_all(&snap.dir);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_all_failed_blocks_in_same_file_in_one_pass() {
        let dir = temp_test_dir("multi_block_fail");
        let file = dir.join("engine.rs");
        fs::write(&file, "fn ok1() {}\nfn ok2() {}\nfn tail() {}\n").unwrap();

        let patch = [
            "@@EDIT engine.rs",
            "@@SUB ok1 @@> ok1_new",
            "@@SUB missing_a @@> fixed_a",
            "@@SUB ok2 @@> ok2_new",
            "@@SUB missing_b @@> fixed_b",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig::default();
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(plan.has_errors);

        let err = match &plan.previews[0].status {
            OpStatus::Error(e) => e.clone(),
            _ => panic!("Expected error"),
        };
        assert_eq!(extract_failing_block_indices(&err), vec![1, 3]);
        assert!(err.contains("Block #2"), "Err: {err}");
        assert!(err.contains("Block #4"), "Err: {err}");

        // Sending back only the 2 failing blocks replaces slots #2 and #4 while keeping #1 and #3
        let fix = [
            "@@EDIT engine.rs",
            "@@SUB ok1_new @@> fixed_a",
            "@@SUB ok2_new @@> fixed_b",
            "@@END",
        ]
        .join("\n");
        let fix_doc = parse_patch(&fix, true).unwrap();
        let target = FixTargetSpec {
            op_idx: 0,
            path: "engine.rs".into(),
            failing_block_indices: vec![1, 3],
        };
        let (merged, remaining, msg) =
            merge_fixes_into_document(&doc, &[target], &fix_doc).unwrap();
        assert!(remaining.is_empty());
        assert!(msg.contains("#2, #4"), "Msg: {msg}");
        match &merged.operations[0] {
            PatchOp::EditFile { blocks, .. } => assert_eq!(blocks.len(), 4),
            _ => panic!("Expected EditFile"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_matches_uniquely_across_reformatted_line_wraps() {
        let dir = temp_test_dir("fmt_norm");
        let file = dir.join("fmt.rs");
        fs::write(
            &file,
            "fn call() {\n    compute(\n        alpha_value,\n        beta_value,\n    );\n}\n",
        )
        .unwrap();

        let patch = [
            "@@EDIT fmt.rs",
            "@@FIND",
            "compute(alpha_value, beta_value,);",
            "@@WITH",
            "compute(alpha_value, gamma_value);",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig { enable_backup_undo: false, ..Default::default() };
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        apply_plan(&plan, &patch, &dir, &cfg).unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("gamma_value"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_clamps_end_line_and_never_overwrites_edit_in_fix_mode() {
        let dir = temp_test_dir("pack_clamp_fix");
        fs::write(dir.join("a.rs"), "L1\nL2\nL3\n").unwrap();

        let pack_patch = "@@PACK\na.rs:2-99\n@@END";
        let pack_doc = parse_patch(pack_patch, true).unwrap();
        let cfg = AppConfig::default();
        let plan = build_plan(&pack_doc, &dir, &cfg);
        assert!(!plan.has_errors, "Errors: {:?}", plan.previews);
        let rep = apply_plan(&plan, pack_patch, &dir, &cfg).unwrap();
        let (ctx_txt, _) = rep.packed_context.unwrap();
        assert!(ctx_txt.contains("lines 2-3 of 3"), "Txt: {ctx_txt}");

        // Fix Mode must refuse to replace failing @@EDIT a.rs with read-only @@PACK a.rs
        let edit_doc = parse_patch("@@EDIT a.rs\n@@SUB bad @@> good\n@@END", true).unwrap();
        let target = FixTargetSpec {
            op_idx: 0,
            path: "a.rs".into(),
            failing_block_indices: vec![0],
        };
        assert!(merge_fixes_into_document(&edit_doc, &[target], &pack_doc).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocked_run_error_context_does_not_claim_missing_file() {
        let dir = temp_test_dir("blocked_run_ctx");
        fs::write(dir.join("package.json"), "{}\n").unwrap();
        let patch = "@@EDIT package.json\n@@SUB {} @@> {\"ok\":true}\n@@END\n@@RUN npm test";
        let doc = parse_patch(patch, true).unwrap();
        let cfg = AppConfig::default();
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(plan.has_errors);

        let err = match &plan.previews[1].status {
            OpStatus::Error(e) => e.clone(),
            _ => panic!("Expected blocked @@RUN error"),
        };
        let ctx = build_smart_error_context_for_fix(
            &dir,
            "npm test",
            &err,
            1,
            1,
            doc.operations.get(1),
            Some(&doc),
            1,
            &cfg,
        );
        assert!(!ctx.contains("does not exist on disk"), "Ctx:\n{ctx}");
        assert!(!ctx.contains("@@EDIT npm test"), "Ctx:\n{ctx}");
        assert!(ctx.contains("Shell commands (@@RUN) are disabled"), "Ctx:\n{ctx}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delimiter_balance_warning_flags_unclosed_brace_and_ignores_strings() {
        let old = "fn main() {\n    let s = \"{\";\n}\n";
        let broken = "fn main() {\n    let s = \"{\";\n}}\n";
        assert!(check_delimiter_balance_warning("src/main.rs", old, broken).is_some());
        let ok = "fn main() {\n    let s = \"{{{}\";\n}\n";
        assert!(check_delimiter_balance_warning("src/main.rs", old, ok).is_none());
    }

    #[test]
    fn partial_apply_reports_exact_succeeded_failed_and_pending_indices() {
        let dir = temp_test_dir("partial_report");
        fs::write(dir.join("a.txt"), "old\n").unwrap();
        let patch = [
            "@@EDIT a.txt",
            "@@SUB old @@> new",
            "@@END",
            "@@RUN exit 7",
            "@@NEW after.txt",
            "should not run",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&patch, true).unwrap();
        let cfg = AppConfig {
            enable_backup_undo: false,
            allow_shell_commands: true,
            ..Default::default()
        };
        let plan = build_plan(&doc, &dir, &cfg);
        assert!(!plan.has_errors, "Plan errors: {:?}", plan.previews);

        let rep = apply_plan(&plan, &patch, &dir, &cfg).unwrap();
        assert_eq!(rep.succeeded_indices, vec![0]);
        assert_eq!(rep.failed_indices, vec![1]);
        assert_eq!(rep.pending_indices, vec![2]);
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "new\n");
        assert!(!dir.join("after.txt").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_fix_consolidates_duplicate_before_anchor_instead_of_duplicating_lines() {
        let base_patch = [
            "@@EDIT ui/theme.slint",
            "@@BEFORE",
            "export component App {",
            "@@WITH",
            "export global Theme {",
            "@@BEFORE",
            "missing anchor",
            "@@WITH",
            "export global Extra {",
            "@@SUB foo @@> bar",
            "@@END",
        ]
        .join("\n");

        // AI sends a single @@EDIT block reusing Block #1's @@BEFORE anchor to consolidate #1 + #2
        let fix_patch = [
            "@@EDIT ui/theme.slint",
            "@@BEFORE",
            "export component App {",
            "@@WITH",
            "export global Theme {",
            "export global Extra {",
            "@@END",
        ]
        .join("\n");

        let base_doc = parser::parse_patch(&base_patch, true).unwrap();
        let fix_doc = parser::parse_patch(&fix_patch, true).unwrap();

        let (merged, msg) = merge_fix_into_document(&base_doc, 0, Some(1), &fix_doc).unwrap();
        assert!(msg.contains("consolidated"), "Msg: {msg}");

        match &merged.operations[0] {
            PatchOp::EditFile { blocks, .. } => {
                // Consolidated #1 + #2 into a single block while preserving independent Block #3 (@@SUB)
                assert_eq!(blocks.len(), 2, "Blocks: {:?}", blocks);
                assert!(blocks[0].replacement.contains("Theme"));
                assert!(blocks[0].replacement.contains("Extra"));
                assert_eq!(
                    blocks[1].target,
                    EditTarget::Sub {
                        old: "foo".into(),
                        replace_all: false,
                    }
                );
            }
            _ => panic!("Expected EditFile"),
        }
    }
}