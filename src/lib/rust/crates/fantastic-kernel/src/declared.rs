//! WHAT THE KERNEL DECLARES ITSELF (issue #642): its own verbs, the verbs every agent
//! answers, and the record fields every agent carries. The same declarations as a
//! bundle's ([`crate::verbs`]) — the kernel answers its own verbs through the same shared entry as any agent,
//! and `reflect` renders them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A task or execution named by its id, or by the name a caller gave its own execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum IdOrName {
    /// The numeric id.
    Id(i64),
    /// The name the caller gave its own execution (text is never read as a number).
    Name(String),
}

impl From<i64> for IdOrName {
    fn from(n: i64) -> Self {
        Self::Id(n)
    }
}

impl From<String> for IdOrName {
    fn from(s: String) -> Self {
        Self::Name(s)
    }
}

impl From<&str> for IdOrName {
    fn from(s: &str) -> Self {
        Self::Name(s.to_string())
    }
}

impl IdOrName {
    /// The id as JSON: a number or a string.
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::Id(n) => Value::from(*n),
            Self::Name(s) => Value::from(s.as_str()),
        }
    }
}

/// The call a wire leg's hand-in carries onward: the `item` of its `inbound_call`
/// message, read once here by the kernel (the drain gate) and by the io-bridge.
#[derive(Debug, Clone, Deserialize)]
pub struct InboundItem {
    /// Who the onward call is for.
    pub target: String,
    /// The onward call's payload.
    pub payload: Value,
    /// Secret marks: dotted paths into `payload`.
    #[serde(default)]
    pub secret: Vec<String>,
}

/// A hand-in to a wire leg: the transport gives its leg an admitted frame as one
/// `inbound_call`, which the leg sends onward as itself; every other hand-in verb
/// is `Other`. An `inbound_call` that is not of this shape does not parse.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
pub enum HandIn {
    /// One admitted call.
    #[serde(rename = "inbound_call")]
    InboundCall {
        /// The call carried.
        item: InboundItem,
    },
    /// Any other verb handed to the leg.
    #[serde(other)]
    Other,
}

/// The tier of a reflect's verb docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// One line per verb (the default).
    Oneliners,
    /// The whole text of each verb.
    Detailed,
}

impl Tier {
    /// The tier as a call spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Oneliners => "oneliners",
            Tier::Detailed => "detailed",
        }
    }
}

/// What a reflect's verb docs carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// Each verb's text, by `tier`.
    Docs,
    /// Each verb's JSON schema: what a caller types its arguments by.
    Schema,
    /// Both (the default).
    All,
}

impl Part {
    /// The part as a call spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Part::Docs => "docs",
            Part::Schema => "schema",
            Part::All => "all",
        }
    }
}

/// How much wiring a `reflect` carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    /// The roster (the default).
    Distilled,
    /// The wiring detail: the full tree.
    Full,
}

/// Which tree a `reflect` carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TreeKind {
    /// The nested tree (the default).
    All,
    /// A flat index of ids.
    Ids,
    /// No tree.
    None,
}

/// Which installable bundles a `reflect` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BundlesKind {
    /// Each with its record schema.
    All,
    /// Their names.
    Ids,
}

/// THE KERNEL'S OWN VERBS, answered by the ROOT alone (address `kernel`): they act on
/// the TREE and the kernel-wide tables, so the agent a caller names is the operand,
/// not the actor.
#[allow(missing_docs)]
pub mod kernel {
    use super::*;

