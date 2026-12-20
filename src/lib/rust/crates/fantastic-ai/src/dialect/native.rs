//! The markup of the native dialects: the model families' own call blocks and the thought
//! tags their bundled templates write. None of it is the call grammar
//! ([`crate::grammar::Grammar`]): these are the strings each family's chat template and
//! parser use, whatever set is loaded.

use crate::grammar::Grammar;

/// The tag table of the bundled templates (`res/dialect.json`).
#[derive(serde::Deserialize)]
struct Table {
    /// The thought tags: (opener, closer).
    thought: Vec<(String, String)>,
    /// The native dialects' call blocks (opener, closer); the first is the hermes form's.
    native: Vec<(String, String)>,
    /// What opens each call inside a section of them, by dialect family.
    per_call: std::collections::BTreeMap<String, String>,
}

fn table() -> &'static Table {
    static TABLE: std::sync::OnceLock<Table> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("../res/dialect.json")).expect("res/dialect.json")
    })
}

/// The thought tags of the bundled templates: (opener, closer).
pub(super) fn thought_tags() -> impl Iterator<Item = (&'static str, &'static str)> {
    table()
        .thought
        .iter()
        .map(|(o, c)| (o.as_str(), c.as_str()))
}

/// What opens each call inside the calls section of the family `family` (empty: none).
pub(super) fn per_call_marker(family: &str) -> &'static str {
    if family.is_empty() {
        return "";
    }
    table()
        .per_call
        .get(family)
        .unwrap_or_else(|| panic!("res/dialect.json has no per_call {family:?}"))
}

/// The hermes form's call opener, the first of the native table.
pub(super) fn hermes_open() -> &'static str {
    &table().native[0].0
}

/// Every call block a model may write other than our JSON form (opener, closer): our XML
/// twin's, in the grammar `g`, then the native dialects'. A think closer inside one is a
/// value's text, never a thought's end ([`crate::think::stray_end`]).
pub(crate) fn native_blocks(g: &Grammar) -> Vec<(&str, &str)> {
    std::iter::once((g.call_open(), g.call_close()))
        .chain(table().native.iter().map(|(o, c)| (o.as_str(), c.as_str())))
        .collect()
}

/// The openers of every marker the active form reads as a wrapper: its call blocks, its
/// reasoning span and the bundled thought tags. A `<name>` that is none of these is prose
/// (`<div>`), never a wrapper around a call.
pub(crate) fn wrapper_openers(g: &Grammar) -> Vec<&str> {
    native_blocks(g)
        .into_iter()
        .map(|(open, _)| open)
        .chain(std::iter::once(g.think_open()))
        .chain(thought_tags().map(|(open, _)| open))
        .collect()
}
