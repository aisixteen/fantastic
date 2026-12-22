//! The CALL CHECKER — what a model wrote as a call that is not one.
//!
//! A call is `{json}` in OUR form (or the model's own dialect's form, read by
//! [`crate::dialect`]); the call names (the dialect grammar's [`Grammar::tools`]) are known. The checker looks in the
//! answer for what carries that vocabulary and is NOT a call of the model's dialect:
//!
//! - a call written INSIDE a wrapper tag (`<tool_call>{…}</tool_call>`): the
//!   router refuses it (#188), and the report shows it bare;
//! - an answer holding a wrapper tag and NO call (`<tool_call> <function_calls>`), or, in the
//!   form rows are stored in, one around nothing beside its calls;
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

use crate::dialect::{Call, Dialect, Foreign, Part, Say, What};
use crate::grammar::Grammar;
use crate::model_format::fill;
use crate::model_format::hint::{self, Fault};
use crate::model_format::texts::FAULT_STRAY_CLOSER;
use crate::model_format::texts::{
    REPORT_HEAD, REPORT_HEAD_RAN, REPORT_JSON, REPORT_OTHER_FORM, REPORT_WRAPPED,
    REPORT_WRAPPER_ONLY,
};
use crate::tool_parse::defang;
use crate::tool_parse::from_call::tool_call;
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

