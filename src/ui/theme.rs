use crate::config::{AccentPreset, ThemePreset};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, Stroke, StrokeKind, Vec2};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct FluentPalette {
    pub canvas_bg: Color32,
    pub sidebar_bg: Color32,
    pub card_bg: Color32,
    pub card_border: Color32,
    pub control_bg: Color32,
    pub control_border: Color32,
    pub surface_hover: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    pub success_bg: Color32,
    pub danger: Color32,
    pub danger_bg: Color32,
    pub warning: Color32,
    pub warning_bg: Color32,
    pub info: Color32,
    pub info_bg: Color32,
}

pub fn accent_rgb(preset: AccentPreset, dark: bool) -> (Color32, Color32) {
    // Returns (primary accent color, contrasting foreground text color)
    if dark {
        let c = match preset {
            AccentPreset::Blue => Color32::from_rgb(96, 205, 255),
            AccentPreset::Emerald => Color32::from_rgb(76, 205, 138),
            AccentPreset::Purple => Color32::from_rgb(180, 145, 255),
            AccentPreset::Orange => Color32::from_rgb(255, 162, 76),
            AccentPreset::Rose => Color32::from_rgb(255, 132, 186),
            AccentPreset::Crimson => Color32::from_rgb(255, 118, 128),
            AccentPreset::Teal => Color32::from_rgb(64, 224, 208),
        };
        (c, Color32::from_rgb(14, 18, 22))
    } else {
        let c = match preset {
            AccentPreset::Blue => Color32::from_rgb(0, 103, 192),
            AccentPreset::Emerald => Color32::from_rgb(16, 124, 65),
            AccentPreset::Purple => Color32::from_rgb(116, 77, 169),
            AccentPreset::Orange => Color32::from_rgb(209, 73, 0),
            AccentPreset::Rose => Color32::from_rgb(194, 57, 179),
            AccentPreset::Crimson => Color32::from_rgb(196, 43, 28),
            AccentPreset::Teal => Color32::from_rgb(0, 130, 114),
        };
        (c, Color32::WHITE)
    }
}

impl FluentPalette {
    pub fn for_theme_preset(theme: ThemePreset, preset: AccentPreset) -> Self {
        let dark = theme.is_dark();
        let (accent, accent_text) = accent_rgb(preset, dark);
        let accent_soft = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 30);

        // (canvas, sidebar, card, card_border, ctrl, ctrl_border, hover, text_primary, text_secondary)
        let (
            canvas_bg,
            sidebar_bg,
            card_bg,
            card_border,
            control_bg,
            control_border,
            surface_hover,
            text_primary,
            text_secondary,
        ) = match theme {
            ThemePreset::FluentDark => (
                Color32::from_rgb(32, 32, 32),
                Color32::from_rgb(24, 24, 24),
                Color32::from_rgb(43, 43, 43),
                Color32::from_rgb(60, 60, 60),
                Color32::from_rgb(58, 58, 58),
                Color32::from_rgb(86, 86, 86),
                Color32::from_rgb(68, 68, 68),
                Color32::from_rgb(245, 245, 245),
                Color32::from_rgb(172, 172, 172),
            ),
            ThemePreset::Midnight => (
                Color32::from_rgb(13, 17, 23),
                Color32::from_rgb(9, 13, 19),
                Color32::from_rgb(22, 27, 34),
                Color32::from_rgb(48, 54, 61),
                Color32::from_rgb(33, 38, 45),
                Color32::from_rgb(62, 70, 79),
                Color32::from_rgb(42, 49, 58),
                Color32::from_rgb(230, 237, 243),
                Color32::from_rgb(139, 148, 158),
            ),
            ThemePreset::TokyoNight => (
                Color32::from_rgb(26, 27, 38),
                Color32::from_rgb(22, 22, 30),
                Color32::from_rgb(36, 40, 59),
                Color32::from_rgb(59, 66, 97),
                Color32::from_rgb(47, 51, 77),
                Color32::from_rgb(74, 82, 118),
                Color32::from_rgb(56, 62, 92),
                Color32::from_rgb(220, 226, 245),
                Color32::from_rgb(154, 165, 206),
            ),
            ThemePreset::Catppuccin => (
                Color32::from_rgb(30, 30, 46),
                Color32::from_rgb(24, 24, 37),
                Color32::from_rgb(42, 43, 61),
                Color32::from_rgb(69, 71, 90),
                Color32::from_rgb(49, 50, 68),
                Color32::from_rgb(88, 91, 112),
                Color32::from_rgb(62, 64, 86),
                Color32::from_rgb(205, 214, 244),
                Color32::from_rgb(166, 173, 200),
            ),
            ThemePreset::Nord => (
                Color32::from_rgb(46, 52, 64),
                Color32::from_rgb(36, 41, 51),
                Color32::from_rgb(59, 66, 82),
                Color32::from_rgb(76, 86, 106),
                Color32::from_rgb(67, 76, 94),
                Color32::from_rgb(94, 106, 128),
                Color32::from_rgb(78, 88, 108),
                Color32::from_rgb(236, 239, 244),
                Color32::from_rgb(180, 190, 206),
            ),
            ThemePreset::Oled => (
                Color32::from_rgb(0, 0, 0),
                Color32::from_rgb(10, 10, 10),
                Color32::from_rgb(18, 18, 18),
                Color32::from_rgb(42, 42, 42),
                Color32::from_rgb(28, 28, 28),
                Color32::from_rgb(58, 58, 58),
                Color32::from_rgb(38, 38, 38),
                Color32::from_rgb(245, 245, 245),
                Color32::from_rgb(160, 160, 160),
            ),
            ThemePreset::FluentLight => (
                Color32::from_rgb(243, 243, 243),
                Color32::from_rgb(235, 235, 235),
                Color32::from_rgb(255, 255, 255),
                Color32::from_rgb(224, 224, 224),
                Color32::from_rgb(236, 236, 236),
                Color32::from_rgb(186, 186, 186),
                Color32::from_rgb(228, 228, 228),
                Color32::from_rgb(24, 24, 24),
                Color32::from_rgb(96, 96, 96),
            ),
            ThemePreset::WarmPaper => (
                Color32::from_rgb(245, 240, 230),
                Color32::from_rgb(235, 227, 213),
                Color32::from_rgb(252, 249, 242),
                Color32::from_rgb(218, 207, 188),
                Color32::from_rgb(238, 231, 218),
                Color32::from_rgb(186, 174, 152),
                Color32::from_rgb(228, 219, 203),
                Color32::from_rgb(48, 42, 34),
                Color32::from_rgb(112, 100, 84),
            ),
            ThemePreset::NordSnow => (
                Color32::from_rgb(236, 239, 244),
                Color32::from_rgb(224, 229, 237),
                Color32::from_rgb(248, 250, 252),
                Color32::from_rgb(206, 214, 226),
                Color32::from_rgb(229, 233, 240),
                Color32::from_rgb(178, 188, 204),
                Color32::from_rgb(218, 224, 235),
                Color32::from_rgb(46, 52, 64),
                Color32::from_rgb(92, 102, 120),
            ),
        };

