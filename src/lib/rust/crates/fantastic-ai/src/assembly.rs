//! Prompt assembly: render_reflect, the two how-tos, and the per-pass message
//! list.
//!
//! The default system block states the MECHANISM (how to call, grants, replies,
//! the state lines) and a few short working rules (act early, batch, read
//! narrowly, verify before `done`, a retry cap). NO agent menu and no tree: the
//! model reflects what it needs, and the block stays the same as the tree changes. It never
//! dictates a loop or a fixed procedure. A caller that wants a different role
//! supplies its own `system_prompt`, which REPLACES this block whole.
//!
//! The wording that dictated the loop stays out and is TESTED (`the_default_
//! prompt_states_the_mechanism_not_a_strategy`): "either call
//! again or write your final answer to finish", "ORIENT FIRST", "NEVER claim you
//! don't have access". Reusing that wording because it is "tuned" would quietly
//! void every emergence result taken afterwards.

use crate::caching::Caching;
use crate::machine::{listed_entries, render_history, Rendered};
#[cfg(test)]
use crate::memory::load_history;
use crate::memory::MemoryStoreError;
use crate::model_format::map::{Env, Howto, Piece, SysBody, SysPiece};
use crate::model_format::{Decl, Section};
use crate::prompt_file::PromptFileError;
use crate::row::Row;
use crate::state::BackendState;
use fantastic_bundle::{py_split_whitespace, py_strip};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// ONE reflect field as the model reads it.
///
/// A string goes through as-is, a list of scalars is comma-joined through `str()`, and
/// anything nested is the reply's JSON collapsed onto the line (`can={"memory":{"call":
/// ["append","read"]}}`).
fn reflect_field(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items)
            if items
                .iter()
                .all(|x| !matches!(x, Value::Object(_) | Value::Array(_))) =>
        {
            items
                .iter()
                .map(crate::helpers::shown)
                .collect::<Vec<_>>()
                .join(",")
        }
        other => py_split_whitespace(&crate::tool_parse::render_reply(other)).join(" "),
    }
}

/// Render a reflect reply into a one-line `sentence  k=v  k=v` blurb.
///
/// `shift_remove`, not `remove`: with `preserve_order` on, `serde_json`'s
/// `remove` is a SWAP-remove, which would move the last key into `sentence`'s
/// slot and reorder every field the model reads.
pub fn render_reflect(v: &Value) -> String {
    let mut obj = match v.as_object() {
        Some(o) => o.clone(),
        None => return String::new(),
    };
    let sentence = obj
        .shift_remove("sentence")
        .map(|s| crate::helpers::shown(&s))
        .unwrap_or_default();
    let fields = obj
        .iter()
        .map(|(k, val)| format!("{k}={}", reflect_field(val)))
        .collect::<Vec<_>>()
        .join("  ");
    py_strip(&format!("{sentence}  {fields}")).to_string()
}

/// The fields of an agent's own reflect its system block shows.
const SELF_KEYS: [&str; 3] = ["id", "description", "memory_store_id"];

/// THE PLACEHOLDERS a system prompt may hold, filled per agent and per pass —
/// so a prompt that REPLACES the default block keeps its
/// live parts: `{self}` this agent's identity, `{store}` its memory
/// store id, `{howto}` the fixed how-to blocks. `{self}\n\n{howto}` IS the
/// default block, byte for byte. Only the
/// parts a prompt names are built; any other `{…}` stays as written.
pub const PLACEHOLDERS: [&str; 3] = ["self", "store", "howto"];

/// The placeholders `text` names (`_PLACEHOLDER.findall`).
fn named(text: &str) -> Vec<&'static str> {
    PLACEHOLDERS
        .iter()
        .copied()
        .filter(|p| text.contains(&format!("{{{p}}}")))
        .collect()
}

const SEPARATOR: &str = "\n\n";

fn piece(part: &str, text: impl Into<String>) -> SysPiece {
    SysPiece {
        part: part.to_string(),
        body: SysBody::Text(text.into()),
    }
}

