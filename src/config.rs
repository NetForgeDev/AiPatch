use crate::prompt::MAGIC_PROMPT;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackPreset {
    pub name: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum StorageLocation {
    /// Store config and backups in a hidden .aipatch folder next to the executable (fully portable)
    PortableNextToExe,
    /// Store config and backups in System AppData to keep the project folder spotless
    SystemAppData,
    /// Store config, profiles, and backups in a user-selected custom folder
    CustomFolder(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoragePointer {
    custom_dir: String,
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ThemePreset {
    #[default]
    FluentDark,
    Midnight,
    TokyoNight,
    Catppuccin,
    Nord,
    Oled,
    FluentLight,
    WarmPaper,
    NordSnow,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 9] = [
        ThemePreset::FluentDark,
        ThemePreset::Midnight,
        ThemePreset::TokyoNight,
        ThemePreset::Catppuccin,
        ThemePreset::Nord,
        ThemePreset::Oled,
        ThemePreset::FluentLight,
        ThemePreset::WarmPaper,
        ThemePreset::NordSnow,
    ];

    pub fn is_dark(self) -> bool {
        !matches!(
            self,
            ThemePreset::FluentLight | ThemePreset::WarmPaper | ThemePreset::NordSnow
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemePreset::FluentDark => "Fluent Dark",
            ThemePreset::Midnight => "Midnight",
            ThemePreset::TokyoNight => "Tokyo Night",
            ThemePreset::Catppuccin => "Catppuccin",
            ThemePreset::Nord => "Nord",
            ThemePreset::Oled => "OLED Black",
            ThemePreset::FluentLight => "Fluent Light",
            ThemePreset::WarmPaper => "Warm Paper",
            ThemePreset::NordSnow => "Nord Snow",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ProxyMode {
    #[default]
    Direct,
    System,
    Custom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ProxyScheme {
    #[default]
    Http,
    Https,
    Socks5,
    Socks5h,
    Socks4,
}

impl ProxyScheme {
    pub const ALL: [ProxyScheme; 5] = [
        ProxyScheme::Http,
        ProxyScheme::Https,
        ProxyScheme::Socks5,
        ProxyScheme::Socks5h,
        ProxyScheme::Socks4,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProxyScheme::Http => "HTTP",
            ProxyScheme::Https => "HTTPS",
            ProxyScheme::Socks5 => "SOCKS5",
            ProxyScheme::Socks5h => "SOCKS5h (Remote DNS)",
            ProxyScheme::Socks4 => "SOCKS4",
        }
    }

    pub fn scheme_str(self) -> &'static str {
        match self {
            ProxyScheme::Http => "http",
            ProxyScheme::Https => "https",
            ProxyScheme::Socks5 => "socks5",
            ProxyScheme::Socks5h => "socks5h",
            ProxyScheme::Socks4 => "socks4",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProxyConfig {
    pub mode: ProxyMode,
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub no_proxy: String,
    pub apply_to_shell: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            mode: ProxyMode::Direct,
            scheme: ProxyScheme::Http,
            host: "127.0.0.1".into(),
            port: 1080,
            username: String::new(),
            password: String::new(),
            no_proxy: "localhost,127.0.0.1".into(),
            apply_to_shell: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ShellKind {
    #[default]
    Auto,
    PowerShell,
    Cmd,
}

impl ShellKind {
    pub const ALL: [ShellKind; 3] = [ShellKind::Auto, ShellKind::PowerShell, ShellKind::Cmd];

    pub fn label(self) -> &'static str {
        match self {
            ShellKind::Auto => "Auto (PowerShell)",
            ShellKind::PowerShell => "PowerShell",
            ShellKind::Cmd => "Command Prompt (CMD)",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum PromptSplitMode {
    /// Let AI output everything in one reply when safe, splitting only if output risks truncation
    #[default]
    Auto,
    /// Instruct AI to output all changes in a single reply without splitting
    SingleReply,
    /// Split changes exceeding user-configured line/file thresholds
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    // --- Clipboard & Automation ---
    pub auto_watch_clipboard: bool,
    pub clipboard_poll_ms: u64,
    pub auto_apply_on_detect: bool,
    pub focus_only_on_error_when_auto_apply: bool,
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
    pub allow_network_downloads: bool,
    pub max_download_mb: u64,
    pub allow_shell_commands: bool,
    pub default_shell: ShellKind,
    pub command_timeout_secs: u64,

    pub auto_kill_on_timeout: bool,
    // --- Network & Global Proxy (shared across all projects) ---
    pub proxy: ProxyConfig,
    pub default_to_exe_dir: bool,
    pub last_project_dir: Option<String>,
    pub recent_projects: Vec<String>,
    pub storage_location: StorageLocation,
    pub check_updates_on_startup: bool,
    pub per_project_settings: bool,
    pub history_current_project_only: bool,

    // --- Customizable Magic Prompt ---
    pub initial_prompt_synced: bool,
    pub synced_default_prompt: Option<String>,
    pub custom_prompt: Option<String>,
    pub last_seen_builtin_prompt_hash: Option<u64>,
    pub prompt_split_mode: PromptSplitMode,
    pub prompt_split_max_lines: usize,
    pub prompt_split_max_files: usize,
    pub prompt_include_get: bool,
    pub prompt_include_run: bool,
    pub prompt_include_pack: bool,
    pub prompt_include_quality: bool,
    pub prompt_extra_note: String,
    pub pack_auto_copy_requests: bool,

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
    pub pack_presets: Vec<PackPreset>,
    pub terminal_favorites: Vec<String>,

    // --- Local Token Savings Stats (offline, never sent anywhere) ---
    pub total_tokens_saved: u64,
    pub total_patches_applied: u64,

    // --- Appearance & Notifications (Windows 11 Fluent Design 2) ---
    pub dark_mode: bool,
    pub theme_preset: ThemePreset,
    pub last_dark_theme: Option<ThemePreset>,
    pub last_light_theme: Option<ThemePreset>,
    pub accent_color: AccentPreset,
    pub always_on_top: bool,
    pub ui_scale: f32,
    pub toast_duration_secs: u64,
    pub flash_taskbar_on_events: bool,
}

/// Settings snapshot saved automatically per project folder in `{data_dir}/projects/<hash>.json`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectProfile {
    pub auto_watch_clipboard: bool,
    pub clipboard_poll_ms: u64,
    pub auto_apply_on_detect: bool,
    pub focus_only_on_error_when_auto_apply: bool,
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
    pub allow_network_downloads: bool,
    pub max_download_mb: u64,
    pub allow_shell_commands: bool,
    pub default_shell: ShellKind,
    pub command_timeout_secs: u64,
    pub auto_kill_on_timeout: bool,
    pub pack_include_line_numbers: bool,
    pub pack_outline_only: bool,
    pub pack_max_file_size_kb: usize,
    pub pack_ignore_folders: Vec<String>,
    pub pack_ignore_file_patterns: Vec<String>,
    pub pack_last_filter: String,
    pub pack_presets: Vec<PackPreset>,
    pub terminal_favorites: Vec<String>,

    pub dark_mode: bool,
    pub theme_preset: ThemePreset,
    pub last_dark_theme: Option<ThemePreset>,
    pub last_light_theme: Option<ThemePreset>,
    pub accent_color: AccentPreset,
    pub always_on_top: bool,
    pub ui_scale: f32,
    pub toast_duration_secs: u64,
    pub flash_taskbar_on_events: bool,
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
            focus_only_on_error_when_auto_apply: cfg.focus_only_on_error_when_auto_apply,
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
            allow_network_downloads: cfg.allow_network_downloads,
            max_download_mb: cfg.max_download_mb,
            allow_shell_commands: cfg.allow_shell_commands,
            default_shell: cfg.default_shell,
            command_timeout_secs: cfg.command_timeout_secs,
            auto_kill_on_timeout: cfg.auto_kill_on_timeout,
            pack_include_tree: cfg.pack_include_tree,
            pack_include_line_numbers: cfg.pack_include_line_numbers,
            pack_outline_only: cfg.pack_outline_only,
            pack_max_file_size_kb: cfg.pack_max_file_size_kb,
            pack_ignore_folders: cfg.pack_ignore_folders.clone(),
            pack_ignore_file_patterns: cfg.pack_ignore_file_patterns.clone(),
            pack_last_filter: cfg.pack_last_filter.clone(),
            pack_presets: cfg.pack_presets.clone(),
            terminal_favorites: cfg.terminal_favorites.clone(),
            dark_mode: cfg.dark_mode,
            theme_preset: cfg.theme_preset,
            last_dark_theme: cfg.last_dark_theme,
            last_light_theme: cfg.last_light_theme,
            accent_color: cfg.accent_color,
            always_on_top: cfg.always_on_top,
            ui_scale: cfg.ui_scale,
            toast_duration_secs: cfg.toast_duration_secs,
            flash_taskbar_on_events: cfg.flash_taskbar_on_events,
        }
    }

    pub fn apply_to(&self, cfg: &mut AppConfig) {
        cfg.auto_watch_clipboard = self.auto_watch_clipboard;
        cfg.clipboard_poll_ms = self.clipboard_poll_ms;
        cfg.auto_apply_on_detect = self.auto_apply_on_detect;
        cfg.focus_only_on_error_when_auto_apply = self.focus_only_on_error_when_auto_apply;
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
        cfg.allow_network_downloads = self.allow_network_downloads;
        cfg.max_download_mb = self.max_download_mb;
        cfg.allow_shell_commands = self.allow_shell_commands;
        cfg.default_shell = self.default_shell;
        cfg.command_timeout_secs = self.command_timeout_secs;
        cfg.auto_kill_on_timeout = self.auto_kill_on_timeout;
        cfg.pack_include_tree = self.pack_include_tree;
        cfg.pack_include_line_numbers = self.pack_include_line_numbers;
        cfg.pack_outline_only = self.pack_outline_only;
        cfg.pack_max_file_size_kb = self.pack_max_file_size_kb;
        cfg.pack_ignore_folders = self.pack_ignore_folders.clone();
        cfg.pack_ignore_file_patterns = self.pack_ignore_file_patterns.clone();
        cfg.pack_last_filter = self.pack_last_filter.clone();
        cfg.pack_presets = self.pack_presets.clone();
        cfg.terminal_favorites = self.terminal_favorites.clone();
        cfg.dark_mode = self.dark_mode;
        cfg.theme_preset = self.theme_preset;
        cfg.last_dark_theme = self.last_dark_theme;
        cfg.last_light_theme = self.last_light_theme;
        cfg.accent_color = self.accent_color;
        cfg.always_on_top = self.always_on_top;
        cfg.ui_scale = self.ui_scale;
        cfg.toast_duration_secs = self.toast_duration_secs;
        cfg.flash_taskbar_on_events = self.flash_taskbar_on_events;
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_watch_clipboard: true,
            clipboard_poll_ms: 400,
            auto_apply_on_detect: false,
            focus_only_on_error_when_auto_apply: true,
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
            allow_network_downloads: true,
            max_download_mb: 100,
            allow_shell_commands: false,
            default_shell: ShellKind::Auto,
            command_timeout_secs: 300,
            auto_kill_on_timeout: false,
            proxy: ProxyConfig::default(),

            default_to_exe_dir: true,
            last_project_dir: None,
            recent_projects: Vec::new(),
            storage_location: StorageLocation::PortableNextToExe,
            check_updates_on_startup: true,
            per_project_settings: true,
            history_current_project_only: true,

            initial_prompt_synced: false,
            synced_default_prompt: None,
            custom_prompt: None,
            last_seen_builtin_prompt_hash: None,
            prompt_split_mode: PromptSplitMode::Auto,
            prompt_split_max_lines: 250,
            prompt_split_max_files: 5,
            prompt_include_get: true,
            prompt_include_run: false,
            prompt_include_pack: true,
            prompt_include_quality: true,
            prompt_extra_note: String::new(),
            pack_auto_copy_requests: false,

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
            pack_presets: Vec::new(),
            terminal_favorites: Vec::new(),

            total_tokens_saved: 0,
            total_patches_applied: 0,

            dark_mode: true,
            theme_preset: ThemePreset::FluentDark,
            last_dark_theme: None,
            last_light_theme: None,
            accent_color: AccentPreset::Blue,
            always_on_top: false,
            ui_scale: 1.0,
            toast_duration_secs: 3,
            flash_taskbar_on_events: true,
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
    /// Resolves the active surface theme cleanly even for older configs lacking `theme_preset`.
    pub fn effective_theme(&self) -> ThemePreset {
        if self.dark_mode == self.theme_preset.is_dark() {
            self.theme_preset
        } else if self.dark_mode {
            ThemePreset::FluentDark
        } else {
            ThemePreset::FluentLight
        }
    }

    /// Selects a surface theme and remembers it as the user's preferred Dark or Light preset.
    pub fn select_theme_preset(&mut self, preset: ThemePreset) {
        self.theme_preset = preset;
        self.dark_mode = preset.is_dark();
        if preset.is_dark() {
            self.last_dark_theme = Some(preset);
        } else {
            self.last_light_theme = Some(preset);
        }
    }

    /// Computes the theme that Dark/Light toggle will switch to (with smart `Nord` <-> `NordSnow` fallback).
    pub fn next_toggle_theme(&self) -> ThemePreset {
        let current = self.effective_theme();
        if current.is_dark() {
            if let Some(light) = self.last_light_theme.filter(|t| !t.is_dark()) {
                light
            } else if current == ThemePreset::Nord {
                ThemePreset::NordSnow
            } else {
                ThemePreset::FluentLight
            }
        } else if let Some(dark) = self.last_dark_theme.filter(|t| t.is_dark()) {
            dark
        } else if current == ThemePreset::NordSnow {
            ThemePreset::Nord
        } else {
            ThemePreset::FluentDark
        }
    }

    /// Toggles between Dark and Light mode while preserving each mode's remembered theme preset.
    pub fn toggle_dark_mode(&mut self) {
        let target = self.next_toggle_theme();
        self.theme_preset = target;
        self.dark_mode = target.is_dark();
    }

    pub fn default_prompt(&self) -> &str {
        self.synced_default_prompt
            .as_deref()
            .unwrap_or(MAGIC_PROMPT)
    }

    pub fn active_prompt(&self) -> &str {
        self.custom_prompt
            .as_deref()
            .unwrap_or_else(|| self.default_prompt())
    }

    /// Returns the prompt ready to display or copy, applying the Prompt Builder options
    /// dynamically when using the default prompt (preserves hand-edited custom prompts verbatim).
    pub fn effective_prompt(&self) -> String {
        if let Some(custom) = &self.custom_prompt {
            return custom.clone();
        }
        build_prompt_from_config(self.default_prompt(), self)
    }

    pub fn exe_dir() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.to_path_buf()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    /// Returns true when running from a Windows Installer installation (`.installed` marker present next to EXE).
    pub fn is_installed_mode() -> bool {
        Self::exe_dir().join(".installed").is_file()
    }

    /// Checks whether the directory containing the running executable is writable by the current user.
    pub fn is_exe_dir_writable() -> bool {
        let probe = Self::exe_dir().join(format!(".aipatch_perm_probe_{}", std::process::id()));
        if fs::write(&probe, b"ok").is_ok() {
            let _ = fs::remove_file(&probe);
            true
        } else {
            false
        }
    }

    /// Returns defaults tuned for the current runtime mode (Installed uses AppData; Portable uses `.aipatch` next to EXE).
    pub fn default_for_environment() -> Self {
        let mut cfg = Self::default();
        if Self::is_installed_mode() || !Self::is_exe_dir_writable() {
            cfg.storage_location = StorageLocation::SystemAppData;
            cfg.default_to_exe_dir = false;
        }
        cfg
    }

    pub fn system_appdata_dir() -> PathBuf {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            PathBuf::from(local_app_data).join("aipatch")
        } else if let Ok(home) = std::env::var("HOME") {
            if cfg!(target_os = "macos") {
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("aipatch")
            } else {
                PathBuf::from(home).join(".config").join("aipatch")
            }
        } else {
            Self::exe_dir().join(".aipatch")
        }
    }

    fn pointer_file_path() -> PathBuf {
        Self::system_appdata_dir().join("pointer.json")
    }

    pub fn dir_for_location(loc: &StorageLocation) -> PathBuf {
        match loc {
            StorageLocation::PortableNextToExe => Self::exe_dir().join(".aipatch"),
            StorageLocation::SystemAppData => Self::system_appdata_dir(),
            StorageLocation::CustomFolder(custom) => {
                let trimmed = custom.trim();
                if trimmed.is_empty() {
                    Self::exe_dir().join(".aipatch")
                } else {
                    PathBuf::from(trimmed)
                }
            }
        }
    }

    pub fn data_dir(&self) -> PathBuf {
        Self::dir_for_location(&self.storage_location)
    }

    pub fn config_file_path(&self) -> PathBuf {
        self.data_dir().join("config.json")
    }

    /// Adds/moves a project path to the top of Recent Projects (deduplicated, max 30 entries)
    pub fn record_recent_project(&mut self, project_root: &Path) {
        let key = normalize_project_key(project_root);
        let display = project_root.to_string_lossy().to_string();
        if display.trim().is_empty() {
            return;
        }
        self.recent_projects
            .retain(|p| normalize_project_key(Path::new(p)) != key);
        self.recent_projects.insert(0, display);
        self.recent_projects.truncate(30);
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
        // 1. Portable config directly next to the executable takes priority when physically present
        let portable_path = Self::exe_dir().join(".aipatch").join("config.json");
        if let Ok(content) = fs::read_to_string(&portable_path) {
            if let Ok(cfg) = serde_json::from_str(&content) {
                return cfg;
            }
        }

        // 2. Check custom storage pointer in System AppData
        let ptr_path = Self::pointer_file_path();
        if let Ok(raw_ptr) = fs::read_to_string(&ptr_path) {
            if let Ok(ptr) = serde_json::from_str::<StoragePointer>(&raw_ptr) {
                let custom_dir = PathBuf::from(&ptr.custom_dir);
                let custom_cfg = custom_dir.join("config.json");
                if let Ok(content) = fs::read_to_string(&custom_cfg) {
                    if let Ok(mut cfg) = serde_json::from_str::<Self>(&content) {
                        cfg.storage_location = StorageLocation::CustomFolder(ptr.custom_dir);
                        return cfg;
                    }
                }
            }
        }

        // 3. System AppData default location
        let appdata_path = Self::system_appdata_dir().join("config.json");
        if let Ok(content) = fs::read_to_string(&appdata_path) {
            if let Ok(cfg) = serde_json::from_str(&content) {
                return cfg;
            }
        }

        Self::default_for_environment()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = self.data_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create config dir: {e}"))?;
        let path = self.config_file_path();
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))?;

        // Sync bootstrap pointer so CustomFolder is found on next startup while Portable stays self-contained
        let ptr_path = Self::pointer_file_path();
        match &self.storage_location {
            StorageLocation::CustomFolder(custom) if !custom.trim().is_empty() => {
                if let Some(parent) = ptr_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let ptr = StoragePointer {
                    custom_dir: custom.clone(),
                };
                if let Ok(pjson) = serde_json::to_string_pretty(&ptr) {
                    let _ = fs::write(&ptr_path, pjson);
                }
            }
            _ => {
                let _ = fs::remove_file(&ptr_path);
            }
        }

        Ok(())
    }

    /// Safely migrates config.json, backups/, and projects/ to a new storage location (works across drives, never touches unrelated user files)
    pub fn migrate_storage(
        &mut self,
        new_location: StorageLocation,
        active_project_root: &Path,
    ) -> Result<String, String> {
        let old_dir = self.data_dir();
        let new_dir = Self::dir_for_location(&new_location);

        let old_key = normalize_project_key(&old_dir);
        let new_key = normalize_project_key(&new_dir);
        if old_key == new_key {
            self.storage_location = new_location;
            self.save_for_project(active_project_root)?;
            return Ok("Already using this storage location.".into());
        }

        let old_prefix = format!("{old_key}/");
        let new_prefix = format!("{new_key}/");
        if new_key.starts_with(&old_prefix) || old_key.starts_with(&new_prefix) {
            return Err(
                "Cannot move storage folder into a subfolder or parent of the current storage folder."
                    .into(),
            );
        }

        // Verify write permission on the destination before touching existing data
        fs::create_dir_all(&new_dir).map_err(|e| {
            format!(
                "Cannot create destination folder '{}': {e}",
                new_dir.display()
            )
        })?;
        let probe = new_dir.join(".aipatch_write_probe");
        fs::write(&probe, b"ok").map_err(|e| {
            format!(
                "Destination '{}' is not writable (check permissions): {e}",
                new_dir.display()
            )
        })?;
        let _ = fs::remove_file(&probe);

        // Phase 1: Copy ONLY AiPatch-owned items (config.json, backups/, projects/)
        let mut moved_items = 0usize;
        let old_backups = old_dir.join("backups");
        if old_backups.is_dir() {
            copy_dir_all(&old_backups, &new_dir.join("backups"))
                .map_err(|e| format!("Failed copying backups to new location: {e}"))?;
            moved_items += 1;
        }
        let old_projects = old_dir.join("projects");
        if old_projects.is_dir() {
            copy_dir_all(&old_projects, &new_dir.join("projects"))
                .map_err(|e| format!("Failed copying project profiles to new location: {e}"))?;
            moved_items += 1;
        }
        let old_cfg = old_dir.join("config.json");
        if old_cfg.is_file() {
            moved_items += 1;
        }

        // Phase 2: Switch location and persist fresh config & pointer in the new location
        let prev_location = self.storage_location.clone();
        self.storage_location = new_location;
        if let Err(e) = self.save_for_project(active_project_root) {
            self.storage_location = prev_location;
            return Err(format!("Failed saving config in new location: {e}"));
        }

        // Phase 3: Remove ONLY AiPatch-owned items from the old location (unrelated user files are never touched)
        remove_owned_storage_items(&old_dir);

        Ok(format!(
            "Migrated storage ({moved_items} item group(s)) to '{}'.",
            new_dir.display()
        ))
    }

    /// Resets all AiPatch config, per-project profiles, and backup snapshots safely (never deletes unrelated files)
    pub fn reset_all_storage(&mut self, keep_custom_prompt: bool) -> Result<(), String> {
        let saved_prompt = if keep_custom_prompt {
            self.custom_prompt.clone()
        } else {
            None
        };

        let cur_dir = self.data_dir();
        remove_owned_storage_items(&cur_dir);

        // Also clean up any leftover pointer or stale portable config
        let _ = fs::remove_file(Self::pointer_file_path());
        remove_owned_storage_items(&Self::exe_dir().join(".aipatch"));

        *self = Self::default_for_environment();
        self.custom_prompt = saved_prompt;
        self.save()
    }

    pub fn is_internal_data_path(&self, path: &Path) -> bool {
        let data_key = normalize_project_key(&self.data_dir());
        let path_key = normalize_project_key(path);
        path_key == data_key || path_key.starts_with(&format!("{data_key}/"))
    }
}

pub fn normalize_project_key(path: &Path) -> String {
    // Canonicalize the nearest existing ancestor so Windows 8.3 short paths (e.g. RUNNER~1) match consistently even for not-yet-created subfolders
    let resolved = if let Ok(c) = fs::canonicalize(path) {
        c
    } else {
        let mut tail = Vec::new();
        let mut cur = path;
        let mut base = None;
        while let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
            let Some(parent) = cur.parent() else { break };
            if let Ok(c) = fs::canonicalize(parent) {
                base = Some(c);
                break;
            }
            cur = parent;
        }
        if let Some(mut b) = base {
            for seg in tail.into_iter().rev() {
                b.push(seg);
            }
            b
        } else {
            path.to_path_buf()
        }
    };

    let mut s = resolved.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    while s.len() > 3 && s.ends_with('/') {
        s.pop();
    }
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

fn remove_owned_storage_items(dir: &Path) {
    let _ = fs::remove_file(dir.join("config.json"));
    let backups = dir.join("backups");
    if backups.is_dir() {
        let _ = fs::remove_dir_all(backups);
    }
    let projects = dir.join("projects");
    if projects.is_dir() {
        let _ = fs::remove_dir_all(projects);
    }
    // Only removes `dir` itself if completely empty (protects unrelated user files!)
    let _ = fs::remove_dir(dir);
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

/// Applies Prompt Builder capability toggles, split presets, and optional user note
/// cleanly to the canonical Magic Prompt template.
pub fn build_prompt_from_config(base: &str, cfg: &AppConfig) -> String {
    let split_line = match cfg.prompt_split_mode {
        PromptSplitMode::Auto => {
            "- Large changes: proactively split into parts if >4 files or >250 changed lines (\"Part 1/N — reply 'next' to continue.\" outside the block) so output never truncates or drops @@END; always follow the user if they ask for one reply or a custom size.".to_string()
        }
        PromptSplitMode::SingleReply => {
            "- Large changes: output ALL changes in a single reply without splitting into parts unless the user explicitly asks to split.".to_string()
        }
        PromptSplitMode::Custom => {
            let lines = cfg.prompt_split_max_lines.max(50);
            let files = cfg.prompt_split_max_files.max(1);
            format!(
                "- Large changes: for changes >{lines} lines or >{files} files, split into parts (output Part 1 now and write \"Part 1/N — reply 'next' to continue.\" outside the code block) unless the user asks for a single reply."
            )
        }
    };

    let raw_lines: Vec<&str> = base.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(raw_lines.len() + 4);
    let mut split_replaced = false;

    for &line in &raw_lines {
        let t = line.trim_start();

        // Filter optional capability sections (6 = @@GET/@@ZIP/@@UNZIP, 7 = @@RUN, 8 = @@PACK)
        if !cfg.prompt_include_get && t.starts_with("6. ") {
            if out.last().is_some_and(|l| l.is_empty()) {
                out.pop();
            }
            continue;
        }
        if !cfg.prompt_include_run && t.starts_with("7. ") {
            if out.last().is_some_and(|l| l.is_empty()) {
                out.pop();
            }
            continue;
        }
        if !cfg.prompt_include_pack && t.starts_with("8. ") {
            if out.last().is_some_and(|l| l.is_empty()) {
                out.pop();
            }
            continue;
        }

        if t.starts_with("- Never force @@GET or @@RUN") {
            match (cfg.prompt_include_get, cfg.prompt_include_run) {
                (true, true) => out.push(line.to_string()),
                (true, false) => out.push(
                    "- Never force @@GET if the user prefers downloading files manually (provide normal links outside the patch block instead).".into(),
                ),
                (false, true) => out.push(
                    "- Never force @@RUN if the user prefers running commands manually (provide normal shell commands outside the patch block instead).".into(),
                ),
                (false, false) => continue,
            }
            continue;
        }

        if !cfg.prompt_include_quality && t.starts_with("- Code quality (") {
            continue;
        }

        if !split_replaced
            && (t.starts_with("- Large changes:") || t.starts_with("- For large changes ("))
        {
            split_replaced = true;
            out.push(split_line.clone());
            continue;
        }

        // Insert optional user preferences cleanly right before the final instruction line
        let extra = cfg.prompt_extra_note.trim();
        if !extra.is_empty() && t.starts_with("If no task is given yet") {
            out.push(format!("EXTRA USER INSTRUCTIONS:\n{extra}"));
            out.push(String::new());
        }

        out.push(line.to_string());
    }

    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_storage_moves_owned_data_and_preserves_unrelated_files() {
        let base = std::env::temp_dir().join(format!("aipatch_mig_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir_a = base.join("store_a");
        let dir_b = base.join("store_b");
        let proj = base.join("proj");
        fs::create_dir_all(dir_a.join("backups/snap1")).unwrap();
        fs::create_dir_all(dir_a.join("projects")).unwrap();
        fs::create_dir_all(&proj).unwrap();

        fs::write(dir_a.join("backups/snap1/manifest.json"), "{}").unwrap();
        fs::write(dir_a.join("projects/p1.json"), "{}").unwrap();
        // Unrelated user file inside dir_a MUST survive migration untouched!
        fs::write(dir_a.join("my_personal_notes.txt"), "keep me!").unwrap();

        let mut cfg = AppConfig {
            storage_location: StorageLocation::CustomFolder(dir_a.to_string_lossy().to_string()),
            ..Default::default()
        };
        cfg.save().unwrap();

        // Moving into a subfolder of itself must be rejected
        let nested = dir_a.join("nested");
        assert!(cfg
            .migrate_storage(
                StorageLocation::CustomFolder(nested.to_string_lossy().to_string()),
                &proj
            )
            .is_err());

        // Valid migration to dir_b
        cfg.migrate_storage(
            StorageLocation::CustomFolder(dir_b.to_string_lossy().to_string()),
            &proj,
        )
        .unwrap();

        assert!(dir_b.join("config.json").is_file());
        assert!(dir_b.join("backups/snap1/manifest.json").is_file());
        assert!(dir_b.join("projects/p1.json").is_file());
        assert!(!dir_a.join("config.json").exists());
        assert!(!dir_a.join("backups").exists());
        assert_eq!(
            fs::read_to_string(dir_a.join("my_personal_notes.txt")).unwrap(),
            "keep me!"
        );

        let _ = fs::remove_file(AppConfig::pointer_file_path());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn theme_toggle_remembers_last_dark_and_light_and_pairs_nord() {
        let mut cfg = AppConfig::default();

        // User picks Nord with no explicit light choice -> smart pairs with NordSnow without locking it in.
        cfg.select_theme_preset(ThemePreset::Nord);
        cfg.toggle_dark_mode();
        assert_eq!(cfg.theme_preset, ThemePreset::NordSnow);
        assert!(!cfg.dark_mode);
        cfg.toggle_dark_mode();
        assert_eq!(cfg.theme_preset, ThemePreset::Nord);
        assert!(cfg.dark_mode);

        // Switching dark theme to Catppuccin falls back to FluentLight until a light theme is picked.
        cfg.select_theme_preset(ThemePreset::Catppuccin);
        cfg.toggle_dark_mode();
        assert_eq!(cfg.theme_preset, ThemePreset::FluentLight);

        // Explicitly picked pair is remembered across endless toggles.
        cfg.select_theme_preset(ThemePreset::TokyoNight);
        cfg.select_theme_preset(ThemePreset::WarmPaper);
        cfg.toggle_dark_mode();
        assert_eq!(cfg.theme_preset, ThemePreset::TokyoNight);
        cfg.toggle_dark_mode();
        assert_eq!(cfg.theme_preset, ThemePreset::WarmPaper);
    }

    #[test]
    fn dynamic_prompt_builder_toggles_capabilities_and_split_modes() {
        let mut cfg = AppConfig {
            prompt_split_mode: PromptSplitMode::SingleReply,
            prompt_include_run: false,
            prompt_include_quality: false,
            prompt_extra_note: "Always explain changes in Persian.".into(),
            ..Default::default()
        };

        let out = build_prompt_from_config(MAGIC_PROMPT, &cfg);
        assert!(out.contains("output ALL changes in a single reply without splitting"));
        assert!(!out.contains("@@RUN[:ps|:cmd]"));
        assert!(!out.contains("Code quality ("));
        assert!(out.contains("Never force @@GET if the user prefers"));
        assert!(out.contains("Always explain changes in Persian."));

        cfg.prompt_split_mode = PromptSplitMode::Custom;
        cfg.prompt_split_max_lines = 400;
        cfg.prompt_split_max_files = 8;
        cfg.prompt_include_run = true;
        let out2 = build_prompt_from_config(MAGIC_PROMPT, &cfg);
        assert!(out2.contains(">400 lines or >8 files"));
        assert!(out2.contains("@@RUN[:ps|:cmd]"));
    }
}
