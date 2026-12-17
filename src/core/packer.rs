use crate::config::AppConfig;
use crate::core::model::PackRequestItem;
use std::fs;
use std::path::Path;

const MAX_SCANNED_FILES: usize = 5_000;

const KNOWN_BINARY_EXTS: &[&str] = &[
    "exe", "dll", "pdb", "lib", "a", "so", "dylib", "o", "obj", "rlib", "rmeta", "d",
    "png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "svgz", "psd",
    "mp3", "wav", "ogg", "flac", "mp4", "avi", "mkv", "mov", "webm",
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst",
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
    "ttf", "otf", "woff", "woff2", "eot",
    "pyc", "pyo", "class", "jar", "wasm", "bin", "dat", "db", "sqlite", "sqlite3",
];

#[derive(Debug, Clone)]
pub struct ProjectFileItem {
    pub rel_path: String,
    pub size_bytes: u64,
    pub est_tokens: usize,
    pub selected: bool,
}

/// Fast recursive scan of project text files (designed for background thread execution)
pub fn scan_project_files(root: &Path, cfg: &AppConfig) -> Vec<ProjectFileItem> {
    let mut items = Vec::new();
    walk_dir(root, root, cfg, &mut items);
    items.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    items
}

fn walk_dir(root: &Path, dir: &Path, cfg: &AppConfig, out: &mut Vec<ProjectFileItem>) {
    if out.len() >= MAX_SCANNED_FILES {
        return;
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let max_bytes = (cfg.pack_max_file_size_kb as u64) * 1024;

    for entry in entries.flatten() {
        if out.len() >= MAX_SCANNED_FILES {
            break;
        }

        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        if file_type.is_dir() {
            if is_ignored_folder(&name, cfg)
                || matches!(name.as_str(), "deps" | "incremental" | ".fingerprint")
            {
                continue;
            }
            walk_dir(root, &path, cfg, out);
        } else if file_type.is_file() {
            if is_ignored_file(&name, cfg) || has_known_binary_ext(&path) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let size = meta.len();
            if size > max_bytes || is_likely_binary(&path) {
                continue;
            }
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                out.push(ProjectFileItem {
                    rel_path: rel_str,
                    size_bytes: size,
                    est_tokens: (size as usize) / 4,
                    selected: false,
                });
            }
        }
    }
}

/// Advanced Context Pack filter supporting:
/// - substrings (`player`)
/// - wildcards (`*.gd`, `src/*.rs`, `*_test.gd`)
/// - anchors (`^src/`, `.gd$`)
/// - exclusions (`!*.uid`, `!.gd.uid`)
/// - OR groups via comma (`*.gd, *.tscn`) and AND terms via spaces
pub fn matches_pack_filter(rel_path: &str, raw_filter: &str) -> bool {
    let trimmed = raw_filter.trim();
    if trimmed.is_empty() {
        return true;
    }

    // Normalize separators (';', '|', newlines) into commas so multi-file lists paste cleanly
    let normalized: String = trimmed
        .chars()
        .map(|c| match c {
            ';' | '|' | '\n' | '\r' => ',',
            other => other,
        })
        .collect();

    let path_lc = rel_path.to_lowercase();
    let mut excludes: Vec<String> = Vec::new();
    let mut positive_clauses: Vec<Vec<String>> = Vec::new();

    for raw_clause in normalized.split(',') {
        let mut clause_pos = Vec::new();
        for tok in raw_clause.split_whitespace() {
            if let Some(neg) = tok.strip_prefix('!') {
                if !neg.is_empty() {
                    excludes.push(neg.to_lowercase());
                }
            } else if !tok.is_empty() {
                clause_pos.push(tok.to_lowercase());
            }
        }
        if !clause_pos.is_empty() {
            positive_clauses.push(clause_pos);
        }
    }

    if excludes.iter().any(|ex| match_single_term(&path_lc, ex)) {
        return false;
    }

    if positive_clauses.is_empty() {
        return true;
    }

    positive_clauses.iter().any(|terms| {
        terms
            .iter()
            .all(|term| match_single_term(&path_lc, term))
    })
}

