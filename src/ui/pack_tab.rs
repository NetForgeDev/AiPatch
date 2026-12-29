use crate::config::AppConfig;
use crate::core::packer;
use crate::ui::app::{AiPatchApp, PackRow, PackTreeNode};
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

impl AiPatchApp {
    pub(super) fn render_pack_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        if !self.files_loaded && !self.scanning_files {
            self.spawn_scan_project_files(ctx.clone());
        }

        let total_rules =
            self.config.pack_ignore_folders.len() + self.config.pack_ignore_file_patterns.len();
        let rules_btn_lbl = format!("Pack Rules ({total_rules})");
        let rules_active = self.show_pack_rules;
        let make_rules_btn = || {
            egui::Button::new(
                RichText::new(&rules_btn_lbl)
                    .color(if rules_active { p.accent } else { p.text_primary })
                    .strong(),
            )
            .fill(if rules_active { p.accent_soft } else { p.control_bg })
            .stroke(Stroke::new(
                1.0_f32,
                if rules_active { p.accent } else { p.control_border },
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
            if avail_w >= 830.0 {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Filter:").color(p.text_secondary).size(13.0));
                    let clear_w = if self.file_filter.is_empty() { 0.0 } else { 32.0 };
                    let w = (avail_w - 575.0 - clear_w).clamp(140.0, 340.0);
                    let resp = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.file_filter)
                                .hint_text("Multi-file or pattern: main.rs, config.rs, *.ts, !test...")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(w),
                        )
                        .on_hover_text(
                            "Multi-File & Pattern Filter Syntax:\n• main.rs, config.rs, Cargo.toml  — list multiple files (comma / ; / | / pasted lines)\n• *.ts  — exact extension (excludes .d.ts / .test.ts)\n• .rs$ / ^src/  — ends with / starts with\n• !test  — exclude matching files\n• src/ *.rs  — match both (AND)",
                        );
                    let ctx_changed =
                        theme::attach_text_context_menu(&resp, &mut self.file_filter, true);
                    if resp.changed() || ctx_changed {
                        normalize_pasted_filter_list(&mut self.file_filter);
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
                            &mut self.config.pack_outline_only,
                            "Outline Only",
                            p,
                        )
                        .on_hover_text(
                            "Export only declarations & signatures with line numbers (~85-95% fewer tokens)",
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
                                .hint_text("Multi-file or pattern: main.rs, config.rs, *.ts, !test...")
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(w),
                        )
                        .on_hover_text(
                            "Multi-File & Pattern Filter Syntax:\n• main.rs, config.rs, Cargo.toml  — list multiple files (comma / ; / | / pasted lines)\n• *.ts  — exact extension (excludes .d.ts / .test.ts)\n• .rs$ / ^src/  — ends with / starts with\n• !test  — exclude matching files\n• src/ *.rs  — match both (AND)",
                        );
                    let ctx_changed =
                        theme::attach_text_context_menu(&resp, &mut self.file_filter, true);
                    if resp.changed() || ctx_changed {
                        normalize_pasted_filter_list(&mut self.file_filter);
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
                    if theme::fluent_checkbox(
                        ui,
                        &mut self.config.pack_outline_only,
                        "Outline Only",
                        p,
                    )
                    .on_hover_text(
                        "Export only declarations & signatures with line numbers (~85-95% fewer tokens)",
                    )
                    .changed()
                    {
                        self.save_config();
                    }
                });
            }
        });

        ui.add_space(6.0);
        {
            let cur_selected: Vec<String> = self
                .project_files
                .iter()
                .filter(|f| f.selected)
                .map(|f| f.rel_path.clone())
                .collect();
            let mut load_preset_idx: Option<usize> = None;
            let mut remove_preset_idx: Option<usize> = None;
            let mut save_preset_req = false;

            egui::Frame::new()
                .fill(p.card_bg)
                .stroke(Stroke::new(1.0_f32, p.card_border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Presets:")
                                .strong()
                                .color(p.accent)
                                .size(12.0),
                        );
                        if self.config.pack_presets.is_empty() {
                            ui.label(
                                RichText::new("Select files below and save a reusable preset.")
                                    .size(11.5)
                                    .color(p.text_secondary),
                            );
                        } else {
                            for (idx, preset) in self.config.pack_presets.iter().enumerate() {
                                ui.push_id(("pack_preset", idx), |ui| {
                                    let lbl = format!("{} ({})", preset.name, preset.files.len());
                                    let rm_tip = format!("Delete preset '{}'", preset.name);
                                    match theme::action_chip(
                                        ui,
                                        &lbl,
                                        "Select these files",
                                        &rm_tip,
                                        p,
                                    ) {
                                        theme::ChipAction::Clicked => load_preset_idx = Some(idx),
                                        theme::ChipAction::Removed => remove_preset_idx = Some(idx),
                                        theme::ChipAction::None => {}
                                    }
                                });
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let can_save =
                                !cur_selected.is_empty() && !self.new_preset_name.trim().is_empty();
                            if ui
                                .add_enabled(can_save, egui::Button::new("+ Save Preset"))
                                .clicked()
                            {
                                save_preset_req = true;
                            }
                            let p_resp = ui.add(
                                egui::TextEdit::singleline(&mut self.new_preset_name)
                                    .hint_text("Preset name...")
                                    .margin(Margin::symmetric(6, 3))
                                    .desired_width(135.0),
                            );
                            theme::attach_text_context_menu(
                                &p_resp,
                                &mut self.new_preset_name,
                                true,
                            );
                            if can_save
                                && p_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                save_preset_req = true;
                            }
                        });
                    });
                });

            if save_preset_req {
                let name = self.new_preset_name.trim().to_string();
                if let Some(existing) = self
                    .config
                    .pack_presets
                    .iter_mut()
                    .find(|x| x.name.eq_ignore_ascii_case(&name))
                {
                    existing.name = name.clone();
                    existing.files = cur_selected;
                } else {
                    self.config.pack_presets.push(crate::config::PackPreset {
                        name: name.clone(),
                        files: cur_selected,
                    });
                }
                self.new_preset_name.clear();
                self.save_config();
                self.notify(format!("Saved Context Pack preset '{name}'."), false);
            } else if let Some(idx) = remove_preset_idx {
                let removed = self.config.pack_presets.remove(idx);
                self.save_config();
                self.notify(format!("Deleted preset '{}'.", removed.name), false);
            } else if let Some(idx) = load_preset_idx {
                let preset = self.config.pack_presets[idx].clone();
                let wanted: std::collections::HashSet<String> = preset
                    .files
                    .iter()
                    .map(|s| s.replace('\\', "/").to_lowercase())
                    .collect();
                let mut matched = 0usize;
                for f in &mut self.project_files {
                    let hit = wanted.contains(&f.rel_path.replace('\\', "/").to_lowercase());
                    f.selected = hit;
                    if hit {
                        matched += 1;
                    }
                }
                let missing = preset.files.len().saturating_sub(matched);
                if missing > 0 {
                    self.notify(
                        format!(
                            "Loaded preset '{}': selected {matched} file(s) ({missing} missing).",
                            preset.name
                        ),
                        false,
                    );
                } else {
                    self.notify(
                        format!("Loaded preset '{}': selected {matched} file(s).", preset.name),
                        false,
                    );
                }
            }
        }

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

                    // Row 1: Ignored Folders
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
                            theme::attach_text_context_menu(&resp, &mut self.new_ignore_folder, true);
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

                    // Row 2: Ignored File Patterns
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
                            theme::attach_text_context_menu(
                                &resp,
                                &mut self.new_ignore_file_pattern,
                                true,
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
        } else if self.config.pack_outline_only {
            "Copy Outline for AI"
        } else {
            "Copy for AI"
        };
        let save_lbl = if selected_count == 0 && self.config.pack_include_tree {
            "Save Tree .txt..."
        } else {
            "Save as .txt..."
        };
        let est_note = if selected_count > 0 && self.config.pack_outline_only {
            " (raw; ~85% smaller outline on export)"
        } else if selected_count > 0 && self.config.pack_include_line_numbers {
            " (raw; +line #s on export)"
        } else {
            ""
        };

        let mut ignore_folder_req: Option<String> = None;
        let mut ignore_file_req: Option<String> = None;

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.add_space(2.0);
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
                            self.config.pack_outline_only,
                            &self.config,
                        );
                        if self.set_clipboard_text(&packed) {
                            let summary = if selected_count == 0 {
                                format!("Copied project structure (~{tokens} tokens) for AI!")
                            } else if self.config.pack_outline_only {
                                format!(
                                    "Copied outline for {selected_count} file(s) (~{tokens} tokens) for AI!"
                                )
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
                                self.config.pack_outline_only,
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
                self.notify(
                    format!("Excluded folder '{folder_name}/' in Pack Rules."),
                    false,
                );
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
}

/// Atomic Fluent removable tag pill used in Context Pack -> Pack Rules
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

fn normalize_pasted_filter_list(filter: &mut String) {
    if filter.contains('\n') || filter.contains('\r') {
        let joined: Vec<&str> = filter
            .split(['\n', '\r'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        *filter = joined.join(", ");
    }
}