        let (success, success_bg, danger, danger_bg, warning, warning_bg) = if dark {
            (
                Color32::from_rgb(108, 203, 95),
                Color32::from_rgba_unmultiplied(108, 203, 95, 32),
                Color32::from_rgb(255, 138, 148),
                Color32::from_rgba_unmultiplied(255, 110, 120, 34),
                Color32::from_rgb(252, 210, 64),
                Color32::from_rgba_unmultiplied(252, 210, 64, 28),
            )
        } else {
            (
                Color32::from_rgb(15, 123, 15),
                Color32::from_rgba_unmultiplied(15, 123, 15, 26),
                Color32::from_rgb(196, 43, 28),
                Color32::from_rgba_unmultiplied(196, 43, 28, 26),
                Color32::from_rgb(157, 93, 0),
                Color32::from_rgba_unmultiplied(157, 93, 0, 26),
            )
        };

        Self {
            canvas_bg,
            sidebar_bg,
            card_bg,
            card_border,
            control_bg,
            control_border,
            surface_hover,
            text_primary,
            text_secondary,
            accent,
            accent_soft,
            accent_text,
            success,
            success_bg,
            danger,
            danger_bg,
            warning,
            warning_bg,
            info: accent,
            info_bg: accent_soft,
        }
    }
}

/// Loads native system UI & monospace fonts on Windows, macOS, and Linux.
pub fn setup_native_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    let ui_font_candidates = [
        // Windows
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        // macOS
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/Library/Fonts/Arial.ttf",
        // Linux
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ];
    for path in ui_font_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "sys_ui".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                fam.insert(0, "sys_ui".to_owned());
            }
            break;
        }
    }

    let mono_font_candidates = [
        // Windows
        r"C:\Windows\Fonts\CascadiaMono.ttf",
        r"C:\Windows\Fonts\consola.ttf",
        // macOS
        "/System/Library/Fonts/Supplemental/Courier New.ttf",
        "/Library/Fonts/SFMono-Regular.otf",
        // Linux
        "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
    ];
    for path in mono_font_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "sys_mono".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                fam.insert(0, "sys_mono".to_owned());
            }
            break;
        }
    }

    ctx.set_fonts(fonts);
}

/// Applies Windows 11 Fluent Design 2 styling with the selected theme and accent color
pub fn apply_fluent_style(ctx: &egui::Context, theme: ThemePreset, preset: AccentPreset) {
    let dark = theme.is_dark();
    let p = FluentPalette::for_theme_preset(theme, preset);
    let mut style = (*ctx.style()).clone();

    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    style.visuals.panel_fill = p.canvas_bg;
    style.visuals.window_fill = p.card_bg;
    style.visuals.extreme_bg_color = p.sidebar_bg;
    style.visuals.faint_bg_color = p.surface_hover;
    style.visuals.slider_trailing_fill = true;

    style.visuals.selection.bg_fill = p.accent;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, p.accent_text);

    style.visuals.widgets.noninteractive.bg_fill = p.card_bg;
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.card_border);
    style.visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    style.visuals.widgets.inactive.bg_fill = p.control_bg;
    style.visuals.widgets.inactive.weak_bg_fill = p.control_bg;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.control_border);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    style.visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    style.visuals.widgets.hovered.bg_fill = p.surface_hover;
    style.visuals.widgets.hovered.weak_bg_fill = p.surface_hover;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    style.visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    style.visuals.widgets.active.bg_fill = p.surface_hover;
    style.visuals.widgets.active.weak_bg_fill = p.surface_hover;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    style.visuals.widgets.active.corner_radius = CornerRadius::same(6);

    style.visuals.widgets.open.bg_fill = p.surface_hover;
    style.visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    style.visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent);

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.window_margin = Margin::same(14);
    style.spacing.slider_width = 190.0;

    ctx.set_style(style);
}

pub fn fluent_card(p: &FluentPalette) -> Frame {
    Frame::new()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
}

pub fn primary_button(text: &str, p: &FluentPalette) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(text.to_string())
            .color(p.accent_text)
            .strong(),
    )
    .fill(p.accent)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(6))
}

/// Shared semantic danger action button (Stop / Cancel / Delete / Reset).
pub fn danger_button(text: &str, p: &FluentPalette) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(text.to_string())
            .color(p.danger)
            .strong(),
    )
    .fill(p.danger_bg)
    .stroke(Stroke::new(1.0_f32, p.danger))
    .corner_radius(CornerRadius::same(6))
}

/// Compact 21px toolbar button with balanced vertical padding so descenders (`p`, `g`, `y`) never clip.
pub fn compact_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::new(8.0, 2.5);
        ui.add_enabled(
            enabled,
            egui::Button::new(egui::RichText::new(text).size(11.5))
                .corner_radius(CornerRadius::same(5))
                .min_size(Vec2::new(0.0, 21.0)),
        )
    })
    .inner
}

/// Shared selectable pill/tab button used across History and filter bars.
pub fn pill_button(text: &str, active: bool, p: &FluentPalette) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(text.to_string())
            .color(if active {
                p.accent_text
            } else {
                p.text_primary
            })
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipAction {
    None,
    Clicked,
    Removed,
}

