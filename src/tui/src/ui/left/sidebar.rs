//! THE SIDEBAR's renderer (`sidebar.tools`, #871): the left pane draws the tree's sidebar agent
//! as its children side by side, in the order its record's `parts` names them, each by the
//! renderer its bundle name picks ([`Renderer::of`]) — the kernel list (`left/kernels.rs`) and
//! the agent list (`left/agents/`). A child it does not name, or of another bundle, is not
//! drawn; with no sidebar agent there is no left pane. Each part draws, takes keys and takes
//! clicks through its own renderer.

use std::collections::BTreeMap;

use crossterm::event::KeyEvent;
use ratatui::layout::Rect;
use ratatui::Frame;

use crate::app::{App, Focus};
use crate::ui::left::{agents, kernels, Renderer};
use fantastic_host::model::{AgentId, Record, TreeNode};

/// One child the pane draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Kernels(AgentId),
    Agents(AgentId),
}

/// The first sidebar agent in the tree (depth first), if any.
fn sidebar(n: &TreeNode) -> Option<&TreeNode> {
    if Renderer::of(n.handler_module.as_deref()) == Some(Renderer::Sidebar) {
        return Some(n);
    }
    n.children.iter().find_map(sidebar)
}

/// The parts of the tree's sidebar, left to right: its children in the order its record's
/// `parts` (in `records`) names them.
#[must_use]
pub fn parts(tree: Option<&TreeNode>, records: &BTreeMap<AgentId, Record>) -> Vec<Part> {
    let Some(s) = tree.and_then(sidebar) else {
        return Vec::new();
    };
    let named = records
        .get(&s.id)
        .and_then(|r| r.meta.get("parts"))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    named
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter_map(|id| s.children.iter().find(|c| c.id == id))
        .filter_map(|c| match Renderer::of(c.handler_module.as_deref()) {
            Some(Renderer::Kernels) => Some(Part::Kernels(c.id.clone())),
            Some(Renderer::Agents) => Some(Part::Agents(c.id.clone())),
            Some(Renderer::Sidebar) | None => None,
        })
        .collect()
}

/// The app's left pane: its tree's sidebar's parts, in order.
#[must_use]
pub fn parts_of(app: &App) -> Vec<Part> {
    parts(app.tree.as_ref(), &app.records)
}

/// The left pane's width: its parts side by side (none: no pane).
#[must_use]
pub fn width(app: &App) -> u16 {
    parts_of(app).iter().map(|p| p.width(app)).sum()
}

/// The part that holds the focus, if the focus is on the left pane.
#[must_use]
pub fn focused(app: &App) -> Option<Part> {
    parts_of(app).into_iter().find(|p| p.focus() == app.focus)
}

/// The pane: each part's border (`boxes`, as the frame laid them out) and its renderer inside.
pub fn draw(f: &mut Frame, app: &App, boxes: &[(Part, Rect)]) {
    for (p, b) in boxes {
        let focused = app.focus == p.focus();
        crate::ui::frame::frame_box(f, *b, focused, None);
        p.draw(f, app, crate::ui::frame::inner(*b), focused);
    }
}

impl Part {
    /// TEST ONLY: the renderer that draws this part.
    #[cfg(test)]
    #[must_use]
    pub fn renderer(&self) -> Renderer {
        match self {
            Part::Kernels(_) => Renderer::Kernels,
            Part::Agents(_) => Renderer::Agents,
        }
    }

    /// The focus this part holds.
    #[must_use]
    pub fn focus(&self) -> Focus {
        match self {
            Part::Kernels(_) => Focus::Kernels,
            Part::Agents(_) => Focus::Tree,
        }
    }

    /// The part's width, its border included.
    #[must_use]
    pub fn width(&self, app: &App) -> u16 {
        match self {
            Part::Kernels(_) => kernels::KERNELS_W,
            Part::Agents(_) => agents::width(app),
        }
    }

    /// The part inside its border (`area`).
    pub fn draw(&self, f: &mut Frame, app: &App, area: Rect, focused: bool) {
        match self {
            Part::Kernels(_) => kernels::draw(f, app, area, focused),
            Part::Agents(_) => agents::draw(f, app, area, focused),
        }
    }

    /// A key while this part has the focus.
    pub fn key(&self, app: &mut App, k: KeyEvent) {
        match self {
            Part::Kernels(_) => kernels::key(app, k),
            Part::Agents(_) => agents::key(app, k),
        }
    }

    /// A left click at screen row `y` inside the part's border (`area`); the focus is the caller's.
    pub fn click(&self, app: &mut App, area: Rect, y: u16) {
        match self {
            Part::Kernels(_) => kernels::click(app, area, y),
            Part::Agents(_) => agents::click(app, area, y),
        }
    }

    /// A wheel notch over the part (`up`); false when the part does not scroll.
    pub fn wheel(&self, app: &mut App, up: bool) -> bool {
        match self {
            Part::Kernels(_) => false,
            Part::Agents(_) => {
                agents::wheel(app, up);
                true
            }
        }
    }
}

