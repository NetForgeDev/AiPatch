use crate::config::ShellKind;
use crate::core::net;
use crate::ui::app::{AiPatchApp, TerminalLineKind};
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

impl AiPatchApp {
    pub(super) fn render_terminal_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        let is_running = self.terminal_running || (self.applying_patch && self.terminal_active_cmd.is_some());
        let has_logs = !self.terminal_lines.is_empty();

        ui.horizontal(|ui| {
            ui.label(RichText::new("Terminal & Command Runner").size(20.0).strong());
            if is_running {
                ui.spinner();
                theme::badge(ui, "RUNNING", p.warning, p.warning_bg);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if is_running {
                    let stop_btn = egui::Button::new(
                        RichText::new("Stop Process").color(p.danger).strong(),
                    )
                    .fill(p.danger_bg)
                    .stroke(Stroke::new(1.0_f32, p.danger))
                    .corner_radius(CornerRadius::same(6));
                    if ui.add(stop_btn).clicked() {
                        self.cancel_active_execution();
                    }
                }
                if ui
                    .add_enabled(has_logs, egui::Button::new("Clear Log"))
                    .clicked()
                {
                    self.terminal_lines.clear();
                }
                if ui
                    .add_enabled(has_logs, theme::primary_button("Copy Output for AI", p))
                    .clicked()
                {
                    let combined = self.collect_terminal_text();
                    if self.set_clipboard_text(&combined) {
                        self.notify("Terminal output copied for AI!", false);
                    }
                }
                theme::fluent_checkbox(ui, &mut self.terminal_auto_scroll, "Auto-scroll", p);
            });
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("Working Dir: {}", self.project_root.display()))
                    .monospace()
                    .size(11.5)
                    .color(p.text_secondary),
            );
            ui.label(RichText::new("|").color(p.card_border));
            let proxy_note = if self.config.proxy.apply_to_shell {
                net::proxy_display_url(&self.config.proxy)
            } else {
                "Direct (Shell proxy off)".into()
            };
            ui.label(
                RichText::new(format!("Proxy: {proxy_note}"))
                    .size(11.5)
                    .color(p.text_secondary),
            );
            ui.label(RichText::new("|").color(p.card_border));
            let run_col = if self.config.allow_shell_commands {
                p.success
            } else {
                p.warning
            };
            ui.label(
                RichText::new("Allow @@RUN:")
                    .size(11.5)
                    .color(run_col)
                    .strong(),
            );
            if theme::fluent_toggle(ui, &mut self.config.allow_shell_commands, p)
                .on_hover_text(
                    "Allow AI patches to run shell commands (@@RUN). Always requires manual Apply (never Zero-Click). Synced with Settings.",
                )
                .changed()
            {
                self.save_config();
                self.refresh_preview();
                let msg = if self.config.allow_shell_commands {
                    "Shell commands (@@RUN) enabled (manual Apply still required)."
                } else {
                    "Shell commands (@@RUN) disabled."
                };
                self.notify(msg, false);
            }
        });

        ui.add_space(8.0);

        // Command input bar (switches to live interactive stdin mode while a process is running)
        theme::fluent_card(p).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if is_running && self.terminal_stdin_tx.is_some() {
                ui.horizontal(|ui| {
                    theme::badge(ui, "STDIN", p.accent_text, p.accent);
                    let send_w = 104.0;
                    let input_w = (ui.available_width() - send_w - 10.0).max(160.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.terminal_stdin_input)
                            .hint_text("Process is running — type input (e.g. y) and press Enter to send...")
                            .font(egui::TextStyle::Monospace)
                            .margin(Margin::symmetric(10, 6))
                            .desired_width(input_w),
                    );
                    theme::attach_text_context_menu(&resp, &mut self.terminal_stdin_input, true);

                    let enter_send =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let send_clicked = ui.add(theme::primary_button("Send Input", p)).clicked();
                    if send_clicked || enter_send {
                        let line = std::mem::take(&mut self.terminal_stdin_input);
                        self.send_terminal_stdin_line(line);
                        resp.request_focus();
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("terminal_shell_combo")
                        .selected_text(match self.terminal_shell {
                            ShellKind::Auto | ShellKind::PowerShell => "PowerShell",
                            ShellKind::Cmd => "CMD",
                        })
                        .width(105.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.terminal_shell,
                                ShellKind::PowerShell,
                                "PowerShell",
                            );
                            ui.selectable_value(&mut self.terminal_shell, ShellKind::Cmd, "CMD");
                        });

                    let btns_w = 190.0;
                    let input_w = (ui.available_width() - btns_w - 12.0).max(150.0);
                    let resp = ui.add_enabled(
                        !is_running,
                        egui::TextEdit::singleline(&mut self.terminal_input)
                            .hint_text("Run a command in project folder (e.g. cargo test, git status, npm run build)...")
                            .font(egui::TextStyle::Monospace)
                            .margin(Margin::symmetric(10, 6))
                            .desired_width(input_w),
                    );
                    theme::attach_text_context_menu(&resp, &mut self.terminal_input, !is_running);

                    let enter_submit = !is_running
                        && resp.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && !self.terminal_input.trim().is_empty();

                    let can_run = !is_running && !self.terminal_input.trim().is_empty();
                    let run_clicked = ui
                        .add_enabled(can_run, theme::primary_button("Run", p))
                        .clicked();
                    let admin_clicked = ui
                        .add_enabled(can_run, egui::Button::new("Run as Admin"))
                        .on_hover_text(
                            "Launch this command in an elevated Windows Administrator console (shows UAC prompt)",
                        )
                        .clicked();

                    if run_clicked || enter_submit {
                        let cmd = self.terminal_input.trim().to_string();
                        self.terminal_input.clear();
                        self.spawn_manual_terminal_command(cmd, ctx.clone());
                    } else if admin_clicked {
                        let cmd = self.terminal_input.trim().to_string();
                        self.terminal_input.clear();
                        self.run_terminal_command_as_admin(cmd);
                    }
                });
            }
        });

        if let Some(warn) = self.terminal_timeout_warning.clone() {
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(p.warning_bg)
                .stroke(Stroke::new(1.0_f32, p.warning))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        theme::badge(ui, "LONG RUNNING", p.warning, p.card_bg);
                        ui.label(
                            RichText::new(format!(
                                "'{}' exceeded {}s ({}s elapsed). If it appears stuck or waiting for input, stop it or send input above.",
                                warn.command.lines().next().unwrap_or(&warn.command),
                                self.config.command_timeout_secs,
                                warn.elapsed_secs
                            ))
                            .color(p.text_primary)
                            .size(12.0)
                            .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Keep Waiting").clicked() {
                                self.terminal_timeout_warning = None;
                            }
                            let stop_btn = egui::Button::new(
                                RichText::new("Stop Process").color(p.danger).strong(),
                            )
                            .fill(p.danger_bg)
                            .stroke(Stroke::new(1.0_f32, p.danger))
                            .corner_radius(CornerRadius::same(6));
                            if ui.add(stop_btn).clicked() {
                                self.cancel_active_execution();
                            }
                        });
                    });
                });
        }

        if let Some(active) = &self.terminal_active_cmd {
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(p.accent_soft)
                .stroke(Stroke::new(1.0_f32, p.accent))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(format!("Executing: {active}"))
                                .monospace()
                                .size(12.0)
                                .strong()
                                .color(p.text_primary),
                        );
                    });
                });
        }

        ui.add_space(8.0);

        let log_avail_h = (ui.available_height() - 28.0).max(160.0);
        theme::fluent_card(p).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(log_avail_h);

            if self.terminal_lines.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    ui.label(RichText::new("No command output yet").size(16.0).strong());
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Run a command above or apply a patch with @@RUN directives — live stdout/stderr, exit codes, and stop controls appear here.",
                        )
                        .color(p.text_secondary)
                        .size(12.5),
                    );
                });
            } else {
                let console_bg = if self.config.dark_mode {
                    Color32::from_rgb(20, 22, 26)
                } else {
                    Color32::from_rgb(248, 249, 251)
                };
                let full_text = self.collect_terminal_text();
                let kinds: Vec<TerminalLineKind> =
                    self.terminal_lines.iter().map(|l| l.kind).collect();
                let p_copy = *p;
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = wrap_width;
                    let font_id = egui::FontId::monospace(12.5);
                    let raw = buf.as_str();

                    for (line_idx, chunk) in raw.split_inclusive('\n').enumerate() {
                        let kind = kinds
                            .get(line_idx)
                            .copied()
                            .unwrap_or(TerminalLineKind::Stdout);
                        let fmt = match kind {
                            TerminalLineKind::Command => {
                                let mut f =
                                    egui::TextFormat::simple(font_id.clone(), p_copy.accent);
                                f.background = p_copy.accent_soft;
                                f
                            }
                            TerminalLineKind::Stdout => {
                                egui::TextFormat::simple(font_id.clone(), p_copy.text_primary)
                            }
                            TerminalLineKind::Stderr => {
                                egui::TextFormat::simple(font_id.clone(), p_copy.danger)
                            }
                            TerminalLineKind::Success => {
                                let mut f =
                                    egui::TextFormat::simple(font_id.clone(), p_copy.success);
                                f.background = p_copy.success_bg;
                                f
                            }
                            TerminalLineKind::Error => {
                                let mut f =
                                    egui::TextFormat::simple(font_id.clone(), p_copy.danger);
                                f.background = p_copy.danger_bg;
                                f
                            }
                            TerminalLineKind::System => {
                                egui::TextFormat::simple(font_id.clone(), p_copy.text_secondary)
                            }
                        };
                        job.append(chunk, 0.0, fmt);
                    }

                    ui.fonts_mut(|f| f.layout_job(job))
                };

                let mut copy_req: Option<(String, &'static str)> = None;
                let mut clear_req = false;

                egui::Frame::new()
                    .fill(console_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let mut scroll = egui::ScrollArea::vertical()
                            .id_salt("terminal_log_scroll")
                            .max_height((log_avail_h - 28.0).max(120.0))
                            .auto_shrink([false, false]);
                        if self.terminal_auto_scroll {
                            scroll = scroll.stick_to_bottom(true);
                        }
                        scroll.show(ui, |ui| {
                            let mut readonly_slice = full_text.as_str();
                            let resp = ui.add(
                                egui::TextEdit::multiline(&mut readonly_slice)
                                    .id(egui::Id::new("terminal_output_view"))
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .layouter(&mut layouter),
                            );
                            let total_chars = full_text.chars().count();
                            let preserved_sel =
                                theme::read_preserved_selection(ui.ctx(), &resp, total_chars);

                            resp.context_menu(|ui| {
                                ui.set_min_width(155.0);

                                if let Some(range) = preserved_sel {
                                    theme::restore_text_selection_focus(ui, resp.id, range);
                                }

                                if ui
                                    .add_enabled(
                                        preserved_sel.is_some(),
                                        egui::Button::new("Copy Selection"),
                                    )
                                    .clicked()
                                {
                                    if let Some((s, e)) = preserved_sel {
                                        copy_req = Some((
                                            theme::slice_by_char_range(&full_text, s, e)
                                                .to_string(),
                                            "Selected terminal text copied!",
                                        ));
                                    }
                                }

                                if ui.button("Copy All Output").clicked() {
                                    copy_req = Some((
                                        full_text.clone(),
                                        "Terminal output copied!",
                                    ));
                                }

                                if ui.button("Select All").clicked() {
                                    theme::select_all_in_text_edit(ui, resp.id, total_chars);
                                }

                                ui.separator();

                                if ui.button("Clear Log").clicked() {
                                    clear_req = true;
                                }
                            });
                        });
                    });

                if let Some((txt, toast_msg)) = copy_req {
                    if self.set_clipboard_text(&txt) {
                        self.notify(toast_msg, false);
                    }
                }
                if clear_req {
                    self.terminal_lines.clear();
                }
            }
        });
    }
}
