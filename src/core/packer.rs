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

        if is_ignored(&name, &cfg.pack_ignore_patterns) {
            continue;
        }

        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        if file_type.is_dir() {
            // Skip Rust internal build folders even when targeting inside target/debug
            if matches!(name.as_str(), "deps" | "incremental" | ".fingerprint") {
                continue;
            }
            walk_dir(root, &path, cfg, out);
        } else if file_type.is_file() {
            if has_known_binary_ext(&path) {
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

/// Formats selected files into a compact context block for AI chat (with optional line numbers)
pub fn pack_selected_files(
    root: &Path,
    files: &[ProjectFileItem],
    include_line_numbers: bool,
) -> (String, usize) {
    let mut out = String::new();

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

fn is_ignored(name: &str, patterns: &[String]) -> bool {
    for pat in patterns {
        let p = pat.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(ext) = p.strip_prefix("*.") {
            if name.len() > ext.len()
                && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
                && name.as_bytes()[name.len() - ext.len() - 1] == b'.'
            {
                return true;
            }
        } else if name.eq_ignore_ascii_case(p) {
            return true;
        }
    }
    false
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