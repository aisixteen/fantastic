//! THE AGENT LIST's TREE look: the whole kernel, as a tree.
//!
//! Every agent, not only the ones that talk. A transport leg, a loader, a file
//! surface and a model all appear, because the tree is the kernel's actual shape
//! and hiding the plumbing would leave a human unable to see why a call was
//! refused. Selecting any of them changes the right pane to THAT agent's UI.
//!
//! Presence is derived and never stored: working while the agent holds a task of
//! its own that is real work, done once it settled something not yet looked at.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::panel::PanelKind;
use crate::presence::Presence;
use crate::theme;
use crate::ui::left::agents::side::SideView;
use fantastic_host::model::{AgentId, TreeNode};

/// One rendered line of the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    pub id: AgentId,
    pub depth: u8,
    pub label: String,
    pub kind: PanelKind,
    /// The node carries a handler, so there is something to dispatch to.
    pub live: bool,
    pub has_children: bool,
    pub collapsed: bool,
    pub presence: Presence,
    /// The jobs and monitors a chat's own calls run (#1290): "1 job · 1 monitor"; "" for none.
    pub runs: String,
    /// How many questions the chat asks the person (#1260).
    pub asks: usize,
}

/// What the tree needs in order to be flattened. Everything is borrowed; the pane
/// owns no copy of the kernel.
pub struct Src<'a> {
    pub tree: Option<&'a TreeNode>,
    pub collapsed: &'a std::collections::HashSet<AgentId>,
    pub filter: Option<&'a str>,
    pub tasks: &'a [fantastic_host::model::Task],
    pub done: &'a std::collections::HashSet<AgentId>,
    /// Agents that ship a ratatui view.
    pub ratatui: &'a std::collections::HashSet<AgentId>,
    /// The terminal the pane shows (the cell `fantastic run` made).
    pub term: Option<&'a str>,
    /// What each chat's own calls run (#1290).
    pub runs: &'a crate::runs::Runs,
    /// The questions the chats ask the person (#1260).
    pub asks: &'a crate::asks::Asks,
}

/// Flatten the tree into the lines to draw.
///
/// A BARE GROUPING NODE IS NOT A ROW. A node with no handler (other than the
/// root) dispatches nothing and has no UI to open, so its label is noise: it
/// is not drawn, and its subtree rises one level. The grouping still exists in
/// the kernel; the sidebar just doesn't spend a row saying so.
///
/// A FILTER FLATTENS RATHER THAN PRUNES. Keeping ancestors of a match would show
/// rows the human did not search for, and hiding them would orphan the matches;
/// showing matches at depth zero is the one option that is neither.
pub fn flatten(src: &Src<'_>) -> Vec<TreeRow> {
    let Some(root) = src.tree else {
        return Vec::new();
    };
    let mut flat = Vec::new();
    root.walk(0, &mut flat);

    let needle = src.filter.map(|f| f.to_lowercase());
    let mut out = Vec::new();
    // The depth of the shallowest collapsed ancestor currently hiding rows.
    let mut hide_below: Option<u8> = None;
    // Depths of the bare grouping nodes above the current node, which lift it.
    let mut bare_above: Vec<u8> = Vec::new();

    for (node, depth) in flat {
        if let Some(d) = hide_below {
            if depth > d {
                continue;
            }
            hide_below = None;
        }
        while bare_above.last().is_some_and(|&d| d >= depth) {
            bare_above.pop();
        }
        if node.handler_module.is_none() && depth > 0 {
            bare_above.push(depth);
            continue;
        }
        let depth = depth - bare_above.len() as u8;
        let label = node
            .display_name
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| node.id.clone());

        if let Some(n) = &needle {
            if !node.id.to_lowercase().contains(n) && !label.to_lowercase().contains(n) {
                continue;
            }
        }

        let collapsed = src.collapsed.contains(&node.id);
        if collapsed && needle.is_none() {
            hide_below = Some(depth);
        }
        out.push(TreeRow {
            id: node.id.clone(),
            // A filtered list is flat: there is no parent context to indent under.
            depth: if needle.is_some() { 0 } else { depth },
            label,
            kind: PanelKind::for_agent(&node.id, src.term, src.ratatui.contains(&node.id)),
            live: node.handler_module.is_some(),
            has_children: !node.children.is_empty(),
            collapsed,
            presence: crate::presence::of(&node.id, src.tasks, src.done.contains(&node.id)),
            runs: src.runs.count(&node.id),
            asks: src.asks.count(&node.id),
        });
    }
    out
}

