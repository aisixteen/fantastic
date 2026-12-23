//! THE END OF AN ANSWER (#947, owner 2026-12-08): an answer ends at the FIRST of
//! - the first `done` or `stop` call: nothing after it is read;
//! - the same call (name and arguments) finished [`REPEATS`] times, in a row or with others
//!   between: nothing of the answer runs, it is re-asked once with a note naming the call;
//! - the same call block that cannot run (malformed) finished [`REPEATS`] times in a row:
//!   nothing after it is read; the read tells the bad blocks.
//!
//! A bad block alone ends nothing (#1252, owner 2026-12-18): the stream reads on past it,
//! and the read runs the good calls on both sides of it and tells the bad one. An answer of bad blocks only ends where its stream does (or at
//! a limit above, the output bound, the chat's repeat check) and is re-asked whole.
//!
//! A block is finished once a later one opens or its own end (our JSON closed, a native
//! closer) has arrived.
//!
//! The stream is read with [`crate::stream_watch::Watch`]: only the STABLE prefix (up to
//! the last newline before the last [`HOLD`] bytes) is read, a block at a time, and parsed
//! only when a new call block opens in it or it grew by an eighth since the last parse;
//! the stream is dropped at the end.
//! Nothing is dispatched before the settle: the chat reads the answer whole, and applies
//! [`settle`] to it — every end above — so an answer is cut the same way whether the
//! stream ran on or not, and the same calls run.
//! The rules hold for every call form, ours and native.

use super::Decl;
use crate::dialect::{Part, What};
use crate::tool_parse::from_call::tool_call;
use crate::tool_parse::ToolCall;

/// The same call this many times in one answer ends it.
pub(crate) const REPEATS: usize = 3;
/// The tail of the stream never read live: a marker may still be forming there.
pub(crate) const HOLD: usize = 32;
/// The calls that end an answer.
const TERMINAL: [&str; 2] = ["done", "stop"];

/// Why an answer ended before its stream did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum End {
    /// Its first `done` or `stop`.
    Terminal,
    /// The same finished block that cannot run, [`REPEATS`] times in a row.
    Malformed,
    /// The named call, [`REPEATS`] times.
    Repeat(String),
}

/// The calls of `parts` that run, in order, each with where the block holding it ends: what
/// is left of the block after its call is the block's too.
fn calls(raw: &str, decl: &Decl, parts: &[Part]) -> (Vec<ToolCall>, Vec<usize>) {
    let end = |i: usize| {
        let p: &Part = &parts[i];
        parts
            .get(i + 1)
            .filter(|n| matches!(n.what, What::Fault(..)) && n.start == p.end)
            .filter(|n| !decl.dialect.opens_in(&raw[n.start..n.end]))
            .map_or(p.end, |n| n.end)
    };
    parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.within.is_none())
        .flat_map(|(i, p)| match &p.what {
            What::Calls(calls) => calls.iter().map(|c| (c, end(i))).collect(),
            _ => Vec::new(),
        })
        .filter_map(|(c, end)| Some((tool_call(decl.dialect.grammar, c).ok()?, end)))
        .unzip()
}

/// The first call that ends the answer in `calls`: (its index, why).
fn first_end(calls: &[ToolCall]) -> Option<(usize, End)> {
    let same = |a: &ToolCall, b: &ToolCall| a.name == b.name && a.arguments == b.arguments;
    for (i, c) in calls.iter().enumerate() {
        if TERMINAL.contains(&c.name.as_str()) {
            return Some((i, End::Terminal));
        }
        if calls[..i].iter().filter(|p| same(p, c)).count() + 1 >= REPEATS {
            return Some((i, End::Repeat(c.name.clone())));
        }
    }
    None
}

/// Where `raw` ends, and why, whether the answer is finished or still streaming: a block
/// still forming is judged only once its end has arrived, so a finished answer is cut
/// where its stream would have been. A bad block ends nothing by itself: the calls on both
/// sides of it are read (owner, 2026-12-18).
pub(crate) fn end_of(raw: &str, decl: &Decl) -> Option<(usize, End)> {
    let parts = decl.dialect.read(raw);
    let (all, ends) = calls(raw, decl, &parts);
    let by_call = first_end(&all).map(|(i, why)| (ends[i], why));
    let by_fault = bad_repeat(raw, decl, &parts).map(|at| (at, End::Malformed));
    [by_call, by_fault]
        .into_iter()
        .flatten()
        .min_by_key(|(at, _)| *at)
}

/// Where the same bad block ends its [`REPEATS`]th finished time in a row (the call-repeat
/// rule, for a block that reads no call): a model looping on one broken block is cut
/// there, as one looping on one call is. Only blocks whose end has arrived count; a good
/// block between two bad ones breaks the row.
fn bad_repeat(raw: &str, decl: &Decl, parts: &[Part]) -> Option<usize> {
    let mut row: Option<(&str, usize)> = None;
    for p in parts {
        let good = match &p.what {
            What::Calls(calls) => {
                p.within.is_none()
                    && calls
                        .iter()
                        .all(|c| tool_call(decl.dialect.grammar, c).is_ok())
            }
            What::Fault(..) => false,
            _ => continue,
        };
        if good {
            row = None;
            continue;
        }
        let block = raw[p.start..p.end].trim_end();
        let n = match row {
            Some((b, n)) if b == block => n + 1,
            _ => 1,
        };
        if n >= REPEATS {
            return Some(p.start + block.len());
        }
        row = Some((block, n));
    }
    None
}

/// The `done` or `stop` an answer ends at, by name, when it wrote a call after it (#1159):
/// a whole one, or one begun where the stream was dropped. `None` when the answer ends
/// otherwise, or only more of the same call followed, which loses nothing. The cut stays
/// (#947); after a `done` the chat tells the model that it left something out, after a `stop`
/// nothing (the chain has ended).
pub(crate) fn after_terminal(raw: &str, decl: &Decl) -> Option<String> {
    let parts = decl.dialect.read(raw);
    let (all, ends) = calls(raw, decl, &parts);
    let (i, End::Terminal) = first_end(&all)? else {
        return None;
    };
    if end_of(raw, decl)?.1 != End::Terminal {
        return None;
    }
    let end = &all[i];
    let block = parts.iter().find(|p| p.end == ends[i])?;
    let block = &raw[block.start..block.end];
    let lost = all[i + 1..].iter().any(|c| c.name != end.name)
        || parts.iter().filter(|p| p.start >= ends[i]).any(|p| {
            matches!(p.what, What::Open(..)) && !block.starts_with(raw[p.start..p.end].trim_end())
        });
    lost.then(|| end.name.clone())
}

/// The settle's cut of a finished answer: the text it keeps (up to its first `done` or
/// `stop`, or the same bad block's last time in a row, trimmed), and the call it repeated
/// when it ends on a repeat.
pub(crate) fn settle<'a>(raw: &'a str, decl: &Decl) -> (&'a str, Option<String>) {
    match end_of(raw, decl) {
        Some((at, End::Terminal | End::Malformed)) => (raw[..at].trim_end(), None),
        Some((at, End::Repeat(name))) => (raw[..at].trim_end(), Some(name)),
        None => (raw, None),
    }
}
