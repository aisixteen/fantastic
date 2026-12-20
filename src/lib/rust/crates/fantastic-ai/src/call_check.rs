//! The CALL CHECKER — what a model wrote as a call that is not one.
//!
//! A call is `{json}` in OUR form (or the model's own dialect's form, read by
//! [`crate::dialect`]); the call names (the dialect grammar's [`Grammar::tools`]) are known. The checker looks in the
//! answer for what carries that vocabulary and is NOT a call of the model's dialect:
//!
//! - a call written INSIDE a wrapper tag (`<tool_call>{…}</tool_call>`): the
//!   router refuses it (#188), and the report shows it bare;
//! - an answer holding a wrapper tag and NO call (`<tool_call> <function_calls>`);
//! - a JSON object in another call shape (`{"tool": …}`, `"parameters"`).
//!
//! Each is reported through the one call-fault hinter ([`crate::model_format::hint`]): where
//! it starts, the model's own block, and the call to write instead, written in the model's
//! own dialect from what it wrote.
//!
//! A call that would run a destructive command (`risky`, #255) is shown with its
//! command left out and a `careful:` line naming the pattern.
//!
//! Nothing here runs a call. Positions are BYTE offsets into the answer; lines and
//! columns are counted in characters.

use crate::dialect::{self, Body, Call, Dialect};
use crate::grammar::Grammar;
use crate::model_format::fill;
use crate::model_format::hint::{self, Fault};
use crate::model_format::texts::{
    REPORT_HEAD, REPORT_HEAD_RAN, REPORT_JSON, REPORT_OTHER_FORM, REPORT_WRAPPED,
    REPORT_WRAPPER_ONLY,
};
use crate::tool_parse::defang;
use crate::tool_parse::markup::{blank_found, open_tags, open_wrapper, scan, OpenTag};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// At most this many malformed calls are reported per answer, then a count.
pub const MAX_REPORTS: usize = 3;
// The words of a report, the form included, are resource files
// (`model_format/res/texts/`, #760).

/// The keys other call shapes name a tool under; the grammar's own name key is read too.
const NAME_KEYS: [&str; 4] = ["name", "tool", "tool_name", "function"];
/// The keys other call shapes hold arguments under; the grammar's own arguments key is read too.
const ARGS_KEYS: [&str; 2] = ["arguments", "parameters"];

/// `key` first, then every entry of `others` that is not `key`.
fn keys<'k>(key: &'k str, others: &[&'k str]) -> Vec<&'k str> {
    std::iter::once(key)
        .chain(others.iter().copied().filter(|k| *k != key))
        .collect()
}

/// A JSON object opening with a name key and one of `g`'s tool names.
fn json_re(g: &Grammar) -> Regex {
    let quote = |v: Vec<&str>| {
        v.into_iter()
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join("|")
    };
    // a named call, or `send`'s arguments written bare (`{"routing": …, "payload": …}`)
    Regex::new(&format!(
        r#"\{{\s*(?:"(?:{})"\s*:\s*"({})"|"{}"\s*:)"#,
        quote(keys(g.key("name"), &NAME_KEYS)),
        quote(g.tools()),
        regex::escape(g.key("routing"))
    ))
    .expect("json")
}

/// The placeholder for a destructive command's `command` and `args` (#255).
/// Copied as it is, exec refuses it, so no harm comes of it.
const LEFT_OUT: &str = include_str!("model_format/res/texts/hint_left_out.txt");
/// The line that opens a rewrite.
const WRITE_IT: &str = include_str!("model_format/res/texts/hint_write_it.txt");

fn strip_tags_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<[^<>]*>").expect("strip"))
}

/// Destructive git commands, by the label shown to the model (#255).
fn git_risky_re() -> &'static [(&'static str, Regex)] {
    static R: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    R.get_or_init(|| {
        [
            (crate::REFUSALS.text("call_check.git_stash"), r"\bgit\b[^;&|\n]*?\sstash\b"),
            (
                crate::REFUSALS.text("call_check.git_reset"),
                r"\bgit\b[^;&|\n]*?\sreset\b[^;&|\n]*\s--hard\b",
            ),
            (
                crate::REFUSALS.text("call_check.git_clean"),
                r"\bgit\b[^;&|\n]*?\sclean\b[^;&|\n]*\s(?:-[A-Za-z]*f[A-Za-z]*|--force)\b",
            ),
            (
                crate::REFUSALS.text("call_check.git_push"),
                r"\bgit\b[^;&|\n]*?\spush\b[^;&|\n]*\s(?:--force(?:-with-lease)?|-[A-Za-z]*f[A-Za-z]*)\b",
            ),
        ]
        .into_iter()
        .map(|(label, pat)| (label, Regex::new(pat).expect("git risky")))
        .collect()
    })
}

