//! THE ANSWER, READ ONCE (#854): a pass's finished raw text, read with the dialect's
//! `parse` ([`crate::dialect`]) into prose and calls of ours. What runs is read here, when
//! the answer is whole; the stream is read live only to find where the answer ends
//! ([`super::end`], #947).
//!
//! What comes out ([`Read`]):
//! - `text`, the answer as it is STORED: its prose and its calls in OUR form
//!   (`{json}`), thinking marked. For a model of our own form it is the raw
//!   answer, byte for byte; for a native dialect, its thinking, its prose, then its calls
//!   written in our form.
//! - `bad`, the report that re-asks the answer, when it holds a call that cannot run: a
//!   call that is not JSON, a call no tool is named by, a call [`from_call`] refuses, a
//!   wrapper around a call, a foreign call syntax ([`crate::call_check`]). The words are
//!   the router's (S10).
//! - `slips`, the same report when other calls of the answer read cleanly: those are
//!   dispatched, in their written order, and only the bad blocks are told back. An answer
//!   of our form holding a native call block or a wrapper tag is the exception: its stored
//!   text would hold the foreign block and refuse every later pass (#971), so it is `bad`.
//!   Only acting calls count as calls that ran: an answer whose only clean calls are notes
//!   (`keep`, `line_summary`) is `bad`, so its bad blocks are never lost to the no-call
//!   reminder.
//! - `unran`, beside `slips`: the same bad blocks as a whole re-ask tells them (nothing of
//!   the answer ran), for a later check that re-asks the answer after all.
//! - `open`, the answer of our own form the provider stopped at its output bound inside a
//!   call: the cut path, never re-asked; nothing of the pass is dispatched. Below the bound a
//!   call that never closes is a malformed one (#1306): the answer is `bad`.
//! - `cut`, a native answer the provider stopped at its output bound with a tool marker of
//!   the dialect after its last whole call: the whole calls are dispatched, the cut one is
//!   named as not sent in the stored text.
//!
//! [`from_call`]: crate::tool_parse::from_call

use super::hint::{self, Fault};
use super::Decl;
use crate::dialect::{self, Body, Dialect, DEFAULT_ID};
use crate::grammar::Grammar;
use crate::tool_parse::from_call::tool_call;
use crate::tool_parse::markup;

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
    /// The answer of our own form was stopped at the output bound inside a call.
    pub(crate) open: bool,
    /// A native answer cut at the output bound inside a call: its whole calls go out.
    pub(crate) cut: bool,
}

/// The report of a call that cannot be read: the fault the reader gave, where the call starts
/// in `raw` (`start`), then its `block`, WHOLE and defanged ([`hint::report`]). `rewritten`
/// is the call as the chat's form writes it, when it could be read.
fn malformed(
    d: &Dialect,
    reason: &str,
    raw: &str,
    start: usize,
    end: usize,
    rewritten: Option<&str>,
) -> String {
    hint::report(
        d,
        Fault::of_reason(reason),
        reason,
        Some(position(raw, start)),
        &raw[start..end],
        rewritten,
    )
}

/// The report of a call that parsed and that no tool of the chat accepts: the refusal's
/// words (`reason`), the call shown as the model wrote it (`block`, with where it starts) or,
/// when only the parsed call is known, written in the chat's form.
fn refused(
    d: &Dialect,
    call: &dialect::Call,
    reason: &str,
    block: Option<(&str, (usize, usize))>,
) -> String {
    let fault = Fault::of_refusal(d.grammar, call);
    let shape = hint::shape_of(d, call);
    match block {
        Some((text, at)) => hint::report(d, fault, reason, Some(at), text, shape.as_deref()),
        None => hint::report(
            d,
            fault,
            reason,
            None,
            &hint::written(d, call),
            shape.as_deref(),
        ),
    }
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
    if d.id == DEFAULT_ID {
        ours(raw, d, bound)
    } else {
        theirs(raw, d, bound)
    }
}

