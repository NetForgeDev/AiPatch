use crate::config::AppConfig;
use crate::core::backup::{self, BackupRecord, OperationRecord};
use crate::core::archive;
use crate::core::downloader::{self, DownloadProgress, TransferControl};
use crate::core::model::{
    CommandShell, EditBlock, EditTarget, FindPattern, FormatMode, PackRequestItem, PatchDocument,
    PatchOp, TrimMode,
};
use crate::core::packer;
use crate::core::parser;
use crate::core::runner::{self, CommandOutputChunk, CommandRunConfig};
use crate::core::transforms;
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;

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
    pub badge: &'static str, // "NEW", "EDIT", "DEL", "MOV", "CPY", "GET", "RUN"
    pub title: String,
    pub status: OpStatus,
    pub danger_warning: Option<String>,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub diff_lines: Vec<DiffLine>,
    pub action: Option<PlannedAction>,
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
    pub backup: Option<BackupRecord>,
    pub errors: Vec<String>,
    pub packed_context: Option<(String, Vec<String>)>,
}

/// Builds a full in-memory dry-run preview without modifying any files on disk.
/// Maintains a virtual file overlay so multiple @@EDIT / @@NEW / @@MOV ops targeting the same file stack cleanly.
pub fn build_plan(doc: &PatchDocument, project_root: &Path, cfg: &AppConfig) -> PatchPlan {
    build_plan_with_overlay(doc, project_root, cfg).0
}

