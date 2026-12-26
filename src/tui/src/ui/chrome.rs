//! Buffer primitives shared by every pane — lifted verbatim from the old shell
//! (`src/tui/src/lib.rs:1849-2017` at f09e7476) because they were the one part
//! of it that owed nothing to the in-proc kernel.
//!
//! Everything here writes straight into the `Buffer` and clips itself. Nothing
//! allocates a widget; nothing knows what an agent is.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::theme;

/// Paint `area` opaque. Called first on every frame: the terminal's own palette
/// never shows through, so a light terminal renders the same as a dark one.
pub fn fill_black(buf: &mut Buffer, area: Rect) {
    let st = Style::default().bg(theme::BG).fg(theme::FG);
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_char(' ');
                cell.set_style(st);
            }
        }
    }
}

/// Write one cell at ABSOLUTE `(x, y)`, clipped to `clip`; out of bounds is a
/// no-op rather than a panic — every caller is doing arithmetic on i32.
pub fn cell_at(buf: &mut Buffer, clip: Rect, x: i32, y: i32, ch: char, style: Style) {
    if x < clip.x as i32
        || y < clip.y as i32
        || x >= (clip.x + clip.width) as i32
        || y >= (clip.y + clip.height) as i32
    {
        return;
    }
    if let Some(c) = buf.cell_mut((x as u16, y as u16)) {
        c.set_char(ch);
        c.set_style(style);
    }
}

/// Truncate `s` to `w` display cells, appending `…` when it overflows.
///
/// Width-correct: a CJK ideograph or an emoji occupies two cells, and counting
/// `chars()` would let such a line overrun its pane. The old shell counted
/// chars; that bug does not come across with the lift.
pub fn clip_str(s: &str, w: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if UnicodeWidthStr::width(s) <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > w.saturating_sub(1) {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

/// Draw a 1-cell box border `[bx, by] .. [bx+w-1, by+h-1]`, clipped.
pub fn draw_box(buf: &mut Buffer, clip: Rect, bx: i32, by: i32, w: i32, h: i32, st: Style) {
    let (r, b) = (bx + w - 1, by + h - 1);
    cell_at(buf, clip, bx, by, '┌', st);
    cell_at(buf, clip, r, by, '┐', st);
    cell_at(buf, clip, bx, b, '└', st);
    cell_at(buf, clip, r, b, '┘', st);
    for x in (bx + 1)..r {
        cell_at(buf, clip, x, by, '─', st);
        cell_at(buf, clip, x, b, '─', st);
    }
    for y in (by + 1)..b {
        cell_at(buf, clip, bx, y, '│', st);
        cell_at(buf, clip, r, y, '│', st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_str_is_width_correct() {
        assert_eq!(clip_str("abc", 5), "abc");
        assert_eq!(clip_str("abcdef", 4), "abc…");
        // Two-cell glyphs: three ideographs are six cells, so at width 4 only
        // one fits beside the ellipsis.
        assert_eq!(clip_str("日本語", 4), "日…");
        assert_eq!(clip_str("日本語", 0), "");
    }

    #[test]
    fn cell_at_out_of_bounds_is_a_noop() {
        let area = Rect::new(0, 0, 4, 2);
        let mut buf = Buffer::empty(area);
        cell_at(&mut buf, area, -1, 0, 'x', Style::default());
        cell_at(&mut buf, area, 99, 0, 'x', Style::default());
        cell_at(&mut buf, area, 0, 9, 'x', Style::default());
        assert_eq!(buf.cell((0u16, 0u16)).unwrap().symbol(), " ");
    }

    fn rows_of(buf: &Buffer) -> Vec<String> {
        let a = buf.area;
        (a.y..a.y + a.height)
            .map(|y| {
                (a.x..a.x + a.width)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect()
    }

    /// The border alone is drawn, in its style: what is inside stays, and a box that runs
    /// over the clip keeps the part that is in it.
    #[test]
    fn a_box_is_its_border_and_never_leaves_its_clip() {
        let area = Rect::new(0, 0, 6, 4);
        let style = Style::default().fg(theme::ACCENT);
        let mut buf = Buffer::empty(area);
        cell_at(&mut buf, area, 2, 1, 'x', Style::default());
        draw_box(&mut buf, area, 1, 0, 4, 3, style);
        assert_eq!(rows_of(&buf), [" ┌──┐ ", " │x │ ", " └──┘ ", "      "]);
        assert_eq!(buf.cell((1u16, 0u16)).unwrap().fg, theme::ACCENT);
        assert_ne!(buf.cell((2u16, 1u16)).unwrap().fg, theme::ACCENT);

        let mut buf = Buffer::empty(area);
        let clip = Rect::new(1, 1, 3, 2);
        draw_box(&mut buf, clip, -1, 0, 4, 3, style);
        assert_eq!(rows_of(&buf), ["      ", "  │   ", " ─┘   ", "      "]);
    }
}
