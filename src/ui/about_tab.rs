use crate::config::AppConfig;
use crate::ui::app::AiPatchApp;
use crate::ui::theme::{self, FluentPalette};
use crate::updater::{self, APP_VERSION};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

impl AiPatchApp {
    pub(super) fn render_about_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        ui.label(
            RichText::new("About & Software Updates")
                .size(20.0)
                .strong(),
        );

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin {
                    left: 2,
                    right: 14,
                    top: 4,
                    bottom: 16,
                })
                .show(ui, |ui| {
            // Application overview card
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::badge(ui, "AI", p.accent_text, p.accent);
                    ui.label(RichText::new("AiPatch").size(22.0).strong());
                    theme::badge(ui, &format!("v{APP_VERSION}"), p.accent, p.accent_soft);
                    if updater::is_prerelease_version(APP_VERSION) {
                        theme::badge(ui, "PRE-RELEASE", p.warning, p.warning_bg);
                    }
                    let mode_lbl = if AppConfig::is_installed_mode() {
                        "INSTALLED"
                    } else {
                        "PORTABLE"
                    };
                    theme::badge(ui, mode_lbl, p.success, p.success_bg);
                    theme::badge(
                        ui,
                        crate::updater::current_platform_label(),
                        p.info,
                        p.info_bg,
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "An ultra-lightweight, single-binary portable Rust utility that bridges any AI web chat (ChatGPT, Claude, Gemini, DeepSeek) with your local project using a minimal-token patch protocol.",
                    )
                    .color(p.text_secondary)
                    .size(13.0),
                );
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    if ui
                        .add(theme::primary_button("Open GitHub Repository", p))
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(updater::github_repo_url()));
                    }
                    if ui.button("Copy Repo Link").clicked() {
                        let url = updater::github_repo_url();
                        if self.set_clipboard_text(&url) {
                            self.notify("GitHub URL copied!", false);
                        }
                    }
                });

                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    theme::badge(
                        ui,
                        &format!("Patches Applied: {}", self.config.total_patches_applied),
                        p.accent,
                        p.accent_soft,
                    );
                    theme::badge(
                        ui,
                        &format!(
                            "Est. Tokens Saved: ~{}",
                            format_token_count(self.config.total_tokens_saved)
                        ),
                        p.success,
                        p.success_bg,
                    );
                    ui.label(
                        RichText::new("(offline estimate; never leaves your PC)")
                            .size(11.0)
                            .color(p.text_secondary),
                    );
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Repository: {}   |   Engine: Pure Rust + egui Fluent 2   |   License: GPL-3.0",
                        updater::github_repo_url()
                    ))
                    .size(11.5)
                    .color(p.text_secondary),
                );
            });

            ui.add_space(12.0);

            // In-place application updater card (zero .bat files)
            let updater_header =
                ui.label(RichText::new("Application Updater").strong().color(p.accent));
            if self.scroll_to_updater_section {
                updater_header.scroll_to_me(Some(egui::Align::TOP));
                self.scroll_to_updater_section = false;
            }
            ui.add_space(4.0);
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!("Installed Version: v{APP_VERSION}"))
                                .strong()
                                .size(14.0),
                        );
                        ui.label(
                            RichText::new(&self.last_update_status)
                                .color(p.text_secondary)
                                .size(12.0),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn_text = if self.checking_app_update {
                            "Checking..."
                        } else {
                            "Check for Updates"
                        };
                        if ui
                            .add_enabled(
                                !self.checking_app_update && !self.installing_app_update,
                                egui::Button::new(btn_text),
                            )
                            .clicked()
                        {
                            self.spawn_check_app_update(false, ctx.clone());
                        }
                    });
                });

                ui.add_space(8.0);
                let mut pre_changed = theme::fluent_checkbox(
                    ui,
                    &mut self.config.include_prereleases,
                    "Include Pre-releases (Beta / RC)",
                    p,
                )
                .on_hover_text(
                    "Opt into early preview builds (e.g. v2.7.0-beta.1). Already-installed pre-release builds automatically check the preview channel until upgraded to stable.",
                )
                .changed();
                if pre_changed {
                    self.save_config();
                    pre_changed = !self.checking_app_update && !self.installing_app_update;
                    if pre_changed {
                        self.spawn_check_app_update(true, ctx.clone());
                    }
                }

                if let Some(rel) = self.available_release.clone() {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        if rel.prerelease {
                            theme::badge(ui, "PRE-RELEASE", p.warning, p.warning_bg);
                            ui.label(
                                RichText::new(format!(
                                    "Preview {} is ready to test",
                                    rel.version
                                ))
                                .strong()
                                .size(14.0),
                            );
                        } else {
                            theme::badge(ui, "NEW RELEASE", p.success, p.success_bg);
                            ui.label(
                                RichText::new(format!(
                                    "Version {} is ready to install",
                                    rel.version
                                ))
                                .strong()
                                .size(14.0),
                            );
                        }
                    });

                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(p.canvas_bg)
                        .stroke(Stroke::new(1.0_f32, p.card_border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .id_salt("release_notes_scroll")
                                .max_height(220.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    render_markdown_notes(ui, &rel.notes, p);
                                });
                        });

                    if self.installing_app_update {
                        ui.add_space(10.0);
                        let total_known = self.update_total_bytes.filter(|&t| t > 0);
                        let frac = total_known
                            .map(|t| (self.update_downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0))
                            .unwrap_or(0.0);

                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new(&self.last_update_status)
                                    .color(p.text_primary)
                                    .size(12.0)
                                    .strong(),
                            );
                            if total_known.is_some() {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!("{:.0}%", frac * 100.0))
                                                .monospace()
                                                .color(p.accent)
                                                .strong()
                                                .size(12.0),
                                        );
                                    },
                                );
                            }
                        });
                        ui.add_space(4.0);

                        let bar = egui::ProgressBar::new(frac)
                            .fill(p.accent)
                            .desired_height(8.0)
                            .animate(total_known.is_none());
                        ui.add(bar);
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let has_update_asset = rel.exe_download_url.is_some()
                            || rel.installer_download_url.is_some();
                        if has_update_asset {
                            let label = if self.installing_app_update {
                                "Downloading & Updating..."
                            } else if rel.prerelease {
                                "Download & Install Pre-release (Restart)"
                            } else {
                                "Download & Install Update (Restart)"
                            };
                            if ui
                                .add_enabled(
                                    !self.installing_app_update,
                                    theme::primary_button(label, p),
                                )
                                .clicked()
                            {
                                self.spawn_install_app_update(
                                    rel.exe_download_url.clone(),
                                    rel.exe_asset_name.clone(),
                                    rel.installer_download_url.clone(),
                                    rel.installer_asset_name.clone(),
                                    rel.sha256sums_url.clone(),
                                    ctx.clone(),
                                );
                            }
                        } else {
                            ui.label(
                                RichText::new("No .exe asset attached to this release.")
                                    .color(p.warning),
                            );
                        }

                        if ui.button("View Release on GitHub").clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(rel.html_url));
                        }
                    });
                    ui.add_space(4.0);
                    let upd_note = if !cfg!(windows) {
                        "Clean In-Place Update: downloads the native platform archive, verifies SHA-256 (SHA256SUMS.txt) and binary magic, swaps it in place, and relaunches automatically."
                    } else if AppConfig::is_installed_mode() || !AppConfig::is_exe_dir_writable() {
                        "Installed Mode Update: downloads AiPatch-Windows-x64-Setup.exe, verifies SHA-256 (SHA256SUMS.txt), and runs a silent upgrade so Installed Apps version and binary stay in sync."
                    } else {
                        "Clean In-Place Update: verifies SHA-256 (SHA256SUMS.txt) and PE magic, swaps only the executable in place, and relaunches automatically without touching config or backups."
                    };
                    ui.label(RichText::new(upd_note).size(11.0).color(p.text_secondary));
                }
            });

            ui.add_space(12.0);

            // Protocol quick reference card
            ui.label(
                RichText::new("Supported Patch Directives")
                    .strong()
                    .color(p.accent),
            );
            ui.add_space(4.0);
            theme::fluent_card(p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let rows = [
                    (
                        "@@NEW path",
                        "Create or overwrite any file (auto-creates parent folders)",
                    ),
                    (
                        "@@EDIT path",
                        "Edit via @@SUB[*] (inline), @@FIND, @@AFTER/@@BEFORE, @@..., or @@LINE",
                    ),
                    (
                        "@@DEL path",
                        "Safely delete files or folders inside project sandbox",
                    ),
                    (
                        "@@MOV a -> b",
                        "Move or rename files/folders without regenerating code",
                    ),
                    (
                        "@@CPY a[:L1-L2] -> b",
                        "Copy a full file/folder or extract a line slice to a new file",
                    ),
                    (
                        "@@FROM path[:L1-L2]",
                        "Inside @@WITH/@@NEW: insert code from same (:L1-L2) or another file",
                    ),
                    (
                        "@@REGEX* / @@DEDUP / @@SORT / @@TRIM / @@WRAP / @@FMT / @@CASE",
                        "Zero-token bulk text transforms inside @@EDIT (optional line ranges supported)",
                    ),
                    (
                        "@@GET url -> dest [(extract)]",
                        "Download files or safely extract .zip/.tar.gz archives with Pause/Resume/Cancel & Undo",
                    ),
                    (
                        "@@ZIP / @@UNZIP a -> b",
                        "Compress or extract local .zip/.tar.gz archives (supports encrypted ZIP password prompt & Undo)",
                    ),
                    (
                        "@@RUN[:ps|:cmd][(dir)] cmd",
                        "Run PowerShell/CMD commands in Terminal (opt-in in Settings, manual Apply required)",
                    ),
                    (
                        "@@PACK [tree] [outline] [nolines]",
                        "Read-only AI context request: selects files in Context Pack & copies exact files or line slices",
                    ),
                ];
                for (cmd, desc) in rows {
                    ui.horizontal(|ui| {
                        theme::badge(ui, cmd, p.accent, p.accent_soft);
                        ui.add(
                            egui::Label::new(
                                RichText::new(desc).color(p.text_secondary).size(12.5),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(3.0);
                }
            });
                });
        });
    }
}

