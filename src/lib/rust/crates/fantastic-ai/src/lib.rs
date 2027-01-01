//! fantastic-ai — the AI agent machinery behind a [`Provider`] seam, a LIBRARY: it
//! registers no bundle. The `ai_chat.tools` bundle (crate `fantastic-ai-core`) is the
//! chat built on it ([`chat`]); each provider backend supplies its `Provider` impl and a
//! thin bundle that answers its verbs through this crate.
//!
//! An AI agent is a MACHINE WOKEN BY MESSAGES (#795, [`life`]): every message is
//! stored and acked, and one pass at a time reads every message not read yet — **no
//! loop, no agent menu, no waits**. Tool-calling IS this crate's, and RAW: the
//! provider's answer is plain text, the dialect layer ([`dialect`]) reads the model's own
//! call form out of it once, whole (calls are pure JSON, `{json}` in a stored
//! text, [`tool_parse`]), and [`route`] sends each call the answer named; each reply comes back
//! later as a message to its own `reply_to`. The model decides what to answer, when
//! and to whom. Nothing iterates on the model's behalf, and no provider's native tool
//! API is ever used.
//!
//! The other thing the backend owns, because it owns the per-client conversation,
//! is **context management**: per-client history, auto-compaction on overflow, and
//! the `recall` / `context_status` verbs (see [`projection`], [`strategies`],
//! [`context`]).
//!
//! Two layers:
//!
//!  1. PROCESS-GLOBAL STATE keyed by agent id ([`state`]): the agent's life (a pass
//!     running, the unread messages, the calls in flight), the pass's status entry,
//!     projection/compaction bookkeeping. Keyed by id so multiple backends coexist in
//!     one kernel. No task handle — the kernel's task table owns in-flight work.
//!
//!  2. PER-BACKEND CONFIG ([`agent_loop::BackendConfig`]): the caller route
//!     (cli round-trip vs per-client inbox) + error-name prefix. The
//!     [`Provider`] (built per agent by the backend) is the streaming seam. A
//!     backend's KEY is read from a credential store before each request
//!     ([`credentials`]) — never the environment, never the record.
//!
//! ## LLM backend contract
//!
//! ### Verbs
//!
//! Declared once in [`declared`] (one struct per verb); `reflect` and `docs` render
//! them. A `send` stores its message and acks (`{accepted, re, client_id}`); the pass
//! that reads it routes the model's own calls ([`route`]). A message that lands
//! while a pass runs is read by exactly one next pass.
//!
//! There is NO `interrupt` verb: a pass's request is a kernel execution (the
//! provider's `complete`), so it is cancelled with the SUBSTRATE's universal `ps` +
//! `cancel`, and the cancelled settle ends the pass as stopped (its open parts abort,
//! a marker row, `status(done, reason=cancelled)`). `stop` does the same from the
//! agent's side. Cancellation belongs to the one primitive, not to one bundle.
//!
//! ### Events (backend → caller's inbox, via the route)
//!
//! - `{type:"status", source, client_id, ts, phase, detail}` where `phase` ∈
//!   `thinking|streaming|retrying` while a pass runs; a pass ENDS on
//!   `done` (reason `ok`, `cancelled`; `waits: true` while a reply to one of its calls is
//!   still to come) or `failed` (reason `error`, `timeout`,
//!   `gave_up`); outside a call, `paused` (the pause verb, or a boot whose store says paused)
//!   and `idle` (a resume with nothing held; `waits: false`: the last reply
//!   it waited for came and woke no pass).
//! - `{type:"token", text, source, client_id}` — one per chunk.
//! - `{type:"done", source, client_id}` — final event.
//! - `{type:"context", ...}` — the compaction push half (see [`projection`]).
//! - STREAMING PARTS ([`stream_parts`]): the output split as it
//!   is written into `text` / `thinking` parts — `part_start {stream_id,
//!   source, kind, re?}` (`re`: the message this pass answers) → `part_delta {text}`
//!   (batched 50 ms) → `part_end` | `part_abort {reason}`. The live stream shows TEXT
//!   only (a call is read once, from the whole answer): every part goes where the tokens
//!   go. ANIMATION, never action: a call with no end is not a call, and a CUT pass leaves
//!   a marker row ([`stream_parts::cut_marker`]), never a half answer.
//!
//! ### Reasoning channel
//!
//! A reasoning model's deliberation arrives on a SEPARATE provider channel
//! (ollama `message.thinking`, vLLM `reasoning_content`). A provider that reads
//! only the content channel reports a reasoning pass as an EMPTY completion, so
//! every provider reads BOTH and wraps the deliberation in
//! the grammar's think markers ([`grammar::Grammar::think_open`]/[`grammar::Grammar::think_close`]) — **once per pass**. Dispatch and
//! history then read only the ANSWER (see [`think::without_thinking`]): a call
//! written inside thinking never runs.