fn match_single_term(path_lc: &str, term: &str) -> bool {
    if let Some(inner) = term.strip_prefix('^') {
        if let Some(exact) = inner.strip_suffix('$') {
            return path_lc == exact;
        }
        return path_lc.starts_with(inner);
    }
    if let Some(suffix) = term.strip_suffix('$') {
        return path_lc.ends_with(suffix);
    }
    if term.contains('*') || term.contains('?') {
        return glob_match(term, path_lc);
    }
    path_lc.contains(term)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Builds a compact ASCII/UTF-8 directory tree of the project (respecting ignore patterns)
pub fn build_project_tree(root: &Path, cfg: &AppConfig) -> String {
    let root_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("project");

    let mut out = String::from("=== PROJECT STRUCTURE ===\n");
    out.push_str(root_name);
    out.push_str("/\n");

    let mut count = 0usize;
    append_tree_dir(root, "", cfg, &mut out, &mut count);
    if count >= MAX_SCANNED_FILES {
        out.push_str("... (tree truncated at 5000 entries)\n");
    }
    out
}

fn append_tree_dir(
    dir: &Path,
    prefix: &str,
    cfg: &AppConfig,
    out: &mut String,
    count: &mut usize,
) {
    if *count >= MAX_SCANNED_FILES {
        return;
    }

    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };

    let mut entries: Vec<(String, std::path::PathBuf, bool)> = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir();
        if is_dir {
            if is_ignored_folder(&name, cfg)
                || matches!(name.as_str(), "deps" | "incremental" | ".fingerprint")
            {
                continue;
            }
            entries.push((name, entry.path(), true));
        } else if ft.is_file() {
            if is_ignored_file(&name, cfg) {
                continue;
            }
            entries.push((name, entry.path(), false));
        }
    }

    // Directories first, then files, each sorted alphabetically (case-insensitive)
    entries.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });

    let total = entries.len();
    for (idx, (name, path, is_dir)) in entries.into_iter().enumerate() {
        if *count >= MAX_SCANNED_FILES {
            break;
        }
        *count += 1;

        let is_last = idx + 1 == total;
        let branch = if is_last { "└── " } else { "├── " };
        out.push_str(prefix);
        out.push_str(branch);
        out.push_str(&name);
        if is_dir {
            out.push_str("/\n");
            let child_prefix = if is_last {
                format!("{prefix}    ")
            } else {
                format!("{prefix}│   ")
            };
            append_tree_dir(&path, &child_prefix, cfg, out, count);
        } else {
            out.push('\n');
        }
    }
}

