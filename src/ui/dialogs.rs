use crate::config::AppConfig;
use crate::core::git::{self, CloneRequest};
use crate::ui::app::AiPatchApp;
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::path::PathBuf;

impl AiPatchApp {
    pub(super) fn render_recent_projects_popover(&mut self, ctx: &egui::Context, p: &FluentPalette) {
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

    pub(super) fn render_clone_dialog(&mut self, ctx: &egui::Context, p: &FluentPalette) {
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
    pub(super) fn render_interactive_modals(&mut self, ctx: &egui::Context, p: &FluentPalette) {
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
                            if ui.add(theme::danger_button("Cancel Download", p)).clicked() {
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
