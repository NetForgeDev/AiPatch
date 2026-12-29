pub mod applier;
pub mod applier_fix;
pub mod applier_match;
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