/// Atomic Fluent pill chip with a clickable label and an integrated vector `×` remove icon.
pub fn action_chip(
    ui: &mut egui::Ui,
    label: &str,
    click_tip: &str,
    remove_tip: &str,
    p: &FluentPalette,
) -> ChipAction {
    pill_chip_impl(ui, label, click_tip, remove_tip, true, p)
}

/// Compact Fluent removable pill chip (only the integrated `×` zone acts as a remove button).
pub fn removable_chip(ui: &mut egui::Ui, label: &str, remove_tip: &str, p: &FluentPalette) -> bool {
    matches!(
        pill_chip_impl(ui, label, "", remove_tip, false, p),
        ChipAction::Removed
    )
}

fn pill_chip_impl(
    ui: &mut egui::Ui,
    label: &str,
    click_tip: &str,
    remove_tip: &str,
    body_clickable: bool,
    p: &FluentPalette,
) -> ChipAction {
    let font_size = if body_clickable { 12.0 } else { 11.0 };
    let height = if body_clickable { 24.0 } else { 21.0 };
    let radius_val: u8 = if body_clickable { 12 } else { 10 };
    let rm_w = if body_clickable { 22.0 } else { 20.0 };
    let pad_l = if body_clickable { 10.0 } else { 9.0 };
    let pad_r = if body_clickable { 8.0 } else { 7.0 };

    let font_id = egui::FontId::monospace(font_size);
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font_id, p.text_primary));
    let total_w = (pad_l + galley.size().x + pad_r + rm_w).max(46.0);

    let (full_rect, resp) =
        ui.allocate_exact_size(Vec2::new(total_w, height), egui::Sense::click());
    let rm_rect = egui::Rect::from_min_max(
        egui::pos2(full_rect.right() - rm_w, full_rect.top()),
        full_rect.max,
    );

    let pointer_pos = ui.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()));
    let rm_hovered = resp.hovered() && pointer_pos.is_some_and(|pt| rm_rect.contains(pt));
    let body_hovered = body_clickable && resp.hovered() && !rm_hovered;

    if rm_hovered || body_hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(full_rect) {
        let bg = if body_hovered {
            p.surface_hover
        } else {
            p.control_bg
        };
        let border = if rm_hovered {
            p.danger
        } else if body_hovered {
            p.accent
        } else {
            p.control_border
        };
        ui.painter().rect(
            full_rect,
            CornerRadius::same(radius_val),
            bg,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        let div_x = rm_rect.left();
        ui.painter().line_segment(
            [
                egui::pos2(div_x, full_rect.top() + 4.5),
                egui::pos2(div_x, full_rect.bottom() - 4.5),
            ],
            Stroke::new(1.0_f32, p.card_border),
        );

        if rm_hovered {
            ui.painter().rect(
                rm_rect.shrink2(Vec2::new(1.5, 1.5)),
                CornerRadius {
                    nw: 0,
                    sw: 0,
                    ne: radius_val.saturating_sub(2),
                    se: radius_val.saturating_sub(2),
                },
                p.danger_bg,
                Stroke::NONE,
                StrokeKind::Inside,
            );
        }

        let text_pos = egui::pos2(
            full_rect.left() + pad_l,
            full_rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(text_pos, galley, p.text_primary);

        let c = rm_rect.center();
        let r = if body_clickable { 3.2 } else { 2.8 };
        let x_col = if rm_hovered {
            p.danger
        } else {
            p.text_secondary
        };
        let x_st = Stroke::new(1.35_f32, x_col);
        ui.painter().line_segment(
            [egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)],
            x_st,
        );
        ui.painter().line_segment(
            [egui::pos2(c.x + r, c.y - r), egui::pos2(c.x - r, c.y + r)],
            x_st,
        );
    }

    let resp = if rm_hovered {
        resp.on_hover_text(remove_tip)
    } else if !click_tip.is_empty() {
        resp.on_hover_text(click_tip)
    } else {
        resp
    };
    if !resp.clicked() {
        ChipAction::None
    } else if rm_hovered {
        ChipAction::Removed
    } else if body_clickable {
        ChipAction::Clicked
    } else {
        ChipAction::None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TabBtnKind {
    Normal,
    Primary,
}

pub struct TabBtn<'a> {
    pub label: &'a str,
    pub kind: TabBtnKind,
    pub enabled: bool,
    pub tooltip: Option<&'a str>,
}

impl<'a> TabBtn<'a> {
    pub fn normal(label: &'a str) -> Self {
        Self {
            label,
            kind: TabBtnKind::Normal,
            enabled: true,
            tooltip: None,
        }
    }

    pub fn primary(label: &'a str) -> Self {
        Self {
            label,
            kind: TabBtnKind::Primary,
            enabled: true,
            tooltip: None,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn tooltip(mut self, tooltip: &'a str) -> Self {
        self.tooltip = Some(tooltip);
        self
    }
}

fn render_tab_btn(ui: &mut egui::Ui, act: &TabBtn<'_>, p: &FluentPalette) -> bool {
    let btn = match act.kind {
        TabBtnKind::Normal => egui::Button::new(act.label),
        TabBtnKind::Primary => primary_button(act.label, p),
    };
    let mut resp = ui.add_enabled(act.enabled, btn);
    if let Some(tip) = act.tooltip {
        resp = resp.on_hover_text(tip).on_disabled_hover_text(tip);
    }
    resp.clicked()
}

/// Shared DRY responsive tab header (wide single row or wrapped narrow two-row layout).
pub fn responsive_tab_header(
    ui: &mut egui::Ui,
    title: &str,
    wide_threshold: f32,
    p: &FluentPalette,
    render_status: impl FnOnce(&mut egui::Ui),
    render_toggles: impl FnOnce(&mut egui::Ui),
    actions: &[TabBtn<'_>],
) -> Option<usize> {
    let mut clicked = None;
    if ui.available_width() >= wide_threshold {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(title).size(20.0).strong());
            render_status(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (idx, act) in actions.iter().enumerate().rev() {
                    if render_tab_btn(ui, act, p) {
                        clicked = Some(idx);
                    }
                }
                render_toggles(ui);
            });
        });
    } else {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(title).size(20.0).strong());
            render_status(ui);
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            render_toggles(ui);
            for (idx, act) in actions.iter().enumerate() {
                if render_tab_btn(ui, act, p) {
                    clicked = Some(idx);
                }
            }
        });
    }
    clicked
}

