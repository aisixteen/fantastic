//! The CALL CHECKER — what a model wrote as a call that is not one. Python
//! `ai_core/call_check.py`, report for report.
//!
//! A model may invent any call syntax — a `<tool_call>` wrapper, `<function=call
//! name="send">`, `<send>` as a tag, a JSON object, `<parameter=x>` arguments — and
//! none of it opens a `<call` envelope, so the scanner finds nothing and the pass
//! reads as call-less (a `<tool_call><function=call name="send">…</call>` reply
//! answered only with the call-less reminder repeats the same shape until the
//! chain gives up).
//!
//! A call that would run a destructive command (`risky`, #255) is shown with its
//! command left out and a `careful:` line naming the pattern. This is Rust first;
//! Python `ai_core/call_check.py` follows in #170. Until then this one report
//! differs from Python's.
//!
//! The foreign syntaxes cannot be listed, so this checks the other way round: OUR
//! grammar and OUR vocabulary are closed — `<call name="N">`, one child tag per
//! argument, `</call>`; the call names ([`TOOLS`]) and the routing tags are known —
//! and whatever markup carries that vocabulary OUTSIDE every `<call` envelope is a
//! call written wrong. Each is reported like a compiler error: the line, a caret
//! under the first token that departs from the grammar, and the form to write
//! instead, built from the name and arguments the model used.
//!
//! Nothing here runs a call: one grammar, one parser. Positions are BYTE offsets
//! into the answer (the mask keeps every byte where it was); lines and columns are
//! counted in characters, as python counts them.

use crate::model_format::default::{
    FORM, REPORT_ALSO, REPORT_ARG, REPORT_BARE, REPORT_CLOSE, REPORT_CLOSER, REPORT_DELETE,
    REPORT_HEAD, REPORT_JSON, REPORT_OTHER, REPORT_PARAM, REPORT_WRAPPER,
};
use crate::model_format::fill;
use crate::tool_parse::grammar::{
    elements, envelopes, envelopes_in, open_tags, parse_call, tags_outside, Envelope, Malformed,
    OpenTag, PAYLOAD_TAG, ROUTING, ROUTING_TAG,
};
use crate::tool_parse::{defang, CLOSE, TOOLS};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// At most this many malformed calls are reported per answer, then a count.
pub const MAX_REPORTS: usize = 3;
/// Chars of a quoted line.
const SHOWN: usize = 160;
// The words of a report, the form included, are the `default` type's resource files
// (`model_format/res/default/`, #760).

/// The argument tags a call carries that are ours by name: the routing fields and
/// the two every payload has.
fn is_arg_tag(name: &str) -> bool {
    ROUTING.contains(&name) || name == "type" || name == "bytes"
}

fn tag_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<(/?)([^\s<>/=]*)([^<>\n]{0,300}?)(/?)>").expect("tag"))
}

/// A call opener whose leading `<` was dropped — `call name="done">`, right
/// after `</think>`. Not a tag to [`tag_re`], so without this only its `</call>`
/// would be seen and the report would say to delete that.
/// Only at the start of the text or after whitespace — where the dropped `<` was
/// (`</think>\n\n<call`); python's `(?<!\S)` lookbehind is checked in [`bare`].
fn bare_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"call\s+name\s*=\s*["']?([A-Za-z_]\w*)["']?\s*>"#).expect("bare"))
}

fn named_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"\bname\s*=\s*["']?([A-Za-z_]\w*)"#).expect("named"))
}

fn eq_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"^=\s*["']?([A-Za-z_]\w*)"#).expect("eq"))
}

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

fn close_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"</[^<>\n]{0,40}>").expect("close"))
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

/// A call's arguments split for the form to write: a send's `<routing>` names and
/// its `<payload>` (every argument of any other tool). What the model wrote inside
/// `<routing>` or `<payload>` stays where it was written (a payload `<title>` or
/// `<id>` is the target's), and an exec command inside `<payload>` is seen by
/// [`risky`]; a name written directly in the call goes where its name says. A
/// `<routing>`/`<payload>` value that does not read as tags stays as it is.
/// A call's named arguments, in the order written.
pub(crate) type Args = Vec<(String, Value)>;

