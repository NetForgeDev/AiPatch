use crate::config::{AccentPreset, AppConfig, ShellKind, StorageLocation};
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
use crate::ui::theme::{self, FluentPalette};
use crate::updater::{self, ReleaseInfo, APP_VERSION};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalLineKind {
    Command,
    Stdout,
    Stderr,
    Success,
    Error,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AnsiColor {
    Default,
    Muted,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
}

#[derive(Debug, Clone)]
pub(super) struct TerminalSpan {
    pub(super) len: usize,
    pub(super) color: AnsiColor,
}

#[derive(Debug, Clone)]
pub(super) struct TerminalLogLine {
    pub(super) text: String,
    pub(super) kind: TerminalLineKind,
    pub(super) spans: Vec<TerminalSpan>,
}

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
        result: Result<applier::ApplyReport, String>,
        history: Vec<BackupRecord>,
        silent_auto_apply: bool,
        remaining_doc: Option<PatchDocument>,
        remapped_fix_targets: Vec<FixTargetSpec>,
    },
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
    show_recent_projects: bool,
    recent_projects_filter: String,
    projects_btn_rect: egui::Rect,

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
    show_clone_dialog: bool,
    git_available: Option<bool>,
    clone_url: String,
    clone_parent_dir: PathBuf,
    clone_folder_name: String,
    clone_folder_edited: bool,
    clone_branch: String,
    clone_shallow: bool,
    cloning_in_progress: bool,
    clone_error: Option<String>,

    // Toast notifications and cached window/theme state
    pub(super) toast: Option<Toast>,
    theme_applied: Option<(bool, AccentPreset)>,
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
        theme::apply_fluent_style(&cc.egui_ctx, config.dark_mode, config.accent_color);
        cc.egui_ctx.set_zoom_factor(config.ui_scale);

        // Detect if the updated app ships a newer built-in prompt without touching the user's custom prompt
        let builtin_hash = crate::config::prompt_hash(MAGIC_PROMPT);
        let mut initial_prompt_update: Option<String> = None;
        if config.custom_prompt.is_some() {
            if let Some(prev_hash) = config.last_seen_builtin_prompt_hash {
                if prev_hash != builtin_hash
                    && config.active_prompt().trim() != MAGIC_PROMPT.trim()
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

        let history_records = backup::list_snapshots_for_project(
            &config,
            &project_root,
            !config.history_current_project_only,
        );
        let ignore_folders_text = config.pack_ignore_folders.join(", ");
        let ignore_files_text = config.pack_ignore_file_patterns.join(", ");
        let initial_filter = config.pack_last_filter.clone();
        let prompt_draft = config.active_prompt().to_string();
        let theme_key = (config.dark_mode, config.accent_color);
        let check_on_start = config.check_updates_on_startup;
        let initial_scale = config.ui_scale;
        let initial_clone_parent = project_root
            .parent()
            .filter(|p| p.is_dir())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| project_root.clone());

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
            terminal_input: String::new(),
            terminal_shell: ShellKind::PowerShell,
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
        std::thread::spawn(move || {
            let result = updater::check_app_update(&proxy);
            let _ = tx.send(BgEvent::AppUpdateChecked { silent, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn spawn_install_app_update(
        &mut self,
        exe_url: Option<String>,
        installer_url: Option<String>,
        ctx: egui::Context,
    ) {
        if self.installing_app_update {
            return;
        }
        // On Windows Installed mode (even Per-User writable AppData installs), run Setup.exe
        // so Windows Registry DisplayVersion (Installed Apps) and shortcuts stay updated.
        let prefer_installer =
            cfg!(windows) && (AppConfig::is_installed_mode() || !AppConfig::is_exe_dir_writable());
        let (use_installer, target_url) = if prefer_installer {
            if let Some(u) = installer_url {
                (true, u)
            } else if let Some(u) = exe_url {
                (false, u)
            } else {
                self.notify("No downloadable update asset found for this release.", true);
                return;
            }
        } else if let Some(u) = exe_url {
            (false, u)
        } else if let Some(u) = installer_url {
            (true, u)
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
                updater::download_and_run_installer(&target_url, &proxy, move |downloaded, total| {
                    let _ = tx_prog.send(BgEvent::AppUpdateProgress { downloaded, total });
                    ctx_prog.request_repaint();
                })
            } else {
                updater::download_and_replace_exe(&target_url, &proxy, move |downloaded, total| {
                    let _ = tx_prog.send(BgEvent::AppUpdateProgress { downloaded, total });
                    ctx_prog.request_repaint();
                })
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
                            self.last_update_status =
                                format!("New version {} is available!", rel.version);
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
                BgEvent::PatchApplied {
                    result,
                    history,
                    silent_auto_apply,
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
                    match result {
                        Ok(report) => {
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
                                self.files_loaded = false;

                                let had_packed = packed_res.is_some();
                                if let Some((packed_text, packed_paths)) = packed_res {
                                    self.select_and_copy_packed_context(
                                        ctx,
                                        packed_text,
                                        packed_paths,
                                    );
                                }

                                if let Some(rem_doc) = remaining_doc.filter(|d| !d.operations.is_empty()) {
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
                                if silent_auto_apply || self.config.focus_window_on_detect {
                                    focus_app_window(ctx, self.config.always_on_top);
                                }
                                self.notify(
                                    format!(
                                        "Applied {} ops with {} error(s): {}",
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
                        let first = command.lines().next().unwrap_or(&command).trim().to_string();
                        self.terminal_active_cmd = Some(first);
                        if !self.terminal_lines.is_empty() {
                            self.push_terminal_line(String::new(), TerminalLineKind::System);
                        }
                        self.push_terminal_line(
                            format!("── [{shell_label}] {cwd} ──"),
                            TerminalLineKind::System,
                        );
                        for line in command.lines() {
                            self.push_terminal_line(
                                format!("$ {line}"),
                                TerminalLineKind::Command,
                            );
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
                            self.push_terminal_line(format!("[ERROR] {e}"), TerminalLineKind::Error);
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

    pub(super) fn load_visible_history(&self) -> Vec<BackupRecord> {
        backup::list_snapshots_for_project(
            &self.config,
            &self.project_root,
            !self.config.history_current_project_only,
        )
    }

    pub(super) fn sync_ignore_texts(&mut self) {
        self.ignore_folders_text = self.config.pack_ignore_folders.join(", ");
        self.ignore_files_text = self.config.pack_ignore_file_patterns.join(", ");
    }

    pub(super) fn migrate_storage_location(&mut self, new_loc: StorageLocation) {
        match self.config.migrate_storage(new_loc, &self.project_root) {
            Ok(msg) => {
                self.history_records = self.load_visible_history();
                self.selected_history_ids.clear();
                self.expanded_snapshot_id = None;
                self.last_backup = None;
                self.notify(msg, false);
            }
            Err(e) => self.notify(e, true),
        }
    }

    fn open_clone_dialog(&mut self, ctx: egui::Context) {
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

    fn spawn_check_git(&mut self, ctx: egui::Context) {
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let ok = git::is_git_installed();
            let _ = tx.send(BgEvent::GitChecked(ok));
            ctx.request_repaint();
        });
    }

    fn spawn_clone_repo(&mut self, req: CloneRequest, ctx: egui::Context) {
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
        if self.terminal_running || self.applying_patch || command.trim().is_empty() {
            return;
        }
        self.record_terminal_history(&command);
        let cmds = split_terminal_commands(&command);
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
            format!("── [{sh_label} ADMIN (UAC)] {} ──", self.project_root.display()),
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

    pub(super) fn toggle_download_pause(&mut self) {
        if let Some(ctrl) = &self.active_transfer_control {
            let next = !self.download_paused;
            self.download_paused = next;
            ctrl.set_paused(next);
        }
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
            let (clean, spans) = parse_ansi_line(effective);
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

    fn switch_project_root(&mut self, new_root: PathBuf, is_exe_dir: bool) {
        if self.applying_patch {
            self.notify("Please wait for the current patch to finish applying.", true);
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
        self.collapsed_pack_folders.clear();
        self.selected_history_ids.clear();
        self.expanded_snapshot_id = None;
        self.files_loaded = false;
        self.history_records = self.load_visible_history();
        self.refresh_preview();

        let folder_name = self
            .project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project");
        if is_exe_dir {
            self.notify("Switched to EXE directory.", false);
        } else if loaded_profile {
            self.notify(format!("Switched to '{folder_name}' (saved profile loaded)."), false);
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
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        if let Some(cb) = self.clipboard.as_mut() {
            if cb.set_text(text.to_string()).is_ok() {
                self.last_clipboard_seen = text.to_string();
                return true;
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
                    .filter(|(i, item)| *i != op_idx && matches!(item.status, OpStatus::Ready { .. }))
                    .count()
            })
            .unwrap_or(0);

        let current_op = self.current_doc.as_ref().and_then(|d| d.operations.get(op_idx));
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

        let enable_fix_mode =
            self.current_doc.is_some() && (other_valid_ops > 0 || total_blocks > 1);
        if enable_fix_mode {
            self.active_fix_targets = vec![FixTargetSpec {
                op_idx,
                path: rel_path.to_string(),
                failing_block_idx: applier::extract_failing_block_idx(err_msg),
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
                    targets.push(FixTargetSpec {
                        op_idx: idx,
                        path: target_path.clone(),
                        failing_block_idx: applier::extract_failing_block_idx(err),
                    });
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

    /// Loads an incoming patch normally, or merges it surgically in-place when Fix Mode matches failing target(s)
    fn load_or_merge_incoming_patch(&mut self, txt: String) -> Result<String, String> {
        let incoming_doc = parser::parse_patch(&txt, self.config.block_lazy_placeholders)
            .map_err(|err| {
                self.raw_input = txt.clone();
                self.current_doc = None;
                self.current_plan = None;
                self.active_fix_targets.clear();
                self.excluded_patch_indices.clear();
                self.parse_error_line = Some(err.line);
                self.parse_error_report = Some(parser::build_parse_error_report(&txt, &err));
                self.parse_error = Some(err.to_string());
                "Invalid @@ patch syntax. See error details below.".to_string()
            })?;

        if incoming_doc.operations.is_empty() {
            return Err("Clipboard does not contain any valid @@ patch commands.".into());
        }

        if !self.active_fix_targets.is_empty() {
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

        self.raw_input = txt;
        self.parse_error = None;
        self.parse_error_line = None;
        self.parse_error_report = None;
        self.excluded_patch_indices.clear();
        self.current_plan = Some(applier::build_plan(
            &incoming_doc,
            &self.project_root,
            &self.config,
        ));
        self.current_doc = Some(incoming_doc);
        Ok("AI Patch loaded! Review & Apply.".into())
    }

    pub(super) fn paste_patch_from_clipboard(&mut self) {
        let Some(txt) = self.get_clipboard_text() else {
            self.notify("Could not read clipboard.", true);
            return;
        };
        if txt.trim().is_empty() {
            self.notify("Clipboard is empty.", true);
            return;
        }
        match self.load_or_merge_incoming_patch(txt) {
            Ok(msg) => self.notify(msg, false),
            Err(err) => self.notify(err, true),
        }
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
        let (filtered_plan, raw_patch, remaining_doc, remapped_fix_targets) =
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
                    (rebuilt_plan, applied_raw, rem_doc, remapped_targets)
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
                    (fp, self.raw_input.clone(), None, Vec::new())
                }
            } else {
                if plan.previews.is_empty() {
                    self.notify("No operations selected to apply.", true);
                    return;
                }
                (plan, self.raw_input.clone(), None, Vec::new())
            };

        if filtered_plan.has_errors {
            self.notify(
                "Cannot apply patch: one or more selected operations have errors (or depend on an excluded operation).",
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
            let history = backup::list_snapshots_for_project(
                &cfg,
                &root,
                !cfg.history_current_project_only,
            );
            let _ = tx.send(BgEvent::PatchApplied {
                result,
                history,
                silent_auto_apply,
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
        self.last_clipboard_seen = text.clone();

        if parser::is_likely_patch(&text) {
            let load_res = self.load_or_merge_incoming_patch(text);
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
                ui.label(
                    RichText::new(format!("Portable Token Saver  v{APP_VERSION}"))
                        .size(11.0)
                        .color(p.text_secondary),
                );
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
                        self.active_tab = tab;
                        if tab == ActiveTab::ContextPack
                            && !self.files_loaded
                            && !self.scanning_files
                        {
                            self.spawn_scan_project_files(ctx.clone());
                        }
                        if tab == ActiveTab::History {
                            self.history_records = self.load_visible_history();
                        }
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
                            if ui.button(theme_label).clicked() {
                                self.config.dark_mode = !self.config.dark_mode;
                                self.save_config();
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
                                    RichText::new(txt)
                                        .color(p.text_primary)
                                        .size(12.0)
                                        .strong(),
                                );
                            });
                        });

                    if quick_changed {
                        self.save_config();
                    }

                    // Subtle update badge shown only when a newer GitHub release is detected
                    if let Some(rel) = self.available_release.clone() {
                        ui.add_space(8.0);
                        let upd_btn = egui::Button::new(
                            RichText::new(format!("Update {} Available", rel.version))
                                .color(p.accent)
                                .strong()
                                .size(12.0),
                        )
                        .min_size(Vec2::new(180.0, 32.0))
                        .fill(p.accent_soft)
                        .stroke(Stroke::new(1.0_f32, p.accent))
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
                    if ui.add(theme::primary_button("Copy Magic Prompt", p)).clicked() {
                        let active = self.config.effective_prompt();
                        if self.set_clipboard_text(&active) {
                            self.notify("Magic Prompt copied! Paste into any AI chat.", false);
                        }
                    }

                    if ui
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
                            .on_hover_text(format!("{path_str}\n(Click to open folder in File Explorer)"));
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

    fn render_recent_projects_popover(&mut self, ctx: &egui::Context, p: &FluentPalette) {
        if !self.show_recent_projects {
            return;
        }

        let pos = egui::pos2(
            self.projects_btn_rect.left().max(216.0),
            self.projects_btn_rect.bottom() + 6.0,
        );
        let active_key = crate::config::normalize_project_key(&self.project_root);
        let recents = self.config.recent_projects.clone();

        let mut switch_to: Option<PathBuf> = None;
        let mut remove_entry: Option<String> = None;
        let mut clear_others = false;
        let mut browse_new = false;
        let mut open_clone = false;

        let area_resp = egui::Area::new(egui::Id::new("recent_projects_popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .shadow(egui::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(if self.config.dark_mode { 130 } else { 42 }),
                    })
                    .show(ui, |ui| {
                        ui.set_width(430.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Recent Projects").strong().size(13.5));
                            theme::badge(
                                ui,
                                &recents.len().to_string(),
                                p.accent,
                                p.accent_soft,
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if recents.len() > 1 && ui.button("Clear Others").clicked() {
                                    clear_others = true;
                                }
                            });
                        });
                        ui.add_space(6.0);

                        // Search bar for filtering recent projects by folder name or full path
                        ui.horizontal(|ui| {
                            let clear_w = if self.recent_projects_filter.is_empty() {
                                0.0
                            } else {
                                30.0
                            };
                            let search_w = (ui.available_width() - clear_w - 4.0).max(160.0);
                            let s_resp = ui.add(
                                egui::TextEdit::singleline(&mut self.recent_projects_filter)
                                    .hint_text("Search projects by name or path...")
                                    .margin(Margin::symmetric(8, 5))
                                    .desired_width(search_w),
                            );
                            theme::attach_text_context_menu(
                                &s_resp,
                                &mut self.recent_projects_filter,
                                true,
                            );
                            if !self.recent_projects_filter.is_empty()
                                && theme::icon_clear_button(ui, p)
                            {
                                self.recent_projects_filter.clear();
                            }
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        let q = self.recent_projects_filter.trim().to_lowercase();
                        let mut shown_recent = 0usize;

                        egui::ScrollArea::vertical()
                            .id_salt("recent_projects_scroll")
                            .max_height(360.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (idx, path_str) in recents.iter().enumerate() {
                                    if !q.is_empty() && !path_str.to_lowercase().contains(&q) {
                                        continue;
                                    }
                                    shown_recent += 1;
                                    let pb = PathBuf::from(path_str);
                                    let is_active =
                                        crate::config::normalize_project_key(&pb) == active_key;
                                    let exists = pb.is_dir();
                                    let folder_name = pb
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or(path_str.as_str())
                                        .to_string();

                                    ui.push_id(("recent_proj", idx), |ui| {
                                        let row_fill = if is_active {
                                            p.accent_soft
                                        } else {
                                            Color32::TRANSPARENT
                                        };
                                        let row_stroke = if is_active {
                                            Stroke::new(1.0_f32, p.accent)
                                        } else {
                                            Stroke::NONE
                                        };

                                        let mut prepared = egui::Frame::new()
                                            .fill(row_fill)
                                            .stroke(row_stroke)
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(8, 5))
                                            .begin(ui);

                                        {
                                            let cui = &mut prepared.content_ui;
                                            cui.set_min_width(cui.available_width());
                                            cui.horizontal(|ui| {
                                                if is_active {
                                                    ui.label(
                                                        RichText::new("●")
                                                            .color(p.accent)
                                                            .size(10.0),
                                                    );
                                                }
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&folder_name)
                                                            .strong()
                                                            .size(13.0)
                                                            .color(if exists {
                                                                p.text_primary
                                                            } else {
                                                                p.text_secondary
                                                            }),
                                                    )
                                                    .selectable(false),
                                                );
                                                if !exists {
                                                    ui.label(
                                                        RichText::new("(missing)")
                                                            .color(p.danger)
                                                            .size(11.0),
                                                    );
                                                }
                                            });

                                            // Reserve space on the right for the remove 'x' icon on inactive rows
                                            let path_max_w = if is_active {
                                                cui.available_width()
                                            } else {
                                                (cui.available_width() - 24.0).max(80.0)
                                            };
                                            cui.allocate_ui_with_layout(
                                                Vec2::new(path_max_w, 16.0),
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(path_str)
                                                                .monospace()
                                                                .size(11.0)
                                                                .color(p.text_secondary),
                                                        )
                                                        .truncate()
                                                        .selectable(false),
                                                    );
                                                },
                                            );
                                        }

                                        let card_resp = prepared.allocate_space(ui);
                                        let card_hit = ui.interact(
                                            card_resp.rect,
                                            ui.id().with("proj_card_hit"),
                                            egui::Sense::click(),
                                        );

                                        let mut x_hovered = false;
                                        let mut x_clicked = false;
                                        let x_rect = egui::Rect::from_center_size(
                                            egui::pos2(
                                                card_resp.rect.right() - 16.0,
                                                card_resp.rect.center().y,
                                            ),
                                            Vec2::splat(20.0),
                                        );

                                        if !is_active {
                                            let x_resp = ui
                                                .interact(
                                                    x_rect,
                                                    ui.id().with("proj_card_rm"),
                                                    egui::Sense::click(),
                                                )
                                                .on_hover_text("Remove from recent list");
                                            x_hovered = x_resp.hovered();
                                            x_clicked = x_resp.clicked();
                                        }

                                        if !is_active && card_hit.hovered() && !x_hovered {
                                            prepared.frame.fill = p.surface_hover;
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        } else if x_hovered {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }

                                        prepared.paint(ui);

                                        if !is_active && ui.is_rect_visible(x_rect) {
                                            let c = x_rect.center();
                                            let r = 3.5;
                                            let col = if x_hovered {
                                                p.danger
                                            } else {
                                                p.text_secondary
                                            };
                                            let st = Stroke::new(1.4_f32, col);
                                            ui.painter().line_segment(
                                                [
                                                    egui::pos2(c.x - r, c.y - r),
                                                    egui::pos2(c.x + r, c.y + r),
                                                ],
                                                st,
                                            );
                                            ui.painter().line_segment(
                                                [
                                                    egui::pos2(c.x + r, c.y - r),
                                                    egui::pos2(c.x - r, c.y + r),
                                                ],
                                                st,
                                            );
                                        }

                                        if x_clicked {
                                            remove_entry = Some(path_str.clone());
                                        } else if card_hit.clicked() && !is_active {
                                            if exists {
                                                switch_to = Some(pb);
                                            } else {
                                                self.notify(
                                                    format!("Folder no longer exists: {path_str}"),
                                                    true,
                                                );
                                            }
                                        }
                                        ui.add_space(3.0);
                                    });
                                }
                                if shown_recent == 0 {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("No recent projects match your search.")
                                            .size(12.0)
                                            .color(p.text_secondary),
                                    );
                                    ui.add_space(6.0);
                                }
                            });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.add(theme::primary_button("+ Browse...", p)).clicked() {
                                browse_new = true;
                            }
                            if ui
                                .button("Clone Repo...")
                                .on_hover_text("Clone any Git repo (GitHub, GitLab, Bitbucket, SSH/HTTPS)")
                                .clicked()
                            {
                                open_clone = true;
                            }
                            if ui.button("EXE Folder").clicked() {
                                switch_to = Some(AppConfig::exe_dir());
                            }
                        });
                    });
            });

        if let Some(dir) = switch_to {
            let is_exe = crate::config::normalize_project_key(&dir)
                == crate::config::normalize_project_key(&AppConfig::exe_dir());
            self.switch_project_root(dir, is_exe);
            return;
        }
        if let Some(rm) = remove_entry {
            self.config.remove_recent_project(&rm);
            let _ = self.config.save();
            return;
        }
        if clear_others {
            self.config.recent_projects.clear();
            self.config.record_recent_project(&self.project_root);
            let _ = self.config.save();
            return;
        }
        if open_clone {
            self.open_clone_dialog(ctx.clone());
            return;
        }
        if browse_new {
            self.show_recent_projects = false;
            if let Some(dir) = rfd::FileDialog::new()
                .set_directory(&self.project_root)
                .pick_folder()
            {
                self.switch_project_root(dir, false);
            }
            return;
        }

        // Close on Escape or clicking outside the popover and toggle button
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let outside_click = ctx.input(|i| i.pointer.any_pressed())
            && ctx
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|pt| {
                    !area_resp.response.rect.contains(pt) && !self.projects_btn_rect.contains(pt)
                });
        if esc || outside_click {
            self.show_recent_projects = false;
            self.recent_projects_filter.clear();
        }
    }

    fn render_clone_dialog(&mut self, ctx: &egui::Context, p: &FluentPalette) {
        if !self.show_clone_dialog {
            return;
        }

        let mut close_dialog = false;
        let mut start_clone = false;

        egui::Window::new("Clone Git Repository")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size([490.0, 315.0])
            .frame(
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.5_f32, p.accent))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                if self.git_available == Some(false) {
                    egui::Frame::new()
                        .fill(p.warning_bg)
                        .stroke(Stroke::new(1.0_f32, p.warning))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Git is not installed or not found in PATH.")
                                    .color(p.warning)
                                    .strong()
                                    .size(12.5),
                            );
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add(theme::primary_button("Download Git (git-scm.com)", p))
                                    .clicked()
                                {
                                    ctx.open_url(egui::OpenUrl::new_tab(
                                        "https://git-scm.com/downloads",
                                    ));
                                }
                                if ui.button("Re-check Git").clicked() {
                                    self.git_available = None;
                                    self.spawn_check_git(ctx.clone());
                                }
                            });
                        });
                    ui.add_space(10.0);
                }

                ui.label(
                    RichText::new("Repository URL (GitHub, GitLab, Bitbucket, SSH/HTTPS, or owner/repo):")
                        .strong()
                        .size(12.5),
                );
                let url_resp = ui.add_enabled(
                    !self.cloning_in_progress,
                    egui::TextEdit::singleline(&mut self.clone_url)
                        .hint_text("https://github.com/user/repo.git  or  git@gitlab.com:user/repo.git")
                        .margin(Margin::symmetric(10, 6))
                        .desired_width(f32::INFINITY),
                );
                let url_ctx = theme::attach_text_context_menu(
                    &url_resp,
                    &mut self.clone_url,
                    !self.cloning_in_progress,
                );
                if (url_resp.changed() || url_ctx) && !self.clone_folder_edited {
                    self.clone_folder_name = git::suggest_folder_name(&self.clone_url);
                }

                ui.add_space(8.0);
                ui.label(RichText::new("Destination Parent Folder:").strong().size(12.5));
                ui.horizontal(|ui| {
                    let parent_str = self.clone_parent_dir.to_string_lossy().to_string();
                    let mut readonly_dir = parent_str;
                    ui.add_enabled(
                        false,
                        egui::TextEdit::singleline(&mut readonly_dir)
                            .margin(Margin::symmetric(8, 5))
                            .desired_width((ui.available_width() - 95.0).max(160.0)),
                    );
                    if ui
                        .add_enabled(!self.cloning_in_progress, egui::Button::new("Browse..."))
                        .clicked()
                    {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_directory(&self.clone_parent_dir)
                            .pick_folder()
                        {
                            self.clone_parent_dir = dir;
                        }
                    }
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Folder Name:").strong().size(12.0));
                        let f_resp = ui.add_enabled(
                            !self.cloning_in_progress,
                            egui::TextEdit::singleline(&mut self.clone_folder_name)
                                .hint_text("auto-detected")
                                .margin(Margin::symmetric(8, 5))
                                .desired_width(215.0),
                        );
                        let f_ctx = theme::attach_text_context_menu(
                            &f_resp,
                            &mut self.clone_folder_name,
                            !self.cloning_in_progress,
                        );
                        if f_resp.changed() || f_ctx {
                            self.clone_folder_edited = !self.clone_folder_name.trim().is_empty();
                        }
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Branch (optional):")
                                .strong()
                                .size(12.0),
                        );
                        let br_resp = ui.add_enabled(
                            !self.cloning_in_progress,
                            egui::TextEdit::singleline(&mut self.clone_branch)
                                .hint_text("default branch")
                                .margin(Margin::symmetric(8, 5))
                                .desired_width(215.0),
                        );
                        theme::attach_text_context_menu(
                            &br_resp,
                            &mut self.clone_branch,
                            !self.cloning_in_progress,
                        );
                    });
                });

                ui.add_space(6.0);
                if !self.clone_folder_name.trim().is_empty() {
                    let preview_path = self.clone_parent_dir.join(self.clone_folder_name.trim());
                    ui.label(
                        RichText::new(format!("Target: {}", preview_path.display()))
                            .monospace()
                            .size(11.0)
                            .color(p.text_secondary),
                    );
                }

                ui.add_space(6.0);
                ui.add_enabled_ui(!self.cloning_in_progress, |ui| {
                    theme::fluent_checkbox(
                        ui,
                        &mut self.clone_shallow,
                        "Shallow clone (--depth 1, faster download)",
                        p,
                    );
                });

                if let Some(err) = &self.clone_error {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(p.danger_bg)
                        .stroke(Stroke::new(1.0_f32, p.danger))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("clone_err_scroll")
                                .max_height(64.0)
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(err)
                                            .monospace()
                                            .size(11.5)
                                            .color(p.danger),
                                    );
                                });
                        });
                }

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    if self.cloning_in_progress {
                        ui.spinner();
                        ui.label(
                            RichText::new("Cloning repository...")
                                .color(p.accent)
                                .strong()
                                .size(12.5),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can_clone = !self.cloning_in_progress
                            && self.git_available != Some(false)
                            && !self.clone_url.trim().is_empty()
                            && !self.clone_folder_name.trim().is_empty();
                        if ui
                            .add_enabled(can_clone, theme::primary_button("Clone & Open", p))
                            .clicked()
                        {
                            start_clone = true;
                        }
                        if ui
                            .add_enabled(!self.cloning_in_progress, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            close_dialog = true;
                        }
                    });
                });
            });

        if start_clone {
            let req = CloneRequest {
                url: self.clone_url.clone(),
                parent_dir: self.clone_parent_dir.clone(),
                folder_name: self.clone_folder_name.clone(),
                branch: self.clone_branch.clone(),
                shallow: self.clone_shallow,
            };
            self.spawn_clone_repo(req, ctx.clone());
        }

        if close_dialog
            || (!self.cloning_in_progress && ctx.input(|i| i.key_pressed(egui::Key::Escape)))
        {
            self.show_clone_dialog = false;
        }
    }
}

