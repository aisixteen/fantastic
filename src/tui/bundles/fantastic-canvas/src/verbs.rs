//! The verbs the canvas's host node (`canvas.tools`) declares (issue #642): one struct
//! per verb, then `verbs!` — the list the agent's own entry checks every call against,
//! and that `reflect` and `docs` render. `reflect` is declared once, in the kernel.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

/// The kernel starts the canvas: it checks its state against its children (entries with no child dropped, children with no entry placed) and from here on follows its children's create, update and delete on its own inbox. Idempotent. Answers {following: true}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

/// One direct child of this agent, made as asked; asking for an existing child of the same handler again answers it. Returns {id, …}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// The child: `handler_module`, `id` (optional) and its own record fields; no parent or grants of the caller's.
    #[schemars(schema_with = "child_record")]
    pub record: ChildRecord,
    /// Where the new cell sits on the canvas (`x`, `y`, `w`, `h`).
    #[schemars(with = "Option<crate::state::CellRect>")]
    pub meta: Option<Map<String, Value>>,
}

/// A child's record as the declared schema decodes it: the two fields the create itself
/// reads, typed, and the bundle's own fields beside them.
#[derive(Debug, Deserialize)]
pub struct ChildRecord {
    /// The bundle the child runs.
    pub handler_module: String,
    /// The child's id, when asked for.
    pub id: Option<String>,
    /// The bundle's own fields.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl ChildRecord {
    /// The whole record, as the kernel's create takes it.
    pub fn into_map(self) -> Map<String, Value> {
        let mut m = self.rest;
        m.insert("handler_module".into(), Value::String(self.handler_module));
        if let Some(id) = self.id {
            m.insert("id".into(), Value::String(id));
        }
        m
    }
}

/// Fields that make a different agent: never the caller's to set on a child.
const STRUCTURAL: [&str; 4] = ["type", "parent_id", "guid", "agents"];

/// Properties that allow no value at all (the shared engine refuses a field declared so).
fn never(keys: &[&str], props: &mut Map<String, Value>) {
    for k in keys {
        props.insert(
            (*k).to_string(),
            serde_json::json!({"enum": [], "description": crate::text("record.structural", &[])}),
        );
    }
}

/// The schema of a child's record: an object naming the bundle it runs, and carrying
/// no structural field.
fn child_record(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    let mut props = Map::new();
    props.insert(
        "handler_module".into(),
        serde_json::json!({"type": "string", "minLength": 1, "description": crate::text("record.handler_module", &[])}),
    );
    never(&STRUCTURAL, &mut props);
    serde_json::from_value(serde_json::json!({
        "type": "object",
        "required": ["handler_module"],
        "properties": props,
    }))
    .expect("a child record schema")
}

/// The schema of a stamp: an object of the caller's own fields, none structural.
fn stamp(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    let mut props = Map::new();
    never(
        &[
            "type",
            "id",
            "parent_id",
            "guid",
            "handler_module",
            "agents",
        ],
        &mut props,
    );
    serde_json::from_value(
        serde_json::json!({"type": "object", "properties": props, "default": {}}),
    )
    .expect("a stamp schema")
}
/// Delete an agent under this one, and its subtree.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Delete {
    /// The agent to delete: one under this node.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// The canvas's presets: the records the page makes and the ids it names. Returns {records: {terminal, file}, sidebar, programs}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Presets {}

/// Place a starter: a NEW python agent (a `py_agent.tools` agent with its program folder, and under it the exec agent that runs the program and the file agent that serves the folder) made from that starter. Returns {id, root, folder, kind}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Spawn {
    /// A starter to make a NEW python agent from.
    #[schemars(length(min = 1))]
    pub bundle: String,
    /// The caller's own fields for the agent, copied unread; the agent's own structure (parent, id, handler) is set after it.
    #[serde(default)]
    #[schemars(schema_with = "stamp")]
    pub stamp: Map<String, Value>,
    /// Where the new cell sits on the canvas (`x`, `y`, `w`, `h`).
    #[schemars(with = "Option<crate::state::CellRect>")]
    pub meta: Option<Map<String, Value>>,
}

