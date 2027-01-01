use crate::config::{AccentPreset, AppConfig, ShellKind, StorageLocation, ThemePreset};
use crate::core::applier::{self, ApplyLiveEvent, FixTargetSpec, OpStatus, PatchPlan};
use crate::core::backup::{self, BackupRecord};
use crate::core::downloader::{DownloadProgress, TransferControl};
use crate::core::git::{self, CloneRequest};
use crate::core::model::{CommandShell, PatchDocument, PatchOp};
use crate::core::net;
use crate::core::packer::{self, ProjectFileItem};
use crate::core::parser;
use crate::core::runner::{self, CommandOutputChunk, CommandRunConfig, CommandRunResult};
use crate::prompt::MAGIC_PROMPT;
use crate::ui::ansi::{self, TerminalLineKind, TerminalLogLine, TerminalSpan};
use crate::ui::shell_helpers::{
    apply_dynamic_min_window_size, format_command_exit, open_folder_in_explorer,
    split_terminal_commands, strip_leading_run_directive,
};
use crate::ui::theme::{self, FluentPalette};
use crate::ui::win32_focus::{flash_taskbar_if_background, focus_app_window};
use crate::updater::{self, ReleaseInfo, APP_VERSION};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActiveTab {
    Patch,
    ContextPack,
    Prompt,
    Terminal,
    History,
    Settings,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryDetailTab {
    BeforeAfter,
    RawPatch,
}

#[derive(Debug, Clone)]
pub(super) enum PackRow {
    Folder {
        full_path: String,
        name: String,
        depth: usize,
        expanded: bool,
        file_indices: Vec<usize>,
        total_tokens: usize,
    },
    File {
        file_idx: usize,
        name: String,
        depth: usize,
    },
}

pub(super) struct PackTreeNode {
    subfolders: BTreeMap<String, PackTreeNode>,
    files: Vec<(String, usize)>,
}

impl PackTreeNode {
    pub(super) fn new() -> Self {
        Self {
            subfolders: BTreeMap::new(),
            files: Vec::new(),
        }
    }

    pub(super) fn insert(&mut self, rel_path: &str, file_idx: usize) {
        let mut parts = rel_path.split('/').peekable();
        let mut cur = self;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                cur.files.push((part.to_string(), file_idx));
            } else {
                cur = cur
                    .subfolders
                    .entry(part.to_string())
                    .or_insert_with(PackTreeNode::new);
            }
        }
    }

    fn collect_stats(&self, files: &[ProjectFileItem]) -> (Vec<usize>, usize) {
        let mut indices = Vec::new();
        let mut tokens = 0usize;
        for child in self.subfolders.values() {
            let (ci, ct) = child.collect_stats(files);
            indices.extend(ci);
            tokens += ct;
        }
        for &(_, idx) in &self.files {
            indices.push(idx);
            tokens += files[idx].est_tokens;
        }
        (indices, tokens)
    }

    pub(super) fn flatten(
        &self,
        prefix: &str,
        depth: usize,
        force_expand: bool,
        collapsed: &HashSet<String>,
        files: &[ProjectFileItem],
        out: &mut Vec<PackRow>,
    ) {
        for (dir_name, child) in &self.subfolders {
            let full_path = if prefix.is_empty() {
                dir_name.clone()
            } else {
                format!("{prefix}/{dir_name}")
            };
            let expanded = force_expand || !collapsed.contains(&full_path);
            let (file_indices, total_tokens) = child.collect_stats(files);
            out.push(PackRow::Folder {
                full_path: full_path.clone(),
                name: dir_name.clone(),
                depth,
                expanded,
                file_indices,
                total_tokens,
            });
            if expanded {
                child.flatten(&full_path, depth + 1, force_expand, collapsed, files, out);
            }
        }
        for (file_name, file_idx) in &self.files {
            out.push(PackRow::File {
                file_idx: *file_idx,
                name: file_name.clone(),
                depth,
            });
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum ConfirmAction {
    DeleteSingleSnapshot(BackupRecord),
    DeleteSelectedSnapshots(Vec<BackupRecord>),
    RestoreSingleSnapshot(BackupRecord),
    RestoreSelectedSnapshots(Vec<BackupRecord>),
    ReapplySingleSnapshot(BackupRecord),
    ReapplySelectedSnapshots(Vec<BackupRecord>),
    ClearAllHistory,
    ResetConfigAndBackups,
}

// Terminal ANSI types and parser extracted to `src/ui/ansi.rs`.

pub(super) enum BgEvent {
    AppUpdateChecked {
        silent: bool,
        result: Result<Option<ReleaseInfo>, String>,
    },
    AppUpdateProgress {
        downloaded: u64,
        total: Option<u64>,
    },
    AppUpdateInstallFinished(Result<(), String>),
    PromptUpdateChecked {
        silent: bool,
        auto_apply_first_run: bool,
        result: Result<Option<String>, String>,
    },
    FilesScanned {
        generation: u64,
        files: Vec<ProjectFileItem>,
    },
    GitChecked(bool),
    RepoCloned(Result<PathBuf, String>),
    PatchApplied {
        result: Box<Result<applier::ApplyReport, String>>,
        history: Vec<BackupRecord>,
        silent_auto_apply: bool,
        executed_doc: Option<PatchDocument>,
        remaining_doc: Option<PatchDocument>,
        remapped_fix_targets: Vec<FixTargetSpec>,
    },
    FixModePackReady(Result<(String, Vec<String>), String>),
    ApplyLive(ApplyLiveEvent),
    ProxyTested(Result<String, String>),
    TerminalOutput(CommandOutputChunk),
    TerminalTimeoutReached {
        command: String,
        elapsed_secs: u64,
    },
    TerminalFinished {
        result: Result<CommandRunResult, String>,
    },
    HistoryOpFinished {
        result: Result<String, String>,
        history: Vec<BackupRecord>,
        clear_last_backup: bool,
        refresh_files: bool,
        reapply_err: Option<(String, String)>,
    },
    HistoryLoaded {
        generation: u64,
        records: Vec<BackupRecord>,
    },
    HistoryDetailsLoaded {
        id: String,
        result: Result<BackupRecord, String>,
    },
}

pub(super) struct Toast {
    pub(super) message: String,
    pub(super) is_error: bool,
    pub(super) created: Instant,
}

pub(super) struct OversizePromptState {
    pub(super) url: String,
    pub(super) size_bytes: u64,
    pub(super) limit_bytes: u64,
    pub(super) reply_tx: Sender<bool>,
}

pub(super) struct PasswordPromptState {
    pub(super) archive_name: String,
    pub(super) error_msg: Option<String>,
    pub(super) draft: String,
    pub(super) show_password: bool,
    pub(super) reply_tx: Sender<Option<String>>,
}

#[derive(Debug, Clone)]
pub(super) struct TimeoutWarningState {
    pub(super) command: String,
    pub(super) elapsed_secs: u64,
}

pub struct AiPatchApp {
    pub(super) config: AppConfig,
    pub(super) project_root: PathBuf,
    pub(super) active_tab: ActiveTab,
    pub(super) show_recent_projects: bool,
    pub(super) recent_projects_filter: String,
    pub(super) projects_btn_rect: egui::Rect,

    // Background worker channel (updates, prompt checks, and file scanning)
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,

    // Clipboard watcher state
    clipboard: Option<arboard::Clipboard>,
    last_clipboard_seen: String,
    last_poll_time: Instant,

    // Patch tab state
    pub(super) raw_input: String,
    pub(super) show_raw_editor: bool,
    pub(super) patch_filter: String,
    pub(super) patch_errors_only: bool,
    pub(super) queued_patches: Vec<String>,
    pub(super) show_patch_queue: bool,
    pub(super) excluded_patch_indices: HashSet<usize>,
    pub(super) current_doc: Option<PatchDocument>,
    pub(super) active_fix_targets: Vec<FixTargetSpec>,
    pub(super) current_plan: Option<PatchPlan>,
    pub(super) parse_error: Option<String>,
    pub(super) parse_error_line: Option<usize>,
    pub(super) parse_error_report: Option<String>,
    pub(super) applying_patch: bool,
    pub(super) last_backup: Option<BackupRecord>,
    pub(super) active_transfer_control: Option<Arc<TransferControl>>,
    pub(super) active_download: Option<DownloadProgress>,
    pub(super) download_paused: bool,
    pub(super) last_apply_errors: Vec<String>,

    // Terminal tab state
    pub(super) terminal_lines: Vec<TerminalLogLine>,
    pub(super) terminal_rev: u64,
    pub(super) cached_terminal_text: String,
    cached_terminal_rev: u64,
    pub(super) terminal_input: String,
    pub(super) terminal_shell: ShellKind,
    pub(super) terminal_running: bool,
    pub(super) terminal_cancel: Option<Arc<AtomicBool>>,
    pub(super) terminal_auto_scroll: bool,
    pub(super) terminal_active_cmd: Option<String>,
    pub(super) terminal_expanded: bool,
    pub(super) terminal_stdin_tx: Option<Sender<String>>,
    pub(super) terminal_stdin_input: String,
    pub(super) terminal_timeout_warning: Option<TimeoutWarningState>,
    pub(super) terminal_cmd_queue: VecDeque<String>,
    pub(super) terminal_cmd_history: Vec<String>,
    pub(super) terminal_history_cursor: Option<usize>,
    pub(super) terminal_history_draft: String,

    // Interactive transfer modals (oversize download confirmation & encrypted ZIP password)
    pub(super) oversize_prompt: Option<OversizePromptState>,
    pub(super) archive_password_prompt: Option<PasswordPromptState>,

    // Context Pack tab state
    pub(super) project_files: Vec<ProjectFileItem>,
    pub(super) file_filter: String,
    pub(super) new_preset_name: String,
    pub(super) show_pack_rules: bool,
    pub(super) new_ignore_folder: String,
    pub(super) new_ignore_file_pattern: String,
    pub(super) collapsed_pack_folders: HashSet<String>,
    pub(super) files_loaded: bool,
    pub(super) scanning_files: bool,
    scan_generation: u64,
    pub(super) pending_pack_select_paths: Vec<String>,

    // Magic Prompt tab state
    pub(super) prompt_edit_mode: bool,
    pub(super) prompt_draft: String,
    pub(super) checking_prompt_update: bool,
    pub(super) pending_prompt_update: Option<String>,

    // History & Undo tab state
    pub(super) history_records: Vec<BackupRecord>,
    pub(super) loading_history: bool,
    pub(super) history_dirty: bool,
    history_generation: u64,
    pub(super) loading_history_details_id: Option<String>,
    pub(super) history_filter: String,
    pub(super) selected_history_ids: HashSet<String>,
    pub(super) confirm_action: Option<ConfirmAction>,
    pub(super) reset_keep_prompt: bool,
    pub(super) reapply_error_dialog: Option<(String, String)>,
    pub(super) expanded_snapshot_id: Option<String>,
    pub(super) history_detail_tab: HistoryDetailTab,
    pub(super) selected_history_op_idx: usize,
    pub(super) running_history_op: bool,

    // About & self-updater state
    pub(super) checking_app_update: bool,
    pub(super) installing_app_update: bool,
    pub(super) update_downloaded_bytes: u64,
    pub(super) update_total_bytes: Option<u64>,
    pub(super) available_release: Option<ReleaseInfo>,
    pub(super) last_update_status: String,
    pub(super) scroll_to_updater_section: bool,

    // Settings tab state
    pub(super) ignore_folders_text: String,
    pub(super) ignore_files_text: String,
    pub(super) testing_proxy: bool,
    pub(super) proxy_test_status: Option<(String, bool)>,
    pub(super) show_proxy_password: bool,

    // Clone Repository dialog state
    pub(super) show_clone_dialog: bool,
    pub(super) git_available: Option<bool>,
    pub(super) clone_url: String,
    pub(super) clone_parent_dir: PathBuf,
    pub(super) clone_folder_name: String,
    pub(super) clone_folder_edited: bool,
    pub(super) clone_branch: String,
    pub(super) clone_shallow: bool,
    pub(super) cloning_in_progress: bool,
    pub(super) clone_error: Option<String>,

    // Toast notifications and cached window/theme state
    pub(super) toast: Option<Toast>,
    theme_applied: Option<(ThemePreset, AccentPreset)>,
    applied_always_on_top: Option<bool>,
    applied_ui_scale: f32,
    pending_min_size_frames: u8,
}

impl AiPatchApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::setup_native_fonts(&cc.egui_ctx);
        let mut config = AppConfig::load();

        // Remember last selected project folder if it still exists; otherwise fall back to EXE dir
        let project_root = config
            .last_project_dir
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| {
                if config.default_to_exe_dir {
                    AppConfig::exe_dir()
                } else {
                    let cwd = std::env::current_dir().unwrap_or_else(|_| AppConfig::exe_dir());
                    if AppConfig::is_installed_mode()
                        && crate::config::normalize_project_key(&cwd)
                            == crate::config::normalize_project_key(&AppConfig::exe_dir())
                    {
                        std::env::var("USERPROFILE")
                            .or_else(|_| std::env::var("HOME"))
                            .ok()
                            .map(PathBuf::from)
                            .filter(|p| p.is_dir())
                            .unwrap_or(cwd)
                    } else {
                        cwd
                    }
                }
            });

        let is_first_run = !config.initial_prompt_synced;
        config.initial_prompt_synced = true;

        // Load saved per-project profile (Context Pack rules + app settings) for this workspace
        config.load_project_profile(&project_root);
        config.record_recent_project(&project_root);
        let _ = config.save();
        let initial_theme = config.effective_theme();
        config.theme_preset = initial_theme;
        if initial_theme.is_dark()
            && config.last_dark_theme.is_none()
            && initial_theme != ThemePreset::FluentDark
        {
            config.last_dark_theme = Some(initial_theme);
        } else if !initial_theme.is_dark()
            && config.last_light_theme.is_none()
            && initial_theme != ThemePreset::FluentLight
        {
            config.last_light_theme = Some(initial_theme);
        }
        theme::apply_fluent_style(&cc.egui_ctx, initial_theme, config.accent_color);
        cc.egui_ctx.set_zoom_factor(config.ui_scale);

        // Detect if the updated app ships a newer built-in prompt without touching the user's custom prompt
        let builtin_hash = crate::config::prompt_hash(MAGIC_PROMPT);
        let mut initial_prompt_update: Option<String> = None;
        if config.custom_prompt.is_some() {
            if let Some(prev_hash) = config.last_seen_builtin_prompt_hash {
                if prev_hash != builtin_hash && config.active_prompt().trim() != MAGIC_PROMPT.trim()
                {
                    initial_prompt_update = Some(MAGIC_PROMPT.to_string());
                }
            }
        }
        if config.last_seen_builtin_prompt_hash != Some(builtin_hash) {
            config.last_seen_builtin_prompt_hash = Some(builtin_hash);
            let _ = config.save();
        }

        let mut clipboard = arboard::Clipboard::new().ok();
        let initial_clip = clipboard
            .as_mut()
            .and_then(|c| c.get_text().ok())
            .unwrap_or_default();

        let history_records = Vec::new();
        let ignore_folders_text = config.pack_ignore_folders.join(", ");
        let ignore_files_text = config.pack_ignore_file_patterns.join(", ");
        let initial_filter = config.pack_last_filter.clone();
        let prompt_draft = config.active_prompt().to_string();
        let theme_key = (initial_theme, config.accent_color);
        let check_on_start = config.check_updates_on_startup;
        let initial_scale = config.ui_scale;
        let initial_clone_parent = project_root
            .parent()
            .filter(|p| p.is_dir())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| project_root.clone());

        let initial_terminal_shell = match config.default_shell {
            ShellKind::Cmd if cfg!(windows) => ShellKind::Cmd,
            _ => ShellKind::PowerShell,
        };
        let (bg_tx, bg_rx) = mpsc::channel();

        let mut app = Self {
            config,
            project_root,
            active_tab: ActiveTab::Patch,
            show_recent_projects: false,
            recent_projects_filter: String::new(),
            projects_btn_rect: egui::Rect::NOTHING,
            bg_tx,
            bg_rx,
            clipboard,
            last_clipboard_seen: initial_clip,
            last_poll_time: Instant::now(),
            raw_input: String::new(),
            show_raw_editor: false,
            patch_filter: String::new(),
            patch_errors_only: false,
            queued_patches: Vec::new(),
            show_patch_queue: false,
            excluded_patch_indices: HashSet::new(),
            current_doc: None,
            active_fix_targets: Vec::new(),
            current_plan: None,
            parse_error: None,
            parse_error_line: None,
            parse_error_report: None,
            applying_patch: false,
            last_backup: None,
            active_transfer_control: None,
            active_download: None,
            download_paused: false,
            last_apply_errors: Vec::new(),
            terminal_lines: Vec::new(),
            terminal_rev: 0,
            cached_terminal_text: String::new(),
            cached_terminal_rev: 0,
            terminal_input: String::new(),
            terminal_shell: initial_terminal_shell,
            terminal_running: false,
            terminal_cancel: None,
            terminal_auto_scroll: true,
            terminal_active_cmd: None,
            terminal_expanded: false,
            terminal_stdin_tx: None,
            terminal_stdin_input: String::new(),
            terminal_timeout_warning: None,
            terminal_cmd_queue: VecDeque::new(),
            terminal_cmd_history: Vec::new(),
            terminal_history_cursor: None,
            terminal_history_draft: String::new(),
            oversize_prompt: None,
            archive_password_prompt: None,
            project_files: Vec::new(),
            file_filter: initial_filter,
            new_preset_name: String::new(),
            show_pack_rules: false,
            new_ignore_folder: String::new(),
            new_ignore_file_pattern: String::new(),
            collapsed_pack_folders: HashSet::new(),
            files_loaded: false,
            pending_pack_select_paths: Vec::new(),
            prompt_edit_mode: false,
            prompt_draft,
            checking_prompt_update: false,
            pending_prompt_update: initial_prompt_update,
            history_records,
            loading_history: false,
            history_dirty: true,
            history_generation: 0,
            loading_history_details_id: None,
            history_filter: String::new(),
            selected_history_ids: HashSet::new(),
            confirm_action: None,
            reset_keep_prompt: true,
            reapply_error_dialog: None,
            checking_app_update: false,
            installing_app_update: false,
            update_downloaded_bytes: 0,
            update_total_bytes: None,
            available_release: None,
            last_update_status: format!("Current version: v{APP_VERSION}"),
            scroll_to_updater_section: false,
            ignore_folders_text,
            ignore_files_text,
            testing_proxy: false,
            proxy_test_status: None,
            show_proxy_password: false,
            show_clone_dialog: false,
            git_available: None,
            clone_url: String::new(),
            clone_parent_dir: initial_clone_parent,
            clone_folder_name: String::new(),
            clone_folder_edited: false,
            clone_branch: String::new(),
            clone_shallow: false,
            cloning_in_progress: false,
            clone_error: None,
            toast: None,
            theme_applied: Some(theme_key),
            applied_always_on_top: None,
            applied_ui_scale: initial_scale,
            pending_min_size_frames: 2,
            scanning_files: false,
            scan_generation: 0,
            expanded_snapshot_id: None,
            history_detail_tab: HistoryDetailTab::BeforeAfter,
            selected_history_op_idx: 0,
            running_history_op: false,
        };

        // On first launch, silently fetch & apply the latest official PROMPT.md from GitHub (falls back to built-in offline)
        if is_first_run {
            app.spawn_check_prompt_update(true, true, cc.egui_ctx.clone());
        }
        if check_on_start {
            app.spawn_check_app_update(true, cc.egui_ctx.clone());
            if !is_first_run {
                app.spawn_check_prompt_update(true, false, cc.egui_ctx.clone());
            }
        }
        app.spawn_refresh_history(cc.egui_ctx.clone());

        app
    }

    pub(super) fn spawn_check_app_update(&mut self, silent: bool, ctx: egui::Context) {
        if self.checking_app_update {
            return;
        }
        self.checking_app_update = true;
        if !silent {
            self.last_update_status = "Checking GitHub releases...".into();
        }
        let tx = self.bg_tx.clone();
        let proxy = self.config.proxy.clone();
        let include_pre = self.config.include_prereleases;
        std::thread::spawn(move || {
            let result = updater::check_app_update(&proxy, include_pre);
            let _ = tx.send(BgEvent::AppUpdateChecked { silent, result });
            ctx.request_repaint();
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_install_app_update(
        &mut self,
        exe_url: Option<String>,
        exe_name: Option<String>,
        installer_url: Option<String>,
        installer_name: Option<String>,
        sha256sums_url: Option<String>,
        ctx: egui::Context,
    ) {
        if self.installing_app_update {
            return;
        }
        // On Windows Installed mode (even Per-User writable AppData installs), run Setup.exe
        // so Windows Registry DisplayVersion (Installed Apps) and shortcuts stay updated.
        let prefer_installer =
            cfg!(windows) && (AppConfig::is_installed_mode() || !AppConfig::is_exe_dir_writable());
        let (use_installer, target_url, target_name) = if prefer_installer {
            if let Some(u) = installer_url {
                (true, u, installer_name)
            } else if let Some(u) = exe_url {
                (false, u, exe_name)
            } else {
                self.notify("No downloadable update asset found for this release.", true);
                return;
            }
        } else if let Some(u) = exe_url {
            (false, u, exe_name)
        } else if let Some(u) = installer_url {
            (true, u, installer_name)
        } else {
            self.notify("No downloadable update asset found for this release.", true);
            return;
        };

        self.installing_app_update = true;
        self.update_downloaded_bytes = 0;
        self.update_total_bytes = None;
        self.last_update_status = if use_installer {
            "Downloading Windows Installer...".into()
        } else {
            "Starting download...".into()
        };
        let tx = self.bg_tx.clone();
        let proxy = self.config.proxy.clone();
        std::thread::spawn(move || {
            let tx_prog = tx.clone();
            let ctx_prog = ctx.clone();
            let result = if use_installer {
                updater::download_and_run_installer(
                    &target_url,
                    target_name.as_deref(),
                    sha256sums_url.as_deref(),
                    &proxy,
                    move |downloaded, total| {
                        let _ = tx_prog.send(BgEvent::AppUpdateProgress { downloaded, total });
                        ctx_prog.request_repaint();
                    },
                )
            } else {
                updater::download_and_replace_exe(
                    &target_url,
                    target_name.as_deref(),
                    sha256sums_url.as_deref(),
                    &proxy,
                    move |downloaded, total| {
                        let _ = tx_prog.send(BgEvent::AppUpdateProgress { downloaded, total });
                        ctx_prog.request_repaint();
                    },
                )
            };
            let _ = tx.send(BgEvent::AppUpdateInstallFinished(result));
            ctx.request_repaint();
        });
    }

    pub(super) fn spawn_check_prompt_update(
        &mut self,
        silent: bool,
        auto_apply_first_run: bool,
        ctx: egui::Context,
    ) {
        if self.checking_prompt_update {
            return;
        }
        self.checking_prompt_update = true;
        let current = self.config.active_prompt().to_string();
        let tx = self.bg_tx.clone();
        let proxy = self.config.proxy.clone();
        std::thread::spawn(move || {
            let result = updater::check_prompt_update(&current, &proxy);
            let _ = tx.send(BgEvent::PromptUpdateChecked {
                silent,
                auto_apply_first_run,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn process_bg_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::AppUpdateChecked { silent, result } => {
                    self.checking_app_update = false;
                    match result {
                        Ok(Some(rel)) => {
                            self.last_update_status = if rel.prerelease {
                                format!("New pre-release {} is available!", rel.version)
                            } else {
                                format!("New version {} is available!", rel.version)
                            };
                            self.available_release = Some(rel);
                        }
                        Ok(None) => {
                            self.available_release = None;
                            self.last_update_status =
                                format!("You are up to date (v{APP_VERSION}).");
                            if !silent {
                                self.notify("AiPatch is already up to date!", false);
                            }
                        }
                        Err(e) => {
                            if !silent {
                                self.last_update_status = e.clone();
                                self.notify(e, true);
                            }
                        }
                    }
                }
                BgEvent::AppUpdateProgress { downloaded, total } => {
                    self.update_downloaded_bytes = downloaded;
                    self.update_total_bytes = total;
                    if let Some(tot) = total.filter(|&t| t > 0) {
                        let pct = ((downloaded as f64 / tot as f64) * 100.0).min(100.0);
                        self.last_update_status = format!(
                            "Downloading update: {:.0}% ({:.2} / {:.2} MB)",
                            pct,
                            downloaded as f64 / 1_048_576.0,
                            tot as f64 / 1_048_576.0
                        );
                    } else {
                        self.last_update_status = format!(
                            "Downloading update: {:.2} MB...",
                            downloaded as f64 / 1_048_576.0
                        );
                    }
                }
                BgEvent::AppUpdateInstallFinished(result) => {
                    self.installing_app_update = false;
                    match result {
                        Ok(()) => {
                            // New version has spawned; exit this older instance cleanly
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => {
                            self.last_update_status = format!("Update failed: {e}");
                            self.notify(format!("Update failed: {e}"), true);
                        }
                    }
                }
                BgEvent::PromptUpdateChecked {
                    silent,
                    auto_apply_first_run,
                    result,
                } => {
                    self.checking_prompt_update = false;
                    match result {
                        Ok(Some(new_prompt)) => {
                            if auto_apply_first_run
                                && self.config.custom_prompt.is_none()
                                && !self.prompt_edit_mode
                            {
                                // First run: silently adopt the latest official GitHub prompt without asking
                                self.config.synced_default_prompt = Some(new_prompt.clone());
                                self.prompt_draft = new_prompt;
                                self.pending_prompt_update = None;
                                self.save_config();
                            } else {
                                // Subsequent runs: never auto-overwrite; notify and wait for user confirmation
                                self.pending_prompt_update = Some(new_prompt);
                                if !silent {
                                    self.notify(
                                        "A newer Magic Prompt is available on GitHub!",
                                        false,
                                    );
                                }
                            }
                        }
                        Ok(None) => {
                            if !silent {
                                self.pending_prompt_update = None;
                                self.notify("Your Magic Prompt is already up to date.", false);
                            }
                        }
                        Err(e) => {
                            if !silent {
                                self.notify(e, true);
                            }
                        }
                    }
                }
                BgEvent::FilesScanned { generation, files } => {
                    if generation == self.scan_generation {
                        self.project_files = files;
                        self.files_loaded = true;
                        self.scanning_files = false;
                        self.apply_pending_pack_selection();
                    }
                }
                BgEvent::GitChecked(available) => {
                    self.git_available = Some(available);
                }
                BgEvent::RepoCloned(result) => {
                    self.cloning_in_progress = false;
                    match result {
                        Ok(cloned_dir) => {
                            self.show_clone_dialog = false;
                            self.clone_url.clear();
                            self.clone_folder_name.clear();
                            self.clone_folder_edited = false;
                            self.clone_branch.clear();
                            self.clone_error = None;
                            self.switch_project_root(cloned_dir, false);
                            self.notify("Repository cloned and opened successfully!", false);
                        }
                        Err(e) => {
                            self.clone_error = Some(e);
                        }
                    }
                }
                BgEvent::FixModePackReady(res) => match res {
                    Ok((text, paths)) => {
                        let count = paths.len();
                        let est = text.len() / 4;
                        self.select_and_copy_packed_context(ctx, text, paths);
                        self.notify(
                            format!(
                                "Fix Mode kept active! Copied {count} @@PACK file(s) (~{est} tok) for AI."
                            ),
                            false,
                        );
                    }
                    Err(e) => self.notify(format!("@@PACK failed: {e}"), true),
                },
                BgEvent::PatchApplied {
                    result,
                    history,
                    silent_auto_apply,
                    executed_doc,
                    remaining_doc,
                    remapped_fix_targets,
                } => {
                    self.applying_patch = false;
                    self.history_records = history;
                    self.active_transfer_control = None;
                    self.active_download = None;
                    self.download_paused = false;
                    self.terminal_active_cmd = None;
                    self.terminal_stdin_tx = None;
                    self.terminal_timeout_warning = None;
                    self.oversize_prompt = None;
                    self.archive_password_prompt = None;
                    match *result {
                        Ok(report) => {
                            if report.applied_count > 0 {
                                self.config.total_patches_applied =
                                    self.config.total_patches_applied.saturating_add(1);
                                self.config.total_tokens_saved = self
                                    .config
                                    .total_tokens_saved
                                    .saturating_add(report.tokens_saved_est);
                                let _ = self.config.save();
                            }
                            let packed_res = report.packed_context.clone();
                            if let Some(snap) = report.backup {
                                self.last_backup = Some(snap);
                            }
                            if self.config.clear_clipboard_after_apply
                                && remaining_doc.is_none()
                                && packed_res.is_none()
                            {
                                let _ = self.set_clipboard_text("");
                            }
                            self.last_apply_errors = report.errors.clone();
                            if report.errors.is_empty() {
                                self.request_taskbar_attention(ctx);
                                self.excluded_patch_indices.clear();
                                self.patch_filter.clear();
                                self.patch_errors_only = false;
                                self.files_loaded = false;

                                let had_packed = packed_res.is_some();
                                if let Some((packed_text, packed_paths)) = packed_res {
                                    self.select_and_copy_packed_context(
                                        ctx,
                                        packed_text,
                                        packed_paths,
                                    );
                                }

                                if let Some(rem_doc) =
                                    remaining_doc.filter(|d| !d.operations.is_empty())
                                {
                                    let rem_count = rem_doc.operations.len();
                                    let rem_raw = parser::serialize_patch(&rem_doc);
                                    let rem_plan = applier::build_plan(
                                        &rem_doc,
                                        &self.project_root,
                                        &self.config,
                                    );
                                    self.raw_input = rem_raw;
                                    self.current_doc = Some(rem_doc);
                                    self.current_plan = Some(rem_plan);
                                    self.active_fix_targets = remapped_fix_targets;
                                    let pack_suffix = if had_packed {
                                        " Requested context copied to clipboard."
                                    } else {
                                        ""
                                    };
                                    self.notify(
                                        format!(
                                            "Applied {} operation(s)! {rem_count} skipped operation(s) kept in queue.{pack_suffix}",
                                            report.applied_count
                                        ),
                                        false,
                                    );
                                } else {
                                    if !had_packed {
                                        self.notify(
                                            format!(
                                                "Applied {} operation(s) successfully!",
                                                report.applied_count
                                            ),
                                            false,
                                        );
                                    }
                                    self.raw_input.clear();
                                    self.current_doc = None;
                                    self.active_fix_targets.clear();
                                    self.current_plan = None;
                                }
                            } else {
                                self.files_loaded = false;
                                if let Some((packed_text, packed_paths)) = packed_res {
                                    self.select_and_copy_packed_context(
                                        ctx,
                                        packed_text,
                                        packed_paths,
                                    );
                                }
                                // Remove already-succeeded ops from the queue so mixed @@EDIT + @@RUN patches never re-apply completed edits.
                                let mut leftover_note = String::new();
                                if !report.succeeded_indices.is_empty() {
                                    if let Some(exec_doc) = executed_doc {
                                        let done: HashSet<usize> =
                                            report.succeeded_indices.iter().copied().collect();
                                        let mut leftover_ops: Vec<PatchOp> = exec_doc
                                            .operations
                                            .into_iter()
                                            .enumerate()
                                            .filter_map(|(i, op)| {
                                                (!done.contains(&i)).then_some(op)
                                            })
                                            .collect();
                                        if let Some(rem) = remaining_doc {
                                            leftover_ops.extend(rem.operations);
                                        }
                                        self.excluded_patch_indices.clear();
                                        self.active_fix_targets.clear();
                                        self.patch_errors_only = false;
                                        if leftover_ops.is_empty() {
                                            self.raw_input.clear();
                                            self.current_doc = None;
                                            self.current_plan = None;
                                        } else {
                                            let rem_count = leftover_ops.len();
                                            let next_doc = PatchDocument {
                                                operations: leftover_ops,
                                                warnings: Vec::new(),
                                            };
                                            let next_raw = parser::serialize_patch(&next_doc);
                                            let next_plan = applier::build_plan(
                                                &next_doc,
                                                &self.project_root,
                                                &self.config,
                                            );
                                            self.raw_input = next_raw;
                                            self.current_doc = Some(next_doc);
                                            self.current_plan = Some(next_plan);
                                            leftover_note = format!(
                                                " (removed {} applied op(s); {} failed, {} pending — {rem_count} left in queue)",
                                                report.succeeded_indices.len(),
                                                report.failed_indices.len(),
                                                report.pending_indices.len()
                                            );
                                        }
                                    }
                                }
                                if silent_auto_apply || self.config.focus_window_on_detect {
                                    focus_app_window(ctx, self.config.always_on_top);
                                }
                                self.notify(
                                    format!(
                                        "Applied {} ops with {} error(s){leftover_note}: {}",
                                        report.applied_count,
                                        report.errors.len(),
                                        report.errors.join("; ")
                                    ),
                                    true,
                                );
                                self.request_taskbar_attention(ctx);
                            }
                        }
                        Err(e) => {
                            if silent_auto_apply || self.config.focus_window_on_detect {
                                focus_app_window(ctx, self.config.always_on_top);
                            }
                            self.notify(e, true);
                        }
                    }
                }
                BgEvent::ApplyLive(ev) => match ev {
                    ApplyLiveEvent::DownloadProgress(prog) => {
                        self.active_download = Some(prog);
                    }
                    ApplyLiveEvent::CommandStarted {
                        command,
                        shell_label,
                        cwd,
                    } => {
                        let first = command
                            .lines()
                            .next()
                            .unwrap_or(&command)
                            .trim()
                            .to_string();
                        self.terminal_active_cmd = Some(first);
                        if !self.terminal_lines.is_empty() {
                            self.push_terminal_line(String::new(), TerminalLineKind::System);
                        }
                        self.push_terminal_line(
                            format!("── [{shell_label}] {cwd} ──"),
                            TerminalLineKind::System,
                        );
                        for line in command.lines() {
                            self.push_terminal_line(format!("$ {line}"), TerminalLineKind::Command);
                        }
                    }
                    ApplyLiveEvent::CommandOutput(chunk) => {
                        self.push_terminal_chunk(chunk);
                    }
                    ApplyLiveEvent::CommandFinished {
                        exit_code,
                        success,
                        timed_out,
                        cancelled,
                        duration_ms,
                    } => {
                        self.terminal_active_cmd = None;
                        self.terminal_stdin_tx = None;
                        self.terminal_timeout_warning = None;
                        let (msg, kind, _) = format_command_exit(
                            exit_code,
                            success,
                            timed_out,
                            cancelled,
                            duration_ms,
                        );
                        self.push_terminal_line(msg, kind);
                    }
                    ApplyLiveEvent::CommandTimeoutReached {
                        command,
                        elapsed_secs,
                    } => {
                        self.terminal_timeout_warning = Some(TimeoutWarningState {
                            command,
                            elapsed_secs,
                        });
                        self.notify(
                            format!(
                                "Command has been running for {elapsed_secs}s — open Terminal to stop it if it appears stuck."
                            ),
                            false,
                        );
                        self.request_taskbar_attention(ctx);
                    }
                    ApplyLiveEvent::CommandStdinReady(tx) => {
                        self.terminal_stdin_tx = Some(tx);
                    }
                    ApplyLiveEvent::OversizeDownloadPrompt {
                        url,
                        size_bytes,
                        limit_bytes,
                        reply_tx,
                    } => {
                        self.oversize_prompt = Some(OversizePromptState {
                            url,
                            size_bytes,
                            limit_bytes,
                            reply_tx,
                        });
                        focus_app_window(ctx, self.config.always_on_top);
                        self.request_taskbar_attention(ctx);
                    }
                    ApplyLiveEvent::ArchivePasswordPrompt {
                        archive_name,
                        error_msg,
                        reply_tx,
                    } => {
                        self.archive_password_prompt = Some(PasswordPromptState {
                            archive_name,
                            error_msg,
                            draft: String::new(),
                            show_password: false,
                            reply_tx,
                        });
                        focus_app_window(ctx, self.config.always_on_top);
                        self.request_taskbar_attention(ctx);
                    }
                },
                BgEvent::ProxyTested(res) => {
                    self.testing_proxy = false;
                    match res {
                        Ok(msg) => {
                            self.proxy_test_status = Some((msg.clone(), false));
                            self.notify(msg, false);
                        }
                        Err(e) => {
                            self.proxy_test_status = Some((e.clone(), true));
                            self.notify(e, true);
                        }
                    }
                }
                BgEvent::TerminalOutput(chunk) => {
                    self.push_terminal_chunk(chunk);
                }
                BgEvent::TerminalTimeoutReached {
                    command,
                    elapsed_secs,
                } => {
                    self.terminal_timeout_warning = Some(TimeoutWarningState {
                        command,
                        elapsed_secs,
                    });
                    self.notify(
                        format!(
                            "Command has been running for {elapsed_secs}s — click Stop Process if it appears stuck."
                        ),
                        false,
                    );
                    self.request_taskbar_attention(ctx);
                }
                BgEvent::TerminalFinished { result } => {
                    self.terminal_running = false;
                    self.terminal_cancel = None;
                    self.terminal_active_cmd = None;
                    self.terminal_stdin_tx = None;
                    self.terminal_timeout_warning = None;
                    self.files_loaded = false;
                    let mut should_continue = false;
                    match result {
                        Ok(res) => {
                            should_continue = res.success;
                            let (msg, kind, is_err) = format_command_exit(
                                res.exit_code,
                                res.success,
                                res.timed_out,
                                res.cancelled,
                                res.duration_ms,
                            );
                            self.push_terminal_line(msg.clone(), kind);
                            if is_err {
                                self.notify(msg, true);
                            }
                        }
                        Err(e) => {
                            self.push_terminal_line(
                                format!("[ERROR] {e}"),
                                TerminalLineKind::Error,
                            );
                            self.notify(e, true);
                        }
                    }

                    if should_continue && !self.terminal_cmd_queue.is_empty() {
                        if let Some(next_cmd) = self.terminal_cmd_queue.pop_front() {
                            self.start_single_terminal_command(next_cmd, ctx.clone());
                        }
                    } else if !self.terminal_cmd_queue.is_empty() {
                        let skipped = self.terminal_cmd_queue.len();
                        self.terminal_cmd_queue.clear();
                        self.push_terminal_line(
                            format!("[STOPPED] Skipped {skipped} remaining queued command(s)."),
                            TerminalLineKind::System,
                        );
                    }
                    if !should_continue || self.terminal_cmd_queue.is_empty() {
                        self.request_taskbar_attention(ctx);
                    }
                }
                BgEvent::HistoryOpFinished {
                    result,
                    history,
                    clear_last_backup,
                    refresh_files,
                    reapply_err,
                } => {
                    self.running_history_op = false;
                    self.archive_password_prompt = None;
                    self.history_dirty = false;
                    self.history_records = history;
                    if clear_last_backup {
                        self.last_backup = None;
                    }
                    if refresh_files {
                        self.files_loaded = false;
                    }
                    if let Some(err_dialog) = reapply_err {
                        self.reapply_error_dialog = Some(err_dialog);
                    }
                    match result {
                        Ok(msg) if !msg.is_empty() => self.notify(msg, false),
                        Err(e) => self.notify(e, true),
                        _ => {}
                    }
                }
                BgEvent::HistoryLoaded {
                    generation,
                    records,
                } => {
                    if generation == self.history_generation {
                        self.loading_history = false;
                        self.history_dirty = false;
                        let prev_loaded: std::collections::HashMap<String, BackupRecord> = self
                            .history_records
                            .drain(..)
                            .filter(|r| r.manifest.details_loaded)
                            .map(|r| (r.manifest.id.clone(), r))
                            .collect();
                        self.history_records = records
                            .into_iter()
                            .map(|mut rec| {
                                if let Some(cached) = prev_loaded.get(&rec.manifest.id) {
                                    rec.manifest.raw_patch = cached.manifest.raw_patch.clone();
                                    rec.manifest.operations = cached.manifest.operations.clone();
                                    rec.manifest.details_loaded = true;
                                }
                                rec
                            })
                            .collect();
                    }
                }
                BgEvent::HistoryDetailsLoaded { id, result } => {
                    if self.loading_history_details_id.as_deref() == Some(id.as_str()) {
                        self.loading_history_details_id = None;
                    }
                    match result {
                        Ok(full_rec) => {
                            if let Some(slot) = self
                                .history_records
                                .iter_mut()
                                .find(|r| r.manifest.id == id)
                            {
                                *slot = full_rec;
                            }
                        }
                        Err(e) => {
                            self.notify(format!("Failed loading snapshot details: {e}"), true)
                        }
                    }
                }
            }
        }
    }

    pub(super) fn notify(&mut self, msg: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: msg.into(),
            is_error,
            created: Instant::now(),
        });
    }

    pub(super) fn save_config(&mut self) {
        if let Err(e) = self.config.save_for_project(&self.project_root) {
            self.notify(format!("Config save failed: {e}"), true);
        }
    }

    pub(super) fn spawn_refresh_history(&mut self, ctx: egui::Context) {
        self.history_generation = self.history_generation.wrapping_add(1);
        let generation = self.history_generation;
        self.loading_history = true;
        self.history_dirty = false;
        let cfg = self.config.clone();
        let root = self.project_root.clone();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let records =
                backup::list_snapshots_for_project(&cfg, &root, !cfg.history_current_project_only);
            let _ = tx.send(BgEvent::HistoryLoaded {
                generation,
                records,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn spawn_load_history_details(
        &mut self,
        mut record: BackupRecord,
        ctx: egui::Context,
    ) {
        let id = record.manifest.id.clone();
        if self.loading_history_details_id.as_deref() == Some(id.as_str()) {
            return;
        }
        self.loading_history_details_id = Some(id.clone());
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result = backup::ensure_snapshot_details(&mut record).map(|()| record);
            let _ = tx.send(BgEvent::HistoryDetailsLoaded { id, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn sync_ignore_texts(&mut self) {
        self.ignore_folders_text = self.config.pack_ignore_folders.join(", ");
        self.ignore_files_text = self.config.pack_ignore_file_patterns.join(", ");
    }

    pub(super) fn migrate_storage_location(&mut self, new_loc: StorageLocation) {
        match self.config.migrate_storage(new_loc, &self.project_root) {
            Ok(msg) => {
                self.history_records.clear();
                self.history_dirty = true;
                self.selected_history_ids.clear();
                self.expanded_snapshot_id = None;
                self.last_backup = None;
                self.notify(msg, false);
            }
            Err(e) => self.notify(e, true),
        }
    }

    pub(super) fn open_clone_dialog(&mut self, ctx: egui::Context) {
        self.show_recent_projects = false;
        self.show_clone_dialog = true;
        self.clone_error = None;
        if !self.clone_parent_dir.is_dir() {
            self.clone_parent_dir = self
                .project_root
                .parent()
                .filter(|p| p.is_dir())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| self.project_root.clone());
        }
        if self.git_available.is_none() {
            self.spawn_check_git(ctx);
        }
    }

    pub(super) fn spawn_check_git(&mut self, ctx: egui::Context) {
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let ok = git::is_git_installed();
            let _ = tx.send(BgEvent::GitChecked(ok));
            ctx.request_repaint();
        });
    }

    pub(super) fn spawn_clone_repo(&mut self, req: CloneRequest, ctx: egui::Context) {
        if self.cloning_in_progress {
            return;
        }
        self.cloning_in_progress = true;
        self.clone_error = None;
        let tx = self.bg_tx.clone();
        let proxy = self.config.proxy.clone();
        std::thread::spawn(move || {
            let res = git::clone_repository(&req, &proxy);
            let _ = tx.send(BgEvent::RepoCloned(res));
            ctx.request_repaint();
        });
    }

    pub(super) fn spawn_test_proxy(&mut self, ctx: egui::Context) {
        if self.testing_proxy {
            return;
        }
        self.testing_proxy = true;
        self.proxy_test_status = Some(("Testing connection...".into(), false));
        let proxy = self.config.proxy.clone();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let res = net::test_proxy_connection(&proxy);
            let _ = tx.send(BgEvent::ProxyTested(res));
            ctx.request_repaint();
        });
    }

    pub(super) fn spawn_manual_terminal_command(&mut self, command: String, ctx: egui::Context) {
        let cleaned = strip_leading_run_directive(&command);
        if self.terminal_running || self.applying_patch || cleaned.trim().is_empty() {
            return;
        }
        self.record_terminal_history(&cleaned);
        let cmds = split_terminal_commands(&cleaned);
        self.terminal_cmd_queue.clear();
        let mut iter = cmds.into_iter();
        let Some(first) = iter.next() else {
            return;
        };
        for rest in iter {
            self.terminal_cmd_queue.push_back(rest);
        }
        self.start_single_terminal_command(first, ctx);
    }

    fn start_single_terminal_command(&mut self, command: String, ctx: egui::Context) {
        let shell = match self.terminal_shell {
            ShellKind::Cmd => CommandShell::Cmd,
            ShellKind::PowerShell | ShellKind::Auto => CommandShell::PowerShell,
        };
        let sh_label = runner::resolve_shell_label(shell, self.config.default_shell);
        if !self.terminal_lines.is_empty() {
            self.push_terminal_line(String::new(), TerminalLineKind::System);
        }
        self.push_terminal_line(
            format!("── [{sh_label}] {} ──", self.project_root.display()),
            TerminalLineKind::System,
        );
        self.push_terminal_line(format!("$ {command}"), TerminalLineKind::Command);

        let cancel = Arc::new(AtomicBool::new(false));
        let (stdin_tx, stdin_rx) = mpsc::channel::<String>();
        self.terminal_running = true;
        self.terminal_cancel = Some(cancel.clone());
        self.terminal_active_cmd = Some(command.clone());
        self.terminal_stdin_tx = Some(stdin_tx);
        self.terminal_timeout_warning = None;

        let run_cfg = CommandRunConfig {
            command: command.clone(),
            shell,
            default_shell: self.config.default_shell,
            cwd: self.project_root.clone(),
            timeout_secs: self.config.command_timeout_secs,
            auto_kill_on_timeout: self.config.auto_kill_on_timeout,
            proxy: self.config.proxy.clone(),
        };
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let tx_out = tx.clone();
            let ctx_out = ctx.clone();
            let tx_to = tx.clone();
            let ctx_to = ctx.clone();
            let cmd_for_to = command.clone();
            let res = runner::execute_command(
                &run_cfg,
                &cancel,
                Some(stdin_rx),
                move |chunk| {
                    let _ = tx_out.send(BgEvent::TerminalOutput(chunk));
                    ctx_out.request_repaint();
                },
                move |elapsed_secs| {
                    let _ = tx_to.send(BgEvent::TerminalTimeoutReached {
                        command: cmd_for_to.clone(),
                        elapsed_secs,
                    });
                    ctx_to.request_repaint();
                },
            );
            let _ = tx.send(BgEvent::TerminalFinished { result: res });
            ctx.request_repaint();
        });
    }

    pub(super) fn send_terminal_stdin_line(&mut self, line: String) {
        if let Some(tx) = &self.terminal_stdin_tx {
            if tx.send(line.clone()).is_ok() {
                self.push_terminal_line(format!("> {line}"), TerminalLineKind::Command);
            } else {
                self.notify("Running process is not accepting stdin input.", true);
            }
        }
    }

    pub(super) fn run_terminal_command_as_admin(&mut self, command: String) {
        self.record_terminal_history(&command);
        let shell = match self.terminal_shell {
            ShellKind::Cmd => CommandShell::Cmd,
            ShellKind::PowerShell | ShellKind::Auto => CommandShell::PowerShell,
        };
        let sh_label = runner::resolve_shell_label(shell, self.config.default_shell);
        if !self.terminal_lines.is_empty() {
            self.push_terminal_line(String::new(), TerminalLineKind::System);
        }
        self.push_terminal_line(
            format!(
                "── [{sh_label} ADMIN (UAC)] {} ──",
                self.project_root.display()
            ),
            TerminalLineKind::System,
        );
        self.push_terminal_line(format!("$ {command}"), TerminalLineKind::Command);
        match runner::run_command_as_admin(
            &command,
            shell,
            self.config.default_shell,
            &self.project_root,
        ) {
            Ok(msg) => {
                self.push_terminal_line(format!("[OK] {msg}"), TerminalLineKind::Success);
                self.notify(msg, false);
            }
            Err(e) => {
                self.push_terminal_line(format!("[ERROR] {e}"), TerminalLineKind::Error);
                self.notify(e, true);
            }
        }
    }

    pub(super) fn cancel_active_execution(&mut self) {
        if let Some(ctrl) = &self.active_transfer_control {
            ctrl.cancel();
            self.download_paused = false;
        }
        if let Some(flag) = &self.terminal_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        self.terminal_cmd_queue.clear();
    }

    pub(super) fn undo_last_backup_async(&mut self, ctx: egui::Context) {
        let Some(last) = self.last_backup.clone() else {
            return;
        };
        if self.applying_patch || self.running_history_op {
            return;
        }
        self.spawn_history_worker(
            ctx,
            true,
            true,
            move |_, _| match backup::restore_snapshot(&last) {
                Ok(n) => (Ok(format!("Restored {n} item(s) from backup!")), None),
                Err(e) => (Err(e), None),
            },
        );
    }

    pub(super) fn toggle_download_pause(&mut self) {
        if let Some(ctrl) = &self.active_transfer_control {
            let next = !self.download_paused;
            self.download_paused = next;
            ctrl.set_paused(next);
        }
    }

    /// Runs History re-apply off the UI thread while supporting the interactive ZIP password modal.
    pub(super) fn spawn_reapply_worker(&mut self, ctx: egui::Context, mut list: Vec<BackupRecord>) {
        if self.running_history_op || list.is_empty() {
            return;
        }
        list.sort_by(|a, b| {
            a.manifest
                .timestamp_secs
                .cmp(&b.manifest.timestamp_secs)
                .then_with(|| a.manifest.id.cmp(&b.manifest.id))
        });
        self.running_history_op = true;
        let cfg = self.config.clone();
        let root = self.project_root.clone();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let total = list.len();
            let mut ok_snaps = 0usize;
            let mut ok_ops = 0usize;
            let mut failed: Option<(String, String)> = None;

            for rec in &list {
                let tx_pw = tx.clone();
                let ctx_pw = ctx.clone();
                let res = applier::reapply_snapshot_with_password(
                    rec,
                    &cfg,
                    move |archive_name, error_msg| {
                        let (reply_tx, reply_rx) = mpsc::channel();
                        let _ =
                            tx_pw.send(BgEvent::ApplyLive(ApplyLiveEvent::ArchivePasswordPrompt {
                                archive_name: archive_name.to_string(),
                                error_msg: error_msg.map(String::from),
                                reply_tx,
                            }));
                        ctx_pw.request_repaint();
                        reply_rx.recv().ok().flatten()
                    },
                );
                match res {
                    Ok(n) => {
                        ok_snaps += 1;
                        ok_ops += n;
                    }
                    Err(e) => {
                        let msg = if total == 1 {
                            e
                        } else {
                            format!(
                                "Re-applied {ok_snaps}/{total} snapshot(s), then stopped on '{}':\n\n{e}",
                                rec.manifest.summary
                            )
                        };
                        failed = Some((msg, rec.manifest.raw_patch.clone()));
                        break;
                    }
                }
            }

            let history =
                backup::list_snapshots_for_project(&cfg, &root, !cfg.history_current_project_only);
            let (result, reapply_err) = if let Some(err_pair) = failed {
                (Ok(String::new()), Some(err_pair))
            } else if total == 1 {
                (
                    Ok(format!(
                        "Re-applied snapshot {} ({ok_ops} operation(s))!",
                        list[0].manifest.id
                    )),
                    None,
                )
            } else {
                (
                    Ok(format!(
                        "Re-applied {ok_snaps} snapshot(s) ({ok_ops} operation(s))!"
                    )),
                    None,
                )
            };
            let _ = tx.send(BgEvent::HistoryOpFinished {
                result,
                history,
                clear_last_backup: false,
                refresh_files: true,
                reapply_err,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn spawn_history_worker<F>(
        &mut self,
        ctx: egui::Context,
        clear_last_backup: bool,
        refresh_files: bool,
        task: F,
    ) where
        F: FnOnce(&AppConfig, &PathBuf) -> (Result<String, String>, Option<(String, String)>)
            + Send
            + 'static,
    {
        if self.running_history_op {
            return;
        }
        self.running_history_op = true;
        let cfg = self.config.clone();
        let root = self.project_root.clone();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let (result, reapply_err) = task(&cfg, &root);
            let history =
                backup::list_snapshots_for_project(&cfg, &root, !cfg.history_current_project_only);
            let _ = tx.send(BgEvent::HistoryOpFinished {
                result,
                history,
                clear_last_backup,
                refresh_files,
                reapply_err,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn record_terminal_history(&mut self, cmd: &str) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.terminal_cmd_history.last().map(|s| s.as_str()) != Some(trimmed) {
            self.terminal_cmd_history.push(trimmed.to_string());
            if self.terminal_cmd_history.len() > 100 {
                let drop_n = self.terminal_cmd_history.len() - 100;
                self.terminal_cmd_history.drain(0..drop_n);
            }
        }
        self.terminal_history_cursor = None;
        self.terminal_history_draft.clear();
    }

    fn push_terminal_line(&mut self, text: String, kind: TerminalLineKind) {
        self.push_terminal_line_with_spans(text, kind, Vec::new());
    }

    fn push_terminal_line_with_spans(
        &mut self,
        text: String,
        kind: TerminalLineKind,
        spans: Vec<TerminalSpan>,
    ) {
        const MAX_TERMINAL_LINES: usize = 4_000;
        self.terminal_lines
            .push(TerminalLogLine { text, kind, spans });
        if self.terminal_lines.len() > MAX_TERMINAL_LINES {
            let drop_n = self.terminal_lines.len() - MAX_TERMINAL_LINES;
            self.terminal_lines.drain(0..drop_n);
        }
        self.terminal_rev = self.terminal_rev.wrapping_add(1);
    }

    pub(super) fn clear_terminal_lines(&mut self) {
        self.terminal_lines.clear();
        self.terminal_rev = self.terminal_rev.wrapping_add(1);
        self.cached_terminal_text.clear();
        self.cached_terminal_rev = self.terminal_rev;
        self.terminal_auto_scroll = true;
    }

    pub(super) fn ensure_terminal_text_cache(&mut self) {
        if self.cached_terminal_rev != self.terminal_rev {
            self.cached_terminal_text = self
                .terminal_lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            self.cached_terminal_rev = self.terminal_rev;
        }
    }

    fn push_terminal_chunk(&mut self, chunk: CommandOutputChunk) {
        let kind = if chunk.is_stderr {
            TerminalLineKind::Stderr
        } else {
            TerminalLineKind::Stdout
        };
        let trimmed = chunk.text.strip_suffix('\n').unwrap_or(&chunk.text);
        for raw_line in trimmed.split('\n') {
            // Keep final segment after carriage-return progress updates (e.g. git/cargo progress bars)
            let effective = raw_line
                .rsplit('\r')
                .find(|seg| !seg.is_empty())
                .unwrap_or("");
            let (clean, spans) = ansi::parse_ansi_line(effective);
            self.push_terminal_line_with_spans(clean, kind, spans);
        }
    }

    pub(super) fn collect_terminal_text(&self) -> String {
        self.terminal_lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn request_taskbar_attention(&self, ctx: &egui::Context) {
        if self.config.flash_taskbar_on_events {
            flash_taskbar_if_background(ctx);
        }
    }

    pub(super) fn has_terminal_error(&self) -> bool {
        self.terminal_lines.iter().any(|l| {
            l.kind == TerminalLineKind::Error
                && (l.text.starts_with("[FAIL]")
                    || l.text.starts_with("[TIMEOUT]")
                    || l.text.starts_with("[CANCELLED]")
                    || l.text.starts_with("[ERROR]"))
        })
    }

    /// Returns only the most recent command block (header + command + output + exit line).
    pub(super) fn collect_last_terminal_run(&self) -> Option<String> {
        if self.terminal_lines.is_empty() {
            return None;
        }
        let start = self
            .terminal_lines
            .iter()
            .rposition(|l| l.kind == TerminalLineKind::System && l.text.starts_with("── ["))
            .unwrap_or(0);
        Some(
            self.terminal_lines[start..]
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    /// Returns only the most recent failed command block (without earlier successful commands).
    pub(super) fn collect_last_terminal_error(&self) -> Option<String> {
        let end = self.terminal_lines.iter().rposition(|l| {
            l.kind == TerminalLineKind::Error
                && (l.text.starts_with("[FAIL]")
                    || l.text.starts_with("[TIMEOUT]")
                    || l.text.starts_with("[CANCELLED]")
                    || l.text.starts_with("[ERROR]"))
        })?;
        let start = self.terminal_lines[..=end]
            .iter()
            .rposition(|l| l.kind == TerminalLineKind::System && l.text.starts_with("── ["))
            .unwrap_or(0);
        Some(
            self.terminal_lines[start..=end]
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    fn apply_pending_pack_selection(&mut self) {
        if self.pending_pack_select_paths.is_empty() {
            return;
        }
        let wanted: HashSet<String> = self
            .pending_pack_select_paths
            .iter()
            .map(|s| s.replace('\\', "/").to_lowercase())
            .collect();
        for f in &mut self.project_files {
            if wanted.contains(&f.rel_path.replace('\\', "/").to_lowercase()) {
                f.selected = true;
            }
        }
        self.pending_pack_select_paths.clear();
    }

    fn select_and_copy_packed_context(
        &mut self,
        ctx: &egui::Context,
        text: String,
        paths: Vec<String>,
    ) {
        let count = paths.len();
        let est_tokens = text.len() / 4;
        self.pending_pack_select_paths = paths;
        if self.files_loaded {
            self.apply_pending_pack_selection();
        } else if !self.scanning_files {
            self.spawn_scan_project_files(ctx.clone());
        }
        if self.set_clipboard_text(&text) {
            self.notify(
                format!(
                    "Selected {count} file(s) in Context Pack & copied (~{est_tokens} tokens) for AI!"
                ),
                false,
            );
        }
    }

    pub(super) fn switch_project_root(&mut self, new_root: PathBuf, is_exe_dir: bool) {
        if self.applying_patch || self.terminal_running {
            self.notify(
                "Please wait for the active patch or Terminal command to finish.",
                true,
            );
            return;
        }
        self.project_root = new_root;
        self.show_recent_projects = false;
        self.recent_projects_filter.clear();
        self.config.last_project_dir = if is_exe_dir {
            None
        } else {
            Some(self.project_root.to_string_lossy().to_string())
        };
        self.config.record_recent_project(&self.project_root);
        let _ = self.config.save();

        let loaded_profile = self.config.load_project_profile(&self.project_root);
        self.file_filter = self.config.pack_last_filter.clone();
        self.sync_ignore_texts();
        self.active_fix_targets.clear();
        self.queued_patches.clear();
        self.show_patch_queue = false;
        self.collapsed_pack_folders.clear();
        self.selected_history_ids.clear();
        self.expanded_snapshot_id = None;
        self.files_loaded = false;
        self.history_records.clear();
        self.history_dirty = true;
        self.refresh_preview();

        let folder_name = self
            .project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project");
        if is_exe_dir {
            self.notify("Switched to EXE directory.", false);
        } else if loaded_profile {
            self.notify(
                format!("Switched to '{folder_name}' (saved profile loaded)."),
                false,
            );
        } else {
            self.notify(format!("Switched project to '{folder_name}'."), false);
        }
    }

    pub(super) fn get_clipboard_text(&mut self) -> Option<String> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()?.get_text().ok()
    }

    pub(super) fn set_clipboard_text(&mut self, text: &str) -> bool {
        // Retry with a fresh handle because Windows briefly locks the clipboard during watcher/history reads.
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(15));
                self.clipboard = arboard::Clipboard::new().ok();
            } else if self.clipboard.is_none() {
                self.clipboard = arboard::Clipboard::new().ok();
            }
            if let Some(cb) = self.clipboard.as_mut() {
                if cb.set_text(text.to_string()).is_ok() {
                    self.last_clipboard_seen = text.to_string();
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn copy_error_context_for_ai(
        &mut self,
        op_idx: usize,
        rel_path: &str,
        err_msg: &str,
    ) {
        let total_blocks = self
            .current_doc
            .as_ref()
            .and_then(|d| d.operations.get(op_idx))
            .map(|op| match op {
                PatchOp::EditFile { blocks, .. } => blocks.len(),
                _ => 1,
            })
            .unwrap_or(1);

        let other_valid_ops = self
            .current_plan
            .as_ref()
            .map(|pl| {
                pl.previews
                    .iter()
                    .enumerate()
                    .filter(|(i, item)| {
                        *i != op_idx && matches!(item.status, OpStatus::Ready { .. })
                    })
                    .count()
            })
            .unwrap_or(0);

        let current_op = self
            .current_doc
            .as_ref()
            .and_then(|d| d.operations.get(op_idx));
        let payload = applier::build_smart_error_context_for_fix(
            &self.project_root,
            rel_path,
            err_msg,
            total_blocks,
            other_valid_ops,
            current_op,
            self.current_doc.as_ref(),
            op_idx,
            &self.config,
        );
        let est_tokens = payload.len() / 4;

        let is_blocked = applier::op_is_blocked_by_settings(err_msg);
        let enable_fix_mode =
            !is_blocked && self.current_doc.is_some() && (other_valid_ops > 0 || total_blocks > 1);
        if enable_fix_mode {
            self.active_fix_targets = vec![FixTargetSpec {
                op_idx,
                path: rel_path.to_string(),
                failing_block_indices: applier::extract_failing_block_indices(err_msg),
            }];
        }

        if self.set_clipboard_text(&payload) {
            if enable_fix_mode {
                self.notify(
                    format!(
                        "Fix Mode ON for '{rel_path}' (~{est_tokens} tok copied)! Copy AI's reply to merge in-place."
                    ),
                    false,
                );
            } else {
                self.notify(
                    format!(
                        "Copied compact error context for '{rel_path}' (~{est_tokens} tokens)! Paste into AI chat."
                    ),
                    false,
                );
            }
        }
    }

    /// Copies compact error excerpts for ALL failing operations at once and enables Multi-Fix Mode
    pub(super) fn copy_all_errors_for_ai(&mut self) {
        let Some(plan) = &self.current_plan else {
            return;
        };

        let mut targets = Vec::new();
        let mut failed_items = Vec::new();
        let mut valid_count = 0usize;

        for (idx, item) in plan.previews.iter().enumerate() {
            match &item.status {
                OpStatus::Error(err) => {
                    let target_path = self
                        .current_doc
                        .as_ref()
                        .and_then(|d| d.operations.get(idx))
                        .map(|op| match op {
                            PatchOp::NewFile { path, .. }
                            | PatchOp::EditFile { path, .. }
                            | PatchOp::Delete { path } => path.clone(),
                            PatchOp::Move { to, .. }
                            | PatchOp::Copy { to, .. }
                            | PatchOp::Download { to, .. }
                            | PatchOp::Archive { to, .. }
                            | PatchOp::Extract { to, .. } => to.clone(),
                            PatchOp::RunCommand { command, .. } => {
                                command.lines().next().unwrap_or("").trim().to_string()
                            }
                            PatchOp::PackRequest { .. } => "@@pack".into(),
                        })
                        .unwrap_or_else(|| item.title.clone());
                    let total_blocks = self
                        .current_doc
                        .as_ref()
                        .and_then(|d| d.operations.get(idx))
                        .map(|op| match op {
                            PatchOp::EditFile { blocks, .. } => blocks.len(),
                            _ => 1,
                        })
                        .unwrap_or(1);

                    let op_clone = self
                        .current_doc
                        .as_ref()
                        .and_then(|d| d.operations.get(idx))
                        .cloned();
                    if !applier::op_is_blocked_by_settings(err) {
                        targets.push(FixTargetSpec {
                            op_idx: idx,
                            path: target_path.clone(),
                            failing_block_indices: applier::extract_failing_block_indices(err),
                        });
                    }
                    failed_items.push((idx, target_path, err.clone(), total_blocks, op_clone));
                }
                OpStatus::Ready { .. } => {
                    valid_count += 1;
                }
            }
        }

        if targets.is_empty() {
            self.notify("No failing operations to copy.", true);
            return;
        }

        let payload = applier::build_multi_error_context_for_fix(
            &self.project_root,
            &failed_items,
            valid_count,
            self.current_doc.as_ref(),
            &self.config,
        );
        let est_tokens = payload.len() / 4;
        let count = targets.len();
        self.active_fix_targets = targets;

        if self.set_clipboard_text(&payload) {
            self.notify(
                format!(
                    "Multi-Fix Mode ON for {count} file(s) (~{est_tokens} tok copied)! Copy AI's reply to merge all in-place."
                ),
                false,
            );
        }
    }

    fn spawn_fix_mode_pack_request(&self, doc: PatchDocument, ctx: egui::Context) {
        let root = self.project_root.clone();
        let cfg = self.config.clone();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let mut combined = String::new();
            let mut all_paths = Vec::new();
            let mut first_err = None;
            for op in doc.operations {
                if let PatchOp::PackRequest {
                    items,
                    include_tree,
                    include_line_numbers,
                    outline_only,
                } = op
                {
                    match packer::pack_requested_context(
                        &root,
                        &items,
                        include_tree,
                        include_line_numbers,
                        outline_only,
                        &cfg,
                    ) {
                        Ok((txt, paths, _)) => {
                            if !combined.is_empty() {
                                combined.push('\n');
                            }
                            combined.push_str(&txt);
                            for p in paths {
                                if !all_paths
                                    .iter()
                                    .any(|x: &String| x.eq_ignore_ascii_case(&p))
                                {
                                    all_paths.push(p);
                                }
                            }
                        }
                        Err(e) => {
                            first_err = Some(e);
                            break;
                        }
                    }
                }
            }
            let res = match first_err {
                Some(e) => Err(e),
                None => Ok((combined, all_paths)),
            };
            let _ = tx.send(BgEvent::FixModePackReady(res));
            ctx.request_repaint();
        });
    }

    /// Loads an incoming patch normally, or merges it surgically in-place when Fix Mode matches failing target(s)
    fn load_or_merge_incoming_patch(
        &mut self,
        txt: String,
        ctx: &egui::Context,
    ) -> Result<String, String> {
        let incoming_doc =
            parser::parse_patch(&txt, self.config.block_lazy_placeholders).map_err(|err| {
                self.raw_input = txt.clone();
                self.current_doc = None;
                self.current_plan = None;
                self.active_fix_targets.clear();
                self.excluded_patch_indices.clear();
                self.patch_errors_only = false;
                self.parse_error_line = Some(err.line);
                self.parse_error_report = Some(parser::build_parse_error_report(&txt, &err));
                self.parse_error = Some(err.to_string());
                "Invalid @@ patch syntax. See error details below.".to_string()
            })?;

        if incoming_doc.operations.is_empty() {
            return Err("Clipboard does not contain any valid @@ patch commands.".into());
        }

        if !self.active_fix_targets.is_empty() {
            // Read-only @@PACK replies during Fix Mode copy context WITHOUT replacing or clearing the waiting patch.
            let is_pack_only = incoming_doc
                .operations
                .iter()
                .all(|op| matches!(op, PatchOp::PackRequest { .. }));
            if is_pack_only {
                self.spawn_fix_mode_pack_request(incoming_doc, ctx.clone());
                return Ok("Fix Mode kept active — fulfilling @@PACK context request...".into());
            }

            if let Some(base_doc) = self.current_doc.as_ref() {
                if let Ok((merged_doc, remaining, summary)) = applier::merge_fixes_into_document(
                    base_doc,
                    &self.active_fix_targets,
                    &incoming_doc,
                ) {
                    let serialized = parser::serialize_patch(&merged_doc);
                    let plan = applier::build_plan(&merged_doc, &self.project_root, &self.config);
                    for t in &self.active_fix_targets {
                        if !remaining.iter().any(|r| r.op_idx == t.op_idx) {
                            self.excluded_patch_indices.remove(&t.op_idx);
                        }
                    }
                    self.raw_input = serialized;
                    self.parse_error = None;
                    self.parse_error_line = None;
                    self.parse_error_report = None;
                    self.current_doc = Some(merged_doc);
                    self.current_plan = Some(plan);
                    self.active_fix_targets = remaining;
                    return Ok(summary);
                }
            }
            // Incoming patch targets unrelated files — exit Fix Mode and load as a fresh patch
            self.active_fix_targets.clear();
        }

        // Preserve any previously loaded unapplied patch inside the draft queue so nothing is lost on accidental copy.
        let mut queued_note = "";
        if self.current_doc.is_some()
            && !self.raw_input.trim().is_empty()
            && self.raw_input.trim() != txt.trim()
            && self.queued_patches.last().map(|p| p.trim()) != Some(self.raw_input.trim())
        {
            self.queued_patches.push(self.raw_input.clone());
            if self.queued_patches.len() > 20 {
                let extra = self.queued_patches.len() - 20;
                self.queued_patches.drain(0..extra);
            }
            queued_note = " (previous patch saved in Queue)";
        }

        self.raw_input = txt;
        self.parse_error = None;
        self.parse_error_line = None;
        self.parse_error_report = None;
        self.excluded_patch_indices.clear();
        self.patch_errors_only = false;
        self.current_plan = Some(applier::build_plan(
            &incoming_doc,
            &self.project_root,
            &self.config,
        ));
        self.current_doc = Some(incoming_doc);
        Ok(format!("AI Patch loaded! Review & Apply.{queued_note}"))
    }

    pub(super) fn paste_patch_from_clipboard(&mut self, ctx: &egui::Context) {
        let Some(txt) = self.get_clipboard_text() else {
            self.notify("Could not read clipboard.", true);
            return;
        };
        if txt.trim().is_empty() {
            self.notify("Clipboard is empty.", true);
            return;
        }
        match self.load_or_merge_incoming_patch(txt, ctx) {
            Ok(msg) => self.notify(msg, false),
            Err(err) => self.notify(err, true),
        }
    }

    pub(super) fn restore_queued_patch(&mut self, idx: usize) {
        if idx >= self.queued_patches.len() || self.applying_patch {
            return;
        }
        let restored = self.queued_patches.remove(idx);
        if self.current_doc.is_some()
            && !self.raw_input.trim().is_empty()
            && self.raw_input.trim() != restored.trim()
        {
            self.queued_patches.push(self.raw_input.clone());
            if self.queued_patches.len() > 20 {
                let extra = self.queued_patches.len() - 20;
                self.queued_patches.drain(0..extra);
            }
        }
        self.raw_input = restored;
        self.refresh_preview();
        self.notify("Restored queued patch.", false);
    }

    pub(super) fn refresh_preview(&mut self) {
        self.excluded_patch_indices.clear();
        self.active_fix_targets.clear();
        if self.raw_input.trim().is_empty() {
            self.current_doc = None;
            self.current_plan = None;
            self.parse_error = None;
            self.parse_error_line = None;
            self.parse_error_report = None;
            return;
        }
        match parser::parse_patch(&self.raw_input, self.config.block_lazy_placeholders) {
            Ok(doc) => {
                self.parse_error = None;
                self.parse_error_line = None;
                self.parse_error_report = None;
                let plan = applier::build_plan(&doc, &self.project_root, &self.config);
                self.current_doc = Some(doc);
                self.current_plan = Some(plan);
            }
            Err(err) => {
                self.current_doc = None;
                self.current_plan = None;
                self.parse_error_line = Some(err.line);
                self.parse_error_report =
                    Some(parser::build_parse_error_report(&self.raw_input, &err));
                self.parse_error = Some(err.to_string());
            }
        }
    }

    /// Runs patch application strictly sequentially on a dedicated background thread (prevents UI freeze while guaranteeing exact operation order)
    pub(super) fn execute_current_plan(&mut self, ctx: egui::Context, silent_auto_apply: bool) {
        if self.applying_patch {
            return;
        }
        let Some(plan) = self.current_plan.clone() else {
            return;
        };

        let has_exclusions = !self.excluded_patch_indices.is_empty();
        let (filtered_plan, raw_patch, executed_doc, remaining_doc, remapped_fix_targets) =
            if has_exclusions {
                if let Some(doc) = &self.current_doc {
                    let (applied_doc, rem_doc, remapped_targets) =
                        applier::split_document_by_exclusions(
                            doc,
                            &self.excluded_patch_indices,
                            &self.active_fix_targets,
                        );
                    if applied_doc.operations.is_empty() {
                        self.notify("No operations selected to apply.", true);
                        return;
                    }
                    // Rebuild plan strictly from selected ops so excluded ops never leak via virtual_files
                    let rebuilt_plan =
                        applier::build_plan(&applied_doc, &self.project_root, &self.config);
                    let applied_raw = parser::serialize_patch(&applied_doc);
                    (
                        rebuilt_plan,
                        applied_raw,
                        Some(applied_doc),
                        rem_doc,
                        remapped_targets,
                    )
                } else {
                    let selected_previews: Vec<_> = plan
                        .previews
                        .into_iter()
                        .enumerate()
                        .filter(|(idx, _)| !self.excluded_patch_indices.contains(idx))
                        .map(|(_, item)| item)
                        .collect();
                    if selected_previews.is_empty() {
                        self.notify("No operations selected to apply.", true);
                        return;
                    }
                    let fp = PatchPlan {
                        has_errors: selected_previews
                            .iter()
                            .any(|item| matches!(item.status, OpStatus::Error(_))),
                        previews: selected_previews,
                        warnings: plan.warnings,
                    };
                    (fp, self.raw_input.clone(), None, None, Vec::new())
                }
            } else {
                if plan.previews.is_empty() {
                    self.notify("No operations selected to apply.", true);
                    return;
                }
                (
                    plan,
                    self.raw_input.clone(),
                    self.current_doc.clone(),
                    None,
                    Vec::new(),
                )
            };

        if filtered_plan.has_errors {
            self.notify(
                "Cannot apply patch: one or more selected operations have errors (or depend on an excluded operation).",
                true,
            );
            return;
        }

        if self.terminal_running && applier::plan_has_shell_commands(&filtered_plan) {
            self.notify(
                "A Terminal command is currently running — wait for it to finish or stop it before applying @@RUN.",
                true,
            );
            return;
        }

        let control = Arc::new(TransferControl::default());
        self.applying_patch = true;
        self.active_transfer_control = Some(control.clone());
        self.active_download = None;
        self.download_paused = false;
        self.last_apply_errors.clear();
        let root = self.project_root.clone();
        let cfg = self.config.clone();
        let tx = self.bg_tx.clone();

        std::thread::spawn(move || {
            let tx_live = tx.clone();
            let ctx_live = ctx.clone();
            let result = applier::apply_plan_with_callbacks(
                &filtered_plan,
                &raw_patch,
                &root,
                &cfg,
                &control,
                move |ev| {
                    let _ = tx_live.send(BgEvent::ApplyLive(ev));
                    ctx_live.request_repaint();
                },
            );
            let history =
                backup::list_snapshots_for_project(&cfg, &root, !cfg.history_current_project_only);
            let _ = tx.send(BgEvent::PatchApplied {
                result: Box::new(result),
                history,
                silent_auto_apply,
                executed_doc,
                remaining_doc,
                remapped_fix_targets,
            });
            ctx.request_repaint();
        });
    }

    fn poll_clipboard_if_enabled(&mut self, ctx: &egui::Context) {
        if !self.config.auto_watch_clipboard {
            return;
        }
        let interval = Duration::from_millis(self.config.clipboard_poll_ms.max(150));
        ctx.request_repaint_after(interval);

        // Pause clipboard ingestion while a patch is actively applying on the background worker
        if self.applying_patch || self.last_poll_time.elapsed() < interval {
            return;
        }
        self.last_poll_time = Instant::now();

        let Some(text) = self.get_clipboard_text() else {
            return;
        };
        if text == self.last_clipboard_seen || text.trim().is_empty() {
            return;
        }
        if let Some(internal) = theme::take_internal_copy(ctx) {
            if text == internal {
                self.last_clipboard_seen = text;
                return;
            }
        }
        self.last_clipboard_seen = text.clone();

        if parser::is_likely_patch(&text) {
            let had_fix_mode = !self.active_fix_targets.is_empty();
            let load_res = self.load_or_merge_incoming_patch(text, ctx);
            if had_fix_mode
                && !self.active_fix_targets.is_empty()
                && load_res
                    .as_ref()
                    .is_ok_and(|m| m.contains("@@PACK context request"))
            {
                return;
            }
            self.active_tab = ActiveTab::Patch;

            let has_shell = self
                .current_plan
                .as_ref()
                .is_some_and(applier::plan_has_shell_commands);
            let is_pack_only = self
                .current_plan
                .as_ref()
                .is_some_and(applier::plan_is_pack_only);
            let auto_exec_pack = is_pack_only && self.config.pack_auto_copy_requests;
            let can_auto_apply = (self.config.auto_apply_on_detect || auto_exec_pack)
                && load_res.is_ok()
                && !has_shell
                && self
                    .current_plan
                    .as_ref()
                    .is_some_and(|p| !p.has_errors && !p.previews.is_empty());

            if can_auto_apply {
                let silent = self.config.focus_only_on_error_when_auto_apply && !auto_exec_pack;
                if !silent && self.config.focus_window_on_detect {
                    focus_app_window(ctx, self.config.always_on_top);
                }
                self.execute_current_plan(ctx.clone(), silent);
                return;
            }

            if self.config.auto_apply_on_detect && has_shell && load_res.is_ok() {
                focus_app_window(ctx, self.config.always_on_top);
                self.notify(
                    "Patch contains @@RUN command(s) — Zero-Click paused for manual review & Apply.",
                    false,
                );
                return;
            }
            self.request_taskbar_attention(ctx);

            // Patch has errors or requires manual review
            let has_error = load_res.is_err()
                || self.parse_error.is_some()
                || self.current_plan.as_ref().is_some_and(|p| p.has_errors);

            if self.config.focus_window_on_detect
                || (self.config.auto_apply_on_detect
                    && self.config.focus_only_on_error_when_auto_apply
                    && has_error)
            {
                focus_app_window(ctx, self.config.always_on_top);
            }

            match load_res {
                Ok(msg) => self.notify(msg, has_error),
                Err(err) => self.notify(err, true),
            }
            self.request_taskbar_attention(ctx);
        }
    }

    pub(super) fn spawn_scan_project_files(&mut self, ctx: egui::Context) {
        self.scan_generation = self.scan_generation.wrapping_add(1);
        let gen = self.scan_generation;
        self.scanning_files = true;
        self.files_loaded = false;

        let root = self.project_root.clone();
        let cfg = self.config.clone();
        let tx = self.bg_tx.clone();

        std::thread::spawn(move || {
            let files = packer::scan_project_files(&root, &cfg);
            let _ = tx.send(BgEvent::FilesScanned {
                generation: gen,
                files,
            });
            ctx.request_repaint();
        });
    }

    /// Shared tab switcher so sidebar clicks, shortcuts, and cross-tab links stay DRY.
    pub(super) fn switch_tab(&mut self, tab: ActiveTab, ctx: &egui::Context) {
        self.active_tab = tab;
        if tab == ActiveTab::ContextPack && !self.files_loaded && !self.scanning_files {
            self.spawn_scan_project_files(ctx.clone());
        } else if tab == ActiveTab::History {
            self.spawn_refresh_history(ctx.clone());
        }
    }

    fn render_sidebar(&mut self, ctx: &egui::Context, p: &FluentPalette) {
        egui::SidePanel::left("fluent_nav_rail")
            .resizable(false)
            .exact_width(204.0)
            .frame(
                egui::Frame::new()
                    .fill(p.sidebar_bg)
                    .inner_margin(Margin::same(12))
                    .stroke(Stroke::new(1.0_f32, p.card_border)),
            )
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    theme::badge(ui, "AI", p.accent_text, p.accent);
                    ui.label(RichText::new("AiPatch").size(18.0).strong());
                });
                let subtitle = if AppConfig::is_installed_mode() {
                    format!("Installed Patcher  v{APP_VERSION}")
                } else {
                    format!("Minimal-Token Patcher  v{APP_VERSION}")
                };
                ui.label(RichText::new(subtitle).size(11.0).color(p.text_secondary));
                ui.add_space(14.0);

                let prompt_nav_label = if self.pending_prompt_update.is_some() {
                    "Magic Prompt  ●"
                } else {
                    "Magic Prompt"
                };
                let term_nav_label = if self.terminal_running
                    || (self.applying_patch && self.terminal_active_cmd.is_some())
                {
                    "Terminal  ●"
                } else {
                    "Terminal"
                };
                let nav_items = [
                    (ActiveTab::Patch, "Patch Applier"),
                    (ActiveTab::ContextPack, "Context Pack"),
                    (ActiveTab::Prompt, prompt_nav_label),
                    (ActiveTab::Terminal, term_nav_label),
                    (ActiveTab::History, "History & Undo"),
                    (ActiveTab::Settings, "Settings"),
                    (ActiveTab::About, "About & Updates"),
                ];

                for (tab, label) in nav_items {
                    let selected = self.active_tab == tab;
                    let fill = if selected {
                        p.card_bg
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if selected {
                        Stroke::new(1.0_f32, p.card_border)
                    } else {
                        Stroke::NONE
                    };

                    let btn = egui::Button::new(
                        RichText::new(label)
                            .size(13.5)
                            .color(if selected { p.accent } else { p.text_primary })
                            .strong(),
                    )
                    .min_size(Vec2::new(180.0, 34.0))
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(6));

                    if ui.add(btn).clicked() {
                        self.switch_tab(tab, ctx);
                    }
                    ui.add_space(3.0);
                }

                // Bottom sidebar section: compact quick controls and theme toggle
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(2.0);
                    let theme_label = if self.config.dark_mode {
                        "Switch to Light Theme"
                    } else {
                        "Switch to Dark Theme"
                    };
                    ui.allocate_ui_with_layout(
                        Vec2::new(180.0, 32.0),
                        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        |ui| {
                            let next_theme = self.config.next_toggle_theme();
                            if ui
                                .button(theme_label)
                                .on_hover_text(format!("Switch to {}", next_theme.label()))
                                .clicked()
                            {
                                self.config.toggle_dark_mode();
                                self.save_config();
                                ctx.request_repaint();
                            }
                        },
                    );

                    ui.add_space(8.0);

                    // Compact Quick Controls card (bottom-up order to fit tightly)
                    let mut quick_changed = false;
                    egui::Frame::new()
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.0_f32, p.card_border))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(158.0);
                            // Rows are ordered bottom-to-top inside the bottom_up container
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Always on Top")
                                        .size(11.5)
                                        .color(p.text_secondary),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        quick_changed |= theme::fluent_toggle(
                                            ui,
                                            &mut self.config.always_on_top,
                                            p,
                                        )
                                        .changed();
                                    },
                                );
                            });

                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Zero-Click Apply")
                                        .size(11.5)
                                        .color(p.text_secondary),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        quick_changed |= theme::fluent_toggle(
                                            ui,
                                            &mut self.config.auto_apply_on_detect,
                                            p,
                                        )
                                        .changed();
                                    },
                                );
                            });

                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Auto-Watch")
                                        .size(11.5)
                                        .color(p.text_secondary),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        quick_changed |= theme::fluent_toggle(
                                            ui,
                                            &mut self.config.auto_watch_clipboard,
                                            p,
                                        )
                                        .changed();
                                    },
                                );
                            });

                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let (dot, txt) = if self.config.auto_watch_clipboard {
                                    (p.success, "Quick Controls")
                                } else {
                                    (p.text_secondary, "Quick Controls")
                                };
                                ui.label(RichText::new("●").color(dot).size(11.0));
                                ui.label(
                                    RichText::new(txt).color(p.text_primary).size(12.0).strong(),
                                );
                            });
                        });

                    if quick_changed {
                        self.save_config();
                        ctx.request_repaint();
                    }

                    // Subtle update badge shown only when a newer GitHub release is detected
                    if let Some(rel) = self.available_release.clone() {
                        ui.add_space(8.0);
                        let (lbl, fg, bg) = if rel.prerelease {
                            (
                                format!("Pre-release {}", rel.version),
                                p.warning,
                                p.warning_bg,
                            )
                        } else {
                            (
                                format!("Update {} Available", rel.version),
                                p.accent,
                                p.accent_soft,
                            )
                        };
                        let upd_btn =
                            egui::Button::new(RichText::new(lbl).color(fg).strong().size(12.0))
                                .min_size(Vec2::new(180.0, 32.0))
                                .fill(bg)
                                .stroke(Stroke::new(1.0_f32, fg))
                                .corner_radius(CornerRadius::same(6));

                        if ui.add(upd_btn).clicked() {
                            self.active_tab = ActiveTab::About;
                            self.scroll_to_updater_section = true;
                        }
                    }
                });
            });
    }

    fn render_top_bar(&mut self, ctx: &egui::Context, p: &FluentPalette) {
        egui::TopBottomPanel::top("top_project_bar")
            .frame(
                egui::Frame::new()
                    .fill(p.canvas_bg)
                    .inner_margin(Margin::symmetric(16, 10))
                    .stroke(Stroke::new(1.0_f32, p.card_border)),
            )
            .show(ctx, |ui| {
                // Place right-side action buttons first so the project path truncates cleanly instead of overlapping
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(theme::primary_button("Copy Magic Prompt", p))
                        .clicked()
                    {
                        let active = self.config.effective_prompt();
                        if self.set_clipboard_text(&active) {
                            self.notify("Magic Prompt copied! Paste into any AI chat.", false);
                        }
                    }

                    if !AppConfig::is_installed_mode()
                        && ui
                            .button("EXE Folder")
                            .on_hover_text("Use portable executable directory")
                            .clicked()
                    {
                        self.switch_project_root(AppConfig::exe_dir(), true);
                    }

                    if ui.button("Change Folder...").clicked() {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_directory(&self.project_root)
                            .pick_folder()
                        {
                            self.switch_project_root(dir, false);
                        }
                    }

                    ui.add_space(6.0);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let open = self.show_recent_projects;
                        let proj_btn = egui::Button::new(
                            RichText::new(if open { "Projects ^" } else { "Projects v" })
                                .color(if open { p.accent } else { p.text_primary })
                                .strong()
                                .size(12.0),
                        )
                        .fill(if open { p.accent_soft } else { p.control_bg })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if open { p.accent } else { p.control_border },
                        ))
                        .corner_radius(CornerRadius::same(6));

                        let btn_resp = ui
                            .add(proj_btn)
                            .on_hover_text("Switch between recently opened projects");
                        self.projects_btn_rect = btn_resp.rect;
                        if btn_resp.clicked() {
                            self.show_recent_projects = !self.show_recent_projects;
                        }

                        let path_str = self.project_root.to_string_lossy().to_string();
                        let path_resp = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(&path_str).monospace().strong().size(12.5),
                                )
                                .truncate()
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text(format!(
                                "{path_str}\n(Click to open folder in File Explorer)"
                            ));
                        if path_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if path_resp.clicked() {
                            if let Err(e) = open_folder_in_explorer(&self.project_root) {
                                self.notify(e, true);
                            }
                        }
                    });
                });
            });
    }
}