impl AiPatchApp {
    fn render_interactive_modals(&mut self, ctx: &egui::Context, p: &FluentPalette) {
        if let Some(prompt) = self.oversize_prompt.take() {
            let mut decision: Option<bool> = None;
            let actual_mb = prompt.size_bytes as f64 / 1_048_576.0;
            let limit_mb = prompt.limit_bytes as f64 / 1_048_576.0;

            egui::Window::new("Download Size Limit Exceeded")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size([470.0, 195.0])
                .frame(
                    egui::Frame::new()
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.5_f32, p.warning))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "This file is {:.1} MB, which exceeds your configured limit of {:.0} MB.",
                            actual_mb, limit_mb
                        ))
                        .strong()
                        .size(13.5),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&prompt.url)
                            .monospace()
                            .size(11.5)
                            .color(p.text_secondary),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Do you want to continue downloading this file anyway?")
                            .color(p.text_secondary)
                            .size(12.5),
                    );
                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(theme::primary_button("Continue Download", p))
                                .clicked()
                            {
                                decision = Some(true);
                            }
                            let cancel_btn = egui::Button::new(
                                RichText::new("Cancel Download").color(p.danger).strong(),
                            )
                            .fill(p.danger_bg)
                            .stroke(Stroke::new(1.0_f32, p.danger))
                            .corner_radius(CornerRadius::same(6));
                            if ui.add(cancel_btn).clicked() {
                                decision = Some(false);
                            }
                        });
                    });
                });

            if let Some(allow) = decision {
                let _ = prompt.reply_tx.send(allow);
            } else {
                self.oversize_prompt = Some(prompt);
            }
            return;
        }

        if let Some(mut prompt) = self.archive_password_prompt.take() {
            let mut submit: Option<Option<String>> = None;

            egui::Window::new("Encrypted ZIP Password Required")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size([450.0, 210.0])
                .frame(
                    egui::Frame::new()
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.5_f32, p.accent))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "Archive '{}' is password-protected.",
                            prompt.archive_name
                        ))
                        .strong()
                        .size(13.5),
                    );
                    if let Some(err) = &prompt.error_msg {
                        ui.add_space(4.0);
                        ui.label(RichText::new(err).color(p.danger).strong().size(12.0));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut prompt.draft)
                                .password(!prompt.show_password)
                                .hint_text("Enter ZIP password...")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width((ui.available_width() - 62.0).max(160.0)),
                        );
                        if resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && !prompt.draft.is_empty()
                        {
                            submit = Some(Some(prompt.draft.clone()));
                        }
                        let eye = if prompt.show_password { "Hide" } else { "Show" };
                        if ui.button(eye).clicked() {
                            prompt.show_password = !prompt.show_password;
                        }
                    });
                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !prompt.draft.is_empty(),
                                    theme::primary_button("Unlock & Extract", p),
                                )
                                .clicked()
                            {
                                submit = Some(Some(prompt.draft.clone()));
                            }
                            if ui.button("Cancel").clicked() {
                                submit = Some(None);
                            }
                        });
                    });
                });

            if let Some(choice) = submit {
                let _ = prompt.reply_tx.send(choice);
            } else {
                self.archive_password_prompt = Some(prompt);
            }
        }
    }
}