/// Record the dialog of a cell's AI (its rows are already in the project's memory store); it outlives the cell. Returns {kept, name}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Keep {
    /// The cell's AI.
    #[schemars(length(min = 1))]
    pub id: String,
    /// The dialog's name; absent, the AI's id.
    #[schemars(length(min = 1), regex(pattern = "\\S"))]
    pub name: Option<String>,
}

/// Name a kept dialog. Returns {id, name}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    /// The kept dialog's AI.
    #[schemars(length(min = 1))]
    pub id: String,
    /// The new name.
    #[schemars(length(min = 1), regex(pattern = "\\S"))]
    pub name: String,
}

/// The kept dialogs. Returns {dialogs:[{id, name, live}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Dialogs {}

/// Bind a new cell to a kept dialog's live AI; an AI no longer in the tree is refused. Returns {id, root, name, shared}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reopen {
    /// The kept dialog's AI.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// A CHILD canvas `canvas_<name>` of this one, shown here as a cell: deleting this canvas deletes it. Its own cells and its own state. Open it at the page URL with `?canvas=<id>`. Returns {id}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewCanvas {
    /// The canvas's name: lowercase letters, digits and `_`; the node is `canvas_<name>`.
    #[schemars(length(min = 1), regex(pattern = "^[a-z0-9][a-z0-9_]{0,62}$"))]
    pub name: String,
}

/// Every canvas, the main one first. Returns {canvases:[{id, main, name}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Canvases {}

/// One remote MCP server as an agent under this canvas: its tools are its verbs. A key it needs is its record's. Returns {id}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddMcp {
    /// The server's MCP endpoint.
    #[schemars(length(min = 1), regex(pattern = "\\S"))]
    pub url: String,
}

/// An MCP agent's endpoint changed, then it connects and lists its tools again (`boot`). No url: a reset, it reconnects as it is. Returns {id, url}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigureMcp {
    /// An MCP agent of this canvas.
    #[schemars(length(min = 1))]
    pub id: String,
    /// A new endpoint.
    #[schemars(length(min = 1), regex(pattern = "\\S"))]
    pub url: Option<String>,
}

/// The canvas as the page draws it. Returns {canvas, display_name, cells, order, terminal_renderer}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct State {}

/// Place and size a cell. Returns the update's reply.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Move {
    /// A cell of this canvas.
    #[schemars(length(min = 1))]
    pub id: String,
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub w: f64,
    /// Its height.
    pub h: f64,
}

/// Lock a cell against delete, or unlock it; the asker's change, judged by its lines. Returns the update's reply.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    /// A cell of this canvas.
    #[schemars(length(min = 1))]
    pub id: String,
    /// True locks it.
    pub on: bool,
}

/// Hide a cell. Returns {id, place}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hide {
    /// A cell of this canvas.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// Show a hidden cell again. Returns {id, place}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Show {
    /// A cell of this canvas.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// Minimize a cell, or restore it (a toggle; it clears `max`). Returns {id, place}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Min {
    /// A cell of this canvas.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// Maximize a cell, or restore it (a toggle; it clears `min`). Returns {id, place}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Max {
    /// A cell of this canvas.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// How the canvas's terminals draw. Returns {terminal_renderer}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalRenderer {
    /// `auto`, `webgl` or `dom`.
    pub value: String,
}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "boot" => Boot,
    "state" => State,
    "move" => Move,
    "lock" => Lock,
    "hide" => Hide,
    "show" => Show,
    "min" => Min,
    "max" => Max,
    "terminal_renderer" => TerminalRenderer,
    "create" => Create,
    "delete" => Delete,
    "presets" => Presets,
    "spawn" => Spawn,
    "keep" => Keep,
    "rename" => Rename,
    "dialogs" => Dialogs,
    "reopen" => Reopen,
    "new_canvas" => NewCanvas,
    "canvases" => Canvases,
    "add_mcp" => AddMcp,
    "configure_mcp" => ConfigureMcp,
}
