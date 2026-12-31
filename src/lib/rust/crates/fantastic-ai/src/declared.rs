//! THE VERBS OF AN AI CHAT AND OF A PROVIDER, DECLARED ONCE (issue #642): one struct per
//! verb — its fields are the arguments, `Option` for the optional ones, `///` for what
//! each is — then `verbs!` lists them (the chat's in [`chat`]). The generated
//! entry ([`fantastic_kernel::verbs::Parse`]) refuses a call whose arguments are not
//! these, by name, before any handler runs: a handler only ever sees the typed `Call`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

fn default_recall_limit() -> i64 {
    20
}

fn default_grep_limit() -> i64 {
    100
}

fn default_grep_width() -> i64 {
    200
}

/// Start a new incarnation: lazy — it never loads the conversation, it checks the record names a memory store and marks the view for rebuilding (the first call reads the head from the store). It reads only whether the agent is paused, and a paused agent says `paused` in its `status`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

/// An image of a `send`: a file read through the chat's `file_bridge_id`, or a ref kept in its store. Exactly one of the two.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Image {
    /// A path on the chat's file bridge.
    pub path: Option<String>,
    /// A ref of an image already kept in the chat's store.
    #[serde(rename = "ref")]
    pub image_ref: Option<String>,
}

/// Send this agent a message: it is stored at once and read by the agent's next pass, which starts now when none runs; a message that lands while a pass runs is read by the next one. The conversation is this agent's own (its memory store). Nothing waits for the model: the answer, if the agent gives one, is its own later message. Returns {accepted, re, client_id} (`re`: the stored row's id).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Send {
    /// The message.
    pub text: String,
    /// Who sent it: the client (a terminal, a tab) whose view filters by it.
    #[schemars(schema_with = "fantastic_kernel::inquiry::client_id")]
    pub client_id: String,
    /// Images that ride this message.
    pub images: Option<Vec<Image>>,
    /// Harness text, not a message: stored as a notice, honoured only on a send to self.
    pub notice: Option<bool>,
    /// A reply to a call of a previous incarnation: recorded, never read by a pass.
    pub late: Option<bool>,
    /// The sending pass's message id.
    pub msg: Option<i64>,
    /// The message id this one answers.
    pub re: Option<i64>,
    /// Every recipient of the message this one is a copy of.
    pub to: Option<Vec<String>>,
    /// The stream this message was previewed as.
    pub stream_id: Option<String>,
    /// Cut the reply in flight now: what it wrote is kept, folded, and this message is read at once.
    pub force: Option<bool>,
    /// The ids of the agents that sent this call on, for the recursion guard.
    #[serde(rename = "_call_stack")]
    pub call_stack: Option<Vec<String>>,
}

/// Stop this agent's in-flight generation: the provider stream closes, open parts abort, the pass keeps a `[stopped by <you>]` marker. Returns {stopped}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    /// A part of the generation in flight; unknown, nothing stops.
    pub stream_id: Option<String>,
}

/// Pause this agent: stop its in-flight generation and hold every message sent to it, in order, until `resume`. Returns {paused, held}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pause {
    /// Why — kept on the pause row.
    pub reason: Option<String>,
}

/// Resume this agent: write one resumed row, then ONE pass reads every message held (stored as it arrived; nothing is re-sent). Returns {resumed, released}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    /// Text added to the resumed row.
    pub note: Option<String>,
}

/// Set this chat up in its own conversation: the setup backend its record names (`setup_aibackend_id`) answers from here on, reads what the chat runs on and asks what to change; the chat's own model answers again once it is done. A reply being written is stopped. Returns {setup, backend}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Setup {}

/// A view of this agent's conversation exactly as it HOLDS it in memory: its head, read from the store when it holds none yet. OLDEST FIRST: a page starts at the oldest row, and `next` is the cursor for `after` (newer rows). For the newest rows ask `history`. Returns {rows, next, total}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rows {
    /// A row id: the page starts with the rows newer than it.
    pub after: Option<i64>,
    /// At most this many rows, from the oldest (or from `after`).
    #[schemars(range(min = 1))]
    pub limit: Option<i64>,
}