fn open_folder_in_explorer(dir: &std::path::Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("Folder does not exist: {}", dir.display()));
    }
    #[cfg(windows)]
    {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open File Explorer: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open Finder: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open file manager: {e}"))
    }
}

/// Dynamically updates the OS window minimum size once `ctx.zoom_factor()` takes effect
/// (egui-winit multiplies egui points by `pixels_per_point`, which already includes `ui_scale`).
fn apply_dynamic_min_window_size(ctx: &egui::Context) {
    let mut min_w = 940.0_f32;
    let mut min_h = 600.0_f32;

    let (monitor_size, cur_inner, maximized) = ctx.input(|i| {
        (
            i.viewport().monitor_size,
            i.viewport().inner_rect.map(|r| r.size()),
            i.viewport().maximized.unwrap_or(false),
        )
    });
    if let Some(mon) = monitor_size {
        min_w = min_w.min((mon.x * 0.92).max(600.0));
        min_h = min_h.min((mon.y * 0.88).max(420.0));
    }

    ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(min_w, min_h)));

    if !maximized {
        if let Some(sz) = cur_inner {
            if sz.x + 2.0 < min_w || sz.y + 2.0 < min_h {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                    sz.x.max(min_w),
                    sz.y.max(min_h),
                )));
            }
        }
    }
}

