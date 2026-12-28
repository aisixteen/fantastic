//! Context-overflow strategies (the projection logic). A strategy maps the
//! conversation BODY (history + live user message, WITHOUT the system block)
//! to a [`Projection`]: a shortened body that fits the budget + a structured
//! artifact (a summary, or an omitted-span flag). It does NOT fabricate a
//! notice message — the ONE canonical `[context-notice]` is composed at the
//! seam ([`crate::projection`]). The durable store is NEVER touched.
//!
//! Selection is STATIC per agent (`context_strategy` meta, default
//! `compact`); there is no runtime try-X-else-Y (NO-FALLBACKS). `memgpt`
//! was removed — its persist nudge is now universal in the seam notice.

pub mod fold;
pub mod strip;

use crate::constants::NOTICE_ENVELOPE_RESERVE;
use crate::model_format::map::{told, Shown};
use crate::model_format::pass::{Pass, Pending};
use crate::provider::ProviderError;
use fantastic_bundle::py_strip;
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};
use std::sync::Arc;

/// What a strategy returns: the projected body + the artifact the seam needs
/// to compose the canonical context-notice. NEVER a fabricated user message.
#[derive(Clone, Debug, Default)]
pub struct Projection {
    /// Projected conversation body — NO notice message, NO system block.
    pub body: Vec<Value>,
    /// compact: the LLM summary text; truncate/none: `None`.
    pub summary: Option<String>,
    /// truncate: an earlier span was elided in place.
    pub omitted_marker: bool,
    /// `strip`: reply blocks reduced to their stub this projection.
    pub stripped: usize,
    /// `strip`: bytes that left the view with those stubs.
    pub stripped_bytes: i64,
    /// `fold`: the fold rows made this projection, not yet written: the seam writes
    /// them with its view row in ONE store append (#766 RS5).
    pub folds: Vec<Value>,
    /// `fold`: folds left out of the view, their anchor unknown.
    pub unanchored: usize,
}

/// Everything a strategy needs, WITHOUT importing the seam. `budget` is the
/// budget for the conversation BODY (the window budget minus the already
/// measured system block) — strategies fit the body to it.
///
/// `client_id` is here because
/// `fold` is the one strategy that WRITES, and a
/// fold row is a mark that must persist.
pub struct ProjectionCtx<'a> {
    /// Token budget for the conversation BODY.
    pub budget: i64,
    /// Verbatim recent messages `compact`/`truncate` keep.
    pub recent_n: usize,
    /// The chat's pass path, for the strategies that summarize (a task pass).
    pub(crate) pass: &'a Pass,
    /// The agent this projection is for.
    pub self_id: &'a AgentId,
    /// The kernel — the row store `fold` writes its marks to.
    pub kernel: &'a Arc<Kernel>,
    /// The conversation this projection is for.
    pub client_id: &'a str,
    /// The chat's compaction marks ([`crate::context::marks`]).
    pub marks: crate::context::Marks,
    /// THE FOLD HAPPENS AT THE THRESHOLD (#1401): the body's tokens past which the whole
    /// prompt (system block included, as the projection counts it) is over the chat's
    /// `fold_threshold`. The fold strategy folds by tokens only past it, so a projection
    /// that fired for its images alone folds nothing.
    pub fold_over: i64,
    /// What `fold` asks a summary with: the chat's own request and its settings.
    pub(crate) asking: fold::Asking<'a>,
}

/// Keep the largest SUFFIX of `messages` that fits `budget`, always including
/// the last message (the live request). `size`: a message's tokens as the pass sends it
/// ([`Pass::tokens`]).
pub fn fit_tail(messages: &[Value], budget: i64, size: &dyn Fn(&Value) -> i64) -> Vec<Value> {
    if messages.is_empty() {
        return Vec::new();
    }
    let last = messages.len() - 1;
    let mut kept = vec![messages[last].clone()];
    let mut used = size(&messages[last]);
    for t in messages[..last].iter().rev() {
        let c = size(t);
        if used + c > budget {
            break;
        }
        kept.insert(0, t.clone());
        used += c;
    }
    kept
}

/// Split `body` into (overflow, recent) at the last `recent_n` messages.
pub fn recent_split(body: &[Value], recent_n: usize) -> (Vec<Value>, Vec<Value>) {
    let start = body.len().saturating_sub(recent_n);
    (body[..start].to_vec(), body[start..].to_vec())
}