fn split(name: &str, args: &[(String, Value)]) -> (Args, Args) {
    if name != "send" {
        return (Vec::new(), args.to_vec());
    }
    let (mut routing, mut payload) = (Vec::new(), Vec::new());
    for (k, v) in args {
        let kids = match v {
            Value::String(s) if k == ROUTING_TAG || k == PAYLOAD_TAG => elements(s).ok(),
            _ => None,
        };
        match kids {
            Some(kids) if !kids.is_empty() => {
                let side = if k == ROUTING_TAG { &mut routing } else { &mut payload };
                side.extend(
                    kids.into_iter()
                        .map(|(k2, raw)| (k2, Value::String(raw.trim().to_string()))),
                );
            }
            _ if ROUTING.contains(&k.as_str()) => routing.push((k.clone(), v.clone())),
            _ => payload.push((k.clone(), v.clone())),
        }
    }
    (routing, payload)
}

/// The lines for one call's rewrite: the form to write, or, for a destructive exec
/// call, a `careful:` line with its command left out (#255).
fn rewrite(name: &str, args: &[(String, Value)]) -> Vec<String> {
    let (routing, payload) = split(name, args);
    match left_out(&payload) {
        None => vec![
            "write it as:".to_string(),
            expected(name, &routing, &payload),
        ],
        Some((careful, shown)) => vec![
            careful,
            "write it as:".to_string(),
            expected(name, &routing, &shown),
        ],
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Opener,
    Close,
    Arg,
    Param,
    Other,
    Json,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: Kind,
    text: String,
    start: usize,
    end: usize,
    name: Option<String>,
    arg: Option<String>,
    closing: bool,
    /// A call opener written without its leading `<`.
    bare: bool,
}

#[derive(Debug, Default)]
struct Call {
    toks: Vec<Tok>,
    wrappers: Vec<Tok>,
}

/// The answer with every `<call` envelope blanked — those are the scanner's
/// (dispatched, or reported as unparsable). Every byte keeps its offset (a char is
/// replaced by as many spaces as it has bytes); newlines are kept so lines count.
fn mask(text: &str) -> String {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (pos, _after, end) in envelopes(text) {
        spans.push((pos, end.map_or(text.len(), |e| e + CLOSE.len())));
    }
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        if c != '\n' && spans.iter().any(|(a, b)| i >= *a && i < *b) {
            out.extend(std::iter::repeat_n(' ', c.len_utf8()));
        } else {
            out.push(c);
        }
    }
    out
}

fn classify(m: &regex::Captures<'_>) -> Tok {
    let whole = m.get(0).expect("match");
    let slash = !m.get(1).map_or("", |g| g.as_str()).is_empty();
    let head = m.get(2).map_or("", |g| g.as_str());
    let rest = m.get(3).map_or("", |g| g.as_str());
    let mut t = Tok {
        kind: Kind::Other,
        text: whole.as_str().to_string(),
        start: whole.start(),
        end: whole.end(),
        name: None,
        arg: None,
        closing: slash,
        bare: false,
    };
    let named = named_re()
        .captures(rest)
        .and_then(|c| c.get(1))
        .map(|g| g.as_str().to_string());
    let eq = eq_re()
        .captures(rest)
        .and_then(|c| c.get(1))
        .map(|g| g.as_str().to_string());
    let tool = |n: &Option<String>| n.as_deref().is_some_and(|n| TOOLS.contains(&n));
    if head == "call" {
        t.kind = if slash { Kind::Close } else { Kind::Opener };
        t.name = named;
    } else if TOOLS.contains(&head) {
        t.kind = if slash { Kind::Close } else { Kind::Opener };
        t.name = Some(head.to_string());
    } else if !slash && tool(&named) {
        t.kind = Kind::Opener;
        t.name = named;
    } else if !slash && tool(&eq) {
        t.kind = Kind::Opener;
        t.name = eq;
    } else if !slash && eq.as_deref().is_some_and(is_arg_tag) {
        t.kind = Kind::Param;
        t.arg = eq;
    } else if is_arg_tag(head) {
        t.kind = Kind::Arg;
        t.arg = Some(head.to_string());
    }
    t
}