/// `rm` with both a recursive and a force flag, in any spelling (#255).
fn rm_rf(line: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r"\brm((?:\s+-[A-Za-z-]+)+)").expect("rm"));
    re.captures_iter(line).any(|c| {
        let flags: Vec<&str> = c[1].split_whitespace().collect();
        let single = |f: &str| f.starts_with('-') && !f.starts_with("--");
        let recursive = flags.iter().any(|&f| {
            f == "--recursive" || (single(f) && f.chars().any(|ch| ch == 'r' || ch == 'R'))
        });
        let force = flags
            .iter()
            .any(|&f| f == "--force" || (single(f) && f.contains('f')));
        recursive && force
    })
}

fn flat(v: &Value) -> String {
    match v {
        Value::Array(xs) => xs
            .iter()
            .map(crate::helpers::shown)
            .collect::<Vec<_>>()
            .join(" "),
        other => crate::helpers::shown(other),
    }
}

/// The label of the destructive pattern an exec `start`/`run` call holds, if any.
/// Why: #255. The rewrite of an exec call is a ready-to-run call, so a destructive
/// one must not come back whole.
fn risky(args: &[(String, Value)]) -> Option<&'static str> {
    let exec = args
        .iter()
        .any(|(k, v)| k.as_str() == "type" && matches!(flat(v).trim(), "start" | "run"));
    if !exec {
        return None;
    }
    let line = args
        .iter()
        .filter(|(k, _)| k.as_str() == "command" || k.as_str() == "args")
        .map(|(_, v)| flat(v))
        .collect::<Vec<_>>()
        .join(" ");
    let line = strip_tags_re().replace_all(&line, " ").into_owned();
    if let Some((label, _)) = git_risky_re().iter().find(|(_, re)| re.is_match(&line)) {
        return Some(*label);
    }
    if rm_rf(&line) {
        Some("rm -rf")
    } else {
        None
    }
}

/// A call's named arguments, in the order written.
pub(crate) type Args = Vec<(String, Value)>;

/// A rewrite's payload with a destructive exec command left out (#255), for every call
/// type's rewrite (the default checker's and the crate-read types'): the `careful:` line and the
/// payload to show, `command` and `args` as [`LEFT_OUT`]. `None` when nothing is risky.
pub(crate) fn left_out(payload: &[(String, Value)]) -> Option<(String, Args)> {
    let what = risky(payload)?;
    let shown: Args = payload
        .iter()
        .map(|(k, v)| {
            if k.as_str() == "command" || k.as_str() == "args" {
                (k.clone(), Value::String(LEFT_OUT.to_string()))
            } else {
                (k.clone(), v.clone())
            }
        })
        .collect();
    Some((
        fill(
            include_str!("model_format/res/texts/hint_careful.txt"),
            &[("what", what)],
        ),
        shown,
    ))
}

/// One call, written for the model in its own dialect; `None` when its template refuses
/// it — the report then shows no form at all (no fallback to ours, owner 2026-12-03).
fn written(d: &Dialect, call: &Call) -> Option<String> {
    match (d.render)(std::slice::from_ref(call)) {
        Ok(w) => Some(w),
        Err(e) => {
            crate::model_format::map::record_fault(format!("{}: {e}", d.id));
            None
        }
    }
}

/// The payload of `c`: a `send`'s payload, or any other call's arguments.
fn payload_of(g: &Grammar, c: &Call) -> Args {
    let obj = match &c.arguments {
        Value::Object(a) if c.name == g.tool("send") => {
            a.get(g.key("payload")).and_then(Value::as_object).cloned()
        }
        Value::Object(a) => Some(a.clone()),
        _ => None,
    };
    obj.map(|o| o.into_iter().collect()).unwrap_or_default()
}

