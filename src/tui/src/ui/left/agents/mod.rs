//! THE AGENT LIST's renderer (`agents.tools`, #871): the kernel's agents, drawn in one of
//! three looks (`side.rs`): the tree (`tree.rs`, the default), flat, or the rail. Its rows
//! are the app's (`App::trows`, built by [`rows`]), and selecting one opens that agent's UI
//! on the right. Its keys: ↑↓/jk/gG move, ←→/hl fold, Enter opens, `/` filters, `v` tree ↔
//! flat, `<` rail, `>` back, `t`/`T` the in-app terminal.

pub mod side;
pub mod tree;

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::Frame;

use crate::app::{App, Focus};
use crate::panel::setup::SETUP_ID;
use crate::panel::PanelKind;
use crate::presence::Presence;
use crate::ui::layout::TREE_W;
use side::SideView;
use tree::TreeRow;

/// The list's width, its border included: the rail's column, or the tree's.
#[must_use]
pub fn width(app: &App) -> u16 {
    if app.side == SideView::Rail {
        side::RAIL_W
    } else {
        TREE_W
    }
}

/// The list's rows in its current look, and how many plumbing agents FLAT folds into
/// `+ N system`. The set-up row ("add an ai agent") comes last while no filter is on.
#[must_use]
pub fn rows(app: &App) -> (Vec<TreeRow>, usize) {
    let mut out = tree::flatten(&tree::Src {
        tree: app.tree.as_ref(),
        collapsed: &app.collapsed,
        filter: app.filter.as_deref(),
        tasks: &app.tasks,
        done: &app.done,
        ratatui: &app.ratatui,
        term: app.named.term.as_deref(),
    });
    let mut folded = 0;
    if app.side != SideView::Tree && !out.is_empty() {
        // One level. A collapse means nothing here, so it is not applied.
        let all = tree::flatten(&tree::Src {
            tree: app.tree.as_ref(),
            collapsed: &HashSet::new(),
            filter: app.filter.as_deref(),
            tasks: &app.tasks,
            done: &app.done,
            ratatui: &app.ratatui,
            term: app.named.term.as_deref(),
        });
        let modules = app.modules();
        let (rows, n) = side::flatten(all, |r| {
            r.id == app.root_id
                || app.provider.as_deref() == Some(r.id.as_str())
                || modules
                    .get(&r.id)
                    .is_some_and(|m| m == "static_loader.tools")
        });
        out = rows;
        folded = n;
    }
    // THE SET-UP ROW, last: how a new ai agent gets written.
    if app.filter.is_none() && !out.is_empty() {
        out.push(TreeRow {
            id: SETUP_ID.into(),
            depth: 1,
            label: "add an ai agent".into(),
            kind: PanelKind::Setup,
            live: false,
            has_children: false,
            collapsed: false,
            presence: Presence::Idle,
        });
    }
    (out, folded)
}

/// The list inside its border (`area`).
pub fn draw(f: &mut Frame, app: &App, area: Rect, focused: bool) {
    tree::render(
        f,
        area,
        &app.trows,
        app.sel,
        focused,
        // ALWAYS, not only while typing. A committed filter still hides agents,
        // and a filter you cannot see is indistinguishable from a broken tree
        // (measured 2026-09-13: every agent vanished and the pane just said
        // "reading the tree…").
        app.filter.as_deref(),
        app.side,
        app.system_folded,
    );
}

/// `v`: tree ↔ flat. From the rail it expands to the other one.
pub fn toggle_side(app: &mut App) {
    use SideView::*;
    let from = if app.side == Rail {
        app.side_before_rail
    } else {
        app.side
    };
    app.side = if from == Flat { Tree } else { Flat };
    app.reflow();
}

/// `<` collapses to the rail, `>` expands back to the view it came from.
pub fn rail(app: &mut App, collapse: bool) {
    use SideView::*;
    if collapse && app.side != Rail {
        app.side_before_rail = app.side;
        app.side = Rail;
    } else if !collapse && app.side == Rail {
        app.side = app.side_before_rail;
    }
    app.reflow();
}

