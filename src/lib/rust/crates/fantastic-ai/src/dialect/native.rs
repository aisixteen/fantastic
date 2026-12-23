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
    /// The native dialects' call blocks (opener, closer), the first the hermes form's; the last
    /// is of no dialect here: a model writes it, and it is told that it is not the chat's form.
    native: Vec<(String, String)>,
    /// What stands before and after a call of a family that writes our JSON object.
    framed: std::collections::BTreeMap<String, (String, String)>,
    /// What opens each call inside a section of them, by dialect family.
    per_call: std::collections::BTreeMap<String, String>,
    /// The argument a form whose arguments are texts holds a `send`'s verb and arguments in.
    held: String,
    /// The quote mark of a family that writes values in a notation of its own.
    quote: std::collections::BTreeMap<String, String>,
    /// The tags of a family that writes values as elements.
    elements: std::collections::BTreeMap<String, Elements>,
}

/// The tags of a form whose values are elements.
#[derive(serde::Deserialize)]
struct Elements {
    /// What every one of its tags starts with: no text holds it unmarked.
    mark: String,
    /// What opens a call before its name, ends the name, and closes the call.
    call: [String; 3],
    /// What opens a named value before its name, ends the name, ends one with no content, and
    /// closes the value (the name stands before its last char).
    value: [String; 4],
    /// What opens an item, is one with no content, and closes one.
    item: [String; 3],
    /// The name an item's tags carry.
    item_name: String,
    /// The word a null is written as.
    null: String,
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

/// What stands before and after a call of the dialect `id`, whose calls are our JSON object.
pub(super) fn framed(id: &str) -> (&'static str, &'static str) {
    table()
        .framed
        .get(id)
        .map(|(o, c)| (o.as_str(), c.as_str()))
        .unwrap_or_else(|| panic!("res/dialect.json has no framed {id:?}"))
}

/// The argument a form whose arguments are texts holds what stands beside a `send`'s routing
/// in: one JSON object, so the types in it stay marked.
pub(super) fn held() -> &'static str {
    &table().held
}

/// The quote mark of the dialect `id`'s notation.
pub(super) fn quote(id: &str) -> &'static str {
    table()
        .quote
        .get(id)
        .unwrap_or_else(|| panic!("res/dialect.json has no quote {id:?}"))
}

/// The tags of the dialect `id`, whose values are elements; its grammar is `g`.
pub(super) fn tags(id: &str, g: &'static Grammar) -> super::xml::Tags<'static> {
    let e = table()
        .elements
        .get(id)
        .unwrap_or_else(|| panic!("res/dialect.json has no elements {id:?}"));
    super::xml::Tags {
        reserved: vec![e.mark.as_str()],
        call_open: &e.call[0],
        call_name_close: &e.call[1],
        call_close: &e.call[2],
        object: g.key("routing"),
        name_open: &e.value[0],
        name_close: &e.value[1],
        name_empty: &e.value[2],
        close: &e.value[3],
        named_close: true,
        item_open: &e.item[0],
        item_empty: &e.item[1],
        item_close: &e.item[2],
        item_name: &e.item_name,
        null: &e.null,
        lines: false,
    }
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
        .chain(
            table()
                .framed
                .values()
                .chain(&table().native)
                .map(|(o, c)| (o.as_str(), c.as_str())),
        )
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