/// `text` with every placeholder replaced in ONE pass, so a filled part is never
/// scanned again (`_PLACEHOLDER.sub`), told apart piece by piece: the text
/// between placeholders is `literal`, and each placeholder's value is the part it
/// names (`{store}` is the id, plain text).
fn fill(
    text: &str,
    parts: &HashMap<&'static str, SysBody>,
    literal: &'static str,
) -> Vec<SysPiece> {
    let mut out: Vec<SysPiece> = Vec::new();
    let mut run = String::new();
    let mut rest = text;
    'scan: while let Some(i) = rest.find('{') {
        run.push_str(&rest[..i]);
        let tail = &rest[i..];
        for p in PLACEHOLDERS {
            let token = format!("{{{p}}}");
            if tail.starts_with(&token) {
                if let Some(v) = parts.get(p) {
                    let named = match p {
                        "self" => Some("self_reflect"),
                        "howto" => Some("verb_docs"),
                        _ => None,
                    };
                    match (named, v) {
                        (Some(name), body) => {
                            out.push(piece(literal, std::mem::take(&mut run)));
                            out.push(SysPiece {
                                part: name.to_string(),
                                body: body.clone(),
                            });
                        }
                        (None, SysBody::Text(t)) => run.push_str(t),
                        (None, SysBody::Howto(_)) => {}
                    }
                    rest = &tail[token.len()..];
                    continue 'scan;
                }
            }
        }
        run.push('{');
        rest = &tail[1..];
    }
    run.push_str(rest);
    out.push(piece(literal, run));
    out
}

/// The live parts of the system block, built only where `need` names them.
/// `{howto}` is the how-to as sections: the pass's type writes them
/// ([`crate::model_format::map::system`]), so a type switch maps the same block again.
fn parts(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    need: &[&str],
    env: Option<Env>,
    me: &Value,
) -> HashMap<&'static str, SysBody> {
    let mut out: HashMap<&'static str, SysBody> = HashMap::new();
    if need.contains(&"self") {
        out.insert("self", SysBody::Text(self_text(self_id, me)));
    }
    let meta = crate::helpers::agent_meta(self_id, kernel);
    let store = meta
        .get("memory_store_id")
        .and_then(Value::as_str)
        .map_or_else(|| "(none)".to_string(), str::to_string);
    if need.contains(&"store") {
        out.insert("store", SysBody::Text(store.clone()));
    }
    if need.contains(&"howto") {
        // OPTIONAL SECTIONS, gated on the record: a title only earns its line
        // when titles are what survives a stripped body, the async/rows how-to
        // only when replies arrive as rows (both gated on the record),
        // and the `line_summary` line only when the record offers the call.
        // Teaching any unconditionally spends window on an affordance the agent
        // does not have.
        let flag = |k: &str| meta.get(k).and_then(Value::as_bool) == Some(true);
        // FIRST the environment (the date the thread began), then how to reach agents
        let mut sections = vec![
            Section::Env,
            Section::Send,
            Section::Reflect,
            Section::Context,
            Section::Memory,
        ];
        if flag("context_titles") {
            sections.push(Section::Titles);
        }
        if flag("context_async") {
            sections.push(Section::Async);
        }
        if flag(crate::line_summary::FIELD) {
            sections.push(Section::LineSummary);
        }
        // LAST: the working rules are what the model reads right before the task.
        sections.push(Section::Working);
        out.insert(
            "howto",
            SysBody::Howto(Howto {
                sections,
                store,
                env,
            }),
        );
    }
    out
}

/// A prompt with its placeholders filled for this agent and this pass.
/// `me`: the agent's own `reflect`.
fn render_prompt(
    text: &str,
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    literal: &'static str,
    env: Option<Env>,
    me: &Value,
) -> Vec<SysPiece> {
    let need = named(text);
    if need.is_empty() {
        return vec![piece(literal, text)];
    }
    fill(text, &parts(self_id, kernel, &need, env, me), literal)
}

/// The DEFAULT system block as `decl` writes it: `{self}\n\n{howto}` — this agent's own
/// reflect and the how-to sections its record earns. Nothing in it changes when the tree
/// does, nor with the clock (its date is the thread's first row's), so the cached prefix
/// holds for the whole conversation. Extracted so `context_recall` can MEASURE the same
/// block the next pass will carry.
///
/// # Errors
/// The memory store refused the read of the thread's first row.
#[cfg(test)]
pub(crate) async fn default_system_content(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    decl: &Decl,
) -> Result<String, MemoryStoreError> {
    let env = load_history(self_id, kernel, false)
        .await?
        .first()
        .and_then(Env::of);
    let me = self_reflect(self_id, kernel).await;
    refreshed(self_id, kernel).await;
    Ok(crate::model_format::map::system(
        decl,
        &default_pieces(self_id, kernel, env, &me),
    ))
}