/// Ask this agent an inquiry: accepted at once ({accepted, re, request_id}); the answer it later gives with `inquiry_answer` reaches the asker as a message under the inquiry's pid. Sent by the chat to itself, it asks the person: accepted with the question ({accepted, re, request_id, text, kind}), shown in this chat until a message with that `re` answers it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inquiry {
    /// The question.
    #[schemars(length(min = 1))]
    pub text: String,
    /// How it is answered: text, single, multi or confirm.
    pub kind: Option<String>,
    /// The choices of a single or multi question.
    pub options: Option<Vec<String>>,
    /// The action a confirm question asks to endorse.
    pub action: Option<Map<String, Value>>,
    /// The asker's own tag, echoed in the reply.
    pub request_id: Option<String>,
    /// Whose conversation the answer returns to.
    #[schemars(schema_with = "fantastic_kernel::inquiry::client_id")]
    pub reply_client_id: String,
}

/// The conversation at DIGEST resolution, paged: the NEWEST page first (oldest first within it); `next` is the cursor for `before` (older rows), or with `after` for `after` (newer rows). With `fold`, that fold's title and summary and its members. A row's text is behind `recall` and `grep`. Returns {rows, next, total, fold?}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct History {
    /// A fold or clear id: list ITS members instead.
    pub fold: Option<i64>,
    /// At most this many rows; absent, as many as fit inline.
    #[schemars(range(min = 1))]
    pub limit: Option<i64>,
    /// A row id: page forward, rows newer than it.
    pub after: Option<i64>,
    /// A row id: page back, the newest rows that stand before it.
    pub before: Option<i64>,
}

/// Show an agent as a card in this chat, at this place in the conversation, drawn by its bundle's renderer; stored as a row, so it survives a reload. Returns {embedded, row, card, hint}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Embed {
    /// The agent to show; its bundle has a renderer.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// Take the card of an agent out of this chat: a tombstone row; the agent is never touched. Returns {unembedded}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Unembed {
    /// The agent whose card goes.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// A privacy-filtered snapshot of the pass in flight: full text only for the asking client's own entry. Answers at once.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Status {
    /// The asking client; absent, the snapshot redacts text everywhere.
    pub client_id: Option<String>,
}

/// The context-budget posture, the last overflow projection and the model's derived reaction to it, and a `cache` part: the last pass's prompt tokens, cache_read and cache_write, the render cache's kept and kept_endpoint, counts of its misses, the thread's totals and its hit ratio.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextStatus {}

/// The cache use of every chat your `can` lines let you call `context_status` on: each one's totals and hit ratio, and a grand total. A chat you may not read is not counted or named. Returns {chats, total}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CacheUsage {}

/// Page messages back from the DURABLE store — the full conversation, anything compaction dropped is one call away. Read-only. Returns {messages, total, truncated, note?}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recall {
    /// A row id: that row whole (query, limit and before are then ignored).
    pub id: Option<i64>,
    /// A substring of a serialized message, tool args and replies included.
    #[schemars(length(min = 1))]
    pub query: Option<String>,
    /// At most this many messages.
    #[schemars(range(min = 1, max = 100))]
    #[serde(default = "default_recall_limit")]
    pub limit: i64,
    /// A store index: page backward from it.
    pub before: Option<i64>,
}

/// Find the LINE that mentions something ANYWHERE in memory — every row ever written or received, behind every clear, inside every fold, the thinking your answers kept, and the reply bodies still held. Each hit names its source: `kind` thinking | answer | reply | message | fold, `id` the row (a held body's pid), `line` in it, the row's `role` and `ts`, and for a reply `from` (the agent that replied) and `verb`. Newest first. Returns {matches:[{id, line, kind, role?, ts?, from?, verb?, text}], total, truncated}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Grep {
    /// A case-insensitive substring.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub query: String,
    /// Row, pid or fold ids to search; a fold id searches its members.
    pub ids: Option<Vec<i64>>,
    /// At most this many matches.
    #[schemars(range(min = 1, max = 100))]
    #[serde(default = "default_grep_limit")]
    pub limit: i64,
    /// Characters of each matched line.
    #[schemars(range(min = 20, max = 20000))]
    #[serde(default = "default_grep_width")]
    pub width: i64,
}

/// Rebuild this agent's VIEW from its store: fold a head longer than the budget, fit it, ask the model which rows it wants in full, persist the id list. Returns {kept, expanded, dropped, folded, budget, why, degraded}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextRecall {
    /// Mechanical fit only — no model call.
    pub dry: Option<bool>,
}