/// The lines for one call's rewrite: the form to write, or, for a destructive exec
/// call, a `careful:` line with its command left out (#255).
pub(crate) fn rewrite(d: &Dialect, call: &Call) -> Vec<String> {
    let g = d.grammar;
    let (send, payload) = (g.tool("send"), g.key("payload"));
    match left_out(&payload_of(g, call)) {
        None => written(d, call)
            .map(|w| vec![WRITE_IT.to_string(), w])
            .unwrap_or_default(),
        Some((careful, shown)) => {
            let mut c = call.clone();
            if let Value::Object(a) = &mut c.arguments {
                let target = if c.name == send {
                    a.get_mut(payload).and_then(Value::as_object_mut)
                } else {
                    Some(a)
                };
                if let Some(t) = target {
                    for (k, v) in shown {
                        if t.contains_key(&k) {
                            t.insert(k, v);
                        }
                    }
                }
            }
            let mut v = vec![careful];
            if let Some(w) = written(d, &c) {
                v.extend([WRITE_IT.to_string(), w]);
            }
            v
        }
    }
}

fn newlines(s: &str, upto: usize) -> usize {
    s[..upto].matches('\n').count()
}

/// The 1-based line and column of byte `start` in `text`, the column counted in chars.
pub(crate) fn place(text: &str, start: usize) -> (usize, usize) {
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    (
        newlines(text, start) + 1,
        text[line_start..start].chars().count() + 1,
    )
}

