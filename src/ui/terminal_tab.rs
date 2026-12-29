use crate::config::ShellKind;
use crate::core::net;
use crate::ui::ansi::{
    ansi_to_color, classify_terminal_line_color, TerminalLineKind, TerminalSpan,
};
use crate::ui::app::AiPatchApp;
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
        let has_err = self.has_terminal_error();
        let mut jump_to_bottom_req = false;

        if self.terminal_expanded && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.terminal_expanded = false;
        }

        let copy_lbl = if has_err {
            "Copy Last Error"
        } else {
            "Copy Last Run"
        };
        let expand_lbl = if self.terminal_expanded {
            "Restore View"
        } else {
            "Expand Log"
        };
        let needed_w = if is_running {
            940.0
        } else if !self.terminal_auto_scroll && has_logs {
            870.0
        } else {
            790.0
        };

        if ui.available_width() >= needed_w {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Terminal & Command Runner").size(20.0).strong());
                if is_running {
                    ui.spinner();
                    theme::badge(ui, "RUNNING", p.warning, p.warning_bg);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_running && ui.add(theme::danger_button("Stop Process", p)).clicked() {
                        self.cancel_active_execution();
                    }
                    if ui
                        .button(expand_lbl)
                        .on_hover_text("Expand or restore the Terminal log area (Esc to restore)")
                        .clicked()
                    {
                        self.terminal_expanded = !self.terminal_expanded;
                    }
                    if ui
                        .add_enabled(has_logs, egui::Button::new("Clear Log"))
                        .clicked()
                    {
                        self.terminal_lines.clear();
                        self.terminal_auto_scroll = true;
                    }
                    if ui
                        .add_enabled(has_logs, egui::Button::new("Copy All"))
                        .on_hover_text("Copy the entire Terminal history")
                        .clicked()
                    {
                        let combined = self.collect_terminal_text();
                        if self.set_clipboard_text(&combined) {
                            self.notify("Full terminal log copied!", false);
                        }
                    }
                    if ui
                        .add_enabled(has_logs, theme::primary_button(copy_lbl, p))
                        .on_hover_text(if has_err {
                            "Copies only the most recent failed command and its output for AI"
                        } else {
                            "Copies only the most recent command and its output for AI"
                        })
                        .clicked()
                    {
                        let text_opt = if has_err {
                            self.collect_last_terminal_error()
                        } else {
                            self.collect_last_terminal_run()
                        };
                        if let Some(txt) = text_opt {
                            if self.set_clipboard_text(&txt) {
                                let msg = if has_err {
                                    "Last failed command & log copied for AI!"
                                } else {
                                    "Last command output copied for AI!"
                                };
                                self.notify(msg, false);
                            }
                        }
                    }
                    if has_logs && !self.terminal_auto_scroll && ui.button("Jump ↓").clicked() {
                        self.terminal_auto_scroll = true;
                        jump_to_bottom_req = true;
                    }
                    theme::fluent_checkbox(ui, &mut self.terminal_auto_scroll, "Auto-scroll", p);
                });
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Terminal & Command Runner").size(20.0).strong());
                if is_running {
                    ui.spinner();
                    theme::badge(ui, "RUNNING", p.warning, p.warning_bg);
                }
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                theme::fluent_checkbox(ui, &mut self.terminal_auto_scroll, "Auto-scroll", p);
                if has_logs && !self.terminal_auto_scroll && ui.button("Jump ↓").clicked() {
                    self.terminal_auto_scroll = true;
                    jump_to_bottom_req = true;
                }
                if ui
                    .add_enabled(has_logs, theme::primary_button(copy_lbl, p))
                    .clicked()
                {
                    let text_opt = if has_err {
                        self.collect_last_terminal_error()
                    } else {
                        self.collect_last_terminal_run()
                    };
                    if let Some(txt) = text_opt {
                        if self.set_clipboard_text(&txt) {
                            let msg = if has_err {
                                "Last failed command & log copied for AI!"
                            } else {
                                "Last command output copied for AI!"
                            };
                            self.notify(msg, false);
                        }
                    }
                }
                if ui
                    .add_enabled(has_logs, egui::Button::new("Copy All"))
                    .clicked()
                {
                    let combined = self.collect_terminal_text();
                    if self.set_clipboard_text(&combined) {
                        self.notify("Full terminal log copied!", false);
                    }
                }
                if ui
                    .add_enabled(has_logs, egui::Button::new("Clear Log"))
                    .clicked()
                {
                    self.terminal_lines.clear();
                    self.terminal_auto_scroll = true;
                }
                if ui
                    .button(expand_lbl)
                    .on_hover_text("Expand or restore the Terminal log area (Esc to restore)")
                    .clicked()
                {
                    self.terminal_expanded = !self.terminal_expanded;
                }
                if is_running && ui.add(theme::danger_button("Stop Process", p)).clicked() {
                    self.cancel_active_execution();
                }
            });
        }

        if !self.terminal_expanded {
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
        }

        ui.add_space(8.0);

        // Command input bar (hidden in Expand Log mode unless a running process needs interactive stdin)
        if !self.terminal_expanded || (is_running && self.terminal_stdin_tx.is_some()) {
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
                    let (sh_primary, sh_alt) = if cfg!(windows) {
                        ("PowerShell", "CMD")
                    } else {
                        ("pwsh", "Shell (sh)")
                    };
                    egui::ComboBox::from_id_salt("terminal_shell_combo")
                        .selected_text(match self.terminal_shell {
                            ShellKind::Cmd => sh_alt,
                            ShellKind::Auto | ShellKind::PowerShell => sh_primary,
                        })
                        .width(105.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.terminal_shell,
                                ShellKind::PowerShell,
                                sh_primary,
                            );
                            ui.selectable_value(&mut self.terminal_shell, ShellKind::Cmd, sh_alt);
                        });

                    let btns_w = 190.0;
                    let input_w = (ui.available_width() - btns_w - 12.0).max(150.0);
                    let input_id = egui::Id::new("terminal_cmd_input");
                    let has_input_focus = ui.memory(|m| m.has_focus(input_id));
                    let is_single_line = !self.terminal_input.contains('\n');
                    // Consume Enter before TextEdit so single-line submits immediately and Ctrl/Cmd+Enter runs multi-line scripts
                    let enter_submit = !is_running
                        && has_input_focus
                        && !self.terminal_input.trim().is_empty()
                        && (ui.input_mut(|i| {
                            i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                        }) || (is_single_line
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                            })));

                    let row_count = (self.terminal_input.matches('\n').count() + 1).clamp(1, 6);
                    let resp = ui.add_enabled(
                        !is_running,
                        egui::TextEdit::multiline(&mut self.terminal_input)
                            .id(input_id)
                            .desired_rows(row_count)
                            .hint_text("Enter command (Shift+Enter: newline, Ctrl+Enter: run all, ↑/↓: history)")
                            .font(egui::TextStyle::Monospace)
                            .margin(Margin::symmetric(10, 6))
                            .desired_width(input_w),
                    );
                    theme::attach_text_context_menu(&resp, &mut self.terminal_input, !is_running);

                    if resp.changed() {
                        self.terminal_history_cursor = None;
                    }

                    // Allow Up/Down arrow history browsing on single-line input AND while stepping through history entries (including multi-line ones).
                    if !is_running
                        && resp.has_focus()
                        && (self.terminal_history_cursor.is_some()
                            || !self.terminal_input.contains('\n'))
                        && !self.terminal_cmd_history.is_empty()
                    {
                        let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
                        let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
                        let mut navigated = false;

                        if up {
                            match self.terminal_history_cursor {
                                None => {
                                    self.terminal_history_draft = self.terminal_input.clone();
                                    let idx = self.terminal_cmd_history.len() - 1;
                                    self.terminal_history_cursor = Some(idx);
                                    self.terminal_input = self.terminal_cmd_history[idx].clone();
                                    navigated = true;
                                }
                                Some(idx) if idx > 0 => {
                                    let next = idx - 1;
                                    self.terminal_history_cursor = Some(next);
                                    self.terminal_input = self.terminal_cmd_history[next].clone();
                                    navigated = true;
                                }
                                _ => {}
                            }
                        } else if down {
                            if let Some(idx) = self.terminal_history_cursor {
                                if idx + 1 < self.terminal_cmd_history.len() {
                                    let next = idx + 1;
                                    self.terminal_history_cursor = Some(next);
                                    self.terminal_input = self.terminal_cmd_history[next].clone();
                                } else {
                                    self.terminal_history_cursor = None;
                                    self.terminal_input = self.terminal_history_draft.clone();
                                }
                                navigated = true;
                            }
                        }

                        if navigated {
                            let end_c = self.terminal_input.chars().count();
                            let mut st = egui::text_edit::TextEditState::load(ui.ctx(), input_id)
                                .unwrap_or_default();
                            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                                egui::text::CCursor::new(end_c),
                            )));
                            st.store(ui.ctx(), input_id);
                        }
                    }

                    let can_run = !is_running && !self.terminal_input.trim().is_empty();
                    let run_clicked = ui
                        .add_enabled(can_run, theme::primary_button("Run", p))
                        .clicked();
                    let admin_clicked = ui
                        .add_enabled(can_run, egui::Button::new("Run as Admin"))
                        .on_hover_text(
                            "Launch this command in an elevated Administrator prompt (UAC on Windows)",
                        )
                        .clicked();

                    if run_clicked || enter_submit {
                        let cmd = self
                            .terminal_input
                            .replace("\r\n", "\n")
                            .trim()
                            .to_string();
                        self.terminal_input.clear();
                        self.spawn_manual_terminal_command(cmd, ctx.clone());
                    } else if admin_clicked {
                        let cmd = self
                            .terminal_input
                            .replace("\r\n", "\n")
                            .trim()
                            .to_string();
                        self.terminal_input.clear();
                        self.run_terminal_command_as_admin(cmd);
                    }
                });
            }
        });
        }

        if !self.terminal_expanded {
            ui.add_space(6.0);
            let mut run_fav: Option<(String, bool)> = None;
            let mut remove_fav_idx: Option<usize> = None;
            let mut pin_req = false;
            let pin_candidate = if !self.terminal_input.trim().is_empty() {
                Some(self.terminal_input.trim().to_string())
            } else {
                self.terminal_cmd_history.last().cloned()
            };
            let already_pinned = pin_candidate
                .as_ref()
                .is_some_and(|c| self.config.terminal_favorites.iter().any(|x| x == c));
            let shift_held = ui.input(|i| i.modifiers.shift);

            egui::Frame::new()
                .fill(p.card_bg)
                .stroke(Stroke::new(1.0_f32, p.card_border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Favorites:")
                                .strong()
                                .color(p.accent)
                                .size(12.0),
                        );
                        if self.config.terminal_favorites.is_empty() {
                            ui.label(
                                RichText::new("Type a frequent command above and click + Pin.")
                                    .size(11.5)
                                    .color(p.text_secondary),
                            );
                        } else {
                            for (idx, fav) in self.config.terminal_favorites.iter().enumerate() {
                                ui.push_id(("term_fav", idx), |ui| {
                                    let single_line =
                                        fav.replace("\r\n", "\n").replace('\n', " ⏎ ");
                                    let short: String = if single_line.chars().count() > 28 {
                                        format!(
                                            "{}…",
                                            single_line.chars().take(27).collect::<String>()
                                        )
                                    } else {
                                        single_line
                                    };
                                    let tip = if is_running {
                                        format!("{fav}\n(Click to load into input)")
                                    } else {
                                        format!(
                                            "{fav}\n(Click to run • Shift+Click to edit)"
                                        )
                                    };
                                    match theme::action_chip(ui, &short, &tip, "Unpin command", p) {
                                        theme::ChipAction::Clicked => {
                                            run_fav = Some((fav.clone(), shift_held));
                                        }
                                        theme::ChipAction::Removed => {
                                            remove_fav_idx = Some(idx);
                                        }
                                        theme::ChipAction::None => {}
                                    }
                                });
                            }
                        }
                        let pin_lbl = if already_pinned { "Pinned" } else { "+ Pin" };
                        let pin_btn = ui
                            .add_enabled(
                                pin_candidate.is_some() && !already_pinned,
                                egui::Button::new(pin_lbl),
                            )
                            .on_hover_text("Pin current input (or last run command) for this project")
                            .on_disabled_hover_text(if already_pinned {
                                "This command is already pinned"
                            } else {
                                "Enter or run a command first to pin it"
                            });
                        if pin_btn.clicked() {
                            pin_req = true;
                        }
                    });
                });

            if pin_req {
                if let Some(cmd) = pin_candidate {
                    if !self
                        .config
                        .terminal_favorites
                        .iter()
                        .any(|x| x == &cmd)
                    {
                        self.config.terminal_favorites.push(cmd.clone());
                        self.save_config();
                        self.notify(format!("Pinned command '{cmd}'."), false);
                    }
                }
            } else if let Some(idx) = remove_fav_idx {
                self.config.terminal_favorites.remove(idx);
                self.save_config();
            } else if let Some((cmd, edit_only)) = run_fav {
                if is_running || edit_only {
                    self.terminal_input = cmd;
                } else {
                    self.spawn_manual_terminal_command(cmd, ctx.clone());
                }
            }
        }

        if let Some(warn) = self.terminal_timeout_warning.clone() {
            ui.add_space(6.0);
            let warn_msg = format!(
                "'{}' exceeded {}s ({}s elapsed). If it appears stuck or waiting for input, stop it or send input above.",
                warn.command.lines().next().unwrap_or(&warn.command),
                self.config.command_timeout_secs,
                warn.elapsed_secs
            );
            if let Some(clicked) = theme::fluent_action_banner(
                ui,
                p.warning_bg,
                p.warning,
                Some(("LONG RUNNING", p.warning, p.card_bg)),
                &warn_msg,
                p.text_primary,
                &[
                    theme::BannerAction::danger("Stop Process"),
                    theme::BannerAction::normal("Keep Waiting"),
                ],
                p,
            ) {
                if clicked == 0 {
                    self.cancel_active_execution();
                } else {
                    self.terminal_timeout_warning = None;
                }
            }
        }

        if let Some(active) = &self.terminal_active_cmd {
            ui.add_space(6.0);
            let avail_w = ui.available_width().max(140.0);
            egui::Frame::new()
                .fill(p.accent_soft)
                .stroke(Stroke::new(1.0_f32, p.accent))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    let inner_w = (avail_w - 20.0).max(110.0);
                    ui.set_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let text_w = ui.available_width().max(60.0);
                        ui.vertical(|ui| {
                            ui.set_max_width(text_w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("Executing: {active}"))
                                        .monospace()
                                        .size(12.0)
                                        .strong()
                                        .color(p.text_primary),
                                )
                                .wrap(),
                            );
                        });
                    });
                });
        }

        ui.add_space(8.0);

        let log_avail_h = (ui.available_height() - 32.0).max(160.0);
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
                let line_meta: Vec<(TerminalLineKind, Vec<TerminalSpan>)> = self
                    .terminal_lines
                    .iter()
                    .map(|l| (l.kind, l.spans.clone()))
                    .collect();
                let dark_mode = self.config.dark_mode;
                let p_copy = *p;
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = wrap_width;
                    let font_id = egui::FontId::monospace(12.5);
                    let raw = buf.as_str();

                    for (line_idx, chunk) in raw.split_inclusive('\n').enumerate() {
                        let (kind, spans) = line_meta
                            .get(line_idx)
                            .map(|(k, s)| (*k, s.as_slice()))
                            .unwrap_or((TerminalLineKind::Stdout, &[]));

                        if !spans.is_empty()
                            && matches!(kind, TerminalLineKind::Stdout | TerminalLineKind::Stderr)
                        {
                            let mut pos = 0usize;
                            for sp in spans {
                                let end = (pos + sp.len).min(chunk.len());
                                if pos < end
                                    && chunk.is_char_boundary(pos)
                                    && chunk.is_char_boundary(end)
                                {
                                    let col = ansi_to_color(sp.color, dark_mode, &p_copy);
                                    job.append(
                                        &chunk[pos..end],
                                        0.0,
                                        egui::TextFormat::simple(font_id.clone(), col),
                                    );
                                    pos = end;
                                }
                            }
                            if pos < chunk.len() && chunk.is_char_boundary(pos) {
                                job.append(
                                    &chunk[pos..],
                                    0.0,
                                    egui::TextFormat::simple(font_id.clone(), p_copy.text_primary),
                                );
                            }
                            continue;
                        }

                        let fmt = match kind {
                            TerminalLineKind::Command => {
                                let mut f =
                                    egui::TextFormat::simple(font_id.clone(), p_copy.accent);
                                f.background = p_copy.accent_soft;
                                f
                            }
                            TerminalLineKind::Stdout | TerminalLineKind::Stderr => {
                                let col = classify_terminal_line_color(chunk, &p_copy);
                                egui::TextFormat::simple(font_id.clone(), col)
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
                        let mut dragging_text_sel = false;
                        let scroll_out = scroll.show(ui, |ui| {
                            let mut readonly_slice = full_text.as_str();
                            let resp = ui.add(
                                egui::TextEdit::multiline(&mut readonly_slice)
                                    .id(egui::Id::new("terminal_output_view"))
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .layouter(&mut layouter),
                            );
                            dragging_text_sel = resp.dragged()
                                || (ui.input(|i| i.pointer.primary_down()) && resp.has_focus());
                            let total_chars = full_text.chars().count();
                            let preserved_sel =
                                theme::read_preserved_selection(ui.ctx(), &resp, total_chars);

                            resp.context_menu(|ui| {
                                ui.set_min_width(175.0);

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

                                if has_err && ui.button("Copy Last Error").clicked() {
                                    if let Some(txt) = self.collect_last_terminal_error() {
                                        copy_req = Some((
                                            txt,
                                            "Last failed command & log copied for AI!",
                                        ));
                                    }
                                }

                                if ui.button("Copy Last Command").clicked() {
                                    if let Some(txt) = self.collect_last_terminal_run() {
                                        copy_req = Some((txt, "Last command output copied!"));
                                    }
                                }

                                if ui.button("Copy All Output").clicked() {
                                    copy_req = Some((
                                        full_text.clone(),
                                        "Full terminal log copied!",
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

                        // Smart follow + drag-selection autoscroll (scrolls smoothly when dragging past top/bottom edges)
                        let max_offset =
                            (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
                        let dist_from_bottom = (max_offset - scroll_out.state.offset.y).max(0.0);
                        if jump_to_bottom_req {
                            let mut st = scroll_out.state;
                            st.offset.y = max_offset;
                            st.store(ui.ctx(), scroll_out.id);
                        } else if dragging_text_sel {
                            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                                let edge = 24.0;
                                if pos.y > scroll_out.inner_rect.bottom() - edge
                                    && dist_from_bottom > 0.5
                                {
                                    let speed = ((pos.y - (scroll_out.inner_rect.bottom() - edge))
                                        * 0.65)
                                        .clamp(5.0, 28.0);
                                    let mut st = scroll_out.state;
                                    st.offset.y = (st.offset.y + speed).min(max_offset);
                                    st.store(ui.ctx(), scroll_out.id);
                                    ui.ctx().request_repaint();
                                } else if pos.y < scroll_out.inner_rect.top() + edge
                                    && scroll_out.state.offset.y > 0.5
                                {
                                    let speed = (((scroll_out.inner_rect.top() + edge) - pos.y)
                                        * 0.65)
                                        .clamp(5.0, 28.0);
                                    let mut st = scroll_out.state;
                                    st.offset.y = (st.offset.y - speed).max(0.0);
                                    st.store(ui.ctx(), scroll_out.id);
                                    self.terminal_auto_scroll = false;
                                    ui.ctx().request_repaint();
                                }
                            }
                        } else {
                            let pointer_inside = ui.rect_contains_pointer(scroll_out.inner_rect);
                            let user_scrolled_up =
                                pointer_inside && ui.input(|i| i.smooth_scroll_delta.y > 0.5);
                            let user_dragged_up =
                                ui.input(|i| i.pointer.any_down()) && dist_from_bottom > 28.0;
                            let user_key_up = ui.input(|i| {
                                i.key_pressed(egui::Key::PageUp) || i.key_pressed(egui::Key::Home)
                            }) && dist_from_bottom > 10.0;

                            if self.terminal_auto_scroll
                                && (user_scrolled_up || user_dragged_up || user_key_up)
                            {
                                self.terminal_auto_scroll = false;
                            } else if !self.terminal_auto_scroll
                                && !user_scrolled_up
                                && max_offset > 10.0
                                && dist_from_bottom <= 8.0
                            {
                                self.terminal_auto_scroll = true;
                            }
                        }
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

// ANSI coloring and plain-line classification moved to `src/ui/ansi.rs`.