/// TEST ONLY: the records of one sidebar `id` whose `parts` are `ids`.
#[cfg(test)]
pub(crate) fn records_with(id: &str, ids: &[&str]) -> BTreeMap<AgentId, Record> {
    let r: Record =
        serde_json::from_value(serde_json::json!({"id": id, "parts": ids})).expect("a record");
    BTreeMap::from([(id.into(), r)])
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_parts_are_the_sidebars_children_in_its_records_order() {
        let t = node(
            "root",
            None,
            vec![
                node("files", Some("file_bridge.tools"), vec![]),
                node(
                    "sidebar",
                    Some("sidebar.tools"),
                    vec![
                        node("agents", Some("agents.tools"), vec![]),
                        node("x", Some("file_bridge.tools"), vec![]),
                        node("kernels", Some("kernels.tools"), vec![]),
                    ],
                ),
            ],
        );
        let r = records_with("sidebar", &["kernels", "agents"]);
        assert_eq!(
            parts(Some(&t), &r),
            vec![
                Part::Kernels("kernels".into()),
                Part::Agents("agents".into())
            ]
        );
        let r = records_with("sidebar", &["agents", "kernels", "x"]);
        assert_eq!(
            parts(Some(&t), &r),
            vec![
                Part::Agents("agents".into()),
                Part::Kernels("kernels".into())
            ],
            "no order by type"
        );
    }

    #[test]
    fn a_sidebar_named_inside_a_sidebar_is_not_drawn_as_a_part() {
        let t = node(
            "root",
            None,
            vec![node(
                "sidebar",
                Some("sidebar.tools"),
                vec![
                    node("inner", Some("sidebar.tools"), vec![]),
                    node("agents", Some("agents.tools"), vec![]),
                ],
            )],
        );
        assert_eq!(
            parts(Some(&t), &records_with("sidebar", &["inner", "agents"])),
            vec![Part::Agents("agents".into())]
        );
    }

    #[test]
    fn each_part_holds_its_own_focus_and_draws_by_its_own_renderer() {
        assert_eq!(
            (
                Part::Kernels("k".into()).focus(),
                Part::Kernels("k".into()).renderer()
            ),
            (Focus::Kernels, Renderer::Kernels)
        );
        assert_eq!(
            (
                Part::Agents("a".into()).focus(),
                Part::Agents("a".into()).renderer()
            ),
            (Focus::Tree, Renderer::Agents)
        );
        let mut app = crate::ui::frame::tests::app();
        app.focus = Focus::Kernels;
        assert_eq!(focused(&app), Some(Part::Kernels("kernels".into())));
        app.focus = Focus::Panel;
        assert_eq!(focused(&app), None, "the focus is off the left pane");
        assert_eq!(width(&app), kernels::KERNELS_W + crate::ui::layout::TREE_W);
    }

    #[test]
    fn an_unnamed_child_is_not_drawn_and_with_no_sidebar_nothing_is() {
        let t = node(
            "root",
            None,
            vec![node(
                "sidebar",
                Some("sidebar.tools"),
                vec![
                    node("agents", Some("agents.tools"), vec![]),
                    node("kernels", Some("kernels.tools"), vec![]),
                ],
            )],
        );
        assert_eq!(
            parts(Some(&t), &records_with("sidebar", &["agents", "files"])),
            vec![Part::Agents("agents".into())]
        );
        assert!(
            parts(Some(&t), &BTreeMap::new()).is_empty(),
            "no parts named: none drawn"
        );
        let t = node(
            "root",
            None,
            vec![node("agents", Some("agents.tools"), vec![])],
        );
        assert!(
            parts(Some(&t), &records_with("sidebar", &["agents"])).is_empty(),
            "a list with no sidebar over it: no pane"
        );
        assert!(
            parts(None, &BTreeMap::new()).is_empty(),
            "the tree not read yet"
        );
    }

    #[test]
    fn a_named_child_draws_while_present_and_once_removed_the_other_still_draws() {
        let mut app = crate::ui::frame::tests::app();
        assert_eq!(
            parts_of(&app),
            vec![
                Part::Kernels("kernels".into()),
                Part::Agents("agents".into())
            ],
            "both present"
        );
        let without = |app: &mut App, gone: &str| {
            let tree = app.tree.as_mut().expect("a tree");
            let side = tree
                .children
                .iter_mut()
                .find(|c| c.id == "sidebar")
                .expect("the sidebar");
            side.children.retain(|c| c.id != gone);
        };
        // the sidebar still names both: the one removed is not drawn, the other is
        without(&mut app, "kernels");
        assert_eq!(
            (parts_of(&app), width(&app)),
            (
                vec![Part::Agents("agents".into())],
                crate::ui::layout::TREE_W
            )
        );
        app.tree = Some(crate::ui::frame::tests::seeded());
        without(&mut app, "agents");
        assert_eq!(
            (parts_of(&app), width(&app)),
            (vec![Part::Kernels("kernels".into())], kernels::KERNELS_W)
        );
        app.focus = Focus::Kernels;
        assert_eq!(
            focused(&app),
            Some(Part::Kernels("kernels".into())),
            "the one left keeps its focus"
        );
        without(&mut app, "kernels");
        assert_eq!(
            (parts_of(&app), width(&app)),
            (Vec::new(), 0),
            "both removed: no pane"
        );
    }
}
