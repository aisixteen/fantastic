//! THE LAYOUT TREE of a view group (#1099): the Rust side of the page's `dock.js`, the same
//! shapes and the same rules for the two verbs that change it (`dock`, `undock`). The tree only
//! NAMES agents: a leaf is one agent's existing view, tabs show one of their items, a split puts
//! its items side by side (`row`) or one above the other (`col`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Which way a split runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    /// Side by side.
    Row,
    /// One above the other.
    Col,
}

/// Where a drop lands on its target: the centre is a tab, an edge is a split on that side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Zone {
    /// A tab beside the target's.
    Center,
    /// A split, the new one on the left.
    Left,
    /// A split, the new one on the right.
    Right,
    /// A split, the new one above.
    Top,
    /// A split, the new one below.
    Bottom,
}

/// One node of the tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    /// One agent's own view.
    Leaf {
        /// The agent.
        id: String,
    },
    /// Items shown one at a time.
    Tabs {
        /// The index of the item shown.
        active: usize,
        /// The tabs.
        items: Vec<Node>,
    },
    /// Items shown together.
    Split {
        /// Which way they run.
        dir: Dir,
        /// Each item's share, summing to 1.
        sizes: Vec<f64>,
        /// The parts.
        items: Vec<Node>,
    },
}

impl Node {
    /// A leaf for `id`.
    #[must_use]
    pub fn leaf(id: &str) -> Node {
        Node::Leaf { id: id.to_string() }
    }

    /// The tree as the record holds it (`None`: the record names no valid tree).
    #[must_use]
    pub fn of(v: Option<&Value>) -> Option<Node> {
        serde_json::from_value(v?.clone())
            .ok()
            .and_then(Node::normalize)
    }

    /// The tree as JSON.
    #[must_use]
    pub fn json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Every agent the tree names, in order.
    #[must_use]
    pub fn members(&self) -> Vec<String> {
        match self {
            Node::Leaf { id } => vec![id.clone()],
            Node::Tabs { items, .. } | Node::Split { items, .. } => {
                items.iter().flat_map(Node::members).collect()
            }
        }
    }

    /// The tree in its one form: an agent named twice keeps its first place, an empty part is
    /// gone, a part with one item is that item, tabs in tabs and splits of one direction in
    /// each other merge, a split's sizes sum to 1. `None`: nothing is left.
    #[must_use]
    pub fn normalize(self) -> Option<Node> {
        norm(self, &mut Vec::new())
    }

    /// The tree without agent `id`.
    #[must_use]
    pub fn remove(self, id: &str) -> Option<Node> {
        prune(self, id).and_then(Node::normalize)
    }

    /// The tree with agent `id` shown: every tabs on the way to it selects it.
    #[must_use]
    pub fn select(self, id: &str) -> Node {
        match self {
            Node::Tabs { active, items } => {
                let at = items
                    .iter()
                    .position(|n| n.members().iter().any(|m| m == id))
                    .unwrap_or(active);
                Node::Tabs {
                    active: at,
                    items: items.into_iter().map(|n| n.select(id)).collect(),
                }
            }
            Node::Split { dir, sizes, items } => Node::Split {
                dir,
                sizes,
                items: items.into_iter().map(|n| n.select(id)).collect(),
            },
            leaf => leaf,
        }
    }

    /// `id` dropped on `target` at `zone`; `id` leaves wherever it was. `None`: `target` is not in
    /// the tree, or is `id` itself.
    #[must_use]
    pub fn insert(self, target: &str, zone: Zone, id: &str) -> Option<Node> {
        if target == id || !self.members().iter().any(|m| m == target) {
            return None;
        }
        // an agent already among the target's tabs is only shown
        if zone == Zone::Center && self.shares_tabs(target, id) {
            return Some(self.select(id));
        }
        let base = self.remove(id)?;
        Some(put(base, target, zone, id).normalize()?.select(id))
    }

    /// `a` and `b` are items of one tabs.
    fn shares_tabs(&self, a: &str, b: &str) -> bool {
        match self {
            Node::Leaf { .. } => false,
            Node::Tabs { items, .. } => {
                let has = |x: &str| {
                    items
                        .iter()
                        .any(|n| matches!(n, Node::Leaf { id } if id == x))
                };
                (has(a) && has(b)) || items.iter().any(|n| n.shares_tabs(a, b))
            }
            Node::Split { items, .. } => items.iter().any(|n| n.shares_tabs(a, b)),
        }
    }
}