/// TESTS: the agent's own `reflect`, read inline (a pass reads it as a step,
/// [`crate::steps::own_reflect`]).
#[cfg(test)]
pub(crate) async fn self_reflect(self_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
    fantastic_kernel::test_support::settled(
        kernel,
        vec![fantastic_kernel::Item::new(
            self_id.clone(),
            json!({"type": "reflect", "tree": "none"}),
        )],
    )
    .await
    .remove(0)
    .result
}

/// TESTS: the prompt file brought current, driven to its end
/// ([`crate::prompt_file::refresh`]).
#[cfg(test)]
pub(crate) async fn refreshed(self_id: &AgentId, kernel: &Arc<Kernel>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    crate::prompt_file::refresh(self_id, kernel, tx, |tx| async move {
        let _ = tx.send(());
    })
    .await;
    let _ = rx.await;
}

/// The default block as its pieces: this agent's own reflect and the how-to
/// sections, a blank line between.
fn default_pieces(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    env: Option<Env>,
    me: &Value,
) -> Vec<SysPiece> {
    let mut p = parts(self_id, kernel, &["self", "howto"], env, me);
    vec![
        SysPiece {
            part: "self_reflect".into(),
            body: p.remove("self").unwrap_or(SysBody::Text(String::new())),
        },
        piece("", SEPARATOR),
        SysPiece {
            part: "verb_docs".into(),
            body: p.remove("howto").unwrap_or(SysBody::Text(String::new())),
        },
    ]
}

/// `You are <id>. ` + this agent's own reflect `me`, cut to who it is.
pub(crate) fn self_text(self_id: &AgentId, me: &Value) -> String {
    let me = me.clone();
    // WHO YOU ARE, not how you are tuned: identity and memory — nothing that changes
    // during a run (grants change on every spawn; `reflect` reads them live). The rest of
    // the agent's own reflect (sampling, kv table, timeouts, endpoint) is operator
    // posture the model never acts on.
    let me = match me {
        Value::Object(m) => Value::Object(
            SELF_KEYS
                .iter()
                .filter_map(|k| m.get(*k).map(|v| ((*k).to_string(), v.clone())))
                .collect(),
        ),
        other => other,
    };
    crate::REFUSALS.render(
        "assembly.you_are",
        &[
            ("id", &self_id.to_string()),
            ("reflect", &render_reflect(&me)),
        ],
    )
}

/// THE system block a pass uses, as `decl` writes it: the block the run fixed at its first
/// request when there is one (`context_recall` sizes the body budget against what the
/// passes are sent), else built as below (`_system_content`). PRECEDENCE:
/// the per-call argument (this delivery) > the record's own `system_prompt` (read when the
/// block is built, once per run (#868): an `update_agent` lands when the chat restarts) > the file the record's
/// `system_prompt_file` names ([`crate::prompt_file`]) > the default block.
/// Whichever prompt is in force has its placeholders filled; none is ever
/// appended to another.
///
/// `store`: the thread's rows, as a step read them (the environment's date is its first
/// row's); the prompt file is as the pass's refresh step left it
/// ([`crate::prompt_file::refresh`]).
///
/// # Errors
/// A set `system_prompt_file` is unusable.
pub(crate) fn system_content(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    decl: &Decl,
    me: &Value,
    store: &[Row],
) -> Result<String, BlockFail> {
    // the block the run fixed at its first request, when there is one (#868): what a pass is
    // sent is what a recall sizes against
    let fixed = crate::state::state_for(kernel, self_id)
        .system_block
        .lock()
        .expect("system_block poisoned")
        .clone();
    if let Some(pieces) = fixed {
        return Ok(crate::model_format::map::system(decl, &pieces));
    }
    let env = store.first().and_then(|r| Env::of(r));
    Ok(crate::model_format::map::system(
        decl,
        &system_pieces(self_id, kernel, env, me)?,
    ))
}