/// An answer of our own form: stored as it is, its calls checked where they stand; a
/// native call block outside code fails it whole (#971).
fn ours(raw: &str, d: &Dialect, bound: bool) -> Read {
    let g = d.grammar;
    let scanned = markup::scan(g, raw);
    let open = scanned
        .last()
        .filter(|s| matches!(s.found.body, Body::Open))
        .map(|s| (s.found.start, s.found.end));
    if bound && open.is_some() {
        return Read {
            text: raw.to_string(),
            open: true,
            ..Read::default()
        };
    }
    let mut blocks: Vec<String> = Vec::new();
    for s in scanned.iter().filter(|s| s.wrapper.is_none()) {
        match &s.found.body {
            Body::Bad(fault) => {
                blocks.push(malformed(d, fault, raw, s.found.start, s.found.end, None))
            }
            Body::Call(c) => {
                if let Err(reason) = tool_call(g, c) {
                    blocks.push(refused(
                        d,
                        c,
                        &reason,
                        Some((
                            &raw[s.found.start..s.found.end],
                            position(raw, s.found.start),
                        )),
                    ));
                }
            }
            Body::Open => {}
        }
    }
    blocks.extend(crate::call_check::check(&answer_of(g, raw), 0, d));
    // A CALL THAT NEVER CLOSES (#1306), the provider not at its bound: the model stopped inside
    // it. Told like any malformed call, and the answer is asked again whole
    if let Some((start, end)) = open {
        let fault = super::texts::FAULT_CUT;
        blocks.push(malformed(d, fault, raw, start, end, None));
    }
    // A NATIVE CALL BLOCK (#971): not our form, whatever else the answer holds — none of
    // its calls run, it is re-asked and kept as an attempt, never stored as a plain row (the
    // stored text would hold the foreign block, and every later pass would be refused)
    let native = markup::native_block(g, raw);
    if let (true, Some((_, start, end))) = (blocks.is_empty(), native) {
        blocks.push(crate::call_check::foreign_report(d, raw, (start, end)));
    }
    // THE GOOD ONES RUN: the calls that read cleanly are dispatched, the re-ask names the bad
    let ran = if native.is_some() || open.is_some() {
        0
    } else {
        crate::tool_parse::calls_of(g, raw)
            .iter()
            .filter(|c| crate::route::acting(c))
            .count()
    };
    let (bad, slips, unran) = verdict(blocks, ran);
    Read {
        text: raw.to_string(),
        bad,
        slips,
        unran,
        ..Read::default()
    }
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

/// A whole answer the dialect's parser refused, read block by block (owner, 2026-12-18:
/// a good call, a bad one and a good one run both good ones, and the bad one is told).
/// Each top-level block ([`dialect::top_blocks`]: a call quoted inside a value opens none)
/// is parsed alone, from its start to the next one's. Only a PARSER BREAK limits what runs
/// to the calls before it: a block whose end never arrives (its boundaries cannot be read),
/// or, when every block reads alone and the whole answer still does not, the last block
/// start before which the answer reads whole — the block told as the break never runs.
/// The prose, the calls that read, and the blocks that did not (their start, end and
/// fault). `None` when no call reads (the answer is then reported whole, from its first
/// block start).
fn by_block(
    d: &Dialect,
    answer: &str,
    whole: &str,
) -> Option<(String, Vec<dialect::Call>, Vec<(usize, usize, String)>)> {
    let (blocks, broken) = dialect::top_blocks(d, answer);
    let first = blocks.first().map(|b| b.0).or(broken)?;
    let mut prose = answer[..first].to_string();
    let (mut calls, mut faults) = (Vec::new(), Vec::new());
    for (i, &(at, _)) in blocks.iter().enumerate() {
        let end = blocks
            .get(i + 1)
            .map(|b| b.0)
            .or(broken)
            .unwrap_or(answer.len());
        match (d.parse)(&answer[at..end]) {
            Ok((p, cs)) => {
                prose.push_str(&p);
                calls.extend(cs);
            }
            Err(fault) => faults.push((at, end, fault)),
        }
    }
    if let Some(at) = broken {
        let fault = (d.parse)(&answer[at..])
            .err()
            .unwrap_or_else(|| whole.to_string());
        faults.push((at, answer.len(), fault));
    } else if faults.is_empty() {
        // every block reads alone: the break is where the answer stops reading whole
        let (at, (p, cs)) = blocks
            .iter()
            .rev()
            .find_map(|&(s, _)| (d.parse)(&answer[..s]).ok().map(|r| (s, r)))?;
        let fault = (d.parse)(&answer[at..])
            .err()
            .unwrap_or_else(|| whole.to_string());
        (prose, calls, faults) = (p, cs, vec![(at, answer.len(), fault)]);
    }
    (!calls.is_empty()).then_some((prose, calls, faults))
}

/// The 1-based line and column of `start` in `raw`.
fn position(raw: &str, start: usize) -> (usize, usize) {
    crate::call_check::place(raw, start)
}

/// Two stand-ins for `<` and `[` inside code (fences, backtick spans) and thinking, so a
/// native call written there is shown, not run — the code mask, whatever the form (owner,
/// 2026-12-03). Private-use characters the answer does not hold itself, put back once read.
fn stand_ins(raw: &str) -> (char, char) {
    let mut free = ('\u{E000}'..='\u{F8FF}').filter(|c| !raw.contains(*c));
    (
        free.next().expect("a free private-use character"),
        free.next().expect("a second one"),
    )
}

/// `raw` with every `<` and `[` inside code or thinking replaced by its stand-in. A native
/// call block is no code of the prose (DeepSeek writes a fenced JSON inside its block): a
/// block whose opener stands OUTSIDE code is filled before masking, left to right; an
/// opener inside code (a mention) opens nothing.
fn guarded(g: &Grammar, raw: &str, (lt, sq): (char, char)) -> String {
    let mut fill = raw.to_string();
    let mut at = 0usize;
    let blocks = dialect::native_blocks(g);
    loop {
        let next = blocks
            .iter()
            .filter_map(|(o, c)| fill[at..].find(o).map(|r| (at + r, *o, *c)))
            .min_by_key(|(k, _, _)| *k);
        let Some((o, open, close)) = next else { break };
        // the opener counts only where the text before it leaves no code open
        let probe = format!("{}x", &fill[..o]);
        let outside = crate::tool_parse::markup::code_masked(g, &probe).ends_with('x');
        if !outside {
            at = o + open.len();
            continue;
        }
        let end = fill[o + open.len()..]
            .find(close)
            .map_or(fill.len(), |r| o + open.len() + r + close.len());
        let filled: String = fill[o..end]
            .chars()
            .flat_map(|c| {
                if c == '\n' {
                    vec!['\n']
                } else {
                    vec!['x'; c.len_utf8()]
                }
            })
            .collect();
        fill.replace_range(o..end, &filled);
        at = end;
    }
    let masked = crate::tool_parse::markup::code_masked(g, &fill);
    let mb = masked.as_bytes();
    raw.char_indices()
        .map(|(i, c)| match c {
            '<' if mb[i] == b' ' => lt,
            '[' if mb[i] == b' ' => sq,
            c => c,
        })
        .collect()
}

/// The stand-ins put back.
fn unguarded(s: &str, (lt, sq): (char, char)) -> String {
    s.replace(lt, "<").replace(sq, "[")
}

/// An answer of a model's own call form: read by its dialect's parser, stored in our form.
/// Code and thinking are guarded first, so no call block inside them is read.
fn theirs(raw: &str, d: &Dialect, bound: bool) -> Read {
    let pair = stand_ins(raw);
    let mut r = theirs_guarded(&guarded(d.grammar, raw, pair), d, bound);
    r.text = unguarded(&r.text, pair);
    r.bad = r.bad.map(|b| unguarded(&b, pair));
    r.slips = r.slips.map(|b| unguarded(&b, pair));
    r.unran = r.unran.map(|b| unguarded(&b, pair));
    r
}

fn theirs_guarded(raw: &str, d: &Dialect, bound: bool) -> Read {
    // the thinking split reads only what stands before the first call block: a native
    // call's text may hold a think marker (a file's text), which is no closer
    let g = d.grammar;
    let (head, tail) = call_split(raw, d);
    let answer = format!("{}{tail}", crate::think::without_thinking(g, head));
    let parsed = (d.parse)(&answer);
    let mut blocks: Vec<String> = Vec::new();
    // THE CUT (owner, 2026-12-03): the provider stopped at its output bound AND a tool
    // marker of the dialect stands after the last call it could read
    let cut = if bound {
        cut_of(&answer, d, &parsed)
    } else {
        None
    };
    // A refused parse of an answer of several blocks: each block is read alone; the ones that
    // read are kept, the others are reported, each from where it starts
    let whole = parsed.is_ok() && cut.is_none();
    let parsed = match parsed {
        Err(fault) if cut.is_none() => match by_block(d, &answer, &fault) {
            Some((prose, calls, faults)) => {
                blocks.extend(
                    faults
                        .iter()
                        .map(|(at, end, f)| malformed(d, f, &answer, *at, *end, None)),
                );
                Ok((prose, calls))
            }
            None => Err(fault),
        },
        other => other,
    };
    let (prose, calls, tail) = match (cut, parsed) {
        (Some((prose, calls, tail)), _) => (prose, calls, Some(tail)),
        (None, Ok((prose, calls))) => (prose, calls, None),
        (None, Err(fault)) => {
            let text = stored(g, head, &answer, &[]);
            let at = (d.starts)(&answer).first().copied().unwrap_or(0);
            let end = answer.len();
            return Read {
                text,
                bad: Some(malformed(d, &fault, &answer, at, end, None)),
                ..Read::default()
            };
        }
    };
    // A CALL INSIDE A WRAPPER (#1159): held back and told, as in a JSON chat; its wrapper's
    // opener is no wrapper of no call for the check of the prose
    let (calls, wrapped, wrappers) = if whole {
        crate::call_check::wrapped_native(d, &answer, calls)
    } else {
        (calls, Vec::new(), Vec::new())
    };
    blocks.extend(wrapped);
    let (prose, own) = crate::call_check::other_form(d, &prose);
    blocks.extend(own);
    let mut good: Vec<dialect::Call> = Vec::new();
    let mut ran = 0usize;
    for c in calls {
        match tool_call(g, &c) {
            Err(reason) => blocks.push(refused(d, &c, &reason, None)),
            Ok(t) => {
                ran += usize::from(crate::route::acting(&t));
                good.push(c);
            }
        }
    }
    blocks.extend(crate::call_check::check(
        &unwrapped(&prose, &answer, &wrappers),
        0,
        d,
    ));
    let mut text = stored(g, head, &prose, &good);
    if let Some(tail) = &tail {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&crate::stream_parts::unsent_line(tail));
    }
    // every report is already written in the chat's own form, once (#1159)
    let (bad, slips, unran) = verdict(blocks, ran);
    Read {
        text,
        bad,
        slips,
        unran,
        open: false,
        cut: tail.is_some(),
    }
}

