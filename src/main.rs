// Copyright (c) 2026 NetForgeDev — https://github.com/NetForgeDev/AiPatch
// SPDX-License-Identifier: GPL-3.0-only

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod core;
mod icon;
mod prompt;
mod ui;
mod updater;

use eframe::egui;
use std::sync::Arc;

fn main() -> eframe::Result<()> {
    // Silently clean up any leftover .old executable after an in-place update
    updater::cleanup_old_exe();

    let app_icon = Arc::new(egui::IconData {
        rgba: icon::render_icon_rgba(64),
        width: 64,
        height: 64,
    });

    let options = eframe::NativeOptions {
        centered: true,
        persist_window: false,
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("AiPatch v{}", updater::APP_VERSION))
            .with_icon(app_icon)
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([860.0, 540.0]),
        ..Default::default()
    };

    eframe::run_native(
        "AiPatch",
        options,
        Box::new(|cc| Ok(Box::new(ui::app::AiPatchApp::new(cc)))),
    )
}