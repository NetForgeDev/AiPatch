use crate::core::applier;
use crate::core::backup::{self, BackupRecord};
use crate::ui::app::{AiPatchApp, ConfirmAction, HistoryDetailTab};
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::collections::HashSet;

impl AiPatchApp {
    pub(super) fn render_history_tab(
        &mut self,
        ui: &mut egui::Ui,
        _ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        let valid_ids: HashSet<String> = self
            .history_records
            .iter()
            .map(|r| r.manifest.id.clone())
            .collect();
        self.selected_history_ids.retain(|id| valid_ids.contains(id));

        let clear_btn_lbl = if self.config.history_current_project_only {
            "Clear Project History"
        } else {
            "Clear All History"
        };
        let busy = self.running_history_op || self.applying_patch;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Backup History & Undo").size(20.0).strong());
            if self.running_history_op {
                ui.spinner();
                ui.label(
                    RichText::new("Working in background...")
                        .color(p.accent)
                        .size(12.0),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy, egui::Button::new("Refresh")).clicked() {
                    self.history_records = self.load_visible_history();
                }
                if !self.history_records.is_empty()
                    && ui
                        .add_enabled(!busy, egui::Button::new(clear_btn_lbl))
                        .clicked()
                {
                    self.confirm_action = Some(ConfirmAction::ClearAllHistory);
                }
                if theme::fluent_checkbox(
                    ui,
                    &mut self.config.history_current_project_only,
                    "Current Project Only",
                    p,
                )
                .changed()
                {
                    self.save_config();
                    self.selected_history_ids.clear();
                    self.expanded_snapshot_id = None;
                    self.history_records = self.load_visible_history();
                }
            });
        });
        ui.add_space(10.0);

        if self.history_records.is_empty() {
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let empty_msg = if self.config.history_current_project_only {
                    "No backups recorded for this project yet. Uncheck 'Current Project Only' to view snapshots from other projects."
                } else {
                    "No backups recorded yet. Snapshots are created automatically before each Apply."
                };
                ui.label(RichText::new(empty_msg).color(p.text_secondary));
            });
            return;
        }

        let q = self.history_filter.to_lowercase();
        let filtered_records: Vec<BackupRecord> = self
            .history_records
            .iter()
            .filter(|rec| {
                if q.is_empty() {
                    return true;
                }
                rec.manifest.summary.to_lowercase().contains(&q)
                    || rec.manifest.status.to_lowercase().contains(&q)
                    || rec.manifest.formatted_time.to_lowercase().contains(&q)
                    || rec.manifest.project_root.to_lowercase().contains(&q)
                    || rec.manifest.operations.iter().any(|op| {
                        op.target.to_lowercase().contains(&q)
                            || op.badge.to_lowercase().contains(&q)
                    })
            })
            .cloned()
            .collect();

        // Responsive search bar & smart bulk action bar (separates APPLIED vs RESTORED cleanly)
        let selected_all: Vec<BackupRecord> = self
            .history_records
            .iter()
            .filter(|r| self.selected_history_ids.contains(&r.manifest.id))
            .cloned()
            .collect();
        let selected_applied: Vec<BackupRecord> = selected_all
            .iter()
            .filter(|r| r.manifest.status != "RESTORED")
            .cloned()
            .collect();
        let selected_restored: Vec<BackupRecord> = selected_all
            .iter()
            .filter(|r| r.manifest.status == "RESTORED")
            .cloned()
            .collect();

        theme::fluent_card(p).show(ui, |ui| {
            let avail_w = ui.available_width();
            let sel_count = selected_all.len();
            let mut needed_btn_w = if sel_count > 0 { 360.0 } else { 140.0 };
            if !selected_applied.is_empty() {
                needed_btn_w += 165.0;
            }
            if !selected_restored.is_empty() {
                needed_btn_w += 165.0;
            }

            if avail_w >= needed_btn_w + 220.0 {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Search:").color(p.text_secondary).size(13.0));
                    let input_w = (avail_w - needed_btn_w - 75.0).clamp(150.0, 290.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.history_filter)
                            .hint_text("Filter by file, status, time, or path...")
                            .margin(Margin::symmetric(10, 6))
                            .desired_width(input_w),
                    );
                    theme::attach_text_context_menu(&resp, &mut self.history_filter, true);
                    if !self.history_filter.is_empty() && theme::icon_clear_button(ui, p) {
                        self.history_filter.clear();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if sel_count > 0 {
                            let del_btn = egui::Button::new(
                                RichText::new(format!("Delete Selected ({sel_count})"))
                                    .color(p.danger)
                                    .strong(),
                            )
                            .fill(p.danger_bg)
                            .stroke(Stroke::new(1.0_f32, p.danger))
                            .corner_radius(CornerRadius::same(6));

                            if ui.add(del_btn).clicked() {
                                self.confirm_action = Some(ConfirmAction::DeleteSelectedSnapshots(
                                    selected_all.clone(),
                                ));
                            }

                            if !selected_restored.is_empty()
                                && ui
                                    .add(theme::primary_button(
                                        &format!("Re-apply Selected ({})", selected_restored.len()),
                                        p,
                                    ))
                                    .clicked()
                            {
                                self.confirm_action = Some(ConfirmAction::ReapplySelectedSnapshots(
                                    selected_restored.clone(),
                                ));
                            }

                            if !selected_applied.is_empty()
                                && ui
                                    .add(theme::primary_button(
                                        &format!("Restore Selected ({})", selected_applied.len()),
                                        p,
                                    ))
                                    .clicked()
                            {
                                self.confirm_action = Some(ConfirmAction::RestoreSelectedSnapshots(
                                    selected_applied.clone(),
                                ));
                            }

                            if ui.button("Clear Selection").clicked() {
                                self.selected_history_ids.clear();
                            }
                        }

                        if ui.button("Select Visible").clicked() {
                            for r in &filtered_records {
                                self.selected_history_ids.insert(r.manifest.id.clone());
                            }
                        }
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Search:").color(p.text_secondary).size(13.0));
                    let clear_reserve = if self.history_filter.is_empty() {
                        0.0
                    } else {
                        32.0
                    };
                    let input_w = (ui.available_width() - clear_reserve - 6.0).max(120.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.history_filter)
                            .hint_text("Filter by file, status, time, or path...")
                            .margin(Margin::symmetric(10, 6))
                            .desired_width(input_w),
                    );
                    theme::attach_text_context_menu(&resp, &mut self.history_filter, true);
                    if !self.history_filter.is_empty() && theme::icon_clear_button(ui, p) {
                        self.history_filter.clear();
                    }
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Select Visible").clicked() {
                        for r in &filtered_records {
                            self.selected_history_ids.insert(r.manifest.id.clone());
                        }
                    }
                    if sel_count > 0 {
                        if ui.button("Clear Selection").clicked() {
                            self.selected_history_ids.clear();
                        }
                        if !selected_applied.is_empty()
                            && ui
                                .add(theme::primary_button(
                                    &format!("Restore Selected ({})", selected_applied.len()),
                                    p,
                                ))
                                .clicked()
                        {
                            self.confirm_action = Some(ConfirmAction::RestoreSelectedSnapshots(
                                selected_applied.clone(),
                            ));
                        }
                        if !selected_restored.is_empty()
                            && ui
                                .add(theme::primary_button(
                                    &format!("Re-apply Selected ({})", selected_restored.len()),
                                    p,
                                ))
                                .clicked()
                        {
                            self.confirm_action = Some(ConfirmAction::ReapplySelectedSnapshots(
                                selected_restored.clone(),
                            ));
                        }
                        let del_btn = egui::Button::new(
                            RichText::new(format!("Delete Selected ({sel_count})"))
                                .color(p.danger)
                                .strong(),
                        )
                        .fill(p.danger_bg)
                        .stroke(Stroke::new(1.0_f32, p.danger))
                        .corner_radius(CornerRadius::same(6));
                        if ui.add(del_btn).clicked() {
                            self.confirm_action = Some(ConfirmAction::DeleteSelectedSnapshots(
                                selected_all.clone(),
                            ));
                        }
                    }
                });
            }
        });
        ui.add_space(8.0);

        let mut copy_patch_text: Option<String> = None;
        let mut reload_patch_text: Option<String> = None;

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
                    if filtered_records.is_empty() {
                        theme::fluent_card(p).show(ui, |ui| {
                            ui.label(
                                RichText::new("No backup snapshots match your search filter.")
                                    .color(p.text_secondary),
                            );
                        });
                    }

                    for rec in &filtered_records {
                        let is_expanded =
                            self.expanded_snapshot_id.as_deref() == Some(rec.manifest.id.as_str());
                        let mut is_selected =
                            self.selected_history_ids.contains(&rec.manifest.id);

                        ui.push_id(&rec.manifest.id, |ui| {
                            theme::fluent_card(p).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());

                                let card_w = ui.available_width();
                                let inspect_lbl =
                                    if is_expanded { "Hide Details" } else { "Inspect" };
                                let (st_fg, st_bg) = match rec.manifest.status.as_str() {
                                    "RESTORED" => (p.warning, p.warning_bg),
                                    "PARTIAL" | "ERROR" => (p.danger, p.danger_bg),
                                    _ => (p.success, p.success_bg),
                                };

                                if card_w >= 680.0 {
                                    ui.horizontal(|ui| {
                                        if theme::fluent_checkbox(ui, &mut is_selected, "", p)
                                            .changed()
                                        {
                                            if is_selected {
                                                self.selected_history_ids
                                                    .insert(rec.manifest.id.clone());
                                            } else {
                                                self.selected_history_ids.remove(&rec.manifest.id);
                                            }
                                        }
                                        theme::badge(ui, &rec.manifest.status, st_fg, st_bg);
                                        ui.label(
                                            RichText::new(&rec.manifest.formatted_time)
                                                .color(p.accent)
                                                .monospace()
                                                .size(11.5),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "| {} item(s)",
                                                rec.manifest.entries.len()
                                            ))
                                            .size(11.5)
                                            .color(p.text_secondary),
                                        );

                                        let can_restore = !rec.manifest.entries.is_empty();
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .add_enabled(!busy, egui::Button::new("Delete"))
                                                    .clicked()
                                                {
                                                    self.confirm_action = Some(
                                                        ConfirmAction::DeleteSingleSnapshot(
                                                            rec.clone(),
                                                        ),
                                                    );
                                                }
                                                if rec.manifest.status == "RESTORED" {
                                                    if ui
                                                        .add_enabled(
                                                            !busy,
                                                            theme::primary_button("Re-apply", p),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.confirm_action = Some(
                                                            ConfirmAction::ReapplySingleSnapshot(
                                                                rec.clone(),
                                                            ),
                                                        );
                                                    }
                                                } else if ui
                                                    .add_enabled(
                                                        !busy && can_restore,
                                                        theme::primary_button(
                                                            "Restore Snapshot",
                                                            p,
                                                        ),
                                                    )
                                                    .on_disabled_hover_text(
                                                        "Shell-only snapshot has no file entries to restore",
                                                    )
                                                    .clicked()
                                                {
                                                    self.confirm_action = Some(
                                                        ConfirmAction::RestoreSingleSnapshot(
                                                            rec.clone(),
                                                        ),
                                                    );
                                                }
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
                                } else {
                                    ui.horizontal(|ui| {
                                        if theme::fluent_checkbox(ui, &mut is_selected, "", p)
                                            .changed()
                                        {
                                            if is_selected {
                                                self.selected_history_ids
                                                    .insert(rec.manifest.id.clone());
                                            } else {
                                                self.selected_history_ids.remove(&rec.manifest.id);
                                            }
                                        }
                                        theme::badge(ui, &rec.manifest.status, st_fg, st_bg);
                                        ui.label(
                                            RichText::new(&rec.manifest.formatted_time)
                                                .color(p.accent)
                                                .monospace()
                                                .size(11.5),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "| {} item(s)",
                                                rec.manifest.entries.len()
                                            ))
                                            .size(11.5)
                                            .color(p.text_secondary),
                                        );
                                    });
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.button(inspect_lbl).clicked() {
                                            if is_expanded {
                                                self.expanded_snapshot_id = None;
                                            } else {
                                                self.expanded_snapshot_id =
                                                    Some(rec.manifest.id.clone());
                                                self.selected_history_op_idx = 0;
                                            }
                                        }
                                        if rec.manifest.status == "RESTORED" {
                                            if ui
                                                .add(theme::primary_button("Re-apply", p))
                                                .clicked()
                                            {
                                                self.confirm_action = Some(
                                                    ConfirmAction::ReapplySingleSnapshot(
                                                        rec.clone(),
                                                    ),
                                                );
                                            }
                                        } else if ui
                                            .add(theme::primary_button("Restore Snapshot", p))
                                            .clicked()
                                        {
                                            self.confirm_action = Some(
                                                ConfirmAction::RestoreSingleSnapshot(rec.clone()),
                                            );
                                        }
                                        if ui.button("Delete").clicked() {
                                            self.confirm_action = Some(
                                                ConfirmAction::DeleteSingleSnapshot(rec.clone()),
                                            );
                                        }
                                    });
                                }

                                ui.add_space(6.0);

                                ui.horizontal_wrapped(|ui| {
                                    if !rec.manifest.operations.is_empty() {
                                        for op in rec.manifest.operations.iter().take(6) {
                                            let (fg, bg) = match op.badge.as_str() {
                                                "NEW" => (p.success, p.success_bg),
                                                "EDIT" | "GET" | "ZIP" | "UNZIP" => (p.info, p.info_bg),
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
                                        if rec.manifest.operations.len() > 6 {
                                            ui.label(
                                                RichText::new(format!(
                                                    "+{} more",
                                                    rec.manifest.operations.len() - 6
                                                ))
                                                .color(p.text_secondary)
                                                .size(11.5),
                                            );
                                        }
                                    } else {
                                        let mut parts = rec.manifest.summary.splitn(2, ' ');
                                        let first = parts.next().unwrap_or("");
                                        let rest = parts.next().unwrap_or("");
                                        if matches!(
                                            first,
                                            "NEW" | "EDIT" | "DEL" | "MOV" | "CPY" | "GET" | "RUN" | "ZIP" | "UNZIP"
                                        ) {
                                            let (fg, bg) = match first {
                                                "NEW" => (p.success, p.success_bg),
                                                "EDIT" | "GET" | "ZIP" | "UNZIP" => (p.info, p.info_bg),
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
                                });

                                ui.add_space(3.0);
                                ui.label(
                                    RichText::new(format!("Root: {}", rec.manifest.project_root))
                                        .size(11.0)
                                        .color(p.text_secondary),
                                );

                                if is_expanded {
                                    ui.add_space(8.0);
                                    ui.separator();
                                    ui.add_space(6.0);

                                    ui.horizontal(|ui| {
                                        let ba_active =
                                            self.history_detail_tab == HistoryDetailTab::BeforeAfter;
                                        let raw_active =
                                            self.history_detail_tab == HistoryDetailTab::RawPatch;

                                        if ui
                                            .add(pill_tab_btn("Before / After", ba_active))
                                            .clicked()
                                        {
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
                                                ui.set_min_width(ui.available_width());
                                                for err in &rec.manifest.errors {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!("Error: {err}"))
                                                                .color(p.danger)
                                                                .size(12.0),
                                                        )
                                                        .wrap(),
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
                                                if rec.manifest.operations.len() > 1 {
                                                    ui.horizontal_wrapped(|ui| {
                                                        for (idx, op) in rec
                                                            .manifest
                                                            .operations
                                                            .iter()
                                                            .enumerate()
                                                        {
                                                            let active =
                                                                self.selected_history_op_idx == idx;
                                                            let lbl = format!(
                                                                "[{}] {}",
                                                                op.badge, op.target
                                                            );
                                                            if ui
                                                                .add(pill_tab_btn(&lbl, active))
                                                                .clicked()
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
                                                        "EDIT" | "GET" | "ZIP" | "UNZIP" => (p.info, p.info_bg),
                                                        "DEL" => (p.danger, p.danger_bg),
                                                        _ => (p.warning, p.warning_bg),
                                                    };
                                                    theme::badge(ui, &op.badge, fg, bg);
                                                    ui.label(
                                                        RichText::new(&op.target)
                                                            .monospace()
                                                            .strong(),
                                                    );
                                                    if op.added_lines > 0 {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "+{}",
                                                                op.added_lines
                                                            ))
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
                                                                    RichText::new(
                                                                        "(File did not exist)",
                                                                    )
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
                                                            .id_salt(format!(
                                                                "raw_{}",
                                                                rec.manifest.id
                                                            ))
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
                        });
                        ui.add_space(8.0);
                    }
                });
        });

        if let Some(txt) = copy_patch_text {
            if self.set_clipboard_text(&txt) {
                self.notify("Original AI patch copied to clipboard!", false);
            }
        }

        if let Some(txt) = reload_patch_text {
            self.raw_input = txt;
            self.refresh_preview();
            self.active_tab = super::app::ActiveTab::Patch;
            self.notify("Loaded patch into Patch Applier.", false);
        }
    }

    pub(super) fn render_confirm_modal(&mut self, ctx: &egui::Context, p: &FluentPalette) {
        if let Some((err_details, raw_patch)) = self.reapply_error_dialog.clone() {
            let mut close_err = false;
            let mut load_in_applier = false;
            egui::Window::new("Re-apply Conflict / Error")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size([520.0, 260.0])
                .frame(
                    egui::Frame::new()
                        .fill(p.card_bg)
                        .stroke(Stroke::new(1.5_f32, p.danger))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("Re-apply was safely aborted (no files were corrupted):")
                            .color(p.danger)
                            .strong()
                            .size(13.5),
                    );
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(p.canvas_bg)
                        .stroke(Stroke::new(1.0_f32, p.card_border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            egui::ScrollArea::both()
                                .id_salt("reapply_err_scroll")
                                .max_height(150.0)
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&err_details)
                                            .monospace()
                                            .size(12.0)
                                            .color(p.text_primary),
                                    );
                                });
                        });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Close").clicked() {
                                close_err = true;
                            }
                            if !raw_patch.trim().is_empty()
                                && ui
                                    .add(theme::primary_button("Load in Patch Applier", p))
                                    .clicked()
                            {
                                load_in_applier = true;
                                close_err = true;
                            }
                        });
                    });
                });

            if load_in_applier {
                self.raw_input = raw_patch;
                self.refresh_preview();
                self.active_tab = super::app::ActiveTab::Patch;
            }
            if close_err {
                self.reapply_error_dialog = None;
            }
            return;
        }

        let Some(action) = self.confirm_action.clone() else {
            return;
        };

        let mut close_modal = false;
        let mut confirmed = false;

        let is_positive = matches!(
            action,
            ConfirmAction::RestoreSingleSnapshot(_)
                | ConfirmAction::RestoreSelectedSnapshots(_)
                | ConfirmAction::ReapplySingleSnapshot(_)
                | ConfirmAction::ReapplySelectedSnapshots(_)
        );
        let title = match &action {
            ConfirmAction::RestoreSingleSnapshot(_) => "Confirm Restore",
            ConfirmAction::RestoreSelectedSnapshots(_) => "Confirm Batch Restore",
            ConfirmAction::ReapplySingleSnapshot(_) => "Confirm Re-apply",
            ConfirmAction::ReapplySelectedSnapshots(_) => "Confirm Batch Re-apply",
            ConfirmAction::ResetConfigAndBackups => "Confirm Reset Config & Backups",
            _ => "Confirm Deletion",
        };
        let border_col = if is_positive { p.accent } else { p.danger };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size([440.0, 165.0])
            .frame(
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.5_f32, border_col))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                let msg = match &action {
                    ConfirmAction::DeleteSingleSnapshot(rec) => format!(
                        "Are you sure you want to permanently delete snapshot '{}' ({})?",
                        rec.manifest.summary, rec.manifest.formatted_time
                    ),
                    ConfirmAction::DeleteSelectedSnapshots(list) => format!(
                        "Are you sure you want to permanently delete {} selected backup snapshot(s)?",
                        list.len()
                    ),
                    ConfirmAction::RestoreSingleSnapshot(rec) => {
                        let shell_note = if rec.manifest.has_shell_commands {
                            "\n\nNote: Side effects of @@RUN shell commands cannot be automatically undone; only tracked file changes will be reverted."
                        } else {
                            ""
                        };
                        format!(
                            "Restore snapshot '{}' ({})? Affected files will be reverted and this snapshot will remain in history marked as RESTORED.{shell_note}",
                            rec.manifest.summary, rec.manifest.formatted_time
                        )
                    }
                    ConfirmAction::RestoreSelectedSnapshots(list) => {
                        let any_shell = list.iter().any(|r| r.manifest.has_shell_commands);
                        let shell_note = if any_shell {
                            "\n\nNote: Side effects of @@RUN shell commands in selected snapshots cannot be automatically undone."
                        } else {
                            ""
                        };
                        format!(
                            "Restore {} selected APPLIED snapshot(s)? They will be applied from newest to oldest and remain in history marked as RESTORED.{shell_note}",
                            list.len()
                        )
                    }
                    ConfirmAction::ReapplySingleSnapshot(rec) => {
                        let shell_note = if rec.manifest.has_shell_commands {
                            "\n\nWarning: This snapshot contains @@RUN shell command(s) that will be executed again."
                        } else {
                            ""
                        };
                        format!(
                            "Re-apply snapshot '{}' ({})? Its patch will be validated against your current project files and marked as APPLIED.{shell_note}",
                            rec.manifest.summary, rec.manifest.formatted_time
                        )
                    }
                    ConfirmAction::ReapplySelectedSnapshots(list) => {
                        let any_shell = list.iter().any(|r| r.manifest.has_shell_commands);
                        let shell_note = if any_shell {
                            "\n\nWarning: Selected snapshots contain @@RUN shell command(s) that will be executed again."
                        } else {
                            ""
                        };
                        format!(
                            "Re-apply {} selected RESTORED snapshot(s)? They will be validated and applied from oldest to newest.{shell_note}",
                            list.len()
                        )
                    }
                    ConfirmAction::ClearAllHistory => {
                        if self.config.history_current_project_only {
                            format!(
                                "Are you sure you want to permanently delete all {} backup snapshot(s) for the current project? Other projects' history will remain intact.",
                                self.history_records.len()
                            )
                        } else {
                            format!(
                                "Are you sure you want to permanently delete ALL {} backup snapshot(s) across all projects? This cannot be undone.",
                                self.history_records.len()
                            )
                        }
                    }
                    ConfirmAction::ResetConfigAndBackups => format!(
                        "Are you sure you want to reset AiPatch completely?\n\nThis will permanently remove config.json, all per-project profiles, and all Undo backup snapshots inside '{}'. Unrelated files are never touched.",
                        self.config.data_dir().display()
                    ),
                };

                ui.label(RichText::new(msg).color(p.text_primary).size(13.5));
                if matches!(action, ConfirmAction::ResetConfigAndBackups)
                    && self.config.custom_prompt.is_some()
                {
                    ui.add_space(10.0);
                    theme::fluent_checkbox(
                        ui,
                        &mut self.reset_keep_prompt,
                        "Keep my Custom Magic Prompt",
                        p,
                    );
                }
                ui.add_space(16.0);
                ui.separator();
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm_btn = match &action {
                            ConfirmAction::RestoreSingleSnapshot(_)
                            | ConfirmAction::RestoreSelectedSnapshots(_) => {
                                theme::primary_button("Confirm Restore", p)
                            }
                            ConfirmAction::ReapplySingleSnapshot(_)
                            | ConfirmAction::ReapplySelectedSnapshots(_) => {
                                theme::primary_button("Confirm Re-apply", p)
                            }
                            ConfirmAction::ResetConfigAndBackups => egui::Button::new(
                                RichText::new("Confirm Full Reset")
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(Color32::from_rgb(200, 45, 45))
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6)),
                            _ => egui::Button::new(
                                RichText::new("Confirm Delete")
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(Color32::from_rgb(200, 45, 45))
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6)),
                        };

                        if ui.add(confirm_btn).clicked() {
                            confirmed = true;
                            close_modal = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if confirmed {
            match action {
                ConfirmAction::DeleteSingleSnapshot(rec) => {
                    self.selected_history_ids.remove(&rec.manifest.id);
                    if self.expanded_snapshot_id.as_deref() == Some(rec.manifest.id.as_str()) {
                        self.expanded_snapshot_id = None;
                    }
                    self.spawn_history_worker(ctx.clone(), false, false, move |_, _| {
                        match backup::delete_snapshot(&rec) {
                            Ok(()) => (Ok("Snapshot deleted.".into()), None),
                            Err(e) => (Err(e), None),
                        }
                    });
                }
                ConfirmAction::DeleteSelectedSnapshots(list) => {
                    for rec in &list {
                        self.selected_history_ids.remove(&rec.manifest.id);
                        if self.expanded_snapshot_id.as_deref() == Some(rec.manifest.id.as_str()) {
                            self.expanded_snapshot_id = None;
                        }
                    }
                    self.spawn_history_worker(ctx.clone(), false, false, move |_, _| {
                        let mut del_count = 0usize;
                        for rec in list {
                            if backup::delete_snapshot(&rec).is_ok() {
                                del_count += 1;
                            }
                        }
                        (Ok(format!("Deleted {del_count} snapshot(s).")), None)
                    });
                }
                ConfirmAction::RestoreSingleSnapshot(rec) => {
                    self.selected_history_ids.remove(&rec.manifest.id);
                    self.spawn_history_worker(ctx.clone(), false, true, move |_, _| {
                        match backup::restore_snapshot(&rec) {
                            Ok(n) => (
                                Ok(format!(
                                    "Restored {n} item(s) from snapshot {}!",
                                    rec.manifest.id
                                )),
                                None,
                            ),
                            Err(e) => (Err(e), None),
                        }
                    });
                }
                ConfirmAction::RestoreSelectedSnapshots(mut list) => {
                    list.sort_by(|a, b| {
                        b.manifest
                            .timestamp_secs
                            .cmp(&a.manifest.timestamp_secs)
                            .then_with(|| b.manifest.id.cmp(&a.manifest.id))
                    });
                    self.selected_history_ids.clear();
                    self.spawn_history_worker(ctx.clone(), false, true, move |_, _| {
                        let mut total_items = 0usize;
                        let mut snap_ok = 0usize;
                        let mut last_err = None;
                        for rec in &list {
                            if rec.manifest.entries.is_empty() {
                                continue;
                            }
                            match backup::restore_snapshot(rec) {
                                Ok(n) => {
                                    total_items += n;
                                    snap_ok += 1;
                                }
                                Err(e) => last_err = Some(e),
                            }
                        }
                        if let Some(err) = last_err {
                            (
                                Err(format!(
                                    "Restored {snap_ok} snapshot(s), but encountered error: {err}"
                                )),
                                None,
                            )
                        } else {
                            (
                                Ok(format!(
                                    "Restored {snap_ok} snapshot(s) ({total_items} file/folder item(s))!"
                                )),
                                None,
                            )
                        }
                    });
                }
                ConfirmAction::ReapplySingleSnapshot(rec) => {
                    self.selected_history_ids.remove(&rec.manifest.id);
                    self.spawn_history_worker(ctx.clone(), false, true, move |cfg, _| {
                        match applier::reapply_snapshot(&rec, cfg) {
                            Ok(n) => (
                                Ok(format!(
                                    "Re-applied snapshot {} ({n} operation(s))!",
                                    rec.manifest.id
                                )),
                                None,
                            ),
                            Err(e) => (Ok(String::new()), Some((e, rec.manifest.raw_patch))),
                        }
                    });
                }
                ConfirmAction::ReapplySelectedSnapshots(mut list) => {
                    list.sort_by(|a, b| {
                        a.manifest
                            .timestamp_secs
                            .cmp(&b.manifest.timestamp_secs)
                            .then_with(|| a.manifest.id.cmp(&b.manifest.id))
                    });
                    self.selected_history_ids.clear();
                    self.spawn_history_worker(ctx.clone(), false, true, move |cfg, _| {
                        let total = list.len();
                        let mut ok_snaps = 0usize;
                        let mut ok_ops = 0usize;
                        let mut failed: Option<(String, String)> = None;

                        for rec in &list {
                            match applier::reapply_snapshot(rec, cfg) {
                                Ok(n) => {
                                    ok_snaps += 1;
                                    ok_ops += n;
                                }
                                Err(e) => {
                                    failed = Some((
                                        format!(
                                            "Re-applied {ok_snaps}/{total} snapshot(s), then stopped on '{}':\n\n{e}",
                                            rec.manifest.summary
                                        ),
                                        rec.manifest.raw_patch.clone(),
                                    ));
                                    break;
                                }
                            }
                        }

                        if let Some(err_pair) = failed {
                            (Ok(String::new()), Some(err_pair))
                        } else {
                            (
                                Ok(format!(
                                    "Re-applied {ok_snaps} snapshot(s) ({ok_ops} operation(s))!"
                                )),
                                None,
                            )
                        }
                    });
                }
                ConfirmAction::ClearAllHistory => {
                    self.selected_history_ids.clear();
                    self.expanded_snapshot_id = None;
                    let project_only = self.config.history_current_project_only;
                    self.spawn_history_worker(ctx.clone(), true, false, move |cfg, root| {
                        let res = if project_only {
                            backup::clear_project_snapshots(cfg, root)
                                .map(|n| format!("Cleared {n} snapshot(s) for this project."))
                        } else {
                            backup::clear_all_snapshots(cfg)
                                .map(|()| "All backup history cleared.".to_string())
                        };
                        (res, None)
                    });
                }
                ConfirmAction::ResetConfigAndBackups => {
                    match self.config.reset_all_storage(self.reset_keep_prompt) {
                        Ok(()) => {
                            self.config.record_recent_project(&self.project_root);
                            let _ = self.config.save();
                            self.sync_ignore_texts();
                            self.file_filter.clear();
                            self.history_records.clear();
                            self.selected_history_ids.clear();
                            self.expanded_snapshot_id = None;
                            self.last_backup = None;
                            self.files_loaded = false;
                            self.notify("All config, profiles, and backups have been reset.", false);
                        }
                        Err(e) => self.notify(format!("Reset failed: {e}"), true),
                    }
                }
            }
        }

        if close_modal {
            self.confirm_action = None;
        }
    }
}