/// A key while the filter (`/`) is open: it is a text field until Enter or Esc.
pub fn filter_key(app: &mut App, k: KeyEvent) {
    match k.code {
        KeyCode::Esc => {
            app.filtering = false;
            app.filter = None;
            app.reflow();
        }
        KeyCode::Enter => {
            app.filtering = false;
            app.dirty = true;
        }
        KeyCode::Backspace => {
            if let Some(f) = app.filter.as_mut() {
                f.pop();
            }
            app.reflow();
        }
        KeyCode::Char(c) => {
            app.filter.get_or_insert_with(String::new).push(c);
            app.reflow();
        }
        _ => {}
    }
}

/// The in-app terminal takes the keyboard.
fn take_term(app: &mut App) {
    let Some(id) = app.named.term.clone() else {
        return;
    };
    if let Some(p) = app.panels.get_mut(&id) {
        if let Some(t) = p
            .as_any_mut()
            .downcast_mut::<crate::panel::terminal::TerminalPanel>()
        {
            t.takeover = true;
        }
    }
}

/// A key while the agent list has the focus.
pub fn key(app: &mut App, k: KeyEvent) {
    let n = app.trows.len();
    match k.code {
        KeyCode::Down | KeyCode::Char('j') => {
            if n > 0 {
                app.sel = (app.sel + 1).min(n - 1);
            }
        }
        KeyCode::Up | KeyCode::Char('k') => app.sel = app.sel.saturating_sub(1),
        KeyCode::Char('g') => app.sel = 0,
        KeyCode::Char('G') => app.sel = n.saturating_sub(1),
        KeyCode::Right | KeyCode::Char('l') => {
            if let Some(id) = app.selected().cloned() {
                app.collapsed.remove(&id);
                app.reflow();
            }
        }
        KeyCode::Left | KeyCode::Char('h') => {
            if let Some(id) = app.selected().cloned() {
                app.collapsed.insert(id);
                app.reflow();
            }
        }
        KeyCode::Char('t') => app.toggle_term(),
        KeyCode::Char('v') => toggle_side(app),
        KeyCode::Char('<') => rail(app, true),
        KeyCode::Char('>') => rail(app, false),
        KeyCode::Char('T') if app.term_open() => {
            app.focus = Focus::Term;
            take_term(app);
        }
        KeyCode::Char('/') => {
            app.filtering = true;
            app.filter = Some(String::new());
        }
        // A committed filter is still a filter. Esc in the tree drops it rather
        // than leaving the human with a pane that hides most of the kernel.
        KeyCode::Esc if app.filter.is_some() => {
            app.filter = None;
            app.reflow();
        }
        KeyCode::Enter => {
            if let Some(id) = app.selected().cloned() {
                let kind = app.selected_kind();
                app.select(id.clone(), kind);
                app.focus = Focus::Panel;
                // The terminal's own row: straight into it, so Ctrl-C and the
                // rest reach the program rather than the shell's keymap.
                if app.named.is_term(&id) {
                    app.focus = Focus::Term;
                    take_term(app);
                }
            }
        }
        _ => {}
    }
    app.dirty = true;
}

/// A wheel notch over the list: the selection moves one row.
pub fn wheel(app: &mut App, up: bool) {
    let k = KeyEvent::new(
        if up { KeyCode::Up } else { KeyCode::Down },
        crossterm::event::KeyModifiers::NONE,
    );
    key(app, k);
}