fn format_token_count(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 10_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// Cleanly renders GitHub Markdown release notes (headings, lists, code blocks, bold/inline code)
fn render_markdown_notes(ui: &mut egui::Ui, markdown: &str, p: &FluentPalette) {
    let mut in_code_block = false;
    let mut code_lines: Vec<&str> = Vec::new();
    let normalized = markdown.replace("\r\n", "\n");

    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            if in_code_block {
                egui::Frame::new()
                    .fill(p.card_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_border))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        for cl in &code_lines {
                            ui.label(RichText::new(*cl).monospace().size(11.5).color(p.accent));
                        }
                    });
                ui.add_space(4.0);
                code_lines.clear();
                in_code_block = false;
            } else {
                in_code_block = true;
            }
            continue;
        }

        if in_code_block {
            code_lines.push(raw_line);
            continue;
        }

        if trimmed.is_empty() {
            ui.add_space(4.0);
        } else if trimmed == "---" || trimmed == "***" {
            ui.separator();
        } else if let Some(h) = trimmed.strip_prefix("### ") {
            ui.add_space(3.0);
            ui.label(RichText::new(h.trim()).strong().size(13.0).color(p.accent));
        } else if let Some(h) = trimmed.strip_prefix("## ") {
            ui.add_space(4.0);
            ui.label(
                RichText::new(h.trim())
                    .strong()
                    .size(14.5)
                    .color(p.text_primary),
            );
        } else if let Some(h) = trimmed.strip_prefix("# ") {
            ui.add_space(4.0);
            ui.label(
                RichText::new(h.trim())
                    .strong()
                    .size(15.5)
                    .color(p.text_primary),
            );
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            render_inline_markdown_line(ui, &format!("•  {item}"), p);
        } else {
            render_inline_markdown_line(ui, trimmed, p);
        }
    }

    if in_code_block && !code_lines.is_empty() {
        for cl in &code_lines {
            ui.label(RichText::new(*cl).monospace().size(11.5).color(p.accent));
        }
    }
}