/// THE ONE SUMMARIZER.
///
/// A plain text completion (no tools; providers stream raw text) over the span
/// rendered as `role: content` lines, wrapped in the summarizer system block.
/// Every side call in this crate goes through it, `fold` included. It is a TASK
/// PASS (#766): the messages are rendered for the pass's model type, and the
/// answer is plain text, never parsed.
///
/// `max_tokens` bounds the output (a fold summary's budget); the second value
/// says whether the provider stopped AT that bound (`stop_reason ==
/// "max_tokens"`), so a cut-off summary is never kept as if it were whole.
///
/// NO INPUT CUT. A REASONING MODEL THINKS OUT LOUD HERE TOO: unstripped,
/// model-written folds carry titles beginning `<think>The user wants me to
/// summarize…`. Side calls strip like the main pass.
///
/// The answer is READ FROM THE PASS'S BOOK (#795): [`Pending`] when it has not come yet. A
/// failed request reads as an empty text; [`summary_of`] keeps why.
pub(crate) fn summarize(
    pass: &Pass,
    msgs: &[Value],
    max_tokens: Option<i64>,
) -> Result<(String, bool), Pending> {
    Ok(summary_of(pass, msgs, max_tokens)?.unwrap_or_default())
}

/// [`summarize`], a failed request as the inner error.
fn summary_of(
    pass: &Pass,
    msgs: &[Value],
    max_tokens: Option<i64>,
) -> Result<Result<(String, bool), ProviderError>, Pending> {
    let rendered: String = msgs
        .iter()
        .map(|m| {
            let role = match m.get("role") {
                Some(r) => crate::helpers::shown(r),
                None => "?".to_string(),
            };
            // a message in flight shows its pieces: their internal text (a folded block's
            // marker with the summary the model kept), which the task pass maps for its type
            let content = if m.get("pieces").is_some() {
                crate::model_format::map::row(
                    crate::model_format::of(crate::model_format::DEFAULT),
                    &pass.own,
                    &crate::model_format::map::pieces_of(m),
                )
            } else {
                m.get("content")
                    .map_or_else(String::new, crate::helpers::shown)
            };
            let content = neutral_calls(&content);
            if Shown::of(m).holds_replies(&pass.own) {
                format!("{role}: {}", told(pass.decl, &content))
            } else {
                format!("{role}: {content}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let prompt = vec![
        json!({"role": "system", "content":
            crate::REFUSALS.text("strategies.summarize")}),
        json!({"role": "user", "content": rendered}),
    ];
    Ok(pass.task(&prompt, max_tokens)?.map(|done| {
        let cut = done.report.stop_reason.as_deref() == Some("max_tokens");
        (done.text, cut)
    }))
}

/// `compact` (DEFAULT): keep the recent messages verbatim + an LLM summary of
/// the overflow. The summary rides the artifact; the seam wraps it.
///
/// `earlier`: the notice rows an earlier compaction stored. The new notice replaces them, so
/// their summary goes into the new one: it is summarised with the overflow (#868).
///
/// The inner `Err`: the summary's request failed, or its answer says nothing. The pass fails
/// with it, so no view that lost its earlier rows is stored (#1319).
pub(crate) fn compact(
    body: &[Value],
    earlier: &[Value],
    recent: usize,
    budget: i64,
    pass: &Pass,
) -> Result<Result<Projection, ProviderError>, Pending> {
    let size = |m: &Value| pass.tokens(m);
    let shaped = |body: Vec<Value>, summary: Option<String>| Projection {
        body,
        summary,
        ..Projection::default()
    };
    let Some(first) = body.first() else {
        return Ok(Ok(shaped(Vec::new(), None)));
    };
    let (overflow, recent_messages) = recent_split(body, recent);
    if overflow.is_empty() && earlier.is_empty() && body.iter().map(size).sum::<i64>() <= budget {
        return Ok(Ok(shaped(body.to_vec(), None)));
    }
    // PIN THE GOAL. The first message is the task framing, and it is the OLDEST — so it is
    // the first thing the overflow split takes. A summary is a lossy retelling; the one
    // message that must survive verbatim is the instruction the whole run serves.
    // Without the pin the agent reaches the correct conclusion, then ends "healthy
    // budget, no tasks" — it has not refused to act, it no longer knows what it is
    // doing. `truncate` pins this message too. Cost is one message of budget, charged
    // before the tail.
    //
    // Room is reserved for the notice the seam prepends: the wrapper envelope + the summary
    // text itself (the seam embeds this exact summary).
    let room = budget - NOTICE_ENVELOPE_RESERVE - size(first);
    let kept_from = |summary_cost: i64| {
        body.len() - fit_tail(&recent_messages, (room - summary_cost).max(0), &size).len()
    };
    // EVERY ROW THAT IS NOT KEPT IS SUMMARISED: what fits is decided before the summary is
    // asked, and asked again over more rows when the summary itself leaves room for fewer
    let mut from = kept_from(0);
    let summary = loop {
        // nothing but the goal stands before the kept rows, and it stays: nothing is dropped
        if from <= 1 && earlier.is_empty() {
            return Ok(Ok(shaped(body.to_vec(), None)));
        }
        let covered: Vec<Value> = earlier.iter().chain(&body[..from]).cloned().collect();
        let summary = match summary_of(pass, &covered, None)? {
            Ok((s, _cut)) => py_strip(&s).to_string(),
            Err(e) => return Ok(Err(e)),
        };
        if summary.is_empty() {
            return Ok(Err(ProviderError::raised(
                crate::REFUSALS.text("strategies.no_summary"),
            )));
        }
        let fits_from = kept_from(size(&json!({"role": "user", "content": summary})));
        if fits_from <= from {
            break summary;
        }
        from = fits_from;
    };
    let mut kept = body[from..].to_vec();
    // Only re-add it if the recent window does not already carry it (short bodies).
    if from > 0 {
        kept.insert(0, first.clone());
    }
    Ok(Ok(shaped(kept, Some(summary))))
}

/// `truncate`: keep the first (task-framing) message + the recent messages, drop the
/// middle. NO summarizer. The elision is reported via `omitted_marker`. `size`: a
/// message's tokens as the pass sends it ([`Pass::tokens`]).
pub fn truncate(body: &[Value], budget: i64, size: &dyn Fn(&Value) -> i64) -> Projection {
    if body.len() <= 1 {
        return Projection {
            body: fit_tail(body, budget, size),
            summary: None,
            omitted_marker: false,
            stripped: 0,
            stripped_bytes: 0,
            folds: Vec::new(),
            unanchored: 0,
        };
    }
    let first = body[0].clone();
    // Reserve room for the notice the seam prepends (no summary in truncate).
    let head_cost = size(&first) + NOTICE_ENVELOPE_RESERVE;
    let tail = fit_tail(&body[1..], (budget - head_cost).max(0), size);
    let mut out = vec![first];
    out.extend(tail);
    Projection {
        body: out,
        summary: None,
        omitted_marker: true,
        stripped: 0,
        stripped_bytes: 0,
        folds: Vec::new(),
        unanchored: 0,
    }
}

/// The strategy an agent gets when its record names none. It applies ONLY to an ABSENT key: a
/// `context_strategy` written on the record is read raw, and an unknown value
/// (including `null`) is a config refusal, never a silent fall-through here.
pub const DEFAULT_STRATEGY: &str = "compact";

/// The registry's names in insertion order, whose
/// `str(list)` is what the unknown-strategy refusal prints.
pub const STRATEGY_NAMES: [&str; 5] = ["compact", "truncate", "strip", "fold", "none"];

/// The known strategy names (config validity check; unknown ⇒ caller errors).
pub fn is_known_strategy(name: &str) -> bool {
    STRATEGY_NAMES.contains(&name)
}

/// `text` with every call of ours written as a neutral line (`[call send → notes: read]`):
/// a summary excerpt carries no call syntax of any form, so a task pass never mixes forms
/// (owner, 2026-12-03).
fn neutral_calls(text: &str) -> String {
    let g = crate::grammar::Grammar::shipped();
    let to = format!("/{}/{}", g.key("routing"), g.route("target_id"));
    let (mut out, mut at) = (String::new(), 0usize);
    for f in crate::dialect::scan(g, text) {
        out.push_str(&text[at..f.start]);
        let line = match &f.body {
            crate::dialect::Body::Call(c) => {
                let to = c.arguments.pointer(&to).and_then(Value::as_str);
                let verb = c.arguments.get("type").and_then(Value::as_str);
                match (to, verb) {
                    (Some(t), Some(v)) => format!("[call {} → {t}: {v}]", c.name),
                    (Some(t), None) => format!("[call {} → {t}]", c.name),
                    _ => format!("[call {}]", c.name),
                }
            }
            _ => crate::REFUSALS.text("strategies.call_wrong").to_string(),
        };
        out.push_str(&line);
        at = f.end;
    }
    out.push_str(&text[at..]);
    out
}