/// `prose` with the opener of each wrapper told already (`wrappers`, spans in `answer`)
/// blanked, in order, so the check of the prose does not tell it again as a wrapper of no
/// call.
fn unwrapped(prose: &str, answer: &str, wrappers: &[(usize, usize)]) -> String {
    let mut out = prose.to_string();
    let mut from = 0usize;
    for &(s, e) in wrappers {
        let opener = &answer[s..e];
        if let Some(at) = out[from..].find(opener).map(|i| i + from) {
            out.replace_range(at..at + opener.len(), &" ".repeat(opener.len()));
            from = at + opener.len();
        }
    }
    out
}

/// A cut answer of a native dialect: (the prose before the cut call, the whole calls
/// before it, the cut call's text from its start), when a call block of the dialect stands
/// after the last call the parser read: the text before the LAST block start reads to the
/// calls the whole text does (a format that skips a broken call reads the same count), and
/// the last block gave none.
fn cut_of(
    answer: &str,
    d: &Dialect,
    parsed: &Result<(String, Vec<dialect::Call>), String>,
) -> Option<(String, Vec<dialect::Call>, String)> {
    let at = *(d.starts)(answer).last()?;
    let (prose, calls) = (d.parse)(&answer[..at])
        .ok()
        .filter(|(prose, _)| !(d.marker)(prose))?;
    match parsed {
        Ok((_, all)) if all.len() != calls.len() => None,
        _ => Some((prose, calls, answer[at..].to_string())),
    }
}