/// The bare openers ([`bare_re`]) at the start of the text or after whitespace.
fn bare(masked: &str) -> Vec<regex::Captures<'_>> {
    bare_re()
        .captures_iter(masked)
        .filter(|c| {
            let start = c.get(0).expect("match").start();
            masked[..start]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
        })
        .collect()
}

/// The answer with every call opener that lost its leading `<` given it back —
/// `call name="X">…</call>` → `<call name="X">…</call>` — when a `</call>` closes
/// it. The `<` is not the model's — vLLM's
/// streaming reasoning parser can drop the content that shares a delta with
/// `</think>` — so the call is restored and
/// runs, and the stored answer shows it whole. python `repair`.
#[must_use]
pub fn repair(answer: &str) -> String {
    let masked = mask(answer);
    let at: Vec<usize> = bare(&masked)
        .iter()
        .map(|c| c.get(0).expect("match"))
        .filter(|m| masked[m.end()..].contains(CLOSE))
        .map(|m| m.start())
        .collect();
    let mut out = answer.to_string();
    for i in at.into_iter().rev() {
        out.insert(i, '<');
    }
    out
}

fn tokens(masked: &str) -> Vec<Tok> {
    let mut toks: Vec<Tok> = tag_re()
        .captures_iter(masked)
        .map(|c| classify(&c))
        .collect();
    for c in json_re().captures_iter(masked) {
        let whole = c.get(0).expect("match");
        toks.push(Tok {
            kind: Kind::Json,
            text: whole.as_str().to_string(),
            start: whole.start(),
            end: whole.end(),
            name: c.get(1).map(|g| g.as_str().to_string()),
            arg: None,
            closing: false,
            bare: false,
        });
    }
    for c in bare(masked) {
        let whole = c.get(0).expect("match");
        toks.push(Tok {
            kind: Kind::Opener,
            text: whole.as_str().to_string(),
            start: whole.start(),
            end: whole.end(),
            name: c.get(1).map(|g| g.as_str().to_string()),
            arg: None,
            closing: false,
            bare: true,
        });
    }
    toks.sort_by_key(|t| t.start);
    toks
}

fn newlines(s: &str, upto: usize) -> usize {
    s[..upto].matches('\n').count()
}

/// The call-like runs: each starts at a call-like token and ends at a closing
/// `</call>` / `</<call name>>` (a JSON object is one run). Foreign tags right before
/// a run's first token — on its line or the one above — are its wrappers.
fn calls(masked: &str, toks: Vec<Tok>) -> Vec<Call> {
    let mut out: Vec<Call> = Vec::new();
    let mut cur: Option<Call> = None;
    let mut pending: Vec<Tok> = Vec::new();
    for t in toks {
        if t.kind == Kind::Other {
            match cur.as_mut() {
                Some(c) => c.toks.push(t),
                None => pending.push(t),
            }
            continue;
        }
        if cur.is_none() {
            let first_line = newlines(masked, t.start);
            let wrappers = std::mem::take(&mut pending)
                .into_iter()
                .filter(|w| !w.closing && first_line - newlines(masked, w.start) <= 1)
                .collect();
            cur = Some(Call {
                toks: Vec::new(),
                wrappers,
            });
        }
        let ends = matches!(t.kind, Kind::Json | Kind::Close);
        if let Some(c) = cur.as_mut() {
            c.toks.push(t);
        }
        if ends {
            out.extend(cur.take());
        }
    }
    out.extend(cur);
    out.into_iter()
        .filter(|c| c.toks.iter().any(|t| t.kind != Kind::Other))
        .collect()
}

/// Python `s.strip()` then `[:n] + "…"` past `n` chars.
fn clip(v: &str, n: usize) -> String {
    if v.chars().count() <= n {
        v.to_string()
    } else {
        v.chars().take(n).collect::<String>() + "…"
    }
}

