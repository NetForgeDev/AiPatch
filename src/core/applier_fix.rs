use crate::config::AppConfig;
use crate::core::applier::{
    build_plan_with_overlay, expand_from_directives, op_is_blocked_by_settings, VirtualFs,
};
use crate::core::applier_match::apply_blocks_in_memory;
use crate::core::model::{EditBlock, EditTarget, FindPattern, PatchDocument, PatchOp};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixTargetSpec {
    pub op_idx: usize,
    pub path: String,
    pub failing_block_indices: Vec<usize>,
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
            old_to_new_skipped
                .get(&t.op_idx)
                .map(|&new_idx| FixTargetSpec {
                    op_idx: new_idx,
                    path: t.path.clone(),
                    failing_block_indices: t.failing_block_indices.clone(),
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

/// Extracts all unique 0-based failing block indices from line-leading `Block #N` error entries.
pub fn extract_failing_block_indices(err_msg: &str) -> Vec<usize> {
    let mut indices = Vec::new();
    for line in err_msg.lines() {
        let Some(after) = line.trim_start().strip_prefix("Block #") else {
            continue;
        };
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(one_based) = digits.parse::<usize>() {
            if let Some(zero_based) = one_based.checked_sub(1) {
                if !indices.contains(&zero_based) {
                    indices.push(zero_based);
                }
            }
        }
    }
    indices
}

/// Ensures read-only `@@PACK` requests or mismatched directive types never overwrite a failing op in Fix Mode.
fn ops_are_fix_compatible(base: &PatchOp, incoming: &PatchOp) -> bool {
    if matches!(incoming, PatchOp::PackRequest { .. }) {
        return false;
    }
    matches!(
        (base, incoming),
        (PatchOp::EditFile { .. }, PatchOp::EditFile { .. })
            | (PatchOp::NewFile { .. }, PatchOp::NewFile { .. })
            | (PatchOp::EditFile { .. }, PatchOp::NewFile { .. })
            | (PatchOp::NewFile { .. }, PatchOp::EditFile { .. })
            | (PatchOp::Delete { .. }, PatchOp::Delete { .. })
            | (PatchOp::Move { .. }, PatchOp::Move { .. })
            | (PatchOp::Copy { .. }, PatchOp::Copy { .. })
            | (PatchOp::Download { .. }, PatchOp::Download { .. })
            | (PatchOp::RunCommand { .. }, PatchOp::RunCommand { .. })
            | (PatchOp::Archive { .. }, PatchOp::Archive { .. })
            | (PatchOp::Extract { .. }, PatchOp::Extract { .. })
    )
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
            .find(|(idx, op)| {
                !used_fix_indices.contains(idx)
                    && ops_are_fix_compatible(base_op, op)
                    && op_primary_path(op) == target_key
            })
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
                let valid_failing: Vec<usize> = target
                    .failing_block_indices
                    .iter()
                    .copied()
                    .filter(|&bi| bi < old_blocks.len())
                    .collect();
                if old_blocks.len() > 1 && new_blocks.len() == 1 && valid_failing.len() == 1 {
                    let bi = valid_failing[0];
                    let incoming = new_blocks.into_iter().next().unwrap();
                    // If the incoming fix targets the same anchor as another existing block
                    // (e.g., AI consolidated Block #1 + #2 into one block), drop the duplicate sibling
                    // instead of inserting the same anchor twice.
                    let dup_indices: Vec<usize> = old_blocks
                        .iter()
                        .enumerate()
                        .filter(|(idx, b)| {
                            *idx != bi && edit_targets_overlap(&b.target, &incoming.target)
                        })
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
                } else if old_blocks.len() > new_blocks.len()
                    && valid_failing.len() > 1
                    && valid_failing.len() == new_blocks.len()
                {
                    let nums: Vec<String> = valid_failing
                        .iter()
                        .map(|bi| format!("#{}", bi + 1))
                        .collect();
                    for (bi, incoming) in valid_failing.into_iter().zip(new_blocks) {
                        old_blocks[bi] = incoming;
                    }
                    format!("Blocks {} in '{path}'", nums.join(", "))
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
        failing_block_indices: failing_block_idx.into_iter().collect(),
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
        (EditTarget::Find(FindPattern::Exact(x)), EditTarget::Find(FindPattern::Exact(y))) => {
            normalize_anchor_text(x) == normalize_anchor_text(y)
        }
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
fn summarize_op_blocks(op: Option<&PatchOp>, failing_block_indices: &[usize]) -> String {
    let Some(PatchOp::EditFile { path, blocks }) = op else {
        return String::new();
    };
    if blocks.len() <= 1 {
        return String::new();
    }
    let mut out = format!("\nCurrent blocks in `@@EDIT {path}`:\n");
    for (idx, b) in blocks.iter().enumerate() {
        let mark = if failing_block_indices.contains(&idx) {
            " [FAILED]"
        } else {
            ""
        };
        let desc = match &b.target {
            EditTarget::Find(FindPattern::Exact(s)) => {
                let first: String = s
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(36)
                    .collect();
                format!("@@FIND `{first}`")
            }
            EditTarget::Find(FindPattern::Range { start, .. }) => {
                let first: String = start
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(36)
                    .collect();
                format!("@@FIND `{first}` @@...")
            }
            EditTarget::InsertAfter(s) => {
                let first: String = s
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(36)
                    .collect();
                format!("@@AFTER `{first}`")
            }
            EditTarget::InsertBefore(s) => {
                let first: String = s
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(36)
                    .collect();
                format!("@@BEFORE `{first}`")
            }
            EditTarget::Sub { old, replace_all } => {
                let kw = if *replace_all { "@@SUB*" } else { "@@SUB" };
                let short: String = old.chars().take(36).collect();
                format!("{kw} `{short}`")
            }
            EditTarget::Regex {
                pattern,
                replace_all,
            } => {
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
fn format_non_edit_op_error(op: &PatchOp, err_msg: &str) -> Option<String> {
    match op {
        PatchOp::RunCommand { command, .. } => {
            let mut out = format!("Shell command failed (`@@RUN {command}`):\n{err_msg}\n");
            if op_is_blocked_by_settings(err_msg) {
                out.push_str(
                    "\nNote: Shell commands (@@RUN) are disabled in Settings -> Patch Engine & Safety (or Terminal -> Allow @@RUN). Enable that toggle or run the command manually — no @@EDIT is needed.\n",
                );
            }
            Some(out)
        }
        PatchOp::Move { from, to } => Some(format!(
            "Move operation failed (`@@MOV {from} -> {to}`):\n{err_msg}\n"
        )),
        PatchOp::Copy {
            from,
            to,
            line_range,
        } => {
            let slice = line_range
                .map(|(s, e)| format!(":{s}-{e}"))
                .unwrap_or_default();
            Some(format!(
                "Copy operation failed (`@@CPY {from}{slice} -> {to}`):\n{err_msg}\n"
            ))
        }
        PatchOp::Archive { from, to } => Some(format!(
            "Archive operation failed (`@@ZIP {from} -> {to}`):\n{err_msg}\n"
        )),
        PatchOp::Extract { from, to } => Some(format!(
            "Extract operation failed (`@@UNZIP {from} -> {to}`):\n{err_msg}\n"
        )),
        PatchOp::Download { url, to, extract } => {
            let ext = if *extract { " (extract)" } else { "" };
            Some(format!(
                "Download operation failed (`@@GET {url} -> {to}{ext}`):\n{err_msg}\n"
            ))
        }
        _ => None,
    }
}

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
    let mut actionable_count = 0usize;

    for (idx, (op_idx, rel_path, err_msg, total_blocks, op)) in failed_items.iter().enumerate() {
        out.push_str(&format!(
            "--- ERROR {}/{total_failed}: `{rel_path}` ---\n",
            idx + 1
        ));
        if let Some(non_edit) = op
            .as_ref()
            .and_then(|o| format_non_edit_op_error(o, err_msg))
        {
            if !op_is_blocked_by_settings(err_msg) {
                actionable_count += 1;
            }
            out.push_str(&non_edit);
            out.push('\n');
            continue;
        }
        actionable_count += 1;
        let failing_bs = extract_failing_block_indices(err_msg);
        out.push_str(&build_context_with_staged_state(
            project_root,
            rel_path,
            err_msg,
            doc,
            *op_idx,
            failing_bs.first().copied(),
            cfg,
        ));
        out.push_str(&summarize_op_blocks(op.as_ref(), &failing_bs));
        if *total_blocks > 1 && !failing_bs.is_empty() {
            let nums: Vec<String> = failing_bs.iter().map(|bi| format!("#{}", bi + 1)).collect();
            if failing_bs.len() == 1 {
                out.push_str(&format!(
                    "(Only Block {} of {total_blocks} failed in `{rel_path}` — output ONLY a single-block @@EDIT for Block {}, or output all blocks for `{rel_path}` if you want to replace/consolidate them.)\n",
                    nums[0], nums[0]
                ));
            } else {
                out.push_str(&format!(
                    "(Blocks {} of {total_blocks} failed in `{rel_path}` — output ONLY those {} block(s) in order inside @@EDIT {rel_path}, or output all blocks for `{rel_path}` to replace/consolidate them.)\n",
                    nums.join(", "),
                    nums.len()
                ));
            }
        }
        out.push('\n');
    }

    if actionable_count > 0 {
        out.push_str(&format!(
            "[AiPatch Multi-Fix Mode]: Reply with ONE patch block containing ONLY fixes for the {actionable_count} actionable failed operation(s) above (you may also include an extra/new file ONLY if directly required by the fix). AiPatch will merge everything in-place automatically.\n"
        ));
    }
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
    if let Some(non_edit) = current_op.and_then(|o| format_non_edit_op_error(o, err_msg)) {
        return non_edit;
    }

    let failing_bs = extract_failing_block_indices(err_msg);
    let mut base = build_context_with_staged_state(
        project_root,
        rel_path,
        err_msg,
        doc,
        op_idx,
        failing_bs.first().copied(),
        cfg,
    );
    base.push_str(&summarize_op_blocks(current_op, &failing_bs));

    let scope_note = if total_blocks_in_op > 1 && !failing_bs.is_empty() {
        let nums: Vec<String> = failing_bs.iter().map(|bi| format!("#{}", bi + 1)).collect();
        if failing_bs.len() == 1 {
            format!(
                "\n[AiPatch Fix Mode]: Only Block {} failed ({} other block(s) in `{}` and {} other file(s) are already valid). Reply with ONLY a single-block @@EDIT {} fixing Block {} (or output all blocks for `{}` to replace/consolidate them) — do NOT repeat other files.\n",
                nums[0],
                total_blocks_in_op - 1,
                rel_path,
                other_valid_ops,
                rel_path,
                nums[0],
                rel_path
            )
        } else {
            format!(
                "\n[AiPatch Fix Mode]: {} block(s) failed ({}) in `{}` ({} other file(s) are already valid). Reply with ONLY @@EDIT {} containing the corrected blocks {} in order (or all blocks for `{}` to replace/consolidate them) — do NOT repeat other files.\n",
                failing_bs.len(),
                nums.join(", "),
                rel_path,
                other_valid_ops,
                rel_path,
                nums.join(", "),
                rel_path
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
    let mut vfs = VirtualFs::new();
    let mut base_content = disk_content.clone();
    let mut staged_changed = false;

    if op_idx > 0 && op_idx <= doc.operations.len() {
        let prefix_doc = PatchDocument {
            operations: doc.operations[..op_idx].to_vec(),
            warnings: Vec::new(),
        };
        let (_, staged_vfs) = build_plan_with_overlay(&prefix_doc, project_root, cfg);
        if let Some(overlay_entry) = staged_vfs.get_overlay(abs_path) {
            base_content = overlay_entry.map(|s| s.replace("\r\n", "\n"));
            staged_changed = base_content != disk_content;
        }
        vfs = staged_vfs;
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
            &vfs,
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

    // Extract ALL candidate line numbers from single- or multi-block errors (~L123, line 123, @@LINE 120-130)
    let mut anchors: Vec<usize> = Vec::new();
    for marker in ["~L", "(line ", "@@LINE "] {
        let mut rest = err_msg;
        while let Some(pos) = rest.find(marker) {
            let after = &rest[pos + marker.len()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(ln) = digits.parse::<usize>() {
                if ln >= 1 {
                    anchors.push(ln.min(total));
                }
            }
            rest = after;
        }
    }

    // Extract ALL ('hint') substrings from "Block #N ('hint'): ..." lines across the file
    let mut hint_rest = err_msg;
    while let Some(start) = hint_rest.find("('") {
        let after_open = &hint_rest[start + 2..];
        let Some(end_rel) = after_open.find("'):") else {
            break;
        };
        let hint = after_open[..end_rel].trim();
        if hint.len() >= 3 {
            let mut exact_hits = Vec::new();
            for (idx, l) in lines.iter().enumerate() {
                if l.contains(hint) {
                    exact_hits.push(idx + 1);
                    if exact_hits.len() >= 3 {
                        break;
                    }
                }
            }
            anchors.extend(exact_hits);
        }
        hint_rest = &after_open[end_rel + 3..];
    }

    anchors.sort_unstable();
    anchors.dedup();

    if !anchors.is_empty() {
        let radius = if anchors.len() == 1 {
            25
        } else if anchors.len() <= 3 {
            10
        } else {
            6
        };
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for ln in anchors.into_iter().take(8) {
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
