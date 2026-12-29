use regex::RegexBuilder;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Asc,
    Desc,
    AscIgnoreCase,
    DescIgnoreCase,
    Numeric,
    LengthAsc,
    Reverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMode {
    Upper,
    Lower,
    Title,
    Snake,
    Camel,
    Pascal,
}

/// Splits text into lines while remembering whether a trailing newline existed
fn split_preserving_nl(text: &str) -> (Vec<&str>, bool) {
    let had_nl = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        (Vec::new(), had_nl)
    } else {
        (body.split('\n').collect(), had_nl)
    }
}

fn join_preserving_nl(lines: &[String], had_nl: bool) -> String {
    let mut out = lines.join("\n");
    if had_nl && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Removes duplicate lines while preserving first-seen order
pub fn dedup_lines(text: &str, case_insensitive: bool) -> String {
    let (lines, had_nl) = split_preserving_nl(text);
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(lines.len());

    for l in lines {
        let key = if case_insensitive {
            l.to_lowercase()
        } else {
            l.to_string()
        };
        if seen.insert(key) {
            out.push(l.to_string());
        }
    }
    join_preserving_nl(&out, had_nl)
}

/// Removes empty and whitespace-only lines
pub fn remove_empty_lines(text: &str) -> String {
    let (lines, had_nl) = split_preserving_nl(text);
    let out: Vec<String> = lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .map(String::from)
        .collect();
    join_preserving_nl(&out, had_nl)
}

/// Sorts lines according to the chosen mode
pub fn sort_lines(text: &str, mode: SortMode) -> String {
    let (lines, had_nl) = split_preserving_nl(text);
    let mut out: Vec<String> = lines.into_iter().map(String::from).collect();

    match mode {
        SortMode::Asc => out.sort(),
        SortMode::Desc => out.sort_by(|a, b| b.cmp(a)),
        SortMode::AscIgnoreCase => out.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        }),
        SortMode::DescIgnoreCase => out.sort_by(|a, b| {
            b.to_lowercase()
                .cmp(&a.to_lowercase())
                .then_with(|| b.cmp(a))
        }),
        SortMode::Numeric => out.sort_by(|a, b| {
            let na = extract_leading_number(a);
            let nb = extract_leading_number(b);
            na.partial_cmp(&nb)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.cmp(b))
        }),
        SortMode::LengthAsc => out.sort_by(|a, b| {
            a.chars()
                .count()
                .cmp(&b.chars().count())
                .then_with(|| a.cmp(b))
        }),
        SortMode::Reverse => out.reverse(),
    }

    join_preserving_nl(&out, had_nl)
}

fn extract_leading_number(s: &str) -> f64 {
    let t = s.trim_start();
    let num_str: String = t
        .chars()
        .enumerate()
        .take_while(|(i, c)| {
            c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+'))
        })
        .map(|(_, c)| c)
        .collect();
    num_str.parse::<f64>().unwrap_or(f64::INFINITY)
}

/// Trims whitespace and optionally collapses consecutive blank lines (max 1 blank line in a row)
pub fn trim_lines(
    text: &str,
    trim_leading: bool,
    trim_trailing: bool,
    collapse_blank_lines: bool,
) -> String {
    let (lines, had_nl) = split_preserving_nl(text);
    let mut out = Vec::with_capacity(lines.len());
    let mut prev_blank = false;

    for raw in lines {
        let mut s = raw;
        if trim_leading {
            s = s.trim_start();
        }
        if trim_trailing {
            s = s.trim_end();
        }
        let is_blank = s.trim().is_empty();
        if collapse_blank_lines && is_blank && prev_blank {
            continue;
        }
        prev_blank = is_blank;
        out.push(s.to_string());
    }

    join_preserving_nl(&out, had_nl)
}

/// Adds a prefix and/or suffix to every line
pub fn add_prefix_suffix(text: &str, prefix: &str, suffix: &str, skip_empty: bool) -> String {
    let (lines, had_nl) = split_preserving_nl(text);
    let out: Vec<String> = lines
        .into_iter()
        .map(|l| {
            if skip_empty && l.trim().is_empty() {
                l.to_string()
            } else {
                format!("{prefix}{l}{suffix}")
            }
        })
        .collect();
    join_preserving_nl(&out, had_nl)
}

/// Converts line endings cleanly between LF and CRLF
pub fn convert_line_endings(text: &str, to_crlf: bool) -> String {
    let lf = text.replace("\r\n", "\n");
    if to_crlf {
        lf.replace('\n', "\r\n")
    } else {
        lf
    }
}

/// Pretty-prints or minifies JSON while validating syntax
pub fn format_json(text: &str, pretty: bool) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("Invalid JSON: {e}"))?;
    if pretty {
        serde_json::to_string_pretty(&value).map_err(|e| format!("JSON format error: {e}"))
    } else {
        serde_json::to_string(&value).map_err(|e| format!("JSON minify error: {e}"))
    }
}

