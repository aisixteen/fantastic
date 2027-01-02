//! Tool-call reading — the ONE shape a stored call has: OUR call, pure JSON
//! ([`crate::dialect::Call`]), written in a stored text as `{json}`.
//!
//! The model's own call form is the dialect layer's ([`crate::dialect`]): it parses what
//! a model wrote into [`Call`](crate::dialect::Call)s once, when its answer is whole
//! ([`crate::model_format::read`]), and writes them back in the model's own form when a
//! request is mapped ([`crate::model_format::map`]). This module reads what is STORED:
//!
//!  - [`crate::route::route_reply`] — every accepted answer is read with [`calls_of`] and
//!    each call is dispatched, its reply delivered to its own `reply_to`;
//!  - [`crate::projection::reaction_from`], the folds, the line summaries — read the
//!    DURABLE transcript with the same function.
//!
//! A call is `{"name": …, "arguments": …}`; a `send`'s arguments are its `routing`, and
//! beside it the verb (`type`) and the verb's own. [`from_call`] turns it into the flat [`ToolCall`] the router works on,
//! or refuses it by name.
//!
//! There is NO agentic loop here and NO native provider tool API: the provider streams
//! plain text, the dialect layer reads it.

pub mod from_call;
pub mod render;
pub mod shape;
pub mod tools;

#[cfg(test)]
mod tests_calls;
#[cfg(test)]
mod tests_malformed;
#[cfg(test)]
mod tests_render;

use crate::dialect::{markup, Body};
use crate::grammar::Grammar;

pub use render::{render_call, render_reply};
pub use shape::{mint_call_id, ToolCall};

/// The argument a call's BODY rides in: a file's text, a patch.
pub const BODY: &str = "bytes";

/// The tools' ids (the grammar spells each, [`Grammar::tool`]). Any other `name` is refused
/// with the shape — a verb is `type` beside the `routing` of a `send`, never the tool name. `done`
/// says that the task is completed (#1527); `stop` ends the chain as failed, with its `reason` (#766, 1.8).
pub const TOOLS: [&str; 6] = [
    "send",
    "done",
    "inquiry_answer",
    "keep",
    "line_summary",
    "stop",
];

/// The ids of the names `routing` holds (the grammar spells each, [`Grammar::route`]): where a `send` goes, where the answer goes, what it is
/// for, and the kernel's per-item bounds. `id` is the kernel item's caller-chosen
/// execution name. The verb's arguments stand beside `routing` and are taken whole, so an `id`
/// there (`delete_agent`, `update_agent`, …) reaches the target.
pub const ROUTING: [&str; 8] = [
    "target_id",
    "to",
    "re",
    "reply_to",
    "title",
    "timeout",
    "retries",
    "id",
];

/// Every dispatchable call of a stored text, in document order: whole (its JSON closed),
/// read as a call of ours ([`from_call::tool_call`]), at the top level (a call
/// written inside a wrapper tag is refused, #188) and in the ANSWER (a call written in
/// thinking is thinking). A call cut off before its end is NOT a call: the model stopped
/// generating before it closed, so nothing is dispatched — the pass's cut marker names
/// it as not sent ([`crate::stream_parts::cut_marker`]).
#[must_use]
pub fn calls_of(g: &Grammar, text: &str) -> Vec<ToolCall> {
    markup::scan(g, text)
        .into_iter()
        .filter(markup::Scanned::dispatchable)
        .filter_map(|s| match s.found.body {
            Body::Call(c) => from_call::tool_call(g, &c).ok(),
            _ => None,
        })
        .collect()
}

/// Neutralize calls so quoted text cannot re-arm the reader.
///
/// Anything echoed back becomes conversation the model reads, quotes and reasons
/// about — and a quoted call is indistinguishable from an emitted one. Echoing a
/// block verbatim makes the error self-amplifying, each report seeding the next.
/// Breaking each call's opening brace is enough.
#[must_use]
pub fn defang(g: &Grammar, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    while let Some(k) = crate::dialect::next_call(g, text, at) {
        out.push_str(&text[at..k]);
        out.push('\u{FF5B}');
        at = k + 1;
    }
    out.push_str(&text[at..]);
    // an XML call block is armed by its opener: the same one-char swap disarms it
    match g.call_open().strip_prefix('<') {
        Some(rest) => out.replace(g.call_open(), &format!("\u{FF1C}{rest}")),
        None => out,
    }
}
