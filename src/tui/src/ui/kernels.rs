//! THE KERNEL LIST's renderer (`kernels.tools`, #871): one tile per kernel, a narrow column
//! beside the agent list — this kernel first (the accent, `◆`), then each connected kernel
//! (its colour from its guid, its mark from its short guid). The list is the agent's: its
//! `reflect` carries `kernels` (`kern/kernels`), re-read when it publishes `tree_changed`.
//! The same shaping as its web renderer's `kernelRows` (`kern/kernels_renderer.js`).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use serde_json::Value;

use crate::theme;
use crate::ui::side::{rail_row_at, rail_y, tile_colour, TILE_H};

/// The column's width, its border included: a 5-cell tile, its left mark, a gap.
pub const KERNELS_W: u16 = 9;

/// One kernel as the column draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct KernelRow {
    pub guid: String,
    pub name: String,
    pub mark: String,
    pub here: bool,
    pub via: String,
}

/// A name's mark: the initials of its first two words, or its first two letters.
#[must_use]
pub fn mark_of(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let m: String = match words.as_slice() {
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
        [a] => a.chars().take(2).collect(),
        [] => "?".to_string(),
    };
    m.to_uppercase()
}

/// The rows of the agent's `kernels` (its reflect): this kernel first `{guid, name, here}`,
/// then each connected kernel `{guid, via}` by its short guid; a row with no guid is no kernel.
#[must_use]
pub fn rows(reflect: Option<&Value>) -> Vec<KernelRow> {
    let mut out: Vec<KernelRow> = Vec::new();
    for k in reflect.and_then(|r| r.get("kernels")).and_then(Value::as_array).into_iter().flatten() {
        let s = |f: &str| k.get(f).and_then(Value::as_str).unwrap_or_default().to_string();
        if k.get("here").and_then(Value::as_bool) == Some(true) {
            let name = Some(s("name")).filter(|n| !n.is_empty()).unwrap_or_else(|| "this kernel".to_string());
            out.insert(0, KernelRow { guid: s("guid"), mark: mark_of(&name), name, here: true, via: String::new() });
            continue;
        }
        let guid = s("guid");
        if guid.is_empty() {
            continue;
        }
        let name: String = guid.chars().take(6).collect();
        out.push(KernelRow { mark: mark_of(&name), name, guid, here: false, via: s("via") });
    }
    out
}

/// Which tile a click at screen row `y` lands on.
#[must_use]
pub fn row_at(n: usize, sel: usize, area: Rect, y: u16) -> Option<usize> {
    // the column's own border row is no tile
    (y >= area.y).then(|| rail_row_at(n, sel, area, y)).flatten()
}

/// The column: one tile per kernel; the selected one marked while the column has the focus.
pub fn render(buf: &mut Buffer, area: Rect, rows: &[KernelRow], sel: usize, focused: bool) {
    let fit = (area.height.saturating_sub(1) / TILE_H) as usize;
    let top = if sel >= fit && fit > 0 { sel + 1 - fit } else { 0 };
    let x = area.x + 1;
    for (slot, (i, k)) in rows.iter().enumerate().skip(top).take(fit).enumerate() {
        let y = area.y + rail_y(slot);
        let colour = if k.here { theme::ACCENT } else { tile_colour(&k.guid) };
        put(buf, x, y, "▄▄▄▄▄", Style::default().fg(colour));
        put(buf, x, y + 1, "     ", Style::default().bg(colour));
        put(buf, x + 1, y + 1, &k.mark, Style::default().fg(theme::FG).bg(colour).add_modifier(Modifier::BOLD));
        put(buf, x, y + 2, "▀▀▀▀▀", Style::default().fg(colour));
        if focused && i == sel {
            let mark = Style::default().fg(theme::ACCENT_HI);
            put(buf, area.x, y, "▗", mark);
            put(buf, area.x, y + 1, "▐", mark);
            put(buf, area.x, y + 2, "▝", mark);
        } else if k.here {
            put(buf, area.x, y + 1, "◆", Style::default().fg(theme::ACCENT));
        }
    }
    if rows.is_empty() {
        put(buf, x, area.y, "…", Style::default().fg(theme::DIM));
    }
}

fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, st: Style) {
    let a = buf.area;
    if y < a.y + a.height && x < a.x + a.width {
        buf.set_stringn(x, y, s, (a.x + a.width - x) as usize, st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn this_kernel_first_then_each_connected_kernel_by_short_guid() {
        let r = json!({"kernels": [{"guid": "99aabbccdd", "via": "canvas_ws"}, {"guid": "abc", "name": "demo", "here": true}, {"guid": ""}, {}, 7]});
        let rows = rows(Some(&r));
        assert_eq!(
            rows,
            vec![
                KernelRow { guid: "abc".into(), name: "demo".into(), mark: "DE".into(), here: true, via: String::new() },
                KernelRow { guid: "99aabbccdd".into(), name: "99aabb".into(), mark: "99".into(), here: false, via: "canvas_ws".into() },
            ]
        );
        assert_eq!(mark_of("launch-week"), "LW", "several words: their initials");
        assert_eq!(mark_of(""), "?");
        assert!(super::rows(None).is_empty(), "not read yet: no rows");
        assert_eq!(super::rows(Some(&json!({"kernels": [{"here": true}]})))[0].name, "this kernel", "a root with no name");
    }

    fn cell(buf: &Buffer, x: u16, y: u16) -> String {
        buf[(x, y)].symbol().to_string()
    }

    #[test]
    fn each_kernel_is_a_tile_this_one_marked_and_the_selection_shown_only_with_the_focus() {
        let rows = rows(Some(&json!({"kernels": [{"guid": "abc", "name": "demo", "here": true}, {"guid": "99aabbccdd", "via": "ws"}]})));
        let area = Rect::new(0, 0, KERNELS_W - 2, 12);
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, &rows, 1, false);
        assert_eq!(format!("{}{}", cell(&buf, 2, rail_y(0) + 1), cell(&buf, 3, rail_y(0) + 1)), "DE");
        assert_eq!(format!("{}{}", cell(&buf, 2, rail_y(1) + 1), cell(&buf, 3, rail_y(1) + 1)), "99");
        assert_eq!(cell(&buf, 0, rail_y(0) + 1), "◆", "this kernel");
        assert_eq!(cell(&buf, 0, rail_y(1) + 1), " ", "no selection mark without the focus");
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, &rows, 1, true);
        assert_eq!(cell(&buf, 0, rail_y(1) + 1), "▐", "the selected kernel, focused");
        assert_eq!(row_at(rows.len(), 0, area, rail_y(1) + 1), Some(1));
        let inside = Rect::new(1, 1, KERNELS_W - 2, 12);
        assert_eq!(row_at(rows.len(), 0, inside, 0), None, "the border row above the column");
    }
}