/// Strips ANSI CSI escape sequences so copied text is always clean while preserving color spans.
fn parse_ansi_line(input: &str) -> (String, Vec<TerminalSpan>) {
    if !input.contains('\x1b') {
        return (input.to_string(), Vec::new());
    }

    let mut clean = String::with_capacity(input.len());
    let mut spans: Vec<TerminalSpan> = Vec::new();
    let mut cur_color = AnsiColor::Default;
    let mut saw_color = false;

    let push_seg = |seg: &str, col: AnsiColor, clean: &mut String, spans: &mut Vec<TerminalSpan>| {
        if seg.is_empty() {
            return;
        }
        clean.push_str(seg);
        if let Some(last) = spans.last_mut() {
            if last.color == col {
                last.len += seg.len();
                return;
            }
        }
        spans.push(TerminalSpan {
            len: seg.len(),
            color: col,
        });
    };

    let mut parts = input.split('\x1b');
    if let Some(first) = parts.next() {
        push_seg(first, cur_color, &mut clean, &mut spans);
    }

    for part in parts {
        if let Some(csi) = part.strip_prefix('[') {
            if let Some(end_idx) = csi.bytes().position(|b| (0x40..=0x7E).contains(&b)) {
                let final_byte = csi.as_bytes()[end_idx];
                if final_byte == b'm' {
                    saw_color = true;
                    let params = &csi[..end_idx];
                    if params.is_empty() {
                        cur_color = AnsiColor::Default;
                    } else {
                        for code_str in params.split(';') {
                            match code_str.parse::<u16>().unwrap_or(0) {
                                0 | 39 | 37 | 97 => cur_color = AnsiColor::Default,
                                2 | 30 | 90 => cur_color = AnsiColor::Muted,
                                31 | 91 => cur_color = AnsiColor::Red,
                                32 | 92 => cur_color = AnsiColor::Green,
                                33 | 93 => cur_color = AnsiColor::Yellow,
                                34 | 94 => cur_color = AnsiColor::Blue,
                                35 | 95 => cur_color = AnsiColor::Magenta,
                                36 | 96 => cur_color = AnsiColor::Cyan,
                                _ => {}
                            }
                        }
                    }
                }
                push_seg(&csi[end_idx + 1..], cur_color, &mut clean, &mut spans);
                continue;
            }
        }
        push_seg(part, cur_color, &mut clean, &mut spans);
    }

    if !saw_color {
        spans.clear();
    }
    (clean, spans)
}

