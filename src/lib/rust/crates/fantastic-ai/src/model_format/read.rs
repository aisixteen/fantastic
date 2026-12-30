//! THE ANSWER, READ ONCE (#854): a pass's finished raw text, read by its dialect into parts
//! ([`crate::dialect::Dialect::read`]) and judged here, the same way for every dialect. What
//! runs is read here, when the answer is whole; the stream is read live only to find where
//! the answer ends ([`super::end`], #947).
//!
//! What comes out ([`Read`]):
//! - `text`, the answer as it is STORED: its prose and its calls in OUR form (`{json}`),
//!   thinking marked. In the form rows are stored in it is the raw answer, byte for byte;
//!   in any other, its thinking, its prose, then its calls written in our form.
//! - `bad`, the report that re-asks the answer, when it holds a call that cannot run: one
//!   that does not read, one [`from_call`] refuses, one in a wrapper, one in another form
//!   ([`crate::call_check`]). The words are the router's (S10).
//! - `slips`, the same report when other calls of the answer read cleanly: those are
//!   dispatched, in their written order, and only the bad blocks are told back. An answer
//!   of our form holding another form's call block or a wrapper tag is the exception: its
//!   stored text would hold the foreign block and refuse every later pass (#971), so it is
//!   `bad`. Only acting calls count as calls that ran: an answer whose only clean calls are
//!   notes (`keep`, `line_summary`) is `bad`, so its bad blocks are never lost: an answer
//!   of notes alone ends the work (#1359).
//! - `unran`, beside `slips`: the same bad blocks as a whole re-ask tells them (nothing of
//!   the answer ran), for a later check that re-asks the answer after all.
//! - `open`, the answer of our own form the provider stopped at its output bound inside a
//!   call: the cut path, never re-asked; nothing of the pass is dispatched. Below the bound a
//!   call that never closes is a malformed one (#1306): the answer is `bad`.
//! - `cut`, an answer of another form the provider stopped at its output bound inside a
//!   call, with no other fault: the whole calls are dispatched, the cut one is named as not
//!   sent in the stored text.
//!
//! [`from_call`]: crate::tool_parse::from_call

use super::Decl;
use crate::dialect::{self, Dialect, Foreign, Part, What};
use crate::grammar::Grammar;
use crate::tool_parse::from_call::tool_call;

/// One finished answer, read.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Read {
    /// The answer as stored: prose and our calls, thinking marked.
    pub(crate) text: String,
    /// The report that re-asks the answer.
    pub(crate) bad: Option<String>,
    /// The report of the bad blocks of an answer whose other calls read cleanly: those
    /// run, the answer is not re-asked, and the report reaches the model as a message
    /// beside their replies. It names only the bad blocks and how many calls ran.
    pub(crate) slips: Option<String>,
    /// The bad blocks of `slips` told as a whole re-ask tells them: nothing of the answer
    /// ran. A later check that re-asks the answer whole (the thinking cut, a loop, the slip
    /// limit) tells these beside its own note.
    pub(crate) unran: Option<String>,
    /// A bad block of the answer was meant as a call: something did not run. False when all that
    /// is wrong is a mark left behind a call that ran, or one that closes nothing.
    pub(crate) lost: bool,
    /// The answer of our own form was stopped at the output bound inside a call.
    pub(crate) open: bool,
    /// An answer of another form cut at the output bound inside a call: its whole calls go
    /// out.
    pub(crate) cut: bool,
}

/// Read the finished answer `raw` for a pass of `decl`.
#[cfg(test)]
pub(crate) fn read(raw: &str, decl: &Decl) -> Read {
    read_at(raw, decl, false)
}

/// Whether a provider's stop reason says the output stopped AT its bound (`max_tokens`
/// is how every backend reports an OpenAI-style `length`).
pub(crate) fn at_bound(stop_reason: Option<&str>) -> bool {
    matches!(stop_reason, Some("max_tokens" | "length"))
}