/// At most this many malformed calls are reported per answer, then a count.
pub const MAX_REPORTS: usize = 3;
// The words of a report, the form included, are resource files
// (`model_format/res/texts/`, #760).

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
    // as it runs, whatever order the call was written in
    let line = ["command", "args"]
        .into_iter()
        .filter_map(|name| args.iter().find(|(k, _)| k == name))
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
    match d.write(Say::Calls(std::slice::from_ref(call))) {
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
    let (mut lines, shown) = match careful(d.grammar, call) {
        None => (Vec::new(), written(d, call)),
        Some((line, c)) => (vec![line], written(d, &c)),
    };
    if let Some(w) = shown {
        lines.extend([WRITE_IT.to_string(), w]);
    }
    lines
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
/// command (#255), the block is the calls written again with it left out, as the form is.
fn shown_block(d: &Dialect, block: &str, calls: &[Call]) -> String {
    let safe: Vec<Call> = calls
        .iter()
        .filter_map(|c| careful(d.grammar, c))
        .map(|(_, c)| c)
        .collect();
    if safe.is_empty() {
        return block.to_string();
    }
    safe.iter()
        .filter_map(|c| written(d, c))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `call` with its destructive command left out, and the line that says so; `None` when it
/// holds none.
fn careful(g: &Grammar, call: &Call) -> Option<(String, Call)> {
    let (line, shown) = left_out(&payload_of(g, call))?;
    let mut c = call.clone();
    if let Value::Object(a) = &mut c.arguments {
        let target = if c.name == g.tool("send") {
            a.get_mut(g.key("payload")).and_then(Value::as_object_mut)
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
    Some((line, c))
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
        &shown_block(d, &text[start..end], calls),
        rewritten(d, calls).as_deref(),
    )
}

/// The reports of what `parts` of `text` hold that does not run, in document order, each
/// with where it starts. `text` is the answer without its thinking, `parts` its own.
pub(crate) fn faults(d: &Dialect, text: &str, parts: &[Part]) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    for p in parts {
        let at = (p.start, p.end);
        // a call inside a wrapper is shown from the wrapper's opener on
        let around = p.within.map(|w| (w.0, p.end));
        let one = match (&p.what, around) {
            (What::Text | What::Thought, _) => continue,
            (What::Calls(calls), Some(at)) => {
                reported(d, Fault::Wrapped, REPORT_WRAPPED, text, at, calls)
            }
            (What::Calls(calls), None) => {
                for c in calls {
                    let Err(reason) = tool_call(d.grammar, c) else {
                        continue;
                    };
                    let block = (calls.len() == 1).then_some(at);
                    out.push((p.start, refused(d, c, &reason, text, block)));
                }
                continue;
            }
            // a wrapped call with a fault inside: refused too, and the fault named
            (What::Fault(why, _) | What::Open(why, _), Some(at)) => {
                let why = fill(
                    include_str!("model_format/res/texts/hint_also_inner.txt"),
                    &[
                        ("wrapped", REPORT_WRAPPED),
                        ("fault", &hint::fill_reason(d, why)),
                    ],
                );
                reported(d, Fault::Wrapped, &why, text, at, &[])
            }
            (What::Fault(why, calls), None) => {
                reported(d, Fault::of_reason(why), why, text, at, calls)
            }
            (What::Open(why, _), None) => reported(d, Fault::of_reason(why), why, text, at, &[]),
            (What::Foreign(Foreign::Closer, _), _) => {
                // as written, on one line: what is shown is no tag to the readers of it
                let tags: Vec<&str> = text[p.start..p.end].split_whitespace().collect();
                let tags = defang(d.grammar, &tags.join(" "));
                let why = fill(FAULT_STRAY_CLOSER, &[("tag", &tags)]);
                reported(d, Fault::of_reason(&why), &why, text, at, &[])
            }
            (What::Foreign(how, calls), _) => {
                let (fault, why) = match how {
                    Foreign::Ours | Foreign::Form => (Fault::OtherForm, REPORT_OTHER_FORM),
                    Foreign::Shape => (Fault::OtherForm, REPORT_JSON),
                    Foreign::Bare => (Fault::BareArguments, ""),
                    // told above; and below, when it is all the answer holds
                    Foreign::Closer | Foreign::Wrapper => continue,
                };
                reported(d, fault, why, text, at, calls)
            }
        };
        out.push((p.start, one));
    }
    // A WRAPPER OF NO CALL: named, with the shape to write and the done line, so a finished
    // answer still ends. Never beside another report, and beside a call only where the answer
    // is stored as written: the marker in it would refuse every later pass (#971)
    let none = out.is_empty()
        && (d.rows_are_its_text || !parts.iter().any(|p| matches!(p.what, What::Calls(_))));
    let wrapper = parts
        .iter()
        .find(|p| matches!(p.what, What::Foreign(Foreign::Wrapper, _)));
    if let (true, Some(p)) = (none, wrapper) {
        let tag: String = text[p.start..]
            .find('>')
            .map_or(&text[p.start..], |e| &text[p.start..=p.start + e])
            .to_string();
        let why = fill(
            REPORT_WRAPPER_ONLY,
            &[("tag", defang(d.grammar, &tag).as_str())],
        );
        out.push((
            p.start,
            reported(
                d,
                Fault::WrapperOnly,
                &why,
                text,
                (p.start, text.len()),
                &[],
            ),
        ));
    }
    out
}

/// The report of a call that reads and that no tool of the chat accepts: the refusal's
/// words (`reason`), and the call as the model wrote it (`block`) or, when it is one of
/// several in a block, written in the chat's form.
fn refused(
    d: &Dialect,
    call: &Call,
    reason: &str,
    text: &str,
    block: Option<(usize, usize)>,
) -> String {
    let fault = Fault::of_refusal(d.grammar, call);
    let shape = hint::shape_of(d, call);
    match block {
        Some((start, end)) => hint::report(
            d,
            fault,
            reason,
            Some(place(text, start)),
            &shown_block(d, &text[start..end], std::slice::from_ref(call)),
            shape.as_deref(),
        ),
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

/// At most [`MAX_REPORTS`] of `found`, then how many more there are.
pub(crate) fn told(found: Vec<(usize, String)>) -> Vec<String> {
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
    reports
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

/// One report per call `answer` wrote wrongly, as [`crate::model_format::read`] tells them;
/// `ran` is how many of its calls were dispatched.
#[cfg(test)]
pub fn check(answer: &str, ran: usize, d: &Dialect) -> Vec<String> {
    let reports = told(faults(d, answer, &d.read(answer)));
    if ran > 0 {
        ran_reports(reports, ran)
    } else {
        reports
    }
}

#[cfg(test)]
#[path = "tests_call_check.rs"]
mod tests;