/// Extracts structural declarations & signatures with 1-based line numbers across all major languages
pub fn extract_file_outline(content: &str, rel_path: &str) -> String {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let mut out = String::new();
    let mut hits = 0usize;

    let is_markdown = matches!(ext.as_str(), "md" | "mdx" | "markdown");
    let is_hash_comment_lang = matches!(
        ext.as_str(),
        "py" | "gd" | "rb" | "sh" | "bash" | "zsh" | "yml" | "yaml" | "toml" | "ini" | "conf"
    );
    let is_c_like = matches!(
        ext.as_str(),
        "c" | "h" | "cpp" | "hpp" | "cc" | "hh" | "cxx" | "hxx" | "ino"
    );
    let is_header = matches!(ext.as_str(), "h" | "hpp" | "hh" | "hxx");
    let is_js_ts = matches!(
        ext.as_str(),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "vue" | "svelte"
    );
    let is_sql = ext == "sql";
    let is_css = matches!(ext.as_str(), "css" | "scss" | "sass" | "less");
    let is_html = matches!(ext.as_str(), "html" | "htm" | "xml" | "svg");
    let is_json = ext == "json";
    let is_yaml = matches!(ext.as_str(), "yml" | "yaml");

    for (idx, line) in lines.iter().enumerate() {
        let indent = line.len() - line.trim_start().len();
        let t = line.trim();
        if t.is_empty() || t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            continue;
        }
        if is_hash_comment_lang && t.starts_with('#') {
            continue;
        }
        if is_sql && t.starts_with("--") {
            continue;
        }

        let is_decl = if is_markdown {
            t.starts_with("# ")
                || t.starts_with("## ")
                || t.starts_with("### ")
                || t.starts_with("#### ")
        } else if is_sql {
            let up = t.to_uppercase();
            up.starts_with("CREATE TABLE")
                || up.starts_with("CREATE OR REPLACE")
                || up.starts_with("CREATE VIEW")
                || up.starts_with("CREATE INDEX")
                || up.starts_with("CREATE UNIQUE INDEX")
                || up.starts_with("CREATE FUNCTION")
                || up.starts_with("CREATE PROCEDURE")
                || up.starts_with("CREATE TRIGGER")
                || up.starts_with("ALTER TABLE")
        } else if is_css {
            t.starts_with("@media")
                || t.starts_with("@keyframes")
                || t.starts_with("@mixin")
                || t.starts_with("@layer")
                || (indent <= 4
                    && t.ends_with('{')
                    && !t.starts_with("from")
                    && !t.starts_with("to"))
        } else if is_html {
            let low = t.to_lowercase();
            low.starts_with("<!doctype")
                || low.starts_with("<html")
                || low.starts_with("<head")
                || low.starts_with("<body")
                || low.starts_with("<main")
                || low.starts_with("<section")
                || low.starts_with("<header")
                || low.starts_with("<footer")
                || low.starts_with("<nav")
                || low.starts_with("<form")
                || low.starts_with("<template")
                || low.starts_with("<script")
                || low.starts_with("<style")
                || (low.starts_with('<') && low.contains(" id="))
        } else if is_json {
            indent <= 2 && t.starts_with('"') && t.contains("\":")
        } else if is_yaml {
            indent == 0 && !t.starts_with('-') && t.contains(':')
        } else {
            let common_decl = t.starts_with("pub fn ")
                || t.starts_with("pub(crate) fn ")
                || t.starts_with("pub(super) fn ")
                || t.starts_with("pub async fn ")
                || t.starts_with("async fn ")
                || t.starts_with("fn ")
                || t.starts_with("pub struct ")
                || t.starts_with("struct ")
                || t.starts_with("pub enum ")
                || t.starts_with("enum ")
                || t.starts_with("pub trait ")
                || t.starts_with("trait ")
                || t.starts_with("impl ")
                || t.starts_with("impl<")
                || t.starts_with("pub mod ")
                || t.starts_with("mod ")
                || t.starts_with("pub type ")
                || t.starts_with("type ")
                || t.starts_with("pub const ")
                || t.starts_with("macro_rules!")
                || t.starts_with("export ")
                || t.starts_with("function ")
                || t.starts_with("async function ")
                || t.starts_with("class ")
                || t.starts_with("class_name ")
                || t.starts_with("interface ")
                || t.starts_with("def ")
                || t.starts_with("async def ")
                || t.starts_with("func ")
                || t.starts_with("static func ")
                || t.starts_with("signal ")
                || t.starts_with("@export")
                || t.starts_with("namespace ")
                || t.starts_with("package ")
                || t.starts_with("module ")
                || t.starts_with("record ")
                || t.starts_with("protocol ")
                || t.starts_with("extension ")
                || t.starts_with("fun ")
                || t.starts_with("public ")
                || t.starts_with("private ")
                || t.starts_with("protected ")
                || t.starts_with("internal ")
                || t.starts_with("abstract ")
                || (t.starts_with('[') && t.ends_with(']') && !t.starts_with("[[bin]]") && t.len() < 48);

            let js_extra = is_js_ts
                && (((t.starts_with("const ") || t.starts_with("let ") || t.starts_with("var "))
                    && (t.contains("=>") || t.contains("= function")))
                    || (indent <= 8 && looks_like_method_sig(t, false)));

            let c_extra = is_c_like
                && (t.starts_with("template<")
                    || t.starts_with("template <")
                    || t.starts_with("typedef ")
                    || t.starts_with("#define ")
                    || (indent <= 4 && looks_like_method_sig(t, is_header)));

            common_decl || js_extra || c_extra
        };

        if is_decl {
            out.push_str(&format!("{}| {}\n", idx + 1, line.trim_end()));
            hits += 1;
        }
    }

    if hits == 0 {
        for (idx, line) in lines.iter().take(25).enumerate() {
            out.push_str(&format!("{}| {}\n", idx + 1, line));
        }
        if total > 25 {
            out.push_str(&format!("... ({} more lines)\n", total - 25));
        }
    }

    out
}