/// Shared Fluent Design 2 centered modal window container.
pub fn fluent_modal<R>(
    ctx: &egui::Context,
    title: &str,
    border: Color32,
    size: [f32; 2],
    p: &FluentPalette,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) {
    // Keep width fixed while allowing vertical growth so multi-line warnings never clip footer buttons.
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .default_size(size)
        .min_width(size[0])
        .max_width(size[0])
        .frame(
            Frame::new()
                .fill(p.card_bg)
                .stroke(Stroke::new(1.5_f32, border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(18)),
        )
        .show(ctx, add_contents);
}

/// Atomic single-line badge so `horizontal_wrapped` moves the whole badge instead of wrapping characters vertically.
pub fn badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    let galley = egui::WidgetText::from(egui::RichText::new(text).color(fg).strong().size(11.0))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
    let pad_x = 7.0;
    let pad_y = 2.5;
    let desired = Vec2::new(galley.size().x + pad_x * 2.0, galley.size().y + pad_y * 2.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
        let pos = egui::pos2(rect.left() + pad_x, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(pos, galley, fg);
    }
}

/// Atomic `[BADGE target]` pill for History cards so a badge never wraps vertically or detaches from its path.
pub fn op_tag(
    ui: &mut egui::Ui,
    badge_text: &str,
    target: &str,
    fg: Color32,
    bg: Color32,
    p: &FluentPalette,
) {
    let badge_galley = egui::WidgetText::from(
        egui::RichText::new(badge_text)
            .color(fg)
            .strong()
            .size(11.0),
    )
    .into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let badge_pad_x = 6.5;
    let badge_w = badge_galley.size().x + badge_pad_x * 2.0;

    let single_line = target.replace("\r\n", " ").replace('\n', " ");
    let max_chars = 54;
    let truncated = single_line.chars().count() > max_chars;
    let display_target = if truncated {
        format!(
            "{}…",
            single_line.chars().take(max_chars - 1).collect::<String>()
        )
    } else {
        single_line
    };
    let target_galley = egui::WidgetText::from(
        egui::RichText::new(&display_target)
            .monospace()
            .strong()
            .size(12.0)
            .color(p.text_primary),
    )
    .into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Monospace,
    );

    let inner_gap = 7.0;
    let outer_pad_r = 8.0;
    let height = badge_galley.size().y.max(target_galley.size().y) + 6.0;
    let desired_w = badge_w + inner_gap + target_galley.size().x + outer_pad_r;
    // Clamp against the container's full width (not remaining row width) so wrapped rows move the whole pill down.
    let max_pill_w = ui.max_rect().width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(desired_w.min(max_pill_w), height),
        egui::Sense::hover(),
    );

    if ui.is_rect_visible(rect) {
        ui.painter().rect(
            rect,
            CornerRadius::same(5),
            p.canvas_bg,
            Stroke::new(1.0_f32, p.card_border),
            StrokeKind::Inside,
        );
        let badge_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 1.0, rect.top() + 1.0),
            egui::pos2(rect.left() + badge_w + 1.0, rect.bottom() - 1.0),
        );
        ui.painter().rect_filled(
            badge_rect,
            CornerRadius {
                nw: 4,
                sw: 4,
                ne: 0,
                se: 0,
            },
            bg,
        );
        let b_pos = egui::pos2(
            badge_rect.center().x - badge_galley.size().x * 0.5,
            rect.center().y - badge_galley.size().y * 0.5,
        );
        ui.painter().galley(b_pos, badge_galley, fg);

        let text_clip = egui::Rect::from_min_max(
            egui::pos2(badge_rect.right() + 2.0, rect.top()),
            egui::pos2(rect.right() - 4.0, rect.bottom()),
        );
        let t_pos = egui::pos2(
            badge_rect.right() + inner_gap,
            rect.center().y - target_galley.size().y * 0.5,
        );
        ui.painter()
            .with_clip_rect(text_clip)
            .galley(t_pos, target_galley, p.text_primary);
    }

    if truncated {
        resp.on_hover_text(target);
    }
}

/// Shared semantic color mapping for patch operation badges (DRY across Patch & History tabs).
pub fn op_badge_colors(badge: &str, p: &FluentPalette) -> (Color32, Color32) {
    match badge {
        "NEW" => (p.success, p.success_bg),
        "EDIT" | "GET" | "ZIP" | "UNZIP" | "PACK" => (p.info, p.info_bg),
        "DEL" => (p.danger, p.danger_bg),
        _ => (p.warning, p.warning_bg),
    }
}

/// Records text copied internally from an AiPatch TextEdit so Clipboard Auto-Watch ignores it.
pub fn record_internal_copy(ctx: &egui::Context, text: &str) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("internal_clipboard_copy"), text.to_string()));
}

