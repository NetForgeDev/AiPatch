// Copyright (c) 2026 NetForgeDev — https://github.com/NetForgeDev/AiPatch
// SPDX-License-Identifier: GPL-3.0-only

#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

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

    // Expose a named OS mutex so the Windows installer can detect and gracefully restart a running instance
    let _instance_mutex = create_instance_mutex();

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
            .with_min_inner_size([940.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "AiPatch",
        options,
        Box::new(|cc| Ok(Box::new(ui::app::AiPatchApp::new(cc)))),
    )
}

#[cfg(windows)]
struct InstanceMutex(isize);

#[cfg(windows)]
impl Drop for InstanceMutex {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn create_instance_mutex() -> Option<InstanceMutex> {
    let name: Vec<u16> = "Local\\NetForgeDev_AiPatch_Instance"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle != 0 {
        Some(InstanceMutex(handle))
    } else {
        None
    }
}

#[cfg(not(windows))]
fn create_instance_mutex() -> Option<()> {
    None
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const std::ffi::c_void,
        b_initial_owner: i32,
        lp_name: *const u16,
    ) -> isize;
    fn CloseHandle(h_object: isize) -> i32;
}
