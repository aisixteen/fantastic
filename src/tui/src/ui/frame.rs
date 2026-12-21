//! THE FRAME. The sidebar takes the left column, full height — its parts side by side, the
//! kernel list and the agent list, each drawn by its own renderer (`ui/left/`); the right column is
//! the selected agent's own UI, the in-app terminal under it when open, and the
//! composer at its bottom. One statusline across the whole width under both.
//!
//! Every pane is a pure function of state: nothing here owns a channel, spawns a
//! task or touches the wire. There is no docked title: the start screen owns the
//! name, it dissolves in place when the shell goes live, and every row after that
//! belongs to the work.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::app::{App, Focus, Link};
use crate::keys;
use crate::theme;
use crate::ui::chrome;
use crate::ui::composer::{Mode, Palette};
use crate::ui::left::sidebar::Part;
#[cfg(test)]
use crate::ui::left::Renderer;
use fantastic_host::model::AgentId;

use crate::ui::layout::{COMPOSER_H, STATUS_H, TITLE_H};

/// The rows the in-app terminal takes below the page: a heading line plus
/// its screen.
fn term_h(body: u16) -> u16 {
    (body * 45 / 100).max(8).min(body.saturating_sub(4))
}

/// Where everything goes, for a screen of `area`. The ONE copy of the split,
/// so `layout`, `draw` and a mouse click cannot disagree about it.
///
/// EVERY PANEL IS BOXED: a rounded border, dim when unfocused and accent when
/// focused, so Tab visibly moves the focus. Each panel always has its border,
/// so moving the focus never reflows content. The fields are the CONTENT rects,
/// inside the borders; `*_box` are the borders.
pub struct Areas {
    /// The left pane: each of the sidebar's parts and its box, left to right; none when the
    /// tree has no sidebar.
    pub left: Vec<(Part, Rect)>,
    pub page_box: Rect,
    /// The selected agent's own UI.
    pub page: Rect,
    /// The in-app terminal, BELOW the page (its box, its screen), while one is
    /// open and it is not itself the selection.
    pub term: Option<(Rect, Rect)>,
    pub composer_box: Rect,
    pub composer: Rect,
    pub status: Rect,
}

#[cfg(test)]
impl Areas {
    /// TEST ONLY: the box of the left pane's part drawn by `r`, if the pane draws one.
    #[must_use]
    pub fn part_box(&self, r: Renderer) -> Option<Rect> {
        self.left
            .iter()
            .find(|(p, _)| p.renderer() == r)
            .map(|(_, b)| *b)
    }
}

/// The content rect inside a border.
pub fn inner(r: Rect) -> Rect {
    Rect {
        x: r.x.saturating_add(1),
        y: r.y.saturating_add(1),
        width: r.width.saturating_sub(2),
        height: r.height.saturating_sub(2),
    }
}

pub fn areas(app: &App, area: Rect) -> Areas {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(TITLE_H),
            Constraint::Min(5),
            Constraint::Length(STATUS_H),
        ])
        .split(area);
    // THE SIDEBAR TAKES THE LEFT COLUMN, full height, its parts side by side in its
    // children's order; the right column stacks the page, the in-app terminal and the
    // composer — a coding-CLI layout.
    let parts = crate::ui::left::sidebar::parts_of(app);
    let mut cols: Vec<Constraint> = parts
        .iter()
        .map(|p| Constraint::Length(p.width(app)))
        .collect();
    cols.push(Constraint::Min(20));
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(cols)
        .split(rows[1]);
    let n = parts.len();
    let left: Vec<(Part, Rect)> = parts.into_iter().zip(body.iter().copied()).collect();
    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(COMPOSER_H + 2)])
        .split(body[n]);
    let mut page_box = right[0];
    let mut term = None;
    let below = app.term_open() && !app.selected().is_some_and(|s| app.named.is_term(s));
    if below && page_box.height >= 14 {
        let h = term_h(page_box.height);
        let tbox = Rect {
            y: page_box.y + page_box.height - h,
            height: h,
            ..page_box
        };
        page_box.height -= h;
        term = Some((tbox, inner(tbox)));
    }
    Areas {
        left,
        page_box,
        page: inner(page_box),
        term,
        composer_box: right[1],
        composer: inner(right[1]),
        status: rows[2],
    }
}

