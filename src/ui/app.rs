use crate::config::{AccentPreset, AppConfig, StorageLocation};
use crate::core::applier::{self, DiffLine, OpStatus, PatchPlan};
use crate::core::backup::{self, BackupRecord};
use crate::core::packer::{self, ProjectFileItem};
use crate::core::parser;
use crate::prompt::MAGIC_PROMPT;
use crate::ui::theme::{self, FluentPalette};
use crate::updater::{self, ReleaseInfo, APP_VERSION};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Patch,
    ContextPack,
    Prompt,
    History,
    Settings,
    About,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryDetailTab {
    BeforeAfter,
    RawPatch,
}

#[derive(Debug, Clone)]
enum PackRow {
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

struct PackTreeNode {
    subfolders: BTreeMap<String, PackTreeNode>,
    files: Vec<(String, usize)>,
}

impl PackTreeNode {
    fn new() -> Self {
        Self {
            subfolders: BTreeMap::new(),
            files: Vec::new(),
        }
    }

    fn insert(&mut self, rel_path: &str, file_idx: usize) {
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

    fn flatten(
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
enum ConfirmAction {
    DeleteSingleSnapshot(BackupRecord),
    DeleteSelectedSnapshots(Vec<BackupRecord>),
    RestoreSingleSnapshot(BackupRecord),
    RestoreSelectedSnapshots(Vec<BackupRecord>),
    ReapplySingleSnapshot(BackupRecord),
    ReapplySelectedSnapshots(Vec<BackupRecord>),
    ClearAllHistory,
}

enum BgEvent {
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
        result: Result<Option<String>, String>,
    },
    FilesScanned {
        generation: u64,
        files: Vec<ProjectFileItem>,
    },
}

struct Toast {
    message: String,
    is_error: bool,
    created: Instant,
}

pub struct AiPatchApp {
    config: AppConfig,
    project_root: PathBuf,
    active_tab: ActiveTab,
    show_recent_projects: bool,
    projects_btn_rect: egui::Rect,

    // Background worker channel (updates, prompt checks, and file scanning)
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,

    // Clipboard watcher state
    clipboard: Option<arboard::Clipboard>,
    last_clipboard_seen: String,
    last_poll_time: Instant,

    // Patch tab state
    raw_input: String,
    show_raw_editor: bool,
    patch_filter: String,
    excluded_patch_indices: HashSet<usize>,
    current_plan: Option<PatchPlan>,
    parse_error: Option<String>,
    last_backup: Option<BackupRecord>,

    // Context Pack tab state
    project_files: Vec<ProjectFileItem>,
    file_filter: String,
    show_pack_rules: bool,
    new_ignore_folder: String,
    new_ignore_file_pattern: String,
    collapsed_pack_folders: HashSet<String>,
    files_loaded: bool,
    scanning_files: bool,
    scan_generation: u64,

    // Magic Prompt tab state
    prompt_edit_mode: bool,
    prompt_draft: String,
    checking_prompt_update: bool,
    pending_prompt_update: Option<String>,

    // History & Undo tab state
    history_records: Vec<BackupRecord>,
    history_filter: String,
    selected_history_ids: HashSet<String>,
    confirm_action: Option<ConfirmAction>,
    reapply_error_dialog: Option<(String, String)>,
    expanded_snapshot_id: Option<String>,
    history_detail_tab: HistoryDetailTab,
    selected_history_op_idx: usize,

    // About & self-updater state
    checking_app_update: bool,
    installing_app_update: bool,
    update_downloaded_bytes: u64,
    update_total_bytes: Option<u64>,
    available_release: Option<ReleaseInfo>,
    last_update_status: String,
    scroll_to_updater_section: bool,

    // Settings tab state
    ignore_folders_text: String,
    ignore_files_text: String,

    // Toast notifications and cached window/theme state
    toast: Option<Toast>,
    theme_applied: Option<(bool, AccentPreset)>,
    applied_always_on_top: Option<bool>,
    applied_ui_scale: f32,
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
                    std::env::current_dir().unwrap_or_else(|_| AppConfig::exe_dir())
                }
            });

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

        let (bg_tx, bg_rx) = mpsc::channel();

        let mut app = Self {
            config,
            project_root,
            active_tab: ActiveTab::Patch,
            show_recent_projects: false,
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
            current_plan: None,
            parse_error: None,
            last_backup: None,
            project_files: Vec::new(),
            file_filter: initial_filter,
            show_pack_rules: false,
            new_ignore_folder: String::new(),
            new_ignore_file_pattern: String::new(),
            collapsed_pack_folders: HashSet::new(),
            files_loaded: false,
            prompt_edit_mode: false,
            prompt_draft,
            checking_prompt_update: false,
            pending_prompt_update: initial_prompt_update,
            history_records,
            history_filter: String::new(),
            selected_history_ids: HashSet::new(),
            confirm_action: None,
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
            toast: None,
            theme_applied: Some(theme_key),
            applied_always_on_top: None,
            applied_ui_scale: initial_scale,
            scanning_files: false,
            scan_generation: 0,
            expanded_snapshot_id: None,
            history_detail_tab: HistoryDetailTab::BeforeAfter,
            selected_history_op_idx: 0,
        };

        // Run silent background app & prompt update checks on startup if enabled
        if check_on_start {
            app.spawn_check_app_update(true, cc.egui_ctx.clone());
            app.spawn_check_prompt_update(true, cc.egui_ctx.clone());
        }

