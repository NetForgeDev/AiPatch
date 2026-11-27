use crate::config::AppConfig;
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

    let path_lc = rel_path.to_lowercase();
    let mut excludes: Vec<String> = Vec::new();
    let mut positive_raw = String::new();

    for token in trimmed.split_whitespace() {
        if let Some(neg) = token.strip_prefix('!') {
            let neg_clean = neg.trim_matches(',').trim();
            if !neg_clean.is_empty() {
                excludes.push(neg_clean.to_lowercase());
            }
        } else {
            if !positive_raw.is_empty() {
                positive_raw.push(' ');
            }
            positive_raw.push_str(token);
        }
    }

    if excludes.iter().any(|ex| match_single_term(&path_lc, ex)) {
        return false;
    }

    let positive_trimmed = positive_raw.trim().trim_matches(',').trim();
    if positive_trimmed.is_empty() {
        return true;
    }

    positive_trimmed.split(',').any(|clause| {
        let terms: Vec<&str> = clause.split_whitespace().filter(|t| !t.is_empty()).collect();
        !terms.is_empty()
            && terms
                .iter()
                .all(|term| match_single_term(&path_lc, &term.to_lowercase()))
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

/// Formats optional project structure tree + selected files into a compact AI context block
pub fn pack_context(
    root: &Path,
    files: &[ProjectFileItem],
    include_tree: bool,
    include_line_numbers: bool,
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

    let est_tokens = out.len() / 4;
    (out, est_tokens)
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

        let (packed, tokens) = pack_context(&dir, &items, true, true, &cfg);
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
}