/// Which region a screen cell falls in, for a mouse click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The left pane's part at this index of [`Areas::left`].
    Left(usize),
    Page,
    Term,
    Composer,
    None,
}

pub fn hit(a: &Areas, x: u16, y: u16) -> Hit {
    let inside = |r: Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
    if let Some(i) = a.left.iter().position(|(_, b)| inside(*b)) {
        Hit::Left(i)
    } else if a.term.is_some_and(|(b, _)| inside(b)) {
        Hit::Term
    } else if inside(a.page_box) {
        Hit::Page
    } else if inside(a.composer_box) {
        Hit::Composer
    } else {
        Hit::None
    }
}

/// A panel's border; the focused one wears the accent.
pub(crate) fn frame_box<'a>(f: &mut Frame, area: Rect, focused: bool, title: Option<Line<'a>>) {
    use ratatui::widgets::{Block, BorderType, Borders};
    let mut b = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if focused {
            Style::default()
                .fg(theme::ACCENT_HI)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::RULE)
        });
    if let Some(t) = title {
        b = b.title(t);
    }
    f.render_widget(b, area);
}

/// THE VIEWMODEL STEP of a frame: every derived field brought up to date for a
/// screen of `area`, BEFORE anything is drawn. Only this takes the app
/// mutably; `draw` then reads it.
///
/// The ONE state is laid out once per View size (`vm`). `authoritative` is the
/// latest View's pass: only it lays out a [`sized`](crate::panel::Panel::sized)
/// panel (a terminal: one PTY, one size) and only it sends what layout
/// produced; the other Views draw such a panel as it is.
pub fn layout(app: &mut App, area: Rect, authoritative: bool) {
    app.composer_follows();
    if app.help {
        return;
    }
    app.screen = area;
    let a = areas(app, area);
    let mut todo: Vec<(AgentId, Rect)> = Vec::new();
    if let Some(agent) = app.selected().cloned() {
        todo.push((agent, a.page));
    }
    if let (Some((_, screen)), Some(term)) = (a.term, app.named.term.clone()) {
        todo.push((term, screen));
    }
    for (agent, rect) in todo {
        // Taken out of the map for the call only, so the panel can borrow the
        // app for its context while it updates itself.
        if let Some(mut p) = app.panels.remove(&agent) {
            if p.sized() && !authoritative {
                app.panels.insert(agent, p);
                continue;
            }
            {
                let cx = app.cx(&agent);
                p.layout(rect, &cx);
            }
            let cmds = if authoritative {
                p.take_cmds()
            } else {
                Vec::new()
            };
            app.panels.insert(agent, p);
            for c in cmds {
                app.push(c);
            }
        }
    }
}

/// THE VIEW of a frame. Read-only over the app: it draws what `layout` left.
pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    // An opaque canvas first, so the shell looks the same on a light terminal.
    chrome::fill_black(f.buffer_mut(), area);

    // No docked title: the start screen owns the name, and the live shell gives
    // every row to the work (design decision, `title_h = 0`).

    if app.help {
        help(f, area);
        return;
    }

    let a = areas(app, area);
    let page_is_term = app.selected().is_some_and(|s| app.named.is_term(s));
    crate::ui::left::sidebar::draw(f, app, &a.left);
    // the selected agent's own jobs and monitors (#1290), in its box's title
    let (held, held_lines) = app.held_of_selected();
    frame_box(
        f,
        a.page_box,
        app.focus == Focus::Panel || (app.focus == Focus::Term && page_is_term),
        held_title(&held, app.held_open),
    );
    frame_box(f, a.composer_box, app.focus == Focus::Composer, None);

    // The right pane IS the selected agent's UI. Taken out of the map so the
    // panel can borrow the app for its context.
    if let Some(agent) = app.selected().cloned() {
        if let Some(p) = app.panels.get(&agent) {
            let cx = app.cx(&agent);
            p.render(f, a.page, &cx);
        } else {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  press Enter to open this agent",
                    Style::default().fg(theme::DIM),
                ))),
                a.page,
            );
        }
    } else {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  reading the kernel's shape…",
                Style::default().fg(theme::DIM),
            ))),
            a.page,
        );
    }

    if let Some((tbox, screen)) = a.term {
        term_heading(f, tbox, app);
        if let Some(id) = &app.named.term {
            if let Some(p) = app.panels.get(id) {
                p.render(f, screen, &app.cx(id));
            }
        }
    }

    if !held_lines.is_empty() {
        held_list(f, a.page, &held_lines);
    }

    composer(f, a.composer, app);
    status(f, a.status, app);

    if app.composer.palette != Palette::None && app.focus == Focus::Composer {
        palette(f, a.page, app);
    }
}

