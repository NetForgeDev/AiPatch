use crate::ui::ansi::TerminalLineKind;
use eframe::egui::{self, Vec2};

pub(super) fn open_folder_in_explorer(dir: &std::path::Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("Folder does not exist: {}", dir.display()));
    }
    #[cfg(windows)]
    {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open File Explorer: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open Finder: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open file manager: {e}"))
    }
}

/// Dynamically updates the OS window minimum size once `ctx.zoom_factor()` takes effect
/// (egui-winit multiplies egui points by `pixels_per_point`, which already includes `ui_scale`).
pub(super) fn apply_dynamic_min_window_size(ctx: &egui::Context) {
    let mut min_w = 940.0_f32;
    let mut min_h = 600.0_f32;

    let (monitor_size, cur_inner, maximized) = ctx.input(|i| {
        (
            i.viewport().monitor_size,
            i.viewport().inner_rect.map(|r| r.size()),
            i.viewport().maximized.unwrap_or(false),
        )
    });
    if let Some(mon) = monitor_size {
        min_w = min_w.min((mon.x * 0.92).max(600.0));
        min_h = min_h.min((mon.y * 0.88).max(420.0));
    }

    ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(min_w, min_h)));

    if !maximized {
        if let Some(sz) = cur_inner {
            if sz.x + 2.0 < min_w || sz.y + 2.0 < min_h {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                    sz.x.max(min_w),
                    sz.y.max(min_h),
                )));
            }
        }
    }
}

// ANSI parsing extracted to `src/ui/ansi.rs`.

/// Strips a pasted leading `@@RUN[:shell][(dir)] ` directive so manual Terminal retries run cleanly.
pub(super) fn strip_leading_run_directive(input: &str) -> String {
    let t = input.trim_start();
    let Some(head) = t.get(..5) else {
        return input.to_string();
    };
    if !head.eq_ignore_ascii_case("@@RUN") {
        return input.to_string();
    }
    let mut rest = &t[5..];
    if rest.starts_with(':') {
        let Some(end) = rest.find(|c: char| c.is_whitespace() || c == '(') else {
            return input.to_string();
        };
        rest = &rest[end..];
    }
    if rest.starts_with('(') {
        let Some(close) = rest.find(')') else {
            return input.to_string();
        };
        rest = &rest[close + 1..];
    }
    if let Some(cmd) = rest.strip_prefix(' ') {
        let trimmed = cmd.trim_start();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    input.to_string()
}

/// Splits multi-line terminal input into independent sequential commands so each gets its own
/// `$ cmd` header, live output, and `[OK]/[FAIL]` badge — while keeping block scripts intact.
pub(super) fn split_terminal_commands(raw: &str) -> Vec<String> {
    let normalized = raw.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Vec::new();
    }

    let looks_like_script = lines.iter().any(|l| {
        let lc = l.to_lowercase();
        l.contains('{')
            || l.contains('}')
            || l.ends_with('`')
            || l.ends_with('\\')
            || l.ends_with('^')
            || l.ends_with('|')
            || l.ends_with("||")
            || l.contains("@\"")
            || l.contains("@'")
            || l.starts_with('#')
            || lc.starts_with("if ")
            || lc.starts_with("for ")
            || lc.starts_with("foreach ")
            || lc.starts_with("while ")
            || lc.starts_with("switch ")
            || lc.starts_with("try ")
            || lc.starts_with("catch ")
            || lc.starts_with("function ")
            || lc.starts_with("param(")
            || lc.starts_with("do ")
    });

    if looks_like_script {
        return vec![normalized.trim().to_string()];
    }

    // Merge lines ending with `&&` so multi-line `a &&\nb` chains split cleanly too.
    let mut logical_lines: Vec<String> = Vec::new();
    for line in lines {
        if let Some(prev) = logical_lines.last_mut() {
            if prev.ends_with("&&") {
                prev.push(' ');
                prev.push_str(line);
                continue;
            }
        }
        logical_lines.push(line.to_string());
    }

    logical_lines
        .into_iter()
        .flat_map(|line| crate::core::runner::split_top_level_and_chains(&line))
        .collect()
}

pub(super) fn format_command_exit(
    exit_code: Option<i32>,
    success: bool,
    timed_out: bool,
    cancelled: bool,
    duration_ms: u64,
) -> (String, TerminalLineKind, bool) {
    let dur = if duration_ms >= 1_000 {
        format!("{:.2} s", duration_ms as f64 / 1000.0)
    } else {
        format!("{duration_ms} ms")
    };
    if cancelled {
        (
            format!("[CANCELLED] Stopped after {dur}"),
            TerminalLineKind::Error,
            true,
        )
    } else if timed_out {
        (
            format!("[TIMEOUT] Timed out after {dur}"),
            TerminalLineKind::Error,
            true,
        )
    } else if success {
        (
            format!("[OK] Exit 0 — completed in {dur}"),
            TerminalLineKind::Success,
            false,
        )
    } else {
        (
            format!(
                "[FAIL] Exit {} — failed in {dur}",
                exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".into())
            ),
            TerminalLineKind::Error,
            true,
        )
    }
}

// Native focus & taskbar flash helpers extracted to `src/ui/win32_focus.rs`.