fn colour(p: Presence) -> ratatui::style::Color {
    match p {
        Presence::Working => theme::WORKING,
        Presence::Done => theme::DONE,
        Presence::Idle => theme::IDLE,
    }
}

/// Which row a click at screen row `y` lands on — the same scroll `render`
/// uses, so a click hits exactly the line it is on.
pub fn row_at(
    n: usize,
    sel: usize,
    area: Rect,
    filter: bool,
    view: SideView,
    folded: usize,
    y: u16,
) -> Option<usize> {
    if y < area.y || y >= area.y + area.height {
        return None;
    }
    if view == SideView::Rail {
        return crate::ui::left::agents::side::rail_row_at(n, sel, area, y);
    }
    let head = usize::from(filter);
    let footer = 1 + usize::from(view == SideView::Flat && folded > 0);
    let h = (area.height as usize).saturating_sub(head + footer);
    let top = if sel >= h && h > 0 { sel + 1 - h } else { 0 };
    let line = (y - area.y) as usize;
    let i = line.checked_sub(head).filter(|l| *l < h)? + top;
    (i < n).then_some(i)
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    f: &mut Frame<'_>,
    area: Rect,
    rows: &[TreeRow],
    sel: usize,
    focused: bool,
    filter: Option<&str>,
    view: SideView,
    folded: usize,
) {
    if view == SideView::Rail {
        crate::ui::left::agents::side::render_rail(f.buffer_mut(), area, rows, sel);
        return;
    }
    let mut lines: Vec<Line> = Vec::new();

    if let Some(q) = filter {
        lines.push(Line::from(vec![
            Span::styled("  /", Style::default().fg(theme::PROMPT)),
            Span::styled(
                q.to_string(),
                Style::default().fg(theme::FG).add_modifier(Modifier::BOLD),
            ),
            // Says how to get the whole tree back. A filter that hid everything
            // and offered no way out read as a broken pane.
            Span::styled("  Esc clears", Style::default().fg(theme::DIM)),
        ]));
    }

    // The last row is the view hint; FLAT also keeps one for `+ N system`.
    let footer = 1 + usize::from(view == SideView::Flat && folded > 0);
    let h = (area.height as usize).saturating_sub(lines.len() + footer);
    // Keep the selection on screen.
    let top = if sel >= h && h > 0 { sel + 1 - h } else { 0 };

    for (i, r) in rows.iter().enumerate().skip(top).take(h) {
        let selected = i == sel;
        let mut style = Style::default().fg(colour(r.presence));
        if selected {
            style = style.add_modifier(Modifier::REVERSED);
            if focused {
                style = style.add_modifier(Modifier::BOLD);
            }
        }
        // The expand marker only appears where there is something to expand, so a
        // leaf never looks like it is hiding work.
        let arrow = match (r.has_children, r.collapsed) {
            (true, true) => theme::FOLDED,
            (true, false) => theme::OPENED,
            _ => ' ',
        };
        let node = if view == SideView::Flat && r.depth > 0 {
            '#'
        } else if r.live {
            theme::NODE_LIVE
        } else {
            theme::NODE_BARE
        };
        let mut badge = String::new();
        if r.presence == Presence::Working {
            badge.push(theme::RUNNING);
        }
        if r.asks > 0 {
            let gap = if badge.is_empty() { "" } else { " " };
            badge += &format!("{gap}? {}", r.asks);
        }
        let text = format!(
            "{}{arrow} {node} {}{}{}",
            "  ".repeat(r.depth as usize),
            r.label,
            if badge.is_empty() {
                String::new()
            } else {
                format!("  {badge}")
            },
            // the jobs and monitors its own calls run (#1290)
            if r.runs.is_empty() {
                String::new()
            } else {
                format!("  {}", r.runs)
            }
        );
        lines.push(Line::from(Span::styled(
            crate::ui::chrome::clip_str(&text, area.width as usize),
            style,
        )));
    }

    if rows.is_empty() {
        lines.push(Line::from(Span::styled(
            if filter.is_some() {
                "  no agent matches that filter."
            } else {
                "  reading the tree…"
            },
            Style::default().fg(theme::DIM),
        )));
    }
    if view == SideView::Flat && folded > 0 {
        lines.push(Line::from(Span::styled(
            format!("    + {folded} system"),
            Style::default().fg(theme::DIM),
        )));
    }
    f.render_widget(Paragraph::new(lines), area);
    let hint = Rect {
        y: area.y + area.height.saturating_sub(1),
        height: 1,
        ..area
    };
    f.render_widget(
        Paragraph::new(Span::styled(
            if view == SideView::Flat {
                " v tree · < collapse"
            } else {
                " v flat · < collapse"
            },
            Style::default().fg(theme::DIM),
        )),
        hint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_lands_on_the_row_drawn_there() {
        let area = Rect::new(1, 1, 30, 10);
        // no filter: line 0 is row 0; the last line is the view hint
        assert_eq!(row_at(5, 0, area, false, SideView::Tree, 0, 1), Some(0));
        assert_eq!(row_at(5, 0, area, false, SideView::Tree, 0, 3), Some(2));
        assert_eq!(
            row_at(5, 0, area, false, SideView::Tree, 0, 7),
            None,
            "past the last row"
        );
        // a filter line pushes rows down by one
        assert_eq!(row_at(5, 0, area, true, SideView::Tree, 0, 1), None);
        assert_eq!(row_at(5, 0, area, true, SideView::Tree, 0, 2), Some(0));
        // scrolled: selection 20 of 30 with 9 visible lines
        assert_eq!(row_at(30, 20, area, false, SideView::Tree, 0, 1), Some(12));
    }
    use std::collections::HashSet;

    fn node(id: &str, handler: Option<&str>, children: Vec<TreeNode>) -> TreeNode {
        TreeNode {
            id: id.into(),
            parent_id: None,
            handler_module: handler.map(str::to_string),
            display_name: None,
            description: None,
            children,
        }
    }

    fn kernel() -> TreeNode {
        node(
            "kernel_state",
            Some("kernel_state.tools"),
            vec![
                node("store", Some("file_bridge.tools"), vec![]),
                node(
                    "roster",
                    Some("static_loader.tools"),
                    vec![node("ai", Some("ai_chat.tools"), vec![])],
                ),
                node(
                    "web",
                    Some("web.tools"),
                    vec![node("rest", Some("web_rest.tools"), vec![])],
                ),
            ],
        )
    }

    struct Bag {
        collapsed: HashSet<AgentId>,
        done: HashSet<AgentId>,
        ratatui: HashSet<AgentId>,
        runs: crate::runs::Runs,
        asks: crate::asks::Asks,
    }
    impl Bag {
        fn new() -> Self {
            Self {
                collapsed: HashSet::new(),
                done: HashSet::new(),
                ratatui: HashSet::new(),
                runs: crate::runs::Runs::default(),
                asks: crate::asks::Asks::default(),
            }
        }
    }

    fn flat(
        t: &TreeNode,
        b: &Bag,
        filter: Option<&str>,
        tasks: &[fantastic_host::model::Task],
    ) -> Vec<TreeRow> {
        flatten(&Src {
            tree: Some(t),
            collapsed: &b.collapsed,
            filter,
            tasks,
            done: &b.done,
            ratatui: &b.ratatui,
            term: Some("term"),
            runs: &b.runs,
            asks: &b.asks,
        })
    }

    #[test]
    fn the_whole_kernel_is_shown_including_the_plumbing() {
        let t = kernel();
        let b = Bag::new();
        let ids: Vec<_> = flat(&t, &b, None, &[]).into_iter().map(|r| r.id).collect();
        assert_eq!(
            ids,
            vec!["kernel_state", "store", "roster", "ai", "web", "rest"],
            "a transport leg is an agent and must be selectable"
        );
    }

    #[test]
    fn a_node_with_no_view_gets_the_generic_panel_whatever_its_module() {
        let t = kernel();
        let b = Bag::new();
        let rows = flat(&t, &b, None, &[]);
        let kind = |id: &str| rows.iter().find(|r| r.id == id).unwrap().kind;
        assert_eq!(kind("ai"), PanelKind::Generic);
        assert_eq!(kind("store"), PanelKind::Generic);
        assert_eq!(kind("rest"), PanelKind::Generic);
    }

    #[test]
    fn collapsing_hides_a_whole_subtree_and_nothing_more() {
        let t = kernel();
        let mut b = Bag::new();
        b.collapsed.insert("roster".into());
        let ids: Vec<_> = flat(&t, &b, None, &[]).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, vec!["kernel_state", "store", "roster", "web", "rest"]);
    }

    #[test]
    fn a_bare_grouping_node_is_not_drawn_and_its_children_rise_one_level() {
        // A bare node dispatches nothing, so its label is noise. It is not a
        // row; what it groups sits one level up.
        let t = node(
            "kernel_state",
            Some("kernel_state.tools"),
            vec![
                node(
                    "group",
                    None,
                    vec![
                        node("exec", Some("exec_bridge.tools"), vec![]),
                        node("files", Some("file_bridge.tools"), vec![]),
                    ],
                ),
                node("fs_loader", Some("static_loader.tools"), vec![]),
            ],
        );
        let b = Bag::new();
        let rows = flat(&t, &b, None, &[]);
        let got: Vec<(&str, u8)> = rows.iter().map(|r| (r.id.as_str(), r.depth)).collect();
        assert_eq!(
            got,
            vec![
                ("kernel_state", 0),
                ("exec", 1),
                ("files", 1),
                ("fs_loader", 1)
            ]
        );
        assert!(
            rows.iter().all(|r| r.live),
            "every row drawn has something to call"
        );
    }

    #[test]
    fn a_filter_flattens_to_the_matches() {
        let t = kernel();
        let b = Bag::new();
        let rows = flat(&t, &b, Some("st"), &[]);
        let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["kernel_state", "store", "roster", "rest"]);
        assert!(
            rows.iter().all(|r| r.depth == 0),
            "a filtered list has no hierarchy to indent"
        );
    }

    #[test]
    fn a_filter_ignores_collapse_so_a_match_is_never_hidden() {
        let t = kernel();
        let mut b = Bag::new();
        b.collapsed.insert("roster".into());
        let ids: Vec<_> = flat(&t, &b, Some("ai"), &[])
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, vec!["ai"]);
    }

    #[test]
    fn an_infra_loop_never_makes_an_agent_look_busy() {
        use fantastic_host::model::Task;
        let t = kernel();
        let b = Bag::new();
        let tasks = vec![Task {
            id: 1,
            agent: "rest".into(),
            parent: None,
            verb: "ws_drain".into(),
            started_at: 0.0,
        }];
        let rows = flat(&t, &b, None, &tasks);
        let rest = rows.iter().find(|r| r.id == "rest").unwrap();
        assert_eq!(rest.presence, Presence::Idle);
    }

    #[test]
    fn an_agent_with_a_view_gets_the_ratatui_kind_in_the_tree_and_the_chat_keeps_its_own() {
        let t = node(
            "root",
            Some("kernel_state.tools"),
            vec![
                node("mine", Some("my.tools"), vec![]),
                node("plain", Some("other.tools"), vec![]),
                node("chat", Some("ai_chat.tools"), vec![]),
            ],
        );
        let mut b = Bag::new();
        b.ratatui = ["mine", "chat"].iter().map(|s| s.to_string()).collect();
        let kind = |id: &str| {
            flat(&t, &b, None, &[])
                .into_iter()
                .find(|r| r.id == id)
                .unwrap()
                .kind
        };
        assert_eq!(kind("mine"), PanelKind::Ratatui);
        assert_eq!(kind("plain"), PanelKind::Generic);
        assert_eq!(kind("chat"), PanelKind::Ratatui);
    }

    #[test]
    fn an_empty_tree_renders_nothing_rather_than_inventing_a_root() {
        let b = Bag::new();
        let rows = flatten(&Src {
            tree: None,
            collapsed: &b.collapsed,
            filter: None,
            tasks: &[],
            done: &b.done,
            ratatui: &b.ratatui,
            term: Some("term"),
            runs: &b.runs,
            asks: &b.asks,
        });
        assert!(rows.is_empty());
    }
}