/// [`read`], knowing whether the provider stopped the answer at its output bound
/// (`bound`, [`at_bound`]): only then is a call left half written a CUT.
pub(crate) fn read_at(raw: &str, decl: &Decl, bound: bool) -> Read {
    let d = decl.dialect;
    let g = d.grammar;
    let parts = d.read(raw);
    let open = parts.iter().rfind(|p| matches!(p.what, What::Open(..)));
    if bound && open.is_some() && d.rows_are_its_text {
        return Read {
            text: raw.to_string(),
            open: true,
            ..Read::default()
        };
    }
    let faulty = parts.iter().any(|p| matches!(p.what, What::Fault(..)));
    let cut = open.filter(|_| bound && !faulty);
    // THE CUT (owner, 2026-12-03): the call it stopped in is named as not sent, not told
    let judged: Vec<Part> = parts
        .iter()
        .filter(|p| !(cut.is_some() && matches!(p.what, What::Open(..))))
        .cloned()
        .collect();
    let (answer, told) = without_thought(raw, &judged);
    let reports = crate::call_check::told(crate::call_check::faults(d, &answer, &told));
    // THE GOOD ONES RUN: the calls that read cleanly are dispatched, the report names the bad
    let mut good: Vec<dialect::Call> = Vec::new();
    let mut ran = 0usize;
    for p in parts.iter().filter(|p| p.within.is_none()) {
        let What::Calls(calls) = &p.what else {
            continue;
        };
        for c in calls {
            if let Ok(t) = tool_call(g, c) {
                ran += usize::from(crate::route::acting(&t));
                good.push(c.clone());
            }
        }
    }
    let mut text = if d.rows_are_its_text {
        // stored as it is: a foreign block in it would refuse every later pass (#971)
        let kept = |p: &Part| {
            p.within.is_some()
                || matches!(
                    p.what,
                    What::Open(..) | What::Foreign(Foreign::Form | Foreign::Wrapper, _)
                )
        };
        if parts.iter().any(kept) {
            ran = 0;
        }
        raw.to_string()
    } else {
        // the broken blocks leave the stored text when other calls of it read
        let whole = good.is_empty() && !reports.is_empty();
        let prose: String = parts
            .iter()
            .filter(|p| match &p.what {
                What::Text => true,
                What::Foreign(Foreign::Bare | Foreign::Closer, _) => whole,
                What::Foreign(how, _) => *how != Foreign::Ours,
                What::Fault(..) => whole,
                What::Open(..) => whole && cut.is_none(),
                What::Calls(_) | What::Thought => false,
            })
            .map(|p| &raw[p.start..p.end])
            .collect();
        let thought = parts
            .iter()
            .filter(|p| p.what == What::Thought)
            .map(|p| &raw[p.start..p.end])
            .collect::<Vec<_>>()
            .join("\n");
        stored(g, &thought, &prose, &good)
    };
    if let (Some(p), false) = (cut, d.rows_are_its_text) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let begun = match &p.what {
            What::Open(_, calls) => calls.first(),
            _ => None,
        };
        text.push_str(&crate::stream_parts::unsent_line(&raw[p.start..], begun));
    }
    let lost = judged.iter().enumerate().any(|(i, p)| match &p.what {
        What::Text | What::Thought | What::Foreign(Foreign::Closer, _) => false,
        What::Calls(calls) => {
            p.within.is_some() || calls.iter().any(|c| tool_call(g, c).is_err())
        }
        What::Fault(..) => !left_over(d, raw, i.checked_sub(1).map(|b| &judged[b]), p),
        What::Open(..) | What::Foreign(..) => true,
    });
    let (bad, slips, unran) = verdict(reports, ran);
    Read {
        text,
        bad,
        slips,
        unran,
        lost,
        open: false,
        cut: cut.is_some(),
    }
}

/// Is the bad part `p` only what is left of a block after its call, `before` it, was read whole?
pub(crate) fn left_over(d: &Dialect, raw: &str, before: Option<&Part>, p: &Part) -> bool {
    matches!(p.what, What::Fault(..))
        && before.is_some_and(|b| matches!(b.what, What::Calls(_)) && b.end == p.start)
        && !d.opens_in(&raw[p.start..p.end])
}