/// The title of the selected agent's box: the jobs and monitors it runs and the key that lists
/// them (#1290); none when it runs none.
pub(crate) fn held_title(count: &str, open: bool) -> Option<Line<'static>> {
    if count.is_empty() {
        return None;
    }
    Some(Line::from(vec![
        Span::styled(format!(" {count} "), Style::default().fg(theme::ACCENT)),
        Span::styled(
            if open {
                "J closes the list "
            } else {
                "J lists them "
            },
            Style::default().fg(theme::DIM),
        ),
    ]))
}

/// The selected agent's list of its jobs and monitors (#1290), over the top of its pane.
fn held_list(f: &mut Frame, area: Rect, lines: &[String]) {
    let h = (lines.len() as u16 + 2).min(area.height).max(3);
    let rect = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: h,
    };
    chrome::fill_black(f.buffer_mut(), rect);
    chrome::draw_box(
        f.buffer_mut(),
        area,
        rect.x as i32,
        rect.y as i32,
        rect.width as i32,
        rect.height as i32,
        Style::default().fg(theme::ACCENT),
    );
    let text: Vec<Line> = lines
        .iter()
        .map(|l| {
            Line::from(Span::styled(
                crate::ui::chrome::clip_str(
                    &format!(" {l}"),
                    rect.width.saturating_sub(2) as usize,
                ),
                Style::default().fg(theme::FG),
            ))
        })
        .collect();
    f.render_widget(
        Paragraph::new(text),
        Rect {
            x: rect.x + 1,
            y: rect.y + 1,
            width: rect.width.saturating_sub(2),
            height: rect.height.saturating_sub(2),
        },
    );
}

/// The terminal's box: its name, what runs in it, and who has the keyboard,
/// in the border's title.
fn term_heading(f: &mut Frame, area: Rect, app: &App) {
    let typing = app.focus == Focus::Term;
    let term = app.named.term.as_deref().unwrap_or_default();
    let command = app
        .reflects
        .get(term)
        .and_then(|r| r.get("command"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let title = Line::from(vec![
        Span::styled(
            format!(" {term} "),
            Style::default()
                .fg(theme::INK)
                .bg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  {command}  "), Style::default().fg(theme::DIM)),
        Span::styled(
            if typing {
                " typing · Esc hands the keyboard back "
            } else {
                " T type into it "
            },
            Style::default().fg(if typing { theme::WORKING } else { theme::DIM }),
        ),
    ]);
    frame_box(f, area, typing, Some(title));
}

fn composer(f: &mut Frame, area: Rect, app: &App) {
    let focused = app.focus == Focus::Composer;
    let sigil = match app.composer.mode {
        Mode::Message => "›",
        Mode::Verb => "/",
        Mode::Locked => "×",
    };
    let style = if focused {
        theme::prompt()
    } else {
        Style::default().fg(theme::DIM)
    };
    let text = app.composer.text.replace('\n', "⏎");
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {sigil} "), style),
            Span::styled(text, Style::default().fg(theme::FG)),
        ])),
        Rect { height: 1, ..area },
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("   {}", keys::composer_hint(app)),
            Style::default().fg(theme::DIM),
        ))),
        Rect {
            y: area.y + 1,
            height: 1,
            ..area
        },
    );
    if focused {
        // A real caret, so the human can see where typing lands.
        f.set_cursor_position((area.x + 3 + app.composer.caret_col(), area.y));
    }
}