    /// Creates a CHILD OF `parent_id` — any agent you name (your own id grows your own subtree); 'kernel_state' for top-level. No default parent. A handler_module that is a meta bundle (`bundles/<name>/bundle.yaml` with a base and no program) runs its base, with the `record` of the bundle under your fields; The handler must be installed. Every argument beyond these is a field of that bundle's record (`reflect bundles=all` lists them), and a field it does not have is refused.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct CreateAgent {
        /// The bundle the agent runs (`file_bridge.tools`, or a bare bundle name such as `file_bridge`).
        #[schemars(length(min = 1))]
        pub handler_module: String,
        /// The agent that will OWN the new one: your own id for a tool you keep, `kernel_state` for a top-level agent.
        #[schemars(length(min = 1))]
        pub parent_id: String,
        /// Its id (one safe path segment: no separator, no `|`, not hidden, no `..`, not all digits). Absent: minted from the bundle's name.
        #[schemars(regex(pattern = "^[0-9]*[^/\\\\|.0-9](?:[^/\\\\|.]|\\.[^/\\\\|.])*\\.?$"))]
        pub id: Option<String>,
        /// Optional; passed to the parent; see the parent's docs.
        pub meta: Option<Map<String, Value>>,
        /// Agents made in the same call, each a child of the new agent.
        pub agents: Option<Vec<Map<String, Value>>>,
        /// The fields of the new agent's record — whatever its bundle's record declares.
        #[serde(flatten)]
        pub fields: Map<String, Value>,
    }

    /// EVERY FIELD YOU NAME IS REPLACED, NOT MERGED (a field you do not name is untouched), so a dict field must be sent WHOLE — `can` included: restate every line you want to keep, or the lines you omit are GONE. Each field needs an `update` (or `create`) line covering it on that agent. Every argument beyond `id` is a field of the agent's bundle's record, and a field it does not have is refused.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct UpdateAgent {
        /// The agent to update.
        #[schemars(length(min = 1))]
        pub id: String,
        /// Optional; passed to the parent; see the parent's docs.
        pub meta: Option<Map<String, Value>>,
        /// The fields to replace in its record — whatever its bundle's record declares.
        #[serde(flatten)]
        pub fields: Map<String, Value>,
    }

    /// CASCADES — deletes that agent AND ITS WHOLE SUBTREE, deepest first; refuses if any descendant carries `delete_lock`. Needs a `create` line selecting that agent.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct DeleteAgent {
        /// The agent to delete.
        #[schemars(length(min = 1))]
        pub id: String,
        /// `true` leaves the persisted memory of the whole subtree alone.
        pub keep_memory: Option<bool>,
        /// Optional; passed to the parent; see the parent's docs.
        pub meta: Option<Map<String, Value>>,
    }

    /// The live kernel-wide TASK TABLE — {tasks:[{id, agent, parent, verb, started_at}]}, one row per in-flight dispatch. Paged.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Ps {
        /// A page size: absent, everything.
        #[schemars(range(min = 1))]
        pub limit: Option<i64>,
        /// The cursor `next` of the previous page.
        pub after: Option<String>,
    }

    /// EVERY execution and what it became — named under its id, unnamed under its minted pid — {executions:[{id, target, status, attempts, retries, named, outcome?, acked?}]}, paged, scoped to what YOU originated; read from the kernel's memory store plus what is not yet flushed. `outcome` keeps the RESULT only for a named call; a dead letter keeps its error; anything else is {status, bytes} — the reply itself went to its caller. Failed/timed_out/cancelled rows are the dead-letter queue (announced by the `on_deadletter` event): inspect, retry with a NEW id if you choose, then `ack_deadletter` it — nothing is retried silently.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Ledger {
        /// A page size: absent, everything.
        #[schemars(range(min = 1))]
        pub limit: Option<i64>,
        /// The cursor `next` of the previous page.
        pub after: Option<String>,
    }

    /// Acknowledges a DEAD LETTER (failed/timed_out/cancelled) you originated: recorded in the kernel's store, it may then be pruned. Returns {acked:true, id}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct AckDeadletter {
        /// An execution id, or its name.
        pub id: IdOrName,
    }

    /// THE START SEQUENCE — the root must name `memory_store_id` (fail loud otherwise): boots the root, then that store, starts flushing the kernel's execution rows into it, then boots every other agent in registration order. Idempotent. Returns {started, store, booted:[ids]}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct KernelStart {}

    /// Kills that task AND ITS SUBTREE — the id names its own agent. Returns {cancelled:bool, killed:[…]}; the blocked caller's batch item settles as status:'cancelled'. Unknown id ⇒ {cancelled:false}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Cancel {
        /// The task's id (`ps` lists them), or the name the caller gave its own execution.
        pub task_id: IdOrName,
    }

    /// Stops the AGENTS, not the process: drains (new roots refused), sends `shutdown` to every agent advertising it, waits for in-flight work, cancels the rest. Returns {drained, shut:[ids], cancelled:[ids]}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct ShutdownAgents {}

    /// Stops the kernel PROCESS gracefully — drain, every call settles (done, or cancelled into the dead letters), the last rows flush, agents shut down, exit. Under env:'container', the container.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct KernelStop {}

    /// The RENDERER of agent `id`: the page script (`export function mount(ctx)`) and the ratatui view its bundle gives for its record, or the record's own `view.ratatui`. Needs a line on that agent (any verb). Returns {id, source, ratatui}: `source` null when its bundle draws nothing in the page, `ratatui` (the JSON view a terminal draws, see fantastic-ratatui) null when it has none.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Renderer {
        /// The agent whose renderer is read.
        #[schemars(length(min = 1))]
        pub id: String,
    }

    crate::verbs! {
        @own texts: crate::SCHEMA_TEXTS;
        "create_agent" => CreateAgent,
        "update_agent" => UpdateAgent,
        "delete_agent" => DeleteAgent,
        "ps" => Ps,
        "ledger" => Ledger,
        "ack_deadletter" => AckDeadletter,
        "kernel_start" => KernelStart,
        "cancel" => Cancel,
        "shutdown_agents" => ShutdownAgents,
        "kernel_stop" => KernelStop,
        "renderer" => Renderer,
    }
}

