use crate::core::model::{
    CommandShell, EditBlock, EditTarget, FindPattern, FormatMode, PackRequestItem, ParseError,
    PatchDocument, PatchOp, TrimMode,
};
use crate::core::transforms::{CaseMode, SortMode};

/// Fast clipboard check to detect valid @@ patches without false positives on normal text
pub fn is_likely_patch(input: &str) -> bool {
    let has_marker = input.lines().any(|line| {
        let norm = normalize_directive_case(line.trim_end());
        is_top_level_directive(norm.trim())
    });
    if !has_marker {
        return false;
    }
    parse_patch(input, false)
        .map(|doc| !doc.operations.is_empty())
        .unwrap_or(false)
}

/// Parses raw AI patch text into structured patch operations
pub fn parse_patch(raw_input: &str, block_lazy_placeholders: bool) -> Result<PatchDocument, ParseError> {
    // Normalize CRLF to LF during parsing (the applier preserves each target file's original line endings)
    let normalized = raw_input.replace("\r\n", "\n");
    let cleaned = strip_outer_markdown_fence(&normalized);
    let lines: Vec<&str> = cleaned.split('\n').collect();

    let mut operations = Vec::new();
    let mut warnings = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line_no = i + 1;
        let norm_line = normalize_directive_case(lines[i].trim_end());
        let line = norm_line.as_str();

        if let Some(rest) = line.strip_prefix("@@NEW ") {
            let path = clean_path(rest, line_no)?;
            i += 1;
            let mut body: Vec<String> = Vec::new();
            let mut closed = false;

            while i < lines.len() {
                let norm_inner = normalize_directive_case(lines[i].trim());
                if norm_inner == "@@END" {
                    closed = true;
                    i += 1;
                    break;
                }
                if is_top_level_directive(&norm_inner) {
                    warnings.push(format!(
                        "@@NEW {path} hit '{}' at line {} without @@END (auto-closed).",
                        norm_inner.split_whitespace().next().unwrap_or(&norm_inner),
                        i + 1
                    ));
                    closed = true;
                    break;
                }
                body.push(unescape_directive_line(lines[i]));
                i += 1;
            }

            if !closed {
                warnings.push(format!(
                    "@@NEW {path} reached end of input without @@END (auto-closed)."
                ));
            }

            let content = body.join("\n");
            if block_lazy_placeholders {
                check_lazy_placeholder(&content, line_no, &path)?;
            }

            operations.push(PatchOp::NewFile { path, content });
        } else if let Some(rest) = line.strip_prefix("@@EDIT ") {
            let path = clean_path(rest, line_no)?;
            i += 1;
            let mut blocks = Vec::new();
            let mut closed = false;
            let mut used_inner_end = false;

            while i < lines.len() {
                let cur_line_no = i + 1;
                let cur_norm = normalize_directive_case(lines[i].trim());
                let cur = cur_norm.as_str();

                if cur == "@@END" {
                    i += 1;
                    if should_close_edit_after_end(&lines, &mut i, &mut used_inner_end) {
                        closed = true;
                        break;
                    }
                    continue;
                } else if is_top_level_directive(cur) {
                    warnings.push(format!(
                        "@@EDIT {path} hit '{}' at line {cur_line_no} without @@END (auto-closed).",
                        cur.split_whitespace().next().unwrap_or(cur)
                    ));
                    closed = true;
                    break;
                } else if matches!(cur, "---" | "***" | "===") {
                    warnings.push(format!(
                        "Ignored separator '{cur}' between blocks in @@EDIT '{path}' (line {cur_line_no})."
                    ));
                    i += 1;
                    continue;
                } else if cur == "@@FIND" {
                    i += 1;
                    let mut find_lines = Vec::new();
                    let mut found_with = false;

                    while i < lines.len() {
                        let t_norm = normalize_directive_case(lines[i].trim());
                        let t = t_norm.as_str();
                        if t == "@@WITH" {
                            found_with = true;
                            i += 1;
                            break;
                        }
                        if t == "@@END" {
                            return Err(ParseError {
                                line: i + 1,
                                message: format!("@@FIND in '{path}' ended before @@WITH."),
                            });
                        }
                        find_lines.push(lines[i]);
                        i += 1;
                    }

                    if !found_with {
                        return Err(ParseError {
                            line: cur_line_no,
                            message: format!("Missing @@WITH for @@FIND in '{path}'."),
                        });
                    }

                    let pattern = build_find_pattern(&find_lines, cur_line_no)?;
                    let (replacement, hit_end) = collect_with_lines(&lines, &mut i);

                    if block_lazy_placeholders {
                        check_lazy_placeholder(&replacement, cur_line_no, &path)?;
                    }

                    blocks.push(EditBlock {
                        target: EditTarget::Find(pattern),
                        replacement,
                    });

                    if hit_end && should_close_edit_after_end(&lines, &mut i, &mut used_inner_end) {
                        closed = true;
                        break;
                    }
                } else if cur == "@@AFTER" || cur == "@@BEFORE" {
                    let is_after = cur == "@@AFTER";
                    let kw = cur;
                    i += 1;
                    let mut anchor_lines = Vec::new();
                    let mut found_with = false;

                    while i < lines.len() {
                        let t_norm = normalize_directive_case(lines[i].trim());
                        let t = t_norm.as_str();
                        if t == "@@WITH" {
                            found_with = true;
                            i += 1;
                            break;
                        }
                        if t == "@@END" {
                            return Err(ParseError {
                                line: i + 1,
                                message: format!("{kw} in '{path}' ended before @@WITH."),
                            });
                        }
                        anchor_lines.push(unescape_directive_line(lines[i]));
                        i += 1;
                    }

                    if !found_with {
                        return Err(ParseError {
                            line: cur_line_no,
                            message: format!("Missing @@WITH for {kw} in '{path}'."),
                        });
                    }

                    let anchor = anchor_lines.join("\n");
                    if anchor.trim().is_empty() {
                        return Err(ParseError {
                            line: cur_line_no,
                            message: format!("{kw} anchor block cannot be empty."),
                        });
                    }

                    let (replacement, hit_end) = collect_with_lines(&lines, &mut i);
                    if block_lazy_placeholders {
                        check_lazy_placeholder(&replacement, cur_line_no, &path)?;
                    }

                    let target = if is_after {
                        EditTarget::InsertAfter(anchor)
                    } else {
                        EditTarget::InsertBefore(anchor)
                    };
                    blocks.push(EditBlock {
                        target,
                        replacement,
                    });

                    if hit_end && should_close_edit_after_end(&lines, &mut i, &mut used_inner_end) {
                        closed = true;
                        break;
                    }
                } else if cur.starts_with("@@SUB* ") || cur.starts_with("@@SUB ") {
                    let raw_norm = normalize_directive_case(lines[i].trim_start());
                    let raw_line = raw_norm.as_str();
                    let (replace_all, rest) = if let Some(r) = raw_line.strip_prefix("@@SUB* ") {
                        (true, r)
                    } else {
                        (false, raw_line.strip_prefix("@@SUB ").unwrap_or(""))
                    };
                    let (old, new) = parse_sub_pair(rest, cur_line_no)?;
                    if block_lazy_placeholders {
                        check_lazy_placeholder(&new, cur_line_no, &path)?;
                    }
                    blocks.push(EditBlock {
                        target: EditTarget::Sub { old, replace_all },
                        replacement: new,
                    });
                    i += 1;
                } else if cur.starts_with("@@REGEX* ") || cur.starts_with("@@REGEX ") {
                    let raw_norm = normalize_directive_case(lines[i].trim_start());
                    let raw_line = raw_norm.as_str();
                    let (replace_all, rest) = if let Some(r) = raw_line.strip_prefix("@@REGEX* ") {
                        (true, r)
                    } else {
                        (false, raw_line.strip_prefix("@@REGEX ").unwrap_or(""))
                    };
                    let (pattern, replacement) = parse_sub_pair(rest, cur_line_no)?;
                    if block_lazy_placeholders {
                        check_lazy_placeholder(&replacement, cur_line_no, &path)?;
                    }
                    blocks.push(EditBlock {
                        target: EditTarget::Regex {
                            pattern,
                            replace_all,
                        },
                        replacement,
                    });
                    i += 1;
                } else if cur == "@@DEDUP" || cur.starts_with("@@DEDUP ") {
                    let arg = cur.strip_prefix("@@DEDUP").unwrap_or("").trim();
                    let mut case_insensitive = false;
                    let mut line_range = None;
                    for tok in arg.split_whitespace() {
                        if tok.eq_ignore_ascii_case("i") {
                            case_insensitive = true;
                        } else {
                            line_range = Some(parse_line_range(tok, cur_line_no)?);
                        }
                    }
                    blocks.push(EditBlock {
                        target: EditTarget::Dedup {
                            case_insensitive,
                            line_range,
                        },
                        replacement: String::new(),
                    });
                    i += 1;
                } else if cur == "@@SORT" || cur.starts_with("@@SORT ") {
                    let arg = cur.strip_prefix("@@SORT").unwrap_or("").trim();
                    let mut kind = "asc";
                    let mut ignore_case = false;
                    let mut line_range = None;
                    for tok in arg.split_whitespace() {
                        match tok.to_lowercase().as_str() {
                            "asc" => kind = "asc",
                            "desc" => kind = "desc",
                            "num" => kind = "num",
                            "len" => kind = "len",
                            "rev" => kind = "rev",
                            "i" => ignore_case = true,
                            _ => line_range = Some(parse_line_range(tok, cur_line_no)?),
                        }
                    }
                    let mode = match (kind, ignore_case) {
                        ("asc", false) => SortMode::Asc,
                        ("asc", true) => SortMode::AscIgnoreCase,
                        ("desc", false) => SortMode::Desc,
                        ("desc", true) => SortMode::DescIgnoreCase,
                        ("num", _) => SortMode::Numeric,
                        ("len", _) => SortMode::LengthAsc,
                        _ => SortMode::Reverse,
                    };
                    blocks.push(EditBlock {
                        target: EditTarget::Sort { mode, line_range },
                        replacement: String::new(),
                    });
                    i += 1;
                } else if cur == "@@TRIM" || cur.starts_with("@@TRIM ") {
                    let arg = cur.strip_prefix("@@TRIM").unwrap_or("").trim();
                    let mut mode = TrimMode::Default;
                    let mut line_range = None;
                    for tok in arg.split_whitespace() {
                        match tok.to_lowercase().as_str() {
                            "both" => mode = TrimMode::Both,
                            "empty" => mode = TrimMode::EmptyOnly,
                            "default" => mode = TrimMode::Default,
                            _ => line_range = Some(parse_line_range(tok, cur_line_no)?),
                        }
                    }
                    blocks.push(EditBlock {
                        target: EditTarget::Trim { mode, line_range },
                        replacement: String::new(),
                    });
                    i += 1;
                } else if cur.starts_with("@@WRAP ") || cur.starts_with("@@WRAP:") {
                    let raw_norm = normalize_directive_case(lines[i].trim_start());
                    let raw_line = raw_norm.as_str();
                    let (line_range, rest) = if let Some(after_colon) = raw_line.strip_prefix("@@WRAP:") {
                        let Some((range_tok, pair_rest)) = after_colon.split_once(' ') else {
                            return Err(ParseError {
                                line: cur_line_no,
                                message: "Invalid @@WRAP syntax. Expected: @@WRAP[:start-end] prefix @@> suffix".into(),
                            });
                        };
                        (Some(parse_line_range(range_tok, cur_line_no)?), pair_rest)
                    } else {
                        (None, raw_line.strip_prefix("@@WRAP ").unwrap_or(""))
                    };
                    let (prefix, suffix) = parse_wrap_pair(rest, cur_line_no)?;
                    blocks.push(EditBlock {
                        target: EditTarget::Wrap {
                            prefix,
                            suffix,
                            line_range,
                        },
                        replacement: String::new(),
                    });
                    i += 1;
                } else if let Some(fmt_arg) = cur.strip_prefix("@@FMT ") {
                    let mode = match fmt_arg.trim().to_lowercase().as_str() {
                        "json" => FormatMode::JsonPretty,
                        "json-min" => FormatMode::JsonMinify,
                        "lf" => FormatMode::Lf,
                        "crlf" => FormatMode::Crlf,
                        other => {
                            return Err(ParseError {
                                line: cur_line_no,
                                message: format!(
                                    "Unknown @@FMT mode '{other}'. Expected: json, json-min, lf, or crlf."
                                ),
                            });
                        }
                    };
                    blocks.push(EditBlock {
                        target: EditTarget::Format(mode),
                        replacement: String::new(),
                    });
                    i += 1;
                } else if let Some(case_arg) = cur.strip_prefix("@@CASE ") {
                    let mut mode: Option<CaseMode> = None;
                    let mut line_range = None;
                    for tok in case_arg.split_whitespace() {
                        match tok.to_lowercase().as_str() {
                            "upper" => mode = Some(CaseMode::Upper),
                            "lower" => mode = Some(CaseMode::Lower),
                            "title" => mode = Some(CaseMode::Title),
                            "snake" => mode = Some(CaseMode::Snake),
                            "camel" => mode = Some(CaseMode::Camel),
                            "pascal" => mode = Some(CaseMode::Pascal),
                            _ => line_range = Some(parse_line_range(tok, cur_line_no)?),
                        }
                    }
                    let Some(mode) = mode else {
                        return Err(ParseError {
                            line: cur_line_no,
                            message: "Invalid @@CASE syntax. Expected: @@CASE upper|lower|title|snake|camel|pascal [start-end]".into(),
                        });
                    };
                    blocks.push(EditBlock {
                        target: EditTarget::Case { mode, line_range },
                        replacement: String::new(),
                    });
                    i += 1;
                } else if let Some(range_str) = cur.strip_prefix("@@LINE ") {
                    let (start, end) = parse_line_range(range_str, cur_line_no)?;
                    i += 1;

                    // Skip optional blank lines before @@WITH
                    while i < lines.len() && lines[i].trim().is_empty() {
                        i += 1;
                    }

                    if i >= lines.len() || normalize_directive_case(lines[i].trim()) != "@@WITH" {
                        let found = lines
                            .get(i)
                            .map(|l| format!(" (found '{}')", truncate_snippet(l.trim(), 60)))
                            .unwrap_or_default();
                        return Err(ParseError {
                            line: cur_line_no,
                            message: format!("Expected @@WITH right after @@LINE in '{path}'{found}."),
                        });
                    }
                    i += 1;

                    let (replacement, hit_end) = collect_with_lines(&lines, &mut i);
                    if block_lazy_placeholders {
                        check_lazy_placeholder(&replacement, cur_line_no, &path)?;
                    }

                    blocks.push(EditBlock {
                        target: EditTarget::LineRange { start, end },
                        replacement,
                    });

                    if hit_end && should_close_edit_after_end(&lines, &mut i, &mut used_inner_end) {
                        closed = true;
                        break;
                    }
                } else if cur.is_empty() {
                    i += 1;
                } else {
                    return Err(ParseError {
                        line: cur_line_no,
                        message: format_unexpected_edit_line(lines[i].trim(), &path),
                    });
                }
            }

            if !closed {
                warnings.push(format!(
                    "@@EDIT {path} reached end of input without @@END (auto-closed)."
                ));
            }

            if blocks.is_empty() {
                warnings.push(format!("@@EDIT {path} had no edit blocks and was skipped."));
            } else {
                operations.push(PatchOp::EditFile { path, blocks });
            }
        } else if let Some(rest) = line.strip_prefix("@@DEL ") {
            let path = clean_path(rest, line_no)?;
            operations.push(PatchOp::Delete { path });
            i += 1;
        } else if let Some(rest) = line.strip_prefix("@@MOV ") {
            let parts: Vec<&str> = rest.split("->").collect();
            if parts.len() != 2 {
                return Err(ParseError {
                    line: line_no,
                    message: "Invalid @@MOV syntax. Expected: @@MOV old/path -> new/path".into(),
                });
            }
            let from = clean_path(parts[0], line_no)?;
            let to = clean_path(parts[1], line_no)?;
            operations.push(PatchOp::Move { from, to });
            i += 1;
        } else if let Some(rest) = line.strip_prefix("@@CPY ") {
            let parts: Vec<&str> = rest.split("->").collect();
            if parts.len() != 2 {
                return Err(ParseError {
                    line: line_no,
                    message: "Invalid @@CPY syntax. Expected: @@CPY src/path[:start-end] -> dst/path".into(),
                });
            }
            let (from, line_range) = parse_copy_source(parts[0], line_no)?;
            let to = clean_path(parts[1], line_no)?;
            operations.push(PatchOp::Copy {
                from,
                to,
                line_range,
            });
            i += 1;
        }
        else if let Some((extract_star, rest)) = line
            .strip_prefix("@@GET* ")
            .map(|r| (true, r))
            .or_else(|| line.strip_prefix("@@GET ").map(|r| (false, r)))
        {
            let (url, to, extract_flag) = parse_get_op(rest, line_no)?;
            operations.push(PatchOp::Download {
                url,
                to,
                extract: extract_star || extract_flag,
            });
            i += 1;
        } else if line == "@@RUN"
            || line.starts_with("@@RUN ")
            || line.starts_with("@@RUN:")
            || line.starts_with("@@RUN(")
        {
            let (shell, cwd, inline_cmd) = parse_run_header(line, line_no)?;
            i += 1;
            let command = if let Some(cmd) = inline_cmd {
                cmd
            } else {
                let mut body: Vec<String> = Vec::new();
                let mut closed = false;
                while i < lines.len() {
                    if lines[i].trim() == "@@END" {
                        closed = true;
                        i += 1;
                        break;
                    }
                    body.push(unescape_directive_line(lines[i]));
                    i += 1;
                }
                if !closed {
                    warnings.push(
                        "@@RUN block reached end of input without @@END (auto-closed).".into(),
                    );
                }
                let joined = body.join("\n");
                if joined.trim().is_empty() {
                    return Err(ParseError {
                        line: line_no,
                        message: "@@RUN command body cannot be empty.".into(),
                    });
                }
                joined
            };
            operations.push(PatchOp::RunCommand {
                command,
                shell,
                cwd,
            });
        }
        else if let Some(rest) = line.strip_prefix("@@ZIP ") {
            let parts: Vec<&str> = rest.split("->").collect();
            if parts.len() != 2 {
                return Err(ParseError {
                    line: line_no,
                    message:
                        "Invalid @@ZIP syntax. Expected: @@ZIP src/path -> out/archive.zip|.tar.gz"
                            .into(),
                });
            }
            let from = clean_path(parts[0], line_no)?;
            let to = clean_path(parts[1], line_no)?;
            operations.push(PatchOp::Archive { from, to });
            i += 1;
        } else if let Some(rest) = line.strip_prefix("@@UNZIP ") {
            let parts: Vec<&str> = rest.split("->").collect();
            if parts.len() != 2 {
                return Err(ParseError {
                    line: line_no,
                    message: "Invalid @@UNZIP syntax. Expected: @@UNZIP archive.zip -> dest/dir"
                        .into(),
                });
            }
            let from = clean_path(parts[0], line_no)?;
            let to = clean_path(parts[1], line_no)?;
            operations.push(PatchOp::Extract { from, to });
            i += 1;
        }
        else if line == "@@PACK" || line.starts_with("@@PACK ") {
            let header_rest = line.strip_prefix("@@PACK").unwrap_or("").trim();
            let (mut include_tree, mut include_line_numbers, mut outline_only, mut items) =
                parse_pack_header(header_rest, line_no)?;
            i += 1;

            if items.is_empty() {
                let mut closed = false;
                while i < lines.len() {
                    let cur_no = i + 1;
                    let cur = lines[i].trim();
                    if cur == "@@END" {
                        closed = true;
                        i += 1;
                        break;
                    }
                    if is_top_level_directive(cur) {
                        break;
                    }
                    if cur.is_empty() || cur.starts_with('#') {
                        i += 1;
                        continue;
                    }
                    // Allow option keywords inside @@PACK block too
                    match cur.to_lowercase().as_str() {
                        "tree" => include_tree = true,
                        "notree" => include_tree = false,
                        "outline" => outline_only = true,
                        "lines" => include_line_numbers = true,
                        "nolines" => include_line_numbers = false,
                        _ => {
                            let (path, line_range) = parse_copy_source(cur, cur_no)?;
                            items.push(PackRequestItem { path, line_range });
                        }
                    }
                    i += 1;
                }
                if !closed {
                    warnings.push(
                        "@@PACK block reached end of input without @@END (auto-closed).".into(),
                    );
                }
            }

            if items.is_empty() {
                return Err(ParseError {
                    line: line_no,
                    message: "@@PACK must list at least one file path (e.g. src/main.rs or src/app.rs:10-40).".into(),
                });
            }

            operations.push(PatchOp::PackRequest {
                items,
                include_tree,
                include_line_numbers,
                outline_only,
            });
        } else {
            let trimmed = line.trim();
            if is_edit_sub_directive(trimmed) || trimmed == "@@WITH" || trimmed == "@@..." {
                return Err(ParseError {
                    line: line_no,
                    message: format!(
                        "Unexpected '{}' outside of an @@EDIT block (missing '@@EDIT path/to/file' header or extra @@END above).",
                        trimmed.split_whitespace().next().unwrap_or(trimmed)
                    ),
                });
            }
            // Gracefully ignore prose or commentary outside patch directives
            i += 1;
        }
    }

    Ok(PatchDocument {
        operations,
        warnings,
    })
}

