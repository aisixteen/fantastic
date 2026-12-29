//! The fields a py_agent agent's record carries, beside the ones every record has
//! (issue #642): the program's settings live on the agent's own record. The record
//! stays open: the program may read other fields of its own.
//!
//! `renderer`: the path, relative to `folder`, of the ES module the page mounts for
//! the agent (`export function mount(ctx)`). A path outside the folder (absolute,
//! or with `..`) or a missing file is no renderer: the canvas then shows the
//! agent's name.
//!
//! `exec_bridge_id` and `file_bridge_id` (#935): the exec agent that runs the program
//! and the file agent that serves `folder`. The program's environment is the exec
//! agent's own (`env`, `inherit_env` on its record).

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

/// One verb of the program, as the record states it.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct Declared {
    /// What the verb does.
    doc: Option<String>,
    /// The JSON schema of its arguments.
    #[schemars(with = "Option<fantastic_kernel::verbs::SchemaWords>")]
    schema: Option<Map<String, Value>>,
}

/// The program's settings (the record is open).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {
    /// The program: one word (a path, or a name found on PATH); never a shell line.
    #[schemars(length(min = 1))]
    pub command: Option<String>,
    /// The program's arguments.
    pub args: Option<Vec<String>>,
    /// The program's verbs: verb → `{doc, schema}` (`{}` only with a `renderer`).
    #[schemars(with = "Option<std::collections::BTreeMap<String, Declared>>")]
    pub verbs: Option<Map<String, Value>>,
    /// The ES module the page mounts, relative to `folder`.
    pub renderer: Option<String>,
    /// The program's folder, a path under the file agent's root: where `renderer` is read and a starter's files go.
    #[schemars(length(min = 1))]
    pub folder: Option<String>,
    /// The exec agent that runs the program, and no other: its `cwd` (the same folder as `folder`), `allowed`, `env` and `inherit_env` are the program's, and the program calls other agents as it, by its `can`. Its `can` holds this agent's id: call [result]. One that is not below this agent needs a line here: call [watch, start, stop, status, tail, call].
    #[schemars(length(min = 1))]
    pub exec_bridge_id: Option<String>,
    /// The file agent that serves `folder`. One that is not below this agent needs a line here: call [list, read_stream, watch, watch_path, unwatch_path], and with a `starter` also mkdir and write.
    #[schemars(length(min = 1))]
    pub file_bridge_id: Option<String>,
    /// Start the program again when it exits on its own (not when the agent is deleted or the
    /// kernel stops), after a backoff: 1 s, doubling to 60 s while it keeps exiting within a
    /// minute of its start. Absent or false: nothing respawns.
    pub restart: Option<bool>,
    /// The starter the agent is born from (`python_agent`): at its first boot it writes the
    /// starter's files into `folder` (a new folder) and takes the starter's `command`,
    /// `args`, `verbs` and `renderer` on its own record.
    #[schemars(length(min = 1))]
    pub starter: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record, open);
