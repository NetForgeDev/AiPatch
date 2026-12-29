use crate::ui::theme::FluentPalette;
use eframe::egui::Color32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalLineKind {
    Command,
    Stdout,
    Stderr,
    Success,
    Error,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsiColor {
    Default,
    Muted,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
}

#[derive(Debug, Clone)]
pub struct TerminalSpan {
    pub len: usize,
    pub color: AnsiColor,
}

#[derive(Debug, Clone)]
pub struct TerminalLogLine {
    pub text: String,
    pub kind: TerminalLineKind,
    pub spans: Vec<TerminalSpan>,
}

/// Strips ANSI CSI escape sequences so copied text stays clean while preserving color spans.
pub fn parse_ansi_line(input: &str) -> (String, Vec<TerminalSpan>) {
    if !input.contains('\x1b') {
        return (input.to_string(), Vec::new());
    }

    let mut clean = String::with_capacity(input.len());
    let mut spans: Vec<TerminalSpan> = Vec::new();
    let mut cur_color = AnsiColor::Default;
    let mut saw_color = false;

    let push_seg =
        |seg: &str, col: AnsiColor, clean: &mut String, spans: &mut Vec<TerminalSpan>| {
            if seg.is_empty() {
                return;
            }
            clean.push_str(seg);
            if let Some(last) = spans.last_mut() {
                if last.color == col {
                    last.len += seg.len();
                    return;
                }
            }
            spans.push(TerminalSpan {
                len: seg.len(),
                color: col,
            });
        };

    let mut parts = input.split('\x1b');
    if let Some(first) = parts.next() {
        push_seg(first, cur_color, &mut clean, &mut spans);
    }

    for part in parts {
        if let Some(csi) = part.strip_prefix('[') {
            if let Some(end_idx) = csi.bytes().position(|b| (0x40..=0x7E).contains(&b)) {
                let final_byte = csi.as_bytes()[end_idx];
                if final_byte == b'm' {
                    saw_color = true;
                    let params = &csi[..end_idx];
                    if params.is_empty() {
                        cur_color = AnsiColor::Default;
                    } else {
                        for code_str in params.split(';') {
                            match code_str.parse::<u16>().unwrap_or(0) {
                                0 | 39 | 37 | 97 => cur_color = AnsiColor::Default,
                                2 | 30 | 90 => cur_color = AnsiColor::Muted,
                                31 | 91 => cur_color = AnsiColor::Red,
                                32 | 92 => cur_color = AnsiColor::Green,
                                33 | 93 => cur_color = AnsiColor::Yellow,
                                34 | 94 => cur_color = AnsiColor::Blue,
                                35 | 95 => cur_color = AnsiColor::Magenta,
                                36 | 96 => cur_color = AnsiColor::Cyan,
                                _ => {}
                            }
                        }
                    }
                }
                push_seg(&csi[end_idx + 1..], cur_color, &mut clean, &mut spans);
                continue;
            }
        }
        push_seg(part, cur_color, &mut clean, &mut spans);
    }

    if !saw_color {
        spans.clear();
    }
    (clean, spans)
}

pub fn ansi_to_color(color: AnsiColor, dark: bool, p: &FluentPalette) -> Color32 {
    match color {
        AnsiColor::Default => p.text_primary,
        AnsiColor::Muted => p.text_secondary,
        AnsiColor::Red => p.danger,
        AnsiColor::Green => p.success,
        AnsiColor::Yellow => p.warning,
        AnsiColor::Blue => {
            if dark {
                Color32::from_rgb(108, 182, 255)
            } else {
                Color32::from_rgb(0, 102, 204)
            }
        }
        AnsiColor::Magenta => {
            if dark {
                Color32::from_rgb(210, 158, 255)
            } else {
                Color32::from_rgb(136, 46, 186)
            }
        }
        AnsiColor::Cyan => {
            if dark {
                Color32::from_rgb(86, 212, 221)
            } else {
                Color32::from_rgb(0, 128, 128)
            }
        }
    }
}

/// Highlights real errors, warnings, and build/test milestones on plain terminal lines.
pub fn classify_terminal_line_color(line: &str, p: &FluentPalette) -> Color32 {
    let t = line.trim_start();
    let lc = t.to_lowercase();
    if lc.starts_with("error:")
        || lc.starts_with("error[")
        || lc.starts_with("fatal:")
        || (lc.starts_with("thread '") && lc.contains("panicked at"))
        || lc.contains("test result: failed")
        || lc.starts_with("err!")
    {
        return p.danger;
    }
    if lc.starts_with("warning:")
        || lc.starts_with("warning[")
        || lc.starts_with("warn:")
        || lc.starts_with("hint:")
    {
        return p.warning;
    }
    if lc.starts_with("finished ")
        || lc.contains("test result: ok.")
        || lc.starts_with("compiling ")
        || lc.starts_with("running ")
    {
        return p.success;
    }
    p.text_primary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_strips_ansi_color_sequences() {
        let (clean, spans) = parse_ansi_line("\x1b[32mOK\x1b[0m done");
        assert_eq!(clean, "OK done");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].color, AnsiColor::Green);
        assert_eq!(spans[0].len, 2);
        assert_eq!(spans[1].color, AnsiColor::Default);
    }
}
