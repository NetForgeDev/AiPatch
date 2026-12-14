use crate::core::applier::{DiffLine, OpStatus};
use crate::core::backup;
use crate::ui::app::AiPatchApp;
use crate::core::downloader::DownloadPhase;
use crate::ui::app::ActiveTab;
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

impl AiPatchApp {
    pub(super) fn render_patch_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        let (total_ops, selected_ops, selected_has_errors, errored_ops) = self
            .current_plan
            .as_ref()
            .map(|pl| {
                let total = pl.previews.len();
                let mut sel = 0;
                let mut err = false;
                let mut err_cnt = 0;
                for (idx, item) in pl.previews.iter().enumerate() {
                    let is_err = matches!(item.status, OpStatus::Error(_));
                    if is_err {
                        err_cnt += 1;
                    }
                    if !self.excluded_patch_indices.contains(&idx) {
                        sel += 1;
                        if is_err {
                            err = true;
                        }
                    }
                }
                (total, sel, err, err_cnt)
            })
            .unwrap_or((0, 0, false, 0));

        let can_apply = selected_ops > 0 && !selected_has_errors && !self.applying_patch;
        let apply_lbl = if self.applying_patch {
            "Applying...".into()
        } else if total_ops > 0 && selected_ops != total_ops {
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
                if self.applying_patch {
                    ui.spinner();
                    ui.label(RichText::new("Applying changes...").color(p.accent).size(12.0));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(can_apply, theme::primary_button(&apply_lbl, p))
                        .clicked()
                    {
                        self.execute_current_plan(ctx.clone(), false);
                    }
                    if let Some(last) = self.last_backup.clone() {
                        if ui
                            .add_enabled(!self.applying_patch, egui::Button::new("Undo Last"))
                            .clicked()
                        {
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
                        .add_enabled(!self.applying_patch, egui::Button::new("Paste Clipboard"))
                        .clicked()
                    {
                        self.paste_patch_from_clipboard();
                    }
                    if has_visible_content
                        && ui
                            .add_enabled(!self.applying_patch, egui::Button::new("Clear"))
                            .clicked()
                    {
                        self.raw_input.clear();
                        self.excluded_patch_indices.clear();
                        self.patch_filter.clear();
                        self.current_doc = None;
                        self.active_fix_targets.clear();
                        self.current_plan = None;
                        self.parse_error = None;
                    }
                    theme::fluent_checkbox(ui, &mut self.show_raw_editor, "Raw Editor", p);
                });
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Patch Applier").size(20.0).strong());
                if self.applying_patch {
                    ui.spinner();
                    ui.label(RichText::new("Applying changes...").color(p.accent).size(12.0));
                }
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                theme::fluent_checkbox(ui, &mut self.show_raw_editor, "Raw Editor", p);
                if has_visible_content
                    && ui
                        .add_enabled(!self.applying_patch, egui::Button::new("Clear"))
                        .clicked()
                {
                    self.raw_input.clear();
                    self.excluded_patch_indices.clear();
                    self.patch_filter.clear();
                    self.current_doc = None;
                    self.active_fix_targets.clear();
                    self.current_plan = None;
                    self.parse_error = None;
                }
                if ui
                    .add_enabled(!self.applying_patch, egui::Button::new("Paste Clipboard"))
                    .clicked()
                {
                    self.paste_patch_from_clipboard();
                }
                if let Some(last) = self.last_backup.clone() {
                    if ui
                        .add_enabled(!self.applying_patch, egui::Button::new("Undo Last"))
                        .clicked()
                    {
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
                    self.execute_current_plan(ctx.clone(), false);
                }
            });
        }

        ui.add_space(10.0);