fn is_edit_sub_directive(trimmed: &str) -> bool {
    trimmed == "@@FIND"
        || trimmed == "@@AFTER"
        || trimmed == "@@BEFORE"
        || trimmed == "@@DEDUP"
        || trimmed.starts_with("@@DEDUP ")
        || trimmed == "@@SORT"
        || trimmed.starts_with("@@SORT ")
        || trimmed == "@@TRIM"
        || trimmed.starts_with("@@TRIM ")
        || trimmed.starts_with("@@WRAP ")
        || trimmed.starts_with("@@WRAP:")
        || trimmed.starts_with("@@FMT ")
        || trimmed.starts_with("@@CASE ")
        || trimmed.starts_with("@@LINE ")
        || trimmed.starts_with("@@SUB ")
        || trimmed.starts_with("@@SUB* ")
        || trimmed.starts_with("@@REGEX ")
        || trimmed.starts_with("@@REGEX* ")
}

fn next_non_empty_line<'a>(lines: &'a [&'a str], mut idx: usize) -> Option<(usize, &'a str)> {
    while idx < lines.len() {
        let t = lines[idx].trim();
        if !t.is_empty() {
            return Some((idx, t));
        }
        idx += 1;
    }
    None
}

/// Decides whether an @@END closes the current @@EDIT block or was an extra inner @@END between sub-blocks.
/// When inner @@ENDs are used, also consumes a matching double outer @@END cleanly.
fn should_close_edit_after_end(
    lines: &[&str],
    i: &mut usize,
    used_inner_end: &mut bool,
) -> bool {
    if let Some((_, next_t)) = next_non_empty_line(lines, *i) {
        let next_norm = normalize_directive_case(next_t);
        if is_edit_sub_directive(&next_norm) {
            *used_inner_end = true;
            return false;
        }
    }
    if *used_inner_end {
        if let Some((next_idx, next_t)) = next_non_empty_line(lines, *i) {
            if normalize_directive_case(next_t) == "@@END" {
                *i = next_idx + 1;
            }
        }
    }
    true
}