fn render_inline_markdown_line(ui: &mut egui::Ui, line: &str, p: &FluentPalette) {
    let mut job = egui::text::LayoutJob::default();
    let base_font = egui::FontId::proportional(12.0);
    let mono_font = egui::FontId::monospace(11.5);

    let mut rest = line;
    while !rest.is_empty() {
        let next_bold = rest.find("**");
        let next_code = rest.find('`');

        let next_pos = match (next_bold, next_code) {
            (Some(b), Some(c)) => Some((b.min(c), b <= c)),
            (Some(b), None) => Some((b, true)),
            (None, Some(c)) => Some((c, false)),
            (None, None) => None,
        };

        let Some((pos, is_bold)) = next_pos else {
            job.append(
                rest,
                0.0,
                egui::TextFormat::simple(base_font.clone(), p.text_secondary),
            );
            break;
        };

        if pos > 0 {
            job.append(
                &rest[..pos],
                0.0,
                egui::TextFormat::simple(base_font.clone(), p.text_secondary),
            );
        }

        if is_bold {
            let after = &rest[pos + 2..];
            if let Some(end) = after.find("**") {
                job.append(
                    &after[..end],
                    0.0,
                    egui::TextFormat::simple(base_font.clone(), p.text_primary),
                );
                rest = &after[end + 2..];
            } else {
                job.append(
                    "**",
                    0.0,
                    egui::TextFormat::simple(base_font.clone(), p.text_secondary),
                );
                rest = after;
            }
        } else {
            let after = &rest[pos + 1..];
            if let Some(end) = after.find('`') {
                let mut fmt = egui::TextFormat::simple(mono_font.clone(), p.accent);
                fmt.background = p.accent_soft;
                job.append(&after[..end], 0.0, fmt);
                rest = &after[end + 1..];
            } else {
                job.append(
                    "`",
                    0.0,
                    egui::TextFormat::simple(base_font.clone(), p.text_secondary),
                );
                rest = after;
            }
        }
    }

    ui.add(egui::Label::new(job).wrap());
}