/// The rewrite of `calls` as the report's `write` filler; `None` when nothing could be
/// written.
fn rewritten(d: &Dialect, calls: &[Call]) -> Option<String> {
    let lines: Vec<String> = calls.iter().flat_map(|c| rewrite(d, c)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The model's own `block` as its report shows it. When one of `calls` runs a destructive
/// command (#255), the block leaves it out as the form does: the value of every `command`
/// and `args` key is [`LEFT_OUT`], and a block with no such key to blank is left out whole.
fn shown_block(g: &Grammar, block: &str, calls: &[Call]) -> String {
    if !calls.iter().any(|c| risky(&payload_of(g, c)).is_some()) {
        return block.to_string();
    }
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r#""(?:command|args)"\s*:\s*"#).expect("keys"));
    let hole = Value::String(LEFT_OUT.to_string()).to_string();
    let (mut out, mut at) = (String::new(), 0usize);
    for m in re.find_iter(block) {
        if m.start() < at {
            continue;
        }
        let rest = &block[m.end()..];
        let mut de = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        let len = match de.next() {
            Some(Ok(_)) => de.byte_offset(),
            _ => rest.len(),
        };
        out.push_str(&block[at..m.end()]);
        out.push_str(&hole);
        at = m.end() + len;
    }
    if at == 0 {
        return LEFT_OUT.to_string();
    }
    out.push_str(&block[at..]);
    out
}

/// The report of a call fault that starts at byte `start` of `text`, its block
/// `text[start..end]`, through the one hinter; `calls` are the block's calls as read, the
/// form to write ([`rewritten`]).
fn reported(
    d: &Dialect,
    fault: Fault,
    reason: &str,
    text: &str,
    (start, end): (usize, usize),
    calls: &[Call],
) -> String {
    hint::report(
        d,
        fault,
        reason,
        Some(place(text, start)),
        &shown_block(d.grammar, &text[start..end], calls),
        rewritten(d, calls).as_deref(),
    )
}

/// The report for a call written INSIDE a wrapper (see [`scan`]): not dispatched; the
/// block runs from the wrapper's opener through the call, and the call is shown bare — the
/// form to write.
fn wrapped_report(
    d: &Dialect,
    text: &str,
    calls: &[Call],
    wrapper: &OpenTag,
    end: usize,
) -> String {
    reported(
        d,
        Fault::Wrapped,
        REPORT_WRAPPED,
        text,
        (wrapper.start, end),
        calls,
    )
}

/// An answer holding no call, whose tags are left open — a wrapper that holds no call.
/// Named after the outermost open tag, with the shape to write and the done line, so a
/// finished answer still ends. `None` when there is any call-shaped text, so a call that
/// ran is never followed by a report about its own wrapper.
fn wrapper_only(d: &Dialect, answer: &str) -> Option<(OpenTag, String)> {
    let g = d.grammar;
    if !scan(g, answer).is_empty() {
        return None;
    }
    let outer = open_tags(g, answer).into_iter().next()?;
    let why = fill(
        REPORT_WRAPPER_ONLY,
        &[("tag", defang(g, &answer[outer.start..outer.end]).as_str())],
    );
    let r = reported(
        d,
        Fault::WrapperOnly,
        &why,
        answer,
        (outer.start, answer.len()),
        &[],
    );
    Some((outer, r))
}

/// The calls of a native answer of our XML twin's form written INSIDE a wrapper marker,
/// as a JSON chat's wrapped call is (#1159: both forms are told the same): each is held
/// back and reported, rewritten bare. `calls` is what the dialect read from `answer`;
/// they are matched to its top-level blocks, and when the blocks do not account for them
/// one by one, nothing is held back. Returns the calls that run, the reports, and the
/// wrappers' spans.
pub(crate) fn wrapped_native(
    d: &Dialect,
    answer: &str,
    calls: Vec<Call>,
) -> (Vec<Call>, Vec<String>, Vec<(usize, usize)>) {
    let g = d.grammar;
    let (blocks, broken) = dialect::top_blocks(d, answer);
    let per: Vec<usize> = blocks
        .iter()
        .map(|&(s, e)| (d.parse)(&answer[s..e]).map_or(0, |(_, cs)| cs.len()))
        .collect();
    if broken.is_some() || per.iter().sum::<usize>() != calls.len() {
        return (calls, Vec::new(), Vec::new());
    }
    let mut blank = answer.to_string();
    for &(s, e) in &blocks {
        let filled: String = answer[s..e]
            .chars()
            .flat_map(|c| {
                if c == '\n' {
                    vec!['\n']
                } else {
                    vec![' '; c.len_utf8()]
                }
            })
            .collect();
        blank.replace_range(s..e, &filled);
    }
    let (mut kept, mut reports, mut spans) = (Vec::new(), Vec::new(), Vec::new());
    let mut rest = calls.into_iter();
    for (&(s, e), n) in blocks.iter().zip(per) {
        let mine: Vec<Call> = rest.by_ref().take(n).collect();
        let wrapper = answer[s..]
            .starts_with(g.call_open())
            .then(|| open_wrapper(g, &blank[..s]))
            .flatten();
        match wrapper {
            Some(w) => {
                reports.push(wrapped_report(d, answer, &mine, &w, e));
                spans.push((w.start, w.end));
            }
            None => kept.extend(mine),
        }
    }
    (kept, reports, spans)
}

/// The report of the native call block `raw[start..end]` a JSON chat's answer holds: its
/// calls, when the block is our XML twin's and reads, written in `d`'s form (through
/// [`rewrite`], so a destructive command is still left out, from the block too).
pub(crate) fn foreign_report(d: &Dialect, raw: &str, (start, end): (usize, usize)) -> String {
    let g = d.grammar;
    let block = &raw[start..end];
    let calls = block
        .starts_with(g.call_open())
        .then(|| (dialect::xml_dialect(g).parse)(block).ok())
        .flatten()
        .map(|(_, calls)| calls)
        .unwrap_or_default();
    reported(
        d,
        Fault::OtherForm,
        REPORT_OTHER_FORM,
        raw,
        (start, end),
        &calls,
    )
}

/// The JSON objects that name a tool, outside every call of the answer: `(start, end, report)`.
fn foreign(d: &Dialect, answer: &str, covered: &[(usize, usize)]) -> Vec<(usize, String)> {
    let g = d.grammar;
    let found: Vec<dialect::Found> = dialect::scan(g, answer);
    // our calls are blanked, and so is code: a JSON object written in code is shown, not run
    let masked = crate::tool_parse::markup::code_masked(g, &blank_found(answer, &found));
    let re = json_re(g);
    let (name_keys, args_keys) = (
        keys(g.key("name"), &NAME_KEYS),
        keys(g.key("arguments"), &ARGS_KEYS),
    );
    let inside = |at: usize| covered.iter().any(|(a, b)| at >= *a && at < *b);
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut at = 0usize;
    while let Some(m) = re.find_at(&masked, at) {
        let mut de = serde_json::Deserializer::from_str(&masked[m.start()..]).into_iter::<Value>();
        let parsed = de.next().and_then(Result::ok);
        let end = m.start() + de.byte_offset().max(m.len());
        at = end.max(m.end());
        if inside(m.start()) {
            continue;
        }
        let Some(Value::Object(obj)) = parsed else {
            continue;
        };
        let name = name_keys
            .iter()
            .find_map(|k| obj.get(*k).and_then(Value::as_str));
        // `send`'s arguments with no call around them: the call they are is `send`
        let bare = name.is_none()
            && obj.contains_key(g.key("routing"))
            && obj.contains_key(g.key("payload"));
        let Some(name) = name.or(bare.then_some("send")) else {
            continue;
        };
        let args = if bare {
            Value::Object(obj.clone())
        } else {
            args_keys
                .iter()
                .find_map(|k| obj.get(*k).cloned())
                .unwrap_or_else(|| Value::Object(Map::new()))
        };
        let call = Call {
            name: name.to_string(),
            arguments: args,
        };
        // bare arguments are their own fault; a call in another shape is another form
        let (fault, why) = if bare {
            (Fault::BareArguments, "")
        } else {
            (Fault::OtherForm, REPORT_JSON)
        };
        out.push((
            m.start(),
            reported(d, fault, why, answer, (m.start(), end), &[call]),
        ));
    }
    out
}

/// The calls of OUR form a native-dialect model wrote in its prose: each is reported (not run),
/// rewritten in the model's dialect. Returns the prose without them, and the reports.
pub(crate) fn other_form(d: &Dialect, prose: &str) -> (String, Vec<String>) {
    let (mut kept, mut reports, mut at) = (String::new(), Vec::new(), 0usize);
    for f in dialect::scan(d.grammar, prose) {
        kept.push_str(&prose[at..f.start]);
        at = f.end;
        // a whole call is rewritten in the model's form; a broken or cut one is shown only
        let calls = match &f.body {
            Body::Call(call) => std::slice::from_ref(call),
            _ => &[],
        };
        reports.push(reported(
            d,
            Fault::OtherForm,
            REPORT_OTHER_FORM,
            prose,
            (f.start, f.end),
            calls,
        ));
    }
    kept.push_str(&prose[at..]);
    (kept, reports)
}

/// Every malformed call of the answer with where it starts, in document order,
/// unbounded. [`check`] reports the first [`MAX_REPORTS`].
fn found_all(d: &Dialect, answer: &str) -> Vec<(usize, String)> {
    let scanned = scan(d.grammar, answer);
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut covered: Vec<(usize, usize)> = scanned
        .iter()
        .map(|s| (s.found.start, s.found.end))
        .collect();
    for s in &scanned {
        match (&s.wrapper, &s.found.body) {
            (Some(w), Body::Call(call)) => {
                covered.push((w.start, s.found.start));
                found.push((
                    s.found.start,
                    wrapped_report(d, answer, std::slice::from_ref(call), w, s.found.end),
                ));
            }
            // a wrapped call with a fault inside: refused too, and the fault named
            (Some(w), Body::Bad(fault)) => {
                covered.push((w.start, s.found.end));
                let why = fill(
                    include_str!("model_format/res/texts/hint_also_inner.txt"),
                    &[
                        ("wrapped", REPORT_WRAPPED),
                        ("fault", &hint::fill_reason(d, &fault.to_string())),
                    ],
                );
                found.push((
                    s.found.start,
                    reported(d, Fault::Wrapped, &why, answer, (w.start, s.found.end), &[]),
                ));
            }
            _ => {}
        }
    }
    if found.is_empty() {
        if let Some((outer, r)) = wrapper_only(d, answer) {
            // The wrapper holds no call: what follows it is part of that report.
            covered.push((outer.start, answer.len()));
            found.push((outer.start, r));
        }
    }
    found.extend(foreign(d, answer, &covered));
    found.extend(token_marked(d, answer, &covered));
    found.extend(headless(d, answer, &covered));
    found.sort_by_key(|(at, _)| *at);
    found
}

// ─── a model's own token-marked call form (`<|open|>call tool="…"<|sep|>…`) ─────────────

const OPEN: &str = "<|open|>";
const CLOSE: &str = "<|close|>";

/// The value of `attr="…"` in a token-marked opener's head.
fn attr<'a>(head: &'a str, attr: &str) -> Option<&'a str> {
    let at = head.find(&format!("{attr}=\""))? + attr.len() + 2;
    head[at..].split_once('"').map(|(v, _)| v)
}