pub fn take_internal_copy(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| {
        let id = egui::Id::new("internal_clipboard_copy");
        let val = d.get_temp::<String>(id);
        if val.is_some() {
            d.remove::<String>(id);
        }
        val
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BannerActionStyle {
    Normal,
    Primary,
    Danger,
}

pub struct BannerAction<'a> {
    pub label: &'a str,
    pub style: BannerActionStyle,
    pub tooltip: Option<&'a str>,
}

impl<'a> BannerAction<'a> {
    pub fn normal(label: &'a str) -> Self {
        Self {
            label,
            style: BannerActionStyle::Normal,
            tooltip: None,
        }
    }

    pub fn primary(label: &'a str) -> Self {
        Self {
            label,
            style: BannerActionStyle::Primary,
            tooltip: None,
        }
    }

    pub fn danger(label: &'a str) -> Self {
        Self {
            label,
            style: BannerActionStyle::Danger,
            tooltip: None,
        }
    }
}

fn render_banner_button(ui: &mut egui::Ui, act: &BannerAction<'_>, p: &FluentPalette) -> bool {
    let btn = match act.style {
        BannerActionStyle::Normal => egui::Button::new(act.label),
        BannerActionStyle::Primary => primary_button(act.label, p),
        BannerActionStyle::Danger => {
            egui::Button::new(egui::RichText::new(act.label).color(p.danger).strong())
                .fill(p.danger_bg)
                .stroke(Stroke::new(1.0_f32, p.danger))
                .corner_radius(CornerRadius::same(6))
        }
    };
    let resp = ui.add(btn);
    if let Some(tip) = act.tooltip {
        resp.on_hover_text(tip).clicked()
    } else {
        resp.clicked()
    }
}

fn render_badge_and_wrapped_msg(
    ui: &mut egui::Ui,
    max_w: f32,
    badge_info: Option<(&str, Color32, Color32)>,
    message: &str,
    message_color: Color32,
) {
    ui.allocate_ui_with_layout(
        Vec2::new(max_w, 0.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_max_width(max_w);
            if let Some((b_txt, b_fg, b_bg)) = badge_info {
                badge(ui, b_txt, b_fg, b_bg);
            }
            let text_w = ui.available_width().max(60.0);
            ui.vertical(|ui| {
                ui.set_max_width(text_w);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(message)
                            .color(message_color)
                            .size(12.0)
                            .strong(),
                    )
                    .wrap(),
                );
            });
        },
    );
}

/// Shared DRY responsive banner with optional badge, cleanly wrapped text, and overflow-safe action buttons.
/// Returns the 0-based index of the clicked action button, if any.
#[allow(clippy::too_many_arguments)]
pub fn fluent_action_banner(
    ui: &mut egui::Ui,
    bg: Color32,
    border: Color32,
    badge_info: Option<(&str, Color32, Color32)>,
    message: &str,
    message_color: Color32,
    actions: &[BannerAction<'_>],
    p: &FluentPalette,
) -> Option<usize> {
    let mut clicked = None;
    let avail_w = ui.available_width().max(140.0);

    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let inner_w = (avail_w - 24.0).max(110.0);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);

            let mut buttons_w = 0.0_f32;
            for (i, act) in actions.iter().enumerate() {
                let gal = ui.fonts_mut(|f| {
                    f.layout_no_wrap(
                        act.label.to_string(),
                        egui::FontId::proportional(13.0),
                        p.text_primary,
                    )
                });
                buttons_w += gal.size().x + ui.spacing().button_padding.x * 2.0 + 6.0;
                if i > 0 {
                    buttons_w += ui.spacing().item_spacing.x;
                }
            }
            let badge_w = badge_info
                .map(|(txt, _, _)| {
                    let gal = ui.fonts_mut(|f| {
                        f.layout_no_wrap(
                            txt.to_string(),
                            egui::FontId::proportional(11.0),
                            p.text_primary,
                        )
                    });
                    gal.size().x + 22.0
                })
                .unwrap_or(0.0);

            let text_space = inner_w - buttons_w - badge_w - 18.0;
            if actions.is_empty() || text_space >= 210.0 {
                let left_w = if actions.is_empty() {
                    inner_w
                } else {
                    (inner_w - buttons_w - 10.0).max(160.0)
                };
                ui.horizontal(|ui| {
                    render_badge_and_wrapped_msg(ui, left_w, badge_info, message, message_color);
                    if !actions.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for (idx, act) in actions.iter().enumerate().rev() {
                                if render_banner_button(ui, act, p) {
                                    clicked = Some(idx);
                                }
                            }
                        });
                    }
                });
            } else {
                render_badge_and_wrapped_msg(ui, inner_w, badge_info, message, message_color);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for (idx, act) in actions.iter().enumerate() {
                        if render_banner_button(ui, act, p) {
                            clicked = Some(idx);
                        }
                    }
                });
            }
        });

    clicked
}

pub fn fluent_toggle(ui: &mut egui::Ui, on: &mut bool, p: &FluentPalette) -> egui::Response {
    let desired_size = Vec2::new(40.0, 20.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }

    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = (rect.height() * 0.5) as u8;

        let bg_fill = if *on { p.accent } else { p.control_bg };
        let border = if *on {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, p.control_border)
        };

        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius), bg_fill);
        if border != Stroke::NONE {
            ui.painter()
                .rect_stroke(rect, CornerRadius::same(radius), border, StrokeKind::Inside);
        }

        let knob_radius = rect.height() * 0.34;
        let x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), how_on);
        let center = egui::pos2(x, rect.center().y);
        let knob_color = if *on { p.accent_text } else { p.text_primary };
        ui.painter().circle_filled(center, knob_radius, knob_color);
    }

    response
}

pub fn setting_toggle_row(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    value: &mut bool,
    p: &FluentPalette,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(title)
                    .color(p.text_primary)
                    .strong()
                    .size(13.5),
            );
            ui.label(
                egui::RichText::new(subtitle)
                    .color(p.text_secondary)
                    .size(11.5),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if fluent_toggle(ui, value, p).changed() {
                changed = true;
            }
        });
    });
    changed
}