/// Start a NEW THREAD on the same store: one clear-fold row whose members are every row since the previous clear; nothing is deleted. Returns {cleared, rows}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextClear {
    /// A sentence naming the thread (whitespace-collapsed, 200 characters).
    pub why: Option<String>,
}

/// Fold a range of consecutive rows of your view into ONE fold row; its members stay reachable by `history`, `recall` and `grep`. Returns {folded, rows, summarized}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextFold {
    /// The first row of the range; absent, the first row after the last fold or clear.
    pub from: Option<i64>,
    /// The last row of the range; absent, the last row of the view.
    pub to: Option<i64>,
    /// The fold's text, used verbatim; absent, the fold summarizer writes it.
    #[schemars(length(min = 1))]
    pub summary: Option<String>,
}

/// Compact this agent's OWN store: drop the rows the model can no longer see and keep every fold. Refused while a pass runs. Returns {pruned, kept_folds, unanchored}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextForget {
    /// Also drop every row before the last clear.
    pub include_cleared: Option<bool>,
}

/// Start a CHILD of this agent, or of `parent_id`: a copy of its record (`can` included), with `fields` set instead of the copy, checked as the asker. `fork` also copies its conversation. Returns {id} (and {copied, at} with `fork`).
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Subagent {
    /// The new agent's id (made up when absent).
    pub id: Option<String>,
    /// The new agent's name.
    pub name: Option<String>,
    /// The agent the new one is made under, this agent when absent; its parent puts the copy beside it. The asker needs a `create` line over it, and the new agent's lines are capped by it.
    pub parent_id: Option<String>,
    /// Record fields set instead of the copy. A `handler_module` of another bundle makes that bundle's record win over the copy; its `can` is that bundle's lines, this agent's, and `send` on the new agent's parent.
    pub fields: Option<Map<String, Value>>,
    /// Also copy this agent's conversation, up to `at` or its last finished pass.
    pub fork: Option<bool>,
    /// With `fork`: the row to copy up to, a pass boundary outside any fold (a `mark`, see `fork_points`).
    pub at: Option<i64>,
}

/// Mark THIS agent's history at its newest row, a pass boundary outside any fold, so `subagent {fork, at}` there is always valid. The last 20 marks are kept. Returns {marked, at, label}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    /// The mark's name.
    #[schemars(length(min = 1))]
    pub label: String,
    /// A note kept with it.
    pub note: Option<String>,
    /// A free-form tag, such as a repo commit.
    pub version: Option<String>,
}

/// Which marks `fork_points` lists.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkFilter {
    /// A substring of the label.
    pub label: Option<String>,
    /// The exact version.
    pub version: Option<String>,
}

/// THIS agent's marks, oldest first. Returns {points:[{agent, at, label, note, version, rows_after, model, warm}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkPoints {
    /// Which marks.
    pub filter: Option<ForkFilter>,
}

/// Announce every row this agent appends to YOUR inbox as {type:'row', source, row:{id, kind, role, bytes}} — content-free; an assistant row adds its `cost` (the pass's and the chat's running cost); with `body` the row's `content` too. Needs a registered inbox. Returns {watching, watcher, body}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Carry the rows' content.
    pub body: Option<bool>,
    /// An inbox id to deliver to (operator only).
    pub watcher: Option<String>,
}

/// Stop announcing rows to you. Returns {watching:false}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Unwatch {
    /// The inbox to stop (operator only).
    pub watcher: Option<String>,
}

/// The open questions this chat asked the person (its own `inquiry`), read from its history. Returns {inquiries:[{re, asker, text, kind, options, request_id, ts}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inquiries {}

/// An image of a `complete` request, as kept in the chat's store.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageRef {
    /// The ref the chat kept it under.
    #[serde(rename = "ref")]
    pub image_ref: String,
    /// Its media type.
    pub media_type: String,
}