        app
    }

    fn spawn_check_app_update(&mut self, silent: bool, ctx: egui::Context) {
        if self.checking_app_update {
            return;
        }
        self.checking_app_update = true;
        if !silent {
            self.last_update_status = "Checking GitHub releases...".into();
        }
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result = updater::check_app_update();
            let _ = tx.send(BgEvent::AppUpdateChecked { silent, result });
            ctx.request_repaint();
        });
    }

    fn spawn_install_app_update(&mut self, url: String, ctx: egui::Context) {
        if self.installing_app_update {
            return;
        }
        self.installing_app_update = true;
        self.update_downloaded_bytes = 0;
        self.update_total_bytes = None;
        self.last_update_status = "Starting download...".into();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let tx_prog = tx.clone();
            let ctx_prog = ctx.clone();
            let result = updater::download_and_replace_exe(&url, move |downloaded, total| {
                let _ = tx_prog.send(BgEvent::AppUpdateProgress { downloaded, total });
                ctx_prog.request_repaint();
            });
            let _ = tx.send(BgEvent::AppUpdateInstallFinished(result));
            ctx.request_repaint();
        });
    }

    fn spawn_check_prompt_update(&mut self, silent: bool, ctx: egui::Context) {
        if self.checking_prompt_update {
            return;
        }
        self.checking_prompt_update = true;
        let current = self.config.active_prompt().to_string();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result = updater::check_prompt_update(&current);
            let _ = tx.send(BgEvent::PromptUpdateChecked { silent, result });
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
                BgEvent::PromptUpdateChecked { silent, result } => {
                    self.checking_prompt_update = false;
                    match result {
                        Ok(Some(new_prompt)) => {
                            self.pending_prompt_update = Some(new_prompt);
                            if !silent {
                                self.notify("A newer Magic Prompt is available on GitHub!", false);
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
                    }
                }
            }
        }
    }

    fn notify(&mut self, msg: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: msg.into(),
            is_error,
            created: Instant::now(),
        });
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save_for_project(&self.project_root) {
            self.notify(format!("Config save failed: {e}"), true);
        }
    }

    fn load_visible_history(&self) -> Vec<BackupRecord> {
        backup::list_snapshots_for_project(
            &self.config,
            &self.project_root,
            !self.config.history_current_project_only,
        )
    }

    fn sync_ignore_texts(&mut self) {
        self.ignore_folders_text = self.config.pack_ignore_folders.join(", ");
        self.ignore_files_text = self.config.pack_ignore_file_patterns.join(", ");
    }

    fn switch_project_root(&mut self, new_root: PathBuf, is_exe_dir: bool) {
        self.project_root = new_root;
        self.show_recent_projects = false;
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

    fn get_clipboard_text(&mut self) -> Option<String> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()?.get_text().ok()
    }

    fn set_clipboard_text(&mut self, text: &str) -> bool {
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

    fn copy_error_context_for_ai(&mut self, rel_path: &str, err_msg: &str) {
        let payload = applier::build_smart_error_context(&self.project_root, rel_path, err_msg);
        let est_tokens = payload.len() / 4;
        if self.set_clipboard_text(&payload) {
            self.notify(
                format!(
                    "Copied compact error context for '{rel_path}' (~{est_tokens} tokens)! Paste into AI chat."
                ),
                false,
            );
        }
    }

    fn paste_patch_from_clipboard(&mut self) {
        let Some(txt) = self.get_clipboard_text() else {
            self.notify("Could not read clipboard.", true);
            return;
        };
        if txt.trim().is_empty() {
            self.notify("Clipboard is empty.", true);
            return;
        }
        match parser::parse_patch(&txt, self.config.block_lazy_placeholders) {
            Ok(doc) if doc.operations.is_empty() => {
                self.notify(
                    "Clipboard does not contain any valid @@ patch commands.",
                    true,
                );
            }
            Ok(doc) => {
                self.raw_input = txt;
                self.parse_error = None;
                self.excluded_patch_indices.clear();
                self.current_plan =
                    Some(applier::build_plan(&doc, &self.project_root, &self.config));
            }
            Err(err) => {
                self.raw_input = txt;
                self.current_plan = None;
                self.excluded_patch_indices.clear();
                self.parse_error = Some(err.to_string());
                self.notify("Invalid @@ patch syntax. See error details below.", true);
            }
        }
    }

    fn refresh_preview(&mut self) {
        self.excluded_patch_indices.clear();
        if self.raw_input.trim().is_empty() {
            self.current_plan = None;
            self.parse_error = None;
            return;
        }
        match parser::parse_patch(&self.raw_input, self.config.block_lazy_placeholders) {
            Ok(doc) => {
                self.parse_error = None;
                let plan = applier::build_plan(&doc, &self.project_root, &self.config);
                self.current_plan = Some(plan);
            }
            Err(err) => {
                self.current_plan = None;
                self.parse_error = Some(err.to_string());
            }
        }
    }

    fn execute_current_plan(&mut self) {
        let Some(plan) = self.current_plan.clone() else {
            return;
        };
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

        let filtered_plan = PatchPlan {
            has_errors: selected_previews
                .iter()
                .any(|item| matches!(item.status, OpStatus::Error(_))),
            previews: selected_previews,
            warnings: plan.warnings,
        };

        match applier::apply_plan(
            &filtered_plan,
            &self.raw_input,
            &self.project_root,
            &self.config,
        ) {
            Ok(report) => {
                if let Some(snap) = report.backup {
                    self.last_backup = Some(snap);
                    self.history_records = self.load_visible_history();
                }
                if self.config.clear_clipboard_after_apply {
                    let _ = self.set_clipboard_text("");
                }
                if report.errors.is_empty() {
                    self.notify(
                        format!("Applied {} operation(s) successfully!", report.applied_count),
                        false,
                    );
                    self.raw_input.clear();
                    self.excluded_patch_indices.clear();
                    self.patch_filter.clear();
                    self.current_plan = None;
                    self.files_loaded = false;
                } else {
                    self.notify(
                        format!(
                            "Applied {} ops with {} error(s): {}",
                            report.applied_count,
                            report.errors.len(),
                            report.errors.join("; ")
                        ),
                        true,
                    );
                }
            }
            Err(e) => self.notify(e, true),
        }
    }

    fn poll_clipboard_if_enabled(&mut self, ctx: &egui::Context) {
        if !self.config.auto_watch_clipboard {
            return;
        }
        let interval = Duration::from_millis(self.config.clipboard_poll_ms.max(150));
        ctx.request_repaint_after(interval);

        if self.last_poll_time.elapsed() < interval {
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
            self.raw_input = text;
            self.refresh_preview();
            self.active_tab = ActiveTab::Patch;

            if self.config.focus_window_on_detect {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }

            if self.config.auto_apply_on_detect {
                if let Some(plan) = &self.current_plan {
                    if !plan.has_errors && !plan.previews.is_empty() {
                        self.execute_current_plan();
                        return;
                    }
                }
            }

            self.notify("AI Patch detected from clipboard! Review & Apply.", false);
        }
    }

    fn spawn_scan_project_files(&mut self, ctx: egui::Context) {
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
                let nav_items = [
                    (ActiveTab::Patch, "Patch Applier"),
                    (ActiveTab::ContextPack, "Context Pack"),
                    (ActiveTab::Prompt, prompt_nav_label),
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
                        if tab == ActiveTab::ContextPack && !self.files_loaded {
                            if tab == ActiveTab::ContextPack
                            && !self.files_loaded
                            && !self.scanning_files
                        {
                            self.spawn_scan_project_files(ctx.clone());
                        }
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
                        let active = self.config.active_prompt().to_string();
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
                            .on_hover_text(format!("{path_str}\n(Click to open Recent Projects)"));
                        if path_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if path_resp.clicked() {
                            self.show_recent_projects = !self.show_recent_projects;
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
                        ui.set_width(330.0);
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
                        ui.separator();
                        ui.add_space(4.0);

                        egui::ScrollArea::vertical()
                            .id_salt("recent_projects_scroll")
                            .max_height(240.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (idx, path_str) in recents.iter().enumerate() {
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
                            });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.add(theme::primary_button("+ Browse Folder...", p)).clicked() {
                                browse_new = true;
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
        }
    }

    fn render_patch_tab(&mut self, ui: &mut egui::Ui, p: &FluentPalette) {
        let (total_ops, selected_ops, selected_has_errors) = self
            .current_plan
            .as_ref()
            .map(|pl| {
                let total = pl.previews.len();
                let mut sel = 0;
                let mut err = false;
                for (idx, item) in pl.previews.iter().enumerate() {
                    if !self.excluded_patch_indices.contains(&idx) {
                        sel += 1;
                        if matches!(item.status, OpStatus::Error(_)) {
                            err = true;
                        }
                    }
                }
                (total, sel, err)
            })
            .unwrap_or((0, 0, false));

        let can_apply = selected_ops > 0 && !selected_has_errors;
        let apply_lbl = if total_ops > 0 && selected_ops != total_ops {
            format!("Apply Selected ({selected_ops}/{total_ops})")
        } else {
            "Apply Changes".into()
        };
        let has_visible_content = !self.raw_input.is_empty()
            && (self.parse_error.is_some() || total_ops > 0 || self.show_raw_editor);
        let needed_w = if self.last_backup.is_some() { 680.0 } else { 600.0 };

        if ui.available_width() >= needed_w {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Patch Applier").size(20.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(can_apply, theme::primary_button(&apply_lbl, p))
                        .clicked()
                    {
                        self.execute_current_plan();
                    }
                    if let Some(last) = self.last_backup.clone() {
                        if ui.button("Undo Last").clicked() {
                            match backup::restore_snapshot(&last) {
                                Ok(n) => {
                                    self.notify(format!("Restored {n} item(s) from backup!"), false);
                                    self.last_backup = None;
                                    self.files_loaded = false;
                                }
                                Err(e) => self.notify(e, true),
                            }
                        }
                    }
                    if ui.button("Paste Clipboard").clicked() {
                        self.paste_patch_from_clipboard();
                    }
                    if has_visible_content && ui.button("Clear").clicked() {
                        self.raw_input.clear();
                        self.excluded_patch_indices.clear();
                        self.patch_filter.clear();
                        self.current_plan = None;
                        self.parse_error = None;
                    }
                    theme::fluent_checkbox(ui, &mut self.show_raw_editor, "Raw Editor", p);
                });
            });
        } else {
            ui.label(RichText::new("Patch Applier").size(20.0).strong());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                theme::fluent_checkbox(ui, &mut self.show_raw_editor, "Raw Editor", p);
                if has_visible_content && ui.button("Clear").clicked() {
                    self.raw_input.clear();
                    self.excluded_patch_indices.clear();
                    self.patch_filter.clear();
                    self.current_plan = None;
                    self.parse_error = None;
                }
                if ui.button("Paste Clipboard").clicked() {
                    self.paste_patch_from_clipboard();
                }
                if let Some(last) = self.last_backup.clone() {
                    if ui.button("Undo Last").clicked() {
                        match backup::restore_snapshot(&last) {
                            Ok(n) => {
                                self.notify(format!("Restored {n} item(s) from backup!"), false);
                                self.last_backup = None;
                                self.files_loaded = false;
                            }
                            Err(e) => self.notify(e, true),
                        }
                    }
                }
                if ui
                    .add_enabled(can_apply, theme::primary_button(&apply_lbl, p))
                    .clicked()
                {
                    self.execute_current_plan();
                }
            });
        }

        ui.add_space(10.0);

        if self.show_raw_editor {
            theme::fluent_card(p).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Raw Patch Editor (@@ syntax highlighted)")
                            .size(12.0)
                            .color(p.text_secondary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close Raw Editor").clicked() {
                            self.show_raw_editor = false;
                        }
                        ui.label(
                            RichText::new(format!("{} line(s)", self.raw_input.lines().count()))
                                .size(11.5)
                                .color(p.text_secondary),
                        );
                    });
                });
                ui.add_space(4.0);

                let accent_col = p.accent;
                let warn_col = p.warning;
                let ok_col = p.success;
                let text_col = p.text_primary;
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = wrap_width;
                    let font_id = egui::FontId::monospace(12.5);
                    let raw = buf.as_str();

                    for chunk in raw.split_inclusive('\n') {
                        let trimmed = chunk.trim_start();
                        let t = trimmed.trim_end();
                        if t.starts_with("@@NEW ")
                            || t.starts_with("@@EDIT ")
                            || t.starts_with("@@DEL ")
                            || t.starts_with("@@MOV ")
                            || t.starts_with("@@CPY ")
                        {
                            if let Some(space_pos) = chunk.find(' ') {
                                let (kw, rest) = chunk.split_at(space_pos);
                                job.append(
                                    kw,
                                    0.0,
                                    egui::TextFormat::simple(font_id.clone(), accent_col),
                                );
                                job.append(
                                    rest,
                                    0.0,
                                    egui::TextFormat::simple(font_id.clone(), ok_col),
                                );
                                continue;
                            }
                        }

                        let color = if t == "@@END" {
                            accent_col
                        } else if t == "@@FIND"
                            || t == "@@AFTER"
                            || t == "@@BEFORE"
                            || t == "@@WITH"
                            || t == "@@..."
                            || t.starts_with("@@SUB ")
                            || t.starts_with("@@SUB* ")
                            || t.starts_with("@@LINE ")
                            || t.starts_with("@@FROM ")
                        {
                            warn_col
                        } else {
                            text_col
                        };
                        job.append(chunk, 0.0, egui::TextFormat::simple(font_id.clone(), color));
                    }

                    ui.fonts_mut(|f| f.layout_job(job))
                };

                egui::ScrollArea::both()
                    .id_salt("raw_patch_editor_scroll")
                    .max_height(220.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut self.raw_input)
                                .desired_rows(10)
                                .desired_width(f32::INFINITY)
                                .layouter(&mut layouter),
                        );
                        if resp.changed() {
                            self.refresh_preview();
                        }
                    });
            });
            ui.add_space(10.0);
        }

        if let Some(err) = &self.parse_error {
            egui::Frame::new()
                .fill(p.danger_bg)
                .stroke(Stroke::new(1.0_f32, p.danger))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("Parse Error: {err}"))
                            .color(p.danger)
                            .strong(),
                    );
                });
            ui.add_space(8.0);
        }

        if let Some(plan) = self.current_plan.clone() {
            for w in &plan.warnings {
                egui::Frame::new()
                    .fill(p.warning_bg)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("Warning: {w}"))
                                .color(p.warning)
                                .size(12.0),
                        );
                    });
                ui.add_space(4.0);
            }

            if plan.previews.is_empty() {
                self.render_empty_patch_state(ui, p);
                return;
            }

            // Responsive search bar & bulk selection controls (wraps cleanly on narrow windows)
            theme::fluent_card(p).show(ui, |ui| {
                let avail_w = ui.available_width();
                if avail_w >= 650.0 {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Search:").color(p.text_secondary).size(13.0));
                        let input_w = (avail_w - 375.0).clamp(150.0, 320.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.patch_filter)
                                .hint_text("Filter by file or NEW / EDIT / DEL / MOV...")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(input_w),
                        );
                        if !self.patch_filter.is_empty() && theme::icon_clear_button(ui, p) {
                            self.patch_filter.clear();
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Deselect All").clicked() {
                                for idx in 0..plan.previews.len() {
                                    self.excluded_patch_indices.insert(idx);
                                }
                            }
                            if ui.button("Select All").clicked() {
                                self.excluded_patch_indices.clear();
                            }
                            ui.label(
                                RichText::new(format!("Selected: {selected_ops}/{total_ops}"))
                                    .color(p.text_secondary)
                                    .size(12.0),
                            );
                        });
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Search:").color(p.text_secondary).size(13.0));
                        let clear_reserve = if self.patch_filter.is_empty() { 0.0 } else { 32.0 };
                        let input_w = (ui.available_width() - clear_reserve - 6.0).max(120.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.patch_filter)
                                .hint_text("Filter by file or NEW / EDIT / DEL / MOV...")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(input_w),
                        );
                        if !self.patch_filter.is_empty() && theme::icon_clear_button(ui, p) {
                            self.patch_filter.clear();
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Selected: {selected_ops}/{total_ops}"))
                                .color(p.text_secondary)
                                .size(12.0),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Deselect All").clicked() {
                                for idx in 0..plan.previews.len() {
                                    self.excluded_patch_indices.insert(idx);
                                }
                            }
                            if ui.button("Select All").clicked() {
                                self.excluded_patch_indices.clear();
                            }
                        });
                    });
                }
            });
            ui.add_space(8.0);

            let q = self.patch_filter.to_lowercase();

            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(Margin {
                        left: 2,
                        right: 14,
                        top: 0,
                        bottom: 8,
                    })
                    .show(ui, |ui| {
                        let mut shown = 0usize;
                        let mut copy_error_ctx: Option<(String, String)> = None;
                        for (idx, item) in plan.previews.iter().enumerate() {
                            if !q.is_empty()
                                && !item.title.to_lowercase().contains(&q)
                                && !item.badge.to_lowercase().contains(&q)
                            {
                                continue;
                            }
                            shown += 1;
                            let mut included = !self.excluded_patch_indices.contains(&idx);

                            ui.push_id(("patch_op", idx), |ui| {
                            theme::fluent_card(p).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    if theme::fluent_checkbox(ui, &mut included, "", p)
                                        .on_hover_text("Include or skip this change when applying")
                                        .changed()
                                    {
                                        if included {
                                            self.excluded_patch_indices.remove(&idx);
                                        } else {
                                            self.excluded_patch_indices.insert(idx);
                                        }
                                    }

                                    let (fg, bg) = match item.badge {
                                        "NEW" => (p.success, p.success_bg),
                                        "EDIT" => (p.info, p.info_bg),
                                        "DEL" => (p.danger, p.danger_bg),
                                        _ => (p.warning, p.warning_bg),
                                    };
                                    theme::badge(ui, item.badge, fg, bg);

                                    let title_color = if included {
                                        p.text_primary
                                    } else {
                                        p.text_secondary
                                    };
                                    let mut title_rt = RichText::new(&item.title)
                                        .monospace()
                                        .strong()
                                        .color(title_color)
                                        .size(13.5);
                                    if !included {
                                        title_rt = title_rt.strikethrough();
                                    }
                                    ui.label(title_rt);

                                    if !included {
                                        theme::badge(ui, "SKIPPED", p.warning, p.warning_bg);
                                    }

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if item.removed_lines > 0 {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "-{}",
                                                        item.removed_lines
                                                    ))
                                                    .color(p.danger)
                                                    .monospace()
                                                    .strong(),
                                                );
                                            }
                                            if item.added_lines > 0 {
                                                ui.label(
                                                    RichText::new(format!("+{}", item.added_lines))
                                                        .color(p.success)
                                                        .monospace()
                                                        .strong(),
                                                );
                                            }
                                        },
                                    );
                                });

                                ui.add_space(4.0);
                                match &item.status {
                                    OpStatus::Ready { note } => {
                                        ui.label(
                                            RichText::new(note)
                                                .color(p.text_secondary)
                                                .size(12.0),
                                        );
                                    }
                                    OpStatus::Error(err) => {
                                        ui.label(
                                            RichText::new(format!("Error: {err}"))
                                                .color(p.danger)
                                                .strong()
                                                .size(12.5),
                                        );
                                        if item.badge == "EDIT" {
                                            ui.add_space(4.0);
                                            if ui
                                                .button("Copy File & Error for AI")
                                                .on_hover_text(
                                                    "Copies the error and current numbered file so AI can return a fixed patch immediately.",
                                                )
                                                .clicked()
                                            {
                                                copy_error_ctx =
                                                    Some((item.title.clone(), err.clone()));
                                            }
                                        }
                                    }
                                }

                                if !item.diff_lines.is_empty() {
                                    ui.add_space(6.0);
                                    let header_txt = format!(
                                        "Preview Diff ({} line(s))",
                                        item.diff_lines.len()
                                    );
                                    egui::CollapsingHeader::new(
                                        RichText::new(header_txt)
                                            .size(12.0)
                                            .color(p.accent)
                                            .strong(),
                                    )
                                    .id_salt(format!("diff_{idx}"))
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        egui::Frame::new()
                                            .fill(p.canvas_bg)
                                            .stroke(Stroke::new(1.0_f32, p.card_border))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.set_min_width(ui.available_width());
                                                egui::ScrollArea::both()
                                                    .id_salt(format!("diff_scroll_{idx}"))
                                                    .max_height(260.0)
                                                    .auto_shrink([false, true])
                                                    .show_rows(
                                                        ui,
                                                        20.0,
                                                        item.diff_lines.len(),
                                                        |ui, range| {
                                                            for line_idx in range {
                                                                match &item.diff_lines[line_idx] {
                                                                    DiffLine::Context(t)
                                                                        if t == "···" =>
                                                                    {
                                                                        ui.label(
                                                                            RichText::new(
                                                                                "── ··· ──",
                                                                            )
                                                                            .monospace()
                                                                            .size(11.5)
                                                                            .color(p.accent)
                                                                            .strong(),
                                                                        );
                                                                    }
                                                                    DiffLine::Context(t) => {
                                                                        ui.label(
                                                                            RichText::new(format!(
                                                                                "   {t}"
                                                                            ))
                                                                            .monospace()
                                                                            .size(12.0)
                                                                            .color(
                                                                                p.text_secondary,
                                                                            ),
                                                                        );
                                                                    }
                                                                    DiffLine::Added(t) => {
                                                                        egui::Frame::new()
                                                                            .fill(p.success_bg)
                                                                            .corner_radius(
                                                                                CornerRadius::same(
                                                                                    3,
                                                                                ),
                                                                            )
                                                                            .inner_margin(
                                                                                Margin::symmetric(
                                                                                    6, 1,
                                                                                ),
                                                                            )
                                                                            .show(ui, |ui| {
                                                                                ui.set_min_width(
                                                                                    ui.available_width(),
                                                                                );
                                                                                ui.label(
                                                                                    RichText::new(
                                                                                        format!(
                                                                                            "+  {t}"
                                                                                        ),
                                                                                    )
                                                                                    .monospace()
                                                                                    .size(12.0)
                                                                                    .color(
                                                                                        p.success,
                                                                                    ),
                                                                                );
                                                                            });
                                                                    }
                                                                    DiffLine::Removed(t) => {
                                                                        egui::Frame::new()
                                                                            .fill(p.danger_bg)
                                                                            .corner_radius(
                                                                                CornerRadius::same(
                                                                                    3,
                                                                                ),
                                                                            )
                                                                            .inner_margin(
                                                                                Margin::symmetric(
                                                                                    6, 1,
                                                                                ),
                                                                            )
                                                                            .show(ui, |ui| {
                                                                                ui.set_min_width(
                                                                                    ui.available_width(),
                                                                                );
                                                                                ui.label(
                                                                                    RichText::new(
                                                                                        format!(
                                                                                            "-  {t}"
                                                                                        ),
                                                                                    )
                                                                                    .monospace()
                                                                                    .size(12.0)
                                                                                    .color(
                                                                                        p.danger,
                                                                                    ),
                                                                                );
                                                                            });
                                                                    }
                                                                }
                                                            }
                                                        },
                                                    );
                                            });
                                    });
                                }
                            });
                            });
                            ui.add_space(8.0);
                        }

                        if let Some((path, err)) = copy_error_ctx {
                            self.copy_error_context_for_ai(&path, &err);
                        }

                        if shown == 0 {
                            theme::fluent_card(p).show(ui, |ui| {
                                ui.label(
                                    RichText::new("No patch operations match your search filter.")
                                        .color(p.text_secondary),
                                );
                            });
                        }
                    });
            });
        } else if self.parse_error.is_none() {
            self.render_empty_patch_state(ui, p);
        }
    }

    fn render_empty_patch_state(&mut self, ui: &mut egui::Ui, p: &FluentPalette) {
        theme::fluent_card(p).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(28.0);
                ui.label(RichText::new("Waiting for AI Patch...").size(18.0).strong());
                ui.add_space(6.0);
                let hint = if self.config.auto_watch_clipboard {
                    "Copy any @@ patch block from ChatGPT, Claude, or Gemini — it will appear here automatically."
                } else {
                    "Auto-Watch is OFF. Click 'Paste Clipboard' or open 'Raw Editor' to load a patch."
                };
                ui.label(RichText::new(hint).color(p.text_secondary).size(13.0));
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 260.0).max(0.0) * 0.5);
                    if ui.add(theme::primary_button("Paste Clipboard", p)).clicked() {
                        self.paste_patch_from_clipboard();
                    }
                    let raw_btn_lbl = if self.show_raw_editor {
                        "Close Raw Editor"
                    } else {
                        "Open Raw Editor"
                    };
                    if ui.button(raw_btn_lbl).clicked() {
                        self.show_raw_editor = !self.show_raw_editor;
                    }
                });
                ui.add_space(28.0);
            });
        });
    }

    fn render_pack_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &FluentPalette) {
        if !self.files_loaded && !self.scanning_files {
            self.spawn_scan_project_files(ctx.clone());
        }

        let total_rules =
            self.config.pack_ignore_folders.len() + self.config.pack_ignore_file_patterns.len();
        let rules_btn_lbl = format!("Pack Rules ({total_rules})");
        let rules_active = self.show_pack_rules;
        let make_rules_btn = || {
            let active = rules_active;
            egui::Button::new(
                RichText::new(&rules_btn_lbl)
                    .color(if active { p.accent } else { p.text_primary })
                    .strong(),
            )
            .fill(if active { p.accent_soft } else { p.control_bg })
            .stroke(Stroke::new(
                1.0_f32,
                if active { p.accent } else { p.control_border },
            ))
            .corner_radius(CornerRadius::same(6))
        };

        if ui.available_width() >= 690.0 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Context Pack (Send to AI)").size(20.0).strong());
                if self.scanning_files {
                    ui.spinner();
                    ui.label(RichText::new("Scanning...").color(p.text_secondary).size(12.0));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.scanning_files, egui::Button::new("Refresh"))
                        .clicked()
                    {
                        self.spawn_scan_project_files(ctx.clone());
                    }
                    if ui.add(make_rules_btn()).clicked() {
                        self.show_pack_rules = !self.show_pack_rules;
                    }
                    if ui.button("Clear Selection").clicked() {
                        for f in &mut self.project_files {
                            f.selected = false;
                        }
                    }
                    if ui.button("Select Visible").clicked() {
                        for f in &mut self.project_files {
                            if packer::matches_pack_filter(&f.rel_path, &self.file_filter) {
                                f.selected = true;
                            }
                        }
                    }
                });
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Context Pack (Send to AI)").size(20.0).strong());
                if self.scanning_files {
                    ui.spinner();
                    ui.label(RichText::new("Scanning...").color(p.text_secondary).size(12.0));
                }
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Select Visible").clicked() {
                    for f in &mut self.project_files {
                        if packer::matches_pack_filter(&f.rel_path, &self.file_filter) {
                            f.selected = true;
                        }
                    }
                }
                if ui.button("Clear Selection").clicked() {
                    for f in &mut self.project_files {
                        f.selected = false;
                    }
                }
                if ui.add(make_rules_btn()).clicked() {
                    self.show_pack_rules = !self.show_pack_rules;
                }
                if ui
                    .add_enabled(!self.scanning_files, egui::Button::new("Refresh"))
                    .clicked()
                {
                    self.spawn_scan_project_files(ctx.clone());
                }
            });
        }
        ui.add_space(8.0);

        theme::fluent_card(p).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let avail_w = ui.available_width();
            if avail_w >= 760.0 {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Filter:").color(p.text_secondary).size(13.0));
                    let clear_w = if self.file_filter.is_empty() { 0.0 } else { 32.0 };
                    let w = (avail_w - 465.0 - clear_w).clamp(160.0, 380.0);
                    let resp = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.file_filter)
                                .hint_text("Filter: name, *.ts, .rs$, *.js,*.css, !*.test.ts")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(w),
                        )
                        .on_hover_text(
                            "Advanced Filter Syntax:\n• *.ts  — exact extension (excludes .d.ts / .test.ts)\n• .rs$ / ^src/  — ends with / starts with\n• *.ts, *.json  — match either (OR)\n• !test  — exclude matching files\n• src/ *.rs  — match both (AND)",
                        );
                    if resp.changed() {
                        self.config.pack_last_filter = self.file_filter.clone();
                        self.save_config();
                    }
                    if !self.file_filter.is_empty() && theme::icon_clear_button(ui, p) {
                        self.file_filter.clear();
                        self.config.pack_last_filter.clear();
                        self.save_config();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::fluent_checkbox(
                            ui,
                            &mut self.config.pack_include_line_numbers,
                            "Line Numbers (@@LINE)",
                            p,
                        )
                        .changed()
                        {
                            self.save_config();
                        }
                        if theme::fluent_checkbox(
                            ui,
                            &mut self.config.pack_include_tree,
                            "Include Project Tree",
                            p,
                        )
                        .changed()
                        {
                            self.save_config();
                        }
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Filter:").color(p.text_secondary).size(13.0));
                    let clear_w = if self.file_filter.is_empty() { 0.0 } else { 32.0 };
                    let w = (ui.available_width() - clear_w - 6.0).max(120.0);
                    let resp = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.file_filter)
                                .hint_text("Filter: name, *.ts, .rs$, *.js,*.css, !*.test.ts")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(w),
                        )
                        .on_hover_text(
                            "Advanced Filter Syntax:\n• *.ts  — exact extension (excludes .d.ts / .test.ts)\n• .rs$ / ^src/  — ends with / starts with\n• *.ts, *.json  — match either (OR)\n• !test  — exclude matching files\n• src/ *.rs  — match both (AND)",
                        );
                    if resp.changed() {
                        self.config.pack_last_filter = self.file_filter.clone();
                        self.save_config();
                    }
                    if !self.file_filter.is_empty() && theme::icon_clear_button(ui, p) {
                        self.file_filter.clear();
                        self.config.pack_last_filter.clear();
                        self.save_config();
                    }
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if theme::fluent_checkbox(
                        ui,
                        &mut self.config.pack_include_tree,
                        "Include Project Tree",
                        p,
                    )
                    .changed()
                    {
                        self.save_config();
                    }
                    if theme::fluent_checkbox(
                        ui,
                        &mut self.config.pack_include_line_numbers,
                        "Line Numbers (@@LINE)",
                        p,
                    )
                    .changed()
                    {
                        self.save_config();
                    }
                });
            }
        });

        if self.show_pack_rules {
            ui.add_space(6.0);
            let mut rules_changed = false;
            egui::Frame::new()
                .fill(p.card_bg)
                .stroke(Stroke::new(1.0_f32, p.card_border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());

                    // Row 1: Ignored Folders (full width, wraps cleanly)
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Ignored Folders")
                                .strong()
                                .color(p.accent)
                                .size(12.0),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let add_btn = egui::Button::new("+").min_size(Vec2::new(24.0, 22.0));
                            let add_clicked = ui
                                .add(add_btn)
                                .on_hover_text("Add ignored folder")
                                .clicked();
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.new_ignore_folder)
                                    .hint_text("folder (e.g. addons)...")
                                    .margin(Margin::symmetric(6, 3))
                                    .desired_width(160.0),
                            );
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (add_clicked || enter) && !self.new_ignore_folder.trim().is_empty() {
                                for part in self.new_ignore_folder.split(',') {
                                    let clean = part.trim().trim_matches('/').to_string();
                                    if !clean.is_empty()
                                        && !self
                                            .config
                                            .pack_ignore_folders
                                            .iter()
                                            .any(|x| x.eq_ignore_ascii_case(&clean))
                                    {
                                        self.config.pack_ignore_folders.push(clean);
                                        rules_changed = true;
                                    }
                                }
                                self.new_ignore_folder.clear();
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                        let mut remove_idx = None;
                        for (idx, folder) in self.config.pack_ignore_folders.iter().enumerate() {
                            if render_removable_chip(ui, &format!("{folder}/"), p) {
                                remove_idx = Some(idx);
                            }
                        }
                        if let Some(idx) = remove_idx {
                            self.config.pack_ignore_folders.remove(idx);
                            rules_changed = true;
                        }
                    });

                    ui.add_space(5.0);
                    ui.separator();
                    ui.add_space(4.0);

                    // Row 2: Ignored File Patterns (full width, wraps cleanly)
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Ignored File Patterns")
                                .strong()
                                .color(p.accent)
                                .size(12.0),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let add_btn = egui::Button::new("+").min_size(Vec2::new(24.0, 22.0));
                            let add_clicked =
                                ui.add(add_btn).on_hover_text("Add file pattern").clicked();
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.new_ignore_file_pattern)
                                    .hint_text("*.ext or *name*...")
                                    .margin(Margin::symmetric(6, 3))
                                    .desired_width(160.0),
                            );
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (add_clicked || enter)
                                && !self.new_ignore_file_pattern.trim().is_empty()
                            {
                                for part in self.new_ignore_file_pattern.split(',') {
                                    let clean = part.trim().to_string();
                                    if !clean.is_empty()
                                        && !self
                                            .config
                                            .pack_ignore_file_patterns
                                            .iter()
                                            .any(|x| x.eq_ignore_ascii_case(&clean))
                                    {
                                        self.config.pack_ignore_file_patterns.push(clean);
                                        rules_changed = true;
                                    }
                                }
                                self.new_ignore_file_pattern.clear();
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                        let mut remove_idx = None;
                        for (idx, pat) in self.config.pack_ignore_file_patterns.iter().enumerate() {
                            if render_removable_chip(ui, pat, p) {
                                remove_idx = Some(idx);
                            }
                        }
                        if let Some(idx) = remove_idx {
                            self.config.pack_ignore_file_patterns.remove(idx);
                            rules_changed = true;
                        }
                    });

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);

                    // Compact single-line bottom row: Max File Size + scope + Reset Rules
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Max File Size:").size(12.0).strong());
                        let mut max_kb = self.config.pack_max_file_size_kb as u64;
                        if ui
                            .add(
                                egui::Slider::new(&mut max_kb, 32..=4096)
                                    .step_by(32.0)
                                    .show_value(false),
                            )
                            .changed()
                        {
                            self.config.pack_max_file_size_kb = max_kb as usize;
                            rules_changed = true;
                        }
                        ui.label(
                            RichText::new(format!("{max_kb} KB"))
                                .monospace()
                                .size(11.5)
                                .strong(),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Reset Rules").clicked() {
                                let def = AppConfig::default();
                                self.config.pack_ignore_folders = def.pack_ignore_folders;
                                self.config.pack_ignore_file_patterns =
                                    def.pack_ignore_file_patterns;
                                self.config.pack_max_file_size_kb = def.pack_max_file_size_kb;
                                rules_changed = true;
                            }
                            let scope_txt = if self.config.per_project_settings {
                                "Per-project"
                            } else {
                                "Global"
                            };
                            ui.label(
                                RichText::new(scope_txt)
                                    .size(11.0)
                                    .color(p.text_secondary),
                            );
                        });
                    });
                });

            if rules_changed {
                self.sync_ignore_texts();
                self.save_config();
                self.spawn_scan_project_files(ctx.clone());
            }
        }

        ui.add_space(8.0);

        let selected_count = self.project_files.iter().filter(|f| f.selected).count();
        let selected_tokens: usize = self
            .project_files
            .iter()
            .filter(|f| f.selected)
            .map(|f| f.est_tokens)
            .sum();

        let visible_indices: Vec<usize> = self
            .project_files
            .iter()
            .enumerate()
            .filter(|(_, f)| packer::matches_pack_filter(&f.rel_path, &self.file_filter))
            .map(|(idx, _)| idx)
            .collect();

        let mut tree = PackTreeNode::new();
        for &idx in &visible_indices {
            tree.insert(&self.project_files[idx].rel_path, idx);
        }
        let mut pack_rows = Vec::new();
        tree.flatten(
            "",
            0,
            !self.file_filter.trim().is_empty(),
            &self.collapsed_pack_folders,
            &self.project_files,
            &mut pack_rows,
        );

        let can_export = selected_count > 0 || self.config.pack_include_tree;
        let copy_lbl = if selected_count == 0 && self.config.pack_include_tree {
            "Copy Tree Only"
        } else {
            "Copy for AI"
        };
        let save_lbl = if selected_count == 0 && self.config.pack_include_tree {
            "Save Tree .txt..."
        } else {
            "Save as .txt..."
        };
        let est_note = if selected_count > 0 && self.config.pack_include_line_numbers {
            " (raw; +line #s on export)"
        } else {
            ""
        };

        let mut ignore_folder_req: Option<String> = None;
        let mut ignore_file_req: Option<String> = None;

        // Pin bottom export bar first via bottom_up so it NEVER clips or gets pushed off-screen
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Selected: {selected_count} file(s)  |  Estimated: ~{selected_tokens} tokens{est_note}"
                    ))
                    .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(can_export, theme::primary_button(copy_lbl, p))
                        .clicked()
                    {
                        let (packed, tokens) = packer::pack_context(
                            &self.project_root,
                            &self.project_files,
                            self.config.pack_include_tree,
                            self.config.pack_include_line_numbers,
                            &self.config,
                        );
                        if self.set_clipboard_text(&packed) {
                            let summary = if selected_count == 0 {
                                format!("Copied project structure (~{tokens} tokens) for AI!")
                            } else if self.config.pack_include_tree {
                                format!(
                                    "Copied project tree + {selected_count} file(s) (~{tokens} tokens) for AI!"
                                )
                            } else {
                                format!(
                                    "Copied {selected_count} file(s) (~{tokens} tokens) for AI!"
                                )
                            };
                            self.notify(summary, false);
                        }
                    }

                    if ui
                        .add_enabled(can_export, egui::Button::new(save_lbl))
                        .clicked()
                    {
                        if let Some(save_path) = rfd::FileDialog::new()
                            .set_directory(&self.project_root)
                            .set_file_name("project_context.txt")
                            .add_filter("Text file", &["txt"])
                            .save_file()
                        {
                            let (packed, tokens) = packer::pack_context(
                                &self.project_root,
                                &self.project_files,
                                self.config.pack_include_tree,
                                self.config.pack_include_line_numbers,
                                &self.config,
                            );
                            match std::fs::write(&save_path, &packed) {
                                Ok(()) => {
                                    let fname = save_path
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("file");
                                    self.notify(
                                        format!("Saved '{fname}' (~{tokens} tokens) for AI!"),
                                        false,
                                    );
                                }
                                Err(e) => self.notify(format!("Failed to save file: {e}"), true),
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);

            let list_avail_h = (ui.available_height() - 28.0).max(76.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                theme::fluent_card(p).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.set_min_height(list_avail_h);

                    if self.scanning_files && self.project_files.is_empty() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Scanning project folder in background...")
                                    .color(p.text_secondary),
                            );
                        });
                    } else if pack_rows.is_empty() {
                        ui.label(
                            RichText::new("No matching text files found in current folder.")
                                .color(p.text_secondary),
                        );
                    } else {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let row_height = 20.0;
                        egui::ScrollArea::vertical()
                            .max_height(list_avail_h)
                            .auto_shrink([false, false])
                            .show_rows(ui, row_height, pack_rows.len(), |ui, row_range| {
                                for r_idx in row_range {
                                    ui.push_id(r_idx, |ui| {
                                        let bg_idx = ui.painter().add(egui::Shape::Noop);
                                        let row_resp = ui.allocate_ui_with_layout(
                                            Vec2::new(ui.available_width(), 20.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| match &pack_rows[r_idx] {
                                                PackRow::Folder {
                                                    full_path,
                                                    name,
                                                    depth,
                                                    expanded,
                                                    file_indices,
                                                    total_tokens,
                                                } => {
                                                    let sel_in_dir = file_indices
                                                        .iter()
                                                        .filter(|&&i| self.project_files[i].selected)
                                                        .count();
                                                    let total_in_dir = file_indices.len();
                                                    let state = if sel_in_dir == 0 {
                                                        theme::CheckState::Unchecked
                                                    } else if sel_in_dir == total_in_dir {
                                                        theme::CheckState::Checked
                                                    } else {
                                                        theme::CheckState::Partial
                                                    };

                                                    ui.add_space(4.0);
                                                    if *depth > 0 {
                                                        ui.add_space(*depth as f32 * 18.0);
                                                    }
                                                    if theme::folder_arrow_button(ui, *expanded, p)
                                                    {
                                                        if *expanded {
                                                            self.collapsed_pack_folders
                                                                .insert(full_path.clone());
                                                        } else {
                                                            self.collapsed_pack_folders
                                                                .remove(full_path);
                                                        }
                                                    }
                                                    if theme::fluent_tristate_checkbox(
                                                        ui,
                                                        state,
                                                        RichText::new(format!("{name}/"))
                                                            .monospace()
                                                            .strong()
                                                            .color(p.accent),
                                                        p,
                                                    ) {
                                                        let target =
                                                            state != theme::CheckState::Checked;
                                                        for &i in file_indices {
                                                            self.project_files[i].selected = target;
                                                        }
                                                    }
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            // Keep clear of the vertical scrollbar on the right
                                                            ui.add_space(14.0);
                                                            if theme::icon_ignore_button(
                                                                ui,
                                                                &format!(
                                                                    "Exclude folder '{name}/' in Pack Rules"
                                                                ),
                                                                p,
                                                            ) {
                                                                ignore_folder_req =
                                                                    Some(name.clone());
                                                            }
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "{sel_in_dir}/{total_in_dir} files  |  ~{total_tokens} tok"
                                                                ))
                                                                .size(11.5)
                                                                .color(p.text_secondary),
                                                            );
                                                        },
                                                    );
                                                }
                                                PackRow::File {
                                                    file_idx,
                                                    name,
                                                    depth,
                                                } => {
                                                    let f = &mut self.project_files[*file_idx];
                                                    ui.add_space(*depth as f32 * 18.0 + 26.0);
                                                    theme::fluent_checkbox(
                                                        ui,
                                                        &mut f.selected,
                                                        RichText::new(name).monospace(),
                                                        p,
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            // Keep clear of the vertical scrollbar on the right
                                                            ui.add_space(14.0);
                                                            if theme::icon_ignore_button(
                                                                ui,
                                                                &format!(
                                                                    "Exclude '{name}' in Pack Rules"
                                                                ),
                                                                p,
                                                            ) {
                                                                ignore_file_req =
                                                                    Some(name.clone());
                                                            }
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "~{} tok  ({} B)",
                                                                    f.est_tokens, f.size_bytes
                                                                ))
                                                                .size(11.5)
                                                                .color(p.text_secondary),
                                                            );
                                                        },
                                                    );
                                                }
                                            },
                                        );

                                        let mut row_rect =
                                            row_resp.response.rect.expand2(Vec2::new(0.0, 1.0));
                                        row_rect.max.x -= 12.0;
                                        if ui.rect_contains_pointer(row_rect) {
                                            ui.painter().set(
                                                bg_idx,
                                                egui::Shape::rect_filled(
                                                    row_rect,
                                                    CornerRadius::same(4),
                                                    p.surface_hover,
                                                ),
                                            );
                                        } else if r_idx % 2 == 1 {
                                            let zebra = if self.config.dark_mode {
                                                Color32::from_rgba_unmultiplied(255, 255, 255, 7)
                                            } else {
                                                Color32::from_rgba_unmultiplied(0, 0, 0, 6)
                                            };
                                            ui.painter().set(
                                                bg_idx,
                                                egui::Shape::rect_filled(
                                                    row_rect,
                                                    CornerRadius::same(4),
                                                    zebra,
                                                ),
                                            );
                                        }
                                    });
                                }
                            });
                    }
                });
            });
        });

        if let Some(folder_name) = ignore_folder_req {
            if !self
                .config
                .pack_ignore_folders
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&folder_name))
            {
                self.config.pack_ignore_folders.push(folder_name.clone());
                self.sync_ignore_texts();
                self.save_config();
                self.spawn_scan_project_files(ctx.clone());
                self.notify(format!("Excluded folder '{folder_name}/' in Pack Rules."), false);
            }
        }
        if let Some(file_name) = ignore_file_req {
            if !self
                .config
                .pack_ignore_file_patterns
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&file_name))
            {
                self.config.pack_ignore_file_patterns.push(file_name.clone());
                self.sync_ignore_texts();
                self.save_config();
                self.spawn_scan_project_files(ctx.clone());
                self.notify(format!("Excluded '{file_name}' in Pack Rules."), false);
            }
        }
    }

    fn render_prompt_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &FluentPalette) {
        let is_customized = self.config.custom_prompt.is_some();

        let edit_label = if self.prompt_edit_mode {
            "Done Editing"
        } else {
            "Edit Prompt"
        };
        let chk_label = if self.checking_prompt_update {
            "Checking..."
        } else {
            "Check Prompt Update"
        };

        if ui.available_width() >= 730.0 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Magic System Prompt").size(20.0).strong());
                if is_customized {
                    theme::badge(ui, "CUSTOM", p.warning, p.warning_bg);
                } else {
                    theme::badge(ui, "DEFAULT", p.accent, p.accent_soft);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(theme::primary_button("Copy Prompt", p)).clicked() {
                        let text = self.config.active_prompt().to_string();
                        if self.set_clipboard_text(&text) {
                            self.notify("Magic Prompt copied to clipboard!", false);
                        }
                    }
                    if ui.button(edit_label).clicked() {
                        self.prompt_edit_mode = !self.prompt_edit_mode;
                        if self.prompt_edit_mode {
                            self.prompt_draft = self.config.active_prompt().to_string();
                        }
                    }
                    if ui
                        .add_enabled(is_customized, egui::Button::new("Reset to Default"))
                        .clicked()
                    {
                        self.config.custom_prompt = None;
                        self.prompt_draft = MAGIC_PROMPT.to_string();
                        self.save_config();
                        self.notify("Prompt reset to built-in default.", false);
                    }
                    if ui
                        .add_enabled(!self.checking_prompt_update, egui::Button::new(chk_label))
                        .clicked()
                    {
                        self.spawn_check_prompt_update(false, ctx.clone());
                    }
                });
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Magic System Prompt").size(20.0).strong());
                if is_customized {
                    theme::badge(ui, "CUSTOM", p.warning, p.warning_bg);
                } else {
                    theme::badge(ui, "DEFAULT", p.accent, p.accent_soft);
                }
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.checking_prompt_update, egui::Button::new(chk_label))
                    .clicked()
                {
                    self.spawn_check_prompt_update(false, ctx.clone());
                }
                if ui
                    .add_enabled(is_customized, egui::Button::new("Reset to Default"))
                    .clicked()
                {
                    self.config.custom_prompt = None;
                    self.prompt_draft = MAGIC_PROMPT.to_string();
                    self.save_config();
                    self.notify("Prompt reset to built-in default.", false);
                }
                if ui.button(edit_label).clicked() {
                    self.prompt_edit_mode = !self.prompt_edit_mode;
                    if self.prompt_edit_mode {
                        self.prompt_draft = self.config.active_prompt().to_string();
                    }
                }
                if ui.add(theme::primary_button("Copy Prompt", p)).clicked() {
                    let text = self.config.active_prompt().to_string();
                    if self.set_clipboard_text(&text) {
                        self.notify("Magic Prompt copied to clipboard!", false);
                    }
                }
            });
        }

        ui.label(
            RichText::new(
                "Paste this once at the start of any AI chat. You can customize it freely or fetch prompt updates from GitHub without redownloading the app.",
            )
            .color(p.text_secondary),
        );
        ui.add_space(8.0);

        // Confirmation banner for applying an updated prompt fetched from GitHub
        if let Some(new_prompt) = self.pending_prompt_update.clone() {
            egui::Frame::new()
                .fill(p.accent_soft)
                .stroke(Stroke::new(1.0_f32, p.accent))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("A newer Magic Prompt was found on GitHub (PROMPT.md).")
                                .color(p.text_primary)
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Dismiss").clicked() {
                                self.pending_prompt_update = None;
                            }
                            if ui
                                .add(theme::primary_button("Apply Updated Prompt", p))
                                .clicked()
                            {
                                self.config.custom_prompt = Some(new_prompt.clone());
                                self.prompt_draft = new_prompt;
                                self.pending_prompt_update = None;
                                self.save_config();
                                self.notify("Magic Prompt updated from GitHub!", false);
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }

        // Syntax-highlighted prompt viewer or persistent multiline editor
        theme::fluent_card(p).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.prompt_edit_mode {
                    let resp = ui.add(
                        egui::TextEdit::multiline(&mut self.prompt_draft)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(22)
                            .desired_width(f32::INFINITY),
                    );
                    if resp.changed() {
                        if self.prompt_draft.trim() == MAGIC_PROMPT.trim() {
                            self.config.custom_prompt = None;
                        } else {
                            self.config.custom_prompt = Some(self.prompt_draft.clone());
                        }
                        self.save_config();
                    }
                } else {
                    // Syntax-highlighted prompt view emphasizing @@ protocol directives
                    egui::Frame::new()
                        .fill(p.canvas_bg)
                        .stroke(Stroke::new(1.0_f32, p.card_border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            let prompt_text = self.config.active_prompt().to_string();
                            for line in prompt_text.lines() {
                                let trimmed = line.trim();
                                let rich = if trimmed.starts_with("@@") {
                                    RichText::new(line)
                                        .monospace()
                                        .color(p.accent)
                                        .strong()
                                        .size(12.5)
                                } else if trimmed == "PROTOCOL:" || trimmed == "STRICT RULES:" {
                                    RichText::new(line)
                                        .monospace()
                                        .color(p.warning)
                                        .strong()
                                        .size(13.0)
                                } else if trimmed.starts_with('<') && trimmed.ends_with('>') {
                                    RichText::new(line)
                                        .monospace()
                                        .color(p.success)
                                        .size(12.5)
                                } else if trimmed.starts_with("- ") {
                                    RichText::new(line)
                                        .monospace()
                                        .color(p.text_primary)
                                        .size(12.5)
                                } else if trimmed.starts_with('(')
                                    || trimmed.starts_with("1.")
                                    || trimmed.starts_with("2.")
                                    || trimmed.starts_with("3.")
                                    || trimmed.starts_with("4.")
                                {
                                    RichText::new(line)
                                        .monospace()
                                        .color(p.text_secondary)
                                        .strong()
                                        .size(12.5)
                                } else {
                                    RichText::new(line)
                                        .monospace()
                                        .color(p.text_primary)
                                        .size(12.5)
                                };
                                ui.label(rich);
                            }
                        });
                }
            });
        });
    }

    fn render_history_tab(&mut self, ui: &mut egui::Ui, p: &FluentPalette) {
        // Prune any selected IDs that no longer exist
        let valid_ids: HashSet<String> = self
            .history_records
            .iter()
            .map(|r| r.manifest.id.clone())
            .collect();
        self.selected_history_ids.retain(|id| valid_ids.contains(id));

        let clear_btn_lbl = if self.config.history_current_project_only {
            "Clear Project History"
        } else {
            "Clear All History"
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new("Backup History & Undo").size(20.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    self.history_records = self.load_visible_history();
                }
                if !self.history_records.is_empty() && ui.button(clear_btn_lbl).clicked() {
                    self.confirm_action = Some(ConfirmAction::ClearAllHistory);
                }
                if theme::fluent_checkbox(
                    ui,
                    &mut self.config.history_current_project_only,
                    "Current Project Only",
                    p,
                )
                .changed()
                {
                    self.save_config();
                    self.selected_history_ids.clear();
                    self.expanded_snapshot_id = None;
                    self.history_records = self.load_visible_history();
                }
            });
        });
        ui.add_space(10.0);

        if self.history_records.is_empty() {
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let empty_msg = if self.config.history_current_project_only {
                    "No backups recorded for this project yet. Uncheck 'Current Project Only' to view snapshots from other projects."
                } else {
                    "No backups recorded yet. Snapshots are created automatically before each Apply."
                };
                ui.label(RichText::new(empty_msg).color(p.text_secondary));
            });
            return;
        }

        let q = self.history_filter.to_lowercase();
        let filtered_records: Vec<BackupRecord> = self
            .history_records
            .iter()
            .filter(|rec| {
                if q.is_empty() {
                    return true;
                }
                rec.manifest.summary.to_lowercase().contains(&q)
                    || rec.manifest.status.to_lowercase().contains(&q)
                    || rec.manifest.formatted_time.to_lowercase().contains(&q)
                    || rec.manifest.project_root.to_lowercase().contains(&q)
                    || rec.manifest.operations.iter().any(|op| {
                        op.target.to_lowercase().contains(&q)
                            || op.badge.to_lowercase().contains(&q)
                    })
            })
            .cloned()
            .collect();

        // Responsive search bar & smart bulk action bar (separates APPLIED vs RESTORED cleanly)
        let selected_all: Vec<BackupRecord> = self
            .history_records
            .iter()
            .filter(|r| self.selected_history_ids.contains(&r.manifest.id))
            .cloned()
            .collect();
        let selected_applied: Vec<BackupRecord> = selected_all
            .iter()
            .filter(|r| r.manifest.status != "RESTORED")
            .cloned()
            .collect();
        let selected_restored: Vec<BackupRecord> = selected_all
            .iter()
            .filter(|r| r.manifest.status == "RESTORED")
            .cloned()
            .collect();

        theme::fluent_card(p).show(ui, |ui| {
            let avail_w = ui.available_width();
            let sel_count = selected_all.len();
            let mut needed_btn_w = if sel_count > 0 { 360.0 } else { 140.0 };
            if !selected_applied.is_empty() {
                needed_btn_w += 165.0;
            }
            if !selected_restored.is_empty() {
                needed_btn_w += 165.0;
            }

            if avail_w >= needed_btn_w + 220.0 {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Search:").color(p.text_secondary).size(13.0));
                    let input_w = (avail_w - needed_btn_w - 75.0).clamp(150.0, 290.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.history_filter)
                            .hint_text("Filter by file, status, time, or path...")
                            .margin(Margin::symmetric(10, 6))
                            .desired_width(input_w),
                    );
                    if !self.history_filter.is_empty() && theme::icon_clear_button(ui, p) {
                        self.history_filter.clear();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if sel_count > 0 {
                            let del_btn = egui::Button::new(
                                RichText::new(format!("Delete Selected ({sel_count})"))
                                    .color(p.danger)
                                    .strong(),
                            )
                            .fill(p.danger_bg)
                            .stroke(Stroke::new(1.0_f32, p.danger))
                            .corner_radius(CornerRadius::same(6));

                            if ui.add(del_btn).clicked() {
                                self.confirm_action = Some(ConfirmAction::DeleteSelectedSnapshots(
                                    selected_all.clone(),
                                ));
                            }

                            if !selected_restored.is_empty()
                                && ui
                                    .add(theme::primary_button(
                                        &format!("Re-apply Selected ({})", selected_restored.len()),
                                        p,
                                    ))
                                    .clicked()
                            {
                                self.confirm_action = Some(ConfirmAction::ReapplySelectedSnapshots(
                                    selected_restored.clone(),
                                ));
                            }

                            if !selected_applied.is_empty()
                                && ui
                                    .add(theme::primary_button(
                                        &format!("Restore Selected ({})", selected_applied.len()),
                                        p,
                                    ))
                                    .clicked()
                            {
                                self.confirm_action = Some(ConfirmAction::RestoreSelectedSnapshots(
                                    selected_applied.clone(),
                                ));
                            }

                            if ui.button("Clear Selection").clicked() {
                                self.selected_history_ids.clear();
                            }
                        }

                        if ui.button("Select Visible").clicked() {
                            for r in &filtered_records {
                                self.selected_history_ids.insert(r.manifest.id.clone());
                            }
                        }
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Search:").color(p.text_secondary).size(13.0));
                    let clear_reserve = if self.history_filter.is_empty() {
                        0.0
                    } else {
                        32.0
                    };
                    let input_w = (ui.available_width() - clear_reserve - 6.0).max(120.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.history_filter)
                            .hint_text("Filter by file, status, time, or path...")
                            .margin(Margin::symmetric(10, 6))
                            .desired_width(input_w),
                    );
                    if !self.history_filter.is_empty() && theme::icon_clear_button(ui, p) {
                        self.history_filter.clear();
                    }
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Select Visible").clicked() {
                        for r in &filtered_records {
                            self.selected_history_ids.insert(r.manifest.id.clone());
                        }
                    }
                    if sel_count > 0 {
                        if ui.button("Clear Selection").clicked() {
                            self.selected_history_ids.clear();
                        }
                        if !selected_applied.is_empty()
                            && ui
                                .add(theme::primary_button(
                                    &format!("Restore Selected ({})", selected_applied.len()),
                                    p,
                                ))
                                .clicked()
                        {
                            self.confirm_action = Some(ConfirmAction::RestoreSelectedSnapshots(
                                selected_applied.clone(),
                            ));
                        }
                        if !selected_restored.is_empty()
                            && ui
                                .add(theme::primary_button(
                                    &format!("Re-apply Selected ({})", selected_restored.len()),
                                    p,
                                ))
                                .clicked()
                        {
                            self.confirm_action = Some(ConfirmAction::ReapplySelectedSnapshots(
                                selected_restored.clone(),
                            ));
                        }
                        let del_btn = egui::Button::new(
                            RichText::new(format!("Delete Selected ({sel_count})"))
                                .color(p.danger)
                                .strong(),
                        )
                        .fill(p.danger_bg)
                        .stroke(Stroke::new(1.0_f32, p.danger))
                        .corner_radius(CornerRadius::same(6));
                        if ui.add(del_btn).clicked() {
                            self.confirm_action = Some(ConfirmAction::DeleteSelectedSnapshots(
                                selected_all.clone(),
                            ));
                        }
                    }
                });
            }
        });
        ui.add_space(8.0);

        let mut copy_patch_text: Option<String> = None;
        let mut reload_patch_text: Option<String> = None;

        let pill_tab_btn = |label: &str, active: bool| -> egui::Button<'static> {
            egui::Button::new(
                RichText::new(label.to_string())
                    .color(if active { p.accent_text } else { p.text_primary })
                    .strong()
                    .size(12.5),
            )
            .fill(if active { p.accent } else { p.control_bg })
            .stroke(if active {
                Stroke::NONE
            } else {
                Stroke::new(1.0_f32, p.control_border)
            })
            .corner_radius(CornerRadius::same(6))
        };

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin {
                    left: 2,
                    right: 14,
                    top: 0,
                    bottom: 8,
                })
                .show(ui, |ui| {
                    if filtered_records.is_empty() {
                        theme::fluent_card(p).show(ui, |ui| {
                            ui.label(
                                RichText::new("No backup snapshots match your search filter.")
                                    .color(p.text_secondary),
                            );
                        });
                    }

                    for rec in &filtered_records {
                        let is_expanded =
                            self.expanded_snapshot_id.as_deref() == Some(rec.manifest.id.as_str());
                        let mut is_selected =
                            self.selected_history_ids.contains(&rec.manifest.id);

                        ui.push_id(&rec.manifest.id, |ui| {
                        theme::fluent_card(p).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());

                            // Row 1: Responsive header (single row on wide screens, clean 2 rows on narrow screens)
                            let card_w = ui.available_width();
                            let inspect_lbl = if is_expanded { "Hide Details" } else { "Inspect" };
                            let (st_fg, st_bg) = match rec.manifest.status.as_str() {
                                "RESTORED" => (p.warning, p.warning_bg),
                                "PARTIAL" | "ERROR" => (p.danger, p.danger_bg),
                                _ => (p.success, p.success_bg),
                            };

                            if card_w >= 680.0 {
                                ui.horizontal(|ui| {
                                    if theme::fluent_checkbox(ui, &mut is_selected, "", p).changed()
                                    {
                                        if is_selected {
                                            self.selected_history_ids.insert(rec.manifest.id.clone());
                                        } else {
                                            self.selected_history_ids.remove(&rec.manifest.id);
                                        }
                                    }
                                    theme::badge(ui, &rec.manifest.status, st_fg, st_bg);
                                    ui.label(
                                        RichText::new(&rec.manifest.formatted_time)
                                            .color(p.accent)
                                            .monospace()
                                            .size(11.5),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "| {} item(s)",
                                            rec.manifest.entries.len()
                                        ))
                                        .size(11.5)
                                        .color(p.text_secondary),
                                    );

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Delete").clicked() {
                                                self.confirm_action = Some(
                                                    ConfirmAction::DeleteSingleSnapshot(rec.clone()),
                                                );
                                            }
                                            if rec.manifest.status == "RESTORED" {
                                                if ui
                                                    .add(theme::primary_button("Re-apply", p))
                                                    .clicked()
                                                {
                                                    self.confirm_action = Some(
                                                        ConfirmAction::ReapplySingleSnapshot(
                                                            rec.clone(),
                                                        ),
                                                    );
                                                }
                                            } else if ui
                                                .add(theme::primary_button("Restore Snapshot", p))
                                                .clicked()
                                            {
                                                self.confirm_action = Some(
                                                    ConfirmAction::RestoreSingleSnapshot(
                                                        rec.clone(),
                                                    ),
                                                );
                                            }
                                            if ui.button(inspect_lbl).clicked() {
                                                if is_expanded {
                                                    self.expanded_snapshot_id = None;
                                                } else {
                                                    self.expanded_snapshot_id =
                                                        Some(rec.manifest.id.clone());
                                                    self.selected_history_op_idx = 0;
                                                }
                                            }
                                        },
                                    );
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    if theme::fluent_checkbox(ui, &mut is_selected, "", p).changed()
                                    {
                                        if is_selected {
                                            self.selected_history_ids.insert(rec.manifest.id.clone());
                                        } else {
                                            self.selected_history_ids.remove(&rec.manifest.id);
                                        }
                                    }
                                    theme::badge(ui, &rec.manifest.status, st_fg, st_bg);
                                    ui.label(
                                        RichText::new(&rec.manifest.formatted_time)
                                            .color(p.accent)
                                            .monospace()
                                            .size(11.5),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "| {} item(s)",
                                            rec.manifest.entries.len()
                                        ))
                                        .size(11.5)
                                        .color(p.text_secondary),
                                    );
                                });
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui.button(inspect_lbl).clicked() {
                                        if is_expanded {
                                            self.expanded_snapshot_id = None;
                                        } else {
                                            self.expanded_snapshot_id =
                                                Some(rec.manifest.id.clone());
                                            self.selected_history_op_idx = 0;
                                        }
                                    }
                                    if rec.manifest.status == "RESTORED" {
                                        if ui.add(theme::primary_button("Re-apply", p)).clicked() {
                                            self.confirm_action = Some(
                                                ConfirmAction::ReapplySingleSnapshot(rec.clone()),
                                            );
                                        }
                                    } else if ui
                                        .add(theme::primary_button("Restore Snapshot", p))
                                        .clicked()
                                    {
                                        self.confirm_action = Some(
                                            ConfirmAction::RestoreSingleSnapshot(rec.clone()),
                                        );
                                    }
                                    if ui.button("Delete").clicked() {
                                        self.confirm_action = Some(
                                            ConfirmAction::DeleteSingleSnapshot(rec.clone()),
                                        );
                                    }
                                });
                            }

                            ui.add_space(6.0);

                            // Row 2: Wrapped operation badges and filenames (wraps cleanly on small screens)
                            ui.horizontal_wrapped(|ui| {
                                if !rec.manifest.operations.is_empty() {
                                    for op in rec.manifest.operations.iter().take(6) {
                                        let (fg, bg) = match op.badge.as_str() {
                                            "NEW" => (p.success, p.success_bg),
                                            "EDIT" => (p.info, p.info_bg),
                                            "DEL" => (p.danger, p.danger_bg),
                                            _ => (p.warning, p.warning_bg),
                                        };
                                        theme::badge(ui, &op.badge, fg, bg);
                                        ui.label(
                                            RichText::new(&op.target)
                                                .monospace()
                                                .strong()
                                                .size(12.5),
                                        );
                                    }
                                    if rec.manifest.operations.len() > 6 {
                                        ui.label(
                                            RichText::new(format!(
                                                "+{} more",
                                                rec.manifest.operations.len() - 6
                                            ))
                                            .color(p.text_secondary)
                                            .size(11.5),
                                        );
                                    }
                                } else {
                                    let mut parts = rec.manifest.summary.splitn(2, ' ');
                                    let first = parts.next().unwrap_or("");
                                    let rest = parts.next().unwrap_or("");
                                    if matches!(first, "NEW" | "EDIT" | "DEL" | "MOV") {
                                        let (fg, bg) = match first {
                                            "NEW" => (p.success, p.success_bg),
                                            "EDIT" => (p.info, p.info_bg),
                                            "DEL" => (p.danger, p.danger_bg),
                                            _ => (p.warning, p.warning_bg),
                                        };
                                        theme::badge(ui, first, fg, bg);
                                        ui.label(
                                            RichText::new(rest).monospace().strong().size(13.0),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new(&rec.manifest.summary)
                                                .strong()
                                                .size(13.5),
                                        );
                                    }
                                }
                            });

                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(format!("Root: {}", rec.manifest.project_root))
                                    .size(11.0)
                                    .color(p.text_secondary),
                            );

                            // Expandable details inspector with virtualized scrolling
                            if is_expanded {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(6.0);

                                ui.horizontal(|ui| {
                                    let ba_active =
                                        self.history_detail_tab == HistoryDetailTab::BeforeAfter;
                                    let raw_active =
                                        self.history_detail_tab == HistoryDetailTab::RawPatch;

                                    if ui.add(pill_tab_btn("Before / After", ba_active)).clicked() {
                                        self.history_detail_tab = HistoryDetailTab::BeforeAfter;
                                    }
                                    if ui
                                        .add(pill_tab_btn("Original AI Patch", raw_active))
                                        .clicked()
                                    {
                                        self.history_detail_tab = HistoryDetailTab::RawPatch;
                                    }

                                    if raw_active && !rec.manifest.raw_patch.is_empty() {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.button("Load in Patch Applier").clicked() {
                                                    reload_patch_text =
                                                        Some(rec.manifest.raw_patch.clone());
                                                }
                                                if ui.button("Copy AI Patch").clicked() {
                                                    copy_patch_text =
                                                        Some(rec.manifest.raw_patch.clone());
                                                }
                                            },
                                        );
                                    }
                                });

                                ui.add_space(8.0);

                                if !rec.manifest.errors.is_empty() {
                                    egui::Frame::new()
                                        .fill(p.danger_bg)
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            for err in &rec.manifest.errors {
                                                ui.label(
                                                    RichText::new(format!("Error: {err}"))
                                                        .color(p.danger)
                                                        .size(12.0),
                                                );
                                            }
                                        });
                                    ui.add_space(6.0);
                                }

                                match self.history_detail_tab {
                                    HistoryDetailTab::BeforeAfter => {
                                        if rec.manifest.operations.is_empty() {
                                            ui.label(
                                                RichText::new("Detailed before/after preview is available for patches applied in v1.0.0+.")
                                                    .color(p.text_secondary)
                                                    .size(12.0),
                                            );
                                        } else {
                                            if rec.manifest.operations.len() > 1 {
                                                ui.horizontal_wrapped(|ui| {
                                                    for (idx, op) in
                                                        rec.manifest.operations.iter().enumerate()
                                                    {
                                                        let active =
                                                            self.selected_history_op_idx == idx;
                                                        let lbl =
                                                            format!("[{}] {}", op.badge, op.target);
                                                        if ui.add(pill_tab_btn(&lbl, active)).clicked()
                                                        {
                                                            self.selected_history_op_idx = idx;
                                                        }
                                                    }
                                                });
                                                ui.add_space(6.0);
                                            }

                                            let idx = self
                                                .selected_history_op_idx
                                                .min(rec.manifest.operations.len() - 1);
                                            let op = &rec.manifest.operations[idx];

                                            ui.horizontal(|ui| {
                                                let (fg, bg) = match op.badge.as_str() {
                                                    "NEW" => (p.success, p.success_bg),
                                                    "EDIT" => (p.info, p.info_bg),
                                                    "DEL" => (p.danger, p.danger_bg),
                                                    _ => (p.warning, p.warning_bg),
                                                };
                                                theme::badge(ui, &op.badge, fg, bg);
                                                ui.label(
                                                    RichText::new(&op.target).monospace().strong(),
                                                );
                                                if op.added_lines > 0 {
                                                    ui.label(
                                                        RichText::new(format!("+{}", op.added_lines))
                                                            .color(p.success)
                                                            .monospace()
                                                            .strong(),
                                                    );
                                                }
                                                if op.removed_lines > 0 {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "-{}",
                                                            op.removed_lines
                                                        ))
                                                        .color(p.danger)
                                                        .monospace()
                                                        .strong(),
                                                    );
                                                }
                                            });
                                            ui.add_space(6.0);

                                            let before_lines: Vec<&str> = op
                                                .before_preview
                                                .as_deref()
                                                .map(|s| s.lines().collect())
                                                .unwrap_or_default();
                                            let after_lines: Vec<&str> = op
                                                .after_preview
                                                .as_deref()
                                                .map(|s| s.lines().collect())
                                                .unwrap_or_default();

                                            ui.columns(2, |cols| {
                                                egui::Frame::new()
                                                    .fill(p.canvas_bg)
                                                    .stroke(Stroke::new(1.0_f32, p.card_border))
                                                    .corner_radius(CornerRadius::same(6))
                                                    .inner_margin(Margin::same(10))
                                                    .show(&mut cols[0], |ui| {
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new("BEFORE")
                                                                    .color(p.danger)
                                                                    .strong()
                                                                    .size(11.5),
                                                            );
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "{} line(s)",
                                                                            before_lines.len()
                                                                        ))
                                                                        .size(11.0)
                                                                        .color(p.text_secondary),
                                                                    );
                                                                },
                                                            );
                                                        });
                                                        ui.separator();
                                                        if op.before_preview.is_none() {
                                                            ui.label(
                                                                RichText::new("(File did not exist)")
                                                                    .monospace()
                                                                    .size(11.5)
                                                                    .color(p.text_secondary),
                                                            );
                                                        } else {
                                                            egui::ScrollArea::both()
                                                                .id_salt(format!(
                                                                    "before_{}_{}",
                                                                    rec.manifest.id, idx
                                                                ))
                                                                .max_height(210.0)
                                                                .show_rows(
                                                                    ui,
                                                                    16.0,
                                                                    before_lines.len().max(1),
                                                                    |ui, range| {
                                                                        for ln in range {
                                                                            if let Some(txt) =
                                                                                before_lines.get(ln)
                                                                            {
                                                                                ui.label(
                                                                                    RichText::new(format!(
                                                                                        "{:>4} | {txt}",
                                                                                        ln + 1
                                                                                    ))
                                                                                    .monospace()
                                                                                    .size(11.5)
                                                                                    .color(p.text_primary),
                                                                                );
                                                                            }
                                                                        }
                                                                    },
                                                                );
                                                        }
                                                    });

                                                egui::Frame::new()
                                                    .fill(p.canvas_bg)
                                                    .stroke(Stroke::new(1.0_f32, p.card_border))
                                                    .corner_radius(CornerRadius::same(6))
                                                    .inner_margin(Margin::same(10))
                                                    .show(&mut cols[1], |ui| {
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new("AFTER")
                                                                    .color(p.success)
                                                                    .strong()
                                                                    .size(11.5),
                                                            );
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "{} line(s)",
                                                                            after_lines.len()
                                                                        ))
                                                                        .size(11.0)
                                                                        .color(p.text_secondary),
                                                                    );
                                                                },
                                                            );
                                                        });
                                                        ui.separator();
                                                        if op.after_preview.is_none() {
                                                            ui.label(
                                                                RichText::new("(Deleted)")
                                                                    .monospace()
                                                                    .size(11.5)
                                                                    .color(p.text_secondary),
                                                            );
                                                        } else {
                                                            egui::ScrollArea::both()
                                                                .id_salt(format!(
                                                                    "after_{}_{}",
                                                                    rec.manifest.id, idx
                                                                ))
                                                                .max_height(210.0)
                                                                .show_rows(
                                                                    ui,
                                                                    16.0,
                                                                    after_lines.len().max(1),
                                                                    |ui, range| {
                                                                        for ln in range {
                                                                            if let Some(txt) =
                                                                                after_lines.get(ln)
                                                                            {
                                                                                ui.label(
                                                                                    RichText::new(format!(
                                                                                        "{:>4} | {txt}",
                                                                                        ln + 1
                                                                                    ))
                                                                                    .monospace()
                                                                                    .size(11.5)
                                                                                    .color(p.text_primary),
                                                                                );
                                                                            }
                                                                        }
                                                                    },
                                                                );
                                                        }
                                                    });
                                            });
                                        }
                                    }
                                    HistoryDetailTab::RawPatch => {
                                        egui::Frame::new()
                                            .fill(p.canvas_bg)
                                            .stroke(Stroke::new(1.0_f32, p.card_border))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::same(10))
                                            .show(ui, |ui| {
                                                ui.set_min_width(ui.available_width());
                                                if rec.manifest.raw_patch.is_empty() {
                                                    ui.label(
                                                        RichText::new("Raw AI patch was not saved for this older snapshot.")
                                                            .color(p.text_secondary)
                                                            .size(12.0),
                                                    );
                                                } else {
                                                    let raw_lines: Vec<&str> =
                                                        rec.manifest.raw_patch.lines().collect();
                                                    egui::ScrollArea::both()
                                                        .id_salt(format!("raw_{}", rec.manifest.id))
                                                        .max_height(230.0)
                                                        .show_rows(
                                                            ui,
                                                            16.0,
                                                            raw_lines.len().max(1),
                                                            |ui, range| {
                                                                for ln in range {
                                                                    if let Some(line) =
                                                                        raw_lines.get(ln)
                                                                    {
                                                                        let col = if line
                                                                            .trim()
                                                                            .starts_with("@@")
                                                                        {
                                                                            p.accent
                                                                        } else {
                                                                            p.text_primary
                                                                        };
                                                                        ui.label(
                                                                            RichText::new(*line)
                                                                                .monospace()
                                                                                .size(12.0)
                                                                                .color(col),
                                                                        );
                                                                    }
                                                                }
                                                            },
                                                        );
                                                }
                                            });
                                    }
                                }
                            }
                        });
                        });
                        ui.add_space(8.0);
                    }
                });
        });

        if let Some(txt) = copy_patch_text {
            if self.set_clipboard_text(&txt) {
                self.notify("Original AI patch copied to clipboard!", false);
            }
        }

        if let Some(txt) = reload_patch_text {
            self.raw_input = txt;
            self.refresh_preview();
            self.active_tab = ActiveTab::Patch;
            self.notify("Loaded patch into Patch Applier.", false);
        }
    }

    fn render_confirm_modal(&mut self, ctx: &egui::Context, p: &FluentPalette) {
        if let Some((err_details, raw_patch)) = self.reapply_error_dialog.clone() {
            let mut close_err = false;
            let mut load_in_applier = false;
            egui::Window::new("Re-apply Conflict / Error")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size([520.0, 260.0])
                .frame(
                    egui::Frame::new()
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.5_f32, p.danger))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("Re-apply was safely aborted (no files were corrupted):")
                            .color(p.danger)
                            .strong()
                            .size(13.5),
                    );
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(p.canvas_bg)
                        .stroke(Stroke::new(1.0_f32, p.card_border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            egui::ScrollArea::both()
                                .id_salt("reapply_err_scroll")
                                .max_height(150.0)
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&err_details)
                                            .monospace()
                                            .size(12.0)
                                            .color(p.text_primary),
                                    );
                                });
                        });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Close").clicked() {
                                close_err = true;
                            }
                            if !raw_patch.trim().is_empty()
                                && ui
                                    .add(theme::primary_button("Load in Patch Applier", p))
                                    .clicked()
                            {
                                load_in_applier = true;
                                close_err = true;
                            }
                        });
                    });
                });

            if load_in_applier {
                self.raw_input = raw_patch;
                self.refresh_preview();
                self.active_tab = ActiveTab::Patch;
            }
            if close_err {
                self.reapply_error_dialog = None;
            }
            return;
        }

        let Some(action) = self.confirm_action.clone() else {
            return;
        };

        let mut close_modal = false;
        let mut confirmed = false;

        let is_positive = matches!(
            action,
            ConfirmAction::RestoreSingleSnapshot(_)
                | ConfirmAction::RestoreSelectedSnapshots(_)
                | ConfirmAction::ReapplySingleSnapshot(_)
                | ConfirmAction::ReapplySelectedSnapshots(_)
        );
        let title = match &action {
            ConfirmAction::RestoreSingleSnapshot(_) => "Confirm Restore",
            ConfirmAction::RestoreSelectedSnapshots(_) => "Confirm Batch Restore",
            ConfirmAction::ReapplySingleSnapshot(_) => "Confirm Re-apply",
            ConfirmAction::ReapplySelectedSnapshots(_) => "Confirm Batch Re-apply",
            _ => "Confirm Deletion",
        };
        let border_col = if is_positive { p.accent } else { p.danger };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size([440.0, 165.0])
            .frame(
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.5_f32, border_col))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                let msg = match &action {
                    ConfirmAction::DeleteSingleSnapshot(rec) => format!(
                        "Are you sure you want to permanently delete snapshot '{}' ({})?",
                        rec.manifest.summary, rec.manifest.formatted_time
                    ),
                    ConfirmAction::DeleteSelectedSnapshots(list) => format!(
                        "Are you sure you want to permanently delete {} selected backup snapshot(s)?",
                        list.len()
                    ),
                    ConfirmAction::RestoreSingleSnapshot(rec) => format!(
                        "Restore snapshot '{}' ({})? Affected files will be reverted and this snapshot will remain in history marked as RESTORED.",
                        rec.manifest.summary, rec.manifest.formatted_time
                    ),
                    ConfirmAction::RestoreSelectedSnapshots(list) => format!(
                        "Restore {} selected APPLIED snapshot(s)? They will be applied from newest to oldest and remain in history marked as RESTORED.",
                        list.len()
                    ),
                    ConfirmAction::ReapplySingleSnapshot(rec) => format!(
                        "Re-apply snapshot '{}' ({})? Its patch will be validated against your current project files and marked as APPLIED.",
                        rec.manifest.summary, rec.manifest.formatted_time
                    ),
                    ConfirmAction::ReapplySelectedSnapshots(list) => format!(
                        "Re-apply {} selected RESTORED snapshot(s)? They will be validated and applied from oldest to newest.",
                        list.len()
                    ),
                    ConfirmAction::ClearAllHistory => {
                        if self.config.history_current_project_only {
                            format!(
                                "Are you sure you want to permanently delete all {} backup snapshot(s) for the current project? Other projects' history will remain intact.",
                                self.history_records.len()
                            )
                        } else {
                            format!(
                                "Are you sure you want to permanently delete ALL {} backup snapshot(s) across all projects? This cannot be undone.",
                                self.history_records.len()
                            )
                        }
                    }
                };

                ui.label(RichText::new(msg).color(p.text_primary).size(13.5));
                ui.add_space(16.0);
                ui.separator();
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm_btn = match &action {
                            ConfirmAction::RestoreSingleSnapshot(_)
                            | ConfirmAction::RestoreSelectedSnapshots(_) => {
                                theme::primary_button("Confirm Restore", p)
                            }
                            ConfirmAction::ReapplySingleSnapshot(_)
                            | ConfirmAction::ReapplySelectedSnapshots(_) => {
                                theme::primary_button("Confirm Re-apply", p)
                            }
                            _ => egui::Button::new(
                                RichText::new("Confirm Delete")
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(Color32::from_rgb(200, 45, 45))
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6)),
                        };

                        if ui.add(confirm_btn).clicked() {
                            confirmed = true;
                            close_modal = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if confirmed {
            match action {
                ConfirmAction::DeleteSingleSnapshot(rec) => match backup::delete_snapshot(&rec) {
                    Ok(()) => {
                        self.selected_history_ids.remove(&rec.manifest.id);
                        if self.expanded_snapshot_id.as_deref() == Some(rec.manifest.id.as_str()) {
                            self.expanded_snapshot_id = None;
                        }
                        self.history_records = self.load_visible_history();
                        self.notify("Snapshot deleted.", false);
                    }
                    Err(e) => self.notify(e, true),
                },
                ConfirmAction::DeleteSelectedSnapshots(list) => {
                    let mut del_count = 0usize;
                    for rec in list {
                        if backup::delete_snapshot(&rec).is_ok() {
                            del_count += 1;
                            self.selected_history_ids.remove(&rec.manifest.id);
                            if self.expanded_snapshot_id.as_deref()
                                == Some(rec.manifest.id.as_str())
                            {
                                self.expanded_snapshot_id = None;
                            }
                        }
                    }
                    self.history_records = self.load_visible_history();
                    self.notify(format!("Deleted {del_count} snapshot(s)."), false);
                }
                ConfirmAction::RestoreSingleSnapshot(rec) => match backup::restore_snapshot(&rec) {
                    Ok(n) => {
                        self.selected_history_ids.remove(&rec.manifest.id);
                        self.history_records = self.load_visible_history();
                        self.files_loaded = false;
                        self.notify(
                            format!("Restored {n} item(s) from snapshot {}!", rec.manifest.id),
                            false,
                        );
                    }
                    Err(e) => self.notify(e, true),
                },
                ConfirmAction::RestoreSelectedSnapshots(mut list) => {
                    // Restore newest-to-oldest so overlapping file edits end at the pre-oldest state
                    list.sort_by(|a, b| {
                        b.manifest
                            .timestamp_secs
                            .cmp(&a.manifest.timestamp_secs)
                            .then_with(|| b.manifest.id.cmp(&a.manifest.id))
                    });
                    let mut total_items = 0usize;
                    let mut snap_ok = 0usize;
                    let mut last_err = None;
                    for rec in &list {
                        match backup::restore_snapshot(rec) {
                            Ok(n) => {
                                total_items += n;
                                snap_ok += 1;
                            }
                            Err(e) => last_err = Some(e),
                        }
                    }
                    self.selected_history_ids.clear();
                    self.history_records = self.load_visible_history();
                    self.files_loaded = false;
                    if let Some(err) = last_err {
                        self.notify(
                            format!("Restored {snap_ok} snapshot(s), but encountered error: {err}"),
                            true,
                        );
                    } else {
                        self.notify(
                            format!(
                                "Restored {snap_ok} snapshot(s) ({total_items} file/folder item(s))!"
                            ),
                            false,
                        );
                    }
                }
                ConfirmAction::ReapplySingleSnapshot(rec) => {
                    match applier::reapply_snapshot(&rec, &self.config) {
                        Ok(n) => {
                            self.selected_history_ids.remove(&rec.manifest.id);
                            self.history_records = self.load_visible_history();
                            self.files_loaded = false;
                            self.notify(
                                format!(
                                    "Re-applied snapshot {} ({n} operation(s))!",
                                    rec.manifest.id
                                ),
                                false,
                            );
                        }
                        Err(e) => {
                            self.history_records = self.load_visible_history();
                            self.reapply_error_dialog = Some((e, rec.manifest.raw_patch));
                        }
                    }
                }
                ConfirmAction::ReapplySelectedSnapshots(mut list) => {
                    // Re-apply oldest-to-newest so dependent sequential patches stack cleanly
                    list.sort_by(|a, b| {
                        a.manifest
                            .timestamp_secs
                            .cmp(&b.manifest.timestamp_secs)
                            .then_with(|| a.manifest.id.cmp(&b.manifest.id))
                    });
                    let total = list.len();
                    let mut ok_snaps = 0usize;
                    let mut ok_ops = 0usize;
                    let mut failed: Option<(String, String)> = None;

                    for rec in &list {
                        match applier::reapply_snapshot(rec, &self.config) {
                            Ok(n) => {
                                ok_snaps += 1;
                                ok_ops += n;
                            }
                            Err(e) => {
                                failed = Some((
                                    format!(
                                        "Re-applied {ok_snaps}/{total} snapshot(s), then stopped on '{}':\n\n{e}",
                                        rec.manifest.summary
                                    ),
                                    rec.manifest.raw_patch.clone(),
                                ));
                                break;
                            }
                        }
                    }

                    self.selected_history_ids.clear();
                    self.history_records = self.load_visible_history();
                    self.files_loaded = false;

                    if let Some((err_msg, raw)) = failed {
                        self.reapply_error_dialog = Some((err_msg, raw));
                    } else {
                        self.notify(
                            format!("Re-applied {ok_snaps} snapshot(s) ({ok_ops} operation(s))!"),
                            false,
                        );
                    }
                }
                ConfirmAction::ClearAllHistory => {
                    let res = if self.config.history_current_project_only {
                        backup::clear_project_snapshots(&self.config, &self.project_root)
                            .map(|n| format!("Cleared {n} snapshot(s) for this project."))
                    } else {
                        backup::clear_all_snapshots(&self.config)
                            .map(|()| "All backup history cleared.".to_string())
                    };
                    match res {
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
            }
        }

        if close_modal {
            self.confirm_action = None;
        }
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui, p: &FluentPalette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").size(20.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Reset to Defaults").clicked() {
                    let saved_prompt = self.config.custom_prompt.clone();
                    let saved_last_dir = self.config.last_project_dir.clone();
                    self.config = AppConfig::default();
                    self.config.custom_prompt = saved_prompt;
                    self.config.last_project_dir = saved_last_dir;
                    self.sync_ignore_texts();
                    self.save_config();
                    self.files_loaded = false;
                    self.notify("Settings reset to defaults.", false);
                }
            });
        });
        ui.add_space(8.0);

        let mut changed = false;

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin {
                    left: 2,
                    right: 14,
                    top: 0,
                    bottom: 8,
                })
                .show(ui, |ui| {
                    // 1. Appearance & Accent Theme
                    ui.label(RichText::new("Appearance & Accent Theme").strong().color(p.accent));
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Dark Mode",
                            "Switch between Windows 11 Fluent Dark and Light themes.",
                            &mut self.config.dark_mode,
                            p,
                        );
                        ui.separator();

                        // Accent color selector
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Accent Color")
                                        .color(p.text_primary)
                                        .strong()
                                        .size(13.5),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Current accent: {}",
                                        self.config.accent_color.label()
                                    ))
                                    .color(p.text_secondary)
                                    .size(11.5),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    for preset in AccentPreset::ALL.iter().rev() {
                                        let (c, _) =
                                            theme::accent_rgb(*preset, self.config.dark_mode);
                                        let selected = self.config.accent_color == *preset;
                                        if theme::accent_swatch(ui, c, selected, preset.label(), p)
                                        {
                                            self.config.accent_color = *preset;
                                            changed = true;
                                        }
                                    }
                                },
                            );
                        });

                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Always on Top",
                            "Pin AiPatch above your browser while chatting with AI.",
                            &mut self.config.always_on_top,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_percent_slider_row(
                            ui,
                            "ui_scale",
                            "UI Scale",
                            "Adjust overall interface zoom level (85% - 135%).",
                            &mut self.config.ui_scale,
                            0.85..=1.35,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_u64_slider_row(
                            ui,
                            "toast_secs",
                            "Notification Duration",
                            "How long floating toast notifications stay visible.",
                            &mut self.config.toast_duration_secs,
                            1..=15,
                            Some(1.0),
                            "sec",
                            p,
                        );
                    });

                    ui.add_space(12.0);

                    // 2. Clipboard & Automation
                    ui.label(RichText::new("Clipboard & Automation").strong().color(p.accent));
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Auto-Watch Clipboard",
                            "Automatically detect valid @@ patch blocks whenever you copy from AI.",
                            &mut self.config.auto_watch_clipboard,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Auto-Apply on Detect (Zero-Click Mode)",
                            "Immediately apply valid patches without waiting for confirmation (Backup recommended).",
                            &mut self.config.auto_apply_on_detect,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Bring Window to Front on Detect",
                            "Focus AiPatch window automatically when a patch is copied.",
                            &mut self.config.focus_window_on_detect,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Clear Clipboard After Apply",
                            "Empty clipboard after applying a patch successfully.",
                            &mut self.config.clear_clipboard_after_apply,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_u64_slider_row(
                            ui,
                            "poll_ms",
                            "Clipboard Poll Interval",
                            "How often AiPatch checks the clipboard when Auto-Watch is enabled.",
                            &mut self.config.clipboard_poll_ms,
                            200..=2000,
                            Some(50.0),
                            "ms",
                            p,
                        );
                    });

                    ui.add_space(12.0);

                    // 3. Patch Engine & Safety
                    ui.label(RichText::new("Patch Engine & Safety").strong().color(p.accent));
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Enable Automatic Backup / Undo",
                            "Create a full snapshot before every patch so you can undo anytime.",
                            &mut self.config.enable_backup_undo,
                            p,
                        );
                        ui.separator();
                        let mut max_hist = self.config.max_backup_history as u64;
                        if theme::setting_u64_slider_row(
                            ui,
                            "max_backups",
                            "Max Backup Snapshots",
                            "Maximum number of historical Undo snapshots kept on disk.",
                            &mut max_hist,
                            5..=100,
                            Some(1.0),
                            "",
                            p,
                        ) {
                            self.config.max_backup_history = max_hist as usize;
                            changed = true;
                        }
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Smart Fuzzy Whitespace Matching",
                            "Fallback to indentation-tolerant matching if exact @@FIND fails.",
                            &mut self.config.enable_fuzzy_matching,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Anti-Lazy AI Guard",
                            "Reject patches containing @@... inside @@WITH or @@NEW to prevent accidental code loss.",
                            &mut self.config.block_lazy_placeholders,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Preserve Original Line Endings (CRLF / LF)",
                            "Keep Windows CRLF or Unix LF intact on edited files.",
                            &mut self.config.preserve_line_endings,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Allow File Deletion (@@DEL)",
                            "Permit patches to delete files or folders inside the project.",
                            &mut self.config.allow_file_deletion,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Allow File Move/Rename (@@MOV)",
                            "Permit patches to move or rename files inside the project.",
                            &mut self.config.allow_file_move,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Protect Self Executable",
                            "Prevent patches from modifying or deleting AiPatch.exe.",
                            &mut self.config.protect_self_executable,
                            p,
                        );
                    });

                    ui.add_space(12.0);

                    // 4. Portable Mode, Updates & Storage
                    ui.label(
                        RichText::new("Portable Mode, Updates & Storage")
                            .strong()
                            .color(p.accent),
                    );
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Per-Project Settings Profiles",
                            "Automatically save & load app settings and Context Pack rules separately for each project folder.",
                            &mut self.config.per_project_settings,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Check for Updates on Startup",
                            "Silently check GitHub Releases in the background when AiPatch launches.",
                            &mut self.config.check_updates_on_startup,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Start in Executable Directory",
                            "Automatically target the folder where AiPatch.exe is located.",
                            &mut self.config.default_to_exe_dir,
                            p,
                        );
                        ui.separator();
                        ui.label(
                            RichText::new("Config & Backup Storage Location:")
                                .strong()
                                .size(13.0),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .radio_value(
                                    &mut self.config.storage_location,
                                    StorageLocation::PortableNextToExe,
                                    "Portable (.aipatch next to EXE)",
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .radio_value(
                                    &mut self.config.storage_location,
                                    StorageLocation::SystemAppData,
                                    "Clean Project Folder (System AppData)",
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Global config: {}",
                                self.config.config_file_path().display()
                            ))
                            .monospace()
                            .size(11.0)
                            .color(p.text_secondary),
                        );
                        if self.config.per_project_settings {
                            ui.label(
                                RichText::new(format!(
                                    "Project profile: {}",
                                    self.config.project_profile_path(&self.project_root).display()
                                ))
                                .monospace()
                                .size(11.0)
                                .color(p.text_secondary),
                            );
                        }
                    });

                    ui.add_space(12.0);

                    // 5. Context Packer
                    ui.label(RichText::new("Context Packer").strong().color(p.accent));
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        let mut max_kb = self.config.pack_max_file_size_kb as u64;
                        if theme::setting_u64_slider_row(
                            ui,
                            "max_file_kb",
                            "Max File Size",
                            "Skip text files larger than this limit during project scan (also editable in Context Pack -> Pack Rules).",
                            &mut max_kb,
                            32..=4096,
                            Some(32.0),
                            "KB",
                            p,
                        ) {
                            self.config.pack_max_file_size_kb = max_kb as usize;
                            changed = true;
                            self.files_loaded = false;
                        }
                        ui.separator();
                        ui.label("Ignored Folders (comma-separated):");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.ignore_folders_text)
                                    .desired_width(f32::INFINITY),
                            )
                            .changed()
                        {
                            self.config.pack_ignore_folders = self
                                .ignore_folders_text
                                .split(',')
                                .map(|s| s.trim().trim_matches('/').to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            changed = true;
                            self.files_loaded = false;
                        }
                        ui.add_space(6.0);
                        ui.label("Ignored File Patterns (comma-separated, supports * wildcards):");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.ignore_files_text)
                                    .desired_width(f32::INFINITY),
                            )
                            .changed()
                        {
                            self.config.pack_ignore_file_patterns = self
                                .ignore_files_text
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            changed = true;
                            self.files_loaded = false;
                        }
                    });
                });
        });

        if changed {
            self.save_config();
            self.refresh_preview();
        }
    }

    fn render_about_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &FluentPalette) {
        ui.label(RichText::new("About & Software Updates").size(20.0).strong());
        ui.add_space(10.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            // Application overview card
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::badge(ui, "AI", p.accent_text, p.accent);
                    ui.label(RichText::new("AiPatch").size(22.0).strong());
                    theme::badge(ui, &format!("v{APP_VERSION}"), p.accent, p.accent_soft);
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "An ultra-lightweight, single-binary portable Rust utility that bridges any AI web chat (ChatGPT, Claude, Gemini, DeepSeek) with your local project using a minimal-token patch protocol.",
                    )
                    .color(p.text_secondary)
                    .size(13.0),
                );
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    if ui
                        .add(theme::primary_button("Open GitHub Repository", p))
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(updater::github_repo_url()));
                    }
                    if ui.button("Copy Repo Link").clicked() {
                        let url = updater::github_repo_url();
                        if self.set_clipboard_text(&url) {
                            self.notify("GitHub URL copied!", false);
                        }
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Repository: {}   |   Engine: Pure Rust + egui Fluent 2   |   License: MIT",
                        updater::github_repo_url()
                    ))
                    .size(11.5)
                    .color(p.text_secondary),
                );
            });

            ui.add_space(12.0);

            // In-place application updater card (zero .bat files)
            let updater_header =
                ui.label(RichText::new("Application Updater").strong().color(p.accent));
            if self.scroll_to_updater_section {
                updater_header.scroll_to_me(Some(egui::Align::TOP));
                self.scroll_to_updater_section = false;
            }
            ui.add_space(4.0);
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!("Installed Version: v{APP_VERSION}"))
                                .strong()
                                .size(14.0),
                        );
                        ui.label(
                            RichText::new(&self.last_update_status)
                                .color(p.text_secondary)
                                .size(12.0),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn_text = if self.checking_app_update {
                            "Checking..."
                        } else {
                            "Check for Updates"
                        };
                        if ui
                            .add_enabled(
                                !self.checking_app_update && !self.installing_app_update,
                                egui::Button::new(btn_text),
                            )
                            .clicked()
                        {
                            self.spawn_check_app_update(false, ctx.clone());
                        }
                    });
                });

                if let Some(rel) = self.available_release.clone() {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        theme::badge(ui, "NEW RELEASE", p.success, p.success_bg);
                        ui.label(
                            RichText::new(format!("Version {} is ready to install", rel.version))
                                .strong()
                                .size(14.0),
                        );
                    });

                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(p.canvas_bg)
                        .stroke(Stroke::new(1.0_f32, p.card_border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .id_salt("release_notes_scroll")
                                .max_height(220.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    render_markdown_notes(ui, &rel.notes, p);
                                });
                        });

                    if self.installing_app_update {
                        ui.add_space(10.0);
                        let total_known = self.update_total_bytes.filter(|&t| t > 0);
                        let frac = total_known
                            .map(|t| (self.update_downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0))
                            .unwrap_or(0.0);

                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new(&self.last_update_status)
                                    .color(p.text_primary)
                                    .size(12.0)
                                    .strong(),
                            );
                            if total_known.is_some() {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!("{:.0}%", frac * 100.0))
                                                .monospace()
                                                .color(p.accent)
                                                .strong()
                                                .size(12.0),
                                        );
                                    },
                                );
                            }
                        });
                        ui.add_space(4.0);

                        let bar = egui::ProgressBar::new(frac)
                            .fill(p.accent)
                            .desired_height(8.0)
                            .animate(total_known.is_none());
                        ui.add(bar);
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if let Some(dl_url) = rel.exe_download_url {
                            let label = if self.installing_app_update {
                                "Downloading & Updating..."
                            } else {
                                "Download & Install Update (Restart)"
                            };
                            if ui
                                .add_enabled(
                                    !self.installing_app_update,
                                    theme::primary_button(label, p),
                                )
                                .clicked()
                            {
                                self.spawn_install_app_update(dl_url, ctx.clone());
                            }
                        } else {
                            ui.label(
                                RichText::new("No .exe asset attached to this release.")
                                    .color(p.warning),
                            );
                        }

                        if ui.button("View Release on GitHub").clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(rel.html_url));
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Clean In-Place Update: replaces only the executable in its current folder without creating .bat files or touching your config/backups.",
                        )
                        .size(11.0)
                        .color(p.text_secondary),
                    );
                }
            });

            ui.add_space(12.0);

            // Protocol quick reference card
            ui.label(RichText::new("Supported Patch Directives").strong().color(p.accent));
            ui.add_space(4.0);
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let rows = [
                    ("@@NEW path", "Create or overwrite any file (auto-creates parent folders)"),
                    ("@@EDIT path", "Edit via @@SUB[*] (inline), @@FIND, @@AFTER/@@BEFORE, @@..., or @@LINE"),
                    ("@@DEL path", "Safely delete files or folders inside project sandbox"),
                    ("@@MOV a -> b", "Move or rename files/folders without regenerating code"),
                    ("@@CPY a[:L1-L2] -> b", "Copy a full file/folder or extract a line slice to a new file"),
                    ("@@FROM path[:L1-L2]", "Inside @@WITH/@@NEW: insert code from same (:L1-L2) or another file"),
                ];
                for (cmd, desc) in rows {
                    ui.horizontal(|ui| {
                        theme::badge(ui, cmd, p.accent, p.accent_soft);
                        ui.label(RichText::new(desc).color(p.text_secondary).size(12.5));
                    });
                    ui.add_space(3.0);
                }
            });
        });
    }
}