/// Aligned numeric slider row paired with a directly editable text box (no drag cursor)
#[allow(clippy::too_many_arguments)]
pub fn setting_u64_slider_row(
    ui: &mut egui::Ui,
    id_salt: &str,
    title: &str,
    subtitle: &str,
    value: &mut u64,
    range: std::ops::RangeInclusive<u64>,
    step: Option<f64>,
    unit: &str,
    p: &FluentPalette,
) -> bool {
    let mut changed = false;
    let min_v = *range.start();
    let max_v = *range.end();

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(title)
                    .color(p.text_primary)
                    .strong()
                    .size(13.5),
            );
            ui.label(
                egui::RichText::new(subtitle)
                    .color(p.text_secondary)
                    .size(11.5),
            );
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Fixed-width unit label to keep all numeric boxes vertically aligned
            ui.allocate_ui_with_layout(
                Vec2::new(26.0, 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    if !unit.is_empty() {
                        ui.label(egui::RichText::new(unit).color(p.text_secondary).size(11.5));
                    }
                },
            );

            // Editable input with temporary buffer so multi-digit typing is not clamped mid-edit
            let edit_id = ui.make_persistent_id(format!("num_edit_{id_salt}"));
            let mut buf = ui
                .data_mut(|d| d.get_temp::<String>(edit_id))
                .unwrap_or_else(|| value.to_string());

            let resp = ui.add(
                egui::TextEdit::singleline(&mut buf)
                    .id(edit_id)
                    .font(egui::TextStyle::Monospace)
                    .horizontal_align(egui::Align::Center)
                    .desired_width(58.0),
            );

            let ctx_changed = attach_text_context_menu(&resp, &mut buf, true);
            let enter_pressed = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            if resp.lost_focus() || enter_pressed || ctx_changed {
                if let Ok(parsed) = buf.trim().parse::<u64>() {
                    let clamped = parsed.clamp(min_v, max_v);
                    if clamped != *value {
                        *value = clamped;
                        changed = true;
                    }
                }
                buf = value.to_string();
                if enter_pressed {
                    resp.surrender_focus();
                }
            } else if !resp.has_focus() {
                buf = value.to_string();
            }

            ui.data_mut(|d| d.insert_temp(edit_id, buf));

            ui.add_space(6.0);

            let mut slider = egui::Slider::new(value, range).show_value(false);
            if let Some(s) = step {
                slider = slider.step_by(s);
            }
            if ui.add(slider).changed() {
                changed = true;
            }
        });
    });

    changed
}

/// Percentage slider row for UI Scale (user can type values like 100 or 115)
pub fn setting_percent_slider_row(
    ui: &mut egui::Ui,
    id_salt: &str,
    title: &str,
    subtitle: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    p: &FluentPalette,
) -> bool {
    let min_pct = (*range.start() * 100.0).round() as u64;
    let max_pct = (*range.end() * 100.0).round() as u64;
    let mut pct = (*value * 100.0).round() as u64;

    if setting_u64_slider_row(
        ui,
        id_salt,
        title,
        subtitle,
        &mut pct,
        min_pct..=max_pct,
        Some(5.0),
        "%",
        p,
    ) {
        *value = (pct as f32) / 100.0;
        return true;
    }
    false
}

/// Compact minimalist two-tone swatch tile for selecting a surface `ThemePreset` on a single row.
pub fn theme_preset_card(
    ui: &mut egui::Ui,
    theme: ThemePreset,
    selected: bool,
    accent_preset: AccentPreset,
    p: &FluentPalette,
) -> bool {
    let preview = FluentPalette::for_theme_preset(theme, accent_preset);
    let desired = Vec2::new(36.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let radius = CornerRadius::same(5);
        ui.painter().rect_filled(rect, radius, preview.canvas_bg);

        let sb_rect =
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.left() + 11.0, rect.bottom()));
        ui.painter().rect_filled(
            sb_rect,
            CornerRadius {
                nw: 5,
                sw: 5,
                ne: 0,
                se: 0,
            },
            preview.sidebar_bg,
        );

        let dot_center = egui::pos2(rect.left() + 23.5, rect.center().y);
        ui.painter().circle_filled(dot_center, 3.2, preview.accent);

        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, preview.card_border),
            StrokeKind::Inside,
        );

        if selected {
            ui.painter().rect_stroke(
                rect.expand(2.0),
                CornerRadius::same(7),
                Stroke::new(2.0_f32, p.accent),
                StrokeKind::Outside,
            );
        } else if resp.hovered() {
            ui.painter().rect_stroke(
                rect.expand(1.5),
                CornerRadius::same(6),
                Stroke::new(1.2_f32, p.text_secondary),
                StrokeKind::Outside,
            );
        }
    }

    resp.on_hover_text(theme.label()).clicked()
}

/// Clickable circular Fluent accent color swatch
pub fn accent_swatch(
    ui: &mut egui::Ui,
    color: Color32,
    selected: bool,
    tooltip: &str,
    p: &FluentPalette,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let center = rect.center();
        if selected {
            ui.painter()
                .circle_stroke(center, 12.5, Stroke::new(2.0_f32, p.text_primary));
        } else if resp.hovered() {
            ui.painter()
                .circle_stroke(center, 12.5, Stroke::new(1.5_f32, p.text_secondary));
        }
        ui.painter().circle_filled(center, 9.0, color);
    }
    resp.on_hover_text(tooltip).clicked()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Unchecked,
    Partial,
    Checked,
}

/// Vector-painted expand/collapse triangle for folder tree rows
pub fn folder_arrow_button(ui: &mut egui::Ui, expanded: bool, p: &FluentPalette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), p.surface_hover);
        }
        let c = rect.center();
        let col = if resp.hovered() {
            p.text_primary
        } else {
            p.text_secondary
        };
        let pts = if expanded {
            vec![
                egui::pos2(c.x - 4.0, c.y - 2.0),
                egui::pos2(c.x + 4.0, c.y - 2.0),
                egui::pos2(c.x, c.y + 3.0),
            ]
        } else {
            vec![
                egui::pos2(c.x - 2.0, c.y - 4.0),
                egui::pos2(c.x + 3.0, c.y),
                egui::pos2(c.x - 2.0, c.y + 4.0),
            ]
        };
        ui.painter()
            .add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
    }
    resp.clicked()
}