/// THE VERBS EVERY AGENT ANSWERS, declared once and added to each agent's own.
#[allow(missing_docs)]
pub mod common {
    use super::*;

    /// What this agent IS: identity, sentence, state, grants, the verbs it answers (one line each) — and, by flags, its subtree, the installable bundles and HOW TO CALL it: `tier`, `verb` or `part` adds the verb docs, `detailed` the full text with every argument, `part` the text (`docs`), each verb's JSON schema (`schema`) or both (`all`, the default once any of the three is given); without `verb` they carry the bundle's short `man` text. Only the verbs you may call are shown.
    #[derive(Debug, Serialize, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Reflect {
        /// `full` adds the wiring detail (the full tree).
        #[serde(skip_serializing_if = "Option::is_none")]
        pub detail: Option<Detail>,
        /// `all` (default) the nested tree, `ids` a flat id index, `none` omits it.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub tree: Option<TreeKind>,
        /// Answer with only these branches (agent ids in this agent's tree).
        #[serde(skip_serializing_if = "Option::is_none")]
        pub show_subtrees: Option<Vec<String>>,
        /// Prune these branches to a stub `{id, pruned}`.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub ignore_subtrees: Option<Vec<String>>,
        /// List only the agents running one of these handler names (or a role on it).
        #[serde(skip_serializing_if = "Option::is_none")]
        pub handler_modules: Option<Vec<String>>,
        /// The installable bundles: `all` with their record schemas, `ids` the names.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub bundles: Option<BundlesKind>,
        /// With `bundles=all`, only these bundles (names as `bundles=ids` lists them); a meta bundle's entry also carries the `record` its bundle.yaml declares (its directive and lines among them).
        #[serde(skip_serializing_if = "Option::is_none")]
        pub bundle_names: Option<Vec<String>>,
        /// A page size for `tree=ids` and `bundles`.
        #[schemars(range(min = 1))]
        #[serde(skip_serializing_if = "Option::is_none")]
        pub limit: Option<i64>,
        /// The cursor of the previous page.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub after: Option<String>,
        /// How much of each verb: `oneliners` (default) or `detailed`.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub tier: Option<Tier>,
        /// One verb's entry only.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub verb: Option<String>,
        /// What the verb docs carry: `docs`, `schema` or `all` (default).
        #[serde(skip_serializing_if = "Option::is_none")]
        pub part: Option<Part>,
        /// Optional; a read tells the parent nothing, so it is carried no further.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub meta: Option<Map<String, Value>>,
    }

    crate::verbs! {
        @own texts: crate::SCHEMA_TEXTS;
        "reflect" => Reflect,
    }
}

/// THE WEB SIDE of an agent: the `web_call` verb a bundle with a renderer declares
/// in its own `verbs!` (`"web_call" => WebCall`). Not a verb every agent answers.
#[allow(missing_docs)]
pub mod web {
    use super::*;

    /// THE WEB SIDE of this agent: the one way in from its renderer (`agent.call(payload)` in the page). `payload.type` names what the renderer asks; the agent answers only the types it codes, validates its own payload, and refuses the rest. Everything in one page is trusted (the user's responsibility).
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct WebCall {
        /// What the renderer asks: an object whose `type` names it.
        pub payload: WebPayload,
    }

    /// A renderer's payload: `type` plus its own fields.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct WebPayload {
        /// What the renderer asks.
        #[schemars(length(min = 1))]
        pub r#type: String,
        /// The payload's own fields, for the agent to validate.
        #[serde(flatten)]
        pub rest: Map<String, Value>,
    }

    /// Refusal for a `payload.type` this agent does not code: reason `unhandled`,
    /// the hint lists the types it answers.
    #[must_use]
    pub fn unknown_web(agent: &str, ty: &str, known: &[&str]) -> Value {
        crate::refusal::refusal_hint(
            crate::refusal::UNHANDLED,
            crate::refusal::text(
                "web_call.unknown_type",
                &[
                    ("agent", &fantastic_bundle::quote_str(agent)),
                    ("ty", &fantastic_bundle::quote_str(ty)),
                ],
            ),
            crate::refusal::text("web_call.unknown_type.hint", &[("known", &known.join(", "))]),
        )
    }
}

/// THE FIELDS EVERY RECORD CARRIES — read by the kernel itself.
#[allow(missing_docs)]
pub mod record {
    use super::*;

