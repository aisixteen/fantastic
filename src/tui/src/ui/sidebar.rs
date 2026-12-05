//! THE SIDEBAR's renderer (`sidebar.tools`, #871): the left pane draws the tree's sidebar agent
//! as its children side by side, kernel list first ([`crate::kern::sidebar::rank`]), each by the renderer for its `handler_module`
//! — the kernel list (`ui/kernels.rs`) and the agent list (`ui/tree.rs`, `ui/side.rs`). A child
//! of another type is not drawn; with no sidebar agent there is no left pane.

use crate::kern::model::{AgentId, TreeNode};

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

/// The parts of the tree's sidebar, left to right: the kernel list, then the agent list.
#[must_use]
pub fn parts(tree: Option<&TreeNode>) -> Vec<Part> {
    let Some(s) = tree.and_then(sidebar) else { return Vec::new() };
    let mut children: Vec<&TreeNode> = s.children.iter().collect();
    children.sort_by_key(|c| crate::kern::sidebar::rank(c.handler_module.as_deref()));
    children
        .into_iter()
        .filter_map(|c| match c.handler_module.as_deref() {
            Some(crate::kern::kernels::HANDLER_MODULE) => Some(Part::Kernels(c.id.clone())),
            Some(crate::kern::agents::HANDLER_MODULE) => Some(Part::Agents(c.id.clone())),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, hm: Option<&str>, children: Vec<TreeNode>) -> TreeNode {
        TreeNode { id: id.into(), parent_id: None, handler_module: hm.map(str::to_string), display_name: None, description: None, children }
    }

    #[test]
    fn the_parts_are_the_sidebars_children_by_type_kernel_list_first() {
        let t = node("root", None, vec![
            node("user", Some("user.tools"), vec![]),
            node("sidebar", Some("sidebar.tools"), vec![
                node("agents", Some("agents.tools"), vec![]),
                node("x", Some("file_bridge.tools"), vec![]),
                node("kernels", Some("kernels.tools"), vec![]),
            ]),
        ]);
        assert_eq!(parts(Some(&t)), vec![Part::Kernels("kernels".into()), Part::Agents("agents".into())]);
    }

    #[test]
    fn with_one_child_the_other_is_not_drawn_and_with_no_sidebar_nothing_is() {
        let t = node("root", None, vec![node("sidebar", Some("sidebar.tools"), vec![node("agents", Some("agents.tools"), vec![])])]);
        assert_eq!(parts(Some(&t)), vec![Part::Agents("agents".into())]);
        let t = node("root", None, vec![node("agents", Some("agents.tools"), vec![])]);
        assert!(parts(Some(&t)).is_empty(), "a list with no sidebar over it: no pane");
        assert!(parts(None).is_empty(), "the tree not read yet");
    }
}