fn collect_with_lines(lines: &[&str], i: &mut usize) -> (String, bool) {
    let mut with_lines: Vec<String> = Vec::new();
    while *i < lines.len() {
        let norm_t = normalize_directive_case(lines[*i].trim());
        let t = norm_t.as_str();
        if t == "@@END" {
            *i += 1;
            return (with_lines.join("\n"), true);
        }
        if is_edit_sub_directive(t) || is_top_level_directive(t) {
            return (with_lines.join("\n"), false);
        }
        with_lines.push(unescape_directive_line(lines[*i]));
        *i += 1;
    }
    (with_lines.join("\n"), false)
}

/// Uppercases known `@@` directive keywords while leaving paths and payloads untouched.
fn normalize_directive_case(line: &str) -> String {
    let trimmed = line.trim_start();
    if !trimmed.starts_with("@@") || trimmed.starts_with("@@...") {
        return line.to_string();
    }
    let leading_len = line.len() - trimmed.len();
    let after_at = &trimmed[2..];
    let kw_end = after_at
        .find(|c: char| c.is_whitespace() || c == ':' || c == '(')
        .unwrap_or(after_at.len());
    let kw = &after_at[..kw_end];
    let kw_upper = kw.to_uppercase();
    let is_known = matches!(
        kw_upper.as_str(),
        "NEW"
            | "EDIT"
            | "DEL"
            | "MOV"
            | "CPY"
            | "GET"
            | "GET*"
            | "RUN"
            | "ZIP"
            | "UNZIP"
            | "PACK"
            | "FIND"
            | "AFTER"
            | "BEFORE"
            | "WITH"
            | "END"
            | "SUB"
            | "SUB*"
            | "REGEX"
            | "REGEX*"
            | "DEDUP"
            | "SORT"
            | "TRIM"
            | "WRAP"
            | "FMT"
            | "CASE"
            | "LINE"
    );
    if is_known && kw != kw_upper {
        let mut out = String::with_capacity(line.len());
        out.push_str(&line[..leading_len]);
        out.push_str("@@");
        out.push_str(&kw_upper);
        out.push_str(&after_at[kw_end..]);
        out
    } else {
        line.to_string()
    }
}