/// The system block a pass uses, piece by piece: the block is their mapped texts end to
/// end. `env`: the first row of the thread.
pub(crate) fn system_pieces(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    env: Option<Env>,
    me: &Value,
) -> Result<Vec<SysPiece>, PromptFileError> {
    // THE WRAP: the record's `pre_system_prompt` goes BEFORE
    // whichever prompt is in force and `post_system_prompt` AFTER it, each
    // taken verbatim — no placeholders, and neither replaces anything.
    // Absent or null adds nothing (`_system_content`).
    let meta = crate::helpers::agent_meta(self_id, kernel);
    let inner = inner_system_pieces(self_id, kernel, env, me)?;
    let wrap = |key: &str| {
        crate::record::record_wrap_prompt(&meta, key).map(|s| vec![piece("system_text", s)])
    };
    let blank = |p: &SysPiece| match &p.body {
        SysBody::Text(t) => py_strip(t).is_empty(),
        SysBody::Howto(_) => false,
    };
    let mut out: Vec<SysPiece> = Vec::new();
    for group in [
        wrap("pre_system_prompt"),
        Some(inner),
        wrap("post_system_prompt"),
    ]
    .into_iter()
    .flatten()
    {
        if group.iter().all(blank) {
            continue;
        }
        if !out.is_empty() {
            out.push(piece("", SEPARATOR));
        }
        out.extend(group);
    }
    Ok(out)
}

/// The prompt in force, before the pre/post wrap of [`system_content`].
fn inner_system_pieces(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    env: Option<Env>,
    me: &Value,
) -> Result<Vec<SysPiece>, PromptFileError> {
    if let Some(s) =
        crate::record::record_system_prompt(&crate::helpers::agent_meta(self_id, kernel))
    {
        return Ok(render_prompt(&s, self_id, kernel, "system_text", env, me));
    }
    // Set and unusable is an `Err` — the pass fails, never the default below.
    if let Some(s) = crate::prompt_file::current(self_id, kernel)? {
        return Ok(render_prompt(&s, self_id, kernel, "prompt_file", env, me));
    }
    Ok(default_pieces(self_id, kernel, env, me))
}

/// Why a pass's block or view could not be built: the memory store failed, or a
/// set `system_prompt_file` is unusable. Either fails the pass, said so (`MemoryStoreError` /
/// `PromptFileError`, both caught by the pass).
#[derive(Debug)]
pub enum BlockFail {
    /// The memory store refused or is unreachable.
    Store(MemoryStoreError),
    /// `system_prompt_file` is set and cannot be the block.
    PromptFile(PromptFileError),
    /// A fold's summary would not fit its budget (a `context_recall` fold).
    FoldSummary(crate::strategies::fold::FoldSummaryError),
    /// A fold's anchor cannot be known (a `context_recall` fold).
    FoldAnchor(crate::folds::FoldAnchorError),
    /// A helper's task answer has not come yet (#795): the step that runs it sends the
    /// request and runs it again ([`crate::model_format::pass::drive`]).
    Pending,
}

impl From<crate::strategies::fold::FoldFail> for BlockFail {
    fn from(e: crate::strategies::fold::FoldFail) -> Self {
        match e {
            crate::strategies::fold::FoldFail::Store(e) => Self::Store(e),
            crate::strategies::fold::FoldFail::Summary(e) => Self::FoldSummary(e),
            crate::strategies::fold::FoldFail::Anchor(e) => Self::FoldAnchor(e),
            crate::strategies::fold::FoldFail::Pending => Self::Pending,
        }
    }
}

impl From<crate::model_format::pass::Pending> for BlockFail {
    fn from(_: crate::model_format::pass::Pending) -> Self {
        Self::Pending
    }
}

impl From<MemoryStoreError> for BlockFail {
    fn from(e: MemoryStoreError) -> Self {
        Self::Store(e)
    }
}

impl From<PromptFileError> for BlockFail {
    fn from(e: PromptFileError) -> Self {
        Self::PromptFile(e)
    }
}

impl From<BlockFail> for fantastic_kernel::bundle::BundleError {
    fn from(e: BlockFail) -> Self {
        match e {
            BlockFail::Store(e) => e.into(),
            BlockFail::PromptFile(e) => e.into(),
            BlockFail::FoldSummary(e) => e.into(),
            BlockFail::FoldAnchor(e) => e.into(),
            // the helper's steps answer every task request before they end
            BlockFail::Pending => {
                MemoryStoreError(crate::REFUSALS.text("helper_unanswered").to_string()).into()
            }
        }
    }
}