/// A left click at screen row `y` inside the list (`area`): the row under it is selected and
/// its agent opened, like Enter.
pub fn click(app: &mut App, area: Rect, y: u16) {
    let row = tree::row_at(
        app.trows.len(),
        app.sel,
        area,
        app.filter.is_some(),
        app.side,
        app.system_folded,
        y,
    );
    if let Some(i) = row {
        app.sel = i;
        let (id, kind) = (app.trows[i].id.clone(), app.trows[i].kind);
        app.select(id, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key_of(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn the_rail_narrows_the_list_and_v_and_angle_brackets_switch_its_look() {
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        assert_eq!((app.side, width(&app)), (SideView::Tree, TREE_W));
        key(&mut app, key_of(KeyCode::Char('<')));
        assert_eq!(
            (app.side, width(&app)),
            (SideView::Rail, side::RAIL_W),
            "collapsed to the rail"
        );
        key(&mut app, key_of(KeyCode::Char('>')));
        assert_eq!(app.side, SideView::Tree, "back to the look it came from");
        key(&mut app, key_of(KeyCode::Char('v')));
        assert_eq!((app.side, width(&app)), (SideView::Flat, TREE_W));
    }

    #[test]
    fn the_set_up_row_comes_last_and_a_filter_drops_it() {
        let mut app = crate::ui::frame::tests::app();
        let (all, _) = rows(&app);
        assert_eq!(all.last().map(|r| r.id.as_str()), Some(SETUP_ID));
        assert!(
            all.iter().any(|r| r.id == "agents"),
            "the list shows its own agent too"
        );
        app.filter = Some("files".into());
        let (found, _) = rows(&app);
        assert_eq!(
            found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["files"]
        );
        app.tree = None;
        app.filter = None;
        assert!(
            rows(&app).0.is_empty(),
            "no tree read yet: no rows, no set-up row"
        );
    }

    #[test]
    fn the_filter_is_a_text_field_until_enter_or_esc() {
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        key(&mut app, key_of(KeyCode::Char('/')));
        assert!(app.filtering);
        for c in "fi".chars() {
            filter_key(&mut app, key_of(KeyCode::Char(c)));
        }
        assert_eq!(
            app.trows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["files"]
        );
        filter_key(&mut app, key_of(KeyCode::Enter));
        assert_eq!(
            (app.filtering, app.filter.as_deref()),
            (false, Some("fi")),
            "Enter keeps the filter"
        );
        key(&mut app, key_of(KeyCode::Esc));
        assert_eq!(app.filter, None, "Esc in the list drops it");
    }

    #[test]
    fn a_click_selects_and_opens_the_row_under_it() {
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        let area = Rect::new(10, 1, TREE_W - 2, 20);
        let want = app
            .trows
            .iter()
            .position(|r| r.id == "files")
            .expect("the files row");
        click(&mut app, area, area.y + want as u16);
        assert_eq!(
            (app.sel, app.selected().map(String::as_str)),
            (want, Some("files"))
        );
        click(&mut app, area, area.y + area.height - 1);
        assert_eq!(app.sel, want, "the hint line selects nothing");
    }

    #[test]
    fn left_folds_the_selected_agent_and_right_unfolds_it() {
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        let ids = |app: &App| app.trows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let open = ids(&app);
        let at = open
            .iter()
            .position(|id| id == "sidebar")
            .expect("the sidebar row");
        assert!(
            open.contains(&"kernels".to_string()) && open.contains(&"agents".to_string()),
            "unfolded: its children are rows"
        );
        let row = &app.trows[at];
        assert_eq!((row.has_children, row.collapsed), (true, false));
        app.sel = at;
        key(&mut app, key_of(KeyCode::Left));
        let row = &app.trows[at];
        assert_eq!(
            (row.id.as_str(), row.has_children, row.collapsed),
            ("sidebar", true, true),
            "folded, still drawn"
        );
        let folded = ids(&app);
        assert!(
            !folded.iter().any(|id| id == "kernels" || id == "agents"),
            "folded: its children are not rows"
        );
        assert_eq!(folded.len(), open.len() - 2, "nothing else hidden");
        key(&mut app, key_of(KeyCode::Right));
        assert_eq!(
            (ids(&app), app.trows[at].collapsed),
            (open, false),
            "unfolded: as before"
        );
    }
}
