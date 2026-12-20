//! THE END OF AN ANSWER (#947, owner 2026-12-08): an answer ends at the FIRST of
//! - the first `done` or `stop` call: nothing after it is read;
//! - the same call (name and arguments) finished [`REPEATS`] times in a row: nothing of
//!   the answer runs, it is re-asked once with a note naming the call;
//! - the same call block that cannot run (malformed) finished [`REPEATS`] times in a row:
//!   nothing after it is read; the read tells the bad blocks.
//!
//! A bad block alone ends nothing (#1252, owner 2026-12-18): the stream reads on past it,
//! and the read runs the good calls on both sides of it and tells the bad one. Only a
//! parser break (block boundaries unreadable) limits a run to the calls before it, at the
//! read ([`super::read`]). An answer of bad blocks only ends where its stream does (or at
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

use super::read::read_at;
use super::Decl;
use crate::tool_parse::{calls_of, ToolCall};

/// The same call this many times in a row ends the answer.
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
    /// The named call, [`REPEATS`] times in a row.
    Repeat(String),
}

/// The answer's calls (read in OUR form) and whether it reads clean (a bad block
/// is no clean read, even when the answer's other calls run).
fn calls(raw: &str, decl: &Decl) -> (Vec<ToolCall>, bool) {
    let r = read_at(raw, decl, false);
    (
        calls_of(decl.dialect.grammar, &r.text),
        r.bad.is_none() && r.slips.is_none() && !r.open,
    )
}

/// The first call that ends the answer in `calls`: (its index, why).
fn first_end(calls: &[ToolCall]) -> Option<(usize, End)> {
    let same = |a: &ToolCall, b: &ToolCall| a.name == b.name && a.arguments == b.arguments;
    for (i, c) in calls.iter().enumerate() {
        if TERMINAL.contains(&c.name.as_str()) {
            return Some((i, End::Terminal));
        }
        if i + 1 >= REPEATS && calls[i + 1 - REPEATS..i].iter().all(|p| same(p, c)) {
            return Some((i, End::Repeat(c.name.clone())));
        }
    }
    None
}

/// Where call `i` of `raw` ends. A prefix that ends at a block start holds whole blocks
/// only, so the first such prefix holding more than `i` calls is found in halves; inside
/// the one block before it (a prefix ending mid-block reads none of it) the shortest
/// prefix that reads it is found in halves as well.
fn after_call(raw: &str, decl: &Decl, i: usize) -> usize {
    let more = |at: usize| calls(&raw[..at], decl).0.len() > i;
    let starts = (decl.dialect.starts)(raw);
    let (mut lo, mut hi) = (0usize, starts.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if more(starts[mid]) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let end = starts.get(lo).copied().unwrap_or(raw.len());
    let (mut lo, mut hi) = (lo.checked_sub(1).map_or(0, |k| starts[k]), end);
    while lo < hi {
        let mut mid = lo + (hi - lo) / 2;
        while !raw.is_char_boundary(mid) {
            mid += 1;
        }
        if mid >= hi {
            break;
        }
        if more(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    hi
}

/// Where `raw` ends, and why, whether the answer is finished or still streaming: a block
/// still forming is judged only once its end has arrived, so a finished answer is cut
/// where its stream would have been. A bad block ends nothing by itself: the calls on both
/// sides of it are read (owner, 2026-12-18).
pub(crate) fn end_of(raw: &str, decl: &Decl) -> Option<(usize, End)> {
    let (all, clean) = calls(raw, decl);
    let by_call = first_end(&all).map(|(i, why)| (after_call(raw, decl, i), why));
    let by_fault = if clean {
        None
    } else {
        bad_repeat(raw, decl).map(|at| (at, End::Malformed))
    };
    [by_call, by_fault]
        .into_iter()
        .flatten()
        .min_by_key(|(at, _)| *at)
}

/// Where the same bad block ends its [`REPEATS`]th finished time in a row (the call-repeat
/// rule, for a block that reads no call): a model looping on one broken block is cut
/// there, as one looping on one call is. Only blocks whose end has arrived count; a good
/// block between two bad ones breaks the row.
fn bad_repeat(raw: &str, decl: &Decl) -> Option<usize> {
    let (blocks, _) = crate::dialect::top_blocks(decl.dialect, raw);
    let mut row: Option<(&str, usize)> = None;
    for (k, &(s, e)) in blocks.iter().enumerate() {
        // the last block reaches the text's end: finished only once its own end is there
        if k + 1 == blocks.len() && crate::dialect::block_end(decl.dialect, raw, s).is_none() {
            break;
        }
        let block = raw[s..e].trim_end();
        if calls(block, decl).1 {
            row = None;
            continue;
        }
        let n = match row {
            Some((b, n)) if b == block => n + 1,
            _ => 1,
        };
        if n >= REPEATS {
            return Some(s + block.len());
        }
        row = Some((block, n));
    }
    None
}

/// The calls an answer wrote after the `done` or `stop` it ends at (#1159): that call's
/// name and how many followed it. `None` when the answer ends otherwise, or nothing
/// followed. The cut stays (#947); after a `done` the chat tells the model what it left
/// out, after a `stop` nothing (the chain has ended).
pub(crate) fn after_terminal(raw: &str, decl: &Decl) -> Option<(String, usize)> {
    if !matches!(end_of(raw, decl), Some((_, End::Terminal))) {
        return None;
    }
    let (all, _) = calls(raw, decl);
    match first_end(&all) {
        Some((i, End::Terminal)) if all.len() > i + 1 => {
            Some((all[i].name.clone(), all.len() - i - 1))
        }
        _ => None,
    }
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
