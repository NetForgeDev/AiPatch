use crate::config::{AccentPreset, AppConfig, StorageLocation};
use crate::core::applier::{self, DiffLine, OpStatus, PatchPlan};
use crate::core::backup::{self, BackupRecord};
use crate::core::packer::{self, ProjectFileItem};
use crate::core::parser;
use crate::prompt::MAGIC_PROMPT;
use crate::ui::theme::{self, FluentPalette};
use crate::updater::{self, ReleaseInfo, APP_VERSION};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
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

enum BgEvent {
    AppUpdateChecked {
        silent: bool,
        result: Result<Option<ReleaseInfo>, String>,
    },
    AppUpdateInstallFinished(Result<(), String>),
    PromptUpdateChecked(Result<Option<String>, String>),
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
    current_plan: Option<PatchPlan>,
    parse_error: Option<String>,
    last_backup: Option<BackupRecord>,

    // Context Pack tab state
    project_files: Vec<ProjectFileItem>,
    file_filter: String,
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
    expanded_snapshot_id: Option<String>,
    history_detail_tab: HistoryDetailTab,
    selected_history_op_idx: usize,

    // About & self-updater state
    checking_app_update: bool,
    installing_app_update: bool,
    available_release: Option<ReleaseInfo>,
    last_update_status: String,

    // Settings tab state
    ignore_patterns_text: String,

    // Toast notifications and cached window/theme state
    toast: Option<Toast>,
    theme_applied: Option<(bool, AccentPreset)>,
    applied_always_on_top: Option<bool>,
}