/// Splits multi-line terminal input into independent sequential commands so each gets its own
/// `$ cmd` header, live output, and `[OK]/[FAIL]` badge — while keeping block scripts intact.
fn split_terminal_commands(raw: &str) -> Vec<String> {
    let normalized = raw.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() <= 1 {
        return lines.into_iter().map(String::from).collect();
    }

    let looks_like_script = lines.iter().any(|l| {
        let lc = l.to_lowercase();
        l.contains('{')
            || l.contains('}')
            || l.ends_with('`')
            || l.ends_with('\\')
            || l.ends_with('^')
            || l.ends_with('|')
            || l.ends_with("&&")
            || l.ends_with("||")
            || l.contains("@\"")
            || l.contains("@'")
            || l.starts_with('#')
            || lc.starts_with("if ")
            || lc.starts_with("for ")
            || lc.starts_with("foreach ")
            || lc.starts_with("while ")
            || lc.starts_with("switch ")
            || lc.starts_with("try ")
            || lc.starts_with("catch ")
            || lc.starts_with("function ")
            || lc.starts_with("param(")
            || lc.starts_with("do ")
    });

    if looks_like_script {
        vec![normalized.trim().to_string()]
    } else {
        lines.into_iter().map(String::from).collect()
    }
}

fn format_command_exit(
    exit_code: Option<i32>,
    success: bool,
    timed_out: bool,
    cancelled: bool,
    duration_ms: u64,
) -> (String, TerminalLineKind, bool) {
    let dur = if duration_ms >= 1_000 {
        format!("{:.2} s", duration_ms as f64 / 1000.0)
    } else {
        format!("{duration_ms} ms")
    };
    if cancelled {
        (
            format!("[CANCELLED] Stopped after {dur}"),
            TerminalLineKind::Error,
            true,
        )
    } else if timed_out {
        (
            format!("[TIMEOUT] Timed out after {dur}"),
            TerminalLineKind::Error,
            true,
        )
    } else if success {
        (
            format!("[OK] Exit 0 — completed in {dur}"),
            TerminalLineKind::Success,
            false,
        )
    } else {
        (
            format!(
                "[FAIL] Exit {} — failed in {dur}",
                exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".into())
            ),
            TerminalLineKind::Error,
            true,
        )
    }
}

