use crate::config::{AccentPreset, ThemePreset};
use eframe::egui::{self, Color32, CornerRadius, Margin, Stroke, Vec2};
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

/// Shared semantic color mapping for patch operation badges (DRY across Patch & History tabs).
pub fn op_badge_colors(badge: &str, p: &FluentPalette) -> (Color32, Color32) {
    match badge {
        "NEW" => (p.success, p.success_bg),
        "EDIT" | "GET" | "ZIP" | "UNZIP" | "PACK" => (p.info, p.info_bg),
        "DEL" => (p.danger, p.danger_bg),
        _ => (p.warning, p.warning_bg),
    }
}
