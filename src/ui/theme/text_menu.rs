use eframe::egui;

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
