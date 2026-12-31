use crate::config::{
    AccentPreset, AppConfig, ProxyMode, ProxyScheme, ShellKind, StorageLocation, ThemePreset,
};
use crate::core::net;
use crate::ui::app::AiPatchApp;
use crate::ui::theme::{self, FluentPalette};
use eframe::egui::{self, Margin, RichText};

impl AiPatchApp {
    pub(super) fn render_settings_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &FluentPalette,
    ) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").size(20.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Reset to Defaults").clicked() {
                    let saved_prompt = self.config.custom_prompt.clone();
                    let saved_synced_prompt = self.config.synced_default_prompt.clone();
                    let saved_prompt_hash = self.config.last_seen_builtin_prompt_hash;
                    let saved_last_dir = self.config.last_project_dir.clone();
                    let saved_recent = self.config.recent_projects.clone();
                    let saved_storage = self.config.storage_location.clone();
                    let saved_tokens = self.config.total_tokens_saved;
                    let saved_patches = self.config.total_patches_applied;
                    let saved_presets = self.config.pack_presets.clone();
                    let saved_favs = self.config.terminal_favorites.clone();

                    self.config = AppConfig::default_for_environment();
                    self.config.custom_prompt = saved_prompt;
                    self.config.synced_default_prompt = saved_synced_prompt;
                    self.config.last_seen_builtin_prompt_hash = saved_prompt_hash;
                    self.config.last_project_dir = saved_last_dir;
                    self.config.recent_projects = saved_recent;
                    self.config.storage_location = saved_storage;
                    self.config.total_tokens_saved = saved_tokens;
                    self.config.total_patches_applied = saved_patches;
                    self.config.pack_presets = saved_presets;
                    self.config.terminal_favorites = saved_favs;
                    self.prompt_draft = self.config.effective_prompt();
                    self.sync_ignore_texts();
                    self.save_config();
                    self.files_loaded = false;
                    self.notify(
                        "Settings reset to defaults (history, storage & stats preserved).",
                        false,
                    );
                }
            });
        });
        let mut changed = false;
        let mut pending_migration: Option<StorageLocation> = None;
        let prev_engine = (
            self.config.enable_fuzzy_matching,
            self.config.block_lazy_placeholders,
            self.config.preserve_line_endings,
            self.config.allow_file_deletion,
            self.config.allow_file_move,
            self.config.protect_self_executable,
            self.config.allow_network_downloads,
            self.config.max_download_mb,
            self.config.allow_shell_commands,
            self.config.default_shell,
            self.config.command_timeout_secs,
            self.config.auto_kill_on_timeout,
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
                    // 1. Appearance & Accent Theme
                    ui.label(
                        RichText::new("Appearance & Accent Theme")
                            .strong()
                            .color(p.accent),
                    );
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        let mut dark_checked = self.config.dark_mode;
                        if theme::setting_toggle_row(
                            ui,
                            "Dark Mode",
                            "Switch between your remembered Dark and Light themes.",
                            &mut dark_checked,
                            p,
                        ) && dark_checked != self.config.dark_mode
                        {
                            self.config.toggle_dark_mode();
                            changed = true;
                        }
                        ui.separator();

                        let active_theme = self.config.effective_theme();
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Surface Theme")
                                        .color(p.text_primary)
                                        .strong()
                                        .size(13.5),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Current theme: {}",
                                        active_theme.label()
                                    ))
                                    .color(p.text_secondary)
                                    .size(11.5),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 7.0;
                                    for (idx, preset) in ThemePreset::ALL.iter().enumerate().rev() {
                                        let selected = active_theme == *preset;
                                        if theme::theme_preset_card(
                                            ui,
                                            *preset,
                                            selected,
                                            self.config.accent_color,
                                            p,
                                        ) {
                                            self.config.select_theme_preset(*preset);
                                            changed = true;
                                        }
                                        // Subtle divider between the 6 dark themes and 3 light themes.
                                        if idx == 6 {
                                            let (div_rect, _) = ui.allocate_exact_size(
                                                egui::Vec2::new(6.0, 18.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().line_segment(
                                                [
                                                    egui::pos2(div_rect.center().x, div_rect.top()),
                                                    egui::pos2(
                                                        div_rect.center().x,
                                                        div_rect.bottom(),
                                                    ),
                                                ],
                                                egui::Stroke::new(1.0_f32, p.card_border),
                                            );
                                        }
                                    }
                                },
                            );
                        });
                        ui.separator();

                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Accent Color")
                                        .color(p.text_primary)
                                        .strong()
                                        .size(13.5),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Current accent: {}",
                                        self.config.accent_color.label()
                                    ))
                                    .color(p.text_secondary)
                                    .size(11.5),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    for preset in AccentPreset::ALL.iter().rev() {
                                        let (c, _) =
                                            theme::accent_rgb(*preset, self.config.dark_mode);
                                        let selected = self.config.accent_color == *preset;
                                        if theme::accent_swatch(ui, c, selected, preset.label(), p)
                                        {
                                            self.config.accent_color = *preset;
                                            changed = true;
                                        }
                                    }
                                },
                            );
                        });

                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Always on Top",
                            "Pin AiPatch above your browser while chatting with AI.",
                            &mut self.config.always_on_top,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_percent_slider_row(
                            ui,
                            "ui_scale",
                            "UI Scale",
                            "Adjust overall interface zoom level (85% - 135%).",
                            &mut self.config.ui_scale,
                            0.85..=1.35,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_u64_slider_row(
                            ui,
                            "toast_secs",
                            "Notification Duration",
                            "How long floating toast notifications stay visible.",
                            &mut self.config.toast_duration_secs,
                            1..=15,
                            Some(1.0),
                            "sec",
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Flash Taskbar on Background Events",
                            "Blink AiPatch in the taskbar/dock when a patch arrives, finishes, fails, or needs input while you are in another window.",
                            &mut self.config.flash_taskbar_on_events,
                            p,
                        );
                    });

                    ui.add_space(12.0);

                    // 2. Clipboard & Automation
                    ui.label(
                        RichText::new("Clipboard & Automation")
                            .strong()
                            .color(p.accent),
                    );
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Auto-Watch Clipboard",
                            "Automatically detect valid @@ patch blocks whenever you copy from AI.",
                            &mut self.config.auto_watch_clipboard,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Auto-Apply on Detect (Zero-Click Mode)",
                            "Immediately apply valid patches without waiting for confirmation (Backup recommended).",
                            &mut self.config.auto_apply_on_detect,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Silent Zero-Click (Focus Only on Error)",
                            "When Zero-Click Mode applies cleanly, keep AiPatch in the background; bring it to front only if an error occurs.",
                            &mut self.config.focus_only_on_error_when_auto_apply,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Bring Window to Front on Detect",
                            "Focus AiPatch window automatically when a patch is copied.",
                            &mut self.config.focus_window_on_detect,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Clear Clipboard After Apply",
                            "Empty clipboard after applying a patch successfully.",
                            &mut self.config.clear_clipboard_after_apply,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Auto-Copy @@PACK Context Requests",
                            "When AI sends a read-only @@PACK request, automatically select those files in Context Pack and copy them to clipboard.",
                            &mut self.config.pack_auto_copy_requests,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_u64_slider_row(
                            ui,
                            "poll_ms",
                            "Clipboard Poll Interval",
                            "How often AiPatch checks the clipboard when Auto-Watch is enabled.",
                            &mut self.config.clipboard_poll_ms,
                            200..=2000,
                            Some(50.0),
                            "ms",
                            p,
                        );
                    });

                    ui.add_space(12.0);

                    // 3. Patch Engine & Safety
                    ui.label(RichText::new("Patch Engine & Safety").strong().color(p.accent));
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Enable Automatic Backup / Undo",
                            "Create a full snapshot before every patch so you can undo anytime.",
                            &mut self.config.enable_backup_undo,
                            p,
                        );
                        ui.separator();
                        let mut max_hist = self.config.max_backup_history as u64;
                        if theme::setting_u64_slider_row(
                            ui,
                            "max_backups",
                            "Max Backup Snapshots",
                            "Maximum number of historical Undo snapshots kept per project.",
                            &mut max_hist,
                            5..=100,
                            Some(1.0),
                            "",
                            p,
                        ) {
                            self.config.max_backup_history = max_hist as usize;
                            changed = true;
                        }
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Smart Fuzzy Whitespace Matching",
                            "Fallback to indentation-tolerant matching if exact @@FIND fails.",
                            &mut self.config.enable_fuzzy_matching,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Anti-Lazy AI Guard",
                            "Reject patches containing @@... inside @@WITH or @@NEW to prevent accidental code loss.",
                            &mut self.config.block_lazy_placeholders,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Preserve Original Line Endings (CRLF / LF)",
                            "Keep Windows CRLF or Unix LF intact on edited files.",
                            &mut self.config.preserve_line_endings,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Allow File Deletion (@@DEL)",
                            "Permit patches to delete files or folders inside the project.",
                            &mut self.config.allow_file_deletion,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Allow File Move/Rename (@@MOV)",
                            "Permit patches to move or rename files inside the project.",
                            &mut self.config.allow_file_move,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Protect Self Executable",
                            "Prevent patches from modifying or deleting AiPatch.exe.",
                            &mut self.config.protect_self_executable,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Allow File Downloads (@@GET)",
                            "Permit patches to download files or extract .zip/.tar.gz archives into the project sandbox.",
                            &mut self.config.allow_network_downloads,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_u64_slider_row(
                            ui,
                            "max_dl_mb",
                            "Max Download Size",
                            "Soft limit per @@GET download — asks for your confirmation if a file is larger.",
                            &mut self.config.max_download_mb,
                            5..=1024,
                            Some(5.0),
                            "MB",
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Allow Shell Commands (@@RUN)",
                            "Disabled by default for safety. Even when enabled, @@RUN patches always require manual Apply (never Zero-Click).",
                            &mut self.config.allow_shell_commands,
                            p,
                        );
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Default Command Shell")
                                        .color(p.text_primary)
                                        .strong()
                                        .size(13.5),
                                );
                                ui.label(
                                    RichText::new("Used when @@RUN does not explicitly specify :ps or :cmd.")
                                        .color(p.text_secondary)
                                        .size(11.5),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    egui::ComboBox::from_id_salt("default_shell_combo")
                                        .selected_text(self.config.default_shell.label())
                                        .width(180.0)
                                        .show_ui(ui, |ui| {
                                            for kind in ShellKind::ALL {
                                                if ui
                                                    .selectable_value(
                                                        &mut self.config.default_shell,
                                                        kind,
                                                        kind.label(),
                                                    )
                                                    .changed()
                                                {
                                                    changed = true;
                                                }
                                            }
                                        });
                                },
                            );
                        });
                        ui.separator();
                        changed |= theme::setting_u64_slider_row(
                            ui,
                            "cmd_timeout",
                            "Command Timeout Threshold",
                            "Notify you (or auto-stop if enabled below) when a @@RUN or Terminal command runs longer than this.",
                            &mut self.config.command_timeout_secs,
                            10..=1800,
                            Some(10.0),
                            "sec",
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Auto-Kill Command on Timeout",
                            "When OFF (recommended), AiPatch notifies you with Stop / Keep Waiting buttons instead of killing long builds or logins.",
                            &mut self.config.auto_kill_on_timeout,
                            p,
                        );
                    });

                    ui.add_space(12.0);

                    // 4. Network & Global Proxy (shared across all projects)
                    ui.label(
                        RichText::new("Network & Global Proxy")
                            .strong()
                            .color(p.accent),
                    );
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Applies globally to App Updates, Prompt Updates, Git Clone, @@GET downloads, and optionally @@RUN shell commands.",
                            )
                            .color(p.text_secondary)
                            .size(12.0),
                        );
                        ui.add_space(6.0);

                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .radio(
                                    self.config.proxy.mode == ProxyMode::Direct,
                                    "Direct (No Proxy)",
                                )
                                .clicked()
                                && self.config.proxy.mode != ProxyMode::Direct
                            {
                                self.config.proxy.mode = ProxyMode::Direct;
                                self.proxy_test_status = None;
                                changed = true;
                            }
                            if ui
                                .radio(
                                    self.config.proxy.mode == ProxyMode::System,
                                    "System / Environment",
                                )
                                .clicked()
                                && self.config.proxy.mode != ProxyMode::System
                            {
                                self.config.proxy.mode = ProxyMode::System;
                                self.proxy_test_status = None;
                                changed = true;
                            }
                            if ui
                                .radio(
                                    self.config.proxy.mode == ProxyMode::Custom,
                                    "Custom Proxy",
                                )
                                .clicked()
                                && self.config.proxy.mode != ProxyMode::Custom
                            {
                                self.config.proxy.mode = ProxyMode::Custom;
                                self.proxy_test_status = None;
                                changed = true;
                            }
                        });

                        if self.config.proxy.mode == ProxyMode::Custom {
                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(6.0);

                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Protocol:").strong().size(12.5));
                                egui::ComboBox::from_id_salt("proxy_scheme_combo")
                                    .selected_text(self.config.proxy.scheme.label())
                                    .width(170.0)
                                    .show_ui(ui, |ui| {
                                        for scheme in ProxyScheme::ALL {
                                            if ui
                                                .selectable_value(
                                                    &mut self.config.proxy.scheme,
                                                    scheme,
                                                    scheme.label(),
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });

                                ui.add_space(8.0);
                                ui.label(RichText::new("Host:").strong().size(12.5));
                                let host_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.config.proxy.host)
                                        .hint_text("127.0.0.1")
                                        .margin(Margin::symmetric(8, 5))
                                        .desired_width(175.0),
                                );
                                let host_ctx = theme::attach_text_context_menu(
                                    &host_resp,
                                    &mut self.config.proxy.host,
                                    true,
                                );
                                if host_resp.changed() || host_ctx {
                                    changed = true;
                                }

                                ui.add_space(8.0);
                                ui.label(RichText::new("Port:").strong().size(12.5));
                                let port_id = ui.make_persistent_id("proxy_port_edit");
                                let mut port_buf = ui
                                    .data_mut(|d| d.get_temp::<String>(port_id))
                                    .unwrap_or_else(|| self.config.proxy.port.to_string());
                                let port_resp = ui.add(
                                    egui::TextEdit::singleline(&mut port_buf)
                                        .id(port_id)
                                        .font(egui::TextStyle::Monospace)
                                        .horizontal_align(egui::Align::Center)
                                        .desired_width(68.0),
                                );
                                let port_ctx =
                                    theme::attach_text_context_menu(&port_resp, &mut port_buf, true);
                                if port_resp.changed() || port_ctx {
                                    if let Ok(parsed) = port_buf.trim().parse::<u16>() {
                                        if parsed > 0 && parsed != self.config.proxy.port {
                                            self.config.proxy.port = parsed;
                                            changed = true;
                                        }
                                    }
                                }
                                if port_resp.lost_focus() || !port_resp.has_focus() {
                                    port_buf = self.config.proxy.port.to_string();
                                }
                                ui.data_mut(|d| d.insert_temp(port_id, port_buf));
                            });

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Username (optional):").size(12.0));
                                let u_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.config.proxy.username)
                                        .hint_text("optional")
                                        .margin(Margin::symmetric(8, 5))
                                        .desired_width(145.0),
                                );
                                let u_ctx = theme::attach_text_context_menu(
                                    &u_resp,
                                    &mut self.config.proxy.username,
                                    true,
                                );
                                if u_resp.changed() || u_ctx {
                                    changed = true;
                                }

                                ui.add_space(8.0);
                                ui.label(RichText::new("Password:").size(12.0));
                                let p_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.config.proxy.password)
                                        .password(!self.show_proxy_password)
                                        .hint_text("optional")
                                        .margin(Margin::symmetric(8, 5))
                                        .desired_width(145.0),
                                );
                                if p_resp.changed() {
                                    changed = true;
                                }
                                let eye_lbl = if self.show_proxy_password {
                                    "Hide"
                                } else {
                                    "Show"
                                };
                                if ui.button(eye_lbl).clicked() {
                                    self.show_proxy_password = !self.show_proxy_password;
                                }
                            });

                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Bypass (NO_PROXY):").size(12.0));
                                let np_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.config.proxy.no_proxy)
                                        .hint_text("localhost,127.0.0.1")
                                        .margin(Margin::symmetric(8, 5))
                                        .desired_width(f32::INFINITY),
                                );
                                let np_ctx = theme::attach_text_context_menu(
                                    &np_resp,
                                    &mut self.config.proxy.no_proxy,
                                    true,
                                );
                                if np_resp.changed() || np_ctx {
                                    changed = true;
                                }
                            });

                            ui.add_space(6.0);
                            ui.separator();
                            changed |= theme::setting_toggle_row(
                                ui,
                                "Pass Proxy Env Vars to Shell Commands (@@RUN & Terminal)",
                                "Exports HTTP_PROXY / HTTPS_PROXY / ALL_PROXY / NO_PROXY so cargo, git, npm, and pip use this proxy.",
                                &mut self.config.proxy.apply_to_shell,
                                p,
                            );
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Active: {}",
                                    net::proxy_display_url(&self.config.proxy)
                                ))
                                .monospace()
                                .size(11.5)
                                .color(p.accent),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let btn_lbl = if self.testing_proxy {
                                        "Testing..."
                                    } else {
                                        "Test Connection"
                                    };
                                    if ui
                                        .add_enabled(!self.testing_proxy, egui::Button::new(btn_lbl))
                                        .clicked()
                                    {
                                        self.spawn_test_proxy(ctx.clone());
                                    }
                                    if self.testing_proxy {
                                        ui.spinner();
                                    }
                                },
                            );
                        });
                        if let Some((msg, is_err)) = &self.proxy_test_status {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(msg)
                                    .size(11.5)
                                    .color(if *is_err { p.danger } else { p.success })
                                    .strong(),
                            );
                        }
                    });

                    ui.add_space(12.0);

                    // 4. Portable Mode, Updates & Storage
                    ui.label(
                        RichText::new("Portable Mode, Updates & Storage")
                            .strong()
                            .color(p.accent),
                    );
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Per-Project Settings Profiles",
                            "Automatically save & load app settings and Context Pack rules separately for each project folder.",
                            &mut self.config.per_project_settings,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Check for Updates on Startup",
                            "Silently check GitHub Releases in the background when AiPatch launches.",
                            &mut self.config.check_updates_on_startup,
                            p,
                        );
                        ui.separator();
                        changed |= theme::setting_toggle_row(
                            ui,
                            "Start in Executable Directory",
                            "Automatically target the folder where AiPatch.exe is located.",
                            &mut self.config.default_to_exe_dir,
                            p,
                        );
                        ui.separator();
                        ui.label(
                            RichText::new("Config & Backup Storage Location (migrates existing data automatically):")
                                .strong()
                                .size(13.0),
                        );
                        ui.add_space(4.0);
                        let is_portable =
                            matches!(self.config.storage_location, StorageLocation::PortableNextToExe);
                        let is_appdata =
                            matches!(self.config.storage_location, StorageLocation::SystemAppData);
                        let is_custom =
                            matches!(self.config.storage_location, StorageLocation::CustomFolder(_));

                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .radio(is_portable, "Portable (.aipatch next to EXE)")
                                .clicked()
                                && !is_portable
                            {
                                pending_migration = Some(StorageLocation::PortableNextToExe);
                            }
                            if ui
                                .radio(is_appdata, "Clean Project Folder (System AppData)")
                                .clicked()
                                && !is_appdata
                            {
                                pending_migration = Some(StorageLocation::SystemAppData);
                            }
                            if ui.radio(is_custom, "Custom Folder").clicked() && !is_custom {
                                if let Some(dir) = rfd::FileDialog::new()
                                    .set_directory(self.config.data_dir())
                                    .pick_folder()
                                {
                                    pending_migration = Some(StorageLocation::CustomFolder(
                                        dir.to_string_lossy().to_string(),
                                    ));
                                }
                            }
                            if ui
                                .button("Choose Custom Folder...")
                                .on_hover_text(
                                    "Select any folder and safely migrate existing config, profiles, and backups there",
                                )
                                .clicked()
                            {
                                if let Some(dir) = rfd::FileDialog::new()
                                    .set_directory(self.config.data_dir())
                                    .pick_folder()
                                {
                                    pending_migration = Some(StorageLocation::CustomFolder(
                                        dir.to_string_lossy().to_string(),
                                    ));
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Active storage folder: {}",
                                self.config.data_dir().display()
                            ))
                            .monospace()
                            .size(11.0)
                            .color(p.accent),
                        );
                        ui.label(
                            RichText::new(format!(
                                "Global config: {}",
                                self.config.config_file_path().display()
                            ))
                            .monospace()
                            .size(11.0)
                            .color(p.text_secondary),
                        );
                        if self.config.per_project_settings {
                            ui.label(
                                RichText::new(format!(
                                    "Project profile: {}",
                                    self.config.project_profile_path(&self.project_root).display()
                                ))
                                .monospace()
                                .size(11.0)
                                .color(p.text_secondary),
                            );
                        }
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Reset Config & Backups")
                                        .color(p.text_primary)
                                        .strong()
                                        .size(13.0),
                                );
                                ui.label(
                                    RichText::new(
                                        "Permanently wipes config.json, per-project profiles, and all Undo snapshots (unrelated files are never touched).",
                                    )
                                    .color(p.text_secondary)
                                    .size(11.5),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let reset_btn =
                                    theme::danger_button("Reset Config & Backups...", p);
                                if ui.add(reset_btn).clicked() {
                                    self.reset_keep_prompt = true;
                                    self.confirm_action =
                                        Some(super::app::ConfirmAction::ResetConfigAndBackups);
                                }
                            });
                        });
                    });

                    ui.add_space(12.0);

                    // 5. Context Packer
                    ui.label(RichText::new("Context Packer").strong().color(p.accent));
                    ui.add_space(4.0);
                    theme::fluent_card(p).show(ui, |ui| {
                        let mut max_kb = self.config.pack_max_file_size_kb as u64;
                        if theme::setting_u64_slider_row(
                            ui,
                            "max_file_kb",
                            "Max File Size",
                            "Skip text files larger than this limit during project scan (also editable in Context Pack -> Pack Rules).",
                            &mut max_kb,
                            32..=4096,
                            Some(32.0),
                            "KB",
                            p,
                        ) {
                            self.config.pack_max_file_size_kb = max_kb as usize;
                            changed = true;
                            self.files_loaded = false;
                        }
                        ui.separator();
                        ui.label("Ignored Folders (comma-separated):");
                        let fld_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.ignore_folders_text)
                                .desired_width(f32::INFINITY),
                        );
                        let fld_ctx = theme::attach_text_context_menu(
                            &fld_resp,
                            &mut self.ignore_folders_text,
                            true,
                        );
                        if fld_resp.changed() || fld_ctx {
                            self.config.pack_ignore_folders = self
                                .ignore_folders_text
                                .split(',')
                                .map(|s| s.trim().trim_matches('/').to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            changed = true;
                            self.files_loaded = false;
                        }
                        ui.add_space(6.0);
                        ui.label("Ignored File Patterns (comma-separated, supports * wildcards):");
                        let fil_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.ignore_files_text)
                                .desired_width(f32::INFINITY),
                        );
                        let fil_ctx = theme::attach_text_context_menu(
                            &fil_resp,
                            &mut self.ignore_files_text,
                            true,
                        );
                        if fil_resp.changed() || fil_ctx {
                            self.config.pack_ignore_file_patterns = self
                                .ignore_files_text
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            changed = true;
                            self.files_loaded = false;
                        }
                    });
                });
        });

        let cur_engine = (
            self.config.enable_fuzzy_matching,
            self.config.block_lazy_placeholders,
            self.config.preserve_line_endings,
            self.config.allow_file_deletion,
            self.config.allow_file_move,
            self.config.protect_self_executable,
            self.config.allow_network_downloads,
            self.config.max_download_mb,
            self.config.allow_shell_commands,
            self.config.default_shell,
            self.config.command_timeout_secs,
            self.config.auto_kill_on_timeout,
        );
        if let Some(new_loc) = pending_migration {
            self.migrate_storage_location(new_loc);
        } else if changed {
            self.save_config();
            // Rebuild patch preview only when Patch Engine & Safety rules actually changed.
            if cur_engine != prev_engine && !self.applying_patch {
                self.refresh_preview();
            }
            ctx.request_repaint();
        }
    }
}
