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
    pub recent_projects: Vec<String>,
    pub storage_location: StorageLocation,
    pub check_updates_on_startup: bool,
    pub per_project_settings: bool,
    pub history_current_project_only: bool,

    // --- Customizable Magic Prompt ---
    pub custom_prompt: Option<String>,
    pub last_seen_builtin_prompt_hash: Option<u64>,

    // --- Context Packer (Send to AI) ---
    pub pack_include_tree: bool,
    pub pack_include_line_numbers: bool,
    pub pack_outline_only: bool,
    pub pack_max_file_size_kb: usize,
    pub pack_ignore_folders: Vec<String>,
    pub pack_ignore_file_patterns: Vec<String>,
    /// Legacy combined ignore list kept for backward compatibility with older config.json files
    pub pack_ignore_patterns: Vec<String>,
    pub pack_last_filter: String,

    // --- Appearance & Notifications (Windows 11 Fluent Design 2) ---
    pub dark_mode: bool,
    pub accent_color: AccentPreset,
    pub always_on_top: bool,
    pub ui_scale: f32,
    pub toast_duration_secs: u64,
}

/// Settings snapshot saved automatically per project folder in `{data_dir}/projects/<hash>.json`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectProfile {
    pub auto_watch_clipboard: bool,
    pub clipboard_poll_ms: u64,
    pub auto_apply_on_detect: bool,
    pub clear_clipboard_after_apply: bool,
    pub focus_window_on_detect: bool,

    pub enable_backup_undo: bool,
    pub max_backup_history: usize,
    pub enable_fuzzy_matching: bool,
    pub block_lazy_placeholders: bool,
    pub preserve_line_endings: bool,
    pub allow_file_deletion: bool,
    pub allow_file_move: bool,
    pub protect_self_executable: bool,

    pub pack_include_tree: bool,
    pub pack_include_line_numbers: bool,
    pub pack_outline_only: bool,
    pub pack_max_file_size_kb: usize,
    pub pack_ignore_folders: Vec<String>,
    pub pack_ignore_file_patterns: Vec<String>,
    pub pack_last_filter: String,

    pub dark_mode: bool,
    pub accent_color: AccentPreset,
    pub always_on_top: bool,
    pub ui_scale: f32,
    pub toast_duration_secs: u64,
}

impl Default for ProjectProfile {
    fn default() -> Self {
        Self::from_config(&AppConfig::default())
    }
}

impl ProjectProfile {
    pub fn from_config(cfg: &AppConfig) -> Self {
        Self {
            auto_watch_clipboard: cfg.auto_watch_clipboard,
            clipboard_poll_ms: cfg.clipboard_poll_ms,
            auto_apply_on_detect: cfg.auto_apply_on_detect,
            clear_clipboard_after_apply: cfg.clear_clipboard_after_apply,
            focus_window_on_detect: cfg.focus_window_on_detect,
            enable_backup_undo: cfg.enable_backup_undo,
            max_backup_history: cfg.max_backup_history,
            enable_fuzzy_matching: cfg.enable_fuzzy_matching,
            block_lazy_placeholders: cfg.block_lazy_placeholders,
            preserve_line_endings: cfg.preserve_line_endings,
            allow_file_deletion: cfg.allow_file_deletion,
            allow_file_move: cfg.allow_file_move,
            protect_self_executable: cfg.protect_self_executable,
            pack_include_tree: cfg.pack_include_tree,
            pack_include_line_numbers: cfg.pack_include_line_numbers,
            pack_outline_only: cfg.pack_outline_only,
            pack_max_file_size_kb: cfg.pack_max_file_size_kb,
            pack_ignore_folders: cfg.pack_ignore_folders.clone(),
            pack_ignore_file_patterns: cfg.pack_ignore_file_patterns.clone(),
            pack_last_filter: cfg.pack_last_filter.clone(),
            dark_mode: cfg.dark_mode,
            accent_color: cfg.accent_color,
            always_on_top: cfg.always_on_top,
            ui_scale: cfg.ui_scale,
            toast_duration_secs: cfg.toast_duration_secs,
        }
    }