/// The text between an argument's open tag and its close, on the masked answer.
fn value(masked: &str, tok: &Tok, closer: &str) -> Option<String> {
    let end = masked[tok.end..].find(closer)? + tok.end;
    Some(clip(masked[tok.end..end].trim(), 200))
}

/// The arguments of a JSON call object, flattened one level (a `payload` /
/// `arguments` / `parameters` object's keys become tags of the call).
fn json_args(masked: &str, tok: &Tok) -> Vec<(String, Value)> {
    let mut de = serde_json::Deserializer::from_str(&masked[tok.start..]).into_iter::<Value>();
    let Some(Ok(Value::Object(obj))) = de.next() else {
        return Vec::new();
    };
    let mut args: Map<String, Value> = Map::new();
    for (k, v) in obj {
        if ["name", "tool", "tool_name", "function"].contains(&k.as_str()) {
            continue;
        }
        if let Value::Object(inner) = v {
            for (k2, v2) in inner {
                if let Value::Object(deep) = v2 {
                    args.extend(deep);
                } else {
                    args.insert(k2, v2);
                }
            }
        } else {
            args.insert(k, v);
        }
    }
    args.into_iter().collect()
}

fn expected(name: &str, routing: &[(String, Value)], payload: &[(String, Value)]) -> String {
    if routing.is_empty() && payload.is_empty() {
        return format!("<call name=\"{name}\"></call>");
    }
    let tag = |(k, v): &(String, Value)| {
        let inner: String = match v {
            Value::Array(xs) => xs
                .iter()
                .map(|x| format!("<item>{}</item>", crate::helpers::shown(x)))
                .collect(),
            other => crate::helpers::shown(other),
        };
        format!("<{k}>{inner}</{k}>")
    };
    let mut lines = vec![format!("<call name=\"{name}\">")];
    if name == "send" {
        let r: String = routing.iter().map(tag).collect();
        let p: String = payload.iter().map(tag).collect();
        lines.push(format!("<routing>{r}</routing>"));
        lines.push(format!("<payload>{p}</payload>"));
    } else {
        lines.extend(payload.iter().map(tag));
    }
    lines.push("</call>".to_string());
    lines.join("\n")
}