fn prune(n: Node, id: &str) -> Option<Node> {
    match n {
        Node::Leaf { id: me } => (me != id).then_some(Node::Leaf { id: me }),
        Node::Tabs { active, items } => {
            let mut keep = Vec::new();
            let mut at = active;
            for (i, c) in items.into_iter().enumerate() {
                match prune(c, id) {
                    Some(c) => keep.push(c),
                    None if i < active => at = at.saturating_sub(1),
                    None => {}
                }
            }
            Some(Node::Tabs {
                active: at.min(keep.len().saturating_sub(1)),
                items: keep,
            })
        }
        Node::Split { dir, sizes, items } => {
            let (mut s, mut keep) = (Vec::new(), Vec::new());
            for (i, c) in items.into_iter().enumerate() {
                if let Some(c) = prune(c, id) {
                    s.push(sizes.get(i).copied().unwrap_or(1.0));
                    keep.push(c);
                }
            }
            Some(Node::Split {
                dir,
                sizes: s,
                items: keep,
            })
        }
    }
}

fn put(n: Node, target: &str, zone: Zone, id: &str) -> Node {
    match n {
        Node::Leaf { id: me } if me == target => {
            let old = Node::leaf(&me);
            let new = Node::leaf(id);
            let (dir, first) = match zone {
                Zone::Center => {
                    return Node::Tabs {
                        active: 1,
                        items: vec![old, new],
                    }
                }
                Zone::Left => (Dir::Row, true),
                Zone::Right => (Dir::Row, false),
                Zone::Top => (Dir::Col, true),
                Zone::Bottom => (Dir::Col, false),
            };
            Node::Split {
                dir,
                sizes: vec![0.5, 0.5],
                items: if first {
                    vec![new, old]
                } else {
                    vec![old, new]
                },
            }
        }
        Node::Tabs { mut items, .. }
            if zone == Zone::Center
                && items
                    .iter()
                    .any(|c| matches!(c, Node::Leaf { id: t } if t == target)) =>
        {
            let at = items
                .iter()
                .position(|c| matches!(c, Node::Leaf { id: t } if t == target))
                .unwrap_or(0);
            items.insert(at + 1, Node::leaf(id));
            Node::Tabs {
                active: at + 1,
                items,
            }
        }
        Node::Tabs { active, items } => Node::Tabs {
            active,
            items: items
                .into_iter()
                .map(|c| put(c, target, zone, id))
                .collect(),
        },
        Node::Split { dir, sizes, items } => Node::Split {
            dir,
            sizes,
            items: items
                .into_iter()
                .map(|c| put(c, target, zone, id))
                .collect(),
        },
        leaf => leaf,
    }
}