fn suggest_directive_typo(trimmed: &str) -> Option<&'static str> {
    let rest = trimmed.strip_prefix("@@")?;
    let kw = rest
        .split(|c: char| c.is_whitespace() || c == ':' || c == '(')
        .next()
        .unwrap_or("")
        .to_uppercase();
    match kw.as_str() {
        "REPLACE" | "REPLACEMENT" | "TO" | "CHANGE" | "SET" => Some("@@WITH"),
        "SEARCH" | "MATCH" | "OLD" | "TARGET" | "LOCATE" => Some("@@FIND"),
        "INSERT" | "INSERT_AFTER" | "APPEND" => Some("@@AFTER"),
        "INSERT_BEFORE" | "PREPEND" => Some("@@BEFORE"),
        "DELETE" | "RM" | "REMOVE" => Some("@@DEL"),
        "MOVE" | "MV" | "RENAME" | "REN" => Some("@@MOV"),
        "COPY" | "CP" => Some("@@CPY"),
        "CREATE" | "WRITE" | "ADD" => Some("@@NEW"),
        "UPDATE" | "MODIFY" | "PATCH" => Some("@@EDIT"),
        "EXEC" | "CMD" | "SHELL" | "BASH" => Some("@@RUN"),
        "DOWNLOAD" | "FETCH" | "CURL" => Some("@@GET"),
        "LINES" => Some("@@LINE"),
        "DONE" | "CLOSE" | "FINISH" | "ENDEDIT" => Some("@@END"),
        "SUBST" | "SUBSTITUTE" | "REPL" => Some("@@SUB"),
        _ => None,
    }
}

fn truncate_snippet(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn format_unexpected_edit_line(raw_trimmed: &str, path: &str) -> String {
    let snippet = truncate_snippet(raw_trimmed, 72);
    if let Some(suggestion) = suggest_directive_typo(raw_trimmed) {
        return format!(
            "Unexpected directive inside @@EDIT '{path}': found '{snippet}'. Did you mean {suggestion}?"
        );
    }
    if raw_trimmed.starts_with("```") {
        return format!(
            "Unexpected Markdown code fence ('{snippet}') inside @@EDIT '{path}'. Use 4 backticks ```` around patches that contain Markdown fences."
        );
    }
    if raw_trimmed.starts_with("@@") {
        return format!(
            "Unknown directive '{snippet}' inside @@EDIT '{path}'. Expected @@FIND, @@AFTER, @@BEFORE, @@SUB, @@LINE, or @@END."
        );
    }
    format!(
        "Unexpected line inside @@EDIT '{path}': found '{snippet}'. Expected @@FIND, @@AFTER, @@BEFORE, @@SUB, @@LINE, or @@END (if this is code, check for an extra @@END or missing @@WITH above)."
    )
}

/// Returns a compact ±`radius` line excerpt around a 1-based parse error line for inline UI display.
pub fn parse_error_excerpt_lines(
    raw_input: &str,
    err_line: usize,
    radius: usize,
) -> Vec<(usize, String, bool)> {
    let normalized = raw_input.replace("\r\n", "\n");
    let cleaned = strip_outer_markdown_fence(&normalized);
    let lines: Vec<&str> = cleaned.split('\n').collect();
    if lines.is_empty() || err_line == 0 {
        return Vec::new();
    }
    let target = err_line.min(lines.len());
    let start = target.saturating_sub(radius).max(1);
    let end = (target + radius).min(lines.len());
    (start..=end)
        .map(|ln| (ln, lines[ln - 1].to_string(), ln == target))
        .collect()
}

/// Builds a compact, token-efficient parse-error report with ±4 surrounding lines for AI fixes.
pub fn build_parse_error_report(raw_input: &str, err: &ParseError) -> String {
    let excerpt = parse_error_excerpt_lines(raw_input, err.line, 4);
    let mut out = format!("Patch syntax error:\n{err}\n");
    if !excerpt.is_empty() {
        out.push_str(&format!("\nContext around line {}:\n", err.line));
        for (ln, text, is_target) in excerpt {
            let marker = if is_target { ">>" } else { "  " };
            out.push_str(&format!("{marker}{ln:>4}| {text}\n"));
        }
    }
    out.push_str(
        "\n[AiPatch Parse Fix]: Fix the syntax error above and reply with the corrected @@ patch block (escape literal @@ directive lines in file content with \\@@).\n",
    );
    out
}

fn build_find_pattern(find_lines: &[&str], line_no: usize) -> Result<FindPattern, ParseError> {
    if find_lines.is_empty() {
        return Err(ParseError {
            line: line_no,
            message: "@@FIND block cannot be empty.".into(),
        });
    }

    let wildcard_positions: Vec<usize> = find_lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.trim() == "@@...")
        .map(|(idx, _)| idx)
        .collect();

    match wildcard_positions.len() {
        0 => {
            let exact = find_lines
                .iter()
                .map(|l| unescape_directive_line(l))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(FindPattern::Exact(exact))
        }
        1 => {
            let pos = wildcard_positions[0];
            let start = find_lines[..pos]
                .iter()
                .map(|l| unescape_directive_line(l))
                .collect::<Vec<_>>()
                .join("\n");
            let end = find_lines[pos + 1..]
                .iter()
                .map(|l| unescape_directive_line(l))
                .collect::<Vec<_>>()
                .join("\n");
            if start.trim().is_empty() || end.trim().is_empty() {
                return Err(ParseError {
                    line: line_no,
                    message: "@@FIND with @@... must have both start and end anchor lines.".into(),
                });
            }
            Ok(FindPattern::Range { start, end })
        }
        _ => Err(ParseError {
            line: line_no,
            message: "Only one @@... wildcard is allowed inside a single @@FIND block.".into(),
        }),
    }
}

fn parse_line_range(input: &str, line_no: usize) -> Result<(usize, usize), ParseError> {
    let trimmed = input.trim();
    if let Some((a, b)) = trimmed.split_once('-') {
        let start: usize = a.trim().parse().map_err(|_| ParseError {
            line: line_no,
            message: format!("Invalid start line number in '@@LINE {trimmed}'."),
        })?;
        let end: usize = b.trim().parse().map_err(|_| ParseError {
            line: line_no,
            message: format!("Invalid end line number in '@@LINE {trimmed}'."),
        })?;
        if start == 0 || end < start {
            return Err(ParseError {
                line: line_no,
                message: format!("Invalid line range {start}-{end} (must be 1-based and start <= end)."),
            });
        }
        Ok((start, end))
    } else {
        let single: usize = trimmed.parse().map_err(|_| ParseError {
            line: line_no,
            message: format!("Invalid line number in '@@LINE {trimmed}'."),
        })?;
        if single == 0 {
            return Err(ParseError {
                line: line_no,
                message: "Line number must be >= 1.".into(),
            });
        }
        Ok((single, single))
    }
}

/// Unescapes literal \@@<KEYWORD> lines so files containing @@END/@@FIND can be patched safely
fn unescape_directive_line(line: &str) -> String {
    let trimmed = line.trim_start();
    if let Some(after_slash) = trimmed.strip_prefix("\\@@") {
        let is_keyword = after_slash == "END"
            || after_slash == "FIND"
            || after_slash == "WITH"
            || after_slash == "AFTER"
            || after_slash == "BEFORE"
            || after_slash == "..."
            || after_slash.starts_with("NEW ")
            || after_slash.starts_with("EDIT ")
            || after_slash.starts_with("LINE ")
            || after_slash.starts_with("DEL ")
            || after_slash.starts_with("MOV ")
            || after_slash.starts_with("CPY ")
            || after_slash.starts_with("GET ")
            || after_slash.starts_with("GET* ")
            || after_slash == "RUN"
            || after_slash.starts_with("RUN ")
            || after_slash.starts_with("RUN:")
            || after_slash.starts_with("RUN(")
            || after_slash.starts_with("ZIP ")
            || after_slash.starts_with("UNZIP ")
            || after_slash == "PACK"
            || after_slash.starts_with("PACK ")
            || after_slash == "DEDUP"
            || after_slash.starts_with("DEDUP ")
            || after_slash == "SORT"
            || after_slash.starts_with("SORT ")
            || after_slash == "TRIM"
            || after_slash.starts_with("TRIM ")
            || after_slash.starts_with("WRAP ")
            || after_slash.starts_with("WRAP:")
            || after_slash.starts_with("FMT ")
            || after_slash.starts_with("CASE ")
            || after_slash.starts_with("SUB ")
            || after_slash.starts_with("SUB* ")
            || after_slash.starts_with("REGEX ")
            || after_slash.starts_with("REGEX* ");
        if is_keyword {
            let leading_len = line.len() - trimmed.len();
            let mut out = String::with_capacity(line.len() - 1);
            out.push_str(&line[..leading_len]);
            out.push_str(&trimmed[1..]);
            return out;
        }
    }
    line.to_string()
}