/// (line, col, the quoted line, its caret) — 1-based, the line windowed to
/// [`SHOWN`] chars around the token, defanged so the quote cannot arm the scanner
/// (`defang` swaps one char for one, so the caret still lines up).
fn place(text: &str, tok: &Tok) -> (usize, usize, String, String) {
    let line_start = text[..tok.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[tok.start..]
        .find('\n')
        .map_or(text.len(), |i| i + tok.start);
    let line: Vec<char> = text[line_start..line_end].chars().collect();
    let col = text[line_start..tok.start].chars().count();
    let lo = col.saturating_sub(40);
    let shown: String = line.iter().skip(lo).take(SHOWN).collect();
    let shown_len = shown.chars().count();
    let lead = if lo > 0 { "…" } else { "" };
    let width = tok.text.chars().count().min(shown_len - (col - lo)).max(1);
    let caret = format!(
        "{}^{}",
        " ".repeat(lead.chars().count() + col - lo),
        "~".repeat(width - 1)
    );
    (
        newlines(text, tok.start) + 1,
        col + 1,
        format!("{lead}{}", defang(&shown)),
        caret,
    )
}

/// The name of a bare opening tag (`<query>`, no attributes) that is none of
/// ours — inside a call run, an argument of the verb. Python `_plain`.
fn plain(t: &Tok) -> Option<String> {
    if t.kind != Kind::Other {
        return None;
    }
    let inner = t.text.strip_prefix('<')?.strip_suffix('>')?;
    let mut chars = inner.chars();
    let first = chars.next()?;
    let ok = (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    (ok && inner != "item").then(|| inner.to_string())
}

fn report(text: &str, masked: &str, call: &Call) -> String {
    let first = call
        .toks
        .iter()
        .find(|t| t.kind != Kind::Other)
        .expect("a call-like token");
    let name = call
        .toks
        .iter()
        .find_map(|t| t.name.clone())
        .unwrap_or_else(|| "send".to_string());
    let mut args: Vec<(String, Value)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let why = match first.kind {
        _ if first.bare => REPORT_BARE,
        Kind::Json => {
            args = json_args(masked, first);
            REPORT_JSON
        }
        Kind::Arg | Kind::Param => REPORT_ARG,
        Kind::Close => REPORT_CLOSE,
        _ => REPORT_OTHER,
    };
    // EVERY ARGUMENT THE MODEL WROTE carries into the form to write — the verb's
    // own (`<query>`, `<ids>`) as much as ours by name: a grep scoped by `<ids>`
    // that lost its `<` and is reported with only target/title/type gets
    // rewritten unscoped. A tag
    // nested in an argument (an `<item>` of `<ids>`) is part of that value.
    let mut after = 0usize;
    for t in &call.toks {
        if t.start < after {
            continue;
        }
        let arg = t.arg.clone().unwrap_or_default();
        let plain_name = plain(t);
        match t.kind {
            Kind::Arg if !t.closing => {
                let closer = format!("</{arg}>");
                if let Some(v) = value(masked, t, &closer) {
                    after = masked[t.end..]
                        .find(&closer)
                        .map_or(0, |i| t.end + i + closer.len());
                    args.push((arg, Value::String(v)));
                }
            }
            Kind::Other if plain_name.is_some() => {
                let name = plain_name.unwrap_or_default();
                let closer = format!("</{name}>");
                if let Some(v) = value(masked, t, &closer) {
                    after = masked[t.end..]
                        .find(&closer)
                        .map_or(0, |i| t.end + i + closer.len());
                    args.push((name, Value::String(v)));
                }
            }
            Kind::Param => {
                if let Some(close) = close_re().find_at(masked, t.end) {
                    // python cuts a parameter at 200 chars with no ellipsis
                    let v: String = masked[t.end..close.start()]
                        .trim()
                        .chars()
                        .take(200)
                        .collect();
                    args.push((arg.clone(), Value::String(v)));
                    notes.push(fill(
                        REPORT_PARAM,
                        &[("tag", defang(&t.text).as_str()), ("arg", arg.as_str())],
                    ));
                }
            }
            Kind::Close if t.text != CLOSE => {
                notes.push(fill(REPORT_CLOSER, &[("tag", defang(&t.text).as_str())]));
            }
            _ => {}
        }
    }
    let wrapped: Vec<String> = call
        .wrappers
        .iter()
        .map(|w| {
            fill(
                REPORT_WRAPPER,
                &[
                    ("line", (newlines(text, w.start) + 1).to_string().as_str()),
                    ("tag", defang(&w.text).as_str()),
                ],
            )
        })
        .collect();
    notes.splice(0..0, wrapped);
    let (line, col, quoted, caret) = place(text, first);
    let mut out = vec![
        head(line, col),
        format!("  {quoted}"),
        format!("  {caret} {why}"),
    ];
    let callish = call.toks.iter().filter(|t| t.kind != Kind::Other).count();
    if first.kind == Kind::Close && callish == 1 {
        if let Some(last) = out.last_mut() {
            last.push_str(REPORT_DELETE);
        }
    } else {
        out.extend(rewrite(&name, &args));
    }
    if !notes.is_empty() {
        out.push(fill(REPORT_ALSO, &[("notes", notes.join("; ").as_str())]));
    }
    out.push(FORM.to_string());
    out.join("\n")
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

/// A span of the answer as a token, for [`place`] — a wrapper tag is one.
fn span_tok(text: &str, start: usize, end: usize) -> Tok {
    Tok {
        kind: Kind::Other,
        text: text[start..end].to_string(),
        start,
        end,
        name: None,
        arg: None,
        closing: false,
        bare: false,
    }
}

/// The report for a call written INSIDE a wrapper tag (see [`envelopes_in`]). It is
/// not dispatched; the caret sits under the wrapper, and the call is shown bare —
/// the form to write. `None` for a block that is not a call at all (a `<call` with
/// no `name=` head, which the scanner steps over too).
fn wrapped_report(text: &str, env: &Envelope, end: usize, wrapper: &OpenTag) -> Option<String> {
    let block = &text[env.body..end];
    let body = &block[block.find('>').map_or(0, |i| i + 1)..];
    let (line, col, quoted, caret) = place(text, &span_tok(text, wrapper.start, wrapper.end));
    let mut out = vec![
        head(line, col),
        format!("  {quoted}"),
        format!(
            "  {caret} drop the wrapper: write the call at the top level, as <call name=\"…\">…</call>"
        ),
    ];
    match (parse_call(block), elements(body)) {
        (Ok(None), _) => return None,
        (Ok(Some(call)), Ok(kids)) => {
            // The arguments as the model wrote them — the raw text of each tag, so a
            // nested `<item>` list or a `bytes` document is copied, not re-read.
            let args: Vec<(String, Value)> = kids
                .into_iter()
                .map(|(k, raw)| (k, Value::String(raw.trim().to_string())))
                .collect();
            out.extend(rewrite(&call.name, &args));
        }
        (Err(Malformed(fault)), _) | (_, Err(Malformed(fault))) => {
            out.push(format!("also: the call inside does not parse — {fault}."));
        }
    }
    out.push(FORM.to_string());
    Some(out.join("\n"))
}

/// An answer with NO call envelope in it, whose tags are left open — a wrapper that
/// holds no call (`<tool_call> <function_calls>`). Named after the outermost open
/// tag, with the form to write and the done line, so a finished answer still ends.
/// `None` when there is any envelope, so a call that ran is never followed by a
/// report about its own wrapper.
fn wrapper_only(answer: &str) -> Option<(OpenTag, String)> {
    if !envelopes(answer).is_empty() {
        return None;
    }
    let outer = open_tags(answer).into_iter().next()?;
    let at = outer.clone();
    let (line, col, quoted, caret) = place(answer, &span_tok(answer, outer.start, outer.end));
    let routing = vec![(
        "target_id".to_string(),
        Value::String("agent id".to_string()),
    )];
    let payload = vec![("type".to_string(), Value::String("verb".to_string()))];
    Some((
        at,
        [
            head(line, col),
            format!("  {quoted}"),
            format!(
                "  {caret} `{}` holds no call — write one at the top level, as <call name=\"…\">…</call>",
                defang(&answer[outer.start..outer.end])
            ),
            "write it as:".to_string(),
            expected("send", &routing, &payload),
            // The done path stays open: a finished answer that only wrote a wrapper
            // still ends the chain, as the no-call reminder says.
            "If it is finished, end the chain explicitly: <call name=\"done\"></call>".to_string(),
            FORM.to_string(),
        ]
        .join("\n"),
    ))
}

/// One report per tag outside every `<call` envelope that no report above already
/// names (`covered`): the call grammar has no other markup, so `<invoke name="x">`,
/// `<b>` or an empty `<tool_call></tool_call>` is an error the model is told about.
/// Code spans and fences are code, not tags. A close whose open tag was reported or
/// covered is not reported again.
fn unsupported(answer: &str, covered: &[(usize, usize)]) -> Vec<(usize, String)> {
    let inside = |t: &OpenTag| covered.iter().any(|(a, b)| t.start >= *a && t.end <= *b);
    let mut named: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (tag, closing) in tags_outside(answer) {
        if inside(&tag) {
            if !closing {
                named.push(tag.name.clone());
            }
            continue;
        }
        if closing {
            if let Some(i) = named.iter().rposition(|n| *n == tag.name) {
                named.remove(i);
                continue;
            }
        } else {
            named.push(tag.name.clone());
        }
        let written = &answer[tag.start..tag.end];
        let (line, col, quoted, caret) = place(answer, &span_tok(answer, tag.start, tag.end));
        out.push((
            tag.start,
            [
                format!("[unsupported tag — not read] line {line}, col {col}:"),
                format!("  {quoted}"),
                format!(
                    "  {caret} `{}` is not part of the call grammar — delete it",
                    defang(written)
                ),
                FORM.to_string(),
            ]
            .join("\n"),
        ));
    }
    out
}

/// Every malformed call of the answer with where it starts, in document order,
/// unbounded. [`check`] reports the first [`MAX_REPORTS`]; [`foreign_cut`] needs only
/// the first position.
fn scan(answer: &str) -> Vec<(usize, String)> {
    let masked = mask(answer);
    // What a report below already names: byte ranges, and the tag names opened in
    // them (so their closes are not reported again).
    let mut covered: Vec<(usize, usize)> = Vec::new();
    let runs = calls(&masked, tokens(&masked));
    let mut found: Vec<(usize, String)> = runs
        .iter()
        .map(|c| {
            let at = c.toks.first().expect("a run has a token").start;
            let end = c.toks.last().map_or(at, |t| t.end);
            covered.push((at, end));
            covered.extend(c.wrappers.iter().map(|w| (w.start, w.end)));
            (at, report(answer, &masked, c))
        })
        .collect();
    for env in envelopes_in(answer) {
        if let (Some(wrapper), Some(end)) = (env.wrapper.as_ref(), env.end) {
            if let Some(r) = wrapped_report(answer, &env, end, wrapper) {
                covered.push((wrapper.start, env.start));
                found.push((env.start, r));
            }
        }
    }
    if found.is_empty() {
        if let Some((outer, r)) = wrapper_only(answer) {
            // The wrapper holds no call: what follows it is part of that report.
            covered.push((outer.start, answer.len()));
            found.push((outer.start, r));
        }
    }
    found.extend(unsupported(answer, &covered));
    found.sort_by_key(|(at, _)| *at);
    found
}

/// Where a STREAMING answer must be cut (#499): the byte offset just past the first
/// foreign call tag — whatever [`check`] would report, once its opening token is
/// complete — or `None` while the text so far holds none. Same rules as [`check`], run
/// on the text received so far (thinking already excluded by the caller). A complete
/// `<call` envelope (quoted calls inside an argument included, see `find_close`) is
/// masked, so a correct call is never cut. A tag after an unmatched backtick of its
/// paragraph waits: the span may still close and make it code. A run whose first
/// token is a call opener that lost its `<` (`call name="X">`) is never cut: when the
/// answer ends, `repair` restores it, or `check` reports it.
#[must_use]
pub fn foreign_cut(answer: &str) -> Option<usize> {
    let bare_starts: Vec<usize> = bare(&mask(answer))
        .iter()
        .map(|c| c.get(0).expect("match").start())
        .collect();
    let mut at = scan(answer)
        .into_iter()
        .map(|(at, _)| at)
        .find(|at| !bare_starts.contains(at))?;
    // A call written inside a wrapper is reported at its own opener; the foreign tag
    // is the wrapper before it.
    if let Some(w) = envelopes_in(answer)
        .into_iter()
        .find(|e| e.start == at)
        .and_then(|e| e.wrapper)
    {
        at = w.start;
    }
    let para = answer[..at].rfind("\n\n").map_or(0, |i| i + 2);
    if answer[para..at].matches('`').count() % 2 == 1 {
        return None;
    }
    let rest = &answer[at..];
    let len = if rest.starts_with('<') {
        rest.find('>').map(|i| i + 1)
    } else {
        json_re()
            .find(rest)
            .map(|m| m.end())
            .or_else(|| rest.find('>').map(|i| i + 1))
    }
    .unwrap_or_else(|| rest.chars().next().map_or(0, char::len_utf8));
    Some(at + len)
}

/// One report per call the answer wrote wrongly, in document order (at most
/// [`MAX_REPORTS`], then a count); empty when there is none. A wrongly written call is
/// either markup outside every `<call` envelope, or a complete `<call` envelope inside
/// a wrapper tag (refused by the scanner, see [`envelopes_in`]). An answer with
/// nothing but an open wrapper gets one report naming it. `ran` is how many of the
/// answer's calls were dispatched — said in each report, so the model knows its
/// well-formed calls are not to be written again.
#[must_use]
pub fn check(answer: &str, ran: usize) -> Vec<String> {
    let found = scan(answer);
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