/// Build a pass's message list: system block + the MODEL VIEW of the persisted
/// history, whose newest rows are the messages the pass reads (stored when they
/// arrived, #795), as pieces: the pass's type writes them
/// ([`crate::model_format::map`]). A caller-supplied `system_prompt` REPLACES
/// the default system block (a caller that wants a different role, or a different
/// convention, owns it whole); absent that, the record's own `system_prompt` does;
/// the default is self-identity + the how-to sections, and NO agent menu.
///
/// The conversation is ALWAYS this agent's own (its memory store): there is no
/// caller-supplied history. The environment section's date is the thread's first row's.
///
/// Returns `(messages, store_len)`. `store_len` is how many rows the head held
/// when this view was built, and it is NOT derivable from the messages: the
/// history is a deduped/trimmed VIEW (see [`crate::history_view`]), so counting
/// the view puts the compaction reaction cursor short by exactly the rows the
/// trimmers dropped.
#[cfg(test)]
pub(crate) async fn assemble_messages(
    self_id: &AgentId,
    state: &Arc<BackendState>,
    kernel: &Arc<Kernel>,
    client_id: &str,
    caching: Caching,
) -> Result<(Vec<Value>, usize), BlockFail> {
    let _ = client_id;
    let store = load_history(self_id, kernel, false).await?;
    let store = store.into_iter().map(Row::from).collect();
    let me = self_reflect(self_id, kernel).await;
    refreshed(self_id, kernel).await;
    assemble_read(self_id, state, kernel, caching, store, &me)
        .map(|(messages, store_len, _)| (messages, store_len))
}

/// [`assemble_messages`] over `store`, the history the pass read (a step,
/// [`crate::steps::history`]), and `me`, its own `reflect`: the messages, the head's
/// length and the ids of the rows the history read held — a pass reads every message
/// stored by then, the ones that arrived after its tail was taken too.
pub(crate) fn assemble_read(
    self_id: &AgentId,
    state: &Arc<BackendState>,
    kernel: &Arc<Kernel>,
    caching: Caching,
    store: Vec<Row>,
    me: &Value,
) -> Result<(Vec<Value>, usize, Vec<i64>), BlockFail> {
    // A trimmed VIEW, not a rewrite of the store: stale whole-state reads deduped,
    // identical bodies stubbed, and answered reflects reduced to a stub — the
    // model's own distillation carries the facts forward.
    let store_len = store.len();
    let read: Vec<i64> = store
        .iter()
        .filter_map(|r| r.get("id").and_then(Value::as_i64))
        .collect();
    // THE DATE THE THREAD BEGAN: its first row's, which is the first message's; a first
    // row with no `ts` (an old or imported one) shows no date rather than the clock's. A
    // restart shows the same. An empty thread shows today's.
    let env = if store.is_empty() {
        crate::row_attrs::Stamp::now().env()
    } else {
        store.first().and_then(|r| Env::of(r))
    };
    // THE SYSTEM BLOCK IS FIXED FOR THE RUN (#868, owner 2026-12-06): built once, at the first
    // request, and replayed byte for byte; a record edit lands when the chat restarts
    let pieces = {
        let mut fixed = state.system_block.lock().expect("system_block poisoned");
        match fixed.as_ref() {
            Some(p) => p.clone(),
            None => {
                let built = system_pieces(self_id, kernel, env, me)?;
                *fixed = Some(built.clone());
                built
            }
        }
    };
    let (messages, source) = view_messages(self_id, kernel, caching, store, pieces);
    *state.view_source.lock().expect("view_source poisoned") = Some(source);
    Ok((messages, store_len, read))
}

/// The system message a request opens with: the block the run fixed at its first request,
/// else the one built now (as [`system_content`] reads it), piece by piece.
///
/// # Errors
/// A set `system_prompt_file` is unusable.
pub(crate) fn system_message(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    me: &Value,
    store: &[Row],
) -> Result<Value, BlockFail> {
    let fixed = crate::state::state_for(kernel, self_id)
        .system_block
        .lock()
        .expect("system_block poisoned")
        .clone();
    let pieces = match fixed {
        Some(p) => p,
        None => system_pieces(self_id, kernel, store.first().and_then(|r| Env::of(r)), me)?,
    };
    Ok(json!({"role": "system", "sys": pieces}))
}

