use crate::ui::theme::{badge, primary_button, FluentPalette};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, Stroke, Vec2};

pub fn fluent_card(p: &FluentPalette) -> Frame {
    Frame::new()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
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