/// Atomic Fluent removable tag pill used in Context Pack -> Pack Rules (wraps cleanly inside horizontal_wrapped)
fn render_removable_chip(ui: &mut egui::Ui, label: &str, p: &FluentPalette) -> bool {
    let font_id = egui::FontId::monospace(11.5);
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font_id, p.text_primary));
    let desired = Vec2::new(galley.size().x + 26.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());

    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let bg = if hovered { p.danger_bg } else { p.control_bg };
        let border = if hovered { p.danger } else { p.control_border };
        ui.painter().rect(
            rect,
            CornerRadius::same(11),
            bg,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );

        let text_pos = egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(text_pos, galley, p.text_primary);

        let cx = rect.right() - 10.0;
        let cy = rect.center().y;
        let r = 3.0;
        let x_col = if hovered { p.danger } else { p.text_secondary };
        let st = Stroke::new(1.4_f32, x_col);
        ui.painter()
            .line_segment([egui::pos2(cx - r, cy - r), egui::pos2(cx + r, cy + r)], st);
        ui.painter()
            .line_segment([egui::pos2(cx + r, cy - r), egui::pos2(cx - r, cy + r)], st);
    }

    resp.on_hover_text(format!("Remove '{label}'")).clicked()
}

/// Cleanly renders GitHub Markdown release notes (headings, lists, code blocks, bold/inline code)
fn render_markdown_notes(ui: &mut egui::Ui, markdown: &str, p: &FluentPalette) {
    let mut in_code_block = false;
    let mut code_lines: Vec<&str> = Vec::new();

    let normalized = markdown.replace("\r\n", "\n");
    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            if in_code_block {
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_border))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        for cl in &code_lines {
                            ui.label(RichText::new(*cl).monospace().size(11.5).color(p.accent));
                        }
                    });
                ui.add_space(4.0);
                code_lines.clear();
                in_code_block = false;
            } else {
                in_code_block = true;
            }
            continue;
        }

        if in_code_block {
            code_lines.push(raw_line);
            continue;
        }

        if trimmed.is_empty() {
            ui.add_space(4.0);
        } else if trimmed == "---" || trimmed == "***" {
            ui.separator();
        } else if let Some(h) = trimmed.strip_prefix("### ") {
            ui.add_space(3.0);
            ui.label(RichText::new(h.trim()).strong().size(13.0).color(p.accent));
        } else if let Some(h) = trimmed.strip_prefix("## ") {
            ui.add_space(4.0);
            ui.label(
                RichText::new(h.trim())
                    .strong()
                    .size(14.5)
                    .color(p.text_primary),
            );
        } else if let Some(h) = trimmed.strip_prefix("# ") {
            ui.add_space(4.0);
            ui.label(
                RichText::new(h.trim())
                    .strong()
                    .size(15.5)
                    .color(p.text_primary),
            );
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            render_inline_markdown_line(ui, &format!("•  {item}"), p);
        } else {
            render_inline_markdown_line(ui, trimmed, p);
        }
    }

    if in_code_block && !code_lines.is_empty() {
        for cl in &code_lines {
            ui.label(RichText::new(*cl).monospace().size(11.5).color(p.accent));
        }
    }
}