/// Windows 11 Fluent tri-state rounded-square checkbox (Unchecked / Partial / Checked)
pub fn fluent_tristate_checkbox(
    ui: &mut egui::Ui,
    state: CheckState,
    text: impl Into<egui::WidgetText>,
    p: &FluentPalette,
) -> bool {
    let widget_text: egui::WidgetText = text.into();
    let has_label = !widget_text.text().is_empty();

    let inner = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        let (rect, box_resp) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::click());
        let mut hovered = box_resp.hovered();
        let mut clicked = box_resp.clicked();

        if has_label {
            let lbl_resp = ui.add(
                egui::Label::new(widget_text)
                    .selectable(false)
                    .sense(egui::Sense::click()),
            );
            hovered |= lbl_resp.hovered();
            clicked |= lbl_resp.clicked();
        }

        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if ui.is_rect_visible(rect) {
            let radius = CornerRadius::same(4);
            match state {
                CheckState::Checked | CheckState::Partial => {
                    ui.painter().rect_filled(rect, radius, p.accent);
                    if hovered {
                        ui.painter().rect_stroke(
                            rect,
                            radius,
                            Stroke::new(1.0_f32, p.text_primary),
                            StrokeKind::Outside,
                        );
                    }
                    let c = rect.center();
                    let mark_stroke = Stroke::new(2.0_f32, p.accent_text);
                    if state == CheckState::Checked {
                        ui.painter().line_segment(
                            [
                                egui::pos2(c.x - 4.2, c.y + 0.3),
                                egui::pos2(c.x - 1.1, c.y + 3.4),
                            ],
                            mark_stroke,
                        );
                        ui.painter().line_segment(
                            [
                                egui::pos2(c.x - 1.1, c.y + 3.4),
                                egui::pos2(c.x + 4.4, c.y - 3.1),
                            ],
                            mark_stroke,
                        );
                    } else {
                        ui.painter().line_segment(
                            [egui::pos2(c.x - 4.0, c.y), egui::pos2(c.x + 4.0, c.y)],
                            mark_stroke,
                        );
                    }
                }
                CheckState::Unchecked => {
                    ui.painter().rect_filled(rect, radius, p.control_bg);
                    let border_col = if hovered { p.accent } else { p.control_border };
                    ui.painter().rect_stroke(
                        rect,
                        radius,
                        Stroke::new(1.5_f32, border_col),
                        StrokeKind::Inside,
                    );
                }
            }
        }

        clicked
    });

    inner.inner
}

/// Atomic Windows 11 Fluent Design 2 rounded-square checkbox (wraps cleanly inside `horizontal_wrapped`).
pub fn fluent_checkbox(
    ui: &mut egui::Ui,
    checked: &mut bool,
    text: impl Into<egui::WidgetText>,
    p: &FluentPalette,
) -> egui::Response {
    let widget_text: egui::WidgetText = text.into();
    let has_label = !widget_text.text().is_empty();
    let galley = if has_label {
        Some(widget_text.into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        ))
    } else {
        None
    };

    let desired = match &galley {
        Some(g) => Vec2::new(18.0 + 7.0 + g.size().x, g.size().y.max(18.0)),
        None => Vec2::splat(18.0),
    };

    let (full_rect, mut resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(full_rect) {
        let box_rect = egui::Rect::from_center_size(
            egui::pos2(full_rect.left() + 9.0, full_rect.center().y),
            Vec2::splat(18.0),
        );
        let radius = CornerRadius::same(4);
        if *checked {
            ui.painter().rect_filled(box_rect, radius, p.accent);
            if hovered {
                ui.painter().rect_stroke(
                    box_rect,
                    radius,
                    Stroke::new(1.0_f32, p.text_primary),
                    StrokeKind::Outside,
                );
            }
            let c = box_rect.center();
            let check_stroke = Stroke::new(2.0_f32, p.accent_text);
            ui.painter().line_segment(
                [
                    egui::pos2(c.x - 4.2, c.y + 0.3),
                    egui::pos2(c.x - 1.1, c.y + 3.4),
                ],
                check_stroke,
            );
            ui.painter().line_segment(
                [
                    egui::pos2(c.x - 1.1, c.y + 3.4),
                    egui::pos2(c.x + 4.4, c.y - 3.1),
                ],
                check_stroke,
            );
        } else {
            ui.painter().rect_filled(box_rect, radius, p.control_bg);
            let border_col = if hovered { p.accent } else { p.control_border };
            ui.painter().rect_stroke(
                box_rect,
                radius,
                Stroke::new(1.5_f32, border_col),
                StrokeKind::Inside,
            );
        }

        if let Some(g) = galley {
            let text_pos = egui::pos2(
                box_rect.right() + 7.0,
                full_rect.center().y - g.size().y * 0.5,
            );
            ui.painter().galley(text_pos, g, p.text_primary);
        }
    }

    resp
}

/// Crisp vector-painted clear icon button for search inputs (zero font glyph issues)
pub fn icon_clear_button(ui: &mut egui::Ui, p: &FluentPalette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), p.surface_hover);
        }
        let c = rect.center();
        let r = 4.2;
        let col = if resp.hovered() {
            p.text_primary
        } else {
            p.text_secondary
        };
        let stroke = Stroke::new(1.5_f32, col);
        ui.painter().line_segment(
            [egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)],
            stroke,
        );
        ui.painter().line_segment(
            [egui::pos2(c.x + r, c.y - r), egui::pos2(c.x - r, c.y + r)],
            stroke,
        );
    }
    resp.on_hover_text("Clear search").clicked()
}

/// Crisp mathematically centered vector `+` button matching compact 22px inputs.
pub fn icon_add_button(ui: &mut egui::Ui, tooltip: &str, p: &FluentPalette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let bg = if resp.hovered() {
            p.surface_hover
        } else {
            p.control_bg
        };
        let border = if resp.hovered() {
            p.accent
        } else {
            p.control_border
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(5),
            bg,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let c = rect.center();
        let r = 4.2;
        let col = if resp.hovered() {
            p.accent
        } else {
            p.text_primary
        };
        let stroke = Stroke::new(1.5_f32, col);
        ui.painter()
            .line_segment([egui::pos2(c.x - r, c.y), egui::pos2(c.x + r, c.y)], stroke);
        ui.painter()
            .line_segment([egui::pos2(c.x, c.y - r), egui::pos2(c.x, c.y + r)], stroke);
    }
    resp.on_hover_text(tooltip).clicked()
}

/// Subtle vector-painted exclude/ignore icon button (circle with slash) for Context Pack rows
pub fn icon_ignore_button(ui: &mut egui::Ui, tooltip: &str, p: &FluentPalette) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), p.danger_bg);
        }
        let c = rect.center();
        let col = if resp.hovered() {
            p.danger
        } else {
            p.text_secondary.gamma_multiply(0.7)
        };
        let r = 4.8;
        ui.painter().circle_stroke(c, r, Stroke::new(1.3_f32, col));
        let d = r * 0.68;
        ui.painter().line_segment(
            [egui::pos2(c.x - d, c.y + d), egui::pos2(c.x + d, c.y - d)],
            Stroke::new(1.3_f32, col),
        );
    }
    resp.on_hover_text(tooltip).clicked()
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