/// `raw` split just past the end of the first tool marker of `d` that stands outside a
/// thought: (the text up to it, the rest, the call block). No marker, or one inside a
/// thought: all of it, and nothing.
fn call_split<'a>(raw: &'a str, d: &Dialect) -> (&'a str, &'a str) {
    if !(d.marker)(raw) {
        return (raw, "");
    }
    // the smallest prefix that holds a marker: where that marker ends
    let ends: Vec<usize> = raw.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
    let (mut lo, mut hi) = (0usize, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if (d.marker)(&raw[..ends[mid]]) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let at = ends[lo];
    let head = &raw[..at];
    let g = d.grammar;
    let seen = &head[crate::think::stray_end(g, head)..];
    let in_thought = seen
        .rfind(g.think_open())
        .is_some_and(|o| seen.rfind(g.think_close()).is_none_or(|c| c < o));
    if in_thought {
        (raw, "")
    } else {
        (head, &raw[at..])
    }
}

/// The stored text of a native answer: its thinking marked, its prose, its calls in our
/// form one to a line.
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
        || crate::tool_parse::markup::scan(g, &after)
            .iter()
            .filter(|s| s.wrapper.is_none() && matches!(s.found.body, Body::Call(_)))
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

/// The ANSWER of a raw text of our own form: every `<think>…</think>` span dropped,
/// except a marker inside a call (a file's text may hold `<think>`, S15): a span opens
/// only outside every call, and one that never closes runs to the end. Text before a stray
/// `</think>` is thinking. Trimmed.
pub(crate) fn answer_of(g: &Grammar, raw: &str) -> String {
    let mut out = String::new();
    let mut at = crate::think::stray_end(g, raw);
    for f in dialect::scan(g, raw) {
        out.push_str(&unthought(g, &raw[at..f.start]));
        out.push_str(&raw[f.start..f.end]);
        at = f.end;
    }
    out.push_str(&unthought(g, &raw[at..]));
    fantastic_bundle::py_strip(&out).to_string()
}

/// `text` without its `<think>` spans (an unclosed one runs to the end).
fn unthought(g: &Grammar, text: &str) -> String {
    let (open, close) = (g.think_open(), g.think_close());
    let mut out = String::new();
    let mut i = 0usize;
    while let Some(o) = text[i..].find(open) {
        out.push_str(&text[i..i + o]);
        match text[i + o..].find(close) {
            Some(c) => i += o + c + close.len(),
            None => return out,
        }
    }
    out.push_str(&text[i..]);
    out
}