fn render_inline_markdown_line(ui: &mut egui::Ui, line: &str, p: &FluentPalette) {
    let mut job = egui::text::LayoutJob::default();
    let base_font = egui::FontId::proportional(12.0);
    let mono_font = egui::FontId::monospace(11.5);

    let mut rest = line;
    while !rest.is_empty() {
        let next_bold = rest.find("**");
        let next_code = rest.find('`');

        let next_pos = match (next_bold, next_code) {
            (Some(b), Some(c)) => Some((b.min(c), b <= c)),
            (Some(b), None) => Some((b, true)),
            (None, Some(c)) => Some((c, false)),
            (None, None) => None,
        };

        let Some((pos, is_bold)) = next_pos else {
            job.append(
                rest,
                0.0,
                egui::TextFormat::simple(base_font.clone(), p.text_secondary),
            );
            break;
        };

        if pos > 0 {
            job.append(
                &rest[..pos],
                0.0,
                egui::TextFormat::simple(base_font.clone(), p.text_secondary),
            );
        }

        if is_bold {
            let after = &rest[pos + 2..];
            if let Some(end) = after.find("**") {
                job.append(
                    &after[..end],
                    0.0,
                    egui::TextFormat::simple(base_font.clone(), p.text_primary),
                );
                rest = &after[end + 2..];
            } else {
                job.append(
                    "**",
                    0.0,
                    egui::TextFormat::simple(base_font.clone(), p.text_secondary),
                );
                rest = after;
            }
        } else {
            let after = &rest[pos + 1..];
            if let Some(end) = after.find('`') {
                let mut fmt = egui::TextFormat::simple(mono_font.clone(), p.accent);
                fmt.background = p.accent_soft;
                job.append(&after[..end], 0.0, fmt);
                rest = &after[end + 1..];
            } else {
                job.append(
                    "`",
                    0.0,
                    egui::TextFormat::simple(base_font.clone(), p.text_secondary),
                );
                rest = after;
            }
        }
    }

    ui.label(job);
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

        // Apply zoom factor only after pointer release so dragging the UI Scale slider stays smooth
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        if !pointer_down && (self.applied_ui_scale - self.config.ui_scale).abs() > 0.001 {
            ctx.set_zoom_factor(self.config.ui_scale);
            self.applied_ui_scale = self.config.ui_scale;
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
                                ui.set_max_width(480.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("●").color(dot_a).size(11.0));
                                    ui.label(
                                        RichText::new(&toast.message)
                                            .color(text_col)
                                            .size(12.5)
                                            .strong(),
                                    );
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
        self.render_confirm_modal(ctx, &p);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.canvas_bg).inner_margin(Margin::same(18)))
            .show(ctx, |ui| match self.active_tab {
                ActiveTab::Patch => self.render_patch_tab(ui, &p),
                ActiveTab::ContextPack => self.render_pack_tab(ui, ctx, &p),
                ActiveTab::Prompt => self.render_prompt_tab(ui, ctx, &p),
                ActiveTab::History => self.render_history_tab(ui, &p),
                ActiveTab::Settings => self.render_settings_tab(ui, &p),
                ActiveTab::About => self.render_about_tab(ui, ctx, &p),
            });
    }
}