fn parse_sub_pair(rest: &str, line_no: usize) -> Result<(String, String), ParseError> {
    let trimmed_end = rest.trim_end_matches('\r');
    let (old, new) = if let Some((l, r)) = trimmed_end.split_once(" @@> ") {
        (l.to_string(), r.to_string())
    } else if let Some(l) = trimmed_end.strip_suffix(" @@>") {
        (l.to_string(), String::new())
    } else if let Some((l, r)) = trimmed_end.split_once("@@>") {
        (
            l.strip_suffix(' ').unwrap_or(l).to_string(),
            r.strip_prefix(' ').unwrap_or(r).to_string(),
        )
    } else {
        return Err(ParseError {
            line: line_no,
            message: "Invalid @@SUB syntax. Expected: @@SUB old @@> new".into(),
        });
    };

    if old.is_empty() {
        return Err(ParseError {
            line: line_no,
            message: "@@SUB target (left side of @@>) cannot be empty.".into(),
        });
    }
    Ok((old, new))
}

fn parse_wrap_pair(rest: &str, line_no: usize) -> Result<(String, String), ParseError> {
    let trimmed_end = rest.trim_end_matches('\r');
    let (prefix, suffix) = if let Some((l, r)) = trimmed_end.split_once(" @@> ") {
        (l.to_string(), r.to_string())
    } else if let Some(l) = trimmed_end.strip_suffix(" @@>") {
        (l.to_string(), String::new())
    } else if let Some(r) = trimmed_end.strip_prefix("@@> ") {
        (String::new(), r.to_string())
    } else if let Some((l, r)) = trimmed_end.split_once("@@>") {
        (
            l.strip_suffix(' ').unwrap_or(l).to_string(),
            r.strip_prefix(' ').unwrap_or(r).to_string(),
        )
    } else {
        return Err(ParseError {
            line: line_no,
            message: "Invalid @@WRAP syntax. Expected: @@WRAP[:start-end] prefix @@> suffix".into(),
        });
    };

    if prefix.is_empty() && suffix.is_empty() {
        return Err(ParseError {
            line: line_no,
            message: "@@WRAP must specify at least a prefix or a suffix.".into(),
        });
    }
    Ok((prefix, suffix))
}

fn parse_copy_source(raw: &str, line_no: usize) -> Result<(String, Option<(usize, usize)>), ParseError> {
    let trimmed = raw.trim().trim_matches('`').trim_matches('"').trim_matches('\'');
    if let Some((path_part, range_part)) = trimmed.rsplit_once(':') {
        let looks_like_range = !range_part.is_empty()
            && range_part
                .chars()
                .all(|c| c.is_ascii_digit() || c == '-' || c.is_whitespace());
        if looks_like_range && !path_part.is_empty() {
            let range = parse_line_range(range_part, line_no)?;
            let path = clean_path(path_part, line_no)?;
            return Ok((path, Some(range)));
        }
    }
    Ok((clean_path(trimmed, line_no)?, None))
}

fn is_top_level_directive(trimmed: &str) -> bool {
    trimmed.starts_with("@@NEW ")
        || trimmed.starts_with("@@EDIT ")
        || trimmed.starts_with("@@DEL ")
        || trimmed.starts_with("@@MOV ")
        || trimmed.starts_with("@@CPY ")
        || trimmed.starts_with("@@GET ")
        || trimmed.starts_with("@@GET* ")
        || trimmed == "@@RUN"
        || trimmed.starts_with("@@RUN ")
        || trimmed.starts_with("@@RUN:")
        || trimmed.starts_with("@@RUN(")
        || trimmed.starts_with("@@ZIP ")
        || trimmed.starts_with("@@UNZIP ")
        || trimmed == "@@PACK"
        || trimmed.starts_with("@@PACK ")
}

fn parse_pack_header(
    header_rest: &str,
    line_no: usize,
) -> Result<(bool, bool, bool, Vec<PackRequestItem>), ParseError> {
    let mut include_tree = false;
    let mut include_line_numbers = true;
    let mut outline_only = false;
    let mut items = Vec::new();

    for tok in header_rest.split_whitespace() {
        match tok.to_lowercase().as_str() {
            "tree" => include_tree = true,
            "notree" => include_tree = false,
            "outline" => outline_only = true,
            "lines" => include_line_numbers = true,
            "nolines" => include_line_numbers = false,
            _ => {
                let (path, line_range) = parse_copy_source(tok, line_no)?;
                items.push(PackRequestItem { path, line_range });
            }
        }
    }

    Ok((include_tree, include_line_numbers, outline_only, items))
}

fn parse_get_op(rest: &str, line_no: usize) -> Result<(String, String, bool), ParseError> {
    let parts: Vec<&str> = rest.split("->").collect();
    if parts.len() != 2 {
        return Err(ParseError {
            line: line_no,
            message: "Invalid @@GET syntax. Expected: @@GET https://url -> dest/path [(extract)]"
                .into(),
        });
    }

    let url = parts[0]
        .trim()
        .trim_matches('`')
        .trim_matches('"')
        .trim_matches('\'')
        .to_string();
    if url.is_empty() {
        return Err(ParseError {
            line: line_no,
            message: "@@GET URL cannot be empty.".into(),
        });
    }

    let mut dst_raw = parts[1].trim();
    let mut extract = false;
    for suffix in ["(extract)", "[extract]", "(unzip)", "[unzip]"] {
        if let Some(stripped) = dst_raw
            .strip_suffix(suffix)
            .or_else(|| {
                if dst_raw.to_lowercase().ends_with(suffix) {
                    Some(&dst_raw[..dst_raw.len() - suffix.len()])
                } else {
                    None
                }
            })
        {
            dst_raw = stripped.trim();
            extract = true;
            break;
        }
    }

    let to = clean_path(dst_raw, line_no)?;
    Ok((url, to, extract))
}

fn parse_run_header(
    line: &str,
    line_no: usize,
) -> Result<(CommandShell, Option<String>, Option<String>), ParseError> {
    let after_run = line.strip_prefix("@@RUN").unwrap_or("");
    let mut shell = CommandShell::Default;
    let mut cwd = None;

    // Header token ends at the first space (everything after is an inline command)
    let (header_mod, inline_part) = match after_run.find(' ') {
        Some(pos) => (&after_run[..pos], after_run[pos + 1..].trim()),
        None => (after_run.trim(), ""),
    };

    let mut mod_rest = header_mod;
    if let Some(after_colon) = mod_rest.strip_prefix(':') {
        let end = after_colon.find('(').unwrap_or(after_colon.len());
        let sh_tok = &after_colon[..end];
        shell = match sh_tok.to_lowercase().as_str() {
            "ps" | "pwsh" | "powershell" => CommandShell::PowerShell,
            "cmd" => CommandShell::Cmd,
            "" => CommandShell::Default,
            other => {
                return Err(ParseError {
                    line: line_no,
                    message: format!(
                        "Unknown @@RUN shell ':{other}'. Expected :ps, :cmd, or plain @@RUN."
                    ),
                });
            }
        };
        mod_rest = &after_colon[end..];
    }

    if let Some(after_open) = mod_rest.strip_prefix('(') {
        let Some(dir_part) = after_open.strip_suffix(')') else {
            return Err(ParseError {
                line: line_no,
                message: "Unclosed '(' in @@RUN working directory header.".into(),
            });
        };
        if !dir_part.trim().is_empty() {
            cwd = Some(clean_path(dir_part, line_no)?);
        }
    } else if !mod_rest.is_empty() {
        return Err(ParseError {
            line: line_no,
            message: format!("Invalid @@RUN modifier '{mod_rest}'."),
        });
    }

    let inline_cmd = if inline_part.is_empty() {
        None
    } else {
        Some(inline_part.to_string())
    };

    Ok((shell, cwd, inline_cmd))
}

fn clean_path(raw: &str, line_no: usize) -> Result<String, ParseError> {
    let p = raw.trim().trim_matches('`').trim_matches('"').trim_matches('\'');
    if p.is_empty() {
        return Err(ParseError {
            line: line_no,
            message: "File path cannot be empty.".into(),
        });
    }
    Ok(p.replace('\\', "/"))
}

/// Anti-lazy AI guard: prevents accidental code loss from @@... placeholders inside @@WITH or @@NEW
fn check_lazy_placeholder(content: &str, line_no: usize, path: &str) -> Result<(), ParseError> {
    for line in content.lines() {
        if line.trim() == "@@..." {
            return Err(ParseError {
                line: line_no,
                message: format!(
                    "Safety Guard: '@@...' is forbidden inside @@WITH/@@NEW ('{path}'). It is only allowed inside @@FIND."
                ),
            });
        }
    }
    Ok(())
}