/// One piece of a token-marked block: an opener's head, a closer's name, or text.
#[derive(Debug, PartialEq)]
enum Tok<'a> {
    Open(&'a str),
    Close(&'a str),
    Text(&'a str),
}

/// The pieces of a token-marked block. The markers are read loosely (`<|sep|>` and
/// `<|sep>` alike), as a model writes them: an opener's head runs to its separator, a
/// closer's name to the next marker.
fn tokens(s: &str) -> Vec<Tok<'_>> {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r"<\|(open|close|sep)\|?>").expect("marks"));
    let mut out = Vec::new();
    let marks: Vec<(usize, usize, &str)> = re
        .captures_iter(s)
        .map(|c| {
            let m = c.get(0).expect("whole");
            (m.start(), m.end(), c.get(1).expect("kind").as_str())
        })
        .collect();
    let mut at = 0usize;
    for (i, (start, end, kind)) in marks.iter().enumerate() {
        if *start < at {
            continue;
        }
        if *start > at {
            out.push(Tok::Text(&s[at..*start]));
        }
        let next = marks.get(i + 1).map_or(s.len(), |m| m.0);
        match *kind {
            "open" => out.push(Tok::Open(s[*end..next].trim())),
            "close" => out.push(Tok::Close(s[*end..next].trim())),
            _ => {
                at = *end;
                continue;
            }
        }
        at = next;
    }
    if at < s.len() {
        out.push(Tok::Text(&s[at..]));
    }
    out
}

/// The arguments from `t[i..]` up to the first closer no argument takes: `(arguments, i)`.
/// An `object` holds arguments again; it ends at `<|close|>object` (then its argument's
/// closer) or at its argument's own closer. A value is its text, read as JSON unless typed
/// `string`.
fn marked_args(t: &[Tok<'_>], mut i: usize) -> Option<(Map<String, Value>, usize)> {
    let mut out = Map::new();
    loop {
        while let Some(Tok::Text(x)) = t.get(i) {
            if !x.trim().is_empty() {
                return None;
            }
            i += 1;
        }
        let Some(Tok::Open(head)) = t.get(i) else {
            return Some((out, i));
        };
        let key = attr(head, "key")?.to_string();
        i += 1;
        let v = if attr(head, "type") == Some("object") {
            let (inner, j) = marked_args(t, i)?;
            i = j;
            if t.get(i) == Some(&Tok::Close("object")) {
                i += 1;
            }
            Value::Object(inner)
        } else {
            let raw = match t.get(i) {
                Some(Tok::Text(x)) => {
                    i += 1;
                    *x
                }
                _ => "",
            };
            match attr(head, "type") {
                Some("string") => Value::String(raw.to_string()),
                _ => serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string())),
            }
        };
        if t.get(i) != Some(&Tok::Close("argument")) {
            return None;
        }
        i += 1;
        out.insert(key, v);
    }
}