fn norm(n: Node, seen: &mut Vec<String>) -> Option<Node> {
    match n {
        Node::Leaf { id } => {
            if id.is_empty() || seen.contains(&id) {
                return None;
            }
            seen.push(id.clone());
            Some(Node::Leaf { id })
        }
        Node::Tabs { active, items } => {
            let mut out: Vec<Node> = Vec::new();
            let mut at = 0;
            for (i, c) in items.into_iter().enumerate() {
                let Some(c) = norm(c, seen) else { continue };
                if i == active {
                    at = out.len();
                }
                match c {
                    Node::Tabs {
                        active: a,
                        items: inner,
                    } => {
                        if i == active {
                            at = out.len() + a;
                        }
                        out.extend(inner);
                    }
                    c => out.push(c),
                }
            }
            match out.len() {
                0 => None,
                1 => out.pop(),
                n => Some(Node::Tabs {
                    active: at.min(n - 1),
                    items: out,
                }),
            }
        }
        Node::Split { dir, sizes, items } => {
            let mut out: Vec<(f64, Node)> = Vec::new();
            for (i, c) in items.into_iter().enumerate() {
                let Some(c) = norm(c, seen) else { continue };
                let size = sizes
                    .get(i)
                    .copied()
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .unwrap_or(1.0);
                match c {
                    Node::Split {
                        dir: d,
                        sizes: inner,
                        items: parts,
                    } if d == dir => {
                        let total: f64 = inner.iter().sum();
                        for (s, p) in inner.into_iter().zip(parts) {
                            out.push((size * s / total, p));
                        }
                    }
                    c => out.push((size, c)),
                }
            }
            match out.len() {
                0 => None,
                1 => out.pop().map(|(_, n)| n),
                _ => {
                    let total: f64 = out.iter().map(|(s, _)| s).sum();
                    let (sizes, items) = out.into_iter().map(|(s, n)| (s / total, n)).unzip();
                    Some(Node::Split { dir, sizes, items })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(ids: &[&str], active: usize) -> Node {
        Node::Tabs {
            active,
            items: ids.iter().map(|i| Node::leaf(i)).collect(),
        }
    }

    #[test]
    fn the_first_drop_on_a_lone_leaf_makes_tabs_or_a_split() {
        let t = Node::leaf("a");
        assert_eq!(
            t.clone().insert("a", Zone::Center, "b"),
            Some(tabs(&["a", "b"], 1))
        );
        assert_eq!(
            t.clone().insert("a", Zone::Left, "b"),
            Some(Node::Split {
                dir: Dir::Row,
                sizes: vec![0.5, 0.5],
                items: vec![Node::leaf("b"), Node::leaf("a")]
            })
        );
        assert_eq!(
            t.insert("a", Zone::Bottom, "b"),
            Some(Node::Split {
                dir: Dir::Col,
                sizes: vec![0.5, 0.5],
                items: vec![Node::leaf("a"), Node::leaf("b")]
            })
        );
    }

    #[test]
    fn a_drop_on_itself_or_on_a_stranger_changes_nothing() {
        assert_eq!(Node::leaf("a").insert("a", Zone::Center, "a"), None);
        assert_eq!(Node::leaf("a").insert("zz", Zone::Center, "b"), None);
    }

    #[test]
    fn an_agent_already_in_the_targets_tabs_is_selected_not_added_twice() {
        let t = tabs(&["a", "b", "c"], 0);
        assert_eq!(
            t.insert("a", Zone::Center, "c"),
            Some(tabs(&["a", "b", "c"], 2))
        );
    }

    #[test]
    fn a_split_into_a_split_of_the_same_direction_merges_with_sizes_that_sum_to_one() {
        let t = Node::Split {
            dir: Dir::Row,
            sizes: vec![0.5, 0.5],
            items: vec![Node::leaf("a"), Node::leaf("b")],
        };
        let t = t.insert("b", Zone::Right, "c").unwrap();
        let Node::Split { dir, sizes, items } = t else {
            panic!("a split")
        };
        assert_eq!((dir, items.len()), (Dir::Row, 3));
        assert!((sizes.iter().sum::<f64>() - 1.0).abs() < 1e-9, "{sizes:?}");
        assert!(
            (sizes[0] - 0.5).abs() < 1e-9 && (sizes[1] - 0.25).abs() < 1e-9,
            "{sizes:?}"
        );
    }

    #[test]
    fn a_tab_dragged_from_one_part_to_another_leaves_the_first() {
        let t = Node::Split {
            dir: Dir::Row,
            sizes: vec![0.5, 0.5],
            items: vec![tabs(&["a", "b"], 0), Node::leaf("c")],
        };
        let t = t.insert("c", Zone::Center, "b").unwrap();
        assert_eq!(t.members(), ["a", "c", "b"]);
        let Node::Split { items, .. } = &t else {
            panic!("a split")
        };
        assert_eq!(
            items[0],
            Node::leaf("a"),
            "one item left in the tabs: the item itself"
        );
        assert_eq!(items[1], tabs(&["c", "b"], 1));
    }

    #[test]
    fn remove_collapses_and_the_last_member_leaves_none() {
        assert_eq!(tabs(&["a", "b"], 1).remove("b"), Some(Node::leaf("a")));
        assert_eq!(Node::leaf("a").remove("a"), None);
        assert_eq!(
            tabs(&["a", "b", "c"], 2).remove("a"),
            Some(tabs(&["b", "c"], 1))
        );
    }

    #[test]
    fn normalize_drops_a_repeated_agent_and_clamps_the_active_tab() {
        let t = Node::Tabs {
            active: 9,
            items: vec![Node::leaf("a"), Node::leaf("a"), Node::leaf("b")],
        };
        assert_eq!(
            t.normalize(),
            Some(tabs(&["a", "b"], 0)),
            "an active tab that is none is the first"
        );
        let t = Node::Tabs {
            active: 2,
            items: vec![Node::leaf("a"), Node::leaf("a"), Node::leaf("b")],
        };
        assert_eq!(
            t.normalize(),
            Some(tabs(&["a", "b"], 1)),
            "the shown one stays shown"
        );
        assert_eq!(Node::of(Some(&serde_json::json!({"kind": "nope"}))), None);
    }
}