fn status(f: &mut Frame, area: Rect, app: &App) {
    let mut spans = Vec::new();
    let (glyph, colour, label) = match &app.link {
        Link::Up => (theme::NODE_LIVE, theme::WORKING, String::new()),
        Link::Down { why } => (theme::NODE_BARE, theme::FAILED, format!(" {why}")),
    };
    spans.push(Span::styled(
        format!(" {glyph}{label} "),
        Style::default().fg(colour),
    ));

    if !app.runtime.is_empty() {
        spans.push(Span::styled(
            format!("{} · {} ", app.root_id, app.runtime),
            Style::default().fg(theme::DIM),
        ));
    }
    if let Some(a) = app.selected() {
        if let Some(p) = app.panels.get(a) {
            let cx = app.cx(a);
            if let Some(s) = p.status(&cx) {
                spans.push(Span::styled(
                    format!("· {s} "),
                    Style::default().fg(theme::FG),
                ));
            }
        }
    }
    if app.prefix {
        spans.push(Span::styled(
            "· Ctrl-A: m mouse · d detach · b boot ",
            Style::default()
                .fg(theme::ACCENT_HI)
                .add_modifier(Modifier::BOLD),
        ));
    }
    // THE NEWEST LOUD FAILURE, and how many are behind it. Never a modal, and
    // never dropped: `?` shows the keys, this shows what went wrong.
    if let Some(n) = app.notes.last() {
        let more = if app.notes.len() > 1 {
            format!(" (+{})", app.notes.len() - 1)
        } else {
            String::new()
        };
        spans.push(Span::styled(
            format!("· {n}{more}"),
            Style::default().fg(theme::BLOCKED),
        ));
    }
    let line = Line::from(spans);
    f.render_widget(Paragraph::new(line), area);
}

/// The palette, floated over the right pane. Rendered from the live tree and the
/// selected agent's own reflect, so it is correct for an agent nobody taught this
/// shell about.
fn palette(f: &mut Frame, area: Rect, app: &App) {
    let (title, opts, sel) = match &app.composer.palette {
        Palette::Agents { query, sel } => ("agents", keys::agent_options(app, query), *sel),
        Palette::Verbs { query, sel } => ("verbs", keys::verb_options(app, query), *sel),
        Palette::None => return,
    };
    let h = (opts.len() as u16 + 2).min(area.height).max(3);
    let w = (opts.iter().map(String::len).max().unwrap_or(10) as u16 + 6).min(area.width);
    let rect = Rect {
        x: area.x + 2,
        y: area.y + area.height.saturating_sub(h),
        width: w,
        height: h,
    };
    chrome::fill_black(f.buffer_mut(), rect);
    chrome::draw_box(
        f.buffer_mut(),
        area,
        rect.x as i32,
        rect.y as i32,
        rect.width as i32,
        rect.height as i32,
        Style::default().fg(theme::ACCENT),
    );
    let mut lines = vec![Line::from(Span::styled(
        format!(" {title}"),
        Style::default()
            .fg(theme::LABEL)
            .add_modifier(Modifier::BOLD),
    ))];
    if opts.is_empty() {
        lines.push(Line::from(Span::styled(
            " nothing matches",
            Style::default().fg(theme::DIM),
        )));
    }
    for (i, o) in opts.iter().enumerate() {
        lines.push(Line::from(Span::styled(
            format!(" {o}"),
            if i == sel {
                Style::default()
                    .fg(theme::SELECT)
                    .add_modifier(Modifier::REVERSED)
            } else {
                Style::default().fg(theme::FG)
            },
        )));
    }
    f.render_widget(
        Paragraph::new(lines),
        Rect {
            x: rect.x + 1,
            y: rect.y + 1,
            width: rect.width.saturating_sub(2),
            height: rect.height.saturating_sub(2),
        },
    );
}