/// THE REQUEST A PASS WOULD SEND over `store` now, nothing kept of it (#1401): the system
/// block the run fixed (else the one it would fix) and the model view, as
/// [`assemble_read`] builds them. A verb that asks inside the chat's conversation
/// (`context_fold`'s summary) sends these messages.
///
/// # Errors
/// A set `system_prompt_file` is unusable.
pub(crate) fn request_over(
    self_id: &AgentId,
    state: &Arc<BackendState>,
    kernel: &Arc<Kernel>,
    caching: Caching,
    store: Vec<Row>,
    me: &Value,
) -> Result<Vec<Value>, BlockFail> {
    let fixed = state
        .system_block
        .lock()
        .expect("system_block poisoned")
        .clone();
    let pieces = match fixed {
        Some(p) => p,
        None => {
            let env = if store.is_empty() {
                crate::row_attrs::Stamp::now().env()
            } else {
                store.first().and_then(|r| Env::of(r))
            };
            system_pieces(self_id, kernel, env, me)?
        }
    };
    Ok(view_messages(self_id, kernel, caching, store, pieces).0)
}

/// The messages of a request over `store` whose system block is `pieces`, and where the
/// view was read from (the context reply's `view_source`).
fn view_messages(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    caching: Caching,
    store: Vec<Row>,
    pieces: Vec<SysPiece>,
) -> (Vec<Value>, String) {
    let mut messages = vec![json!({"role": "system", "sys": pieces})];
    // THE VIEW ARRAY IS THE STATE. When a projection (or a recall) has written
    // one, the body is exactly what it chose — each listed row at its recorded
    // resolution — plus only the rows that landed AFTER it, trimmed.
    // the head the pass's history step read is cached: its view row is there
    let (store, view) = crate::machine::history_of(store, self_id, kernel);
    let listed = listed_entries(&store, view.as_ref());
    // An EMPTY ids list is a `context_clear`'s view, not a stale one: the body is
    // the store from the clear on.
    let source = match (&listed, &view) {
        (Some(_), _) => "array",
        (None, None) => "store",
        (None, Some(v)) => {
            if v.get("ids")
                .and_then(Value::as_array)
                .is_some_and(|a| a.is_empty())
            {
                "store"
            } else {
                crate::REFUSALS.text("assembly.stale_array")
            }
        }
    };
    let rendered = render_history(&store, listed.as_deref());
    let pics = Pictures::of(self_id, kernel, &store, &rendered);
    // the thought markers waiting for the next user-side message
    let mut thoughts: Vec<Piece> = Vec::new();
    for r in rendered {
        let folded = if caching.folds() && r.res == "full" {
            crate::history_view::autofold(&store, r.idx, &r.msg, self_id.as_str())
        } else {
            crate::history_view::Autofolded {
                msg: r.msg,
                form: if r.res == "full" { "whole" } else { "anchor" },
                thought: None,
            }
        };
        let (msg, form) = (folded.msg, folded.form);
        // THE IMAGES OF THE ROW: whole, a line naming them, or alt text (#622)
        let (mut msg, form) = match crate::images::parts_of(&msg) {
            Some(parts) => {
                let how = pics.form_of(r.idx, parts, form == "whole");
                let info = store[r.idx]["attributes"]["image"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let id = msg.get("id").and_then(Value::as_i64);
                (crate::machine::render(msg, &info, id, how), how.name())
            }
            None => (msg, form),
        };
        msg["form"] = json!(form);
        match msg.get("role").and_then(Value::as_str) {
            Some("assistant") => thoughts.extend(folded.thought),
            Some("user") if !thoughts.is_empty() => {
                msg = on_top(msg, std::mem::take(&mut thoughts));
                // a whole row under a thought marker: shown whole, its bytes the marker's more
                if form == "whole" {
                    msg["form"] = json!("thought");
                }
            }
            _ => {}
        }
        messages.push(msg);
    }
    (messages, source.to_string())
}

/// `message` with `markers` at the top of what it shows.
fn on_top(message: Value, markers: Vec<Piece>) -> Value {
    let mut pieces = markers;
    pieces.extend(crate::model_format::map::pieces_of(&message));
    crate::model_format::map::with_pieces(message, &pieces)
}

/// What decides how the image rows of a request show: what the chat's model can take, and
/// how many images it takes in one request. An image row is whole in EVERY request, from its
/// first send, until a compaction makes the row a placeholder (owner, 2026-12-07). A new
/// image that would pass the model's limit triggers that compaction
/// ([`crate::projection`]): the older rows go to `anchor`, the new one stays whole.
struct Pictures {
    sees: bool,
    limits: crate::images::Limits,
    /// Store indexes of the rows shown whole.
    whole: std::collections::HashSet<usize>,
}

impl Pictures {
    fn of(self_id: &AgentId, kernel: &Arc<Kernel>, store: &[Row], rendered: &[Rendered]) -> Self {
        let meta = crate::helpers::agent_meta(self_id, kernel);
        let sees = crate::images::can(&meta, crate::images::NEEDS);
        let limits = crate::images::limits(&meta);
        let mut out = Self {
            sees,
            limits,
            whole: Default::default(),
        };
        if !sees {
            return out;
        }
        // every row at full resolution is whole: the model's image limit is kept by a
        // compaction when a new image would pass it (#868), which lists the older rows at
        // `anchor`, never by dropping the newest here
        for r in rendered {
            if r.res == "full" && crate::images::parts_of(&store[r.idx]).is_some() {
                out.whole.insert(r.idx);
            }
        }
        out
    }

    /// The form a stored row's images take; `text_whole`: its text is shown as it is stored.
    fn form_of(&self, idx: usize, parts: &[Value], text_whole: bool) -> crate::machine::Form {
        use crate::machine::Form;
        if !self.sees || !parts.iter().all(|p| crate::machine::fits(p, self.limits)) {
            return Form::Alt;
        }
        if !text_whole || !self.whole.contains(&idx) {
            return Form::Anchor;
        }
        Form::Image
    }
}

/// One part of a request: `{part, ref?, form?, bytes, hash}` — `bytes` the length
/// of the piece's text as the request carries it, `hash` the first 16 hex digits
/// of its SHA-256.
fn part_entry(part: &str, id: Option<i64>, form: Option<&str>, text: &str) -> Value {
    let mut e = json!({"part": part});
    if let Some(id) = id {
        e["ref"] = json!(id);
    }
    if let Some(form) = form {
        e["form"] = json!(form);
    }
    e["bytes"] = json!(text.len());
    e["hash"] = json!(crate::row_attrs::short_hash(text));
    e
}

/// THE PARTS OF THE REQUEST THAT IS SENT, measured on its bytes: `messages` in flight
/// and `sent`, the same messages as the pass's type wrote them (`decl`). The system
/// block piece by piece, each history message as a `row` with the form it took (`anchor`
/// when a strategy made it), the last message as the `new_input`.
pub(crate) fn request_parts(decl: &Decl, messages: &[Value], sent: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let last = sent.len().saturating_sub(1);
    for (i, (m, s)) in messages.iter().zip(sent).enumerate() {
        let shown = crate::model_format::map::Shown::of(m);
        if let crate::model_format::map::Body::System(sys) = &shown.body {
            for (part, text) in crate::model_format::map::system_parts(decl, sys) {
                if !part.is_empty() && !text.is_empty() {
                    out.push(part_entry(&part, None, None, &text));
                }
            }
            continue;
        }
        let text = s.get("content").and_then(Value::as_str).unwrap_or("");
        if i == last {
            out.push(part_entry(
                "new_input",
                None,
                m.get("image_form").and_then(Value::as_str),
                text,
            ));
            continue;
        }
        out.push(part_entry(
            "row",
            shown.id,
            Some(shown.form.as_deref().unwrap_or("anchor")),
            text,
        ));
    }
    out
}

#[cfg(test)]
mod tests_history_after_view {
    use super::*;

    /// A message stored while a compaction's summary was asked sits BEFORE the notice row the
    /// compaction appended: the view lists the notice (the newest stored row) and keeps no
    /// row of the arrival, yet the arrival is no row the view dropped (#868).
    #[test]
    fn a_row_stored_before_the_notice_and_not_listed_follows_the_listed_rows() {
        let store = vec![
            json!({"id": 1, "role": "user", "content": "old"}),
            json!({"id": 2, "role": "assistant", "content": "kept"}),
            json!({"id": 3, "role": "user", "content": "ARRIVAL"}),
            json!({"id": 4, "kind": "compaction", "role": "user", "content": "[context-notice]"}),
            json!({"id": 5, "role": "user", "content": "after"}),
        ];
        let view = json!({"ids": [{"id": 4, "res": "full"}, {"id": 2, "res": "full"}]});
        let listed = listed_entries(&store, view.as_object()).unwrap();
        let ids: Vec<usize> = render_history(&store, Some(&listed))
            .iter()
            .map(|r| r.idx)
            .collect();
        assert_eq!(
            ids,
            vec![3, 1, 2, 4],
            "notice, kept, then the arrival and the row after: {ids:?}"
        );
    }
}

#[cfg(test)]
mod tests_fixed_block {
    use super::*;
    use crate::model_format::map::{SysBody, SysPiece};

    /// A recall sizes the body against the block the passes are sent: once the run has
    /// fixed its block, `system_content` is that block, whatever the record says now.
    #[test]
    fn the_block_a_recall_sizes_against_is_the_fixed_one() {
        let id = AgentId::from("fixed_block_probe");
        let kernel = Arc::new(Kernel::new());
        let fixed = vec![SysPiece {
            part: "system_text".to_string(),
            body: SysBody::Text("FIXED BLOCK".to_string()),
        }];
        *crate::state::state_for(&kernel, &id)
            .system_block
            .lock()
            .unwrap() = Some(fixed);
        let got = system_content(
            &id,
            &kernel,
            crate::model_format::of(crate::model_format::DEFAULT),
            &json!({}),
            &[],
        )
        .unwrap();
        assert_eq!(got, "FIXED BLOCK");
    }
}

#[cfg(test)]
mod tests_worknote {
    #[test]
    fn the_context_howto_teaches_one_pass_thinking_and_anchors() {
        let h = crate::model_format::texts::HOWTO_CONTEXT;
        assert!(h.contains("Your thinking lasts one pass"));
        assert!(h.contains("Do not repeat a call whose result you still have or noted"));
    }

    #[test]
    fn the_working_section_asks_to_keep_the_task_state_in_the_reply() {
        let h = crate::model_format::texts::HOWTO_WORKING
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let h = h.as_str();
        assert!(h.starts_with(
            "## Working Your thinking lasts one answer; your reply's own text stays."
        ));
        assert!(h.contains("Keep the task's state there, in a few plain lines before your calls (plain text, not a call or an agent)"));
        assert!(h.contains("what was asked and how you will know it is done; the steps and which one you are on; what you found, with where you found it; what you tried that failed; and your next step."));
        assert!(h.contains("A step counts as done only once its result is among what you found"));
        assert!(h.contains("think only about the next step"));
        // the sections run in the agreed order
        let s = crate::model_format::texts::HOWTO_SEND;
        assert!(!s.contains("## Working"));
        let order = [
            "## Reaching",
            "## Lines",
            "## Ending an answer",
            "## Replies",
            "## How to call",
            "## Inquiries",
        ];
        let at: Vec<usize> = order.iter().map(|k| s.find(k).unwrap()).collect();
        assert!(at.windows(2).all(|p| p[0] < p[1]), "{at:?}");
    }

    #[test]
    fn the_send_howto_says_act_early_batch_and_verify_before_done() {
        // (the text wraps lines; compare on single spaces)
        let h = format!(
            "{} {}",
            crate::model_format::texts::HOWTO_SEND,
            crate::model_format::texts::HOWTO_WORKING
        )
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
        let h = h.as_str();
        assert!(h.contains("Read only what the request names; no docs or reflect sweep before your first real call."));
        assert!(h.contains("an error reply names the missing argument"));
        assert!(h.contains("One answer may hold many calls; they run at once."));
        assert!(h.contains("a call that does goes in a later answer, after that reply arrives"));
        assert!(h.contains(
            "Before `done`: for each check that shows the task is done, the reply that proves it."
        ));
        assert!(h.contains("Checks are run, not re-read"));
        assert!(
            h.contains("`done` (the work is done, checked as under Working)")
                || h.contains("checked as under Working")
        );
        assert!(h.contains("three times: stop"));
        assert!(h.contains("send whoever asked you an `inquiry`"));
        assert!(h.contains("Other text outside calls: only your last message."));
    }
}