#![deny(missing_docs)]

/// THE RATATUI VIEW every provider backend ships ([`fantastic_kernel::Handler::ratatui`]): the default model and the models the provider lists, read through its own `models` verb.
pub const PROVIDER_RATATUI: &str = include_str!("provider_ratatui.json");

/// THE PAGE'S VIEW every provider backend ships ([`fantastic_kernel::Handler::renderer`], #1461), with the backend's own
/// `needs` in its mount: the record fields it works with, which the view names when they are missing.
#[must_use]
pub fn provider_renderer(needs: &[&str]) -> String {
    include_str!("provider_renderer.js")
        .replace("[/* needs */]", &serde_json::json!(needs).to_string())
}

pub mod agent_loop;
pub mod asked;
pub mod assembly;
mod audit;
pub mod cache_usage;
pub mod caching;
pub mod call_check;
pub mod chat;
pub mod constants;
pub mod context;
pub mod credentials;
pub mod declared;
pub mod dialect;
pub mod embed;
pub mod events;
pub mod folds;
mod force;
pub mod fork;
pub mod grammar;
pub mod helpers;
pub mod history_view;
pub mod image_bytes;
mod images;
mod life;
pub mod line_summary;
pub(crate) mod machine;
pub mod memory;
mod model_format;
pub mod pause;
pub mod prices;
pub mod projection;
pub mod prompt_file;
pub mod provider;
pub mod record;
pub mod remote_provider;
pub mod repeat_check;
pub mod retrieval;
pub mod route;
pub mod row;
mod row_attrs;
mod same_answers;
pub mod setup;
pub mod state;
pub mod steps;
pub mod strategies;
pub mod stream_parts;
pub(crate) mod stream_watch;
pub mod think;
pub mod tool_parse;
pub mod usage;
pub mod usage_file;
mod used;
pub mod verbs;
pub mod view;

pub use life::waits;
pub use agent_loop::BackendConfig;
pub use constants::{CHAT_CARD_MAX_HEIGHT, USAGE_KEYS};
pub use provider::{Provider, ProviderEvent, ProviderStream};
pub use think::{without_thinking, ThinkWrap};
pub use verbs::SEND_TIMEOUT_SECS;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// The descriptions of the calls a model writes ([`tool_parse::tools`]), by key.
pub(crate) static TOOL_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/tools.txt"));

/// This crate's refusal texts, by key (#760); the older ones still owe their move here.
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_backend_helpers;
#[cfg(test)]
mod tests_context_none;
#[cfg(test)]
mod tests_credentials;
#[cfg(test)]
mod tests_decl;
#[cfg(test)]
mod tests_folds;
#[cfg(test)]
mod tests_helper_steps;
#[cfg(test)]
mod tests_model_window;
#[cfg(test)]
mod tests_pause;
#[cfg(test)]
mod tests_st306;
#[cfg(test)]
mod tests_steps;