/// `raw` without its thinking, the white space around it off, and its other parts where
/// they stand in it: the text a report counts its lines in.
fn without_thought(raw: &str, parts: &[Part]) -> (String, Vec<Part>) {
    let mut out = String::with_capacity(raw.len());
    let mut kept: Vec<Part> = Vec::with_capacity(parts.len());
    let mut moved: Vec<(usize, usize, usize)> = Vec::new();
    for p in parts.iter().filter(|p| p.what != What::Thought) {
        let text = &raw[p.start..p.end];
        let text = if out.is_empty() {
            text.trim_start()
        } else {
            text
        };
        if text.is_empty() {
            continue;
        }
        let from = p.end - text.len();
        let to = |at: usize| {
            moved
                .iter()
                .find(|(s, e, _)| at >= *s && at < *e)
                .map(|(s, _, n)| n + at - s)
        };
        let mut q = p.clone();
        q.start = out.len();
        q.end = q.start + text.len();
        q.within = p.within.and_then(|(s, e)| to(s).map(|n| (n, n + e - s)));
        moved.push((from, p.end, out.len()));
        out.push_str(text);
        kept.push(q);
    }
    (out, kept)
}

/// The reports of an answer's bad blocks as its verdict: the whole answer is re-asked
/// (`bad`), or, when `ran` acting calls of it read cleanly and are dispatched, only the bad
/// blocks are told (`slips`), with the same reports as a whole re-ask would tell them
/// (`unran`).
fn verdict(blocks: Vec<String>, ran: usize) -> (Option<String>, Option<String>, Option<String>) {
    if blocks.is_empty() {
        return (None, None, None);
    }
    let whole = blocks.join("\n\n");
    if ran == 0 {
        return (Some(whole), None, None);
    }
    (
        None,
        Some(crate::call_check::ran_reports(blocks, ran).join("\n\n")),
        Some(whole),
    )
}

/// The stored text of an answer of another form: its thinking marked, its prose, its calls
/// in our form one to a line.
fn stored(g: &Grammar, thought: &str, prose: &str, calls: &[dialect::Call]) -> String {
    let mut out = String::new();
    // an EMPTY thought (`thinking: ""`, #973) writes no empty span into the stored text
    if let Some(t) = crate::think::thinking_fields(g, thought)
        .get("thinking")
        .and_then(serde_json::Value::as_str)
        .filter(|t| !t.is_empty())
    {
        out.push_str(g.think_open());
        out.push_str(t);
        out.push_str(g.think_close());
        out.push('\n');
    }
    // the prose as the model wrote it; the calls after it — unless the prose leaves code, a
    // thought or a tag open, which would swallow them: then the calls go first, so they
    // always read back (owner, 2026-12-03: the prose is never altered)
    let prose = prose.trim();
    let calls_text = calls
        .iter()
        .map(|c| dialect::render_one(g, c))
        .collect::<Vec<_>>()
        .join("\n");
    let after = if prose.is_empty() {
        calls_text.clone()
    } else {
        format!("{prose}\n{calls_text}")
    };
    let reads_back = calls.is_empty()
        || dialect::markup::scan(g, &after)
            .iter()
            .filter(|s| s.dispatchable())
            .count()
            == calls.len();
    if reads_back {
        out.push_str(&after);
    } else {
        out.push_str(&calls_text);
        out.push('\n');
        out.push_str(prose);
    }
    out
}

/// The ANSWER of a raw text of the dialect `d`: its thinking dropped, trimmed.
pub(crate) fn answer_of(d: &Dialect, raw: &str) -> String {
    let answer: String = d
        .read(raw)
        .iter()
        .filter(|p| p.what != What::Thought)
        .map(|p| &raw[p.start..p.end])
        .collect();
    fantastic_bundle::py_strip(&answer).to_string()
}