/// Flashes the taskbar / dock icon only when AiPatch is NOT the active foreground window.
fn flash_taskbar_if_background(ctx: &egui::Context) {
    #[cfg(windows)]
    {
        let _ = ctx;
        unsafe {
            win32_focus::flash_current_process_window_if_background();
        }
    }
    #[cfg(not(windows))]
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }
}

/// Brings AiPatch to the foreground without simulating an Alt (VK_MENU) keypress,
/// preventing accidental triggers of global hotkeys (like Mumble's Right Alt mute).
fn focus_app_window(ctx: &egui::Context, keep_always_on_top: bool) {
    #[cfg(windows)]
    {
        let _ = ctx;
        unsafe {
            win32_focus::bring_current_process_window_to_front(keep_always_on_top);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = keep_always_on_top;
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
}

#[cfg(windows)]
mod win32_focus {
    const GW_OWNER: u32 = 4;
    const SW_RESTORE: i32 = 9;
    const HWND_TOPMOST: isize = -1;
    const HWND_NOTOPMOST: isize = -2;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    const FLASHW_TRAY: u32 = 0x0000_0002;
    const FLASHW_TIMERNOFG: u32 = 0x0000_000C;

    #[repr(C)]
    struct FlashInfo {
        cb_size: u32,
        hwnd: isize,
        dw_flags: u32,
        u_count: u32,
        dw_timeout: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32, l_param: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn GetWindow(hwnd: isize, u_cmd: u32) -> isize;
        fn GetForegroundWindow() -> isize;
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn BringWindowToTop(hwnd: isize) -> i32;
        fn SetWindowPos(
            hwnd: isize,
            hwnd_insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn FlashWindowEx(pfwi: *mut FlashInfo) -> i32;
    }

    struct SearchCtx {
        pid: u32,
        found_hwnd: isize,
    }

    unsafe extern "system" fn enum_cb(hwnd: isize, l_param: isize) -> i32 {
        let ctx = &mut *(l_param as *mut SearchCtx);
        let mut win_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut win_pid);
        if win_pid == ctx.pid && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER) == 0 {
            ctx.found_hwnd = hwnd;
            return 0;
        }
        1
    }

    pub unsafe fn bring_current_process_window_to_front(keep_always_on_top: bool) {
        let mut ctx = SearchCtx {
            pid: GetCurrentProcessId(),
            found_hwnd: 0,
        };
        EnumWindows(enum_cb, (&mut ctx as *mut SearchCtx) as isize);
        let hwnd = ctx.found_hwnd;
        if hwnd == 0 {
            return;
        }

        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }

        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }

        let fg_tid = if fg != 0 {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        } else {
            0
        };
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(fg_tid, cur_tid, 1) != 0;

        let ok = SetForegroundWindow(hwnd) != 0;
        BringWindowToTop(hwnd);

        if attached {
            AttachThreadInput(fg_tid, cur_tid, 0);
        }

        // If Windows still blocked foreground focus, briefly raise above other windows without touching keyboard input
        if !ok && !keep_always_on_top {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
            SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        }
    }

    pub unsafe fn flash_current_process_window_if_background() {
        let mut ctx = SearchCtx {
            pid: GetCurrentProcessId(),
            found_hwnd: 0,
        };
        EnumWindows(enum_cb, (&mut ctx as *mut SearchCtx) as isize);
        let hwnd = ctx.found_hwnd;
        if hwnd == 0 || GetForegroundWindow() == hwnd {
            return;
        }
        let mut info = FlashInfo {
            cb_size: std::mem::size_of::<FlashInfo>() as u32,
            hwnd,
            dw_flags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            u_count: 0,
            dw_timeout: 0,
        };
        FlashWindowEx(&mut info);
    }
}