/// The calls written in a model's own token-marked form, outside our calls: each is
/// reported (not run) and rewritten in the chat's form. A block that does not read is
/// reported with the form only.
fn token_marked(d: &Dialect, answer: &str, covered: &[(usize, usize)]) -> Vec<(usize, String)> {
    let opener = format!("{OPEN}call ");
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(i) = answer[at..].find(&opener).map(|i| i + at) {
        let close = format!("{CLOSE}call");
        let end = answer[i..].find(&close).map_or(answer.len(), |e| {
            let after = i + e + close.len();
            // its separator, as loosely as the model writes it
            after
                + ["<|sep|>", "<|sep>"]
                    .iter()
                    .find(|s| answer[after..].starts_with(**s))
                    .map_or(0, |s| s.len())
        });
        at = end;
        if covered.iter().any(|(a, b)| i >= *a && i < *b) {
            continue;
        }
        let call = {
            let t = tokens(&answer[i..end]);
            match t.first() {
                Some(Tok::Open(head)) => attr(head, "tool").and_then(|name| {
                    marked_args(&t, 1).map(|(args, _)| Call {
                        name: name.to_string(),
                        arguments: Value::Object(args),
                    })
                }),
                _ => None,
            }
        };
        let calls: Vec<Call> = call.into_iter().collect();
        out.push((
            i,
            reported(
                d,
                Fault::OtherForm,
                REPORT_OTHER_FORM,
                answer,
                (i, end),
                &calls,
            ),
        ));
    }
    out
}