/// Detects C/C++ function signatures or JS/TS class methods while filtering out if/for/while/calls
fn looks_like_method_sig(t: &str, allow_semicolon_proto: bool) -> bool {
    if is_control_flow_prefix(t) {
        return false;
    }
    let Some(open_paren) = t.find('(') else {
        return false;
    };
    if !t.contains(')') {
        return false;
    }
    let before_paren = &t[..open_paren];
    if before_paren.contains('=') || before_paren.contains('.') || before_paren.contains("->") {
        return false;
    }
    if t.ends_with(';') && !allow_semicolon_proto {
        return false;
    }
    t.ends_with('{')
        || t.ends_with(')')
        || t.ends_with("const")
        || t.ends_with("override")
        || (allow_semicolon_proto && t.ends_with(';'))
        || t.contains("): ")
}

fn is_control_flow_prefix(t: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "if ", "if(", "else ", "else{", "for ", "for(", "while ", "while(", "switch ",
        "switch(", "catch ", "catch(", "return ", "throw ", "delete ", "sizeof(", "using ",
        "new ",
    ];
    PREFIXES.iter().any(|p| t.starts_with(p))
}

/// Formats optional project structure tree + selected files (full or outline-only) for AI chat
pub fn pack_context(
    root: &Path,
    files: &[ProjectFileItem],
    include_tree: bool,
    include_line_numbers: bool,
    outline_only: bool,
    cfg: &AppConfig,
) -> (String, usize) {
    let mut out = String::new();

    if include_tree {
        out.push_str(&build_project_tree(root, cfg));
        out.push('\n');
    }

    for f in files.iter().filter(|f| f.selected) {
        let full = root.join(&f.rel_path);
        let Ok(content) = fs::read_to_string(&full) else {
            continue;
        };

        if outline_only {
            let line_cnt = content.lines().count();
            out.push_str(&format!(
                "=== OUTLINE: {} ({line_cnt} lines) ===\n",
                f.rel_path
            ));
            out.push_str(&extract_file_outline(&content, &f.rel_path));
            out.push('\n');
        } else {
            out.push_str(&format!("=== FILE: {} ===\n", f.rel_path));
            if include_line_numbers {
                for (idx, line) in content.lines().enumerate() {
                    out.push_str(&format!("{}| {}\n", idx + 1, line));
                }
            } else {
                out.push_str(&content);
                if !content.ends_with('\n') {
                    out.push('\n');
                }
            }
            out.push('\n');
        }
    }

    let est_tokens = out.len() / 4;
    (out, est_tokens)
}

