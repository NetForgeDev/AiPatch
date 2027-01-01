use crate::config::ShellKind;
use crate::core::net;
use crate::ui::ansi::{
    ansi_to_color, classify_terminal_line_color, TerminalLineKind, TerminalSpan,
};
use crate::ui::app::AiPatchApp;
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

const PREV_OFFSET_ID: &str = "terminal_prev_offset_y";

impl AiPatchApp {
    pub(super) fn render_terminal_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        let is_running =
            self.terminal_running || (self.applying_patch && self.terminal_active_cmd.is_some());
        let has_logs = !self.terminal_lines.is_empty();
        let has_err = self.has_terminal_error();
        let mut jump_to_bottom_req = false;
        let mut clear_req = false;

        if self.terminal_expanded && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.terminal_expanded = false;
        }

        // Fixed single-row header: buttons never switch layout or change widget IDs on scroll/state changes.
        ui.horizontal(|ui| {
            ui.label(RichText::new("Terminal Runner").size(20.0).strong());
            if is_running {
                ui.spinner();
                theme::badge(ui, "RUNNING", p.warning, p.warning_bg);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if is_running && ui.add(theme::danger_button("Stop", p)).clicked() {
                    self.cancel_active_execution();
                }

                let (copy_lbl, copy_tip) = if has_err {
                    (
                        "Copy Last Error",
                        "Copies only the most recent failed command and its output for AI",
                    )
                } else {
                    (
                        "Copy Last Run",
                        "Copies only the most recent command and its output for AI",
                    )
                };
                if ui
                    .add_enabled(has_logs, theme::primary_button(copy_lbl, p))
                    .on_hover_text(copy_tip)
                    .clicked()
                {
                    let text_opt = if has_err {
                        self.collect_last_terminal_error()
                    } else {
                        self.collect_last_terminal_run()
                    };
                    if let Some(txt) = text_opt {
                        let msg = if has_err {
                            "Last failed command & log copied for AI!"
                        } else {
                            "Last command output copied for AI!"
                        };
                        self.copy_with_feedback(&txt, msg);
                    } else {
                        self.notify("No command output available to copy.", true);
                    }
                }
            });
        });

        if !self.terminal_expanded {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new(format!("Dir: {}", self.project_root.display()))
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
                        "Allow AI patches to run shell commands (@@RUN). Always requires manual Apply (never Zero-Click). Does not stop an already-running command. Synced with Settings.",
                    )
                    .changed()
                {
                    self.save_config();
                    if !self.applying_patch {
                        self.refresh_preview();
                    }
                    let msg = if self.config.allow_shell_commands {
                        "Shell commands (@@RUN) enabled (manual Apply still required)."
                    } else {
                        "Shell commands (@@RUN) disabled (already-running commands continue)."
                    };
                    self.notify(msg, false);
                    ctx.request_repaint();
                }
            });
        }

        ui.add_space(5.0);

        // Unified compact card holding the command/STDIN bar and inline Favorites chips (no double card borders).
        if !self.terminal_expanded || (is_running && self.terminal_stdin_tx.is_some()) {
            let show_favs = !self.terminal_expanded;
            egui::Frame::new()
                .fill(p.card_bg)
                .stroke(Stroke::new(1.0_f32, p.card_border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    self.render_terminal_input_row(ui, ctx, p, is_running);
                    if show_favs {
                        ui.add_space(5.0);
                        self.render_terminal_favorites_row(ui, ctx, p, is_running);
                    }
                });
        }

        if let Some(warn) = self.terminal_timeout_warning.clone() {
            ui.add_space(5.0);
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

        ui.add_space(6.0);

        // Single sleek edge-to-edge console frame (no double-nested card padding around the log).
        let log_avail_h = ui.available_height().max(160.0);
        let active_cmd_opt = self.terminal_active_cmd.clone();
        egui::Frame::new()
            .fill(p.sidebar_bg)
            .stroke(Stroke::new(1.0_f32, p.card_border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.set_min_height((log_avail_h - 14.0).max(146.0));

                // Draw right-side controls first so left status/command truncates to the exact remaining width with zero overlap.
                let mut copy_all_req = false;
                let expand_lbl = if self.terminal_expanded {
                    "Restore"
                } else {
                    "Expand"
                };
                ui.allocate_ui_with_layout(
                    egui::Vec2::new(ui.available_width(), 24.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if theme::fluent_checkbox(
                            ui,
                            &mut self.terminal_auto_scroll,
                            "Auto-scroll",
                            p,
                        )
                        .on_hover_text(
                            "Keep scrolled to latest output (enabling jumps to bottom)",
                        )
                        .changed()
                            && self.terminal_auto_scroll
                        {
                            jump_to_bottom_req = true;
                            ctx.request_repaint();
                        }
                        ui.label(RichText::new("|").color(p.card_border));
                        if theme::compact_button(ui, expand_lbl, true)
                            .on_hover_text(
                                "Expand or restore the Terminal log area (Esc to restore)",
                            )
                            .clicked()
                        {
                            self.terminal_expanded = !self.terminal_expanded;
                        }
                        if theme::compact_button(ui, "Clear", has_logs)
                            .on_hover_text("Clear terminal log")
                            .clicked()
                        {
                            clear_req = true;
                        }
                        if theme::compact_button(ui, "Copy All", has_logs)
                            .on_hover_text("Copy the entire Terminal history")
                            .clicked()
                        {
                            copy_all_req = true;
                        }

                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                            ui.label(
                                RichText::new("Output")
                                    .strong()
                                    .size(12.0)
                                    .color(p.text_secondary),
                            );
                            if has_logs {
                                let lines_lbl = if self.terminal_lines_trimmed {
                                    format!("{} lines (capped)", self.terminal_lines.len())
                                } else {
                                    format!("{} lines", self.terminal_lines.len())
                                };
                                let lines_resp = ui.label(
                                    RichText::new(lines_lbl)
                                        .size(11.0)
                                        .color(if self.terminal_lines_trimmed {
                                            p.warning
                                        } else {
                                            p.text_secondary
                                        }),
                                );
                                if self.terminal_lines_trimmed {
                                    lines_resp.on_hover_text(format!(
                                        "Older lines were trimmed automatically past {} lines to keep rendering fast and memory bounded.",
                                        crate::ui::app::MAX_TERMINAL_LINES
                                    ));
                                }
                                if !self.terminal_auto_scroll {
                                    theme::badge(ui, "PAUSED", p.warning, p.warning_bg);
                                }
                            }
                            if let Some(active) = &active_cmd_opt {
                                if ui.available_width() > 36.0 {
                                    ui.label(RichText::new("•").color(p.card_border));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(active)
                                                .monospace()
                                                .size(11.5)
                                                .color(p.accent),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(active);
                                }
                            }
                        });
                    },
                );
                if copy_all_req {
                    let combined = self.collect_terminal_text();
                    self.copy_with_feedback(&combined, "Full terminal log copied!");
                }

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

                if self.terminal_lines.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(42.0);
                        ui.label(RichText::new("No command output yet").size(15.5).strong());
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Run a command above or apply a patch with @@RUN directives — live output appears here.",
                            )
                            .color(p.text_secondary)
                            .size(12.0),
                        );
                    });
                } else {
                    let mut copy_req: Option<(String, &'static str)> = None;
                    let scroll_h = (log_avail_h - 54.0).max(110.0);
                    self.render_terminal_output_pane(
                        ui,
                        p,
                        scroll_h,
                        has_err,
                        jump_to_bottom_req,
                        &mut copy_req,
                        &mut clear_req,
                    );
                    if let Some((txt, toast_msg)) = copy_req {
                        self.copy_with_feedback(&txt, toast_msg);
                    }
                }
            });

        if clear_req {
            self.clear_terminal_lines();
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(PREV_OFFSET_ID), 0.0_f32));
            ctx.request_repaint();
        }
    }

    fn copy_with_feedback(&mut self, text: &str, ok_msg: &str) {
        if self.set_clipboard_text(text) {
            self.notify(ok_msg, false);
        } else {
            self.notify("Clipboard is busy — please try copying again.", true);
        }
    }

    fn render_terminal_input_row(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
        is_running: bool,
    ) {
        let modal_open = self.show_clone_dialog
            || self.show_recent_projects
            || self.confirm_action.is_some()
            || self.oversize_prompt.is_some()
            || self.archive_password_prompt.is_some();

        if is_running && self.terminal_stdin_tx.is_some() {
            let row_w = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let send_w = theme::button_width(ui, "Send Input", true);
            let badge_w = 46.0;
            let input_outer_w = (row_w - badge_w - send_w - gap * 2.0).max(80.0);
            let input_inner_w = (input_outer_w - 16.0).max(60.0);

            let mut send_clicked = false;
            let mut enter_send = false;
            let mut input_resp: Option<egui::Response> = None;

            ui.allocate_ui_with_layout(
                egui::Vec2::new(row_w, 28.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().interact_size.y = 28.0;
                    theme::badge(ui, "STDIN", p.accent_text, p.accent);

                    let stdin_id = egui::Id::new("terminal_stdin_input");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.terminal_stdin_input)
                            .id(stdin_id)
                            .hint_text("Type input (e.g. y) and press Enter...")
                            .font(egui::TextStyle::Monospace)
                            .margin(Margin::symmetric(8, 6))
                            .desired_width(input_inner_w),
                    );
                    theme::attach_text_context_menu(&resp, &mut self.terminal_stdin_input, true);
                    keep_terminal_input_focus(
                        ui,
                        &resp,
                        stdin_id,
                        true,
                        modal_open,
                        &mut self.terminal_stdin_input,
                    );
                    enter_send = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    input_resp = Some(resp);

                    send_clicked = ui
                        .add(
                            theme::primary_button("Send Input", p)
                                .min_size(egui::Vec2::new(send_w, 28.0)),
                        )
                        .clicked();
                },
            );

            if send_clicked || enter_send {
                let line = std::mem::take(&mut self.terminal_stdin_input);
                self.send_terminal_stdin_line(line);
                if let Some(resp) = input_resp {
                    resp.request_focus();
                }
            }
        } else {
            let can_run = !is_running && !self.terminal_input.trim().is_empty();
            let row_w = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let row_count = (self.terminal_input.matches('\n').count() + 1).clamp(1, 5);
            let row_h = if row_count == 1 {
                28.0
            } else {
                row_count as f32 * 16.5 + 12.0
            };
            let run_w = theme::button_width(ui, "Run", true);
            let admin_w = theme::button_width(ui, "Run as Admin", false);
            let mut run_clicked = false;
            let mut admin_clicked = false;
            let mut enter_submit = false;

            // Single flat row centered on a 28px baseline; TextEdit inner width accounts for 16px margins so it fits with 0px overflow.
            ui.allocate_ui_with_layout(
                egui::Vec2::new(row_w, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().interact_size.y = 28.0;

                    let (sh_primary, sh_alt) = if cfg!(windows) {
                        ("PowerShell", "CMD")
                    } else {
                        ("pwsh", "Shell (sh)")
                    };
                    let combo_resp = egui::ComboBox::from_id_salt("terminal_shell_combo")
                        .selected_text(match self.terminal_shell {
                            ShellKind::Cmd => sh_alt,
                            ShellKind::Auto | ShellKind::PowerShell => sh_primary,
                        })
                        .width(96.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.terminal_shell,
                                ShellKind::PowerShell,
                                sh_primary,
                            );
                            ui.selectable_value(&mut self.terminal_shell, ShellKind::Cmd, sh_alt);
                        });

                    let actual_combo_w = combo_resp.response.rect.width();
                    let input_outer_w =
                        (row_w - actual_combo_w - run_w - admin_w - gap * 3.0).max(60.0);
                    let input_inner_w = (input_outer_w - 16.0).max(40.0);

                    let input_id = egui::Id::new("terminal_cmd_input");
                    let has_input_focus = ui.memory(|m| m.has_focus(input_id));
                    let is_single_line = !self.terminal_input.contains('\n');
                    enter_submit = !is_running
                        && has_input_focus
                        && !self.terminal_input.trim().is_empty()
                        && (ui.input_mut(|i| {
                            i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                        }) || (is_single_line
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                            })));

                    let resp = ui.add_enabled(
                        !is_running,
                        egui::TextEdit::multiline(&mut self.terminal_input)
                            .id(input_id)
                            .desired_rows(row_count)
                            .hint_text("Enter command (Shift+Enter: newline, ↑/↓: history)")
                            .font(egui::TextStyle::Monospace)
                            .margin(Margin::symmetric(8, 6))
                            .desired_width(input_inner_w),
                    );
                    theme::attach_text_context_menu(&resp, &mut self.terminal_input, !is_running);
                    keep_terminal_input_focus(
                        ui,
                        &resp,
                        input_id,
                        !is_running,
                        modal_open,
                        &mut self.terminal_input,
                    );

                    if resp.changed() {
                        self.terminal_history_cursor = None;
                    }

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
                            let mut st =
                                egui::text_edit::TextEditState::load(ui.ctx(), input_id)
                                    .unwrap_or_default();
                            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                                egui::text::CCursor::new(end_c),
                            )));
                            st.store(ui.ctx(), input_id);
                        }
                    }

                    run_clicked = ui
                        .add_enabled(
                            can_run,
                            theme::primary_button("Run", p)
                                .min_size(egui::Vec2::new(run_w, 28.0)),
                        )
                        .clicked();
                    admin_clicked = ui
                        .add_enabled(
                            can_run,
                            egui::Button::new("Run as Admin")
                                .min_size(egui::Vec2::new(admin_w, 28.0)),
                        )
                        .on_hover_text(
                            "Launch this command in an elevated Administrator prompt (UAC on Windows)",
                        )
                        .clicked();
                },
            );

            if run_clicked || enter_submit {
                let cmd = self.terminal_input.replace("\r\n", "\n").trim().to_string();
                self.terminal_input.clear();
                self.spawn_manual_terminal_command(cmd, ctx.clone());
            } else if admin_clicked {
                let cmd = self.terminal_input.replace("\r\n", "\n").trim().to_string();
                self.terminal_input.clear();
                self.run_terminal_command_as_admin(cmd);
            }
        }
    }

    fn render_terminal_favorites_row(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
        is_running: bool,
    ) {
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

        egui::ScrollArea::vertical()
            .id_salt("term_favorites_scroll")
            .max_height(58.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::new(6.0, 4.0);
                    ui.label(
                        RichText::new("Favorites:")
                            .strong()
                            .color(p.accent)
                            .size(11.5),
                    );
                    if self.config.terminal_favorites.is_empty() {
                        ui.label(
                            RichText::new("Type a command above and click + Pin.")
                                .size(11.0)
                                .color(p.text_secondary),
                        );
                    } else {
                        for (idx, fav) in self.config.terminal_favorites.iter().enumerate() {
                            ui.push_id(("term_fav", idx), |ui| {
                                let single_line = fav.replace("\r\n", "\n").replace('\n', " ⏎ ");
                                let short: String = if single_line.chars().count() > 28 {
                                    format!("{}…", single_line.chars().take(27).collect::<String>())
                                } else {
                                    single_line
                                };
                                let tip = if is_running {
                                    format!("{fav}\n(Click to load into input)")
                                } else {
                                    format!("{fav}\n(Click to run • Shift+Click to edit)")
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
                            egui::Button::new(RichText::new(pin_lbl).size(11.5)),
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
                if !self.config.terminal_favorites.iter().any(|x| x == &cmd) {
                    self.config.terminal_favorites.push(cmd.clone());
                    self.save_config();
                    self.notify(format!("Pinned command '{cmd}'."), false);
                }
            }
        } else if let Some(idx) = remove_fav_idx {
            self.config.terminal_favorites.remove(idx);
            self.save_config();
        } else if let Some((cmd, edit_only)) = run_fav {
            if is_running {
                self.terminal_input = cmd.clone();
                self.notify(
                    format!(
                        "Loaded '{cmd}' into input — ready to run after active command finishes."
                    ),
                    false,
                );
            } else if edit_only {
                self.terminal_input = cmd;
            } else {
                self.spawn_manual_terminal_command(cmd, ctx.clone());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_terminal_output_pane(
        &mut self,
        ui: &mut egui::Ui,
        p: &FluentPalette,
        max_h: f32,
        has_err: bool,
        jump_to_bottom_req: bool,
        copy_req: &mut Option<(String, &'static str)>,
        clear_req: &mut bool,
    ) {
        self.ensure_terminal_text_cache();
        let line_meta: Vec<(TerminalLineKind, Vec<TerminalSpan>)> = self
            .terminal_lines
            .iter()
            .map(|l| (l.kind, l.spans.clone()))
            .collect();
        let last_err_txt = has_err
            .then(|| self.collect_last_terminal_error())
            .flatten();
        let last_run_txt = self.collect_last_terminal_run();
        let full_text = self.cached_terminal_text.as_str();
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
                        if pos < end && chunk.is_char_boundary(pos) && chunk.is_char_boundary(end) {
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
                        let mut f = egui::TextFormat::simple(font_id.clone(), p_copy.accent);
                        f.background = p_copy.accent_soft;
                        f
                    }
                    TerminalLineKind::Stdout | TerminalLineKind::Stderr => {
                        let col = classify_terminal_line_color(chunk, &p_copy);
                        egui::TextFormat::simple(font_id.clone(), col)
                    }
                    TerminalLineKind::Success => {
                        let mut f = egui::TextFormat::simple(font_id.clone(), p_copy.success);
                        f.background = p_copy.success_bg;
                        f
                    }
                    TerminalLineKind::Error => {
                        let mut f = egui::TextFormat::simple(font_id.clone(), p_copy.danger);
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

        let scroll = egui::ScrollArea::vertical()
            .id_salt("terminal_log_scroll")
            .max_height(max_h)
            .auto_shrink([false, false])
            .stick_to_bottom(self.terminal_auto_scroll);

        let mut dragging_text_sel = false;
        let scroll_out = scroll.show(ui, |ui| {
            let mut readonly_slice = full_text;
            let resp = ui.add(
                egui::TextEdit::multiline(&mut readonly_slice)
                    .id(egui::Id::new("terminal_output_view"))
                    .frame(false)
                    .desired_width(f32::INFINITY)
                    .layouter(&mut layouter),
            );
            dragging_text_sel =
                resp.dragged() || (ui.input(|i| i.pointer.primary_down()) && resp.has_focus());
            let total_chars = full_text.chars().count();
            let preserved_sel = theme::read_preserved_selection(ui.ctx(), &resp, total_chars);

            resp.context_menu(|ui| {
                ui.set_min_width(175.0);
                if let Some(range) = preserved_sel {
                    theme::restore_text_selection_focus(ui, resp.id, range);
                }
                if ui
                    .add_enabled(preserved_sel.is_some(), egui::Button::new("Copy Selection"))
                    .clicked()
                {
                    if let Some((s, e)) = preserved_sel {
                        *copy_req = Some((
                            theme::slice_by_char_range(full_text, s, e).to_string(),
                            "Selected terminal text copied!",
                        ));
                    }
                }
                if let Some(err_txt) = &last_err_txt {
                    if ui.button("Copy Last Error").clicked() {
                        *copy_req =
                            Some((err_txt.clone(), "Last failed command & log copied for AI!"));
                    }
                }
                if let Some(run_txt) = &last_run_txt {
                    if ui.button("Copy Last Command").clicked() {
                        *copy_req = Some((run_txt.clone(), "Last command output copied!"));
                    }
                }
                if ui.button("Copy All Output").clicked() {
                    *copy_req = Some((full_text.to_string(), "Full terminal log copied!"));
                }
                if ui.button("Select All").clicked() {
                    theme::select_all_in_text_edit(ui, resp.id, total_chars);
                }
                ui.separator();
                if ui.button("Clear Log").clicked() {
                    *clear_req = true;
                }
            });
        });

        let prev_id = egui::Id::new(PREV_OFFSET_ID);
        let prev_offset = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(prev_id))
            .unwrap_or(scroll_out.state.offset.y);
        let mut cur_offset = scroll_out.state.offset.y;
        let max_offset = (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
        let dist_from_bottom = (max_offset - cur_offset).max(0.0);
        let is_scrollable = max_offset > 10.0;
        let prev_auto_scroll = self.terminal_auto_scroll;

        if jump_to_bottom_req {
            let mut st = scroll_out.state;
            st.offset.y = max_offset;
            st.store(ui.ctx(), scroll_out.id);
            cur_offset = max_offset;
            self.terminal_auto_scroll = true;
        } else if dragging_text_sel {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let edge = 24.0;
                if pos.y > scroll_out.inner_rect.bottom() - edge && dist_from_bottom > 0.5 {
                    let speed =
                        ((pos.y - (scroll_out.inner_rect.bottom() - edge)) * 0.65).clamp(5.0, 28.0);
                    let mut st = scroll_out.state;
                    st.offset.y = (st.offset.y + speed).min(max_offset);
                    st.store(ui.ctx(), scroll_out.id);
                    cur_offset = st.offset.y;
                    ui.ctx().request_repaint();
                } else if pos.y < scroll_out.inner_rect.top() + edge && cur_offset > 0.5 {
                    let speed =
                        (((scroll_out.inner_rect.top() + edge) - pos.y) * 0.65).clamp(5.0, 28.0);
                    let mut st = scroll_out.state;
                    st.offset.y = (st.offset.y - speed).max(0.0);
                    st.store(ui.ctx(), scroll_out.id);
                    cur_offset = st.offset.y;
                    self.terminal_auto_scroll = false;
                    ui.ctx().request_repaint();
                }
            }
        } else if is_scrollable {
            let moved_up = cur_offset + 0.5 < prev_offset;
            let scroll_up_input = ui.rect_contains_pointer(scroll_out.inner_rect)
                && ui.input(|i| i.smooth_scroll_delta.y > 0.5 || i.raw_scroll_delta.y > 0.5);
            let key_up =
                ui.input(|i| i.key_pressed(egui::Key::PageUp) || i.key_pressed(egui::Key::Home));

            if self.terminal_auto_scroll
                && (moved_up || scroll_up_input || key_up)
                && dist_from_bottom > 6.0
            {
                self.terminal_auto_scroll = false;
            } else if !self.terminal_auto_scroll
                && !moved_up
                && !scroll_up_input
                && dist_from_bottom <= 8.0
            {
                self.terminal_auto_scroll = true;
            }
        } else {
            self.terminal_auto_scroll = true;
        }

        ui.ctx().data_mut(|d| d.insert_temp(prev_id, cur_offset));
        if self.terminal_auto_scroll != prev_auto_scroll || jump_to_bottom_req {
            ui.ctx().request_repaint();
        }
    }
}

/// Keeps keyboard focus on the active Terminal input box without breaking modals, popups,
/// the shell dropdown, or text selection + `Ctrl+C` inside the read-only output log.
fn keep_terminal_input_focus(
    ui: &egui::Ui,
    resp: &egui::Response,
    target_id: egui::Id,
    enabled: bool,
    modal_open: bool,
    target_buf: &mut String,
) {
    if !enabled || modal_open || egui::Popup::is_any_open(ui.ctx()) {
        return;
    }

    let focus_mem_id = egui::Id::new("term_focus_target");
    let prev_target = ui.ctx().data(|d| d.get_temp::<egui::Id>(focus_mem_id));
    let mode_changed = prev_target != Some(target_id);
    ui.ctx()
        .data_mut(|d| d.insert_temp(focus_mem_id, target_id));

    let output_id = egui::Id::new("terminal_output_view");
    let combo_id = egui::Id::new("terminal_shell_combo");
    let cur_focus = ui.memory(|m| m.focused());
    let output_focused = cur_focus == Some(output_id);
    let plain_typing = ui.input(|i| {
        !i.modifiers.command
            && !i.modifiers.ctrl
            && !i.modifiers.alt
            && i.events.iter().any(|ev| matches!(ev, egui::Event::Text(_)))
    });

    if output_focused && plain_typing {
        let typed: String = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|ev| match ev {
                    egui::Event::Text(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect()
        });
        if !typed.is_empty() {
            target_buf.push_str(&typed);
            let end_c = target_buf.chars().count();
            let mut st =
                egui::text_edit::TextEditState::load(ui.ctx(), target_id).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(end_c),
            )));
            st.store(ui.ctx(), target_id);
        }
    }

    let keep_focus = mode_changed
        || cur_focus.is_none()
        || (output_focused && plain_typing)
        || cur_focus.is_some_and(|id| id != target_id && id != output_id && id != combo_id);
    if keep_focus {
        resp.request_focus();
    }
}