/// The help overlay renders the KEY TABLE ITSELF, so it cannot describe a binding
/// that does not exist or miss one that does.
fn help(f: &mut Frame, area: Rect) {
    chrome::fill_black(f.buffer_mut(), area);
    let mut lines = vec![
        Line::from(Span::styled(
            "  keys — any key closes this",
            Style::default()
                .fg(theme::LABEL)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    let mut scope = "";
    for b in keys::TABLE {
        if b.scope != scope {
            scope = b.scope;
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("  {scope}"),
                Style::default()
                    .fg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD),
            )));
        }
        lines.push(Line::from(vec![
            Span::styled(
                format!("    {:<18}", b.keys),
                Style::default().fg(theme::FG),
            ),
            Span::styled(b.does.to_string(), Style::default().fg(theme::DIM)),
        ]));
    }
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fantastic_host::model::TreeNode;

    fn node(id: &str, hm: Option<&str>, children: Vec<TreeNode>) -> TreeNode {
        TreeNode {
            id: id.into(),
            parent_id: None,
            handler_module: hm.map(str::to_string),
            display_name: None,
            description: None,
            children,
        }
    }

    /// The stock tree's shape for the left pane: the root, its sidebar with the kernel list
    /// and the agent list, and a files agent beside it.
    pub(crate) fn seeded() -> TreeNode {
        node(
            "kernel",
            Some("kernel_state.tools"),
            vec![
                node(
                    "sidebar",
                    Some(fantastic_sidebar::HANDLER_MODULE),
                    vec![
                        node("kernels", Some(fantastic_kernels::HANDLER_MODULE), vec![]),
                        node("agents", Some(fantastic_agents::HANDLER_MODULE), vec![]),
                    ],
                ),
                node("files", Some("file_bridge.tools"), vec![]),
            ],
        )
    }

    /// An app whose tree is [`seeded`].
    pub(crate) fn app() -> App {
        let mut app = App::new();
        app.tree = Some(seeded());
        app
    }

    #[test]
    fn the_sidebar_draws_its_kernel_list_beside_its_agent_list_and_no_sidebar_draws_no_pane() {
        let mut app = app();
        let a = areas(&app, Rect::new(0, 0, 120, 40));
        let (kb, tb) = (
            a.part_box(Renderer::Kernels).unwrap(),
            a.part_box(Renderer::Agents).unwrap(),
        );
        assert_eq!((kb.x, kb.width), (0, crate::ui::left::kernels::KERNELS_W));
        assert_eq!(
            (tb.x, tb.width),
            (
                crate::ui::left::kernels::KERNELS_W,
                crate::ui::layout::TREE_W
            ),
            "the agent list beside it"
        );
        assert_eq!(
            a.page_box.x,
            crate::ui::left::kernels::KERNELS_W + crate::ui::layout::TREE_W
        );
        assert_eq!(hit(&a, kb.x + 2, kb.y + 2), Hit::Left(0));
        // the agent list alone
        app.tree = Some(node(
            "kernel",
            None,
            vec![node(
                "sidebar",
                Some(fantastic_sidebar::HANDLER_MODULE),
                vec![node(
                    "agents",
                    Some(fantastic_agents::HANDLER_MODULE),
                    vec![],
                )],
            )],
        ));
        let a = areas(&app, Rect::new(0, 0, 120, 40));
        assert_eq!(
            (
                a.part_box(Renderer::Kernels),
                a.part_box(Renderer::Agents).map(|b| b.x)
            ),
            (None, Some(0)),
            "no kernel list: the agent list takes its place"
        );
        // no sidebar
        app.tree = Some(node(
            "kernel",
            None,
            vec![node("files", Some("file_bridge.tools"), vec![])],
        ));
        let a = areas(&app, Rect::new(0, 0, 120, 40));
        assert_eq!((a.left.len(), a.page_box.x), (0, 0), "no left pane");
        assert_eq!(hit(&a, 1, 3), Hit::Page);
    }

    #[test]
    fn the_agent_list_removed_the_kernel_list_still_draws_and_the_page_moves_up_to_it() {
        let mut app = app();
        app.tree = Some(node(
            "kernel",
            None,
            vec![node(
                "sidebar",
                Some(fantastic_sidebar::HANDLER_MODULE),
                vec![node(
                    "kernels",
                    Some(fantastic_kernels::HANDLER_MODULE),
                    vec![],
                )],
            )],
        ));
        app.reflects.insert(
            "kernels".into(),
            serde_json::json!({"kernels": [{"guid": "g", "name": "demo", "here": true}]}),
        );
        let a = areas(&app, Rect::new(0, 0, 120, 40));
        let kb = a
            .part_box(Renderer::Kernels)
            .expect("the kernel list still draws");
        assert_eq!(
            (kb.x, kb.width, a.part_box(Renderer::Agents)),
            (0, crate::ui::left::kernels::KERNELS_W, None)
        );
        assert_eq!(
            a.page_box.x,
            crate::ui::left::kernels::KERNELS_W,
            "the page beside it"
        );
        assert_eq!(hit(&a, kb.x + 2, kb.y + 2), Hit::Left(0));
        // and it is drawn: this kernel's tile, its mark inside the column's border
        let area = Rect::new(0, 0, 100, 30);
        layout(&mut app, area, true);
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        let buf = t.draw(|f| draw(f, &app)).unwrap().buffer.clone();
        let kb = areas(&app, area)
            .part_box(Renderer::Kernels)
            .expect("laid out");
        let column: String = (kb.y..kb.y + kb.height)
            .flat_map(|y| (kb.x..kb.x + kb.width).map(move |x| (x, y)))
            .map(|p| buf[p].symbol().to_string())
            .collect();
        assert!(
            column.contains("DE") && column.contains('◆'),
            "this kernel's tile: {column:?}"
        );
    }

    /// #1290: a chat with one running job and one monitor: its row and its box's title show the
    /// count, `J` lists them over its pane (the job's full row: command, run time, state, last
    /// line; the monitor: what it watches), and they leave when the job ends.
    #[test]
    fn a_chats_own_job_and_monitor_show_on_its_row_and_in_its_header_and_j_lists_them() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        use serde_json::json;
        let mut app = App::new();
        app.screen = Rect::new(0, 0, 120, 30);
        app.tree = Some(node(
            "kernel",
            None,
            vec![
                node(
                    "sidebar",
                    Some(fantastic_sidebar::HANDLER_MODULE),
                    vec![node(
                        "agents",
                        Some(fantastic_agents::HANDLER_MODULE),
                        vec![],
                    )],
                ),
                node("lead", Some("ai_chat.tools"), vec![]),
                node("shell", Some(crate::held::HOLDER), vec![]),
            ],
        ));
        app.link = crate::app::Link::Up;
        let rec = |id: &str, hm: &str| {
            serde_json::from_value(json!({"id": id, "handler_module": hm})).unwrap()
        };
        app.apply(crate::ev::Ev::Got(crate::ev::Got::Agents {
            records: vec![
                rec("lead", "ai_chat.tools"),
                rec("shell", crate::held::HOLDER),
            ],
        }));
        app.pump();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        let job = |status: &str| json!({"job_id": 7, "status": status, "started_at": now - 65.0, "starter": "lead", "pty": false});
        app.apply(crate::ev::Ev::Got(crate::ev::Got::Held {
            holder: "shell".into(),
            status: json!({"jobs": [job("running"), {"job_id": 8, "status": "running", "starter": "other", "pty": false}]}),
            monitors: json!({"monitors": [{"monitor_id": 9, "job_id": 7, "starter": "lead", "match": "ERROR", "status": "running"}]}),
        }));
        app.apply(crate::ev::Ev::Got(crate::ev::Got::HeldRow {
            holder: "shell".into(),
            job_id: 7,
            row: json!({"job_id": 7, "command": "sleep", "args": ["30"], "last_line": "tick 3"}),
        }));
        let row = |app: &App, id: &str| {
            app.trows
                .iter()
                .find(|r| r.id == id)
                .map(|r| r.held.clone())
        };
        assert_eq!(
            row(&app, "lead").as_deref(),
            Some("1 job · 1 monitor"),
            "its own, not another's"
        );
        assert_eq!(row(&app, "shell").as_deref(), Some(""));
        app.sel = app.trows.iter().position(|r| r.id == "lead").unwrap();
        let area = Rect::new(0, 0, 120, 30);
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        let screen = |app: &mut App, t: &mut ratatui::Terminal<ratatui::backend::TestBackend>| {
            layout(app, area, true);
            let buf = t.draw(|f| draw(f, app)).unwrap().buffer.clone();
            (0..area.height)
                .map(|y| {
                    (0..area.width)
                        .map(|x| buf[(x, y)].symbol().to_string())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let s = screen(&mut app, &mut t);
        assert!(
            s.contains("lead  1 job · 1 mon"),
            "the row (clipped to the column): {s}"
        );
        assert!(
            s.contains(" 1 job · 1 monitor J lists them"),
            "the header: {s}"
        );
        assert!(!s.contains("job 7 on shell"), "the list is closed: {s}");
        app.focus = Focus::Tree;
        app.apply(crate::ev::Ev::Term(Event::Key(KeyEvent::new(
            KeyCode::Char('J'),
            KeyModifiers::SHIFT,
        ))));
        let s = screen(&mut app, &mut t);
        assert!(
            s.contains("job 7 on shell · sleep 30 · 1m · running · tick 3"),
            "the job's line: {s}"
        );
        assert!(
            s.contains("monitor 9 on shell · job 7 · match 'ERROR'"),
            "the monitor's line: {s}"
        );
        // the job ends, and its monitor with it
        app.apply(crate::ev::Ev::Got(crate::ev::Got::Held {
            holder: "shell".into(),
            status: json!({"jobs": [job("done")]}),
            monitors: json!({"monitors": []}),
        }));
        assert_eq!(row(&app, "lead").as_deref(), Some(""));
        let s = screen(&mut app, &mut t);
        assert!(
            !s.contains("J lists them") && !s.contains("job 7 on shell"),
            "nothing left: {s}"
        );
    }

    #[test]
    fn every_panel_is_boxed_and_a_click_names_the_panel_under_it() {
        let app = app();
        let a = areas(&app, Rect::new(0, 0, 120, 40));
        let tb = a.part_box(Renderer::Agents).unwrap();
        assert_eq!(a.page, inner(a.page_box));
        assert_eq!(a.composer, inner(a.composer_box));
        assert_eq!(hit(&a, tb.x + 2, tb.y + 3), Hit::Left(1));
        assert_eq!(hit(&a, a.page_box.x + 5, a.page_box.y + 5), Hit::Page);
        assert_eq!(
            hit(&a, a.composer_box.x + 5, a.composer_box.y + 1),
            Hit::Composer
        );
        assert_eq!(
            hit(&a, 0, a.status.y),
            Hit::None,
            "the statusline is not a panel"
        );
    }

    #[test]
    fn the_focused_panels_border_wears_the_accent_and_the_rest_do_not() {
        use ratatui::backend::TestBackend;
        let mut app = app();
        let area = Rect::new(0, 0, 100, 30);
        let mut t = ratatui::Terminal::new(TestBackend::new(100, 30)).unwrap();
        for (focus, want) in [
            (Focus::Kernels, 0),
            (Focus::Tree, 1),
            (Focus::Panel, 2),
            (Focus::Composer, 3),
        ] {
            app.focus = focus;
            layout(&mut app, area, true);
            let buf = t.draw(|f| draw(f, &app)).unwrap().buffer.clone();
            let a = areas(&app, area);
            let corner = |r: Rect| buf.cell((r.x, r.y)).unwrap().fg;
            let boxes = [
                a.part_box(Renderer::Kernels).unwrap(),
                a.part_box(Renderer::Agents).unwrap(),
                a.page_box,
                a.composer_box,
            ];
            for (i, b) in boxes.iter().enumerate() {
                let fg = corner(*b);
                if i == want {
                    assert_eq!(fg, theme::ACCENT_HI, "{focus:?}: box {i} is focused");
                } else {
                    assert_eq!(fg, theme::RULE, "{focus:?}: box {i} is not");
                }
            }
        }
    }
}