/// Builds a targeted AI context payload from explicit `@@PACK` file/line-slice requests.
/// Returns `(formatted_text, unique_relative_paths, estimated_tokens)`.
pub fn pack_requested_context(
    root: &Path,
    items: &[PackRequestItem],
    include_tree: bool,
    include_line_numbers: bool,
    outline_only: bool,
    cfg: &AppConfig,
) -> Result<(String, Vec<String>, usize), String> {
    let mut out = String::new();
    if include_tree {
        out.push_str(&build_project_tree(root, cfg));
        out.push('\n');
    }

    let mut selected_paths = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for item in items {
        let norm_rel = item.path.replace('\\', "/");
        if seen.insert(norm_rel.to_lowercase()) {
            selected_paths.push(norm_rel.clone());
        }

        let full = root.join(&norm_rel);
        let content = fs::read_to_string(&full)
            .map_err(|e| format!("Cannot read requested file '{norm_rel}': {e}"))?;
        let lines: Vec<&str> = content.lines().collect();

        if let Some((start, end)) = item.line_range {
            if start == 0 || end < start || end > lines.len() {
                return Err(format!(
                    "Requested slice {start}-{end} is out of bounds for '{norm_rel}' ({} lines).",
                    lines.len()
                ));
            }
            out.push_str(&format!(
                "=== FILE: {norm_rel} (lines {start}-{end} of {}) ===\n",
                lines.len()
            ));
            for ln in start..=end {
                let text = lines[ln - 1];
                if include_line_numbers {
                    out.push_str(&format!("{ln}| {text}\n"));
                } else {
                    out.push_str(text);
                    out.push('\n');
                }
            }
            out.push('\n');
        } else if outline_only {
            out.push_str(&format!(
                "=== OUTLINE: {norm_rel} ({} lines) ===\n",
                lines.len()
            ));
            out.push_str(&extract_file_outline(&content, &norm_rel));
            out.push('\n');
        } else {
            out.push_str(&format!("=== FILE: {norm_rel} ===\n"));
            if include_line_numbers {
                for (idx, line) in lines.iter().enumerate() {
                    out.push_str(&format!("{}| {}\n", idx + 1, line));
                }
            } else {
                out.push_str(&content);
                if !content.ends_with('\n') {
                    out.push('\n');
                }
            }
            out.push('\n');
        }
    }

    let est_tokens = out.len() / 4;
    Ok((out, selected_paths, est_tokens))
}

fn has_known_binary_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    KNOWN_BINARY_EXTS
        .iter()
        .any(|&b| ext.eq_ignore_ascii_case(b))
}

fn is_ignored_folder(name: &str, cfg: &AppConfig) -> bool {
    let name_lc = name.to_lowercase();
    cfg.pack_ignore_folders
        .iter()
        .chain(cfg.pack_ignore_patterns.iter())
        .any(|pat| {
            let p = pat.trim().trim_end_matches('/').to_lowercase();
            if p.is_empty() || p.starts_with("*.") {
                return false;
            }
            if p.contains('*') || p.contains('?') {
                glob_match(&p, &name_lc)
            } else {
                name_lc == p
            }
        })
}

fn is_ignored_file(name: &str, cfg: &AppConfig) -> bool {
    let name_lc = name.to_lowercase();
    cfg.pack_ignore_file_patterns
        .iter()
        .chain(cfg.pack_ignore_patterns.iter())
        .any(|pat| {
            let p = pat.trim().to_lowercase();
            if p.is_empty() {
                return false;
            }
            if p.contains('*') || p.contains('?') {
                glob_match(&p, &name_lc)
            } else {
                name_lc == p
            }
        })
}

