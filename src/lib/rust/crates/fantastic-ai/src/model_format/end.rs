//! THE END OF AN ANSWER (#947, owner 2026-12-08): an answer ends at the FIRST of
//! - a finished call block that cannot run (malformed): nothing after it is read; the
//!   calls before it run and the bad block is told back (#1252), or, with no call before
//!   it, the answer is re-asked;
//! - the first `done` or `stop` call: nothing after it is read;
//! - the same call (name and arguments) finished [`REPEATS`] times in a row: nothing of
//!   the answer runs, it is re-asked once with a note naming the call.
//!
//! A block is finished once a later one opens or its own end (our JSON closed, a native
//! closer) has arrived: a closed block that reads bad ends the answer even when only
//! loose text follows it.
//!
//! The stream is read with [`crate::stream_watch::Watch`]: only the STABLE prefix (up to
//! the last newline before the last [`HOLD`] bytes) is read, a block at a time, and parsed
//! only when a new call block opens in it or it grew by an eighth since the last parse;
//! the stream is dropped at the end.
//! Nothing is dispatched before the settle: the chat reads the answer whole, and applies
//! [`settle`] to it — every end above, the bad block's included — so an answer is cut
//! the same way whether the stream ran on or not.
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
    /// A finished block that cannot run.
    Malformed,
    /// The named call, [`REPEATS`] times in a row.
    Repeat(String),
}

/// The answer's calls (read in OUR form) and whether it reads clean (a bad block
/// is no clean read, even when the answer's other calls run).
fn calls(raw: &str, decl: &Decl) -> (Vec<ToolCall>, bool) {
    let r = read_at(raw, decl, false);
    (calls_of(decl.dialect.grammar, &r.text), r.bad.is_none() && r.slips.is_none() && !r.open)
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

/// Where `raw` ends, and why, whether the answer is finished or still streaming: a last
/// block still forming is judged only once it reads clean or its end has arrived, so a
/// finished answer is cut where its stream would have been.
pub(crate) fn end_of(raw: &str, decl: &Decl) -> Option<(usize, End)> {
    let (all, clean) = calls(raw, decl);
    if clean {
        return first_end(&all).map(|(i, why)| (after_call(raw, decl, i), why));
    }
    // not clean: the first block start before which the text reads bad (a bad block stays
    // bad), found in halves; the blocks before the bad one are the finished calls
    let starts = (decl.dialect.starts)(raw);
    let (mut lo, mut hi) = (1usize, starts.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if calls(&raw[..starts[mid]], decl).1 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let bad_at = starts.get(lo).copied();
    // no bad prefix: the last block is the bad one (whole) or still forming
    let clean_to = match bad_at {
        Some(_) => starts[lo - 1],
        None => starts.last().copied().unwrap_or(0),
    };
    let finished = calls(&raw[..clean_to], decl).0;
    let by_call = first_end(&finished).map(|(i, why)| (after_call(raw, decl, i), why));
    // a broken block is finished once a later one opens
    let by_fault = bad_at.map(|at| (at, End::Malformed));
    // ...or once its own end has arrived: a last block that closed and cannot run (read
    // by itself: what stands around it is judged by the read) is finished whatever
    // follows it — text that opens no block keeps nothing open
    let by_close = starts
        .last()
        .filter(|_| bad_at.is_none())
        .and_then(|&s| crate::dialect::block_end(decl.dialect, raw, s).map(|e| (s, e)))
        .filter(|&(s, e)| !calls(&raw[s..e], decl).1)
        .map(|(_, e)| (e, End::Malformed));
    [by_call, by_fault, by_close].into_iter().flatten().min_by_key(|(at, _)| *at)
}

/// The settle's cut of a finished answer: the text it keeps (up to its first `done` or
/// `stop`, or its first finished bad block, trimmed), and the call it repeated when it
/// ends on a repeat.
pub(crate) fn settle<'a>(raw: &'a str, decl: &Decl) -> (&'a str, Option<String>) {
    match end_of(raw, decl) {
        Some((at, End::Terminal | End::Malformed)) => (raw[..at].trim_end(), None),
        Some((at, End::Repeat(name))) => (raw[..at].trim_end(), Some(name)),
        None => (raw, None),
    }
}