impl AiPatchApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::setup_native_fonts(&cc.egui_ctx);
        let config = AppConfig::load();
        theme::apply_fluent_style(&cc.egui_ctx, config.dark_mode, config.accent_color);
        cc.egui_ctx.set_zoom_factor(config.ui_scale);

        let project_root = if config.default_to_exe_dir {
            AppConfig::exe_dir()
        } else {
            std::env::current_dir().unwrap_or_else(|_| AppConfig::exe_dir())
        };

        let mut clipboard = arboard::Clipboard::new().ok();
        let initial_clip = clipboard
            .as_mut()
            .and_then(|c| c.get_text().ok())
            .unwrap_or_default();

        let history_records = backup::list_snapshots(&config);
        let ignore_patterns_text = config.pack_ignore_patterns.join(", ");
        let prompt_draft = config.active_prompt().to_string();
        let theme_key = (config.dark_mode, config.accent_color);
        let check_on_start = config.check_updates_on_startup;

        let (bg_tx, bg_rx) = mpsc::channel();

        let mut app = Self {
            config,
            project_root,
            active_tab: ActiveTab::Patch,
            bg_tx,
            bg_rx,
            clipboard,
            last_clipboard_seen: initial_clip,
            last_poll_time: Instant::now(),
            raw_input: String::new(),
            show_raw_editor: false,
            current_plan: None,
            parse_error: None,
            last_backup: None,
            project_files: Vec::new(),
            file_filter: String::new(),
            files_loaded: false,
            prompt_edit_mode: false,
            prompt_draft,
            checking_prompt_update: false,
            pending_prompt_update: None,
            history_records,
            checking_app_update: false,
            installing_app_update: false,
            available_release: None,
            last_update_status: format!("Current version: v{APP_VERSION}"),
            ignore_patterns_text,
            toast: None,
            theme_applied: Some(theme_key),
            applied_always_on_top: None,
            scanning_files: false,
            scan_generation: 0,
            expanded_snapshot_id: None,
            history_detail_tab: HistoryDetailTab::BeforeAfter,
            selected_history_op_idx: 0,
        };

        // Run silent background update check on startup if enabled
        if check_on_start {
            app.spawn_check_app_update(true, cc.egui_ctx.clone());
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
        self.last_update_status = "Downloading & swapping executable...".into();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result = updater::download_and_replace_exe(&url);
            let _ = tx.send(BgEvent::AppUpdateInstallFinished(result));
            ctx.request_repaint();
        });
    }

    fn spawn_check_prompt_update(&mut self, ctx: egui::Context) {
        if self.checking_prompt_update {
            return;
        }
        self.checking_prompt_update = true;
        let current = self.config.active_prompt().to_string();
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let result = updater::check_prompt_update(&current);
            let _ = tx.send(BgEvent::PromptUpdateChecked(result));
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
                BgEvent::PromptUpdateChecked(result) => {
                    self.checking_prompt_update = false;
                    match result {
                        Ok(Some(new_prompt)) => {
                            self.pending_prompt_update = Some(new_prompt);
                            self.notify("A newer Magic Prompt is available on GitHub!", false);
                        }
                        Ok(None) => {
                            self.pending_prompt_update = None;
                            self.notify("Your Magic Prompt is already up to date.", false);
                        }
                        Err(e) => self.notify(e, true),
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
        if let Err(e) = self.config.save() {
            self.notify(format!("Config save failed: {e}"), true);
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

    fn refresh_preview(&mut self) {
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
        match applier::apply_plan(&plan, &self.raw_input, &self.project_root, &self.config) {
            Ok(report) => {
                if let Some(snap) = report.backup {
                    self.last_backup = Some(snap);
                    self.history_records = backup::list_snapshots(&self.config);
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

                let nav_items = [
                    (ActiveTab::Patch, "Patch Applier"),
                    (ActiveTab::ContextPack, "Context Pack"),
                    (ActiveTab::Prompt, "Magic Prompt"),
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
                            self.history_records = backup::list_snapshots(&self.config);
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
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Project:").color(p.text_secondary).size(12.5));
                    let path_str = self.project_root.to_string_lossy().to_string();
                    ui.label(RichText::new(path_str).monospace().strong().size(12.5));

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
                            self.project_root = AppConfig::exe_dir();
                            self.files_loaded = false;
                            self.refresh_preview();
                            self.notify("Switched to EXE directory.", false);
                        }

                        if ui.button("Change Folder...").clicked() {
                            if let Some(dir) = rfd::FileDialog::new()
                                .set_directory(&self.project_root)
                                .pick_folder()
                            {
                                self.project_root = dir;
                                self.files_loaded = false;
                                self.refresh_preview();
                            }
                        }
                    });
                });
            });
    }

    fn render_patch_tab(&mut self, ui: &mut egui::Ui, p: &FluentPalette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Patch Applier").size(20.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_apply = self
                    .current_plan
                    .as_ref()
                    .map(|pl| !pl.has_errors && !pl.previews.is_empty())
                    .unwrap_or(false);

                if ui
                    .add_enabled(can_apply, theme::primary_button("Apply Changes", p))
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
                    if let Some(txt) = self.get_clipboard_text() {
                        self.raw_input = txt;
                        self.refresh_preview();
                    }
                }

                if !self.raw_input.is_empty() && ui.button("Clear").clicked() {
                    self.raw_input.clear();
                    self.current_plan = None;
                    self.parse_error = None;
                }

                ui.checkbox(&mut self.show_raw_editor, "Raw Editor");
            });
        });

        ui.add_space(10.0);

        if self.show_raw_editor {
            theme::fluent_card(p).show(ui, |ui| {
                ui.label(
                    RichText::new("Paste AI Patch Output Here:")
                        .size(12.0)
                        .color(p.text_secondary),
                );
                let resp = ui.add(
                    egui::TextEdit::multiline(&mut self.raw_input)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(8)
                        .desired_width(f32::INFINITY),
                );
                if resp.changed() {
                    self.refresh_preview();
                }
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

        if let Some(plan) = &self.current_plan {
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

            egui::ScrollArea::vertical().show(ui, |ui| {
                for (idx, item) in plan.previews.iter().enumerate() {
                    theme::fluent_card(p).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (fg, bg) = match item.badge {
                                "NEW" => (p.success, p.success_bg),
                                "EDIT" => (p.info, p.info_bg),
                                "DEL" => (p.danger, p.danger_bg),
                                _ => (p.warning, p.warning_bg),
                            };
                            theme::badge(ui, item.badge, fg, bg);
                            ui.label(RichText::new(&item.title).monospace().strong().size(13.5));

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if item.removed_lines > 0 {
                                        ui.label(
                                            RichText::new(format!("-{}", item.removed_lines))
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
                                ui.label(RichText::new(note).color(p.text_secondary).size(12.0));
                            }
                            OpStatus::Error(err) => {
                                ui.label(
                                    RichText::new(format!("Error: {err}"))
                                        .color(p.danger)
                                        .strong()
                                        .size(12.5),
                                );
                            }
                        }

                        if !item.diff_lines.is_empty() {
                            ui.add_space(6.0);
                            let header_txt = format!(
                                "Preview Diff ({} line(s))",
                                item.diff_lines.len()
                            );
                            egui::CollapsingHeader::new(
                                RichText::new(header_txt).size(12.0).color(p.accent).strong(),
                            )
                            .id_salt(format!("diff_{idx}"))
                            .default_open(plan.previews.len() <= 2)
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
                                                            DiffLine::Context(t) if t == "···" => {
                                                                ui.label(
                                                                    RichText::new("── ··· ──")
                                                                        .monospace()
                                                                        .size(11.5)
                                                                        .color(p.accent)
                                                                        .strong(),
                                                                );
                                                            }
                                                            DiffLine::Context(t) => {
                                                                ui.label(
                                                                    RichText::new(format!("   {t}"))
                                                                        .monospace()
                                                                        .size(12.0)
                                                                        .color(p.text_secondary),
                                                                );
                                                            }
                                                            DiffLine::Added(t) => {
                                                                egui::Frame::new()
                                                                    .fill(p.success_bg)
                                                                    .corner_radius(
                                                                        CornerRadius::same(3),
                                                                    )
                                                                    .inner_margin(
                                                                        Margin::symmetric(6, 1),
                                                                    )
                                                                    .show(ui, |ui| {
                                                                        ui.set_min_width(
                                                                            ui.available_width(),
                                                                        );
                                                                        ui.label(
                                                                            RichText::new(format!(
                                                                                "+  {t}"
                                                                            ))
                                                                            .monospace()
                                                                            .size(12.0)
                                                                            .color(p.success),
                                                                        );
                                                                    });
                                                            }
                                                            DiffLine::Removed(t) => {
                                                                egui::Frame::new()
                                                                    .fill(p.danger_bg)
                                                                    .corner_radius(
                                                                        CornerRadius::same(3),
                                                                    )
                                                                    .inner_margin(
                                                                        Margin::symmetric(6, 1),
                                                                    )
                                                                    .show(ui, |ui| {
                                                                        ui.set_min_width(
                                                                            ui.available_width(),
                                                                        );
                                                                        ui.label(
                                                                            RichText::new(format!(
                                                                                "-  {t}"
                                                                            ))
                                                                            .monospace()
                                                                            .size(12.0)
                                                                            .color(p.danger),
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
                    ui.add_space(8.0);
                }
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
                        if let Some(txt) = self.get_clipboard_text() {
                            self.raw_input = txt;
                            self.refresh_preview();
                        }
                    }
                    if ui.button("Open Raw Editor").clicked() {
                        self.show_raw_editor = true;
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
                if ui.button("Clear Selection").clicked() {
                    for f in &mut self.project_files {
                        f.selected = false;
                    }
                }
                if ui.button("Select Visible").clicked() {
                    let q = self.file_filter.to_lowercase();
                    for f in &mut self.project_files {
                        if q.is_empty() || f.rel_path.to_lowercase().contains(&q) {
                            f.selected = true;
                        }
                    }
                }
            });
        });
        ui.add_space(8.0);

        theme::fluent_card(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Filter:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.file_filter)
                        .hint_text("Type filename or folder...")
                        .desired_width(260.0),
                );
                ui.separator();
                if ui
                    .checkbox(
                        &mut self.config.pack_include_line_numbers,
                        "Include Line Numbers (enables @@LINE)",
                    )
                    .changed()
                {
                    self.save_config();
                }
            });
        });

        ui.add_space(8.0);

        let selected_count = self.project_files.iter().filter(|f| f.selected).count();
        let selected_tokens: usize = self
            .project_files
            .iter()
            .filter(|f| f.selected)
            .map(|f| f.est_tokens)
            .sum();

        let q = self.file_filter.to_lowercase();
        let visible_indices: Vec<usize> = self
            .project_files
            .iter()
            .enumerate()
            .filter(|(_, f)| q.is_empty() || f.rel_path.to_lowercase().contains(&q))
            .map(|(idx, _)| idx)
            .collect();

        let avail_h = (ui.available_height() - 62.0).max(160.0);
        theme::fluent_card(p).show(ui, |ui| {
            if self.scanning_files && self.project_files.is_empty() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("Scanning project folder in background...")
                            .color(p.text_secondary),
                    );
                });
            } else if visible_indices.is_empty() {
                ui.label(
                    RichText::new("No matching text files found in current folder.")
                        .color(p.text_secondary),
                );
            } else {
                let row_height = 24.0;
                egui::ScrollArea::vertical()
                    .max_height(avail_h)
                    .show_rows(ui, row_height, visible_indices.len(), |ui, row_range| {
                        for vis_i in row_range {
                            let f = &mut self.project_files[visible_indices[vis_i]];
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut f.selected, RichText::new(&f.rel_path).monospace());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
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
                            });
                        }
                    });
            }
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Selected: {selected_count} file(s)  |  Estimated: ~{selected_tokens} tokens"
                ))
                .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        selected_count > 0,
                        theme::primary_button("Copy Selected for AI", p),
                    )
                    .clicked()
                {
                    let (packed, tokens) = packer::pack_selected_files(
                        &self.project_root,
                        &self.project_files,
                        self.config.pack_include_line_numbers,
                    );
                    if self.set_clipboard_text(&packed) {
                        self.notify(
                            format!("Copied {selected_count} file(s) (~{tokens} tokens) for AI!"),
                            false,
                        );
                    }
                }
            });
        });
    }

    fn render_prompt_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &FluentPalette) {
        let is_customized = self.config.custom_prompt.is_some();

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

                let edit_label = if self.prompt_edit_mode {
                    "Done Editing"
                } else {
                    "Edit Prompt"
                };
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

                let chk_label = if self.checking_prompt_update {
                    "Checking..."
                } else {
                    "Check Prompt Update"
                };
                if ui
                    .add_enabled(!self.checking_prompt_update, egui::Button::new(chk_label))
                    .clicked()
                {
                    self.spawn_check_prompt_update(ctx.clone());
                }
            });
        });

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
        ui.horizontal(|ui| {
            ui.label(RichText::new("Backup History & Undo").size(20.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    self.history_records = backup::list_snapshots(&self.config);
                }
                if !self.history_records.is_empty() && ui.button("Clear All History").clicked() {
                    match backup::clear_all_snapshots(&self.config) {
                        Ok(()) => {
                            self.history_records.clear();
                            self.expanded_snapshot_id = None;
                            self.last_backup = None;
                            self.notify("All backup history cleared.", false);
                        }
                        Err(e) => self.notify(e, true),
                    }
                }
            });
        });
        ui.add_space(10.0);

        if self.history_records.is_empty() {
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new("No backups recorded yet. Snapshots are created automatically before each Apply.")
                        .color(p.text_secondary),
                );
            });
            return;
        }

        let mut restore_target: Option<BackupRecord> = None;
        let mut delete_target: Option<BackupRecord> = None;
        let mut copy_patch_text: Option<String> = None;
        let mut reload_patch_text: Option<String> = None;

        let records_snapshot = self.history_records.clone();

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
                    for rec in &records_snapshot {
                        let is_expanded =
                            self.expanded_snapshot_id.as_deref() == Some(rec.manifest.id.as_str());

                        theme::fluent_card(p).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());

                            // Header row: status badge, operation badges, and action buttons
                            ui.horizontal(|ui| {
                                let (st_fg, st_bg) = match rec.manifest.status.as_str() {
                                    "RESTORED" => (p.warning, p.warning_bg),
                                    "PARTIAL" | "ERROR" => (p.danger, p.danger_bg),
                                    _ => (p.success, p.success_bg),
                                };
                                theme::badge(ui, &rec.manifest.status, st_fg, st_bg);

                                if !rec.manifest.operations.is_empty() {
                                    for op in rec.manifest.operations.iter().take(3) {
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
                                    if rec.manifest.operations.len() > 3 {
                                        ui.label(
                                            RichText::new(format!(
                                                "+{} more",
                                                rec.manifest.operations.len() - 3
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

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.button("Delete").clicked() {
                                            delete_target = Some(rec.clone());
                                        }
                                        if ui
                                            .add(theme::primary_button("Restore Snapshot", p))
                                            .clicked()
                                        {
                                            restore_target = Some(rec.clone());
                                        }
                                        let inspect_lbl = if is_expanded {
                                            "Hide Details"
                                        } else {
                                            "Inspect"
                                        };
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

                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("Time: {}", rec.manifest.formatted_time))
                                        .color(p.accent)
                                        .monospace()
                                        .size(11.5),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "  |  {} item(s)  |  Root: {}",
                                        rec.manifest.entries.len(),
                                        rec.manifest.project_root
                                    ))
                                    .size(11.5)
                                    .color(p.text_secondary),
                                );
                            });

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
                                            // Show a compact file selector bar when multiple files were modified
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

                                            // Two-column Before/After viewer using virtualized row rendering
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
                                                // BEFORE column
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

                                                // AFTER column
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
                        ui.add_space(8.0);
                    }
                });
        });

        if let Some(rec) = restore_target {
            match backup::restore_snapshot(&rec) {
                Ok(n) => {
                    self.history_records = backup::list_snapshots(&self.config);
                    self.files_loaded = false;
                    self.notify(
                        format!("Restored {n} item(s) from snapshot {}!", rec.manifest.id),
                        false,
                    );
                }
                Err(e) => self.notify(e, true),
            }
        }

        if let Some(rec) = delete_target {
            match backup::delete_snapshot(&rec) {
                Ok(()) => {
                    if self.expanded_snapshot_id.as_deref() == Some(rec.manifest.id.as_str()) {
                        self.expanded_snapshot_id = None;
                    }
                    self.history_records = backup::list_snapshots(&self.config);
                    self.notify("Snapshot deleted.", false);
                }
                Err(e) => self.notify(e, true),
            }
        }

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

    fn render_settings_tab(&mut self, ui: &mut egui::Ui, p: &FluentPalette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").size(20.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Reset to Defaults").clicked() {
                    let saved_prompt = self.config.custom_prompt.clone();
                    self.config = AppConfig::default();
                    self.config.custom_prompt = saved_prompt;
                    self.ignore_patterns_text = self.config.pack_ignore_patterns.join(", ");
                    self.save_config();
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
                                "Active config path: {}",
                                self.config.config_file_path().display()
                            ))
                            .monospace()
                            .size(11.0)
                            .color(p.text_secondary),
                        );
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
                            "Skip text files larger than this limit during project scan.",
                            &mut max_kb,
                            32..=2048,
                            Some(32.0),
                            "KB",
                            p,
                        ) {
                            self.config.pack_max_file_size_kb = max_kb as usize;
                            changed = true;
                            self.files_loaded = false;
                        }
                        ui.separator();
                        ui.label("Ignore Patterns (comma-separated):");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.ignore_patterns_text)
                                    .desired_width(f32::INFINITY),
                            )
                            .changed()
                        {
                            self.config.pack_ignore_patterns = self
                                .ignore_patterns_text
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
            ui.label(RichText::new("Application Updater").strong().color(p.accent));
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
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(RichText::new(&rel.notes).size(12.0).color(p.text_secondary));
                        });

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
                    ("@@EDIT path", "Edit file via exact @@FIND, wildcard @@..., or @@LINE start-end"),
                    ("@@DEL path", "Safely delete files or folders inside project sandbox"),
                    ("@@MOV a -> b", "Move or rename files/folders cleanly"),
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

        ctx.set_zoom_factor(self.config.ui_scale);
        self.poll_clipboard_if_enabled(ctx);

        let p = FluentPalette::for_theme(self.config.dark_mode, self.config.accent_color);

        // Bottom toast status bar
        if let Some(toast) = &self.toast {
            if toast.created.elapsed() < Duration::from_secs(5) {
                egui::TopBottomPanel::bottom("toast_bar")
                    .frame(
                        egui::Frame::new()
                            .fill(if toast.is_error {
                                p.danger_bg
                            } else {
                                p.success_bg
                            })
                            .inner_margin(Margin::symmetric(16, 8)),
                    )
                    .show(ctx, |ui| {
                        let color = if toast.is_error { p.danger } else { p.success };
                        ui.label(RichText::new(&toast.message).color(color).strong());
                    });
            } else {
                self.toast = None;
            }
        }

        self.render_sidebar(ctx, &p);
        self.render_top_bar(ctx, &p);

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