impl eframe::App for AiPatchApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Process completed background worker events
        self.process_bg_events(ctx);

        // Apply live theme or accent color changes
        let wanted_theme = (self.config.dark_mode, self.config.accent_color);
        if self.theme_applied != Some(wanted_theme) {
            theme::apply_fluent_style(ctx, self.config.dark_mode, self.config.accent_color);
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

        let p = FluentPalette::for_theme(self.config.dark_mode, self.config.accent_color);

        // Minimal floating Windows 11 Fluent toast (bottom-right, zero layout shift, configurable duration)
        let mut dismiss_toast = false;
        let toast_ttl = Duration::from_secs(self.config.toast_duration_secs.clamp(1, 15));
        if let Some(toast) = &self.toast {
            let elapsed = toast.created.elapsed();
            if elapsed < toast_ttl {
                let remaining = toast_ttl.saturating_sub(elapsed).as_secs_f32();
                let alpha = (remaining / 0.35).clamp(0.0, 1.0);
                ctx.request_repaint_after(Duration::from_millis(if remaining < 0.45 { 16 } else { 250 }));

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
        egui::CentralPanel::default().frame(
            egui::Frame::new()
                .fill(p.canvas_bg)
                .inner_margin(Margin {
                    left: 18,
                    right: 18,
                    top: 14,
                    bottom: bottom_pad,
                }),
        )
            .show(ctx, |ui| match self.active_tab {
                ActiveTab::Patch => self.render_patch_tab(ui, ctx, &p),
                ActiveTab::ContextPack => self.render_pack_tab(ui, ctx, &p),
                ActiveTab::Prompt => self.render_prompt_tab(ui, ctx, &p),
                ActiveTab::Terminal => self.render_terminal_tab(ui, ctx, &p),
                ActiveTab::History => self.render_history_tab(ui, ctx, &p),
                ActiveTab::Settings => self.render_settings_tab(ui, ctx, &p),
                ActiveTab::About => self.render_about_tab(ui, ctx, &p),
            });
    }
}