    /// The fields the kernel reads on any agent's record.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct CommonRecord {
        /// The name a view draws.
        pub display_name: Option<String>,
        /// One line saying what the agent is for; every reflect shows it.
        pub description: Option<String>,
        /// What this agent may do outside its own tree: a map of target (an agent id or `$parent`) → one level, `{call: [verbs]}`, `{update: [fields]}` or `{create: {who: [ids], what: "*" | {bundle: {field: value | "*"}}}}`, or `call` and `create` together; `*` means everything in any slot. Sent WHOLE.
        #[serde(default)]
        #[schemars(schema_with = "can_map")]
        pub can: Option<Value>,
        /// `true` refuses a delete of this agent or an ancestor.
        pub delete_lock: Option<bool>,
        /// The folder name its children live under on disk (one safe segment: no separator, no `|`, not hidden, no `..`, not all digits).
        #[serde(default = "agents_dir")]
        #[schemars(regex(pattern = "^[0-9]*[^/\\\\|.0-9](?:[^/\\\\|.]|\\.[^/\\\\|.])*\\.?$"))]
        pub children_dir: String,
        /// How a client draws the agent.
        pub view: Option<Value>,
        /// The agent that stores the kernel's execution rows (the root's).
        pub memory_store_id: Option<String>,
    }

    /// The schema of `can`: each target holds one level — `call` (a list of
    /// verbs), `update` (a list of fields) or `create` (`who`, a list of ids, and
    /// `what`, `"*"` or a map of bundle → field → value) — or `call` and `create`
    /// together.
    fn can_map(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
        let names = serde_json::json!({"type": "array", "items": {"type": "string"}});
        let create = serde_json::json!({
            "type": "object", "required": ["who", "what"], "additionalProperties": false,
            "properties": {
                "who": names,
                "what": {"anyOf": [
                    {"enum": ["*"]},
                    {"type": "object", "additionalProperties": {"type": "object"}}
                ]}
            }
        });
        serde_json::from_value(serde_json::json!({
            "type": ["object", "null"],
            "additionalProperties": {
                "oneOf": [
                    {"type": "object", "required": ["call"], "additionalProperties": false,
                     "properties": {"call": names}},
                    {"type": "object", "required": ["update"], "additionalProperties": false,
                     "properties": {"update": names}},
                    {"type": "object", "required": ["create"], "additionalProperties": false,
                     "properties": {"create": create}},
                    {"type": "object", "required": ["call", "create"], "additionalProperties": false,
                     "properties": {"call": names, "create": create}}
                ]
            }
        }))
        .expect("a can map schema")
    }

    fn agents_dir() -> String {
        "agents".to_string()
    }

    /// The folder name the children of an agent with this record live under: its own
    /// `children_dir`, else the declared default.
    #[must_use]
    pub fn children_dir(meta: &serde_json::Map<String, serde_json::Value>) -> String {
        // the record's own text is kept as written (a malformed one is refused where the
        // tree is walked, never replaced by the default); only an absent one takes the default
        match meta.get("children_dir") {
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => RECORD
                .get(&serde_json::Map::new(), "children_dir")
                .and_then(|v| v.as_str().map(str::to_string))
                .expect("children_dir declares a default"),
        }
    }

    crate::record!(texts: crate::SCHEMA_TEXTS; CommonRecord);
}

/// THE RECORD OF A BARE AGENT (no `handler_module`): the kernel is its agent, and a
/// bare agent carries whatever fields it was given — an open record.
#[allow(missing_docs)]
pub mod bare_record {
    use super::*;

    /// A bare agent's own fields: none declared, all accepted.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct BareRecord {}

    crate::record!(texts: crate::SCHEMA_TEXTS; BareRecord, open);

    /// Judge the fields of an `update_agent` patch on a bare agent: the common record,
    /// open to whatever fields it was given. The agent-side entry for a record with no bundle.
    pub fn check(
        verb: &str,
        fields: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), serde_json::Value> {
        crate::verbs::check_record(
            verb,
            &crate::refusal::text("declared.bare_agent", &[]),
            fields,
            &crate::declared::record::RECORD,
            &RECORD,
        )
    }
}

/// The kernel's own verbs, as `name → declaration`, for the root's reflect.
#[must_use]
pub fn kernel_verbs() -> &'static [crate::verbs::Verb] {
    kernel::VERBS
}

#[cfg(test)]
mod texts_tests {
    use super::{bare_record, common, kernel, record};

    // Every key in the kernel's resource file names a node of one of its verb or
    // record schemas.
    #[test]
    fn every_schema_text_reaches_a_schema() {
        let unused = crate::verbs::unused_texts(
            kernel::VERBS.iter().chain(common::VERBS),
            [&record::RECORD, &bare_record::RECORD],
        );
        assert!(unused.is_empty(), "keys in src/res/schema.txt no schema uses: {unused:?}");
    }
}
