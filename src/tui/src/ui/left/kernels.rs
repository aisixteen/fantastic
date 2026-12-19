//! THE KERNEL LIST's renderer (`kernels.tools`, #871): one tile per kernel, a narrow column
//! beside the agent list — this kernel first (the accent, `◆`), then each connected kernel
//! (its colour from its guid, its mark from its short guid). The list is the agent's: its
//! `reflect` carries `kernels` (`kern/kernels`), re-read when it publishes `tree_changed`.
//! The same shaping as its web renderer's `kernelRows` (`kern/kernels_renderer.js`).
//! Its keys and clicks move its own highlight (`App::ksel`); Enter opens the list agent's
//! panel on the right. Switching to a kernel waits for #763.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::Frame;
use serde_json::Value;

use crate::app::{App, Focus};
use crate::theme;
use crate::ui::left::agents::side::{rail_row_at, rail_y, tile_colour, TILE_H};
use crate::ui::left::sidebar::{parts_of, Part};
use fantastic_host::model::AgentId;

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
    let words: Vec<&str> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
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
    for k in reflect
        .and_then(|r| r.get("kernels"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let s = |f: &str| {
            k.get(f)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        if k.get("here").and_then(Value::as_bool) == Some(true) {
            let name = Some(s("name"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "this kernel".to_string());
            out.insert(
                0,
                KernelRow {
                    guid: s("guid"),
                    mark: mark_of(&name),
                    name,
                    here: true,
                    via: String::new(),
                },
            );
            continue;
        }
        let guid = s("guid");
        if guid.is_empty() {
            continue;
        }
        let name: String = guid.chars().take(6).collect();
        out.push(KernelRow {
            mark: mark_of(&name),
            name,
            guid,
            here: false,
            via: s("via"),
        });
    }
    out
}

/// The kernel list the left pane draws, if it draws one.
#[must_use]
pub fn id(app: &App) -> Option<AgentId> {
    parts_of(app).into_iter().find_map(|p| match p {
        Part::Kernels(id) => Some(id),
        Part::Agents(_) => None,
    })
}

/// The app's kernel rows: its kernel list agent's last `reflect` (none read yet: none).
#[must_use]
pub fn rows_of(app: &App) -> Vec<KernelRow> {
    rows(id(app).and_then(|id| app.reflects.get(&id)))
}

/// Enter on a kernel: the kernel list agent's own panel opens on the right — the list with
/// each kernel's guid and how it is connected.
pub fn open(app: &mut App) {
    let Some(id) = id(app) else { return };
    if app.reveal(&id) {
        app.focus = Focus::Panel;
    }
}

/// The column inside its border (`area`), the highlight kept within the list.
pub fn draw(f: &mut Frame, app: &App, area: Rect, focused: bool) {
    let rows = rows_of(app);
    let sel = app.ksel.min(rows.len().saturating_sub(1));
    render(f.buffer_mut(), area, &rows, sel, focused);
}

/// A key while the kernel list has the focus.
pub fn key(app: &mut App, k: KeyEvent) {
    let n = rows_of(app).len();
    // the list may have shrunk since the highlight was set
    app.ksel = app.ksel.min(n.saturating_sub(1));
    match k.code {
        KeyCode::Down | KeyCode::Char('j') => app.ksel = (app.ksel + 1).min(n.saturating_sub(1)),
        KeyCode::Up | KeyCode::Char('k') => app.ksel = app.ksel.saturating_sub(1),
        KeyCode::Char('g') => app.ksel = 0,
        KeyCode::Char('G') => app.ksel = n.saturating_sub(1),
        KeyCode::Enter => open(app),
        _ => return,
    }
    app.dirty = true;
}

/// A left click at screen row `y` inside the column (`area`): the tile under it is highlighted.
pub fn click(app: &mut App, area: Rect, y: u16) {
    if let Some(i) = row_at(rows_of(app).len(), app.ksel, area, y) {
        app.ksel = i;
    }
}

/// Which tile a click at screen row `y` lands on.
#[must_use]
pub fn row_at(n: usize, sel: usize, area: Rect, y: u16) -> Option<usize> {
    // the column's own border row is no tile
    (y >= area.y)
        .then(|| rail_row_at(n, sel, area, y))
        .flatten()
}

/// The column: one tile per kernel; the selected one marked while the column has the focus.
pub fn render(buf: &mut Buffer, area: Rect, rows: &[KernelRow], sel: usize, focused: bool) {
    let fit = (area.height.saturating_sub(1) / TILE_H) as usize;
    let top = if sel >= fit && fit > 0 {
        sel + 1 - fit
    } else {
        0
    };
    let x = area.x + 1;
    for (slot, (i, k)) in rows.iter().enumerate().skip(top).take(fit).enumerate() {
        let y = area.y + rail_y(slot);
        let colour = if k.here {
            theme::ACCENT
        } else {
            tile_colour(&k.guid)
        };
        put(buf, x, y, "▄▄▄▄▄", Style::default().fg(colour));
        put(buf, x, y + 1, "     ", Style::default().bg(colour));
        put(
            buf,
            x + 1,
            y + 1,
            &k.mark,
            Style::default()
                .fg(theme::FG)
                .bg(colour)
                .add_modifier(Modifier::BOLD),
        );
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
                KernelRow {
                    guid: "abc".into(),
                    name: "demo".into(),
                    mark: "DE".into(),
                    here: true,
                    via: String::new()
                },
                KernelRow {
                    guid: "99aabbccdd".into(),
                    name: "99aabb".into(),
                    mark: "99".into(),
                    here: false,
                    via: "canvas_ws".into()
                },
            ]
        );
        assert_eq!(
            mark_of("launch-week"),
            "LW",
            "several words: their initials"
        );
        assert_eq!(mark_of(""), "?");
        assert!(super::rows(None).is_empty(), "not read yet: no rows");
        assert_eq!(
            super::rows(Some(&json!({"kernels": [{"here": true}]})))[0].name,
            "this kernel",
            "a root with no name"
        );
    }

    fn cell(buf: &Buffer, x: u16, y: u16) -> String {
        buf[(x, y)].symbol().to_string()
    }

    #[test]
    fn each_kernel_is_a_tile_this_one_marked_and_the_selection_shown_only_with_the_focus() {
        let rows = rows(Some(
            &json!({"kernels": [{"guid": "abc", "name": "demo", "here": true}, {"guid": "99aabbccdd", "via": "ws"}]}),
        ));
        let area = Rect::new(0, 0, KERNELS_W - 2, 12);
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, &rows, 1, false);
        assert_eq!(
            format!(
                "{}{}",
                cell(&buf, 2, rail_y(0) + 1),
                cell(&buf, 3, rail_y(0) + 1)
            ),
            "DE"
        );
        assert_eq!(
            format!(
                "{}{}",
                cell(&buf, 2, rail_y(1) + 1),
                cell(&buf, 3, rail_y(1) + 1)
            ),
            "99"
        );
        assert_eq!(cell(&buf, 0, rail_y(0) + 1), "◆", "this kernel");
        assert_eq!(
            cell(&buf, 0, rail_y(1) + 1),
            " ",
            "no selection mark without the focus"
        );
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, &rows, 1, true);
        assert_eq!(
            cell(&buf, 0, rail_y(1) + 1),
            "▐",
            "the selected kernel, focused"
        );
        assert_eq!(row_at(rows.len(), 0, area, rail_y(1) + 1), Some(1));
        let inside = Rect::new(1, 1, KERNELS_W - 2, 12);
        assert_eq!(
            row_at(rows.len(), 0, inside, 0),
            None,
            "the border row above the column"
        );
    }

    fn tile_mark(buf: &Buffer, slot: usize) -> String {
        format!(
            "{}{}",
            cell(buf, 2, rail_y(slot) + 1),
            cell(buf, 3, rail_y(slot) + 1)
        )
    }

    #[test]
    fn the_current_kernel_alone_is_one_tile_marked_as_this_kernel() {
        let mut app = crate::ui::frame::tests::app();
        app.reflects.insert(
            "kernels".into(),
            json!({"kernels": [{"guid": "g-here", "name": "demo", "here": true}]}),
        );
        let rows = rows_of(&app);
        assert_eq!(
            rows.iter()
                .map(|r| (r.name.as_str(), r.here))
                .collect::<Vec<_>>(),
            [("demo", true)]
        );
        let area = Rect::new(0, 0, KERNELS_W - 2, 12);
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, &rows, 0, false);
        assert_eq!(
            (tile_mark(&buf, 0), cell(&buf, 0, rail_y(0) + 1)),
            ("DE".to_string(), "◆".to_string()),
            "this kernel: its mark and ◆"
        );
        assert_eq!(tile_mark(&buf, 1), "  ", "no second tile");
        // the list agent not read yet: no tile, the column says it is waiting for it
        app.reflects.clear();
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, &rows_of(&app), 0, false);
        assert_eq!(cell(&buf, 1, 0), "…");
    }

    #[test]
    fn a_kernel_that_stops_answering_leaves_the_column_and_the_highlight_stays_in_it() {
        use crossterm::event::KeyModifiers;
        let mut app = crate::ui::frame::tests::app();
        let here = json!({"guid": "g-here", "name": "demo", "here": true});
        app.reflects.insert(
            "kernels".into(),
            json!({"kernels": [here, {"guid": "99aabbccdd", "via": "ws"}]}),
        );
        app.ksel = 1;
        assert_eq!(rows_of(&app).len(), 2, "connected: listed");
        // the list holds only kernels the kernel has a live route to: one that stopped
        // answering is gone from its next reflect, and from the column
        app.reflects
            .insert("kernels".into(), json!({"kernels": [here]}));
        let rows = rows_of(&app);
        assert_eq!(
            rows.iter().map(|r| r.guid.as_str()).collect::<Vec<_>>(),
            ["g-here"]
        );
        let area = Rect::new(0, 0, KERNELS_W - 2, 12);
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, &rows, app.ksel.min(rows.len() - 1), true);
        assert_eq!(tile_mark(&buf, 1), "  ", "its tile is not drawn");
        assert_eq!(
            cell(&buf, 0, rail_y(0) + 1),
            "▐",
            "the highlight falls back to the last tile left"
        );
        key(&mut app, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            app.ksel, 0,
            "a key clamps the highlight into the shorter list"
        );
        assert_eq!(
            row_at(rows.len(), app.ksel, area, rail_y(1) + 1),
            None,
            "a click where its tile was lands on nothing"
        );
    }
}
