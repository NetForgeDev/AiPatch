use crate::core::model::{EditBlock, EditTarget, FindPattern, FormatMode, TrimMode};
use crate::core::transforms;
use std::path::Path;

/// Applies all edit blocks to an in-memory file buffer, reporting ALL failed blocks in a single pass.
pub(crate) fn apply_blocks_in_memory(
    original: &str,
    blocks: &[EditBlock],
    enable_fuzzy: bool,
) -> Result<(String, Vec<&'static str>), String> {
    let mut content = original.to_string();
    let mut strategies = Vec::new();
    let mut errors: Vec<String> = Vec::new();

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

    // 1. Validate & apply non-conflicting @@LINE edits in descending order (bottom to top)
    if !line_blocks.is_empty() {
        line_blocks.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.0.cmp(&a.0))
        });
        let mut skipped_line_ids = std::collections::HashSet::new();
        for w in line_blocks.windows(2) {
            if w[1].2 >= w[0].1 {
                let (failed, other) = if w[0].0 > w[1].0 {
                    (w[0], w[1])
                } else {
                    (w[1], w[0])
                };
                if skipped_line_ids.insert(failed.0) {
                    errors.push(format!(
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
        }

        let had_trailing_nl = content.ends_with('\n');
        let mut lines: Vec<String> = if content.is_empty() {
            Vec::new()
        } else {
            let trimmed = content.strip_suffix('\n').unwrap_or(&content);
            trimmed.split('\n').map(String::from).collect()
        };
        let initial_line_count = lines.len();

        for (orig_idx, start, end, replacement) in line_blocks {
            if skipped_line_ids.contains(&orig_idx) {
                continue;
            }
            if end > lines.len() {
                errors.push(format!(
                    "Block #{} ('@@LINE {start}-{end}'): @@LINE {start}-{end} is out of bounds (file has {initial_line_count} lines).",
                    orig_idx + 1
                ));
                continue;
            }
            let rep_lines: Vec<String> = if replacement.is_empty() {
                Vec::new()
            } else {
                replacement.split('\n').map(String::from).collect()
            };
            lines.splice((start - 1)..end, rep_lines);
            strategies.push("LineRange");
        }

        if errors.is_empty() {
            content = lines.join("\n");
            if had_trailing_nl && !content.is_empty() {
                content.push('\n');
            }
        }
    }

    // 2. Dry-run / apply all text edits sequentially so EVERY failing block is reported in one pass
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
                match replace_exact_or_fuzzy(&content, needle, replacement, enable_fuzzy) {
                    Ok((updated, strat)) => {
                        content = updated;
                        strategies.push(strat);
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('{short_hint}'): {e}")),
                }
            }
            EditTarget::Find(FindPattern::Range { start, end }) => {
                match replace_wildcard_range(&content, start, end, replacement, enable_fuzzy) {
                    Ok((updated, strat)) => {
                        content = updated;
                        strategies.push(strat);
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('{short_hint}'): {e}")),
                }
            }
            EditTarget::InsertAfter(anchor) => {
                match insert_relative_or_fuzzy(&content, anchor, replacement, true, enable_fuzzy) {
                    Ok((updated, strat)) => {
                        content = updated;
                        strategies.push(strat);
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('{short_hint}'): {e}")),
                }
            }
            EditTarget::InsertBefore(anchor) => {
                match insert_relative_or_fuzzy(&content, anchor, replacement, false, enable_fuzzy) {
                    Ok((updated, strat)) => {
                        content = updated;
                        strategies.push(strat);
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('{short_hint}'): {e}")),
                }
            }
            EditTarget::Sub { old, replace_all } => {
                match substitute_inline(&content, old, replacement, *replace_all) {
                    Ok((updated, strat)) => {
                        content = updated;
                        strategies.push(strat);
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('{short_hint}'): {e}")),
                }
            }
            EditTarget::Regex {
                pattern,
                replace_all,
            } => {
                match transforms::regex_replace(&content, pattern, replacement, *replace_all, false)
                {
                    Ok((_, 0)) => {
                        let kw = if *replace_all { "@@REGEX*" } else { "@@REGEX" };
                        errors.push(format!(
                            "Block #{block_no} ('{short_hint}'): {kw} pattern matched 0 places."
                        ));
                    }
                    Ok((_, count)) if !*replace_all && count > 1 => {
                        errors.push(format!(
                        "Block #{block_no} ('{short_hint}'): Ambiguous @@REGEX matched {count} places. Make pattern more specific or use @@REGEX* to replace all."
                    ));
                    }
                    Ok((updated, _)) => {
                        content = updated;
                        strategies.push(if *replace_all { "RegexAll" } else { "Regex" });
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('{short_hint}'): {e}")),
                }
            }
            EditTarget::Dedup {
                case_insensitive,
                line_range,
            } => {
                let ci = *case_insensitive;
                match transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::dedup_lines(s, ci)
                }) {
                    Ok(updated) => {
                        content = updated;
                        strategies.push(if ci { "Dedup(i)" } else { "Dedup" });
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('@@DEDUP'): {e}")),
                }
            }
            EditTarget::Sort { mode, line_range } => {
                let m = *mode;
                match transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::sort_lines(s, m)
                }) {
                    Ok(updated) => {
                        content = updated;
                        strategies.push("Sort");
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('@@SORT'): {e}")),
                }
            }
            EditTarget::Trim { mode, line_range } => {
                let m = *mode;
                match transforms::apply_to_line_range(&content, *line_range, |s| match m {
                    TrimMode::Default => transforms::trim_lines(s, false, true, true),
                    TrimMode::Both => transforms::trim_lines(s, true, true, false),
                    TrimMode::EmptyOnly => transforms::remove_empty_lines(s),
                }) {
                    Ok(updated) => {
                        content = updated;
                        strategies.push("Trim");
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('@@TRIM'): {e}")),
                }
            }
            EditTarget::Wrap {
                prefix,
                suffix,
                line_range,
            } => {
                match transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::add_prefix_suffix(s, prefix, suffix, true)
                }) {
                    Ok(updated) => {
                        content = updated;
                        strategies.push("Wrap");
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('@@WRAP'): {e}")),
                }
            }
            EditTarget::Format(fmt) => match fmt {
                FormatMode::JsonPretty => match transforms::format_json(&content, true) {
                    Ok(mut formatted) => {
                        if content.ends_with('\n') {
                            formatted.push('\n');
                        }
                        content = formatted;
                        strategies.push("FmtJSON");
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('@@FMT json'): {e}")),
                },
                FormatMode::JsonMinify => match transforms::format_json(&content, false) {
                    Ok(mut formatted) => {
                        if content.ends_with('\n') {
                            formatted.push('\n');
                        }
                        content = formatted;
                        strategies.push("FmtJSONMin");
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('@@FMT json-min'): {e}")),
                },
                FormatMode::Lf => {
                    strategies.push("FmtLF");
                }
                FormatMode::Crlf => {
                    strategies.push("FmtCRLF");
                }
            },
            EditTarget::Case { mode, line_range } => {
                let m = *mode;
                match transforms::apply_to_line_range(&content, *line_range, |s| {
                    transforms::convert_case(s, m)
                }) {
                    Ok(updated) => {
                        content = updated;
                        strategies.push("Case");
                    }
                    Err(e) => errors.push(format!("Block #{block_no} ('@@CASE'): {e}")),
                }
            }
            EditTarget::LineRange { .. } => {}
        }
    }

    if errors.is_empty() {
        Ok((content, strategies))
    } else {
        Err(errors.join("\n"))
    }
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
        0 => {
            if let Some((start, end)) = find_unique_token_normalized_span(content, needle) {
                Ok((
                    splice_span(content, start, end, replacement),
                    "Fuzzy Tokens",
                ))
            } else {
                Err(format!(
                    "@@FIND block not found (even with fuzzy/whitespace-normalized matching).{}",
                    suggest_closest_line(content, needle)
                ))
            }
        }
        k => Err(format!(
            "Ambiguous fuzzy @@FIND: matched {k} places. Add more context."
        )),
    }
}

/// Normalizes code by stripping whitespace except between adjacent identifier characters,
/// preserving exact byte spans so `cargo fmt`/`prettier` line wraps still match uniquely.
fn normalize_tokens_with_map(s: &str) -> (String, Vec<usize>, Vec<usize>) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(s.len());
    let mut starts = Vec::with_capacity(s.len());
    let mut ends = Vec::with_capacity(s.len());
    let mut pending_ws: Option<(usize, usize)> = None;
    let mut prev_ch: Option<char> = None;

    for (b_idx, ch) in s.char_indices() {
        let b_end = b_idx + ch.len_utf8();
        if ch.is_whitespace() {
            if !out.is_empty() {
                let ws_start = pending_ws.map(|(ws, _)| ws).unwrap_or(b_idx);
                pending_ws = Some((ws_start, b_end));
            }
            continue;
        }
        if let Some((ws_start, ws_end)) = pending_ws.take() {
            if prev_ch.is_some_and(is_word) && is_word(ch) {
                out.push(' ');
                starts.push(ws_start);
                ends.push(ws_end);
            }
        }
        out.push(ch);
        starts.push(b_idx);
        ends.push(b_end);
        prev_ch = Some(ch);
    }

    (out, starts, ends)
}

fn find_unique_token_normalized_span(content: &str, needle: &str) -> Option<(usize, usize)> {
    let (n_norm, _, _) = normalize_tokens_with_map(needle);
    if n_norm.len() < 8 {
        return None;
    }
    let (c_norm, starts, ends) = normalize_tokens_with_map(content);
    let mut hits = c_norm.match_indices(&n_norm);
    let (first_byte, _) = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    let c_start = c_norm[..first_byte].chars().count();
    let n_chars = n_norm.chars().count();
    let mut orig_start = *starts.get(c_start)?;
    let mut orig_end = *ends.get(c_start + n_chars - 1)?;

    // Expand across leading horizontal indent on the matched line when replacement starts cleanly on a new line
    let line_start = content[..orig_start]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    if content[line_start..orig_start]
        .chars()
        .all(|c| c == ' ' || c == '\t')
    {
        orig_start = line_start;
    }
    if orig_end < content.len() {
        let rest_end = content[orig_end..]
            .find('\n')
            .map(|i| orig_end + i)
            .unwrap_or(content.len());
        if content[orig_end..rest_end]
            .chars()
            .all(|c| c == ' ' || c == '\t')
        {
            orig_end = rest_end;
        }
    }

    Some((orig_start, orig_end))
}

/// Non-blocking check that warns if an `@@EDIT` shifts `{}` / `()` / `[]` balance outside strings and comments.
pub(crate) fn check_delimiter_balance_warning(
    rel_path: &str,
    old_lf: &str,
    new_lf: &str,
) -> Option<String> {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if !matches!(
        ext.as_str(),
        "rs" | "slint"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "json"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "go"
            | "java"
            | "cs"
            | "css"
            | "scss"
    ) {
        return None;
    }
    let is_json = ext == "json";
    let is_rust = ext == "rs";
    let is_js = matches!(ext.as_str(), "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs");

    let old_counts = count_delimiters(old_lf, is_json, is_rust, is_js);
    let new_counts = count_delimiters(new_lf, is_json, is_rust, is_js);
    let labels = ["'{'/'}'", "'('/')'", "'['/']'"];

    let mut shifts = Vec::new();
    for (idx, lbl) in labels.iter().enumerate() {
        let before = old_counts[idx];
        let after = new_counts[idx];
        if after != before && (before == 0 || after.abs() > before.abs()) {
            let delta = after - before;
            shifts.push(format!("{lbl} ({delta:+})"));
        }
    }
    if shifts.is_empty() {
        None
    } else {
        Some(format!(
            "Delimiter balance shifted in '{rel_path}': {}. Review diff before applying.",
            shifts.join(", ")
        ))
    }
}

fn count_delimiters(src: &str, is_json: bool, is_rust: bool, is_js: bool) -> [i32; 3] {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut counts = [0i32; 3];
    let mut line_comment = false;
    let mut block_comment = 0usize;
    let mut in_string: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied().unwrap_or(0);

        if line_comment {
            if b == b'\n' {
                line_comment = false;
            }
            i += 1;
            continue;
        }
        if block_comment > 0 {
            if b == b'/' && next == b'*' && is_rust {
                block_comment += 1;
                i += 2;
                continue;
            }
            if b == b'*' && next == b'/' {
                block_comment -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(quote) = in_string {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == quote {
                in_string = None;
            }
            i += 1;
            continue;
        }

        if !is_json && b == b'/' && next == b'/' {
            line_comment = true;
            i += 2;
            continue;
        }
        if !is_json && b == b'/' && next == b'*' {
            block_comment = 1;
            i += 2;
            continue;
        }
        if b == b'"' || (is_js && b == b'`') {
            in_string = Some(b);
            i += 1;
            continue;
        }
        if b == b'\'' {
            if is_rust {
                // Skip Rust lifetimes like `'a` while still skipping real char literals like `'}'`.
                if next == b'\\' || bytes.get(i + 2).copied() == Some(b'\'') {
                    let close = if next == b'\\' {
                        bytes[i + 2..]
                            .iter()
                            .position(|&c| c == b'\'')
                            .map(|p| i + 2 + p)
                    } else {
                        Some(i + 2)
                    };
                    if let Some(end_idx) = close.filter(|&e| e - i <= 10) {
                        i = end_idx + 1;
                        continue;
                    }
                }
            } else {
                in_string = Some(b'\'');
                i += 1;
                continue;
            }
        }

        match b {
            b'{' => counts[0] += 1,
            b'}' => counts[0] -= 1,
            b'(' => counts[1] += 1,
            b')' => counts[1] -= 1,
            b'[' => counts[2] += 1,
            b']' => counts[2] -= 1,
            _ => {}
        }
        i += 1;
    }

    counts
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
        return Ok((
            content.to_string(),
            if is_after { "After" } else { "Before" },
        ));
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
            return Ok((
                splice_span(content, s_idx, e_idx, replacement),
                "Range @@...",
            ));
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
        " File may have changed since AI last read it — click 'Copy File & Error for AI' to fix."
            .into()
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

// Diff computation moved to `src/core/diff.rs` (pure-Rust Myers diff).