    pub fn apply_to(&self, cfg: &mut AppConfig) {
        cfg.auto_watch_clipboard = self.auto_watch_clipboard;
        cfg.clipboard_poll_ms = self.clipboard_poll_ms;
        cfg.auto_apply_on_detect = self.auto_apply_on_detect;
        cfg.clear_clipboard_after_apply = self.clear_clipboard_after_apply;
        cfg.focus_window_on_detect = self.focus_window_on_detect;
        cfg.enable_backup_undo = self.enable_backup_undo;
        cfg.max_backup_history = self.max_backup_history;
        cfg.enable_fuzzy_matching = self.enable_fuzzy_matching;
        cfg.block_lazy_placeholders = self.block_lazy_placeholders;
        cfg.preserve_line_endings = self.preserve_line_endings;
        cfg.allow_file_deletion = self.allow_file_deletion;
        cfg.allow_file_move = self.allow_file_move;
        cfg.protect_self_executable = self.protect_self_executable;
        cfg.pack_include_tree = self.pack_include_tree;
        cfg.pack_include_line_numbers = self.pack_include_line_numbers;
        cfg.pack_outline_only = self.pack_outline_only;
        cfg.pack_max_file_size_kb = self.pack_max_file_size_kb;
        cfg.pack_ignore_folders = self.pack_ignore_folders.clone();
        cfg.pack_ignore_file_patterns = self.pack_ignore_file_patterns.clone();
        cfg.pack_last_filter = self.pack_last_filter.clone();
        cfg.dark_mode = self.dark_mode;
        cfg.accent_color = self.accent_color;
        cfg.always_on_top = self.always_on_top;
        cfg.ui_scale = self.ui_scale;
        cfg.toast_duration_secs = self.toast_duration_secs;
    }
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
            recent_projects: Vec::new(),
            storage_location: StorageLocation::PortableNextToExe,
            check_updates_on_startup: true,
            per_project_settings: true,
            history_current_project_only: true,

            custom_prompt: None,
            last_seen_builtin_prompt_hash: None,

            pack_include_tree: true,
            pack_include_line_numbers: true,
            pack_outline_only: false,
            pack_max_file_size_kb: 256,
            pack_ignore_folders: vec![
                ".git".into(),
                ".aipatch".into(),
                "target".into(),
                "node_modules".into(),
                "dist".into(),
                "build".into(),
                ".venv".into(),
                "__pycache__".into(),
            ],
            pack_ignore_file_patterns: vec!["*.exe".into(), "*.dll".into(), "*.lock".into()],
            pack_ignore_patterns: Vec::new(),
            pack_last_filter: String::new(),

            dark_mode: true,
            accent_color: AccentPreset::Blue,
            always_on_top: false,
            ui_scale: 1.0,
            toast_duration_secs: 3,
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

    /// Adds/moves a project path to the top of Recent Projects (deduplicated, max 12 entries)
    pub fn record_recent_project(&mut self, project_root: &Path) {
        let key = normalize_project_key(project_root);
        let display = project_root.to_string_lossy().to_string();
        if display.trim().is_empty() {
            return;
        }
        self.recent_projects
            .retain(|p| normalize_project_key(Path::new(p)) != key);
        self.recent_projects.insert(0, display);
        self.recent_projects.truncate(12);
    }

    pub fn remove_recent_project(&mut self, path: &str) {
        let key = normalize_project_key(Path::new(path));
        self.recent_projects
            .retain(|p| normalize_project_key(Path::new(p)) != key);
    }

    pub fn project_profile_path(&self, project_root: &Path) -> PathBuf {
        let norm = normalize_project_key(project_root);
        let hash = prompt_hash(&norm);
        self.data_dir()
            .join("projects")
            .join(format!("{hash:016x}.json"))
    }

    /// Loads per-project overrides if saved, or falls back cleanly to global defaults
    pub fn load_project_profile(&mut self, project_root: &Path) -> bool {
        if !self.per_project_settings {
            return false;
        }
        let path = self.project_profile_path(project_root);
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(profile) = serde_json::from_str::<ProjectProfile>(&raw) {
                profile.apply_to(self);
                return true;
            }
        }
        // Reset per-project fields back to global config defaults when entering an unconfigured project
        let global = Self::load();
        ProjectProfile::from_config(&global).apply_to(self);
        false
    }

    /// Saves global config and (when enabled) the active project's dedicated profile
    pub fn save_for_project(&self, project_root: &Path) -> Result<(), String> {
        if self.per_project_settings {
            let prof_path = self.project_profile_path(project_root);
            if let Some(parent) = prof_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create projects profile dir: {e}"))?;
            }
            let profile = ProjectProfile::from_config(self);
            let json = serde_json::to_string_pretty(&profile)
                .map_err(|e| format!("Failed to serialize project profile: {e}"))?;
            fs::write(&prof_path, json)
                .map_err(|e| format!("Failed to write {}: {e}", prof_path.display()))?;
        }
        self.save()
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

pub fn normalize_project_key(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut s = canonical.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    while s.len() > 3 && s.ends_with('/') {
        s.pop();
    }
    s.to_lowercase()
}