fn is_likely_binary(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = fs::File::open(path) else {
        return true;
    };
    let mut buf = [0u8; 2048];
    let Ok(n) = f.read(&mut buf) else {
        return true;
    };
    buf[..n].contains(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_project_tree_and_packs_context_with_line_numbers() {
        let dir = std::env::temp_dir().join(format!("aipatch_packer_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(dir.join("target/ignored.txt"), "skip").unwrap();

        let cfg = AppConfig::default();
        let mut items = scan_project_files(&dir, &cfg);
        assert_eq!(items.len(), 2);
        items[1].selected = true; // src/main.rs

        let (packed, tokens) = pack_context(&dir, &items, true, true, false, &cfg);
        assert!(tokens > 0);
        assert!(packed.contains("=== PROJECT STRUCTURE ==="));
        assert!(packed.contains("├── src/"));
        assert!(packed.contains("│   └── main.rs"));
        assert!(packed.contains("└── Cargo.toml"));
        assert!(!packed.contains("target/"));
        assert!(packed.contains("=== FILE: src/main.rs ==="));
        assert!(packed.contains("1| fn main() {}"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn advanced_pack_filter_separates_gd_from_gd_uid() {
        assert!(matches_pack_filter("scripts/player.gd", "*.gd"));
        assert!(!matches_pack_filter("scripts/player.gd.uid", "*.gd"));

        assert!(matches_pack_filter("scripts/player.gd", ".gd$"));
        assert!(!matches_pack_filter("scripts/player.gd.uid", ".gd$"));

        assert!(matches_pack_filter("scripts/player.gd", ".gd !.uid"));
        assert!(!matches_pack_filter("scripts/player.gd.uid", ".gd !.uid"));

        assert!(matches_pack_filter("scenes/main.tscn", "*.gd, *.tscn"));
        assert!(matches_pack_filter("scripts/player.gd", "*.gd, *.tscn"));
        assert!(!matches_pack_filter("scripts/player.gd.uid", "*.gd, *.tscn"));

        assert!(matches_pack_filter("scripts/enemy.gd", "^scripts/ *.gd !player"));
        assert!(!matches_pack_filter("scripts/player.gd", "^scripts/ *.gd !player"));
    }

    #[test]
    fn multi_file_filter_handles_attached_exclusions_and_semicolons() {
        assert!(matches_pack_filter("Cargo.toml", "!*.lock,Cargo.toml"));
        assert!(!matches_pack_filter("Cargo.lock", "!*.lock,Cargo.toml"));
        assert!(matches_pack_filter("src/main.rs", "main.rs; config.rs | applier.rs"));
        assert!(matches_pack_filter("src/core/applier.rs", "main.rs; config.rs | applier.rs"));
        assert!(!matches_pack_filter("src/ui/theme.rs", "main.rs; config.rs | applier.rs"));
    }

    #[test]
    fn outline_only_extracts_signatures_and_line_numbers_compactly() {
        let sample = [
            "pub struct Config {",
            "    pub port: u16,",
            "}",
            "impl Config {",
            "    pub fn new() -> Self {",
            "        let a = 1;",
            "        let b = 2;",
            "        let c = 3;",
            "        Self { port: 80 }",
            "    }",
            "}",
        ]
        .join("\n");

        let outline = extract_file_outline(&sample, "config.rs");
        assert!(outline.contains("1| pub struct Config {"));
        assert!(outline.contains("4| impl Config {"));
        assert!(outline.contains("5|     pub fn new() -> Self {"));
        assert!(!outline.contains("let a = 1;"));
    }

    #[test]
    fn outline_supports_cpp_js_python_sql_and_css() {
        let cpp = [
            "int main(int argc, char** argv) {",
            "    int x = compute(argc);",
            "    if (x > 0) {",
            "        return 0;",
            "    }",
            "}",
            "static void draw_ui(int w);",
        ]
        .join("\n");
        let cpp_out = extract_file_outline(&cpp, "src/main.hpp");
        assert!(cpp_out.contains("1| int main(int argc, char** argv) {"));
        assert!(cpp_out.contains("7| static void draw_ui(int w);"));
        assert!(!cpp_out.contains("int x = compute"));
        assert!(!cpp_out.contains("if (x > 0)"));

        let js = [
            "const fetchUser = async (id) => {",
            "    return await api(id);",
            "};",
            "class Panel {",
            "  render() {",
            "    return null;",
            "  }",
            "}",
        ]
        .join("\n");
        let js_out = extract_file_outline(&js, "ui/panel.ts");
        assert!(js_out.contains("1| const fetchUser = async (id) => {"));
        assert!(js_out.contains("4| class Panel {"));
        assert!(js_out.contains("5|   render() {"));
        assert!(!js_out.contains("return await api"));

        let py = "# just a comment\ndef run_task():\n    x = 1\n";
        let py_out = extract_file_outline(py, "task.py");
        assert!(!py_out.contains("just a comment"));
        assert!(py_out.contains("2| def run_task():"));

        let sql = "CREATE TABLE users (\n  id INT\n);\n";
        assert!(extract_file_outline(sql, "schema.sql").contains("1| CREATE TABLE users ("));

        let css = ".card {\n  padding: 8px;\n}\n@media (max-width: 600px) {\n}\n";
        let css_out = extract_file_outline(css, "style.css");
        assert!(css_out.contains("1| .card {"));
        assert!(css_out.contains("4| @media (max-width: 600px) {"));
        assert!(!css_out.contains("padding: 8px"));
    }
}