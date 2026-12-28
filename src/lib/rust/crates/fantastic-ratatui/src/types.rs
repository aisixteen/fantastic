//! The view's types. `Style`, `Constraint` and `Direction` are ratatui's own serde forms.

use std::collections::{BTreeMap, HashSet};

use ratatui::layout::{Constraint, Direction};
use ratatui::style::Style;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One call of the agent's own verbs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    /// The verb.
    pub verb: String,
    /// Its arguments (`$row.<path>`, `$watcher` and `$client` are filled by the front end).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub args: Map<String, Value>,
}

impl Call {
    /// The payload this call sends to the agent: `args` plus `type` = the verb, with every
    /// `$watcher` string replaced by `watcher` when one is given.
    #[must_use]
    pub fn payload(&self, watcher: Option<&str>) -> Value {
        let args = Value::Object(self.args.clone());
        let args = watcher.map_or(args.clone(), |w| crate::path::fill_watcher(&args, w));
        let mut m = match args {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        m.insert("type".to_string(), Value::from(self.verb.clone()));
        Value::Object(m)
    }
}

/// How the blocks are laid out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// The direction the blocks follow.
    pub direction: Direction,
    /// One constraint per block.
    pub constraints: Vec<Constraint>,
}

/// A piece of a line: a literal `text`, or the text at `path` in the block's reply (or in
/// the row, in a list `item` or table cell).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatatuiSpan {
    /// Literal text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Dotted path into the reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Dotted path into the same reply or row: the span is drawn only where nothing is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub without: Option<String>,
    /// The span's style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<Style>,
    /// Style by the value's text; a value not listed keeps `style`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_of: Option<BTreeMap<String, Style>>,
}

/// A table column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    /// Header text.
    pub label: String,
    /// Dotted path into the row.
    pub path: String,
    /// Column width.
    pub width: Constraint,
    /// Style by the cell's text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_of: Option<BTreeMap<String, Style>>,
}

/// A key-value table row: `label` and the text at `path` in the reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Left cell.
    pub label: String,
    /// Dotted path into the reply.
    pub path: String,
}

/// The call Enter makes on the selected row of a table or list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enter {
    /// The verb.
    pub verb: String,
    /// Its arguments; `$row.<path>` is filled from the selected row.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub args: Map<String, Value>,
    /// The block the reply goes to; absent, the views reads again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
}

/// A one-line text field: Enter sends `verb` with the typed text at the arg named `arg`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// The verb.
    pub verb: String,
    /// Its other arguments (`$client` is filled by the front end).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub args: Map<String, Value>,
    /// The argument that carries the text.
    pub arg: String,
    /// The block the reply goes to; absent, the view reads again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
}

/// Paragraph: the text at `path` of each event of type `event`, appended after the
/// block's `lines`. The appended text is emptied when an event the view's `on` maps to
/// this block arrives (the block is read again then).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Append {
    /// The event type whose text is appended.
    pub event: String,
    /// Dotted path into the event.
    pub path: String,
}

/// The widget a block is drawn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Widget {
    /// A `Paragraph`.
    Paragraph,
    /// A `Table`.
    Table,
    /// A `List`.
    List,
    /// A `Gauge`.
    Gauge,
}

/// One block: a widget in a bordered `Block`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatatuiBlock {
    /// Unique in the view.
    pub id: String,
    /// The widget.
    pub widget: Widget,
    /// The border title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The border style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<Style>,
    /// The read that fills the block: a verb of this agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<Call>,
    /// Table: path to the array of rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<String>,
    /// Table: the columns of `rows`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<Column>>,
    /// Table: one row per field, label and value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<Field>>,
    /// List: path to the array of items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<String>,
    /// List: the spans of one item, read from the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Vec<RatatuiSpan>>,
    /// Paragraph: lines of spans, read from the reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Vec<RatatuiSpan>>>,
    /// Gauge: path to a ratio 0..=1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<String>,
    /// Gauge: path to the value (with `max`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Gauge: path to the maximum (with `value`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    /// Gauge: the label spans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Vec<RatatuiSpan>>,
    /// Table / list: the call Enter makes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enter: Option<Enter>,
    /// Paragraph: a one-line text field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Input>,
    /// Paragraph: event text appended after `lines`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<Append>,
}

/// Which blocks to read again on an event: event `type` (or `*`) to block ids.
pub type On = BTreeMap<String, Vec<String>>;

/// The ratatui view of an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatatuiView {
    /// How the blocks are laid out.
    pub layout: Layout,
    /// The blocks, in layout order.
    pub blocks: Vec<RatatuiBlock>,
    /// Event type (or `*`) to the block ids read again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub on: On,
    /// A call the front end sends when it shows the agent; `$watcher` is its row inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscribe: Option<Call>,
}

