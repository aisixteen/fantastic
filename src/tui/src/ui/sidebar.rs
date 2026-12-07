//! THE SIDEBAR's renderer (`sidebar.tools`, #871): the left pane draws the tree's sidebar agent
//! as its children side by side, in the order its record's `parts` names them, each by the
//! renderer for its `handler_module` — the kernel list (`ui/kernels.rs`) and the agent list
//! (`ui/tree.rs`, `ui/side.rs`). A child it does not name, or of another type, is not drawn;
//! with no sidebar agent there is no left pane.

use std::collections::BTreeMap;

use crate::kern::model::{AgentId, Record, TreeNode};

/// One child the pane draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Kernels(AgentId),
    Agents(AgentId),
}

/// The first sidebar agent in the tree (depth first), if any.
fn sidebar(n: &TreeNode) -> Option<&TreeNode> {
    if n.handler_module.as_deref() == Some(crate::kern::sidebar::HANDLER_MODULE) {
        return Some(n);
    }
    n.children.iter().find_map(sidebar)
}

/// The parts of the tree's sidebar, left to right: its children in the order its record's
/// `parts` (in `records`) names them.
#[must_use]
pub fn parts(tree: Option<&TreeNode>, records: &BTreeMap<AgentId, Record>) -> Vec<Part> {
    let Some(s) = tree.and_then(sidebar) else { return Vec::new() };
    let named = records.get(&s.id).and_then(|r| r.meta.get("parts")).and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    named
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter_map(|id| s.children.iter().find(|c| c.id == id))
        .filter_map(|c| match c.handler_module.as_deref() {
            Some(crate::kern::kernels::HANDLER_MODULE) => Some(Part::Kernels(c.id.clone())),
            Some(crate::kern::agents::HANDLER_MODULE) => Some(Part::Agents(c.id.clone())),
            _ => None,
        })
        .collect()
}

/// TEST ONLY: the records of one sidebar `id` whose `parts` are `ids`.
#[cfg(test)]
pub(crate) fn records_with(id: &str, ids: &[&str]) -> BTreeMap<AgentId, Record> {
    let r: Record = serde_json::from_value(serde_json::json!({"id": id, "parts": ids})).expect("a record");
    BTreeMap::from([(id.into(), r)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, hm: Option<&str>, children: Vec<TreeNode>) -> TreeNode {
        TreeNode { id: id.into(), parent_id: None, handler_module: hm.map(str::to_string), display_name: None, description: None, children }
    }

    #[test]
    fn the_parts_are_the_sidebars_children_in_its_records_order() {
        let t = node("root", None, vec![
            node("user", Some("user.tools"), vec![]),
            node("sidebar", Some("sidebar.tools"), vec![
                node("agents", Some("agents.tools"), vec![]),
                node("x", Some("file_bridge.tools"), vec![]),
                node("kernels", Some("kernels.tools"), vec![]),
            ]),
        ]);
        let r = records_with("sidebar", &["kernels", "agents"]);
        assert_eq!(parts(Some(&t), &r), vec![Part::Kernels("kernels".into()), Part::Agents("agents".into())]);
        let r = records_with("sidebar", &["agents", "kernels", "x"]);
        assert_eq!(parts(Some(&t), &r), vec![Part::Agents("agents".into()), Part::Kernels("kernels".into())], "no order by type");
    }

    #[test]
    fn an_unnamed_child_is_not_drawn_and_with_no_sidebar_nothing_is() {
        let t = node("root", None, vec![node("sidebar", Some("sidebar.tools"), vec![
            node("agents", Some("agents.tools"), vec![]),
            node("kernels", Some("kernels.tools"), vec![]),
        ])]);
        assert_eq!(parts(Some(&t), &records_with("sidebar", &["agents", "user"])), vec![Part::Agents("agents".into())]);
        assert!(parts(Some(&t), &BTreeMap::new()).is_empty(), "no parts named: none drawn");
        let t = node("root", None, vec![node("agents", Some("agents.tools"), vec![])]);
        assert!(parts(Some(&t), &records_with("sidebar", &["agents"])).is_empty(), "a list with no sidebar over it: no pane");
        assert!(parts(None, &BTreeMap::new()).is_empty(), "the tree not read yet");
    }
}
