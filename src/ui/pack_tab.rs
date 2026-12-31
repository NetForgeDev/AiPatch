use crate::config::{AppConfig, PackPreset};
use crate::core::packer::{self, ProjectFileItem};
use crate::ui::app::{AiPatchApp, PackRow, PackTreeNode};
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::collections::HashSet;

const HIGH_TOKEN_WARNING: usize = 50_000;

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
        let is_scanning = self.scanning_files;
        let rules_btn = if self.show_pack_rules {
            theme::TabBtn::primary(&rules_btn_lbl)
        } else {
            theme::TabBtn::normal(&rules_btn_lbl)
        };
        let actions = [
            rules_btn,
            theme::TabBtn::normal("Refresh").enabled(!is_scanning),
        ];

        match theme::responsive_tab_header(
            ui,
            "Context Pack",
            420.0,
            p,
            |ui| {
                if is_scanning {
                    ui.spinner();
                    ui.label(
                        RichText::new("Scanning...")
                            .color(p.text_secondary)
                            .size(12.0),
                    );
                }
            },
            |_| {},
            &actions,
        ) {
            Some(0) => self.show_pack_rules = !self.show_pack_rules,
            Some(1) => self.spawn_scan_project_files(ctx.clone()),
            _ => {}
        }

        ui.add_space(5.0);

        // Unified compact top card: Filter + export toggles on Row 1, Presets on Row 2 (saves ~55-65px).
        self.render_pack_controls_card(ui, p);

        if self.show_pack_rules {
            ui.add_space(5.0);
            self.render_pack_rules_panel(ui, ctx, p);
        }

        ui.add_space(6.0);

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
        let total_files = self.project_files.len();
        let visible_count = visible_indices.len();
        let has_filter = !self.file_filter.trim().is_empty();

        let mut tree = PackTreeNode::new();
        for &idx in &visible_indices {
            tree.insert(&self.project_files[idx].rel_path, idx);
        }
        let mut pack_rows = Vec::new();
        tree.flatten(
            "",
            0,
            has_filter,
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
            " (raw; ~85% smaller outline)"
        } else if selected_count > 0 && self.config.pack_include_line_numbers {
            " (raw; +line #s)"
        } else {
            ""
        };

        let mut ignore_folder_req: Option<String> = None;
        let mut ignore_file_req: Option<String> = None;

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            // Footer bar
            ui.horizontal(|ui| {
                let tok_str = format_tokens_compact(selected_tokens);
                let tok_color = if selected_tokens > HIGH_TOKEN_WARNING
                    && !self.config.pack_outline_only
                {
                    p.warning
                } else {
                    p.text_primary
                };
                let footer_resp = ui.label(
                    RichText::new(format!(
                        "Selected: {selected_count} file(s)  |  Est: ~{tok_str} tokens{est_note}"
                    ))
                    .color(tok_color)
                    .strong(),
                );
                if selected_tokens > HIGH_TOKEN_WARNING && !self.config.pack_outline_only {
                    footer_resp.on_hover_text(
                        "Large context (>50k tokens). Consider enabling Outline or selecting fewer files.",
                    );
                }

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
                                format!(
                                    "Copied project structure (~{} tokens) for AI!",
                                    format_tokens_compact(tokens)
                                )
                            } else if self.config.pack_outline_only {
                                format!(
                                    "Copied outline for {selected_count} file(s) (~{} tokens) for AI!",
                                    format_tokens_compact(tokens)
                                )
                            } else if self.config.pack_include_tree {
                                format!(
                                    "Copied project tree + {selected_count} file(s) (~{} tokens) for AI!",
                                    format_tokens_compact(tokens)
                                )
                            } else {
                                format!(
                                    "Copied {selected_count} file(s) (~{} tokens) for AI!",
                                    format_tokens_compact(tokens)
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
                                        format!(
                                            "Saved '{fname}' (~{} tokens) for AI!",
                                            format_tokens_compact(tokens)
                                        ),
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

            // File tree card taking all remaining height with a slim fixed-height toolbar
            let card_h = ui.available_height().max(110.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.set_min_height((card_h - 14.0).max(96.0));

                        // Slim fixed 24px tree toolbar
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), 24.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.label(
                                    RichText::new("Files")
                                        .strong()
                                        .size(12.0)
                                        .color(p.text_secondary),
                                );
                                let count_txt = if has_filter {
                                    format!("{visible_count} / {total_files}")
                                } else {
                                    total_files.to_string()
                                };
                                ui.label(
                                    RichText::new(count_txt)
                                        .monospace()
                                        .size(11.0)
                                        .color(p.text_secondary),
                                );
                                ui.label(RichText::new("|").color(p.card_border));
                                let vis_lbl = if has_filter {
                                    "Select Visible"
                                } else {
                                    "Select All"
                                };
                                if theme::compact_button(ui, vis_lbl, visible_count > 0)
                                    .on_hover_text("Select all currently visible files")
                                    .clicked()
                                {
                                    for &idx in &visible_indices {
                                        self.project_files[idx].selected = true;
                                    }
                                }
                                if theme::compact_button(ui, "Clear", selected_count > 0)
                                    .on_hover_text("Clear all selected files")
                                    .clicked()
                                {
                                    for f in &mut self.project_files {
                                        f.selected = false;
                                    }
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let has_folders = pack_rows
                                            .iter()
                                            .any(|r| matches!(r, PackRow::Folder { .. }))
                                            || !self.collapsed_pack_folders.is_empty();
                                        if theme::compact_button(
                                            ui,
                                            "Collapse All",
                                            has_folders && !has_filter,
                                        )
                                        .on_hover_text("Collapse all folders")
                                        .clicked()
                                        {
                                            self.collapsed_pack_folders =
                                                collect_all_folder_paths(&self.project_files);
                                        }
                                        if theme::compact_button(
                                            ui,
                                            "Expand All",
                                            !self.collapsed_pack_folders.is_empty(),
                                        )
                                        .on_hover_text("Expand all folders")
                                        .clicked()
                                        {
                                            self.collapsed_pack_folders.clear();
                                        }
                                    },
                                );
                            },
                        );

                        ui.add_space(3.0);
                        ui.separator();
                        ui.add_space(3.0);

                        if self.scanning_files && self.project_files.is_empty() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new("Scanning project folder in background...")
                                        .color(p.text_secondary),
                                );
                            });
                        } else if pack_rows.is_empty() {
                            ui.add_space(16.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("No matching text files found in current folder.")
                                        .color(p.text_secondary),
                                );
                            });
                        } else {
                            let list_h = (card_h - 52.0).max(60.0);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let row_height = 22.0;
                            let guide_col = p.card_border.gamma_multiply(0.9);

                            egui::ScrollArea::vertical()
                                .id_salt("pack_tree_scroll")
                                .max_height(list_h)
                                .auto_shrink([false, false])
                                .show_rows(ui, row_height, pack_rows.len(), |ui, row_range| {
                                    for r_idx in row_range {
                                        ui.push_id(r_idx, |ui| {
                                            let bg_idx = ui.painter().add(egui::Shape::Noop);
                                            let row_depth = match &pack_rows[r_idx] {
                                                PackRow::Folder { depth, .. } => *depth,
                                                PackRow::File { depth, .. } => *depth,
                                            };

                                            let row_w = ui.available_width();
                                            let left_max = (row_w - 178.0).max(90.0);
                                            let row_resp = ui.allocate_ui_with_layout(
                                                Vec2::new(row_w, row_height),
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
                                                            .filter(|&&i| {
                                                                self.project_files[i].selected
                                                            })
                                                            .count();
                                                        let total_in_dir = file_indices.len();
                                                        let state = if sel_in_dir == 0 {
                                                            theme::CheckState::Unchecked
                                                        } else if sel_in_dir == total_in_dir {
                                                            theme::CheckState::Checked
                                                        } else {
                                                            theme::CheckState::Partial
                                                        };

                                                        ui.allocate_ui_with_layout(
                                                            Vec2::new(left_max, row_height),
                                                            egui::Layout::left_to_right(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.set_clip_rect(
                                                                    ui.max_rect()
                                                                        .intersect(ui.clip_rect()),
                                                                );
                                                                ui.add_space(
                                                                    4.0 + *depth as f32 * 18.0,
                                                                );
                                                                if theme::folder_arrow_button(
                                                                    ui, *expanded, p,
                                                                ) {
                                                                    if *expanded {
                                                                        self.collapsed_pack_folders
                                                                            .insert(
                                                                                full_path.clone(),
                                                                            );
                                                                    } else {
                                                                        self.collapsed_pack_folders
                                                                            .remove(full_path);
                                                                    }
                                                                }
                                                                if theme::fluent_tristate_checkbox(
                                                                    ui,
                                                                    state,
                                                                    RichText::new(format!(
                                                                        "{name}/"
                                                                    ))
                                                                    .monospace()
                                                                    .strong()
                                                                    .color(p.accent),
                                                                    p,
                                                                ) {
                                                                    let target = state
                                                                        != theme::CheckState::Checked;
                                                                    for &i in file_indices {
                                                                        self.project_files[i]
                                                                            .selected = target;
                                                                    }
                                                                }
                                                            },
                                                        );
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.add_space(10.0);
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
                                                                right_aligned_mono_col(
                                                                    ui,
                                                                    68.0,
                                                                    &format!(
                                                                        "~{}",
                                                                        format_tokens_compact(
                                                                            *total_tokens
                                                                        )
                                                                    ),
                                                                    p,
                                                                );
                                                                right_aligned_mono_col(
                                                                    ui,
                                                                    56.0,
                                                                    &format!(
                                                                        "{sel_in_dir}/{total_in_dir}"
                                                                    ),
                                                                    p,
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
                                                        ui.allocate_ui_with_layout(
                                                            Vec2::new(left_max, row_height),
                                                            egui::Layout::left_to_right(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.set_clip_rect(
                                                                    ui.max_rect()
                                                                        .intersect(ui.clip_rect()),
                                                                );
                                                                ui.add_space(
                                                                    *depth as f32 * 18.0 + 26.0,
                                                                );
                                                                theme::fluent_checkbox(
                                                                    ui,
                                                                    &mut f.selected,
                                                                    RichText::new(name).monospace(),
                                                                    p,
                                                                );
                                                            },
                                                        );
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.add_space(10.0);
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
                                                                right_aligned_mono_col(
                                                                    ui,
                                                                    68.0,
                                                                    &format_bytes_compact(
                                                                        f.size_bytes,
                                                                    ),
                                                                    p,
                                                                );
                                                                right_aligned_mono_col(
                                                                    ui,
                                                                    68.0,
                                                                    &format!(
                                                                        "~{}",
                                                                        format_tokens_compact(
                                                                            f.est_tokens
                                                                        )
                                                                    ),
                                                                    p,
                                                                );
                                                            },
                                                        );
                                                    }
                                                },
                                            );

                                            let row_rect = row_resp.response.rect;
                                            // Full-width zebra striping + hover highlight ties filenames cleanly to right-side metrics
                                            if ui.rect_contains_pointer(row_rect) {
                                                let hover_col = if self.config.dark_mode {
                                                    p.surface_hover.gamma_multiply(0.55)
                                                } else {
                                                    p.surface_hover.gamma_multiply(0.75)
                                                };
                                                ui.painter().set(
                                                    bg_idx,
                                                    egui::Shape::rect_filled(
                                                        row_rect,
                                                        CornerRadius::same(4),
                                                        hover_col,
                                                    ),
                                                );
                                            } else if !r_idx.is_multiple_of(2) {
                                                let zebra = if self.config.dark_mode {
                                                    egui::Color32::from_rgba_unmultiplied(
                                                        255, 255, 255, 9,
                                                    )
                                                } else {
                                                    egui::Color32::from_rgba_unmultiplied(
                                                        0, 0, 0, 8,
                                                    )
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
                                            // Subtle VS Code-style vertical indent guide lines for nested levels
                                            for lvl in 0..row_depth {
                                                let gx = row_rect.left() + 13.0 + lvl as f32 * 18.0;
                                                ui.painter().line_segment(
                                                    [
                                                        egui::pos2(gx, row_rect.top() - 1.0),
                                                        egui::pos2(gx, row_rect.bottom() + 1.0),
                                                    ],
                                                    Stroke::new(1.0_f32, guide_col),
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
                self.config
                    .pack_ignore_file_patterns
                    .push(file_name.clone());
                self.sync_ignore_texts();
                self.save_config();
                self.spawn_scan_project_files(ctx.clone());
                self.notify(format!("Excluded '{file_name}' in Pack Rules."), false);
            }
        }
    }

    fn render_pack_controls_card(&mut self, ui: &mut egui::Ui, p: &FluentPalette) {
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
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                let inner_w = ui.available_width();
                ui.set_min_width(inner_w);

                // Row 1: Filter input + compact export toggles on a single crisp line
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Filter:")
                            .color(p.text_secondary)
                            .size(12.5),
                    );
                    let clear_w = if self.file_filter.is_empty() {
                        0.0
                    } else {
                        30.0
                    };
                    let toggles_reserve = 224.0;
                    let input_w = (inner_w - 46.0 - toggles_reserve - clear_w).max(140.0);
                    let resp = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.file_filter)
                                .hint_text("main.rs, config.rs, *.ts, !test...")
                                .margin(Margin::symmetric(8, 5))
                                .desired_width(input_w),
                        )
                        .on_hover_text(
                            "Multi-File & Pattern Filter Syntax:\n• main.rs, config.rs, Cargo.toml  — list multiple files (comma / ; / | / pasted lines)\n• *.ts  — exact extension\n• .rs$ / ^src/  — ends with / starts with\n• !test  — exclude matching files\n• src/ *.rs  — match both (AND)",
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
                        if theme::fluent_checkbox(ui, &mut self.config.pack_outline_only, "Outline", p)
                            .on_hover_text(
                                "Outline Only: export only declarations & signatures with line numbers (~85-95% fewer tokens)",
                            )
                            .changed()
                        {
                            self.save_config();
                        }
                        if theme::fluent_checkbox(
                            ui,
                            &mut self.config.pack_include_line_numbers,
                            "Line #s",
                            p,
                        )
                        .on_hover_text("Include 1-based line numbers (enables @@LINE edits)")
                        .changed()
                        {
                            self.save_config();
                        }
                        if theme::fluent_checkbox(ui, &mut self.config.pack_include_tree, "Tree", p)
                            .on_hover_text("Include project directory tree header in packed output")
                            .changed()
                        {
                            self.save_config();
                        }
                    });
                });

                ui.add_space(5.0);

                // Row 2: Scrolling preset chips on the left, fixed Save Preset controls on the right
                ui.horizontal(|ui| {
                    let right_reserve = 236.0;
                    let left_w = (inner_w - right_reserve - 12.0).max(120.0);

                    ui.vertical(|ui| {
                        ui.set_width(left_w);
                        ui.set_max_width(left_w);
                        egui::ScrollArea::vertical()
                            .id_salt("pack_presets_scroll")
                            .max_height(52.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                    ui.label(
                                        RichText::new("Presets:")
                                            .strong()
                                            .color(p.accent)
                                            .size(11.5),
                                    );
                                    if self.config.pack_presets.is_empty() {
                                        ui.label(
                                            RichText::new(
                                                "Select files below and save a reusable preset.",
                                            )
                                            .size(11.0)
                                            .color(p.text_secondary),
                                        );
                                    } else {
                                        for (idx, preset) in
                                            self.config.pack_presets.iter().enumerate()
                                        {
                                            ui.push_id(("pack_preset", idx), |ui| {
                                                let lbl = format!(
                                                    "{} ({})",
                                                    preset.name,
                                                    preset.files.len()
                                                );
                                                let rm_tip =
                                                    format!("Delete preset '{}'", preset.name);
                                                match theme::action_chip(
                                                    ui,
                                                    &lbl,
                                                    "Select these files",
                                                    &rm_tip,
                                                    p,
                                                ) {
                                                    theme::ChipAction::Clicked => {
                                                        load_preset_idx = Some(idx);
                                                    }
                                                    theme::ChipAction::Removed => {
                                                        remove_preset_idx = Some(idx);
                                                    }
                                                    theme::ChipAction::None => {}
                                                }
                                            });
                                        }
                                    }
                                });
                            });
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can_save =
                            !cur_selected.is_empty() && !self.new_preset_name.trim().is_empty();
                        if ui
                            .add_enabled(
                                can_save,
                                egui::Button::new(RichText::new("+ Save").size(12.0)),
                            )
                            .on_hover_text("Save current selection as a reusable project preset")
                            .clicked()
                        {
                            save_preset_req = true;
                        }
                        let p_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.new_preset_name)
                                .hint_text("Preset name...")
                                .margin(Margin::symmetric(7, 4))
                                .desired_width(136.0),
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
                self.config.pack_presets.push(PackPreset {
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
            let wanted: HashSet<String> = preset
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
                    format!(
                        "Loaded preset '{}': selected {matched} file(s).",
                        preset.name
                    ),
                    false,
                );
            }
        }
    }

    fn render_pack_rules_panel(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        let mut rules_changed = false;
        egui::Frame::new()
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.card_border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                let inner_w = ui.available_width();
                ui.set_min_width(inner_w);

                // Balanced 2-column inline drawer (~half the height so the live file tree stays clearly visible).
                let gap = 12.0;
                let left_w = ((inner_w - gap * 2.0 - 1.0) * 0.57).max(180.0);
                let right_w = (inner_w - gap * 2.0 - 1.0 - left_w).max(150.0);
                let folder_cnt = self.config.pack_ignore_folders.len();
                let file_cnt = self.config.pack_ignore_file_patterns.len();

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    // Left column: Ignored Folders
                    ui.vertical(|ui| {
                        ui.set_width(left_w);
                        ui.set_max_width(left_w);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Folders ({folder_cnt})"))
                                    .strong()
                                    .color(p.accent)
                                    .size(11.5),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    let add_clicked =
                                        theme::icon_add_button(ui, "Add ignored folder", p);
                                    let fld_w = (left_w - 132.0).clamp(84.0, 145.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.new_ignore_folder)
                                            .hint_text("folder...")
                                            .margin(Margin::symmetric(6, 3))
                                            .desired_width(fld_w),
                                    );
                                    theme::attach_text_context_menu(
                                        &resp,
                                        &mut self.new_ignore_folder,
                                        true,
                                    );
                                    let enter = resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    if (add_clicked || enter)
                                        && !self.new_ignore_folder.trim().is_empty()
                                    {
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
                                },
                            );
                        });
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("pack_rules_folders_scroll")
                            .max_height(50.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                                    let mut remove_idx = None;
                                    for (idx, folder) in
                                        self.config.pack_ignore_folders.iter().enumerate()
                                    {
                                        let lbl = format!("{folder}/");
                                        if theme::removable_chip(
                                            ui,
                                            &lbl,
                                            &format!("Remove '{lbl}'"),
                                            p,
                                        ) {
                                            remove_idx = Some(idx);
                                        }
                                    }
                                    if let Some(idx) = remove_idx {
                                        self.config.pack_ignore_folders.remove(idx);
                                        rules_changed = true;
                                    }
                                });
                            });
                    });

                    // Subtle vertical divider between columns
                    ui.add_space(gap);
                    let (div_rect, _) =
                        ui.allocate_exact_size(Vec2::new(1.0, 74.0), egui::Sense::hover());
                    ui.painter().line_segment(
                        [div_rect.center_top(), div_rect.center_bottom()],
                        Stroke::new(1.0_f32, p.card_border),
                    );
                    ui.add_space(gap);

                    // Right column: Ignored File Patterns
                    ui.vertical(|ui| {
                        ui.set_width(right_w);
                        ui.set_max_width(right_w);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("File Patterns ({file_cnt})"))
                                    .strong()
                                    .color(p.accent)
                                    .size(11.5),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    let add_clicked =
                                        theme::icon_add_button(ui, "Add file pattern", p);
                                    let pat_w = (right_w - 148.0).clamp(80.0, 140.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(
                                            &mut self.new_ignore_file_pattern,
                                        )
                                        .hint_text("*.ext...")
                                        .margin(Margin::symmetric(6, 3))
                                        .desired_width(pat_w),
                                    );
                                    theme::attach_text_context_menu(
                                        &resp,
                                        &mut self.new_ignore_file_pattern,
                                        true,
                                    );
                                    let enter = resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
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
                                },
                            );
                        });
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("pack_rules_files_scroll")
                            .max_height(50.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                                    let mut remove_idx = None;
                                    for (idx, pat) in
                                        self.config.pack_ignore_file_patterns.iter().enumerate()
                                    {
                                        if theme::removable_chip(
                                            ui,
                                            pat,
                                            &format!("Remove '{pat}'"),
                                            p,
                                        ) {
                                            remove_idx = Some(idx);
                                        }
                                    }
                                    if let Some(idx) = remove_idx {
                                        self.config.pack_ignore_file_patterns.remove(idx);
                                        rules_changed = true;
                                    }
                                });
                            });
                    });
                });

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(3.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Max Size:")
                            .size(11.5)
                            .color(p.text_secondary)
                            .strong(),
                    );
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
                        if theme::compact_button(ui, "Reset Rules", true).clicked() {
                            let def = AppConfig::default();
                            self.config.pack_ignore_folders = def.pack_ignore_folders;
                            self.config.pack_ignore_file_patterns = def.pack_ignore_file_patterns;
                            self.config.pack_max_file_size_kb = def.pack_max_file_size_kb;
                            rules_changed = true;
                        }
                        let scope_txt = if self.config.per_project_settings {
                            "Per-project"
                        } else {
                            "Global"
                        };
                        theme::badge(ui, scope_txt, p.text_secondary, p.control_bg);
                    });
                });
            });

        if rules_changed {
            self.sync_ignore_texts();
            self.save_config();
            self.spawn_scan_project_files(ctx.clone());
        }
    }
}

fn right_aligned_mono_col(ui: &mut egui::Ui, width: f32, text: &str, p: &FluentPalette) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 18.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.label(
                RichText::new(text)
                    .monospace()
                    .size(11.0)
                    .color(p.text_secondary),
            );
        },
    );
}

fn collect_all_folder_paths(files: &[ProjectFileItem]) -> HashSet<String> {
    let mut dirs = HashSet::new();
    for f in files {
        let mut built = String::new();
        let mut parts = f.rel_path.split('/').peekable();
        while let Some(seg) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            if !built.is_empty() {
                built.push('/');
            }
            built.push_str(seg);
            dirs.insert(built.clone());
        }
    }
    dirs
}

fn format_tokens_compact(tokens: usize) -> String {
    if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn format_bytes_compact(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1_024 {
        format!("{:.1} KB", bytes as f64 / 1_024.0)
    } else {
        format!("{bytes} B")
    }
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