/// Slices a string safely by 0-based character indices.
pub fn slice_by_char_range(s: &str, start_c: usize, end_c: usize) -> &str {
    let b0 = char_to_byte_idx(s, start_c);
    let b1 = char_to_byte_idx(s, end_c);
    &s[b0..b1]
}

/// Preserves a TextEdit's non-empty selection across right-click context-menu focus shifts.
pub fn read_preserved_selection(
    ctx: &egui::Context,
    resp: &egui::Response,
    text_char_len: usize,
) -> Option<(usize, usize)> {
    let mem_id = resp.id.with("ctx_saved_sel");
    let current = egui::text_edit::TextEditState::load(ctx, resp.id)
        .and_then(|s| s.cursor.char_range())
        .map(|r| {
            let [a, b] = r.sorted_cursors();
            (a.index.min(text_char_len), b.index.min(text_char_len))
        });

    if let Some((s, e)) = current {
        if e > s {
            ctx.data_mut(|d| d.insert_temp(mem_id, Some((s, e))));
            return Some((s, e));
        }
    }

    // Clear cached selection only on an explicit primary click without a drag selection
    if resp.clicked() {
        ctx.data_mut(|d| d.insert_temp::<Option<(usize, usize)>>(mem_id, None));
        return None;
    }

    ctx.data(|d| d.get_temp::<Option<(usize, usize)>>(mem_id).flatten())
        .map(|(s, e)| (s.min(text_char_len), e.min(text_char_len)))
        .filter(|(s, e)| e > s)
}

/// Keeps a preserved selection visibly highlighted inside a TextEdit while its context menu is open.
pub fn restore_text_selection_focus(ui: &mut egui::Ui, id: egui::Id, range: (usize, usize)) {
    let mut st = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
        egui::text::CCursor::new(range.0),
        egui::text::CCursor::new(range.1),
    )));
    st.store(ui.ctx(), id);
    ui.memory_mut(|m| m.request_focus(id));
}

/// Selects all text inside a TextEdit and focuses it.
pub fn select_all_in_text_edit(ui: &mut egui::Ui, id: egui::Id, text_char_len: usize) {
    restore_text_selection_focus(ui, id, (0, text_char_len));
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            id.with("ctx_saved_sel"),
            (text_char_len > 0).then_some((0, text_char_len)),
        );
    });
}

/// Attaches a standard Windows-style right-click menu (Cut, Copy, Paste, Select All, Clear) to any TextEdit.
/// Returns `true` if `text` was modified by Cut, Paste, or Clear.
fn clipboard_set_retry(ctx: &egui::Context, text: &str) {
    record_internal_copy(ctx, text);
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if cb.set_text(text.to_string()).is_ok() {
                return;
            }
        }
    }
    ctx.copy_text(text.to_string());
}

fn clipboard_get_retry() -> Option<String> {
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if let Ok(txt) = cb.get_text() {
                return Some(txt);
            }
        }
    }
    None
}

pub fn attach_text_context_menu(resp: &egui::Response, text: &mut String, editable: bool) -> bool {
    let mut modified = false;
    let total_chars = text.chars().count();
    let preserved_sel = read_preserved_selection(&resp.ctx, resp, total_chars);

    resp.context_menu(|ui| {
        ui.set_min_width(135.0);

        if let Some(range) = preserved_sel {
            restore_text_selection_focus(ui, resp.id, range);
        }

        let sel_range = egui::text_edit::TextEditState::load(ui.ctx(), resp.id)
            .and_then(|s| s.cursor.char_range());
        let (sel_start_c, sel_end_c) = preserved_sel.unwrap_or((0, 0));
        let has_selection = preserved_sel.is_some();

        if ui
            .add_enabled(editable && !text.is_empty(), egui::Button::new("Cut"))
            .clicked()
        {
            if has_selection {
                let b0 = char_to_byte_idx(text, sel_start_c);
                let b1 = char_to_byte_idx(text, sel_end_c);
                let copied = text[b0..b1].to_string();
                clipboard_set_retry(ui.ctx(), &copied);
                text.replace_range(b0..b1, "");
                if let Some(mut st) = egui::text_edit::TextEditState::load(ui.ctx(), resp.id) {
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(sel_start_c),
                    )));
                    st.store(ui.ctx(), resp.id);
                }
            } else {
                clipboard_set_retry(ui.ctx(), text);
                text.clear();
            }
            modified = true;
        }

        if ui
            .add_enabled(!text.is_empty(), egui::Button::new("Copy"))
            .clicked()
        {
            if has_selection {
                let b0 = char_to_byte_idx(text, sel_start_c);
                let b1 = char_to_byte_idx(text, sel_end_c);
                let copied = text[b0..b1].to_string();
                clipboard_set_retry(ui.ctx(), &copied);
            } else {
                clipboard_set_retry(ui.ctx(), text);
            }
        }

        if ui
            .add_enabled(editable, egui::Button::new("Paste"))
            .clicked()
        {
            if let Some(clip) = clipboard_get_retry() {
                if !clip.is_empty() {
                    let insert_chars = clip.chars().count();
                    let new_cursor_c = if let Some(r) = sel_range {
                        let [a, b] = r.sorted_cursors();
                        let b0 = char_to_byte_idx(text, a.index);
                        let b1 = char_to_byte_idx(text, b.index);
                        text.replace_range(b0..b1, &clip);
                        a.index + insert_chars
                    } else {
                        let base_c = text.chars().count();
                        text.push_str(&clip);
                        base_c + insert_chars
                    };
                    if let Some(mut st) = egui::text_edit::TextEditState::load(ui.ctx(), resp.id) {
                        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(new_cursor_c),
                        )));
                        st.store(ui.ctx(), resp.id);
                    }
                    modified = true;
                }
            }
        }

        ui.separator();

        if ui
            .add_enabled(!text.is_empty(), egui::Button::new("Select All"))
            .clicked()
        {
            select_all_in_text_edit(ui, resp.id, text.chars().count());
        }

        if ui
            .add_enabled(editable && !text.is_empty(), egui::Button::new("Clear"))
            .clicked()
        {
            text.clear();
            modified = true;
        }
    });

    modified
}