/// One stateless completion pass: no memory, no calls, no conversation kept. Each content token is emitted on this agent's stream as {type:'provider_token', rid, text}. Returns {rid, model, prompt_tokens, completion_tokens, stop_reason, text} — `text` the whole answer, what the caller reads — or {rid, error, kind, reason, retry_after, text}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Complete {
    /// Role and content, as ai_core assembles them (required, except on the call that carries an image).
    pub messages: Option<Vec<Map<String, Value>>>,
    /// An image of the request, its bytes the body of this call (a provider that takes images).
    pub image: Option<ImageRef>,
    /// The model of this pass; absent, this provider's default model.
    pub model: Option<String>,
    /// The calling chat's call form (#1149): the form this pass's answer is read in, and a prompt-rendering provider writes the how-to in; absent, json.
    pub call_form: Option<crate::record::CallForm>,
    /// A side call's own output bound (a fold summary); absent, the pass is the chat's pass, bounded by this provider's max_tokens.
    pub max_tokens: Option<i64>,
    /// The calling chat's repeat check (#1192), its record's `repeat_check` map as it stands: read with this pass's model; absent, none.
    pub repeat_check: Option<Map<String, Value>>,
    /// Tags every token event.
    #[schemars(length(min = 1))]
    pub rid: String,
}

/// The models this provider serves and its default. Returns {models, default}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Models {}

/// What this provider's models can do: {capabilities: {<model>: {images, max_images, max_bytes, max_pixels}}, model}. A chat asks it at its first pass and whenever its provider or model changes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {}

/// Set this provider's default model (one of `models` when the list is known); it serves a direct `complete` that names no model; a chat must have its own `model` set. Returns {default}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetDefaultModel {
    /// The model name.
    #[schemars(length(min = 1))]
    pub model: String,
}

/// Every verb of an AI chat: the entry the chat bundle's agents answer.
pub mod chat {
    use super::*;

    fantastic_kernel::verbs! {
        texts: crate::SCHEMA_TEXTS;
        "boot" => Boot,
        "send" => Send,
        "stop" => Stop,
        "pause" => Pause,
        "resume" => Resume,
        "setup" => Setup,
        "rows" => Rows,
        "inquiry" => Inquiry,
        "history" => History,
        "embed" => Embed,
        "unembed" => Unembed,
        "status" => Status,
        "context_status" => ContextStatus,
        "cache_usage" => CacheUsage,
        "recall" => Recall,
        "grep" => Grep,
        "context_recall" => ContextRecall,
        "context_clear" => ContextClear,
        "context_fold" => ContextFold,
        "context_forget" => ContextForget,
        "subagent" => Subagent,
        "mark" => Mark,
        "fork_points" => ForkPoints,
        "watch" => Watch,
        "unwatch" => Unwatch,
        "inquiries" => Inquiries,
    }
}

/// Every verb of a provider backend: what its agents answer (a chat's verbs belong to
/// an `ai_chat.tools` agent that names the provider; it completes here).
pub mod provider {
    use super::*;

    fantastic_kernel::verbs! {
        texts: crate::SCHEMA_TEXTS;
        "boot" => Boot,
        "complete" => Complete,
        "capabilities" => Capabilities,
        "models" => Models,
        "set_default_model" => SetDefaultModel,
    }
}

/// The agent's token usage since it was created, and since its kernel started
/// (`usage_since_boot`): requests, prompt_tokens, output_tokens.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageVerb {
    /// `true` returns the counts, then zeroes them.
    pub reset: Option<bool>,
}

/// Every verb of a provider backend that also counts its usage ([`crate::usage`]): the
/// [`provider`] verbs and `usage`.
pub mod metered {
    use super::*;

    fantastic_kernel::verbs! {
        texts: crate::SCHEMA_TEXTS;
        "boot" => Boot,
        "complete" => Complete,
        "capabilities" => Capabilities,
        "models" => Models,
        "set_default_model" => SetDefaultModel,
        "usage" => UsageVerb,
    }

    impl Call {
        /// The [`provider`](super::provider) call this is, or a `usage` call's arguments.
        ///
        /// # Errors
        /// A `usage` call: its arguments.
        pub fn provider(self) -> Result<super::provider::Call, UsageVerb> {
            use super::provider::Call as P;
            Ok(match self {
                Call::Reflect(a) => P::Reflect(a),
                Call::Boot(a) => P::Boot(a),
                Call::Complete(a) => P::Complete(a),
                Call::Capabilities(a) => P::Capabilities(a),
                Call::Models(a) => P::Models(a),
                Call::SetDefaultModel(a) => P::SetDefaultModel(a),
                Call::UsageVerb(a) => return Err(a),
            })
        }
    }
}
