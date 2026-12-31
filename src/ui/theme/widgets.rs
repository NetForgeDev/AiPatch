use crate::config::{AccentPreset, ThemePreset};
use crate::ui::theme::{attach_text_context_menu, FluentPalette};
use eframe::egui::{self, Color32, CornerRadius, Stroke, StrokeKind, Vec2};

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

/// Measures exact outer width of a button using the active font and spacing (eliminates magic widths).
pub fn button_width(ui: &mut egui::Ui, label: &str, strong: bool) -> f32 {
    let mut rt = egui::RichText::new(label);
    if strong {
        rt = rt.strong();
    }
    let galley = egui::WidgetText::from(rt).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Button,
    );
    galley.size().x + ui.spacing().button_padding.x * 2.0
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

            changed |= numeric_text_edit(ui, id_salt, value, min_v, max_v, 58.0);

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

/// Reusable buffered numeric text input (prevents clamping multi-digit numbers mid-typing).
pub fn numeric_text_edit(
    ui: &mut egui::Ui,
    id_salt: &str,
    value: &mut u64,
    min_v: u64,
    max_v: u64,
    width: f32,
) -> bool {
    let mut changed = false;
    let edit_id = ui.make_persistent_id(format!("num_edit_{id_salt}"));
    let mut buf = ui
        .data_mut(|d| d.get_temp::<String>(edit_id))
        .unwrap_or_else(|| value.to_string());

    let resp = ui.add(
        egui::TextEdit::singleline(&mut buf)
            .id(edit_id)
            .font(egui::TextStyle::Monospace)
            .horizontal_align(egui::Align::Center)
            .desired_width(width),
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

/// Atomic Windows 11 Fluent tri-state rounded-square checkbox (Unchecked / Partial / Checked).
pub fn fluent_tristate_checkbox(
    ui: &mut egui::Ui,
    state: CheckState,
    text: impl Into<egui::WidgetText>,
    p: &FluentPalette,
) -> bool {
    checkbox_impl(ui, state, text, p).clicked()
}

/// Atomic Windows 11 Fluent Design 2 rounded-square checkbox (wraps cleanly inside `horizontal_wrapped`).
pub fn fluent_checkbox(
    ui: &mut egui::Ui,
    checked: &mut bool,
    text: impl Into<egui::WidgetText>,
    p: &FluentPalette,
) -> egui::Response {
    let state = if *checked {
        CheckState::Checked
    } else {
        CheckState::Unchecked
    };
    let mut resp = checkbox_impl(ui, state, text, p);
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    resp
}

fn checkbox_impl(
    ui: &mut egui::Ui,
    state: CheckState,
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

    let (full_rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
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
        match state {
            CheckState::Checked | CheckState::Partial => {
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
                ui.painter().rect_filled(box_rect, radius, p.control_bg);
                let border_col = if hovered { p.accent } else { p.control_border };
                ui.painter().rect_stroke(
                    box_rect,
                    radius,
                    Stroke::new(1.5_f32, border_col),
                    StrokeKind::Inside,
                );
            }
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