/// Converts identifier/line casing across common developer formats
pub fn convert_case(text: &str, mode: CaseMode) -> String {
    match mode {
        CaseMode::Upper => text.to_uppercase(),
        CaseMode::Lower => text.to_lowercase(),
        CaseMode::Title => {
            let (lines, had_nl) = split_preserving_nl(text);
            let out: Vec<String> = lines
                .into_iter()
                .map(|l| {
                    l.split_whitespace()
                        .map(capitalize_word)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            join_preserving_nl(&out, had_nl)
        }
        CaseMode::Snake | CaseMode::Camel | CaseMode::Pascal => {
            let (lines, had_nl) = split_preserving_nl(text);
            let out: Vec<String> = lines
                .into_iter()
                .map(|l| {
                    let words = split_identifier_words(l);
                    if words.is_empty() {
                        return l.to_string();
                    }
                    match mode {
                        CaseMode::Snake => words
                            .iter()
                            .map(|w| w.to_lowercase())
                            .collect::<Vec<_>>()
                            .join("_"),
                        CaseMode::Pascal => words.iter().map(|w| capitalize_word(w)).collect(),
                        CaseMode::Camel => {
                            let mut s = words[0].to_lowercase();
                            for w in &words[1..] {
                                s.push_str(&capitalize_word(w));
                            }
                            s
                        }
                        _ => l.to_string(),
                    }
                })
                .collect();
            join_preserving_nl(&out, had_nl)
        }
    }
}

fn capitalize_word(w: &str) -> String {
    let mut chars = w.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut s = first.to_uppercase().to_string();
    s.push_str(&chars.as_str().to_lowercase());
    s
}

fn split_identifier_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;

    for ch in s.chars() {
        if !ch.is_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
        } else if ch.is_uppercase() && prev_lower && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
            cur.push(ch);
            prev_lower = false;
        } else {
            prev_lower = ch.is_lowercase() || ch.is_ascii_digit();
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// Regex replacement returning `(updated_text, match_count)`. Supports `$1`, `$2` capture groups.
pub fn regex_replace(
    text: &str,
    pattern: &str,
    replacement: &str,
    replace_all: bool,
    case_insensitive: bool,
) -> Result<(String, usize), String> {
    let re = RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .multi_line(true)
        .build()
        .map_err(|e| format!("Invalid regex '{pattern}': {e}"))?;

    let count = re.find_iter(text).count();
    if count == 0 {
        return Ok((text.to_string(), 0));
    }

    let replaced = if replace_all {
        re.replace_all(text, replacement).into_owned()
    } else {
        re.replace(text, replacement).into_owned()
    };
    Ok((replaced, count))
}

/// Applies a line-transforming closure to either the full text or an inclusive 1-based line slice
pub fn apply_to_line_range<F>(
    content: &str,
    line_range: Option<(usize, usize)>,
    transform: F,
) -> Result<String, String>
where
    F: FnOnce(&str) -> String,
{
    let Some((start, end)) = line_range else {
        return Ok(transform(content));
    };

    let (lines, had_nl) = split_preserving_nl(content);
    if start == 0 || end < start || end > lines.len() {
        return Err(format!(
            "Line range {start}-{end} is out of bounds (file has {} lines).",
            lines.len()
        ));
    }

    let slice_text = lines[(start - 1)..end].join("\n");
    let transformed = transform(&slice_text);
    let mut new_lines: Vec<String> = lines[..(start - 1)]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    if !transformed.is_empty() {
        for l in transformed.split('\n') {
            new_lines.push(l.to_string());
        }
    }
    for l in &lines[end..] {
        new_lines.push((*l).to_string());
    }
    Ok(join_preserving_nl(&new_lines, had_nl))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_sort_trim_and_regex_work_cleanly() {
        assert_eq!(dedup_lines("b\na\nb\nc\na\n", false), "b\na\nc\n");
        assert_eq!(sort_lines("c\na\nb\n", SortMode::Asc), "a\nb\nc\n");
        assert_eq!(sort_lines("10\n2\n1\n", SortMode::Numeric), "1\n2\n10\n");
        assert_eq!(
            trim_lines("a  \n\n\n\nb   \n", false, true, true),
            "a\n\nb\n"
        );
        let (out, n) = regex_replace(
            "px(10) and px(25)",
            r"px\((\d+)\)",
            "scaled($1)",
            true,
            false,
        )
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(out, "scaled(10) and scaled(25)");
    }

    #[test]
    fn json_format_and_case_conversions_work() {
        let min = format_json("{ \"a\": 1, \"b\": [2, 3] }", false).unwrap();
        assert_eq!(min, "{\"a\":1,\"b\":[2,3]}");
        assert_eq!(
            convert_case("helloWorldTest", CaseMode::Snake),
            "hello_world_test"
        );
        assert_eq!(
            convert_case("hello_world_test", CaseMode::Camel),
            "helloWorldTest"
        );
        assert_eq!(
            convert_case("hello_world_test", CaseMode::Pascal),
            "HelloWorldTest"
        );
    }
}
