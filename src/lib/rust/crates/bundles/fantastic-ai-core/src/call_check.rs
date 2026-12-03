//! The CALL CHECKER — what a model wrote as a call that is not one.
//!
//! A call is `<call>{json}</call>` in OUR form (or the model's own dialect's form, read by
//! [`crate::dialect`]); the call names ([`TOOLS`]) are known. The checker looks in the
//! answer for what carries that vocabulary and is NOT a call of the model's dialect:
//!
//! - a call written INSIDE a wrapper tag (`<tool_call><call>{…}</call></tool_call>`): the
//!   router refuses it (#188), and the report shows it bare;
//! - an answer holding a wrapper tag and NO call (`<tool_call> <function_calls>`);
//! - a call in the tag form (`<call name="send">…</call>`);
//! - a JSON object `{"name": "send", …}` outside any `<call>`.
//!
//! Each is reported like a compiler error: the line, a caret under the first token that
//! departs from the form, and the call to write instead, written in the model's own
//! dialect from what it wrote.
//!
//! A call that would run a destructive command (`risky`, #255) is shown with its
//! command left out and a `careful:` line naming the pattern.
//!
//! Nothing here runs a call. Positions are BYTE offsets into the answer; lines and
//! columns are counted in characters, as python counts them.

use crate::dialect::{self, Body, Call, Dialect};
use crate::model_format::fill;
use crate::model_format::texts::{
    FORM, REPORT_FINISHED, REPORT_HEAD, REPORT_JSON, REPORT_OTHER_FORM, REPORT_TAGS, REPORT_WRAPPED, REPORT_WRAPPER_ONLY,
};
use crate::tool_parse::markup::{blank_found, open_tags, scan, OpenTag};
use crate::tool_parse::{defang, TOOLS};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// At most this many malformed calls are reported per answer, then a count.
pub const MAX_REPORTS: usize = 3;
/// Chars of a quoted line.
const SHOWN: usize = 160;
// The words of a report, the form included, are resource files
// (`model_format/res/texts/`, #760).

fn json_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(&format!(
            r#"\{{\s*"(?:name|tool|tool_name|function)"\s*:\s*"({})""#,
            TOOLS.join("|")
        ))
        .expect("json")
    })
}

/// The old tag form's opener: `<call name="send">`.
fn tag_form_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"<call\s+name\s*=\s*["']?([A-Za-z_]\w*)["']?\s*>"#).expect("tag form"))
}

/// The placeholder for a destructive command's `command` and `args` (#255).
/// Copied as it is, exec refuses it, so no harm comes of it.
const LEFT_OUT: &str = "LEFT OUT — write the command yourself";

fn strip_tags_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<[^<>]*>").expect("strip"))
}

