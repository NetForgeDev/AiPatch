pub mod applier;
pub mod applier_fix;
pub mod applier_match;
pub mod applier_vfs;
pub mod archive;
pub mod backup;
pub mod diff;
pub mod downloader;
pub mod git;
pub mod model;
pub mod net;
pub mod packer;
pub mod parser;
pub mod parser_ser;
pub mod runner;
pub mod sha256;
pub mod transforms;

/// Lightweight error-context extension trait to keep file/network I/O concise.
pub(crate) trait ResultCtx<T> {
    fn ctx(self, msg: &str) -> Result<T, String>;
}

impl<T, E: std::fmt::Display> ResultCtx<T> for Result<T, E> {
    fn ctx(self, msg: &str) -> Result<T, String> {
        self.map_err(|e| format!("{msg}: {e}"))
    }
}

/// Atomically writes `contents` to `path` via a sibling temp file so crashes never leave truncated files.
pub(crate) fn write_file_atomic(
    path: &std::path::Path,
    contents: impl AsRef<[u8]>,
) -> Result<(), String> {
    use std::io::Write;

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create folder '{}': {e}", parent.display()))?;
    }

    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_path = path.with_file_name(format!(
        ".{file_name}.aipatch_tmp_{}_{nanos}",
        std::process::id()
    ));

    let write_res = (|| -> Result<(), String> {
        let mut f = std::fs::File::create(&temp_path)
            .map_err(|e| format!("Failed to create temp file '{}': {e}", temp_path.display()))?;
        f.write_all(contents.as_ref())
            .map_err(|e| format!("Failed to write temp file '{}': {e}", temp_path.display()))?;
        f.flush()
            .map_err(|e| format!("Failed to flush temp file '{}': {e}", temp_path.display()))?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&temp_path);
        return Err(e);
    }

    if std::fs::rename(&temp_path, path).is_ok() {
        return Ok(());
    }

    // Fallback for transient Windows locks / cross-volume renames.
    if let Err(e) = std::fs::copy(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(format!("Failed to write '{}': {e}", path.display()));
    }
    let _ = std::fs::remove_file(&temp_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_file_atomic_creates_overwrites_and_cleans_temp() {
        let dir = std::env::temp_dir().join(format!("aipatch_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = dir.join("sub/data.json");

        write_file_atomic(&target, b"first").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "first");

        write_file_atomic(&target, b"second_value").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "second_value");

        let leftover = std::fs::read_dir(dir.join("sub"))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".aipatch_tmp_"));
        assert!(!leftover);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