/// Parameters written with no call opener before them (`<parameter name="routing">…` and a
/// closer, the `<invoke name="…">` line left out), outside every call: each run of them is
/// reported (not run); `send`'s two arguments are shown rewritten as the whole call.
fn headless(d: &Dialect, answer: &str, covered: &[(usize, usize)]) -> Vec<(usize, String)> {
    let g = d.grammar;
    let (open, close) = (g.argument_open(), g.argument_close());
    // our calls are blanked, and so is code: parameters written in code are shown, not run
    let found: Vec<dialect::Found> = dialect::scan(g, answer);
    let masked = crate::tool_parse::markup::code_masked(g, &blank_found(answer, &found));
    // every block that HAS an opener is a whole call (of any form), not a headless one
    let mut whole: Vec<(usize, usize)> = covered.to_vec();
    let mut from = 0usize;
    while let Some(o) = answer[from..].find(g.call_open()).map(|o| o + from) {
        let e = answer[o..]
            .find(g.call_close())
            .map_or(answer.len(), |e| o + e + g.call_close().len());
        whole.push((o, e));
        from = e.max(o + 1);
    }
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(i) = masked.get(at..).and_then(|m| m.find(open)).map(|i| i + at) {
        if whole.iter().any(|(a, b)| i >= *a && i < *b) {
            at = i + open.len();
            continue;
        }
        // the run: parameters and white space, then the call's closer when it is there
        let (mut args, mut end, mut rest) = (Map::new(), i, &answer[i..]);
        while let Some(after) = rest.trim_start().strip_prefix(open) {
            let Some((key, after)) = after.split_once(g.name_close()) else {
                break;
            };
            let Some((raw, after)) = after.split_once(close) else {
                break;
            };
            let v = serde_json::from_str::<Value>(raw)
                .unwrap_or_else(|_| Value::String(raw.to_string()));
            args.insert(key.to_string(), v);
            end = answer.len() - after.len();
            rest = after;
        }
        if let Some(after) = rest.trim_start().strip_prefix(g.call_close()) {
            end = answer.len() - after.len();
        }
        at = end.max(i + open.len());
        // the XML form's bare arguments: `send`'s two are shown as the whole call
        let calls: Vec<Call> = (args.contains_key(g.key("routing"))
            && args.contains_key(g.key("payload")))
        .then(|| Call {
            name: g.tool("send").into(),
            arguments: Value::Object(args),
        })
        .into_iter()
        .collect();
        out.push((
            i,
            reported(d, Fault::BareArguments, "", answer, (i, end), &calls),
        ));
    }
    out
}

/// `reports` of the bad blocks of an answer whose other `ran` calls were dispatched: each
/// report's head no longer says nothing ran, and each ends with how many did, so the model
/// writes again only the bad block.
#[must_use]
pub(crate) fn ran_reports(reports: Vec<String>, ran: usize) -> Vec<String> {
    let mark = |head: &'static str| head.split(" line {line}").next().unwrap_or(head);
    let tail = if ran == 1 {
        include_str!("model_format/res/texts/hint_ran_one.txt").to_string()
    } else {
        fill(
            include_str!("model_format/res/texts/hint_ran_many.txt"),
            &[("ran", &ran.to_string())],
        )
    };
    reports
        .into_iter()
        .map(|r| {
            let r = r.replacen(mark(REPORT_HEAD), mark(REPORT_HEAD_RAN), 1);
            format!("{r}\n{tail}")
        })
        .collect()
}

/// One report per call the answer wrote wrongly, in document order (at most
/// [`MAX_REPORTS`], then a count); empty when there is none. A wrongly written call is
/// a call inside a wrapper tag (refused by the router, see [`scan`]), a call in the tag
/// form, or a JSON object in another call shape. An answer with nothing but an open
/// wrapper gets one report naming it. `ran` is how many of the answer's calls were
/// dispatched — said in each report, so the model knows its well-formed calls are not to
/// be written again. The calls to write instead are written in `d`, the model's dialect.
#[must_use]
pub fn check(answer: &str, ran: usize, d: &Dialect) -> Vec<String> {
    let found = found_all(d, answer);
    let total = found.len();
    let mut reports: Vec<String> = found
        .into_iter()
        .take(MAX_REPORTS)
        .map(|(_, r)| r)
        .collect();
    if total > MAX_REPORTS {
        if let Some(last) = reports.last_mut() {
            last.push_str(&fill(
                include_str!("model_format/res/texts/hint_more.txt"),
                &[("n", &(total - MAX_REPORTS).to_string())],
            ));
        }
    }
    if ran > 0 {
        reports = ran_reports(reports, ran);
    }
    reports
}

#[cfg(test)]
#[path = "tests_call_check.rs"]
mod tests;
