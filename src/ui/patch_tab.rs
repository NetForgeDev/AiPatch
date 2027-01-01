use crate::core::applier::{self, DiffLine, OpStatus};

use crate::core::downloader::DownloadPhase;
use crate::core::parser;
use crate::ui::app::ActiveTab;
use crate::ui::app::AiPatchApp;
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

        let has_shell = self
            .current_plan
            .as_ref()
            .is_some_and(applier::plan_has_shell_commands);
        let blocked_by_terminal = has_shell && self.terminal_running;
        let can_apply = selected_ops > 0
            && !selected_has_errors
            && !self.applying_patch
            && !blocked_by_terminal;
        if errored_ops == 0 {
            self.patch_errors_only = false;
        }
        let is_pack_only = self
            .current_plan
            .as_ref()
            .is_some_and(applier::plan_is_pack_only);
        let has_pack = self
            .current_plan
            .as_ref()
            .is_some_and(applier::plan_has_pack_requests);
        let apply_lbl = if self.applying_patch {
            "Applying...".into()
        } else if is_pack_only {
            if total_ops > 0 && selected_ops != total_ops {
                format!("Select & Copy ({selected_ops}/{total_ops})")
            } else {
                "Select & Copy Context".into()
            }
        } else if has_pack {
            if total_ops > 0 && selected_ops != total_ops {
                format!("Apply & Copy ({selected_ops}/{total_ops})")
            } else {
                "Apply & Copy Context".into()
            }
        } else if total_ops > 0 && selected_ops != total_ops {
            format!("Apply Selected ({selected_ops}/{total_ops})")
        } else {
            "Apply Changes".into()
        };
        let has_visible_content = !self.raw_input.is_empty()
            && (self.parse_error.is_some() || total_ops > 0 || self.show_raw_editor);
        let is_applying = self.applying_patch;
        let undo_enabled = !is_applying && !self.running_history_op;
        let has_backup = self.last_backup.is_some();
        let needed_w = if has_backup { 680.0 } else { 600.0 };
        self.handle_patch_shortcuts(ctx, can_apply, has_shell, errored_ops, total_ops);

        let apply_tip = if blocked_by_terminal {
            "Stop or wait for the active Terminal command before applying @@RUN"
        } else if has_shell {
            "Apply changes (Ctrl+Enter — required for @@RUN patches)"
        } else {
            "Apply changes (Enter or Ctrl+Enter)"
        };

        let mut actions = Vec::with_capacity(4);
        let mut clear_idx = None;
        let mut undo_idx = None;
        if has_visible_content {
            clear_idx = Some(actions.len());
            actions.push(theme::TabBtn::normal("Clear").enabled(!is_applying));
        }
        let paste_idx = actions.len();
        actions.push(
            theme::TabBtn::normal("Paste Clipboard")
                .enabled(!is_applying)
                .tooltip("Paste patch from clipboard (Ctrl+V when not editing text)"),
        );
        if has_backup {
            undo_idx = Some(actions.len());
            actions.push(
                theme::TabBtn::normal("Undo Last")
                    .enabled(undo_enabled)
                    .tooltip("Undo last applied patch (Ctrl+Alt+Z)"),
            );
        }
        let apply_idx = actions.len();
        actions.push(
            theme::TabBtn::primary(&apply_lbl)
                .enabled(can_apply)
                .tooltip(apply_tip),
        );

        if let Some(clicked) = theme::responsive_tab_header(
            ui,
            "Patch Applier",
            needed_w,
            p,
            |ui| {
                if is_applying {
                    ui.spinner();
                    ui.label(
                        RichText::new("Applying changes...")
                            .color(p.accent)
                            .size(12.0),
                    );
                }
            },
            |ui| {
                theme::fluent_checkbox(ui, &mut self.show_raw_editor, "Raw Editor", p)
                    .on_hover_text("Toggle Raw Patch Editor (Ctrl+E)");
            },
            &actions,
        ) {
            if Some(clicked) == clear_idx {
                self.clear_patch_state();
            } else if clicked == paste_idx {
                self.paste_patch_from_clipboard(ctx);
            } else if Some(clicked) == undo_idx {
                self.undo_last_backup_async(ctx.clone());
            } else if clicked == apply_idx {
                self.execute_current_plan(ctx.clone(), false);
            }
        }

        ui.add_space(10.0);

        // Live execution monitor for active downloads (Pause/Resume/Cancel) or shell commands (Stop/Terminal)
        if !self.queued_patches.is_empty() {
            let q_len = self.queued_patches.len();
            let toggle_lbl = if self.show_patch_queue {
                "Hide List"
            } else {
                "Show Queue"
            };
            let badge_lbl = format!("QUEUE ({q_len})");
            if let Some(clicked) = theme::fluent_action_banner(
                ui,
                p.accent_soft,
                p.accent,
                Some((&badge_lbl, p.accent_text, p.accent)),
                "Previous unapplied patch(es) were saved so nothing is lost.",
                p.text_primary,
                &[
                    theme::BannerAction::primary("Restore Latest"),
                    theme::BannerAction::normal(toggle_lbl),
                    theme::BannerAction::normal("Clear Queue"),
                ],
                p,
            ) {
                match clicked {
                    0 => self.restore_queued_patch(q_len - 1),
                    1 => self.show_patch_queue = !self.show_patch_queue,
                    _ => {
                        self.queued_patches.clear();
                        self.show_patch_queue = false;
                    }
                }
            }
            if self.show_patch_queue && !self.queued_patches.is_empty() {
                ui.add_space(4.0);
                let mut restore_idx = None;
                let mut remove_idx = None;
                theme::fluent_card(p).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("patch_queue_scroll")
                        .max_height(130.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for (idx, q_raw) in self.queued_patches.iter().enumerate().rev() {
                                let first = q_raw
                                    .lines()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or("(empty)")
                                    .trim();
                                let preview: String = first.chars().take(64).collect();
                                ui.push_id(("queued_patch", idx), |ui| {
                                    ui.horizontal(|ui| {
                                        theme::badge(
                                            ui,
                                            &format!("#{}", idx + 1),
                                            p.accent,
                                            p.accent_soft,
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(preview).monospace().size(12.0),
                                            )
                                            .truncate(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.button("×").clicked() {
                                                    remove_idx = Some(idx);
                                                }
                                                if ui
                                                    .add_enabled(
                                                        !self.applying_patch,
                                                        egui::Button::new("Restore"),
                                                    )
                                                    .clicked()
                                                {
                                                    restore_idx = Some(idx);
                                                }
                                            },
                                        );
                                    });
                                });
                            }
                        });
                });
                if let Some(rm) = remove_idx {
                    self.queued_patches.remove(rm);
                    if self.queued_patches.is_empty() {
                        self.show_patch_queue = false;
                    }
                } else if let Some(ri) = restore_idx {
                    self.restore_queued_patch(ri);
                }
            }
            ui.add_space(8.0);
        }

        if self.applying_patch {
            if let Some(dl) = self.active_download.clone() {
                let avail_w = ui.available_width().max(160.0);
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.accent))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        let inner_w = (avail_w - 24.0).max(130.0);
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        // Wrap inside horizontal() so row height stays bounded instead of filling CentralPanel vertically.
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
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&dl.op_label).monospace().strong().size(12.5),
                                )
                                .truncate(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add(theme::danger_button("Cancel", p)).clicked() {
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
                        ui.add(
                            egui::Label::new(
                                RichText::new(&dl.url)
                                    .monospace()
                                    .size(11.0)
                                    .color(p.text_secondary),
                            )
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        let (frac, animate, detail) = if dl.phase == DownloadPhase::Extracting {
                            let f = dl
                                .extracted_total
                                .filter(|&t| t > 0)
                                .map(|t| (dl.extracted_files as f32 / t as f32).clamp(0.0, 1.0))
                                .unwrap_or(0.0);
                            let txt = match dl.extracted_total {
                                Some(t) => {
                                    format!("Extracting {}/{} file(s)...", dl.extracted_files, t)
                                }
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
                                None => {
                                    format!("{:.2} MB downloaded  —  {:.0} KB/s", dl_mb, speed_kb)
                                }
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
                if let Some(elapsed_secs) = self
                    .terminal_timeout_warning
                    .as_ref()
                    .map(|w| w.elapsed_secs)
                {
                    let msg = format!(
                        "{cmd}\nRunning for {elapsed_secs}s (exceeded {}s threshold) — click Stop if stuck, or Open Terminal to send input.",
                        self.config.command_timeout_secs
                    );
                    if let Some(clicked) = theme::fluent_action_banner(
                        ui,
                        p.card_bg,
                        p.warning,
                        Some(("LONG RUNNING", p.warning, p.warning_bg)),
                        &msg,
                        p.text_primary,
                        &[
                            theme::BannerAction::normal("Open Terminal"),
                            theme::BannerAction::normal("Keep Waiting"),
                            theme::BannerAction::danger("Stop"),
                        ],
                        p,
                    ) {
                        match clicked {
                            0 => self.active_tab = ActiveTab::Terminal,
                            1 => self.terminal_timeout_warning = None,
                            _ => self.cancel_active_execution(),
                        }
                    }
                } else if let Some(clicked) = theme::fluent_action_banner(
                    ui,
                    p.card_bg,
                    p.warning,
                    Some(("RUNNING", p.warning, p.warning_bg)),
                    &cmd,
                    p.text_primary,
                    &[
                        theme::BannerAction::normal("Open Terminal"),
                        theme::BannerAction::danger("Stop"),
                    ],
                    p,
                ) {
                    if clicked == 0 {
                        self.switch_tab(ActiveTab::Terminal, ctx);
                    } else {
                        self.cancel_active_execution();
                    }
                }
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
                                self.switch_tab(ActiveTab::Terminal, ctx);
                            }
                            if ui.button("Copy Errors for AI").clicked() {
                                let report = if let Some(last_cmd_err) =
                                    self.collect_last_terminal_error()
                                {
                                    format!("{}\n\n{last_cmd_err}", errs.join("\n"))
                                } else {
                                    errs.join("\n")
                                };
                                if self.set_clipboard_text(&report) {
                                    self.notify("Execution error report copied for AI!", false);
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                    for e in errs.iter().take(4) {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("• {e}"))
                                    .monospace()
                                    .size(11.5)
                                    .color(p.text_primary),
                            )
                            .wrap(),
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
                    if let Some(ln) = self.parse_error_line {
                        theme::badge(ui, &format!("Error at Line {ln}"), p.danger, p.danger_bg);
                    }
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
                let danger_bg = p.danger_bg;
                let err_line = self.parse_error_line;
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = wrap_width;
                    let font_id = egui::FontId::monospace(12.5);
                    let raw = buf.as_str();

                    for (line_idx, chunk) in raw.split_inclusive('\n').enumerate() {
                        let is_err_line = err_line == Some(line_idx + 1);
                        let trimmed = chunk.trim_start();
                        let t = trimmed.trim_end();
                        if parser::is_top_level_directive_line(t) {
                            if let Some(space_pos) = chunk.find(' ') {
                                let (kw, rest) = chunk.split_at(space_pos);
                                let mut f_kw =
                                    egui::TextFormat::simple(font_id.clone(), accent_col);
                                let mut f_rest = egui::TextFormat::simple(font_id.clone(), ok_col);
                                if is_err_line {
                                    f_kw.background = danger_bg;
                                    f_rest.background = danger_bg;
                                }
                                job.append(kw, 0.0, f_kw);
                                job.append(rest, 0.0, f_rest);
                                continue;
                            }
                        }

                        let color = if t.eq_ignore_ascii_case("@@END") {
                            accent_col
                        } else if parser::is_edit_sub_directive_line(t) {
                            warn_col
                        } else {
                            text_col
                        };
                        let mut fmt = egui::TextFormat::simple(font_id.clone(), color);
                        if is_err_line {
                            fmt.background = danger_bg;
                        }
                        job.append(chunk, 0.0, fmt);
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
                                .id(egui::Id::new("raw_patch_editor_input"))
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

        if let Some(err) = self.parse_error.clone() {
            let err_msg = format!("Parse Error: {err}");
            let actions: Vec<theme::BannerAction<'_>> = if self.show_raw_editor {
                vec![theme::BannerAction::danger("Copy Error for AI")]
            } else {
                vec![
                    theme::BannerAction::danger("Copy Error for AI"),
                    theme::BannerAction::normal("Open Raw Editor"),
                ]
            };
            if let Some(clicked) = theme::fluent_action_banner(
                ui,
                p.danger_bg,
                p.danger,
                Some(("SYNTAX", p.danger, p.card_bg)),
                &err_msg,
                p.text_primary,
                &actions,
                p,
            ) {
                if clicked == 0 {
                    let report = self
                        .parse_error_report
                        .clone()
                        .unwrap_or_else(|| err_msg.clone());
                    let est_tok = report.len() / 4;
                    if self.set_clipboard_text(&report) {
                        self.notify(
                            format!("Copied compact parse error context (~{est_tok} tok) for AI!"),
                            false,
                        );
                    }
                } else {
                    self.show_raw_editor = true;
                }
            }

            if let Some(err_ln) = self.parse_error_line {
                let excerpt = parser::parse_error_excerpt_lines(&self.raw_input, err_ln, 2);
                if !excerpt.is_empty() {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(p.canvas_bg)
                        .stroke(Stroke::new(1.0_f32, p.card_border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            for (ln, txt, is_target) in excerpt {
                                let prefix = if is_target { ">>" } else { "  " };
                                let line_txt = format!("{prefix}{ln:>4}| {txt}");
                                let col = if is_target {
                                    p.danger
                                } else {
                                    p.text_secondary
                                };
                                let mut rt =
                                    RichText::new(line_txt).monospace().size(12.0).color(col);
                                if is_target {
                                    rt = rt.strong();
                                }
                                ui.add(egui::Label::new(rt).wrap());
                            }
                        });
                }
            }
            ui.add_space(8.0);
        }

        if !self.active_fix_targets.is_empty() {
            let targets = self.active_fix_targets.clone();
            let badge_lbl = if targets.len() == 1 {
                "FIX MODE".to_string()
            } else {
                format!("FIX MODE ({})", targets.len())
            };
            let msg = if targets.len() == 1 {
                let fix = &targets[0];
                let blk = if fix.failing_block_indices.is_empty() {
                    String::new()
                } else if fix.failing_block_indices.len() == 1 {
                    format!(" (Block #{})", fix.failing_block_indices[0] + 1)
                } else {
                    let nums: Vec<String> = fix
                        .failing_block_indices
                        .iter()
                        .map(|i| format!("#{}", i + 1))
                        .collect();
                    format!(" (Blocks {})", nums.join(", "))
                };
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
            if theme::fluent_action_banner(
                ui,
                p.accent_soft,
                p.accent,
                Some((&badge_lbl, p.accent_text, p.accent)),
                &msg,
                p.text_primary,
                &[theme::BannerAction::normal("Cancel Fix Mode")],
                p,
            ) == Some(0)
            {
                self.active_fix_targets.clear();
            }
            ui.add_space(8.0);
        } else if errored_ops >= 2 {
            let badge_lbl = format!("{errored_ops} ERRORS");
            let msg = format!(
                "{errored_ops} operations failed — copy all compact error excerpts together and auto-merge AI's fix."
            );
            let act_lbl = format!("Copy All Errors for AI ({errored_ops})");
            let filter_lbl = if self.patch_errors_only {
                "Show All Ops"
            } else {
                "Show Errors Only"
            };
            if let Some(clicked) = theme::fluent_action_banner(
                ui,
                p.danger_bg,
                p.danger,
                Some((&badge_lbl, p.danger, p.card_bg)),
                &msg,
                p.text_primary,
                &[
                    theme::BannerAction::normal(filter_lbl),
                    theme::BannerAction::danger(&act_lbl),
                ],
                p,
            ) {
                if clicked == 0 {
                    self.patch_errors_only = !self.patch_errors_only;
                } else {
                    self.copy_all_errors_for_ai();
                }
            }
            ui.add_space(8.0);
        }

        if let Some(plan) = self.current_plan.clone() {
            if !plan.warnings.is_empty() {
                egui::Frame::new()
                    .fill(p.warning_bg)
                    .stroke(Stroke::new(1.0_f32, p.warning))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        let inner_w = ui.available_width().max(120.0);
                        ui.set_max_width(inner_w);
                        if plan.warnings.len() == 1 {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("Warning: {}", plan.warnings[0]))
                                        .color(p.warning)
                                        .size(12.0)
                                        .strong(),
                                )
                                .wrap(),
                            );
                        } else {
                            let hdr = format!(
                                "Parser Warnings ({}) — auto-recovered (click to expand details)",
                                plan.warnings.len()
                            );
                            egui::CollapsingHeader::new(
                                RichText::new(hdr).color(p.warning).size(12.0).strong(),
                            )
                            .id_salt("patch_warnings_group")
                            .default_open(false)
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("patch_warnings_scroll")
                                    .max_height(130.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        for w in &plan.warnings {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("• {w}"))
                                                        .color(p.warning)
                                                        .size(11.5),
                                                )
                                                .wrap(),
                                            );
                                        }
                                    });
                            });
                        }
                    });
                ui.add_space(6.0);
            }

            if plan.previews.is_empty() {
                self.render_empty_patch_state(ui, ctx, p);
                return;
            }

            // Responsive search bar & bulk selection controls (wraps cleanly on narrow windows)
            theme::fluent_card(p).show(ui, |ui| {
                let avail_w = ui.available_width();
                if avail_w >= 710.0 {
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Deselect All").clicked() {
                                for idx in 0..plan.previews.len() {
                                    self.excluded_patch_indices.insert(idx);
                                }
                            }
                            if ui.button("Select All").clicked() {
                                self.excluded_patch_indices.clear();
                            }
                            if errored_ops > 0 {
                                let e_lbl = format!("Errors Only ({errored_ops})");
                                let active = self.patch_errors_only;
                                let e_btn = egui::Button::new(
                                    RichText::new(e_lbl)
                                        .color(if active { p.accent_text } else { p.danger })
                                        .strong()
                                        .size(12.0),
                                )
                                .fill(if active { p.danger } else { p.danger_bg })
                                .stroke(Stroke::new(1.0_f32, p.danger))
                                .corner_radius(CornerRadius::same(6));
                                if ui.add(e_btn).clicked() {
                                    self.patch_errors_only = !self.patch_errors_only;
                                }
                            }
                            ui.label(
                                RichText::new(format!("Selected: {selected_ops}/{total_ops}"))
                                    .color(p.text_secondary)
                                    .size(12.0),
                            );

                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new("Search:").color(p.text_secondary).size(13.0),
                                    );
                                    let clear_reserve = if self.patch_filter.is_empty() {
                                        0.0
                                    } else {
                                        26.0 + ui.spacing().item_spacing.x
                                    };
                                    let input_w = (ui.available_width() - clear_reserve).max(120.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.patch_filter)
                                            .id(egui::Id::new("patch_search_input"))
                                            .hint_text(
                                                "Filter by file, NEW / EDIT / GET / RUN... (Ctrl+F)",
                                            )
                                            .margin(Margin::symmetric(10, 6))
                                            .desired_width(input_w),
                                    );
                                    theme::attach_text_context_menu(
                                        &resp,
                                        &mut self.patch_filter,
                                        true,
                                    );
                                    if !self.patch_filter.is_empty()
                                        && theme::icon_clear_button(ui, p)
                                    {
                                        self.patch_filter.clear();
                                    }
                                },
                            );
                        });
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Search:").color(p.text_secondary).size(13.0));
                        let clear_reserve = if self.patch_filter.is_empty() {
                            0.0
                        } else {
                            26.0 + ui.spacing().item_spacing.x
                        };
                        let input_w = (ui.available_width() - clear_reserve).max(120.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.patch_filter)
                                .id(egui::Id::new("patch_search_input"))
                                .hint_text("Filter by file, NEW / EDIT / GET / RUN... (Ctrl+F)")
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

            let q = self.patch_filter.to_lowercase();

            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(Margin {
                        left: 2,
                        right: 14,
                        top: 4,
                        bottom: 16,
                    })
                    .show(ui, |ui| {
                        let mut shown = 0usize;
                        let mut copy_error_ctx: Option<(usize, String, String)> = None;
                        let mut enable_run_clicked = false;
                        for (idx, item) in plan.previews.iter().enumerate() {
                            if self.patch_errors_only && !matches!(item.status, OpStatus::Error(_))
                            {
                                continue;
                            }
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
                                        ui.add_enabled_ui(!self.applying_patch, |ui| {
                                            if theme::fluent_checkbox(ui, &mut included, "", p)
                                                .on_hover_text(
                                                    "Include or skip this change when applying",
                                                )
                                                .changed()
                                            {
                                                if included {
                                                    self.excluded_patch_indices.remove(&idx);
                                                } else {
                                                    self.excluded_patch_indices.insert(idx);
                                                }
                                            }
                                        });

                                        let (fg, bg) = theme::op_badge_colors(item.badge, p);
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
                                                ui.set_min_width(ui.available_width());
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!("Caution: {warn}"))
                                                            .color(p.danger)
                                                            .strong()
                                                            .size(12.0),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                        ui.add_space(4.0);
                                    }
                                    match &item.status {
                                        OpStatus::Ready { note } => {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(note)
                                                        .color(p.text_secondary)
                                                        .size(12.0),
                                                )
                                                .wrap(),
                                            );
                                        }
                                        OpStatus::Error(err) => {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("Error: {err}"))
                                                        .color(p.danger)
                                                        .strong()
                                                        .size(12.5),
                                                )
                                                .wrap(),
                                            );
                                            if applier::op_is_blocked_by_settings(err) {
                                                if item.badge == "RUN" {
                                                    ui.add_space(4.0);
                                                    if ui
                                                        .add(theme::primary_button(
                                                            "Allow @@RUN (Manual Apply)",
                                                            p,
                                                        ))
                                                        .clicked()
                                                    {
                                                        enable_run_clicked = true;
                                                    }
                                                }
                                            } else {
                                                ui.add_space(4.0);
                                                let real_target = Self::real_target_for_op(
                                                    self.current_doc
                                                        .as_ref()
                                                        .and_then(|d| d.operations.get(idx)),
                                                    &item.title,
                                                );
                                                if ui
                                                    .button("Copy File & Error for AI")
                                                    .on_hover_text(
                                                        "Copies the error and compact numbered excerpt so AI can return a fix to merge in-place.",
                                                    )
                                                    .clicked()
                                                {
                                                    copy_error_ctx =
                                                        Some((idx, real_target, err.clone()));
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
                                                                    let (prefix, text, col, bg) =
                                                                        match &item.diff_lines
                                                                            [line_idx]
                                                                        {
                                                                            DiffLine::Context(t)
                                                                                if t == "···" =>
                                                                            {
                                                                                (
                                                                                    "",
                                                                                    "── ··· ──",
                                                                                    p.accent,
                                                                                    None,
                                                                                )
                                                                            }
                                                                            DiffLine::Context(
                                                                                t,
                                                                            ) => (
                                                                                "   ",
                                                                                t.as_str(),
                                                                                p.text_secondary,
                                                                                None,
                                                                            ),
                                                                            DiffLine::Added(t) => (
                                                                                "+  ",
                                                                                t.as_str(),
                                                                                p.success,
                                                                                Some(p.success_bg),
                                                                            ),
                                                                            DiffLine::Removed(
                                                                                t,
                                                                            ) => (
                                                                                "-  ",
                                                                                t.as_str(),
                                                                                p.danger,
                                                                                Some(p.danger_bg),
                                                                            ),
                                                                        };
                                                                    let galley = ui.fonts_mut(|f| {
                                                                        f.layout_no_wrap(
                                                                            format!(
                                                                                "{prefix}{text}"
                                                                            ),
                                                                            egui::FontId::monospace(
                                                                                12.0,
                                                                            ),
                                                                            col,
                                                                        )
                                                                    });
                                                                    let desired_w = (galley.size().x
                                                                        + 14.0)
                                                                        .max(ui.available_width());
                                                                    let (rect, _) = ui
                                                                        .allocate_exact_size(
                                                                            egui::Vec2::new(
                                                                                desired_w, 20.0,
                                                                            ),
                                                                            egui::Sense::hover(),
                                                                        );
                                                                    if ui.is_rect_visible(rect) {
                                                                        if let Some(bg_col) = bg {
                                                                            ui.painter()
                                                                                .rect_filled(
                                                                                    rect,
                                                                                    CornerRadius::same(3),
                                                                                    bg_col,
                                                                                );
                                                                        }
                                                                        let pos = egui::pos2(
                                                                            rect.left() + 6.0,
                                                                            rect.center().y
                                                                                - galley.size().y
                                                                                    * 0.5,
                                                                        );
                                                                        ui.painter()
                                                                            .galley(pos, galley, col);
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

                        if enable_run_clicked {
                            self.config.allow_shell_commands = true;
                            self.save_config();
                            if !self.applying_patch {
                                self.refresh_preview();
                            }
                            self.notify(
                                "Shell commands (@@RUN) enabled (manual Apply still required).",
                                false,
                            );
                            ctx.request_repaint();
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
            self.render_empty_patch_state(ui, ctx, p);
        }
    }

    /// Centralized, collision-free keyboard shortcuts for Patch Applier.
    fn handle_patch_shortcuts(
        &mut self,
        ctx: &egui::Context,
        can_apply: bool,
        has_shell: bool,
        errored_ops: usize,
        total_ops: usize,
    ) {
        let modal_open = self.show_clone_dialog
            || self.show_recent_projects
            || self.confirm_action.is_some()
            || self.reapply_error_dialog.is_some()
            || self.oversize_prompt.is_some()
            || self.archive_password_prompt.is_some();
        if modal_open || egui::Popup::is_any_open(ctx) {
            return;
        }

        let raw_id = egui::Id::new("raw_patch_editor_input");
        let search_id = egui::Id::new("patch_search_input");
        let focused = ctx.memory(|m| m.focused());
        let text_focused = focused == Some(raw_id) || focused == Some(search_id);
        let any_focused = focused.is_some();
        let cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let cmd_alt = egui::Modifiers::COMMAND | egui::Modifiers::ALT;

        // Apply: Ctrl+Enter always works; plain Enter only applies safe non-@@RUN patches when nothing is focused.
        if can_apply && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
        {
            self.execute_current_plan(ctx.clone(), false);
            return;
        }
        if can_apply
            && !has_shell
            && !any_focused
            && !ctx.input(|i| i.pointer.any_down())
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        {
            self.execute_current_plan(ctx.clone(), false);
            return;
        }

        if errored_ops > 0 && ctx.input_mut(|i| i.consume_key(cmd_shift, egui::Key::E)) {
            self.patch_errors_only = !self.patch_errors_only;
            ctx.request_repaint();
            return;
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::E)) {
            self.show_raw_editor = !self.show_raw_editor;
            ctx.request_repaint();
            return;
        }

        if ctx.input_mut(|i| i.consume_key(cmd_shift, egui::Key::C)) {
            if self.parse_error.is_some() {
                let report = self.parse_error_report.clone().unwrap_or_else(|| {
                    format!(
                        "Parse Error: {}",
                        self.parse_error.clone().unwrap_or_default()
                    )
                });
                let est_tok = report.len() / 4;
                if self.set_clipboard_text(&report) {
                    self.notify(
                        format!("Copied compact parse error context (~{est_tok} tok) for AI!"),
                        false,
                    );
                }
            } else if errored_ops >= 2 {
                self.copy_all_errors_for_ai();
            } else if errored_ops == 1 {
                let single = self.current_plan.as_ref().and_then(|pl| {
                    pl.previews.iter().enumerate().find_map(|(idx, it)| {
                        if let OpStatus::Error(err) = &it.status {
                            Some((idx, it.title.clone(), err.clone()))
                        } else {
                            None
                        }
                    })
                });
                if let Some((idx, title, err)) = single {
                    if applier::op_is_blocked_by_settings(&err) {
                        self.notify(
                            "This operation is blocked by Settings — enable it instead of sending to AI.",
                            false,
                        );
                    } else {
                        let target = Self::real_target_for_op(
                            self.current_doc
                                .as_ref()
                                .and_then(|d| d.operations.get(idx)),
                            &title,
                        );
                        self.copy_error_context_for_ai(idx, &target, &err);
                    }
                }
            }
            ctx.request_repaint();
            return;
        }

        if total_ops > 0
            && focused != Some(raw_id)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
        {
            ctx.memory_mut(|m| m.request_focus(search_id));
            return;
        }

        if !text_focused
            && !self.applying_patch
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::V))
        {
            self.paste_patch_from_clipboard(ctx);
            ctx.request_repaint();
            return;
        }

        if !self.applying_patch
            && !self.running_history_op
            && self.last_backup.is_some()
            && ctx.input_mut(|i| i.consume_key(cmd_alt, egui::Key::Z))
        {
            self.undo_last_backup_async(ctx.clone());
            ctx.request_repaint();
            return;
        }

        if !self.applying_patch
            && !self.queued_patches.is_empty()
            && ctx.input_mut(|i| i.consume_key(cmd_shift, egui::Key::Q))
        {
            self.restore_queued_patch(self.queued_patches.len() - 1);
            ctx.request_repaint();
            return;
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if focused == Some(search_id) || !self.patch_filter.is_empty() {
                self.patch_filter.clear();
                if focused == Some(search_id) {
                    ctx.memory_mut(|m| m.surrender_focus(search_id));
                }
            } else if self.patch_errors_only {
                self.patch_errors_only = false;
            } else if !self.active_fix_targets.is_empty() {
                self.active_fix_targets.clear();
            } else if self.show_raw_editor {
                self.show_raw_editor = false;
            }
            ctx.request_repaint();
        }
    }

    fn clear_patch_state(&mut self) {
        self.raw_input.clear();
        self.excluded_patch_indices.clear();
        self.patch_filter.clear();
        self.patch_errors_only = false;
        self.current_doc = None;
        self.active_fix_targets.clear();
        self.current_plan = None;
        self.parse_error = None;
        self.parse_error_line = None;
        self.parse_error_report = None;
    }

    fn real_target_for_op(op: Option<&crate::core::model::PatchOp>, fallback: &str) -> String {
        use crate::core::model::PatchOp;
        match op {
            Some(
                PatchOp::NewFile { path, .. }
                | PatchOp::EditFile { path, .. }
                | PatchOp::Delete { path },
            ) => path.clone(),
            Some(PatchOp::PackRequest { items, .. }) => items
                .first()
                .map(|i| i.path.clone())
                .unwrap_or_else(|| "@@PACK".into()),
            _ => fallback.to_string(),
        }
    }

    fn render_empty_patch_state(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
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
                    let raw_btn_lbl = if self.show_raw_editor {
                        "Close Raw Editor"
                    } else {
                        "Open Raw Editor"
                    };
                    let pair_w = theme::button_width(ui, "Paste Clipboard", true)
                        + ui.spacing().item_spacing.x
                        + theme::button_width(ui, raw_btn_lbl, false);
                    ui.add_space((ui.available_width() - pair_w).max(0.0) * 0.5);
                    if ui.add(theme::primary_button("Paste Clipboard", p)).clicked() {
                        self.paste_patch_from_clipboard(ctx);
                    }
                    if ui.button(raw_btn_lbl).clicked() {
                        self.show_raw_editor = !self.show_raw_editor;
                    }
                });
                ui.add_space(28.0);
            });
        });
    }
}