fn build_plan_with_overlay(
    doc: &PatchDocument,
    project_root: &Path,
    cfg: &AppConfig,
) -> (PatchPlan, HashMap<PathBuf, Option<String>>) {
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
            PatchOp::Copy {
                from,
                to,
                line_range,
            } => preview_copy(from, to, *line_range, project_root, cfg, &mut virtual_files),
            PatchOp::Download { url, to, extract } => {
                preview_download(url, to, *extract, project_root, cfg, &mut virtual_files)
            }
            PatchOp::RunCommand {
                command,
                shell,
                cwd,
            } => preview_run(command, *shell, cwd.as_deref(), project_root, cfg),
            PatchOp::Archive { from, to } => {
                preview_archive(from, to, project_root, cfg, &mut virtual_files)
            }
            PatchOp::Extract { from, to } => {
                preview_extract(from, to, project_root, cfg, &mut virtual_files)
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
            warnings: doc.warnings.clone(),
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
    let mut errors = Vec::new();
    let mut records_updated = false;
    let mut packed_context: Option<(String, Vec<String>)> = None;

    for (p_idx, p) in plan.previews.iter().enumerate() {
        if control.is_cancelled() {
            errors.push("Operation cancelled by user.".into());
            break;
        }
        let Some(action) = &p.action else {
            continue;
        };
        let rec_idx = preview_to_record[p_idx];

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
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(outcome.summary_note);
                        }
                    }
                    Err(e) => {
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
                        if control.is_cancelled() {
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
                    if let Some(idx) = rec_idx {
                        op_records[idx].after_preview = Some(format!("Error: {msg}"));
                    }
                    errors.push(format!("{}: {msg}", p.title));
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
                        } else {
                            errors.push(format!("{}: {status_hdr}", p.title));
                            // Stop remaining commands on non-zero exit so dependent steps (e.g. git push after failed cargo test) do not run
                            break;
                        }
                    }
                    Err(e) => {
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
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
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(outcome.summary_note);
                        }
                    }
                    Err(e) => {
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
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
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!(
                                "Extracted {count} file(s) from '{from_rel}' into '{to_rel}'"
                            ));
                        }
                    }
                    Err(e) => {
                        if let Some(idx) = rec_idx {
                            op_records[idx].after_preview = Some(format!("Error: {e}"));
                        }
                        errors.push(format!("{}: {e}", p.title));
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
                        errors.push(format!("{}: {e}", p.title));
                    }
                }
            }
            other => match execute_planned_action(other) {
                Ok(()) => applied_count += 1,
                Err(e) => errors.push(format!("{}: {e}", p.title)),
            },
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

    Ok(ApplyReport {
        applied_count,
        backup,
        errors,
        packed_context,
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
                    |_, _, _| true,
                    |_, _| None,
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
                    &mut |_, _| None,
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
        Err(e) => OpPreview {
            badge: "NEW",
            title: rel_path.into(),
            status: OpStatus::Error(e),
            added_lines: 0,
            removed_lines: 0,
            danger_warning: None, diff_lines: vec![],
            action: None,
        },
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
                Err(e) => {
                    return OpPreview {
                        badge: "NEW",
                        title: rel_path.into(),
                        status: OpStatus::Error(e),
                        added_lines: 0,
                        removed_lines: 0,
                        danger_warning: None, diff_lines: vec![],
                        action: None,
                    }
                }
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
                danger_warning: None, diff_lines: vec![],
                action: None,
            }
        }
    };

    let raw_old = match vfs_read_file_text(virtual_files, &abs_path, project_root) {
        Ok(VfsFileState::Exists(s)) => s,
        Ok(VfsFileState::Deleted) => {
            return OpPreview {
                badge: "EDIT",
                title: rel_path.into(),
                status: OpStatus::Error(
                    "File (or its parent folder) was moved or deleted by an earlier operation in this patch."
                        .into(),
                ),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
        Ok(VfsFileState::Missing) => {
            return OpPreview {
                badge: "EDIT",
                title: rel_path.into(),
                status: OpStatus::Error(format!(
                    "Cannot read file '{rel_path}': file does not exist."
                )),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
        Err(e) => {
            return OpPreview {
                badge: "EDIT",
                title: rel_path.into(),
                status: OpStatus::Error(e),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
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
            Err(e) => {
                return OpPreview {
                    badge: "EDIT",
                    title: rel_path.into(),
                    status: OpStatus::Error(e),
                    added_lines: 0,
                    removed_lines: 0,
                    danger_warning: None, diff_lines: vec![],
                    action: None,
                }
            }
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
        Err(err) => OpPreview {
            badge: "EDIT",
            title: rel_path.into(),
            status: OpStatus::Error(err),
            added_lines: 0,
            removed_lines: 0,
            danger_warning: None, diff_lines: vec![],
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
            danger_warning: None, diff_lines: vec![],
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
            danger_warning: None, diff_lines: vec![],
            action: None,
        },
        Ok(abs_path) => {
            let has_v_children = has_virtual_children(virtual_files, &abs_path);
            let exists = match virtual_files.get(&abs_path) {
                Some(Some(_)) => true,
                Some(None) => has_v_children,
                None => {
                    has_v_children
                        || (!is_descendant_of_deleted_dir(virtual_files, &abs_path, project_root)
                            && abs_path.exists())
                }
            };
            if !exists {
                return OpPreview {
                    badge: "DEL",
                    title: rel_path.into(),
                    status: OpStatus::Error("Target file/folder does not exist.".into()),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            let is_dir = abs_path.is_dir() || has_v_children;
            if is_dir {
                mark_dir_deleted_in_vfs(&abs_path, virtual_files);
            } else {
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
) -> OpPreview {
    let title = format!("{from} -> {to}");
    if !cfg.allow_file_move {
        return OpPreview {
            badge: "MOV",
            title,
            status: OpStatus::Error("Blocked by settings: file move/rename is disabled.".into()),
            added_lines: 0,
            removed_lines: 0,
            danger_warning: None, diff_lines: vec![],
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
                danger_warning: None, diff_lines: vec![],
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
                danger_warning: None, diff_lines: vec![],
                action: None,
            }
        }
    };

    let has_v_children = has_virtual_children(virtual_files, &from_abs);
    let (is_dir, cached_content) = match virtual_files.get(&from_abs) {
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
    };

    if is_dir {
        if to_abs != from_abs && to_abs.starts_with(&from_abs) {
            return OpPreview {
                badge: "MOV",
                title,
                status: OpStatus::Error(format!(
                    "Cannot move directory '{from}' inside itself ('{to}')."
                )),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            };
        }
        remap_dir_in_vfs(&from_abs, &to_abs, virtual_files);
    } else {
        virtual_files.insert(from_abs.clone(), None);
        if let Some(txt) = cached_content {
            virtual_files.insert(to_abs.clone(), Some(txt));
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
) -> OpPreview {
    let title = match line_range {
        Some((s, e)) => format!("{from}:{s}-{e} -> {to}"),
        None => format!("{from} -> {to}"),
    };

    let from_abs = match resolve_safe_path(project_root, from, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "CPY",
                title,
                status: OpStatus::Error(e),
                added_lines: 0,
                removed_lines: 0,
                danger_warning: None, diff_lines: vec![],
                action: None,
            }
        }
    };
    let to_abs = match resolve_safe_path(project_root, to, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "CPY",
                title,
                status: OpStatus::Error(e),
                added_lines: 0,
                removed_lines: 0,
                danger_warning: None, diff_lines: vec![],
                action: None,
            }
        }
    };

    // Check source availability (virtual overlay first, then disk)
    let has_v_children = has_virtual_children(virtual_files, &from_abs);
    let (is_dir_src, source_text) = match virtual_files.get(&from_abs) {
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
    };

    // Binary file or directory copy (only allowed when no line slice is requested)
    if source_text.is_none() {
        if line_range.is_some() {
            return OpPreview {
                badge: "CPY",
                title,
                status: OpStatus::Error(format!(
                    "Cannot extract line slice from directory or non-UTF8 file '{from}'."
                )),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            };
        }
        if is_dir_src {
            copy_dir_in_vfs(&from_abs, &to_abs, virtual_files);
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
            return OpPreview {
                badge: "CPY",
                title,
                status: OpStatus::Error(format!(
                    "Line slice {start}-{end} is out of bounds ('{from}' has {} lines).",
                    lines.len()
                )),
                added_lines: 0,
                removed_lines: 0,
                danger_warning: None, diff_lines: vec![],
                action: None,
            };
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
        return OpPreview {
            badge: "GET",
            title,
            status: OpStatus::Error(
                "Blocked by settings: network downloads (@@GET) are disabled. Enable in Settings -> Patch Engine & Safety."
                    .into(),
            ),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
    }

    if let Err(e) = downloader::validate_download_url(url) {
        return OpPreview {
            badge: "GET",
            title,
            status: OpStatus::Error(e),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
    }

    let clean_to = to.trim_end_matches('/');
    if clean_to.is_empty() {
        return OpPreview {
            badge: "GET",
            title,
            status: OpStatus::Error("Destination path cannot be empty.".into()),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
    }

    let abs_path = match resolve_safe_path(project_root, clean_to, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "GET",
                title,
                status: OpStatus::Error(e),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
    };

    if !extract && (to.ends_with('/') || abs_path.is_dir()) {
        return OpPreview {
            badge: "GET",
            title,
            status: OpStatus::Error(
                "Destination is a directory. Specify a file path or add `(extract)` for archives."
                    .into(),
            ),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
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
        return OpPreview {
            badge: "RUN",
            title,
            status: OpStatus::Error(
                "Blocked by settings: shell commands (@@RUN) are disabled by default for safety. Enable in Settings -> Patch Engine & Safety."
                    .into(),
            ),
            danger_warning: runner::detect_danger_warning(command).map(String::from),
            added_lines: 0,
            removed_lines: 0,
            diff_lines: command
                .lines()
                .map(|l| DiffLine::Context(l.to_string()))
                .collect(),
            action: None,
        };
    }

    let cwd_abs = if let Some(rel) = cwd {
        match resolve_safe_path(project_root, rel, cfg) {
            Ok(p) => p,
            Err(e) => {
                return OpPreview {
                    badge: "RUN",
                    title,
                    status: OpStatus::Error(e),
                    danger_warning: runner::detect_danger_warning(command).map(String::from),
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                }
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
) -> OpPreview {
    let title = format!("{from} -> {to}");
    if let Err(e) = archive::detect_kind_by_name(to) {
        return OpPreview {
            badge: "ZIP",
            title,
            status: OpStatus::Error(e),
            danger_warning: None,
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
                badge: "ZIP",
                title,
                status: OpStatus::Error(e),
                danger_warning: None,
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
                badge: "ZIP",
                title,
                status: OpStatus::Error(e),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
    };

    let exists = match virtual_files.get(&from_abs) {
        Some(Some(_)) => true,
        Some(None) => false,
        None => from_abs.exists(),
    };
    if !exists {
        return OpPreview {
            badge: "ZIP",
            title,
            status: OpStatus::Error(format!("Source '{from}' does not exist.")),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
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
) -> OpPreview {
    let clean_to = to.trim_end_matches('/');
    let title = format!("{from} -> {clean_to}/");

    let from_abs = match resolve_safe_path(project_root, from, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "UNZIP",
                title,
                status: OpStatus::Error(e),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
    };
    if clean_to.is_empty() {
        return OpPreview {
            badge: "UNZIP",
            title,
            status: OpStatus::Error("Destination folder cannot be empty.".into()),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
    }
    let to_abs = match resolve_safe_path(project_root, clean_to, cfg) {
        Ok(p) => p,
        Err(e) => {
            return OpPreview {
                badge: "UNZIP",
                title,
                status: OpStatus::Error(e),
                danger_warning: None,
                added_lines: 0,
                removed_lines: 0,
                diff_lines: vec![],
                action: None,
            }
        }
    };

    let exists = match virtual_files.get(&from_abs) {
        Some(Some(_)) => true,
        Some(None) => false,
        None => from_abs.is_file(),
    };
    if !exists {
        return OpPreview {
            badge: "UNZIP",
            title,
            status: OpStatus::Error(format!("Archive file '{from}' does not exist.")),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
    }

    if let Err(e) = archive::detect_archive_kind(&from_abs, from) {
        return OpPreview {
            badge: "UNZIP",
            title,
            status: OpStatus::Error(e),
            danger_warning: None,
            added_lines: 0,
            removed_lines: 0,
            diff_lines: vec![],
            action: None,
        };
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
            Err(e) => {
                return OpPreview {
                    badge: "PACK",
                    title,
                    status: OpStatus::Error(e),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                }
            }
        };

        let content = match vfs_read_file_text(virtual_files, &abs, project_root) {
            Ok(VfsFileState::Exists(s)) => s,
            Ok(VfsFileState::Deleted) => {
                return OpPreview {
                    badge: "PACK",
                    title,
                    status: OpStatus::Error(format!(
                        "Requested file '{}' was moved or deleted by an earlier operation in this patch.",
                        item.path
                    )),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                }
            }
            Ok(VfsFileState::Missing) => {
                return OpPreview {
                    badge: "PACK",
                    title,
                    status: OpStatus::Error(format!(
                        "Cannot read requested file '{}': file does not exist.",
                        item.path
                    )),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                }
            }
            Err(e) => {
                return OpPreview {
                    badge: "PACK",
                    title,
                    status: OpStatus::Error(e),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                }
            }
        };

        let total_lines = content.lines().count();
        if let Some((start, end)) = item.line_range {
            if start == 0 || end < start || end > total_lines {
                return OpPreview {
                    badge: "PACK",
                    title,
                    status: OpStatus::Error(format!(
                        "Requested slice {start}-{end} is out of bounds ('{}' has {total_lines} lines).",
                        item.path
                    )),
                    danger_warning: None,
                    added_lines: 0,
                    removed_lines: 0,
                    diff_lines: vec![],
                    action: None,
                };
            }
            let slice_bytes: usize = content
                .lines()
                .skip(start - 1)
                .take(end - start + 1)
                .map(|l| l.len() + 4)
                .sum();
            est_tokens += slice_bytes / 4;
            diff_lines.push(DiffLine::Context(format!(
                "{}:{start}-{end} ({total_lines} lines total)",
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
fn expand_from_directives(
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixTargetSpec {
    pub op_idx: usize,
    pub path: String,
    pub failing_block_idx: Option<usize>,
}

/// Splits a PatchDocument into `(applied_doc, remaining_skipped_doc, remapped_fix_targets)`
/// based on excluded operation indices so partial applies keep skipped ops & Fix Mode intact.
pub fn split_document_by_exclusions(
    doc: &PatchDocument,
    excluded: &std::collections::HashSet<usize>,
    active_fix_targets: &[FixTargetSpec],
) -> (PatchDocument, Option<PatchDocument>, Vec<FixTargetSpec>) {
    let mut applied_ops = Vec::new();
    let mut skipped_ops = Vec::new();
    let mut old_to_new_skipped = HashMap::new();

    for (idx, op) in doc.operations.iter().enumerate() {
        if excluded.contains(&idx) {
            let new_idx = skipped_ops.len();
            old_to_new_skipped.insert(idx, new_idx);
            skipped_ops.push(op.clone());
        } else {
            applied_ops.push(op.clone());
        }
    }

    let remapped_targets: Vec<FixTargetSpec> = active_fix_targets
        .iter()
        .filter_map(|t| {
            old_to_new_skipped.get(&t.op_idx).map(|&new_idx| FixTargetSpec {
                op_idx: new_idx,
                path: t.path.clone(),
                failing_block_idx: t.failing_block_idx,
            })
        })
        .collect();

    let applied_doc = PatchDocument {
        operations: applied_ops,
        warnings: doc.warnings.clone(),
    };
    let remaining_doc = if skipped_ops.is_empty() {
        None
    } else {
        Some(PatchDocument {
            operations: skipped_ops,
            warnings: Vec::new(),
        })
    };

    (applied_doc, remaining_doc, remapped_targets)
}

/// Extracts the 0-based failing block index from an error string like "Block #6 ('...'): ..."
pub fn extract_failing_block_idx(err_msg: &str) -> Option<usize> {
    let pos = err_msg.find("Block #")?;
    let digits: String = err_msg[pos + 7..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let one_based: usize = digits.parse().ok()?;
    one_based.checked_sub(1)
}

fn op_primary_path(op: &PatchOp) -> String {
    match op {
        PatchOp::NewFile { path, .. }
        | PatchOp::EditFile { path, .. }
        | PatchOp::Delete { path } => path.replace('\\', "/").to_lowercase(),
        PatchOp::Move { to, .. }
        | PatchOp::Copy { to, .. }
        | PatchOp::Download { to, .. }
        | PatchOp::Archive { to, .. }
        | PatchOp::Extract { to, .. } => to.replace('\\', "/").to_lowercase(),
        PatchOp::RunCommand { command, .. } => command.trim().to_lowercase(),
        PatchOp::PackRequest { items, .. } => items
            .first()
            .map(|i| i.path.replace('\\', "/").to_lowercase())
            .unwrap_or_else(|| "@@pack".into()),
    }
}

/// Surgically merges AI fixes for one or more failed operations/blocks into an existing PatchDocument.
/// Returns `(merged_doc, remaining_unmatched_targets, summary_message)`.
/// Any companion operations for other/new files returned by AI are preserved cleanly.
pub fn merge_fixes_into_document(
    base: &PatchDocument,
    targets: &[FixTargetSpec],
    fix_doc: &PatchDocument,
) -> Result<(PatchDocument, Vec<FixTargetSpec>, String), String> {
    if targets.is_empty() {
        return Err("No active fix targets.".into());
    }

    let mut merged = base.clone();
    let mut used_fix_indices = std::collections::HashSet::new();
    let mut remaining_targets = Vec::new();
    let mut merged_notes = Vec::new();

    for target in targets {
        let Some(base_op) = merged.operations.get(target.op_idx) else {
            continue;
        };
        let target_key = op_primary_path(base_op);

        let match_pos = fix_doc
            .operations
            .iter()
            .enumerate()
            .find(|(idx, op)| !used_fix_indices.contains(idx) && op_primary_path(op) == target_key)
            .map(|(idx, _)| idx);

        let Some(pos) = match_pos else {
            remaining_targets.push(target.clone());
            continue;
        };

        used_fix_indices.insert(pos);
        let incoming_op = fix_doc.operations[pos].clone();

        let note = match (&mut merged.operations[target.op_idx], incoming_op) {
            (
                PatchOp::EditFile {
                    path,
                    blocks: old_blocks,
                },
                PatchOp::EditFile {
                    blocks: new_blocks, ..
                },
            ) => {
                if old_blocks.len() > 1
                    && new_blocks.len() == 1
                    && target.failing_block_idx.is_some_and(|bi| bi < old_blocks.len())
                {
                    let bi = target.failing_block_idx.unwrap();
                    let incoming = new_blocks.into_iter().next().unwrap();
                    // If the incoming fix targets the same anchor as another existing block
                    // (e.g., AI consolidated Block #1 + #2 into one block), drop the duplicate sibling
                    // instead of inserting the same anchor twice.
                    let dup_indices: Vec<usize> = old_blocks
                        .iter()
                        .enumerate()
                        .filter(|(idx, b)| *idx != bi && edit_targets_overlap(&b.target, &incoming.target))
                        .map(|(idx, _)| idx)
                        .collect();
                    if !dup_indices.is_empty() {
                        let first_slot = *dup_indices.first().unwrap();
                        let replace_at = first_slot.min(bi);
                        old_blocks[replace_at] = incoming;
                        let mut to_remove: Vec<usize> = dup_indices
                            .into_iter()
                            .chain(std::iter::once(bi))
                            .filter(|&i| i != replace_at)
                            .collect();
                        to_remove.sort_unstable_by(|a, b| b.cmp(a));
                        to_remove.dedup();
                        for rm in to_remove {
                            old_blocks.remove(rm);
                        }
                        format!("consolidated Block #{} in '{path}'", replace_at + 1)
                    } else {
                        old_blocks[bi] = incoming;
                        format!("Block #{} in '{path}'", bi + 1)
                    }
                } else {
                    *old_blocks = new_blocks;
                    format!("'{path}'")
                }
            }
            (slot, replacement_op) => {
                let lbl = op_primary_path(&replacement_op);
                *slot = replacement_op;
                format!("'{lbl}'")
            }
        };
        merged_notes.push(note);
    }

    if merged_notes.is_empty() {
        return Err("Incoming patch does not target any of the active failing files.".into());
    }

    // Handle companion operations returned by AI (new files or related edits on other files)
    let mut extras = 0usize;
    for (idx, op) in fix_doc.operations.iter().enumerate() {
        if used_fix_indices.contains(&idx) {
            continue;
        }
        // If AI sent an updated @@NEW for an existing @@NEW on the same file, replace it in-place to avoid duplicate writes
        if let PatchOp::NewFile { path, .. } = op {
            let key = path.replace('\\', "/").to_lowercase();
            if let Some(existing) = merged.operations.iter_mut().find(|m| {
                matches!(m, PatchOp::NewFile { path: p, .. } if p.replace('\\', "/").to_lowercase() == key)
            }) {
                *existing = op.clone();
                extras += 1;
                continue;
            }
        }
        merged.operations.push(op.clone());
        extras += 1;
    }

    let mut summary = if merged_notes.len() == 1 {
        format!(
            "Merged fix for {} (other operations preserved).",
            merged_notes[0]
        )
    } else if merged_notes.len() <= 2 {
        format!(
            "Merged fixes for {} file(s): {} (other operations preserved).",
            merged_notes.len(),
            merged_notes.join(", ")
        )
    } else {
        format!(
            "Merged fixes for {} file(s): {} (+{} more; other operations preserved).",
            merged_notes.len(),
            merged_notes[..2].join(", "),
            merged_notes.len() - 2
        )
    };
    if extras > 0 {
        summary.push_str(&format!(" (+{extras} companion op(s) included)"));
    }
    if !remaining_targets.is_empty() {
        summary.push_str(&format!(
            " ({} failed target(s) still waiting for fix)",
            remaining_targets.len()
        ));
    }

    Ok((merged, remaining_targets, summary))
}

/// Convenience wrapper for single-target fix merges
#[cfg(test)]
pub fn merge_fix_into_document(
    base: &PatchDocument,
    op_idx: usize,
    failing_block_idx: Option<usize>,
    fix_doc: &PatchDocument,
) -> Result<(PatchDocument, String), String> {
    let target = FixTargetSpec {
        op_idx,
        path: base
            .operations
            .get(op_idx)
            .map(op_primary_path)
            .unwrap_or_default(),
        failing_block_idx,
    };
    let (doc, _, msg) = merge_fixes_into_document(base, &[target], fix_doc)?;
    Ok((doc, msg))
}

fn normalize_anchor_text(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Detects when two edit blocks target the exact same anchor (or overlapping line ranges)
/// so Fix Mode consolidates them cleanly instead of duplicating insertions.
fn edit_targets_overlap(a: &EditTarget, b: &EditTarget) -> bool {
    match (a, b) {
        (EditTarget::InsertBefore(x), EditTarget::InsertBefore(y))
        | (EditTarget::InsertAfter(x), EditTarget::InsertAfter(y)) => {
            normalize_anchor_text(x) == normalize_anchor_text(y)
        }
        (
            EditTarget::Find(FindPattern::Exact(x)),
            EditTarget::Find(FindPattern::Exact(y)),
        ) => normalize_anchor_text(x) == normalize_anchor_text(y),
        (
            EditTarget::Find(FindPattern::Range { start: s1, end: e1 }),
            EditTarget::Find(FindPattern::Range { start: s2, end: e2 }),
        ) => {
            normalize_anchor_text(s1) == normalize_anchor_text(s2)
                && normalize_anchor_text(e1) == normalize_anchor_text(e2)
        }
        (
            EditTarget::Sub {
                old: o1,
                replace_all: r1,
            },
            EditTarget::Sub {
                old: o2,
                replace_all: r2,
            },
        ) => o1 == o2 && r1 == r2,
        (
            EditTarget::LineRange { start: s1, end: e1 },
            EditTarget::LineRange { start: s2, end: e2 },
        ) => *s1 <= *e2 && *s2 <= *e1,
        _ => false,
    }
}

/// Formats a compact 1-line-per-block summary of an @@EDIT so AI can see sibling blocks (prevents overlapping @@LINE / duplicate edits)
fn summarize_op_blocks(op: Option<&PatchOp>, failing_block_idx: Option<usize>) -> String {
    let Some(PatchOp::EditFile { path, blocks }) = op else {
        return String::new();
    };
    if blocks.len() <= 1 {
        return String::new();
    }
    let mut out = format!("\nCurrent blocks in `@@EDIT {path}`:\n");
    for (idx, b) in blocks.iter().enumerate() {
        let mark = if failing_block_idx == Some(idx) {
            " [FAILED]"
        } else {
            ""
        };
        let desc = match &b.target {
            EditTarget::Find(FindPattern::Exact(s)) => {
                let first: String = s.lines().next().unwrap_or("").trim().chars().take(36).collect();
                format!("@@FIND `{first}`")
            }
            EditTarget::Find(FindPattern::Range { start, .. }) => {
                let first: String = start.lines().next().unwrap_or("").trim().chars().take(36).collect();
                format!("@@FIND `{first}` @@...")
            }
            EditTarget::InsertAfter(s) => {
                let first: String = s.lines().next().unwrap_or("").trim().chars().take(36).collect();
                format!("@@AFTER `{first}`")
            }
            EditTarget::InsertBefore(s) => {
                let first: String = s.lines().next().unwrap_or("").trim().chars().take(36).collect();
                format!("@@BEFORE `{first}`")
            }
            EditTarget::Sub { old, replace_all } => {
                let kw = if *replace_all { "@@SUB*" } else { "@@SUB" };
                let short: String = old.chars().take(36).collect();
                format!("{kw} `{short}`")
            }
            EditTarget::Regex { pattern, replace_all } => {
                let kw = if *replace_all { "@@REGEX*" } else { "@@REGEX" };
                let short: String = pattern.chars().take(36).collect();
                format!("{kw} `{short}`")
            }
            EditTarget::LineRange { start, end } => format!("@@LINE {start}-{end}"),
            EditTarget::Dedup { .. } => "@@DEDUP".into(),
            EditTarget::Sort { .. } => "@@SORT".into(),
            EditTarget::Trim { .. } => "@@TRIM".into(),
            EditTarget::Wrap { .. } => "@@WRAP".into(),
            EditTarget::Format(_) => "@@FMT".into(),
            EditTarget::Case { .. } => "@@CASE".into(),
        };
        out.push_str(&format!("  - Block #{}{mark}: {desc}\n", idx + 1));
    }
    out
}

/// Builds one compact combined error report for multiple failing operations in a patch
pub fn build_multi_error_context_for_fix(
    project_root: &Path,
    failed_items: &[(usize, String, String, usize, Option<PatchOp>)],
    other_valid_ops: usize,
    doc: Option<&PatchDocument>,
    cfg: &AppConfig,
) -> String {
    let total_failed = failed_items.len();
    let mut out = format!(
        "{total_failed} operation(s) failed in the patch ({other_valid_ops} other operation(s) are already valid — do NOT repeat them):\n\n"
    );

    for (idx, (op_idx, rel_path, err_msg, total_blocks, op)) in failed_items.iter().enumerate() {
        out.push_str(&format!(
            "--- ERROR {}/{total_failed}: `{rel_path}` ---\n",
            idx + 1
        ));
        let failing_b = extract_failing_block_idx(err_msg);
        out.push_str(&build_context_with_staged_state(
            project_root,
            rel_path,
            err_msg,
            doc,
            *op_idx,
            failing_b,
            cfg,
        ));
        out.push_str(&summarize_op_blocks(op.as_ref(), failing_b));
        if *total_blocks > 1 {
            if let Some(bi) = failing_b {
                out.push_str(&format!(
                    "(Only Block #{} of {total_blocks} failed in `{rel_path}` — output ONLY a single-block @@EDIT for Block #{}, or output all blocks for `{rel_path}` if you want to replace/consolidate them.)\n",
                    bi + 1,
                    bi + 1
                ));
            }
        }
        out.push('\n');
    }

    out.push_str(&format!(
        "[AiPatch Multi-Fix Mode]: Reply with ONE patch block containing ONLY fixes for the {total_failed} failed file(s) above (you may also include an extra/new file ONLY if directly required by the fix). AiPatch will merge everything in-place automatically.\n"
    ));
    out
}

/// Builds a compact, Fix-Mode-aware error context instructing AI to return ONLY the failing block/file
#[allow(clippy::too_many_arguments)]
pub fn build_smart_error_context_for_fix(
    project_root: &Path,
    rel_path: &str,
    err_msg: &str,
    total_blocks_in_op: usize,
    other_valid_ops: usize,
    current_op: Option<&PatchOp>,
    doc: Option<&PatchDocument>,
    op_idx: usize,
    cfg: &AppConfig,
) -> String {
    let failing_b = extract_failing_block_idx(err_msg);
    let mut base = build_context_with_staged_state(
        project_root,
        rel_path,
        err_msg,
        doc,
        op_idx,
        failing_b,
        cfg,
    );
    base.push_str(&summarize_op_blocks(current_op, failing_b));

    let scope_note = if total_blocks_in_op > 1 {
        if let Some(bi) = failing_b {
            format!(
                "\n[AiPatch Fix Mode]: Only Block #{} failed ({} other block(s) in `{}` and {} other file(s) are already valid). Reply with ONLY a single-block @@EDIT {} fixing Block #{} (or output all blocks for `{}` to replace/consolidate them) — do NOT repeat other files.\n",
                bi + 1,
                total_blocks_in_op - 1,
                rel_path,
                other_valid_ops,
                rel_path,
                bi + 1,
                rel_path
            )
        } else {
            format!(
                "\n[AiPatch Fix Mode]: Reply with ONLY the corrected @@EDIT {} ({} other file(s) are already valid — do NOT repeat them).\n",
                rel_path, other_valid_ops
            )
        }
    } else if other_valid_ops > 0 {
        format!(
            "\n[AiPatch Fix Mode]: Reply with ONLY the corrected @@EDIT {} ({} other file(s) are already valid — do NOT repeat them).\n",
            rel_path, other_valid_ops
        )
    } else {
        String::new()
    };

    if !scope_note.is_empty() {
        base.push_str(&scope_note);
    }
    base
}

fn build_context_with_staged_state(
    project_root: &Path,
    rel_path: &str,
    err_msg: &str,
    doc: Option<&PatchDocument>,
    op_idx: usize,
    failing_block_idx: Option<usize>,
    cfg: &AppConfig,
) -> String {
    let abs = project_root.join(rel_path);
    let disk_content = fs::read_to_string(&abs)
        .ok()
        .map(|s| s.replace("\r\n", "\n"));

    let (effective_content, staged_changed, has_prior_non_line_blocks) = match doc {
        Some(d) => resolve_staged_content_before_failure(
            d,
            op_idx,
            failing_block_idx,
            rel_path,
            &abs,
            disk_content.clone(),
            project_root,
            cfg,
        ),
        None => (disk_content, false, false),
    };

    let staged_note = if staged_changed {
        if has_prior_non_line_blocks {
            Some("Note: Excerpt reflects in-memory state AFTER earlier valid block(s)/op(s) in this patch (do NOT revert them). Match @@FIND/@@AFTER/@@SUB against this excerpt; avoid @@LINE (@@LINE runs before @@FIND).\n")
        } else {
            Some("Note: Excerpt reflects in-memory state AFTER earlier valid op(s) in this patch (do NOT revert them).\n")
        }
    } else {
        None
    };

    build_smart_error_context_from_text(rel_path, err_msg, effective_content, staged_note)
}

/// Simulates earlier valid operations (`0..op_idx`) and earlier blocks in the failing `@@EDIT`
/// so error excerpts and line numbers match `Closest line ~L` 100% consistently.
#[allow(clippy::too_many_arguments)]
fn resolve_staged_content_before_failure(
    doc: &PatchDocument,
    op_idx: usize,
    failing_block_idx: Option<usize>,
    rel_path: &str,
    abs_path: &Path,
    disk_content: Option<String>,
    project_root: &Path,
    cfg: &AppConfig,
) -> (Option<String>, bool, bool) {
    let mut virtual_files = HashMap::new();
    let mut base_content = disk_content.clone();
    let mut staged_changed = false;

    if op_idx > 0 && op_idx <= doc.operations.len() {
        let prefix_doc = PatchDocument {
            operations: doc.operations[..op_idx].to_vec(),
            warnings: Vec::new(),
        };
        let (_, vfiles) = build_plan_with_overlay(&prefix_doc, project_root, cfg);
        if let Some(overlay_entry) = vfiles.get(abs_path) {
            base_content = overlay_entry.as_ref().map(|s| s.replace("\r\n", "\n"));
            staged_changed = base_content != disk_content;
        }
        virtual_files = vfiles;
    }

    let Some(snapshot_lf) = base_content.clone() else {
        return (None, staged_changed, false);
    };

    let Some(PatchOp::EditFile { blocks, .. }) = doc.operations.get(op_idx) else {
        return (Some(snapshot_lf), staged_changed, false);
    };
    let Some(bi) = failing_block_idx.filter(|&i| i < blocks.len()) else {
        return (Some(snapshot_lf), staged_changed, false);
    };

    // Determine which blocks ran before `bi` according to `apply_blocks_in_memory` order
    let mut pre_blocks = Vec::new();
    let mut has_prior_non_line = false;
    match &blocks[bi].target {
        EditTarget::LineRange { start, .. } => {
            for (idx, b) in blocks.iter().enumerate() {
                if idx == bi {
                    continue;
                }
                if let EditTarget::LineRange { start: s, end: e } = b.target {
                    // Only earlier LineRange blocks with strictly higher non-overlapping start ran before `bi`
                    if s > *start && e >= s && *start > 0 {
                        pre_blocks.push(b);
                    }
                }
            }
        }
        _ => {
            for (idx, b) in blocks.iter().enumerate() {
                if matches!(b.target, EditTarget::LineRange { .. }) || idx < bi {
                    if !matches!(b.target, EditTarget::LineRange { .. }) {
                        has_prior_non_line = true;
                    }
                    pre_blocks.push(b);
                }
            }
        }
    }

    if pre_blocks.is_empty() {
        return (Some(snapshot_lf), staged_changed, false);
    }

    let mut resolved_pre = Vec::with_capacity(pre_blocks.len());
    for b in pre_blocks {
        let Ok(expanded) = expand_from_directives(
            &b.replacement,
            rel_path,
            Some(&snapshot_lf),
            project_root,
            cfg,
            &virtual_files,
        ) else {
            return (Some(snapshot_lf), staged_changed, false);
        };
        resolved_pre.push(EditBlock {
            target: b.target.clone(),
            replacement: expanded,
        });
    }

    match apply_blocks_in_memory(&snapshot_lf, &resolved_pre, cfg.enable_fuzzy_matching) {
        Ok((staged_lf, _)) => {
            let changed = staged_lf != snapshot_lf || staged_changed;
            (Some(staged_lf), changed, has_prior_non_line)
        }
        Err(_) => (Some(snapshot_lf), staged_changed, false),
    }
}

/// Builds a token-efficient error context for AI (sends only ±25 lines around the conflict instead of whole huge files)
#[cfg(test)]
pub fn build_smart_error_context(project_root: &Path, rel_path: &str, err_msg: &str) -> String {
    let abs = project_root.join(rel_path);
    let disk_content = fs::read_to_string(&abs)
        .ok()
        .map(|s| s.replace("\r\n", "\n"));
    build_smart_error_context_from_text(rel_path, err_msg, disk_content, None)
}

fn build_smart_error_context_from_text(
    rel_path: &str,
    err_msg: &str,
    file_content: Option<String>,
    staged_note: Option<&str>,
) -> String {
    let mut payload = format!("Patch failed on `{rel_path}`:\n{err_msg}\n\n");
    if let Some(note) = staged_note {
        payload.push_str(note);
        payload.push('\n');
    }

    let Some(content) = file_content else {
        payload.push_str(
            "Note: this file does not exist on disk at that relative path. Please check the path or use @@NEW.\n",
        );
        return payload;
    };

    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();

    // Small files (<= 80 lines) are already cheap — send them in full
    if total <= 80 {
        payload.push_str(&format!(
            "Current file ({total} lines) — reply with corrected @@EDIT using @@LINE, @@AFTER/@@BEFORE, or exact @@FIND:\n=== FILE: {rel_path} ===\n"
        ));
        for (idx, line) in lines.iter().enumerate() {
            payload.push_str(&format!("{}| {}\n", idx + 1, line));
        }
        return payload;
    }

    // Extract candidate line numbers from the error message (~L123, line 123, @@LINE 120-130, or quoted hint)
    let mut anchors: Vec<usize> = Vec::new();
    for marker in ["~L", "(line ", "@@LINE "] {
        if let Some(pos) = err_msg.find(marker) {
            let digits: String = err_msg[pos + marker.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(ln) = digits.parse::<usize>() {
                if ln >= 1 {
                    anchors.push(ln.min(total));
                }
            }
        }
    }

    // Extract ('hint') from "Block #N ('hint'): ..." to locate all matching/ambiguous occurrences across the entire file
    if let Some(start) = err_msg.find("('") {
        if let Some(end_rel) = err_msg[start + 2..].find("'):") {
            let hint = err_msg[start + 2..start + 2 + end_rel].trim();
            if hint.len() >= 3 {
                let mut exact_hits = Vec::new();
                for (idx, l) in lines.iter().enumerate() {
                    if l.contains(hint) {
                        exact_hits.push(idx + 1);
                        if exact_hits.len() >= 4 {
                            break;
                        }
                    }
                }
                if !exact_hits.is_empty() {
                    anchors.extend(exact_hits);
                }
            }
        }
    }

    anchors.sort_unstable();
    anchors.dedup();

    if !anchors.is_empty() {
        let radius = if anchors.len() == 1 { 25 } else { 10 };
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for ln in anchors.into_iter().take(4) {
            let s = ln.saturating_sub(radius).max(1);
            let e = (ln + radius).min(total);
            if let Some(last) = ranges.last_mut() {
                if s <= last.1 + 3 {
                    last.1 = last.1.max(e);
                    continue;
                }
            }
            ranges.push((s, e));
        }

        payload.push_str(&format!(
            "Relevant excerpt(s) from `{rel_path}` (total {total} lines) — reply with corrected @@EDIT using @@LINE, @@AFTER/@@BEFORE, or exact @@FIND:\n=== FILE: {rel_path} ===\n"
        ));
        for (r_idx, (s, e)) in ranges.iter().enumerate() {
            if r_idx > 0 {
                payload.push_str("...\n");
            }
            for ln in *s..=*e {
                payload.push_str(&format!("{ln}| {}\n", lines[ln - 1]));
            }
        }
        return payload;
    }

    // Fallback when no anchor was found: send a compact structural outline instead of dumping hundreds of lines
    payload.push_str(&format!(
        "Compact outline of `{rel_path}` ({total} lines; ask if you need a specific line range):\n=== OUTLINE: {rel_path} ===\n"
    ));
    let mut outline_count = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        let is_symbol = t.starts_with("pub fn ")
            || t.starts_with("fn ")
            || t.starts_with("pub struct ")
            || t.starts_with("struct ")
            || t.starts_with("pub enum ")
            || t.starts_with("enum ")
            || t.starts_with("impl ")
            || t.starts_with("class ")
            || t.starts_with("def ")
            || t.starts_with("function ")
            || t.starts_with("export ")
            || t.starts_with("func ")
            || t.starts_with("## ");
        if is_symbol {
            payload.push_str(&format!("{}| {}\n", idx + 1, line.trim_end()));
            outline_count += 1;
            if outline_count >= 60 {
                break;
            }
        }
    }
    if outline_count == 0 {
        for (idx, line) in lines.iter().take(35).enumerate() {
            payload.push_str(&format!("{}| {}\n", idx + 1, line));
        }
        payload.push_str("...\n");
        let tail_start = total.saturating_sub(20);
        for (idx, line) in lines.iter().enumerate().skip(tail_start) {
            payload.push_str(&format!("{}| {}\n", idx + 1, line));
        }
    }

    payload
}

/// Applies all edit blocks to an in-memory file buffer
fn apply_blocks_in_memory(
    original: &str,
    blocks: &[EditBlock],
    enable_fuzzy: bool,
) -> Result<(String, Vec<&'static str>), String> {
    let mut content = original.to_string();
    let mut strategies = Vec::new();

    // Separate @@LINE edits while preserving exact original 0-based indices for surgical Fix Mode merging
    let mut line_blocks: Vec<(usize, usize, usize, &str)> = Vec::new();
    let mut text_blocks: Vec<(usize, &EditTarget, &str)> = Vec::new();

    for (orig_idx, b) in blocks.iter().enumerate() {
        match &b.target {
            EditTarget::LineRange { start, end } => {
                line_blocks.push((orig_idx, *start, *end, b.replacement.as_str()));
            }
            other => {
                text_blocks.push((orig_idx, other, b.replacement.as_str()));
            }
        }
    }

    // 1. Apply @@LINE edits in descending order (bottom to top)
    if !line_blocks.is_empty() {
        line_blocks.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.0.cmp(&a.0))
        });
        for w in line_blocks.windows(2) {
            if w[1].2 >= w[0].1 {
                // Report the higher-numbered block as failing so Fix Mode targets the newer conflicting block clearly
                let (failed, other) = if w[0].0 > w[1].0 {
                    (w[0], w[1])
                } else {
                    (w[1], w[0])
                };
                return Err(format!(
                    "Block #{} ('@@LINE {}-{}'): Overlapping @@LINE range with Block #{} ('@@LINE {}-{}') in the same @@EDIT.",
                    failed.0 + 1,
                    failed.1,
                    failed.2,
                    other.0 + 1,
                    other.1,
                    other.2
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

        for (orig_idx, start, end, replacement) in line_blocks {
            if end > lines.len() {
                return Err(format!(
                    "Block #{} ('@@LINE {start}-{end}'): @@LINE {start}-{end} is out of bounds (file has {} lines).",
                    orig_idx + 1,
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

    // 2. Apply @@FIND, @@AFTER, @@BEFORE, and @@SUB edits sequentially with exact original block numbers
    for (orig_idx, target, replacement) in text_blocks {
        let block_no = orig_idx + 1;
        let preview_hint = match target {
            EditTarget::Find(FindPattern::Exact(s))
            | EditTarget::InsertAfter(s)
            | EditTarget::InsertBefore(s)
            | EditTarget::Sub { old: s, .. }
            | EditTarget::Regex { pattern: s, .. } => s.lines().next().unwrap_or("").trim(),
            EditTarget::Find(FindPattern::Range { start, .. }) => {
                start.lines().next().unwrap_or("").trim()
            }
            EditTarget::Dedup { .. } => "@@DEDUP",
            EditTarget::Sort { .. } => "@@SORT",
            EditTarget::Trim { .. } => "@@TRIM",
            EditTarget::Wrap { .. } => "@@WRAP",
            EditTarget::Format(_) => "@@FMT",
            EditTarget::Case { .. } => "@@CASE",
            EditTarget::LineRange { .. } => "",
        };
        let short_hint: String = preview_hint.chars().take(48).collect();

        match target {
            EditTarget::Find(FindPattern::Exact(needle)) => {
                let (updated, strat) =
                    replace_exact_or_fuzzy(&content, needle, replacement, enable_fuzzy)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                content = updated;
                strategies.push(strat);
            }
            EditTarget::Find(FindPattern::Range { start, end }) => {
                let (updated, strat) =
                    replace_wildcard_range(&content, start, end, replacement, enable_fuzzy)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                content = updated;
                strategies.push(strat);
            }
            EditTarget::InsertAfter(anchor) => {
                let (updated, strat) =
                    insert_relative_or_fuzzy(&content, anchor, replacement, true, enable_fuzzy)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                content = updated;
                strategies.push(strat);
            }
            EditTarget::InsertBefore(anchor) => {
                let (updated, strat) =
                    insert_relative_or_fuzzy(&content, anchor, replacement, false, enable_fuzzy)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                content = updated;
                strategies.push(strat);
            }
            EditTarget::Sub { old, replace_all } => {
                let (updated, strat) =
                    substitute_inline(&content, old, replacement, *replace_all)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                content = updated;
                strategies.push(strat);
            }
            EditTarget::Regex {
                pattern,
                replace_all,
            } => {
                let (updated, count) =
                    transforms::regex_replace(&content, pattern, replacement, *replace_all, false)
                        .map_err(|e| format!("Block #{block_no} ('{short_hint}'): {e}"))?;
                if count == 0 {
                    let kw = if *replace_all { "@@REGEX*" } else { "@@REGEX" };
                    return Err(format!(
                        "Block #{block_no} ('{short_hint}'): {kw} pattern matched 0 places."
                    ));
                }
                if !*replace_all && count > 1 {
                    return Err(format!(
                        "Block #{block_no} ('{short_hint}'): Ambiguous @@REGEX matched {count} places. Make pattern more specific or use @@REGEX* to replace all."
                    ));
                }
                content = updated;
                strategies.push(if *replace_all { "RegexAll" } else { "Regex" });
            }
            EditTarget::Dedup {
                case_insensitive,
                line_range,
            } => {
                let ci = *case_insensitive;
                content = transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::dedup_lines(s, ci)
                })
                .map_err(|e| format!("Block #{block_no} ('@@DEDUP'): {e}"))?;
                strategies.push(if ci { "Dedup(i)" } else { "Dedup" });
            }
            EditTarget::Sort { mode, line_range } => {
                let m = *mode;
                content = transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::sort_lines(s, m)
                })
                .map_err(|e| format!("Block #{block_no} ('@@SORT'): {e}"))?;
                strategies.push("Sort");
            }
            EditTarget::Trim { mode, line_range } => {
                let m = *mode;
                content = transforms::apply_to_line_range(&content, *line_range, |s| match m {
                    TrimMode::Default => transforms::trim_lines(s, false, true, true),
                    TrimMode::Both => transforms::trim_lines(s, true, true, false),
                    TrimMode::EmptyOnly => transforms::remove_empty_lines(s),
                })
                .map_err(|e| format!("Block #{block_no} ('@@TRIM'): {e}"))?;
                strategies.push("Trim");
            }
            EditTarget::Wrap {
                prefix,
                suffix,
                line_range,
            } => {
                content = transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::add_prefix_suffix(s, prefix, suffix, true)
                })
                .map_err(|e| format!("Block #{block_no} ('@@WRAP'): {e}"))?;
                strategies.push("Wrap");
            }
            EditTarget::Format(fmt) => match fmt {
                FormatMode::JsonPretty => {
                    let had_nl = content.ends_with('\n');
                    let mut formatted = transforms::format_json(&content, true)
                        .map_err(|e| format!("Block #{block_no} ('@@FMT json'): {e}"))?;
                    if had_nl {
                        formatted.push('\n');
                    }
                    content = formatted;
                    strategies.push("FmtJSON");
                }
                FormatMode::JsonMinify => {
                    let had_nl = content.ends_with('\n');
                    let mut formatted = transforms::format_json(&content, false)
                        .map_err(|e| format!("Block #{block_no} ('@@FMT json-min'): {e}"))?;
                    if had_nl {
                        formatted.push('\n');
                    }
                    content = formatted;
                    strategies.push("FmtJSONMin");
                }
                FormatMode::Lf => {
                    strategies.push("FmtLF");
                }
                FormatMode::Crlf => {
                    strategies.push("FmtCRLF");
                }
            },
            EditTarget::Case { mode, line_range } => {
                let m = *mode;
                content = transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::convert_case(s, m)
                })
                .map_err(|e| format!("Block #{block_no} ('@@CASE'): {e}"))?;
                strategies.push("Case");
            }
            EditTarget::LineRange { .. } => {}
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

/// Inserts new lines immediately after (is_after=true) or before (is_after=false) a unique anchor
fn insert_relative_or_fuzzy(
    content: &str,
    anchor: &str,
    insertion: &str,
    is_after: bool,
    enable_fuzzy: bool,
) -> Result<(String, &'static str), String> {
    let kw = if is_after { "@@AFTER" } else { "@@BEFORE" };
    if insertion.is_empty() {
        return Ok((content.to_string(), if is_after { "After" } else { "Before" }));
    }

    let matches: Vec<usize> = content.match_indices(anchor).map(|(idx, _)| idx).collect();
    if matches.len() == 1 {
        let start = matches[0];
        let end = start + anchor.len();
        let mut res = String::with_capacity(content.len() + insertion.len() + 1);
        if is_after {
            res.push_str(&content[..end]);
            res.push('\n');
            res.push_str(insertion);
            res.push_str(&content[end..]);
        } else {
            res.push_str(&content[..start]);
            res.push_str(insertion);
            res.push('\n');
            res.push_str(&content[start..]);
        }
        return Ok((res, if is_after { "After" } else { "Before" }));
    }
    if matches.len() > 1 {
        return Err(format!(
            "Ambiguous {kw}: matched {} places. Add 1-2 more unique context lines.",
            matches.len()
        ));
    }

    if !enable_fuzzy {
        return Err(format!(
            "{kw} anchor not found (exact match failed).{}",
            suggest_closest_line(content, anchor)
        ));
    }

    let content_lines: Vec<&str> = content.split('\n').collect();
    let anchor_lines: Vec<&str> = anchor.split('\n').collect();
    let n = anchor_lines.len();
    if n == 0 || n > content_lines.len() {
        return Err(format!("{kw} anchor not found in file."));
    }

    let mut fuzzy_hits = Vec::new();
    for i in 0..=(content_lines.len() - n) {
        if (0..n).all(|j| content_lines[i + j].trim() == anchor_lines[j].trim()) {
            fuzzy_hits.push(i);
        }
    }

    match fuzzy_hits.len() {
        1 => {
            let hit = fuzzy_hits[0];
            let insert_at = if is_after { hit + n } else { hit };
            let mut out: Vec<String> = content_lines[..insert_at]
                .iter()
                .map(|s| s.to_string())
                .collect();
            for l in insertion.split('\n') {
                out.push(l.to_string());
            }
            for l in &content_lines[insert_at..] {
                out.push(l.to_string());
            }
            Ok((
                out.join("\n"),
                if is_after {
                    "Fuzzy After"
                } else {
                    "Fuzzy Before"
                },
            ))
        }
        0 => Err(format!(
            "{kw} anchor not found (even with fuzzy whitespace matching).{}",
            suggest_closest_line(content, anchor)
        )),
        k => Err(format!(
            "Ambiguous fuzzy {kw}: matched {k} places. Add more context."
        )),
    }
}

/// Performs exact inline single (`@@SUB`) or global (`@@SUB*`) substitution without repeating surrounding lines
fn substitute_inline(
    content: &str,
    old: &str,
    replacement: &str,
    replace_all: bool,
) -> Result<(String, &'static str), String> {
    let matches: Vec<usize> = content.match_indices(old).map(|(idx, _)| idx).collect();
    if matches.is_empty() {
        let kw = if replace_all { "@@SUB*" } else { "@@SUB" };
        return Err(format!(
            "{kw} target not found in file.{}",
            suggest_closest_line(content, old)
        ));
    }

    if replace_all {
        Ok((content.replace(old, replacement), "SubAll"))
    } else if matches.len() == 1 {
        let start = matches[0];
        let end = start + old.len();
        let mut out = String::with_capacity(content.len() + replacement.len());
        out.push_str(&content[..start]);
        out.push_str(replacement);
        out.push_str(&content[end..]);
        Ok((out, "Sub"))
    } else {
        Err(format!(
            "Ambiguous @@SUB: matched {} places. Include more surrounding text or use @@SUB* to replace all.",
            matches.len()
        ))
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
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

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
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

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
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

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
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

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
                failing_block_idx: Some(0),
            },
            FixTargetSpec {
                op_idx: 2,
                path: "fail_b.rs".into(),
                failing_block_idx: Some(1),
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
            failing_block_idx: Some(0),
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
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;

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
        let mut cfg = AppConfig::default();
        cfg.enable_backup_undo = false;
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

        let mut cfg = AppConfig::default();
        cfg.storage_location = crate::config::StorageLocation::SystemAppData;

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
        let mut cfg = AppConfig::default();
        cfg.storage_location = crate::config::StorageLocation::SystemAppData;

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