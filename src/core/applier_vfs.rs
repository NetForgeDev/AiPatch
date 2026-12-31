use crate::config::AppConfig;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Validates that a relative path stays strictly inside the project sandbox and protects the executable.
pub fn resolve_safe_path(
    project_root: &Path,
    rel_path: &str,
    cfg: &AppConfig,
) -> Result<PathBuf, String> {
    let p = Path::new(rel_path);
    if p.is_absolute() {
        return Err(format!(
            "Security: absolute path '{rel_path}' is forbidden."
        ));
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

    if !path_stays_within_root(project_root, &abs) {
        return Err(format!(
            "Security: path '{rel_path}' escapes project root via symlink."
        ));
    }

    if let Ok(meta) = fs::symlink_metadata(&abs) {
        if meta.file_type().is_symlink() {
            if let Ok(link_target) = fs::read_link(&abs) {
                let resolved_link = if link_target.is_absolute() {
                    link_target
                } else {
                    abs.parent().unwrap_or(project_root).join(link_target)
                };
                if !path_stays_within_root(project_root, &resolved_link) {
                    return Err(format!(
                        "Security: symlink '{rel_path}' points outside project root."
                    ));
                }
            }
        }
    }

    if cfg.is_internal_data_path(&abs) {
        return Err("Security: cannot modify internal .aipatch data folder.".into());
    }

    if cfg.protect_self_executable {
        if let Ok(exe) = std::env::current_exe() {
            if same_path_loose(&abs, &exe) {
                return Err(
                    "Security: cannot modify or delete the running aipatch executable.".into(),
                );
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

fn path_stays_within_root(project_root: &Path, candidate: &Path) -> bool {
    if !project_root.exists() {
        return true;
    }
    let root_key = crate::config::normalize_project_key(project_root);
    let root_prefix = format!("{root_key}/");
    let mut check = candidate;
    while !check.exists() {
        match check.parent() {
            Some(parent) => check = parent,
            None => return false,
        }
    }
    let check_key = crate::config::normalize_project_key(check);
    check_key == root_key || check_key.starts_with(&root_prefix)
}

pub(crate) enum VfsFileState {
    Exists(String),
    Deleted,
    Missing,
}

/// Encapsulated in-memory dry-run overlay tracking stacked file, directory, and binary mutations.
pub(crate) struct VirtualFs {
    files: HashMap<PathBuf, Option<String>>,
    binary: HashSet<PathBuf>,
}

impl VirtualFs {
    pub(crate) fn new() -> Self {
        Self {
            files: HashMap::new(),
            binary: HashSet::new(),
        }
    }

    pub(crate) fn get_overlay(&self, abs_path: &Path) -> Option<Option<&str>> {
        self.files.get(abs_path).map(|v| v.as_deref())
    }

    fn is_descendant_of_deleted_dir(&self, abs_path: &Path, project_root: &Path) -> bool {
        for anc in abs_path.ancestors().skip(1) {
            if !anc.starts_with(project_root) || anc == project_root {
                break;
            }
            match self.files.get(anc) {
                Some(None) => return true,
                Some(Some(_)) => return false,
                None => {}
            }
        }
        false
    }

    fn has_virtual_children(&self, dir_abs: &Path) -> bool {
        self.files
            .iter()
            .any(|(k, v)| v.is_some() && k != dir_abs && k.starts_with(dir_abs))
    }

    pub(crate) fn read_text(
        &self,
        abs_path: &Path,
        project_root: &Path,
    ) -> Result<VfsFileState, String> {
        if let Some(entry) = self.files.get(abs_path) {
            return Ok(match entry {
                Some(txt) => VfsFileState::Exists(txt.clone()),
                None => VfsFileState::Deleted,
            });
        }
        if self.is_descendant_of_deleted_dir(abs_path, project_root) {
            return Ok(VfsFileState::Deleted);
        }
        if !abs_path.exists() {
            return Ok(VfsFileState::Missing);
        }
        fs::read_to_string(abs_path)
            .map(VfsFileState::Exists)
            .map_err(|e| format!("Cannot read file: {e}"))
    }

    pub(crate) fn write_text(&mut self, abs_path: PathBuf, content: String) {
        self.binary.remove(&abs_path);
        self.files.insert(abs_path, Some(content));
    }

    pub(crate) fn mark_binary(&mut self, abs_path: PathBuf) {
        self.files.remove(&abs_path);
        self.binary.insert(abs_path);
    }

    pub(crate) fn exists_any(
        &self,
        abs_path: &Path,
        project_root: &Path,
        require_file: bool,
    ) -> bool {
        if self.binary.contains(abs_path) {
            return true;
        }
        let has_v_children = self.has_virtual_children(abs_path);
        match self.files.get(abs_path) {
            Some(Some(_)) => true,
            Some(None) => !require_file && has_v_children,
            None => {
                (!require_file && has_v_children)
                    || (!self.is_descendant_of_deleted_dir(abs_path, project_root)
                        && if require_file {
                            abs_path.is_file()
                        } else {
                            abs_path.exists()
                        })
            }
        }
    }

    pub(crate) fn is_dir_or_virtual(&self, abs_path: &Path) -> bool {
        abs_path.is_dir() || self.has_virtual_children(abs_path)
    }

    pub(crate) fn delete_path(&mut self, abs_path: &Path, is_dir: bool) {
        if is_dir {
            let keys: Vec<PathBuf> = self
                .files
                .keys()
                .filter(|k| *k == abs_path || k.starts_with(abs_path))
                .cloned()
                .collect();
            for k in keys {
                self.files.insert(k, None);
            }
            self.files.insert(abs_path.to_path_buf(), None);
            self.binary
                .retain(|p| *p != abs_path && !p.starts_with(abs_path));
        } else {
            self.binary.remove(abs_path);
            self.files.insert(abs_path.to_path_buf(), None);
        }
    }

    pub(crate) fn lookup_source_kind(
        &self,
        from_abs: &Path,
        project_root: &Path,
        from_label: &str,
    ) -> Result<(bool, Option<String>), String> {
        if self.binary.contains(from_abs) {
            return Ok((false, None));
        }
        let has_v_children = self.has_virtual_children(from_abs);
        match self.files.get(from_abs) {
            Some(Some(txt)) => Ok((false, Some(txt.clone()))),
            Some(None) if has_v_children => Ok((true, None)),
            Some(None) => Err(format!(
                "Source '{from_label}' was moved or deleted by an earlier operation."
            )),
            None => {
                if self.is_descendant_of_deleted_dir(from_abs, project_root) {
                    return Err(format!(
                        "Source '{from_label}' was moved or deleted by an earlier operation."
                    ));
                }
                if !from_abs.exists() && !has_v_children {
                    return Err(format!("Source '{from_label}' does not exist."));
                }
                if from_abs.is_dir() || has_v_children {
                    Ok((true, None))
                } else {
                    Ok((false, fs::read_to_string(from_abs).ok()))
                }
            }
        }
    }

    pub(crate) fn move_path(
        &mut self,
        from_abs: &Path,
        to_abs: &Path,
        is_dir: bool,
        cached_content: Option<String>,
    ) {
        if is_dir {
            self.remap_dir(from_abs, to_abs);
            let moved_bins: Vec<PathBuf> = self
                .binary
                .iter()
                .filter(|p| *p != from_abs && p.starts_with(from_abs))
                .cloned()
                .collect();
            for old_b in moved_bins {
                self.binary.remove(&old_b);
                if let Ok(rel) = old_b.strip_prefix(from_abs) {
                    self.binary.insert(to_abs.join(rel));
                }
            }
        } else {
            self.binary.remove(from_abs);
            self.files.insert(from_abs.to_path_buf(), None);
            if let Some(txt) = cached_content {
                self.write_text(to_abs.to_path_buf(), txt);
            } else {
                self.mark_binary(to_abs.to_path_buf());
            }
        }
    }

    fn remap_dir(&mut self, from_abs: &Path, to_abs: &Path) {
        const MAX_VFS_DIR_FILES: usize = 2_000;
        let mut disk_files = Vec::new();
        if from_abs.is_dir() && self.files.get(from_abs) != Some(&None) {
            collect_disk_text_files(from_abs, &mut disk_files, MAX_VFS_DIR_FILES);
        }

        let existing_keys: Vec<PathBuf> = self
            .files
            .keys()
            .filter(|k| *k != from_abs && k.starts_with(from_abs))
            .cloned()
            .collect();
        let mut handled_sources = HashSet::with_capacity(existing_keys.len());
        for old_key in existing_keys {
            handled_sources.insert(old_key.clone());
            if let Some(val) = self.files.insert(old_key.clone(), None) {
                if let Ok(rel) = old_key.strip_prefix(from_abs) {
                    self.files.insert(to_abs.join(rel), val);
                }
            }
        }

        for (old_file, txt) in disk_files {
            if handled_sources.contains(&old_file) {
                continue;
            }
            if let Ok(rel) = old_file.strip_prefix(from_abs) {
                let new_file = to_abs.join(rel);
                self.files.insert(old_file, None);
                self.files.insert(new_file, Some(txt));
            }
        }
        self.files.insert(from_abs.to_path_buf(), None);
    }

    pub(crate) fn copy_dir(&mut self, from_abs: &Path, to_abs: &Path) {
        const MAX_VFS_DIR_FILES: usize = 2_000;
        if from_abs.is_dir() && self.files.get(from_abs) != Some(&None) {
            let mut disk_files = Vec::new();
            collect_disk_text_files(from_abs, &mut disk_files, MAX_VFS_DIR_FILES);
            for (src_file, txt) in disk_files {
                if self.files.get(&src_file) == Some(&None) {
                    continue;
                }
                if let Ok(rel) = src_file.strip_prefix(from_abs) {
                    self.files.entry(to_abs.join(rel)).or_insert(Some(txt));
                }
            }
        }

        let existing_entries: Vec<(PathBuf, Option<String>)> = self
            .files
            .iter()
            .filter(|(k, _)| *k != from_abs && k.starts_with(from_abs))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (src_key, val) in existing_entries {
            if let Ok(rel) = src_key.strip_prefix(from_abs) {
                self.files.insert(to_abs.join(rel), val);
            }
        }
    }
}

fn collect_disk_text_files(dir: &Path, out: &mut Vec<(PathBuf, String)>, limit: usize) {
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
