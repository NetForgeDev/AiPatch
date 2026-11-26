use crate::core::model::{EditBlock, EditTarget, FindPattern, ParseError, PatchDocument, PatchOp};

/// Fast clipboard check to detect valid @@ patches without false positives on normal text
pub fn is_likely_patch(input: &str) -> bool {
    let has_marker = input.lines().any(|line| {
        let t = line.trim_end();
        t.starts_with("@@NEW ")
            || t.starts_with("@@EDIT ")
            || t.starts_with("@@DEL ")
            || t.starts_with("@@MOV ")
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
        let line = lines[i].trim_end();

        if let Some(rest) = line.strip_prefix("@@NEW ") {
            let path = clean_path(rest, line_no)?;
            i += 1;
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

            while i < lines.len() {
                let cur_line_no = i + 1;
                let cur = lines[i].trim();

                if cur == "@@END" {
                    closed = true;
                    i += 1;
                    break;
                } else if cur == "@@FIND" {
                    i += 1;
                    let mut find_lines = Vec::new();
                    let mut found_with = false;

                    while i < lines.len() {
                        let t = lines[i].trim();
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

                    if hit_end {
                        closed = true;
                        break;
                    }
                } else if let Some(range_str) = cur.strip_prefix("@@LINE ") {
                    let (start, end) = parse_line_range(range_str, cur_line_no)?;
                    i += 1;

                    // Skip optional blank lines before @@WITH
                    while i < lines.len() && lines[i].trim().is_empty() {
                        i += 1;
                    }

                    if i >= lines.len() || lines[i].trim() != "@@WITH" {
                        return Err(ParseError {
                            line: cur_line_no,
                            message: format!("Expected @@WITH right after @@LINE in '{path}'."),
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

                    if hit_end {
                        closed = true;
                        break;
                    }
                } else if cur.is_empty() {
                    i += 1;
                } else {
                    return Err(ParseError {
                        line: cur_line_no,
                        message: format!(
                            "Unexpected line inside @@EDIT '{path}': expected @@FIND, @@LINE, or @@END."
                        ),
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
        } else {
            // Gracefully ignore prose or commentary outside patch directives
            i += 1;
        }
    }

    Ok(PatchDocument {
        operations,
        warnings,
    })
}

fn collect_with_lines(lines: &[&str], i: &mut usize) -> (String, bool) {
    let mut with_lines: Vec<String> = Vec::new();
    while *i < lines.len() {
        let t = lines[*i].trim();
        if t == "@@END" {
            *i += 1;
            return (with_lines.join("\n"), true);
        }
        if t == "@@FIND" || t.starts_with("@@LINE ") {
            return (with_lines.join("\n"), false);
        }
        with_lines.push(unescape_directive_line(lines[*i]));
        *i += 1;
    }
    (with_lines.join("\n"), false)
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
            || after_slash == "..."
            || after_slash.starts_with("NEW ")
            || after_slash.starts_with("EDIT ")
            || after_slash.starts_with("LINE ")
            || after_slash.starts_with("DEL ")
            || after_slash.starts_with("MOV ");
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

/// Strips outer Markdown code fences (``` or ````) wrapping the patch block
fn strip_outer_markdown_fence(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();

    // Locate the first opening fence (``` or ````) preceding patch directives
    let mut start_fence: Option<(usize, usize)> = None;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let backticks = trimmed.bytes().take_while(|&b| b == b'`').count();
        if backticks >= 3 {
            start_fence = Some((idx, backticks));
            break;
        }
        // If a directive appears before any fence, treat input as unfenced
        if trimmed.starts_with("@@NEW ")
            || trimmed.starts_with("@@EDIT ")
            || trimmed.starts_with("@@DEL ")
            || trimmed.starts_with("@@MOV ")
        {
            return input.to_string();
        }
    }

    if let Some((start_idx, fence_len)) = start_fence {
        let closing_marker = "`".repeat(fence_len);
        // Locate the matching closing fence of equal length
        for end_idx in (start_idx + 1..lines.len()).rev() {
            if lines[end_idx].trim() == closing_marker {
                return lines[start_idx + 1..end_idx].join("\n");
            }
        }
        // If the closing fence was omitted, return everything after the opening fence
        return lines[start_idx + 1..].join("\n");
    }

    input.to_string()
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
}