/// Strips outer Markdown code fences (``` or ````) wrapping the patch block, ignoring unrelated prose
fn strip_outer_markdown_fence(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();

    let is_directive = |s: &str| {
        s.starts_with("@@NEW ")
            || s.starts_with("@@EDIT ")
            || s.starts_with("@@DEL ")
            || s.starts_with("@@MOV ")
            || s.starts_with("@@CPY ")
            || s.starts_with("@@GET ")
            || s.starts_with("@@GET* ")
            || s == "@@RUN"
            || s.starts_with("@@RUN ")
            || s.starts_with("@@RUN:")
            || s.starts_with("@@RUN(")
            || s.starts_with("@@ZIP ")
            || s.starts_with("@@UNZIP ")
            || s == "@@PACK"
            || s.starts_with("@@PACK ")
    };

    let mut idx = 0;
    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        let norm_trim = normalize_directive_case(trimmed);
        if is_directive(&norm_trim) {
            return input.to_string();
        }

        let backticks = trimmed.bytes().take_while(|&b| b == b'`').count();
        if backticks >= 3 {
            let closing_marker = "`".repeat(backticks);
            let mut search_from = idx + 1;
            let mut end_idx = None;
            while let Some(rel) = lines[search_from..]
                .iter()
                .position(|l| l.trim() == closing_marker)
            {
                let candidate = search_from + rel;
                // Keep scanning if a block is still unclosed and later lines continue with @@ directives
                let body_slice = &lines[idx + 1..candidate];
                let unclosed = has_unclosed_block(body_slice);
                let more_directives_ahead = lines[candidate + 1..].iter().any(|l| {
                    let t = normalize_directive_case(l.trim());
                    t == "@@END" || is_directive(&t) || is_edit_sub_directive(&t)
                });
                if unclosed && more_directives_ahead {
                    search_from = candidate + 1;
                    continue;
                }
                end_idx = Some(candidate);
                break;
            }

            let body = match end_idx {
                Some(end) => &lines[idx + 1..end],
                None => &lines[idx + 1..],
            };

            if body
                .iter()
                .any(|l| is_directive(&normalize_directive_case(l.trim())))
            {
                return body.join("\n");
            }

            idx = end_idx.map(|e| e + 1).unwrap_or(lines.len());
            continue;
        }
        idx += 1;
    }

    input.to_string()
}

fn has_unclosed_block(body_lines: &[&str]) -> bool {
    let mut open_blocks = 0i32;
    for l in body_lines {
        let t = normalize_directive_case(l.trim());
        if t.starts_with("@@NEW ")
            || t.starts_with("@@EDIT ")
            || t == "@@PACK"
            || t.starts_with("@@PACK ")
            || t == "@@RUN"
            || (t.starts_with("@@RUN:") && !t.contains(' '))
        {
            open_blocks += 1;
        } else if t == "@@END" && open_blocks > 0 {
            open_blocks -= 1;
        }
    }
    open_blocks > 0
}

