use crate::config::PromptSplitMode;
use crate::ui::app::AiPatchApp;
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

impl AiPatchApp {
    pub(super) fn render_prompt_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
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
                        let text = self.config.effective_prompt();
                        if self.set_clipboard_text(&text) {
                            self.notify("Magic Prompt copied to clipboard!", false);
                        }
                    }
                    if ui.button(edit_label).clicked() {
                        self.prompt_edit_mode = !self.prompt_edit_mode;
                        if self.prompt_edit_mode {
                            self.prompt_draft = self.config.effective_prompt();
                        }
                    }
                    if ui
                        .add_enabled(is_customized, egui::Button::new("Reset to Default"))
                        .clicked()
                    {
                        self.config.custom_prompt = None;
                        self.prompt_draft = self.config.effective_prompt();
                        self.save_config();
                        self.notify("Prompt reset to default.", false);
                    }
                    if ui
                        .add_enabled(!self.checking_prompt_update, egui::Button::new(chk_label))
                        .clicked()
                    {
                        self.spawn_check_prompt_update(false, false, ctx.clone());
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
                    self.spawn_check_prompt_update(false, false, ctx.clone());
                }
                if ui
                    .add_enabled(is_customized, egui::Button::new("Reset to Default"))
                    .clicked()
                {
                    self.config.custom_prompt = None;
                    self.prompt_draft = self.config.effective_prompt();
                    self.save_config();
                    self.notify("Prompt reset to default.", false);
                }
                if ui.button(edit_label).clicked() {
                    self.prompt_edit_mode = !self.prompt_edit_mode;
                    if self.prompt_edit_mode {
                        self.prompt_draft = self.config.effective_prompt();
                    }
                }
                if ui.add(theme::primary_button("Copy Prompt", p)).clicked() {
                    let text = self.config.effective_prompt();
                    if self.set_clipboard_text(&text) {
                        self.notify("Magic Prompt copied to clipboard!", false);
                    }
                }
            });
        }

        ui.add(
            egui::Label::new(
                RichText::new(
                    "Paste this once at the start of any AI chat. You can customize it freely or fetch prompt updates from GitHub without redownloading the app.",
                )
                .color(p.text_secondary),
            )
            .wrap(),
        );
        ui.add_space(8.0);

        if let Some(new_prompt) = self.pending_prompt_update.clone() {
            if let Some(clicked) = theme::fluent_action_banner(
                ui,
                p.accent_soft,
                p.accent,
                Some(("UPDATE", p.accent_text, p.accent)),
                "A newer Magic Prompt was found on GitHub (PROMPT.md).",
                p.text_primary,
                &[
                    theme::BannerAction::primary("Apply Updated Prompt"),
                    theme::BannerAction::normal("Dismiss"),
                ],
                p,
            ) {
                if clicked == 0 {
                    self.config.synced_default_prompt = Some(new_prompt.clone());
                    self.config.custom_prompt = None;
                    self.prompt_draft = new_prompt;
                    self.pending_prompt_update = None;
                    self.save_config();
                    self.notify("Magic Prompt updated from GitHub!", false);
                } else {
                    self.pending_prompt_update = None;
                }
            }
            ui.add_space(8.0);
        }

        let panel_w = ui.available_width();
        theme::fluent_card(p).show(ui, |ui| {
            let inner_w = (panel_w - 28.0).max(200.0);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            let mut split_changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Large Patch Splitting:")
                        .strong()
                        .size(12.5)
                        .color(p.text_primary),
                );
                if ui
                    .add_enabled(
                        !is_customized,
                        egui::RadioButton::new(
                            self.config.prompt_split_mode == PromptSplitMode::Auto,
                            "Auto (AI Decides)",
                        ),
                    )
                    .on_hover_text(
                        "AI outputs one reply when safe and splits only if output risks truncation",
                    )
                    .clicked()
                {
                    self.config.prompt_split_mode = PromptSplitMode::Auto;
                    split_changed = true;
                }
                if ui
                    .add_enabled(
                        !is_customized,
                        egui::RadioButton::new(
                            self.config.prompt_split_mode == PromptSplitMode::SingleReply,
                            "Single Reply (No Split)",
                        ),
                    )
                    .on_hover_text(
                        "Instructs AI to output all changes in one reply without splitting into parts",
                    )
                    .clicked()
                {
                    self.config.prompt_split_mode = PromptSplitMode::SingleReply;
                    split_changed = true;
                }
                if ui
                    .add_enabled(
                        !is_customized,
                        egui::RadioButton::new(
                            self.config.prompt_split_mode == PromptSplitMode::Custom,
                            "Custom Limit",
                        ),
                    )
                    .on_hover_text(
                        "Set your own max lines and max files thresholds before splitting",
                    )
                    .clicked()
                {
                    self.config.prompt_split_mode = PromptSplitMode::Custom;
                    split_changed = true;
                }

                if is_customized {
                    ui.label(
                        RichText::new("(Custom prompt active — Reset to Default to use presets)")
                            .size(11.5)
                            .color(p.text_secondary),
                    );
                }
            });

            if !is_customized && self.config.prompt_split_mode == PromptSplitMode::Custom {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Max Lines:").size(12.0).color(p.text_secondary));
                    let mut lines_u64 = self.config.prompt_split_max_lines as u64;
                    if ui
                        .add(
                            egui::Slider::new(&mut lines_u64, 50..=2000)
                                .step_by(25.0)
                                .show_value(false),
                        )
                        .changed()
                    {
                        self.config.prompt_split_max_lines = lines_u64 as usize;
                        split_changed = true;
                    }
                    ui.label(
                        RichText::new(format!("{lines_u64} lines"))
                            .monospace()
                            .size(11.5)
                            .strong(),
                    );

                    ui.add_space(12.0);
                    ui.label(RichText::new("Max Files:").size(12.0).color(p.text_secondary));
                    let mut files_u64 = self.config.prompt_split_max_files as u64;
                    if ui
                        .add(
                            egui::Slider::new(&mut files_u64, 1..=30)
                                .step_by(1.0)
                                .show_value(false),
                        )
                        .changed()
                    {
                        self.config.prompt_split_max_files = files_u64 as usize;
                        split_changed = true;
                    }
                    ui.label(
                        RichText::new(format!("{files_u64} files"))
                            .monospace()
                            .size(11.5)
                            .strong(),
                    );
                });
            }

            if !is_customized {
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(5.0);

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Prompt Capabilities:")
                            .strong()
                            .size(12.5)
                            .color(p.text_primary),
                    );
                    if theme::fluent_checkbox(
                        ui,
                        &mut self.config.prompt_include_pack,
                        "Context Request (@@PACK)",
                        p,
                    )
                    .on_hover_text(
                        "Allows AI to request specific files or line ranges via @@PACK when it needs more code context",
                    )
                    .changed()
                    {
                        split_changed = true;
                    }
                    if theme::fluent_checkbox(
                        ui,
                        &mut self.config.prompt_include_get,
                        "Downloads & Archives (@@GET/ZIP)",
                        p,
                    )
                    .on_hover_text(
                        "Includes @@GET, @@ZIP, and @@UNZIP instructions in the prompt (saves tokens when unchecked)",
                    )
                    .changed()
                    {
                        split_changed = true;
                    }
                    if theme::fluent_checkbox(
                        ui,
                        &mut self.config.prompt_include_run,
                        "Shell Commands (@@RUN)",
                        p,
                    )
                    .on_hover_text(
                        "Includes @@RUN instructions in the prompt (also requires Allow @@RUN in Settings/Terminal to execute)",
                    )
                    .changed()
                    {
                        split_changed = true;
                    }
                    if theme::fluent_checkbox(
                        ui,
                        &mut self.config.prompt_include_quality,
                        "Code Quality Rules",
                        p,
                    )
                    .on_hover_text(
                        "Includes KISS/YAGNI/SRP/DRY guidance (~120 tokens; uncheck to minimize prompt tokens even further)",
                    )
                    .changed()
                    {
                        split_changed = true;
                    }
                });

                ui.add_space(6.0);
                let est_tokens = self.config.effective_prompt().len() / 4;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Extra Note:")
                            .strong()
                            .size(12.0)
                            .color(p.text_secondary),
                    );
                    let badge_txt = format!("~{est_tokens} tok");
                    let note_w = (inner_w - 175.0).max(120.0);
                    let note_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.config.prompt_extra_note)
                            .hint_text("Optional permanent note (e.g. 'Reply in Persian', 'Use Vue 3 + TypeScript')...")
                            .margin(Margin::symmetric(8, 4))
                            .desired_width(note_w),
                    );
                    let note_ctx = theme::attach_text_context_menu(
                        &note_resp,
                        &mut self.config.prompt_extra_note,
                        true,
                    );
                    if note_resp.changed() || note_ctx {
                        split_changed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        theme::badge(ui, &badge_txt, p.accent, p.accent_soft);
                    });
                });
            }

            if split_changed {
                self.save_config();
            }
        });
        ui.add_space(8.0);

        let body_w = ui.available_width();
        theme::fluent_card(p).show(ui, |ui| {
            let inner_w = (body_w - 28.0).max(200.0);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let content_w = (inner_w - 16.0).max(180.0);
                    ui.set_max_width(content_w);
                    if self.prompt_edit_mode {
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut self.prompt_draft)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(22)
                                .desired_width(content_w),
                        );
                        let ctx_changed =
                            theme::attach_text_context_menu(&resp, &mut self.prompt_draft, true);
                        if resp.changed() || ctx_changed {
                            if self.prompt_draft.trim() == self.config.default_prompt().trim() {
                                self.config.custom_prompt = None;
                            } else {
                                self.config.custom_prompt = Some(self.prompt_draft.clone());
                            }
                            self.save_config();
                        }
                    } else {
                        egui::Frame::new()
                            .fill(p.canvas_bg)
                            .stroke(Stroke::new(1.0_f32, p.card_border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                let box_w = (content_w - 28.0).max(150.0);
                                ui.set_width(box_w);
                                ui.set_max_width(box_w);
                                let prompt_text = self.config.effective_prompt();
                                for line in prompt_text.lines() {
                                    let trimmed = line.trim();
                                    let rich = if trimmed.starts_with("@@") {
                                        RichText::new(line)
                                            .monospace()
                                            .color(p.accent)
                                            .strong()
                                            .size(12.5)
                                    } else if trimmed == "PROTOCOL:"
                                        || trimmed == "STRICT RULES:"
                                        || trimmed == "EXTRA USER INSTRUCTIONS:"
                                    {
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
                                    } else if trimmed.starts_with('(')
                                        || trimmed.starts_with("1.")
                                        || trimmed.starts_with("2.")
                                        || trimmed.starts_with("3.")
                                        || trimmed.starts_with("4.")
                                        || trimmed.starts_with("5.")
                                        || trimmed.starts_with("6.")
                                        || trimmed.starts_with("7.")
                                        || trimmed.starts_with("8.")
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
                                    ui.add(egui::Label::new(rich).wrap());
                                }
                            });
                    }
                });
        });
    }
}