        // Live execution monitor for active downloads (Pause/Resume/Cancel) or shell commands (Stop/Terminal)
        if self.applying_patch {
            if let Some(dl) = self.active_download.clone() {
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.accent))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let phase_txt = match dl.phase {
                                DownloadPhase::Connecting => "CONNECTING",
                                DownloadPhase::Downloading => "DOWNLOADING",
                                DownloadPhase::Paused => "PAUSED",
                                DownloadPhase::Extracting => "EXTRACTING",
                                DownloadPhase::Done => "DONE",
                            };
                            let (fg, bg) = if dl.phase == DownloadPhase::Paused {
                                (p.warning, p.warning_bg)
                            } else {
                                (p.accent, p.accent_soft)
                            };
                            theme::badge(ui, phase_txt, fg, bg);
                            ui.label(
                                RichText::new(&dl.op_label)
                                    .monospace()
                                    .strong()
                                    .size(12.5),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let cancel_btn = egui::Button::new(
                                        RichText::new("Cancel").color(p.danger).strong(),
                                    )
                                    .fill(p.danger_bg)
                                    .stroke(Stroke::new(1.0_f32, p.danger))
                                    .corner_radius(CornerRadius::same(6));
                                    if ui.add(cancel_btn).clicked() {
                                        self.cancel_active_execution();
                                    }
                                    let pause_lbl = if self.download_paused {
                                        "Resume"
                                    } else {
                                        "Pause"
                                    };
                                    if ui.button(pause_lbl).clicked() {
                                        self.toggle_download_pause();
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&dl.url)
                                .monospace()
                                .size(11.0)
                                .color(p.text_secondary),
                        );
                        ui.add_space(6.0);
                        let (frac, animate, detail) = if dl.phase == DownloadPhase::Extracting {
                            let f = dl
                                .extracted_total
                                .filter(|&t| t > 0)
                                .map(|t| (dl.extracted_files as f32 / t as f32).clamp(0.0, 1.0))
                                .unwrap_or(0.0);
                            let txt = match dl.extracted_total {
                                Some(t) => format!("Extracting {}/{} file(s)...", dl.extracted_files, t),
                                None => format!("Extracting {} file(s)...", dl.extracted_files),
                            };
                            (f, dl.extracted_total.is_none(), txt)
                        } else {
                            let f = dl
                                .total_bytes
                                .filter(|&t| t > 0)
                                .map(|t| (dl.downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0))
                                .unwrap_or(0.0);
                            let dl_mb = dl.downloaded_bytes as f64 / 1_048_576.0;
                            let speed_kb = dl.speed_bps as f64 / 1024.0;
                            let txt = match dl.total_bytes.filter(|&t| t > 0) {
                                Some(t) => format!(
                                    "{:.2} / {:.2} MB ({:.0}%)  —  {:.0} KB/s",
                                    dl_mb,
                                    t as f64 / 1_048_576.0,
                                    f * 100.0,
                                    speed_kb
                                ),
                                None => format!("{:.2} MB downloaded  —  {:.0} KB/s", dl_mb, speed_kb),
                            };
                            (
                                f,
                                dl.total_bytes.is_none() && dl.phase != DownloadPhase::Paused,
                                txt,
                            )
                        };
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .fill(if dl.phase == DownloadPhase::Paused {
                                    p.warning
                                } else {
                                    p.accent
                                })
                                .desired_height(8.0)
                                .animate(animate),
                        );
                        ui.add_space(4.0);
                        ui.label(RichText::new(detail).size(11.5).color(p.text_secondary));
                    });
                ui.add_space(8.0);
            } else if let Some(cmd) = self.terminal_active_cmd.clone() {
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.warning))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spinner();
                            theme::badge(ui, "RUNNING", p.warning, p.warning_bg);
                            ui.label(RichText::new(&cmd).monospace().strong().size(12.5));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let stop_btn = egui::Button::new(
                                        RichText::new("Stop").color(p.danger).strong(),
                                    )
                                    .fill(p.danger_bg)
                                    .stroke(Stroke::new(1.0_f32, p.danger))
                                    .corner_radius(CornerRadius::same(6));
                                    if ui.add(stop_btn).clicked() {
                                        self.cancel_active_execution();
                                    }
                                    if ui.button("Open Terminal").clicked() {
                                        self.active_tab = ActiveTab::Terminal;
                                    }
                                },
                            );
                        });
                        if let Some(elapsed_secs) =
                            self.terminal_timeout_warning.as_ref().map(|w| w.elapsed_secs)
                        {
                            ui.add_space(6.0);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Keep Waiting").clicked() {
                                        self.terminal_timeout_warning = None;
                                    }
                                    ui.add_space(6.0);
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!(
                                                        "Running for {}s (exceeded {}s threshold) — click Stop if stuck, or Open Terminal to send input.",
                                                        elapsed_secs, self.config.command_timeout_secs
                                                    ))
                                                    .color(p.warning)
                                                    .size(11.5)
                                                    .strong(),
                                                )
                                                .wrap(),
                                            );
                                        },
                                    );
                                },
                            );
                        }
                    });
                ui.add_space(8.0);
            }
        } else if !self.last_apply_errors.is_empty() {
            let errs = self.last_apply_errors.clone();
            egui::Frame::new()
                .fill(p.danger_bg)
                .stroke(Stroke::new(1.0_f32, p.danger))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        theme::badge(ui, "APPLY ERROR", p.danger, p.card_bg);
                        ui.label(
                            RichText::new(format!("{} error(s) during execution:", errs.len()))
                                .color(p.danger)
                                .strong()
                                .size(12.5),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Dismiss").clicked() {
                                self.last_apply_errors.clear();
                            }
                            if !self.terminal_lines.is_empty()
                                && ui.button("Open Terminal").clicked()
                            {
                                self.active_tab = ActiveTab::Terminal;
                            }
                            if ui.button("Copy Errors for AI").clicked() {
                                let report = errs.join("\n");
                                if self.set_clipboard_text(&report) {
                                    self.notify("Execution error report copied for AI!", false);
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                    for e in errs.iter().take(4) {
                        ui.label(
                            RichText::new(format!("• {e}"))
                                .monospace()
                                .size(11.5)
                                .color(p.text_primary),
                        );
                    }
                });
            ui.add_space(8.0);
        }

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
                            || t.starts_with("@@GET ")
                            || t.starts_with("@@GET* ")
                            || t == "@@RUN"
                            || t.starts_with("@@RUN ")
                            || t.starts_with("@@RUN:")
                            || t.starts_with("@@RUN(")
                            || t.starts_with("@@ZIP ")
                            || t.starts_with("@@UNZIP ")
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
                            || t == "@@DEDUP"
                            || t.starts_with("@@DEDUP ")
                            || t == "@@SORT"
                            || t.starts_with("@@SORT ")
                            || t == "@@TRIM"
                            || t.starts_with("@@TRIM ")
                            || t.starts_with("@@WRAP ")
                            || t.starts_with("@@WRAP:")
                            || t.starts_with("@@FMT ")
                            || t.starts_with("@@CASE ")
                            || t.starts_with("@@SUB ")
                            || t.starts_with("@@SUB* ")
                            || t.starts_with("@@REGEX ")
                            || t.starts_with("@@REGEX* ")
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
                        let resp = ui.add_enabled(
                            !self.applying_patch,
                            egui::TextEdit::multiline(&mut self.raw_input)
                                .desired_rows(10)
                                .desired_width(f32::INFINITY)
                                .layouter(&mut layouter),
                        );
                        let ctx_changed = theme::attach_text_context_menu(
                            &resp,
                            &mut self.raw_input,
                            !self.applying_patch,
                        );
                        if resp.changed() || ctx_changed {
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

        if !self.active_fix_targets.is_empty() {
            let targets = self.active_fix_targets.clone();
            egui::Frame::new()
                .fill(p.accent_soft)
                .stroke(Stroke::new(1.0_f32, p.accent))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let badge_lbl = if targets.len() == 1 {
                            "FIX MODE".to_string()
                        } else {
                            format!("FIX MODE ({})", targets.len())
                        };
                        theme::badge(ui, &badge_lbl, p.accent_text, p.accent);
                        let msg = if targets.len() == 1 {
                            let fix = &targets[0];
                            let blk = fix
                                .failing_block_idx
                                .map(|i| format!(" (Block #{})", i + 1))
                                .unwrap_or_default();
                            format!(
                                "Waiting for fix on '{}'{blk} — copy AI's reply to merge in-place.",
                                fix.path
                            )
                        } else {
                            let names: Vec<String> = targets
                                .iter()
                                .take(3)
                                .map(|t| format!("'{}'", t.path))
                                .collect();
                            let more = if targets.len() > 3 {
                                format!(" (+{} more)", targets.len() - 3)
                            } else {
                                String::new()
                            };
                            format!(
                                "Waiting for fixes on {}{more} — copy AI's reply to merge all in-place.",
                                names.join(", ")
                            )
                        };
                        ui.label(
                            RichText::new(msg)
                                .color(p.text_primary)
                                .size(12.0)
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Cancel Fix Mode").clicked() {
                                self.active_fix_targets.clear();
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        } else if errored_ops >= 2 {
            egui::Frame::new()
                .fill(p.danger_bg)
                .stroke(Stroke::new(1.0_f32, p.danger))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        theme::badge(ui, &format!("{errored_ops} ERRORS"), p.danger, p.card_bg);
                        ui.label(
                            RichText::new(format!(
                                "{errored_ops} operations failed — copy all compact error excerpts together and auto-merge AI's fix."
                            ))
                            .color(p.text_primary)
                            .size(12.0)
                            .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let btn = egui::Button::new(
                                RichText::new(format!("Copy All Errors for AI ({errored_ops})"))
                                    .color(p.danger)
                                    .strong(),
                            )
                            .fill(p.card_bg)
                            .stroke(Stroke::new(1.0_f32, p.danger))
                            .corner_radius(CornerRadius::same(6));
                            if ui.add(btn).clicked() {
                                self.copy_all_errors_for_ai();
                            }
                        });
                    });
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
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.patch_filter)
                                .hint_text("Filter by file, NEW / EDIT / GET / RUN...")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(input_w),
                        );
                        theme::attach_text_context_menu(&resp, &mut self.patch_filter, true);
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
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.patch_filter)
                                .hint_text("Filter by file, NEW / EDIT / GET / RUN...")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(input_w),
                        );
                        theme::attach_text_context_menu(&resp, &mut self.patch_filter, true);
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
                        let mut copy_error_ctx: Option<(usize, String, String)> = None;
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
                                            "EDIT" | "GET" | "ZIP" | "UNZIP" => (p.info, p.info_bg),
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
                                                        RichText::new(format!(
                                                            "+{}",
                                                            item.added_lines
                                                        ))
                                                        .color(p.success)
                                                        .monospace()
                                                        .strong(),
                                                    );
                                                }
                                            },
                                        );
                                    });

                                    ui.add_space(4.0);
                                    if let Some(warn) = &item.danger_warning {
                                        egui::Frame::new()
                                            .fill(p.danger_bg)
                                            .stroke(Stroke::new(1.0_f32, p.danger))
                                            .corner_radius(CornerRadius::same(5))
                                            .inner_margin(Margin::symmetric(8, 4))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(format!("Caution: {warn}"))
                                                        .color(p.danger)
                                                        .strong()
                                                        .size(12.0),
                                                );
                                            });
                                        ui.add_space(4.0);
                                    }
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
                                            ui.add_space(4.0);
                                            if ui
                                                .button("Copy File & Error for AI")
                                                .on_hover_text(
                                                    "Copies the error and compact numbered excerpt so AI can return a fix to merge in-place.",
                                                )
                                                .clicked()
                                            {
                                                copy_error_ctx =
                                                    Some((idx, item.title.clone(), err.clone()));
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
                                                                    match &item.diff_lines[line_idx]
                                                                    {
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
                                                                                RichText::new(
                                                                                    format!(
                                                                                        "   {t}"
                                                                                    ),
                                                                                )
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

                        if let Some((op_idx, path, err)) = copy_error_ctx {
                            self.copy_error_context_for_ai(op_idx, &path, &err);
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
}