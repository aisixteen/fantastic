//! THE END OF AN ANSWER (#947, owner 2026-12-08): an answer ends at the FIRST of
//! - a finished call block that cannot run (malformed): the answer is re-asked as today;
//! - the first `done` or `stop` call: nothing after it is read;
//! - the same call (name and arguments) finished [`REPEATS`] times in a row: nothing of
//!   the answer runs, it is re-asked once with a note naming the call.
//!
//! A block is finished once a later one opens or its own end (our JSON closed, a native
//! closer) has arrived: a closed block that reads bad ends the answer even when only
//! loose text follows it.
//!
//! The provider reads its stream with [`Live`]: only the STABLE prefix (up to the last
//! newline before the last [`HOLD`] bytes) is read, and only when a new call block opens
//! in it or it grew by an eighth since the last read; the stream is dropped at the end.
//! Nothing is dispatched before the settle: the chat reads the answer whole, and applies
//! [`settle`] to it, so an answer is cut the same way whether the stream ran on or not.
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

/// The answer's calls (read in OUR form) and whether it reads clean.
fn calls(raw: &str, decl: &Decl) -> (Vec<ToolCall>, bool) {
    let r = read_at(raw, decl, false);
    (calls_of(decl.dialect.grammar, &r.text), r.bad.is_none() && !r.open)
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

/// Where `raw` ends, and why. `whole`: the answer is finished (its last block too);
/// otherwise its last block may still be forming and is judged only once it reads clean.
pub(crate) fn end_of(raw: &str, decl: &Decl, whole: bool) -> Option<(usize, End)> {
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
    // a broken block is finished once a later one opens; the settle judges a whole answer
    let by_fault = bad_at.filter(|_| !whole).map(|at| (at, End::Malformed));
    // ...or once its own end has arrived: a last block that closed and cannot run (read
    // by itself: what stands around it is judged by the settle) is finished whatever
    // follows it — text that opens no block keeps nothing open
    let by_close = starts
        .last()
        .filter(|_| !whole && bad_at.is_none())
        .and_then(|&s| crate::dialect::block_end(decl.dialect, raw, s).map(|e| (s, e)))
        .filter(|&(s, e)| !calls(&raw[s..e], decl).1)
        .map(|(_, e)| (e, End::Malformed));
    [by_call, by_fault, by_close].into_iter().flatten().min_by_key(|(at, _)| *at)
}

/// The settle's cut of a finished answer: the text it keeps (up to its first `done` or
/// `stop`, trimmed), and the call it repeated when it ends on a repeat.
pub(crate) fn settle<'a>(raw: &'a str, decl: &Decl) -> (&'a str, Option<String>) {
    match end_of(raw, decl, true) {
        Some((at, End::Terminal)) => (raw[..at].trim_end(), None),
        Some((at, End::Repeat(name))) => (raw[..at].trim_end(), Some(name)),
        _ => (raw, None),
    }
}

/// The provider's reader of one stream.
pub(crate) struct Live {
    decl: &'static Decl,
    /// The stable length last read.
    read: usize,
}

impl Live {
    /// The reader for `model` on a provider whose record names `call_form`.
    pub(crate) fn new(model: &str, call_form: Option<&str>) -> Self {
        Self { decl: super::of(crate::dialect::for_model(model, call_form).id), read: 0 }
    }

    /// Fed the whole stream so far: `Some(at)` when the answer ended at byte `at`.
    pub(crate) fn end(&mut self, text: &str) -> Option<usize> {
        let mut cap = text.len().saturating_sub(HOLD);
        while !text.is_char_boundary(cap) {
            cap -= 1;
        }
        let stable = text[..cap].rfind('\n').map_or(0, |i| i + 1);
        if stable <= self.read {
            return None;
        }
        // a new block in the new text (read with a margin, a marker may straddle), or an
        // eighth more text: anything less is not read again
        let from = self.read.saturating_sub(HOLD);
        let mut from_at = from;
        while !text.is_char_boundary(from_at) {
            from_at -= 1;
        }
        let opened = (self.decl.dialect.marker)(&text[from_at..stable]);
        if !opened && stable - self.read < (self.read / 8).max(256) {
            return None;
        }
        self.read = stable;
        // read in its own fault scope: what the settle reads again is judged there
        let at = super::map::capture(|| end_of(&text[..stable], self.decl, false)).0?.0;
        Some(text[..at].trim_end().len())
    }
}
