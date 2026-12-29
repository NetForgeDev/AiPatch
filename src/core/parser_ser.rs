use crate::core::model::{
    CommandShell, EditTarget, FindPattern, FormatMode, PatchDocument, PatchOp, TrimMode,
};
use crate::core::parser::is_directive_content_keyword;
use crate::core::transforms::{CaseMode, SortMode};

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
        if is_directive_content_keyword(after_at) {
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