/// Losslessly serializes a PatchDocument back into canonical @@ patch syntax (used after in-place Fix Mode merges)
pub fn serialize_patch(doc: &PatchDocument) -> String {
    let mut out = Vec::new();
    for op in &doc.operations {
        match op {
            PatchOp::NewFile { path, content } => {
                out.push(format!("@@NEW {path}"));
                for line in content.split('\n') {
                    out.push(escape_directive_line(line));
                }
                out.push("@@END".into());
                out.push(String::new());
            }
            PatchOp::EditFile { path, blocks } => {
                out.push(format!("@@EDIT {path}"));
                for b in blocks {
                    match &b.target {
                        EditTarget::Find(FindPattern::Exact(needle)) => {
                            out.push("@@FIND".into());
                            for line in needle.split('\n') {
                                out.push(escape_directive_line(line));
                            }
                            out.push("@@WITH".into());
                            if !b.replacement.is_empty() {
                                for line in b.replacement.split('\n') {
                                    out.push(escape_directive_line(line));
                                }
                            }
                        }
                        EditTarget::Find(FindPattern::Range { start, end }) => {
                            out.push("@@FIND".into());
                            for line in start.split('\n') {
                                out.push(escape_directive_line(line));
                            }
                            out.push("@@...".into());
                            for line in end.split('\n') {
                                out.push(escape_directive_line(line));
                            }
                            out.push("@@WITH".into());
                            if !b.replacement.is_empty() {
                                for line in b.replacement.split('\n') {
                                    out.push(escape_directive_line(line));
                                }
                            }
                        }
                        EditTarget::InsertAfter(anchor) => {
                            out.push("@@AFTER".into());
                            for line in anchor.split('\n') {
                                out.push(escape_directive_line(line));
                            }
                            out.push("@@WITH".into());
                            if !b.replacement.is_empty() {
                                for line in b.replacement.split('\n') {
                                    out.push(escape_directive_line(line));
                                }
                            }
                        }
                        EditTarget::InsertBefore(anchor) => {
                            out.push("@@BEFORE".into());
                            for line in anchor.split('\n') {
                                out.push(escape_directive_line(line));
                            }
                            out.push("@@WITH".into());
                            if !b.replacement.is_empty() {
                                for line in b.replacement.split('\n') {
                                    out.push(escape_directive_line(line));
                                }
                            }
                        }
                        EditTarget::Sub { old, replace_all } => {
                            let kw = if *replace_all { "@@SUB*" } else { "@@SUB" };
                            if b.replacement.is_empty() {
                                out.push(format!("{kw} {old} @@>"));
                            } else {
                                out.push(format!("{kw} {old} @@> {}", b.replacement));
                            }
                        }
                        EditTarget::Regex {
                            pattern,
                            replace_all,
                        } => {
                            let kw = if *replace_all { "@@REGEX*" } else { "@@REGEX" };
                            if b.replacement.is_empty() {
                                out.push(format!("{kw} {pattern} @@>"));
                            } else {
                                out.push(format!("{kw} {pattern} @@> {}", b.replacement));
                            }
                        }
                        EditTarget::Dedup {
                            case_insensitive,
                            line_range,
                        } => {
                            let mut s = String::from("@@DEDUP");
                            if *case_insensitive {
                                s.push_str(" i");
                            }
                            if let Some((a, b)) = line_range {
                                s.push_str(&format!(" {a}-{b}"));
                            }
                            out.push(s);
                        }
                        EditTarget::Sort { mode, line_range } => {
                            let mut s = String::from("@@SORT");
                            match mode {
                                SortMode::Asc => {}
                                SortMode::AscIgnoreCase => s.push_str(" i"),
                                SortMode::Desc => s.push_str(" desc"),
                                SortMode::DescIgnoreCase => s.push_str(" desc i"),
                                SortMode::Numeric => s.push_str(" num"),
                                SortMode::LengthAsc => s.push_str(" len"),
                                SortMode::Reverse => s.push_str(" rev"),
                            }
                            if let Some((a, b)) = line_range {
                                s.push_str(&format!(" {a}-{b}"));
                            }
                            out.push(s);
                        }
                        EditTarget::Trim { mode, line_range } => {
                            let mut s = String::from("@@TRIM");
                            match mode {
                                TrimMode::Default => {}
                                TrimMode::Both => s.push_str(" both"),
                                TrimMode::EmptyOnly => s.push_str(" empty"),
                            }
                            if let Some((a, b)) = line_range {
                                s.push_str(&format!(" {a}-{b}"));
                            }
                            out.push(s);
                        }
                        EditTarget::Wrap {
                            prefix,
                            suffix,
                            line_range,
                        } => {
                            let head = match line_range {
                                Some((a, b)) => format!("@@WRAP:{a}-{b}"),
                                None => "@@WRAP".to_string(),
                            };
                            if suffix.is_empty() {
                                out.push(format!("{head} {prefix} @@>"));
                            } else if prefix.is_empty() {
                                out.push(format!("{head} @@> {suffix}"));
                            } else {
                                out.push(format!("{head} {prefix} @@> {suffix}"));
                            }
                        }
                        EditTarget::Format(fmt) => {
                            let mode_str = match fmt {
                                FormatMode::JsonPretty => "json",
                                FormatMode::JsonMinify => "json-min",
                                FormatMode::Lf => "lf",
                                FormatMode::Crlf => "crlf",
                            };
                            out.push(format!("@@FMT {mode_str}"));
                        }
                        EditTarget::Case { mode, line_range } => {
                            let mode_str = match mode {
                                CaseMode::Upper => "upper",
                                CaseMode::Lower => "lower",
                                CaseMode::Title => "title",
                                CaseMode::Snake => "snake",
                                CaseMode::Camel => "camel",
                                CaseMode::Pascal => "pascal",
                            };
                            let mut s = format!("@@CASE {mode_str}");
                            if let Some((a, b)) = line_range {
                                s.push_str(&format!(" {a}-{b}"));
                            }
                            out.push(s);
                        }
                        EditTarget::LineRange { start, end } => {
                            if start == end {
                                out.push(format!("@@LINE {start}"));
                            } else {
                                out.push(format!("@@LINE {start}-{end}"));
                            }
                            out.push("@@WITH".into());
                            if !b.replacement.is_empty() {
                                for line in b.replacement.split('\n') {
                                    out.push(escape_directive_line(line));
                                }
                            }
                        }
                    }
                }
                out.push("@@END".into());
                out.push(String::new());
            }
            PatchOp::Delete { path } => {
                out.push(format!("@@DEL {path}"));
                out.push(String::new());
            }
            PatchOp::Move { from, to } => {
                out.push(format!("@@MOV {from} -> {to}"));
                out.push(String::new());
            }
            PatchOp::Copy {
                from,
                to,
                line_range,
            } => {
                if let Some((s, e)) = line_range {
                    out.push(format!("@@CPY {from}:{s}-{e} -> {to}"));
                } else {
                    out.push(format!("@@CPY {from} -> {to}"));
                }
                out.push(String::new());
            }
            PatchOp::Download { url, to, extract } => {
                if *extract {
                    out.push(format!("@@GET {url} -> {to} (extract)"));
                } else {
                    out.push(format!("@@GET {url} -> {to}"));
                }
                out.push(String::new());
            }
            PatchOp::RunCommand {
                command,
                shell,
                cwd,
            } => {
                let mut head = String::from("@@RUN");
                match shell {
                    CommandShell::Default => {}
                    CommandShell::PowerShell => head.push_str(":ps"),
                    CommandShell::Cmd => head.push_str(":cmd"),
                }
                if let Some(dir) = cwd {
                    head.push_str(&format!("({dir})"));
                }
                if command.contains('\n') {
                    out.push(head);
                    for line in command.split('\n') {
                        out.push(escape_directive_line(line));
                    }
                    out.push("@@END".into());
                } else {
                    out.push(format!("{head} {command}"));
                }
                out.push(String::new());
            }
            PatchOp::Archive { from, to } => {
                out.push(format!("@@ZIP {from} -> {to}"));
                out.push(String::new());
            }
            PatchOp::Extract { from, to } => {
                out.push(format!("@@UNZIP {from} -> {to}"));
                out.push(String::new());
            }
            PatchOp::PackRequest {
                items,
                include_tree,
                include_line_numbers,
                outline_only,
            } => {
                let mut flags = Vec::new();
                if *include_tree {
                    flags.push("tree");
                }
                if *outline_only {
                    flags.push("outline");
                }
                if !*include_line_numbers {
                    flags.push("nolines");
                }
                if flags.is_empty() {
                    out.push("@@PACK".into());
                } else {
                    out.push(format!("@@PACK {}", flags.join(" ")));
                }
                for item in items {
                    if let Some((s, e)) = item.line_range {
                        out.push(format!("{}:{s}-{e}", item.path));
                    } else {
                        out.push(item.path.clone());
                    }
                }
                out.push("@@END".into());
                out.push(String::new());
            }
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn escape_directive_line(line: &str) -> String {
    let trimmed = line.trim_start();
    if let Some(after_at) = trimmed.strip_prefix("@@") {
        let is_keyword = after_at == "END"
            || after_at == "FIND"
            || after_at == "WITH"
            || after_at == "AFTER"
            || after_at == "BEFORE"
            || after_at == "..."
            || after_at.starts_with("NEW ")
            || after_at.starts_with("EDIT ")
            || after_at.starts_with("LINE ")
            || after_at.starts_with("DEL ")
            || after_at.starts_with("MOV ")
            || after_at.starts_with("CPY ")
            || after_at.starts_with("GET ")
            || after_at.starts_with("GET* ")
            || after_at == "RUN"
            || after_at.starts_with("RUN ")
            || after_at.starts_with("RUN:")
            || after_at.starts_with("RUN(")
            || after_at.starts_with("ZIP ")
            || after_at.starts_with("UNZIP ")
            || after_at == "PACK"
            || after_at.starts_with("PACK ")
            || after_at == "DEDUP"
            || after_at.starts_with("DEDUP ")
            || after_at == "SORT"
            || after_at.starts_with("SORT ")
            || after_at == "TRIM"
            || after_at.starts_with("TRIM ")
            || after_at.starts_with("WRAP ")
            || after_at.starts_with("WRAP:")
            || after_at.starts_with("FMT ")
            || after_at.starts_with("CASE ")
            || after_at.starts_with("SUB ")
            || after_at.starts_with("SUB* ")
            || after_at.starts_with("REGEX ")
            || after_at.starts_with("REGEX* ");
        if is_keyword {
            let leading = line.len() - trimmed.len();
            let mut out = String::with_capacity(line.len() + 1);
            out.push_str(&line[..leading]);
            out.push('\\');
            out.push_str(trimmed);
            return out;
        }
    }
    line.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_operations_inside_4_backtick_fence() {
        let input = r#"Sure! Here is your patch:
````patch
@@NEW src/hello.rs
fn main() {
    println!("Hello!");
}
@@END

@@EDIT src/app.rs
@@FIND
let x = 1;
@@WITH
let x = 2;
@@FIND
fn big() {
@@...
    done();
}
@@WITH
fn big() {
    fast();
}
@@LINE 10-15
@@WITH
// replaced lines
@@END

@@DEL old/temp.txt
@@MOV docs/a.md -> docs/readme.md
````
"#;

        assert!(is_likely_patch(input));
        let doc = parse_patch(input, true).expect("should parse cleanly");
        assert_eq!(doc.operations.len(), 4);

        match &doc.operations[1] {
            PatchOp::EditFile { path, blocks } => {
                assert_eq!(path, "src/app.rs");
                assert_eq!(blocks.len(), 3);
                assert_eq!(
                    blocks[0].target,
                    EditTarget::Find(FindPattern::Exact("let x = 1;".into()))
                );
                assert_eq!(
                    blocks[1].target,
                    EditTarget::Find(FindPattern::Range {
                        start: "fn big() {".into(),
                        end: "    done();\n}".into(),
                    })
                );
                assert_eq!(
                    blocks[2].target,
                    EditTarget::LineRange { start: 10, end: 15 }
                );
            }
            _ => panic!("Expected EditFile"),
        }
    }

    #[test]
    fn blocks_lazy_wildcard_inside_with() {
        let bad_input = r#"@@EDIT a.rs
@@FIND
foo();
@@WITH
@@...
bar();
@@END"#;
        let err = parse_patch(bad_input, true).unwrap_err();
        assert!(err.message.contains("Safety Guard"));
    }

    #[test]
    fn ignores_normal_clipboard_text() {
        assert!(!is_likely_patch("Hello world, just copying normal text."));
    }

    #[test]
    fn unescapes_literal_directive_lines() {
        let input = "@@NEW doc.md\nExample:\n\\@@END\n@@END";
        let doc = parse_patch(input, true).expect("should parse escaped @@END");
        match &doc.operations[0] {
            PatchOp::NewFile { content, .. } => assert_eq!(content, "Example:\n@@END"),
            _ => panic!("Expected NewFile"),
        }
    }

    #[test]
    fn parses_after_and_before_insertion_blocks() {
        let input = [
            "@@EDIT src/config.rs",
            "@@AFTER",
            "    pub opacity: u8,",
            "@@WITH",
            "    pub check_updates: bool,",
            "@@BEFORE",
            "    pub colors: PingColors,",
            "@@WITH",
            "    pub extra: u32,",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&input, true).expect("should parse @@AFTER and @@BEFORE");
        match &doc.operations[0] {
            PatchOp::EditFile { blocks, .. } => {
                assert_eq!(blocks.len(), 2);
                assert_eq!(
                    blocks[0].target,
                    EditTarget::InsertAfter("    pub opacity: u8,".into())
                );
                assert_eq!(
                    blocks[1].target,
                    EditTarget::InsertBefore("    pub colors: PingColors,".into())
                );
            }
            _ => panic!("Expected EditFile"),
        }
    }

    #[test]
    fn parses_cpy_whole_file_and_line_slice() {
        let input = [
            "@@CPY src/a.rs -> src/b.rs",
            "@@CPY src/app.rs:10-45 -> src/extracted.rs",
        ]
        .join("\n");
        let doc = parse_patch(&input, true).expect("should parse @@CPY");
        assert_eq!(doc.operations.len(), 2);
        assert_eq!(
            doc.operations[0],
            PatchOp::Copy {
                from: "src/a.rs".into(),
                to: "src/b.rs".into(),
                line_range: None,
            }
        );
        assert_eq!(
            doc.operations[1],
            PatchOp::Copy {
                from: "src/app.rs".into(),
                to: "src/extracted.rs".into(),
                line_range: Some((10, 45)),
            }
        );
    }

    #[test]
    fn parses_sub_and_sub_all_safely_with_language_arrows() {
        let input = [
            "@@EDIT src/demo.rs",
            "@@SUB fn calc() -> i32 @@> fn calc() -> i64",
            "@@SUB* $this->oldName @@> $this->newName",
            "@@SUB , unused @@>",
            "@@END",
        ]
        .join("\n");
        let doc = parse_patch(&input, true).expect("should parse @@SUB");
        match &doc.operations[0] {
            PatchOp::EditFile { blocks, .. } => {
                assert_eq!(blocks.len(), 3);
                assert_eq!(
                    blocks[0].target,
                    EditTarget::Sub {
                        old: "fn calc() -> i32".into(),
                        replace_all: false,
                    }
                );
                assert_eq!(blocks[0].replacement, "fn calc() -> i64");
                assert_eq!(
                    blocks[1].target,
                    EditTarget::Sub {
                        old: "$this->oldName".into(),
                        replace_all: true,
                    }
                );
                assert_eq!(blocks[1].replacement, "$this->newName");
                assert_eq!(blocks[2].replacement, "");
            }
            _ => panic!("Expected EditFile"),
        }
    }

    #[test]
    fn serialize_and_reparse_roundtrip_preserves_all_operations() {
        let input = [
            "@@NEW demo.txt",
            "hello",
            "\\@@END",
            "@@END",
            "",
            "@@EDIT app.rs",
            "@@SUB 1.0 @@> 1.1",
            "@@AFTER",
            "let a = 1;",
            "@@WITH",
            "let b = 2;",
            "@@LINE 10-12",
            "@@WITH",
            "// replaced",
            "@@END",
            "",
            "@@CPY a.rs:2-5 -> b.rs",
            "@@MOV old.rs -> new.rs",
            "@@DEL tmp.rs",
        ]
        .join("\n");

        let parsed = parse_patch(&input, true).unwrap();
        let serialized = serialize_patch(&parsed);
        let reparsed = parse_patch(&serialized, true).unwrap();
        assert_eq!(parsed.operations, reparsed.operations);
    }

    #[test]
    fn recovers_inner_end_between_edit_subblocks_with_double_closing_end() {
        let input = [
            "@@EDIT example.txt",
            "@@FIND",
            "line1",
            "@@WITH",
            "new1",
            "@@END",
            "@@FIND",
            "line2",
            "@@WITH",
            "new2",
            "@@END",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&input, true).expect("should parse all sub-blocks");
        assert_eq!(doc.operations.len(), 1);
        match &doc.operations[0] {
            PatchOp::EditFile { path, blocks } => {
                assert_eq!(path, "example.txt");
                assert_eq!(blocks.len(), 2);
                assert_eq!(blocks[0].replacement, "new1");
                assert_eq!(blocks[1].replacement, "new2");
            }
            _ => panic!("Expected EditFile"),
        }
    }

    #[test]
    fn recovers_inner_end_after_sub_and_after_before_next_edit() {
        let input = [
            "@@EDIT a.txt",
            "@@SUB foo @@> bar",
            "@@END",
            "@@AFTER",
            "bar",
            "@@WITH",
            "baz",
            "@@END",
            "@@EDIT b.txt",
            "@@SUB x @@> y",
            "@@END",
        ]
        .join("\n");

        let doc = parse_patch(&input, true).expect("should parse both files");
        assert_eq!(doc.operations.len(), 2);
        match &doc.operations[0] {
            PatchOp::EditFile { blocks, .. } => assert_eq!(blocks.len(), 2),
            _ => panic!("Expected EditFile"),
        }
    }

    #[test]
    fn rejects_orphaned_edit_subdirectives_outside_edit_block() {
        let input = [
            "@@NEW a.txt",
            "hello",
            "@@END",
            "@@FIND",
            "oops",
            "@@WITH",
            "bar",
            "@@END",
        ]
        .join("\n");

        let err = parse_patch(&input, true).unwrap_err();
        assert!(err.message.contains("outside of an @@EDIT block"));
    }

    #[test]
    fn parses_and_serializes_transform_directives() {
        let input = [
            "@@EDIT list.txt",
            "@@REGEX* px\\((\\d+)\\) @@> scaled($1)",
            "@@DEDUP i 1-10",
            "@@SORT num 1-10",
            "@@TRIM empty 1-10",
            "@@WRAP:2-5 \" @@> \",",
            "@@WRAP:6-8 @@> ;",
            "@@CASE snake 1-5",
            "@@FMT json",
            "@@END",
        ]
        .join("\n");

        let parsed = parse_patch(&input, true).unwrap();
        let serialized = serialize_patch(&parsed);
        let reparsed = parse_patch(&serialized, true).unwrap();
        assert_eq!(parsed.operations, reparsed.operations);
    }

    #[test]
    fn parses_and_serializes_get_and_run_directives() {
        let input = [
            "@@GET https://example.com/icon.png -> assets/icon.png",
            "@@GET https://example.com/pkg.zip -> vendor/pkg/ (extract)",
            "@@RUN cargo test",
            "@@RUN:cmd(scripts) dir /b",
            "@@RUN:ps",
            "git add .",
            "git status",
            "@@END",
        ]
        .join("\n");

        assert!(is_likely_patch(&input));
        let parsed = parse_patch(&input, true).expect("should parse @@GET and @@RUN");
        assert_eq!(parsed.operations.len(), 5);

        assert_eq!(
            parsed.operations[1],
            PatchOp::Download {
                url: "https://example.com/pkg.zip".into(),
                to: "vendor/pkg/".into(),
                extract: true,
            }
        );
        assert_eq!(
            parsed.operations[3],
            PatchOp::RunCommand {
                command: "dir /b".into(),
                shell: CommandShell::Cmd,
                cwd: Some("scripts".into()),
            }
        );

        let serialized = serialize_patch(&parsed);
        let reparsed = parse_patch(&serialized, true).unwrap();
        assert_eq!(parsed.operations, reparsed.operations);
    }

    #[test]
    fn parses_and_serializes_zip_and_unzip_directives() {
        let input = [
            "@@ZIP src -> dist/src_backup.zip",
            "@@UNZIP dist/src_backup.zip -> restored/",
        ]
        .join("\n");
        assert!(is_likely_patch(&input));
        let parsed = parse_patch(&input, true).unwrap();
        assert_eq!(parsed.operations.len(), 2);
        let serialized = serialize_patch(&parsed);
        let reparsed = parse_patch(&serialized, true).unwrap();
        assert_eq!(parsed.operations, reparsed.operations);
    }

    #[test]
    fn parses_and_serializes_pack_requests() {
        let input = [
            "@@PACK tree lines",
            "src/config.rs",
            "src/core/applier.rs:10-45",
            "@@END",
            "@@PACK outline src/main.rs:1-20",
        ]
        .join("\n");

        assert!(is_likely_patch(&input));
        let parsed = parse_patch(&input, true).unwrap();
        assert_eq!(parsed.operations.len(), 2);

        let serialized = serialize_patch(&parsed);
        let reparsed = parse_patch(&serialized, true).unwrap();
        assert_eq!(parsed.operations, reparsed.operations);
    }

    #[test]
    fn tolerates_case_insensitive_keywords_separators_and_missing_end_between_files() {
        let input = [
            "@@edit src/a.ts",
            "@@sub oldVal @@> newVal",
            "---",
            "@@find",
            "const x = 1;",
            "@@with",
            "const x = 2;",
            "@@new src/b.ts",
            "export const B = true;",
            "@@end",
        ]
        .join("\n");

        assert!(is_likely_patch(&input));
        let doc = parse_patch(&input, true).expect("should recover cleanly with warnings");
        assert_eq!(doc.operations.len(), 2);
        assert!(doc.warnings.len() >= 2, "Warnings: {:?}", doc.warnings);
    }

    #[test]
    fn parse_error_suggests_typos_and_builds_compact_report() {
        let bad = [
            "@@EDIT src/app.ts",
            "@@FIND",
            "let a = 1;",
            "@@REPLACE",
            "let a = 2;",
            "@@END",
        ]
        .join("\n");

        let err = parse_patch(&bad, true).unwrap_err();
        let report = build_parse_error_report(&bad, &err);
        assert!(report.contains("@@WITH"), "Report:\n{report}");
        assert!(report.contains(">>"), "Report:\n{report}");
        assert!(report.contains("@@REPLACE"), "Report:\n{report}");
    }
}