impl RatatuiView {
    /// The block with `id`.
    #[must_use]
    pub fn block(&self, id: &str) -> Option<&RatatuiBlock> {
        self.blocks.iter().find(|b| b.id == id)
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        if self.layout.constraints.len() != self.blocks.len() {
            return Err(format!(
                "ratatui view: layout has {} constraints for {} blocks",
                self.layout.constraints.len(),
                self.blocks.len()
            ));
        }
        let mut seen = HashSet::new();
        for b in &self.blocks {
            if !seen.insert(b.id.as_str()) {
                return Err(format!("ratatui view: block id `{}` appears twice", b.id));
            }
            b.check()?;
        }
        for (event, ids) in &self.on {
            for id in ids {
                if !seen.contains(id.as_str()) {
                    return Err(format!("ratatui view: `on.{event}` names no block `{id}`"));
                }
            }
        }
        for b in &self.blocks {
            if let Some(a) = &b.append {
                let maps = |id: &String| *id == b.id;
                if !self.on.values().any(|ids| ids.iter().any(maps)) {
                    return Err(format!("ratatui view: block `{}` appends `{}` text, and no `on` entry names it to empty it", b.id, a.event));
                }
                if self
                    .on
                    .get(&a.event)
                    .is_some_and(|ids| ids.iter().any(maps))
                    || self.on.get("*").is_some_and(|ids| ids.iter().any(maps))
                {
                    return Err(format!("ratatui view: block `{}` appends `{}` text, and `on` empties it on that same event", b.id, a.event));
                }
            }
            if let Some(into) = b.enter.as_ref().and_then(|e| e.into.as_ref()) {
                if !seen.contains(into.as_str()) {
                    return Err(format!(
                        "ratatui view: block `{}` enter.into names no block `{into}`",
                        b.id
                    ));
                }
            }
            if let Some(into) = b.input.as_ref().and_then(|i| i.into.as_ref()) {
                if !seen.contains(into.as_str()) {
                    return Err(format!(
                        "ratatui view: block `{}` input.into names no block `{into}`",
                        b.id
                    ));
                }
            }
        }
        Ok(())
    }
}

impl RatatuiBlock {
    fn check(&self) -> Result<(), String> {
        let id = &self.id;
        let bad = |why: &str| {
            Err(format!(
                "ratatui view: block `{id}` ({:?}): {why}",
                self.widget
            ))
        };
        match self.widget {
            Widget::Table => {
                match (&self.rows, &self.columns, &self.fields) {
                    (Some(_), Some(c), None) if !c.is_empty() => {}
                    (None, None, Some(f)) if !f.is_empty() => {}
                    _ => return bad("needs `rows` with `columns`, or `fields`, and not both"),
                }
                if self.items.is_some()
                    || self.item.is_some()
                    || self.lines.is_some()
                    || self.ratio.is_some()
                    || self.value.is_some()
                    || self.max.is_some()
                    || self.label.is_some()
                    || self.input.is_some()
                    || self.append.is_some()
                {
                    return bad("holds a key of another widget");
                }
            }
            Widget::List => {
                if self.items.is_none() || self.item.is_none() {
                    return bad("needs `items` and `item`");
                }
                if self.rows.is_some()
                    || self.columns.is_some()
                    || self.fields.is_some()
                    || self.lines.is_some()
                    || self.ratio.is_some()
                    || self.value.is_some()
                    || self.max.is_some()
                    || self.label.is_some()
                    || self.input.is_some()
                    || self.append.is_some()
                {
                    return bad("holds a key of another widget");
                }
            }
            Widget::Paragraph => {
                if self.lines.is_none() && self.input.is_none() && self.append.is_none() {
                    return bad("needs `lines`, `input` or `append`");
                }
                if self.rows.is_some()
                    || self.columns.is_some()
                    || self.fields.is_some()
                    || self.items.is_some()
                    || self.item.is_some()
                    || self.ratio.is_some()
                    || self.value.is_some()
                    || self.max.is_some()
                    || self.label.is_some()
                    || self.enter.is_some()
                {
                    return bad("holds a key of another widget");
                }
            }
            Widget::Gauge => {
                let by_ratio = self.ratio.is_some() && self.value.is_none() && self.max.is_none();
                let by_share = self.ratio.is_none() && self.value.is_some() && self.max.is_some();
                if !by_ratio && !by_share {
                    return bad("needs `ratio` alone, or `value` with `max`, and not both");
                }
                if self
                    .label
                    .iter()
                    .flatten()
                    .any(|s| s.style.is_some() || s.style_of.is_some())
                {
                    return bad(
                        "a label span takes no `style` or `style_of` (the label is one text)",
                    );
                }
                if self.rows.is_some()
                    || self.columns.is_some()
                    || self.fields.is_some()
                    || self.items.is_some()
                    || self.item.is_some()
                    || self.lines.is_some()
                    || self.enter.is_some()
                    || self.input.is_some()
                    || self.append.is_some()
                {
                    return bad("holds a key of another widget");
                }
            }
        }
        for s in self.spans() {
            if s.text.is_some() == s.path.is_some() {
                return bad("a span has exactly one of `text` and `path`");
            }
        }
        Ok(())
    }

    fn spans(&self) -> impl Iterator<Item = &RatatuiSpan> {
        let lines = self.lines.iter().flatten().flatten();
        lines
            .chain(self.item.iter().flatten())
            .chain(self.label.iter().flatten())
    }
}