impl eframe::App for AiPatchApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Process completed background worker events
        self.process_bg_events(ctx);

        // Apply live theme or accent color changes
        let active_theme = self.config.effective_theme();
        let wanted_theme = (active_theme, self.config.accent_color);
        if self.theme_applied != Some(wanted_theme) {
            theme::apply_fluent_style(ctx, active_theme, self.config.accent_color);
            self.theme_applied = Some(wanted_theme);
        }

        // Apply live Always on Top window level changes
        if self.applied_always_on_top != Some(self.config.always_on_top) {
            let level = if self.config.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
            self.applied_always_on_top = Some(self.config.always_on_top);
        }

        // Apply zoom factor after pointer release, then wait 2 frames so egui updates
        // `pixels_per_point` and `inner_rect` before updating `MinInnerSize` / expanding if needed.
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        if !pointer_down && (self.applied_ui_scale - self.config.ui_scale).abs() > 0.001 {
            ctx.set_zoom_factor(self.config.ui_scale);
            self.applied_ui_scale = self.config.ui_scale;
            self.pending_min_size_frames = 2;
            ctx.request_repaint();
        } else if !pointer_down && self.pending_min_size_frames > 0 {
            self.pending_min_size_frames -= 1;
            if self.pending_min_size_frames == 0 {
                apply_dynamic_min_window_size(ctx);
            } else {
                ctx.request_repaint();
            }
        }
        self.poll_clipboard_if_enabled(ctx);

        // Global shortcuts: Ctrl/Cmd+1..7 for tabs and Ctrl/Cmd+Enter to Apply in Patch tab.
        let has_modal = self.show_clone_dialog
            || self.show_recent_projects
            || self.confirm_action.is_some()
            || self.reapply_error_dialog.is_some()
            || self.oversize_prompt.is_some()
            || self.archive_password_prompt.is_some();
        if !has_modal {
            let nav_shortcut = ctx.input_mut(|i| {
                [
                    (egui::Key::Num1, ActiveTab::Patch),
                    (egui::Key::Num2, ActiveTab::ContextPack),
                    (egui::Key::Num3, ActiveTab::Prompt),
                    (egui::Key::Num4, ActiveTab::Terminal),
                    (egui::Key::Num5, ActiveTab::History),
                    (egui::Key::Num6, ActiveTab::Settings),
                    (egui::Key::Num7, ActiveTab::About),
                ]
                .into_iter()
                .find_map(|(key, tab)| i.consume_key(egui::Modifiers::COMMAND, key).then_some(tab))
            });
            if let Some(tab) = nav_shortcut {
                self.switch_tab(tab, ctx);
            }
            if self.active_tab == ActiveTab::Patch
                && !self.applying_patch
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
            {
                let ready = self.current_plan.as_ref().is_some_and(|pl| {
                    let has_shell = applier::plan_has_shell_commands(pl);
                    let selected: Vec<_> = pl
                        .previews
                        .iter()
                        .enumerate()
                        .filter(|(idx, _)| !self.excluded_patch_indices.contains(idx))
                        .collect();
                    !selected.is_empty()
                        && selected
                            .iter()
                            .all(|(_, it)| !matches!(it.status, OpStatus::Error(_)))
                        && !(has_shell && self.terminal_running)
                });
                if ready {
                    self.execute_current_plan(ctx.clone(), false);
                }
            }
        }

        let p = FluentPalette::for_theme_preset(active_theme, self.config.accent_color);

        // Minimal floating Windows 11 Fluent toast (bottom-right, zero layout shift, configurable duration)
        let mut dismiss_toast = false;
        let toast_ttl = Duration::from_secs(self.config.toast_duration_secs.clamp(1, 15));
        if let Some(toast) = &self.toast {
            let elapsed = toast.created.elapsed();
            if elapsed < toast_ttl {
                let remaining = toast_ttl.saturating_sub(elapsed).as_secs_f32();
                let alpha = (remaining / 0.35).clamp(0.0, 1.0);
                ctx.request_repaint_after(Duration::from_millis(if remaining < 0.45 {
                    16
                } else {
                    250
                }));

                let dot_col = if toast.is_error { p.danger } else { p.success };
                let bg = p.card_bg.gamma_multiply(alpha);
                let border = if toast.is_error {
                    p.danger.gamma_multiply(alpha * 0.7)
                } else {
                    p.card_border.gamma_multiply(alpha)
                };
                let text_col = p.text_primary.gamma_multiply(alpha);
                let dot_a = dot_col.gamma_multiply(alpha);

                let max_toast_w = (ctx.content_rect().width() - 48.0).clamp(220.0, 480.0);
                egui::Area::new(egui::Id::new("fluent_floating_toast"))
                    .order(egui::Order::Foreground)
                    .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-20.0, -18.0))
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::new()
                            .fill(bg)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(14, 9))
                            .shadow(egui::Shadow {
                                offset: [0, 4],
                                blur: 14,
                                spread: 0,
                                color: Color32::from_black_alpha(
                                    ((if self.config.dark_mode { 115.0 } else { 40.0 }) * alpha)
                                        as u8,
                                ),
                            })
                            .show(ui, |ui| {
                                ui.set_max_width(max_toast_w);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("●").color(dot_a).size(11.0));
                                    let text_w = (max_toast_w - 28.0).max(120.0);
                                    ui.vertical(|ui| {
                                        ui.set_max_width(text_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&toast.message)
                                                    .color(text_col)
                                                    .size(12.5)
                                                    .strong(),
                                            )
                                            .wrap(),
                                        );
                                    });
                                });
                            });
                    });
            } else {
                dismiss_toast = true;
            }
        }
        if dismiss_toast {
            self.toast = None;
        }

        self.render_sidebar(ctx, &p);
        self.render_top_bar(ctx, &p);
        self.render_recent_projects_popover(ctx, &p);
        self.render_clone_dialog(ctx, &p);
        self.render_confirm_modal(ctx, &p);
        self.render_interactive_modals(ctx, &p);

        let bottom_pad = match self.active_tab {
            ActiveTab::ContextPack | ActiveTab::Prompt | ActiveTab::Terminal => 14,
            ActiveTab::Patch | ActiveTab::History | ActiveTab::Settings | ActiveTab::About => 0,
        };
        let prev_tab = self.active_tab;
        let had_toast = self.toast.is_some();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.canvas_bg).inner_margin(Margin {
                left: 18,
                right: 18,
                top: 14,
                bottom: bottom_pad,
            }))
            .show(ctx, |ui| match self.active_tab {
                ActiveTab::Patch => self.render_patch_tab(ui, ctx, &p),
                ActiveTab::ContextPack => self.render_pack_tab(ui, ctx, &p),
                ActiveTab::Prompt => self.render_prompt_tab(ui, ctx, &p),
                ActiveTab::Terminal => self.render_terminal_tab(ui, ctx, &p),
                ActiveTab::History => self.render_history_tab(ui, ctx, &p),
                ActiveTab::Settings => self.render_settings_tab(ui, ctx, &p),
                ActiveTab::About => self.render_about_tab(ui, ctx, &p),
            });
        // Repaint immediately if an in-panel action switched tabs or spawned a toast.
        if self.active_tab != prev_tab || (!had_toast && self.toast.is_some()) {
            ctx.request_repaint();
        }
    }
}
