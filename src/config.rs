use crate::prompt::MAGIC_PROMPT;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum StorageLocation {
    /// Store config and backups in a hidden .aipatch folder next to the executable (fully portable)
    PortableNextToExe,
    /// Store config and backups in System AppData to keep the project folder spotless
    SystemAppData,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AccentPreset {
    Blue,
    Emerald,
    Purple,
    Orange,
    Rose,
    Crimson,
    Teal,
}

impl AccentPreset {
    pub const ALL: [AccentPreset; 7] = [
        AccentPreset::Blue,
        AccentPreset::Emerald,
        AccentPreset::Purple,
        AccentPreset::Orange,
        AccentPreset::Rose,
        AccentPreset::Crimson,
        AccentPreset::Teal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AccentPreset::Blue => "Fluent Blue",
            AccentPreset::Emerald => "Emerald Green",
            AccentPreset::Purple => "Royal Purple",
            AccentPreset::Orange => "Sunset Orange",
            AccentPreset::Rose => "Rose Pink",
            AccentPreset::Crimson => "Crimson Red",
            AccentPreset::Teal => "Cyan Teal",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    // --- Clipboard & Automation ---
    pub auto_watch_clipboard: bool,
    pub clipboard_poll_ms: u64,
    pub auto_apply_on_detect: bool,
    pub clear_clipboard_after_apply: bool,
    pub focus_window_on_detect: bool,

    // --- Patch Engine & Safety ---
    pub enable_backup_undo: bool,
    pub max_backup_history: usize,
    pub enable_fuzzy_matching: bool,
    pub block_lazy_placeholders: bool,
    pub preserve_line_endings: bool,
    pub allow_file_deletion: bool,
    pub allow_file_move: bool,
    pub protect_self_executable: bool,

    // --- Portable Mode, Updates & Storage ---
    pub default_to_exe_dir: bool,
    pub last_project_dir: Option<String>,
    pub storage_location: StorageLocation,
    pub check_updates_on_startup: bool,

    // --- Customizable Magic Prompt ---
    pub custom_prompt: Option<String>,
    pub last_seen_builtin_prompt_hash: Option<u64>,

    // --- Context Packer (Send to AI) ---
    pub pack_include_tree: bool,
    pub pack_include_line_numbers: bool,
    pub pack_max_file_size_kb: usize,
    pub pack_ignore_patterns: Vec<String>,

    // --- Appearance (Windows 11 Fluent Design 2) ---
    pub dark_mode: bool,
    pub accent_color: AccentPreset,
    pub always_on_top: bool,
    pub ui_scale: f32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_watch_clipboard: true,
            clipboard_poll_ms: 400,
            auto_apply_on_detect: false,
            clear_clipboard_after_apply: false,
            focus_window_on_detect: true,

            enable_backup_undo: true,
            max_backup_history: 20,
            enable_fuzzy_matching: true,
            block_lazy_placeholders: true,
            preserve_line_endings: true,
            allow_file_deletion: true,
            allow_file_move: true,
            protect_self_executable: true,

            default_to_exe_dir: true,
            last_project_dir: None,
            storage_location: StorageLocation::PortableNextToExe,
            check_updates_on_startup: true,

            custom_prompt: None,
            last_seen_builtin_prompt_hash: None,

            pack_include_tree: true,
            pack_include_line_numbers: true,
            pack_max_file_size_kb: 256,
            pack_ignore_patterns: vec![
                ".git".into(),
                ".aipatch".into(),
                "target".into(),
                "node_modules".into(),
                "dist".into(),
                "build".into(),
                ".venv".into(),
                "__pycache__".into(),
                "*.exe".into(),
                "*.dll".into(),
                "*.lock".into(),
            ],

            dark_mode: true,
            accent_color: AccentPreset::Blue,
            always_on_top: false,
            ui_scale: 1.0,
        }
    }
}

/// Stable 64-bit FNV-1a hash used to detect built-in prompt changes across app updates
pub fn prompt_hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.replace("\r\n", "\n").trim().as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

impl AppConfig {
    pub fn active_prompt(&self) -> &str {
        self.custom_prompt.as_deref().unwrap_or(MAGIC_PROMPT)
    }

    pub fn exe_dir() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.to_path_buf()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    pub fn data_dir(&self) -> PathBuf {
        match self.storage_location {
            StorageLocation::PortableNextToExe => Self::exe_dir().join(".aipatch"),
            StorageLocation::SystemAppData => {
                if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
                    PathBuf::from(local_app_data).join("aipatch")
                } else if let Ok(home) = std::env::var("HOME") {
                    PathBuf::from(home).join(".config").join("aipatch")
                } else {
                    Self::exe_dir().join(".aipatch")
                }
            }
        }
    }

    pub fn config_file_path(&self) -> PathBuf {
        self.data_dir().join("config.json")
    }

    pub fn load() -> Self {
        let portable_path = Self::exe_dir().join(".aipatch").join("config.json");
        if let Ok(content) = fs::read_to_string(&portable_path) {
            if let Ok(cfg) = serde_json::from_str(&content) {
                return cfg;
            }
        }

        let default_cfg = Self {
            storage_location: StorageLocation::SystemAppData,
            ..Self::default()
        };
        let appdata_path = default_cfg.config_file_path();
        if let Ok(content) = fs::read_to_string(&appdata_path) {
            if let Ok(cfg) = serde_json::from_str(&content) {
                return cfg;
            }
        }

        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = self.data_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create config dir: {e}"))?;
        let path = self.config_file_path();
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))?;

        // Remove stale portable config next to the executable when switching to AppData
        if self.storage_location == StorageLocation::SystemAppData {
            let stale_portable = Self::exe_dir().join(".aipatch").join("config.json");
            if stale_portable.exists() && stale_portable != path {
                let _ = fs::remove_file(stale_portable);
            }
        }
        Ok(())
    }

    pub fn is_internal_data_path(&self, path: &Path) -> bool {
        path.starts_with(self.data_dir())
    }
}