/// Destructive git commands, by the label shown to the model (#255).
fn git_risky_re() -> &'static [(&'static str, Regex)] {
    static R: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    R.get_or_init(|| {
        [
            ("git stash", r"\bgit\b[^;&|\n]*?\sstash\b"),
            (
                "git reset --hard",
                r"\bgit\b[^;&|\n]*?\sreset\b[^;&|\n]*\s--hard\b",
            ),
            (
                "git clean -f",
                r"\bgit\b[^;&|\n]*?\sclean\b[^;&|\n]*\s(?:-[A-Za-z]*f[A-Za-z]*|--force)\b",
            ),
            (
                "git push --force",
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
        Value::Array(xs) => xs.iter().map(crate::helpers::shown).collect::<Vec<_>>().join(" "),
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
        format!(
            "careful: this command runs `{what}`, which changes state outside this task (a stash, reset, clean or force-push acts on the whole repository, and every worktree shares it; rm -rf deletes for good). It is left out of the form below: if you still mean it, write the command yourself, and prefer one that touches only your own files."
        ),
        shown,
    ))
}


/// One call, written for the model: its own dialect's text; our form where its template
/// refuses the call (the report only advises).
fn written(d: &Dialect, call: &Call) -> String {
    (d.render)(std::slice::from_ref(call)).unwrap_or_else(|_| dialect::render_one(call))
}

/// The lines for one call's rewrite: the form to write, or, for a destructive exec
/// call, a `careful:` line with its command left out (#255).
fn rewrite(d: &Dialect, call: &Call) -> Vec<String> {
    let payload_of = |c: &Call| -> Args {
        let obj = match (&c.name[..], &c.arguments) {
            ("send", Value::Object(a)) => a.get("payload").and_then(Value::as_object).cloned(),
            (_, Value::Object(a)) => Some(a.clone()),
            _ => None,
        };
        obj.map(|o| o.into_iter().collect()).unwrap_or_default()
    };
    match left_out(&payload_of(call)) {
        None => vec!["write it as:".to_string(), written(d, call)],
        Some((careful, shown)) => {
            let mut c = call.clone();
            if let Value::Object(a) = &mut c.arguments {
                let target = if c.name == "send" {
                    a.get_mut("payload").and_then(Value::as_object_mut)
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
            vec![careful, "write it as:".to_string(), written(d, &c)]
        }
    }
}

fn newlines(s: &str, upto: usize) -> usize {
    s[..upto].matches('\n').count()
}

/// (line, col, the quoted line, its caret) — 1-based, the line windowed to [`SHOWN`]
/// chars around the span, defanged so the quote cannot arm the reader (`defang` swaps
/// one char for one, so the caret still lines up).
fn place(text: &str, start: usize, end: usize) -> (usize, usize, String, String) {
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[start..].find('\n').map_or(text.len(), |i| i + start);
    let line: Vec<char> = text[line_start..line_end].chars().collect();
    let col = text[line_start..start].chars().count();
    let lo = col.saturating_sub(40);
    let shown: String = line.iter().skip(lo).take(SHOWN).collect();
    let shown_len = shown.chars().count();
    let lead = if lo > 0 { "…" } else { "" };
    let width = text[start..end].chars().count().min(shown_len - (col - lo)).max(1);
    let caret = format!(
        "{}^{}",
        " ".repeat(lead.chars().count() + col - lo),
        "~".repeat(width - 1)
    );
    (
        newlines(text, start) + 1,
        col + 1,
        format!("{lead}{}", defang(&shown)),
        caret,
    )
}

/// A malformed-call report's first line: where its first token stands, 1-based.
fn head(line: usize, col: usize) -> String {
    fill(
        REPORT_HEAD,
        &[
            ("line", line.to_string().as_str()),
            ("col", col.to_string().as_str()),
        ],
    )
}

/// The report's three lines: where, the quoted line, the caret and why.
fn pointed(text: &str, start: usize, end: usize, why: &str) -> Vec<String> {
    let (line, col, quoted, caret) = place(text, start, end);
    vec![head(line, col), format!("  {quoted}"), format!("  {caret} {why}")]
}

/// The report for a call written INSIDE a wrapper tag (see [`scan`]). It is not
/// dispatched; the caret sits under the wrapper, and the call is shown bare — the form to
/// write.
fn wrapped_report(d: &Dialect, text: &str, call: &Call, wrapper: &OpenTag) -> String {
    let mut out = pointed(text, wrapper.start, wrapper.end, REPORT_WRAPPED);
    out.extend(rewrite(d, call));
    out.push(FORM.to_string());
    out.join("\n")
}

/// An answer holding no call, whose tags are left open — a wrapper that holds no call
/// (`<tool_call> <function_calls>`). Named after the outermost open tag, with the form to
/// write and the done line, so a finished answer still ends. `None` when there is any
/// call-shaped text, so a call that ran is never followed by a report about its own
/// wrapper.
fn wrapper_only(d: &Dialect, answer: &str) -> Option<(OpenTag, String)> {
    if !scan(answer).is_empty() {
        return None;
    }
    let outer = open_tags(answer).into_iter().next()?;
    let why = fill(REPORT_WRAPPER_ONLY, &[("tag", defang(&answer[outer.start..outer.end]).as_str())]);
    let mut out = pointed(answer, outer.start, outer.end, &why);
    out.extend(rewrite(d, &Call { name: "send".into(), arguments: skeleton() }));
    // The done path stays open: a finished answer that only wrote a wrapper still ends
    // the chain, as the no-call reminder says.
    out.push(fill(REPORT_FINISHED, &[("done", written(d, &Call { name: "done".into(), arguments: Value::Object(Map::new()) }).as_str())]));
    out.push(FORM.to_string());
    Some((outer, out.join("\n")))
}

/// The arguments of the call a report shows when the model's own cannot be read.
fn skeleton() -> Value {
    serde_json::json!({"routing": {"target_id": "agent id"}, "payload": {"type": "verb"}})
}

/// The calls written in the tag form (`<call name="x">…`) and the JSON objects that name
/// a tool, outside every call of the answer: `(start, end, report)`.
fn foreign(d: &Dialect, answer: &str, covered: &[(usize, usize)]) -> Vec<(usize, String)> {
    let found: Vec<dialect::Found> = dialect::scan(answer);
    let masked = blank_found(answer, &found);
    let inside = |at: usize| covered.iter().any(|(a, b)| at >= *a && at < *b);
    let mut out: Vec<(usize, usize, String)> = Vec::new();
    for c in tag_form_re().captures_iter(&masked) {
        let whole = c.get(0).expect("match");
        if inside(whole.start()) {
            continue;
        }
        let name = c.get(1).map_or("send", |g| g.as_str());
        let call = Call {
            name: name.to_string(),
            arguments: if name == "send" { skeleton() } else { Value::Object(Map::new()) },
        };
        let mut lines = pointed(answer, whole.start(), whole.end(), REPORT_TAGS);
        lines.extend(rewrite(d, &call));
        lines.push(FORM.to_string());
        out.push((whole.start(), whole.end(), lines.join("\n")));
    }
    let mut at = 0usize;
    while let Some(m) = json_re().find_at(&masked, at) {
        let mut de = serde_json::Deserializer::from_str(&masked[m.start()..]).into_iter::<Value>();
        let parsed = de.next().and_then(Result::ok);
        let end = m.start() + de.byte_offset().max(m.len());
        at = end.max(m.end());
        if inside(m.start()) {
            continue;
        }
        let Some(Value::Object(obj)) = parsed else { continue };
        let name = ["name", "tool", "tool_name", "function"].iter().find_map(|k| obj.get(*k).and_then(Value::as_str));
        let Some(name) = name else { continue };
        let args = ["arguments", "parameters"].iter().find_map(|k| obj.get(*k).cloned()).unwrap_or_else(|| Value::Object(Map::new()));
        let call = Call { name: name.to_string(), arguments: args };
        let mut lines = pointed(answer, m.start(), m.end(), REPORT_JSON);
        lines.extend(rewrite(d, &call));
        lines.push(FORM.to_string());
        out.push((m.start(), end, lines.join("\n")));
    }
    out.into_iter().map(|(a, _, r)| (a, r)).collect()
}

/// The calls of OUR form a native-dialect model wrote in its prose: each is reported (not run),
/// rewritten in the model's dialect. Returns the prose without them, and the reports.
pub(crate) fn other_form(d: &Dialect, prose: &str) -> (String, Vec<String>) {
    let (mut kept, mut reports, mut at) = (String::new(), Vec::new(), 0usize);
    for f in dialect::scan(prose) {
        let Body::Call(call) = &f.body else { continue };
        kept.push_str(&prose[at..f.start]);
        at = f.end;
        let mut lines = pointed(prose, f.start, f.end, REPORT_OTHER_FORM);
        lines.extend(rewrite(d, call));
        lines.push(FORM.to_string());
        reports.push(lines.join("\n"));
    }
    kept.push_str(&prose[at..]);
    (kept, reports)
}

/// Every malformed call of the answer with where it starts, in document order,
/// unbounded. [`check`] reports the first [`MAX_REPORTS`].
fn found_all(d: &Dialect, answer: &str) -> Vec<(usize, String)> {
    let scanned = scan(answer);
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut covered: Vec<(usize, usize)> = scanned.iter().map(|s| (s.found.start, s.found.end)).collect();
    for s in &scanned {
        match (&s.wrapper, &s.found.body) {
            (Some(w), Body::Call(call)) => {
                covered.push((w.start, s.found.start));
                found.push((s.found.start, wrapped_report(d, answer, call, w)));
            }
            // a wrapped call with a fault inside: refused too, and the fault named
            (Some(w), Body::Bad(fault)) => {
                covered.push((w.start, s.found.end));
                let mut out = pointed(answer, w.start, w.end, REPORT_WRAPPED);
                out.push(format!("also: the call inside does not parse — {fault}"));
                out.push(FORM.to_string());
                found.push((s.found.start, out.join("\n")));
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
    found.sort_by_key(|(at, _)| *at);
    found
}

/// One report per call the answer wrote wrongly, in document order (at most
/// [`MAX_REPORTS`], then a count); empty when there is none. A wrongly written call is
/// a call inside a wrapper tag (refused by the router, see [`scan`]), a call in the tag
/// form, or a JSON call object outside a `<call>`. An answer with nothing but an open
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
            last.push_str(&format!(
                "\n({} more malformed calls not shown.)",
                total - MAX_REPORTS
            ));
        }
    }
    if ran > 0 {
        let tail = if ran == 1 {
            "The other call of this answer ran — its reply is in this batch; do not write it \
             again."
                .to_string()
        } else {
            format!(
                "The other {ran} calls of this answer ran — their replies are in this batch; do \
                 not write them again."
            )
        };
        for r in &mut reports {
            r.push('\n');
            r.push_str(&tail);
        }
    }
    reports
}

#[cfg(test)]
#[path = "tests_call_check.rs"]
mod tests;
