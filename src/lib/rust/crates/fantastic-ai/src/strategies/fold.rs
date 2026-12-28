//! `fold` — self-inflicted, mechanical compaction that leaves marks the model can walk.
//!
//! At the watermark, oldest first, one batch down to LOW:
//!   1. FOLD closed chains — one summarizing call per chain (title + body; the body
//!      alone when the chain's latest `line_summary` is its title, #709), one
//!      fold row each with `refs`; the members stay one descent away. The fold rows
//!      are written with the projection's view row in ONE store append
//!      ([`crate::memory::save_view`]), so a crash leaves both or neither (#766 RS5)
//!   2. still over → STRIP bodies in open chains (the `strip` strategy, unchanged)
//!   3. still over → CUT (strip's own second stage)
//!
//! THE ONE STRATEGY THAT WRITES. Every other strategy is a pure projection; this
//! one appends fold rows to the durable store, because a fold is a mark that must
//! persist — the next pass has to see the same collapse, or the prefix rewrites
//! every pass. Bookkeeping from above, same path as the conversation itself.
//! Nothing is ever edited.
//!
//! If the summarizer fails, the fold is still written — refs plus the members'
//! joined titles — and says so on its own line. Degraded, loud, never silent.
//! A summary that stays OVER ITS BUDGET (or is CUT OFF by it) after
//! the record's `summary_retries` re-summarises fails the pass LOUD ([`FoldSummaryError`]).
//!

use super::strip::strip;
use super::{Projection, ProjectionCtx};
use crate::constants::NOTICE_ENVELOPE_RESERVE;
use crate::context::estimate_one;
use crate::folds::{
    is_fold, level, make_fold, member_anchor, quoted_title, render, row_id, row_parent, row_role,
    unanchored, FoldAnchorError,
};
use crate::memory::MemoryStoreError;
use crate::model_format::pass::{Pass, Pending};
use crate::row::{values, AsRow};
use fantastic_bundle::{py_split_whitespace, py_splitlines, py_strip};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

// The tunables live in [`crate::constants`]; re-exported so every
// `crate::strategies::fold::…` path keeps working.
pub use crate::constants::{FOLD_RUN, INDEX_USER_CHARS, KEEP_TAIL, MAX_TITLE};

/// WHAT A FOLD'S SUMMARY IS ASKED WITH (#1401): the chat's own request, with one ask at
/// its end, and the chat's settings for it.
#[derive(Clone, Copy)]
pub(crate) struct Asking<'a> {
    /// The messages the chat's request opens with before its body: the system block, then
    /// a stored notice.
    pub(crate) head: &'a [Value],
    /// `Some`: the chat places cache marks ([`crate::caching::mark`]), with its primer row.
    pub(crate) marks: Option<Option<i64>>,
    /// The summary's budget in tokens: the record's `summary_tokens`.
    pub(crate) tokens: i64,
    /// Re-summarises after the first answer: the record's `summary_retries`.
    pub(crate) retries: usize,
}

impl Asking<'static> {
    /// TESTS: a record's defaults, over a request that opens with nothing.
    #[cfg(test)]
    pub(crate) fn defaults() -> Self {
        Self {
            head: &[],
            marks: None,
            tokens: crate::constants::SUMMARY_BUDGET,
            retries: crate::constants::SUMMARY_RETRIES as usize,
        }
    }
}

impl<'a> Asking<'a> {
    /// The asking of the chat whose record is `meta`, its request opening with `head`.
    pub(crate) fn of(meta: &serde_json::Map<String, Value>, head: &'a [Value]) -> Self {
        Self {
            head,
            marks: crate::caching::settings(meta)
                .ok()
                .filter(|(mode, _)| mode.marks())
                .map(|(_, primer)| primer),
            tokens: crate::context::summary_tokens(meta),
            retries: crate::context::summary_retries(meta),
        }
    }
}

/// The joined `· "title"` marks of a span — what a degraded fold carries instead
/// of a summary.
fn titles_of<R: AsRow>(rows: &[R], chain: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    for &i in chain {
        if let Some(t) = quoted_title(crate::folds::row_content(rows[i].stored())) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    if out.is_empty() {
        "(untitled)".to_string()
    } else {
        out.join("; ")
    }
}

fn cut_title(t: &str) -> String {
    t.chars().take(MAX_TITLE).collect()
}

/// The sections every fold summary writes, in order, and how it merges earlier folds.
macro_rules! fold_sections {
    () => {
        include_str!("../res/fold_sections.txt")
    };
}

/// Which part of the conversation the ask is about: `{from}` and `{to}` the first words of
/// the stretch's first and last message, `{after}` how many messages stand between the
/// stretch and the ask.
macro_rules! fold_piece {
    () => {
        include_str!("../res/fold_piece.txt")
    };
}

/// The fold ask, `{budget}` filled in.
pub const FOLD_PROMPT: &str = concat!(
    include_str!("../res/fold_head_titled.txt"),
    fold_sections!(),
    fold_piece!()
);

/// The fold ask for a stretch whose title is its latest `line_summary` (#709): the
/// summariser writes only the body.
pub const FOLD_BODY_PROMPT: &str = concat!(
    include_str!("../res/fold_head_body.txt"),
    fold_sections!(),
    fold_piece!()
);

/// The first words of a message an ask points at, at most this many chars of its first
/// line.
const OPENING: usize = 80;

/// `template` with each `{key}` of `vals` filled in ONE pass: a value that holds braces
/// is never read as a key.
fn filled(template: &str, vals: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let hit = vals
            .iter()
            .find(|(k, _)| rest[1..].starts_with(*k) && rest[1 + k.len()..].starts_with('}'));
        match hit {
            Some((k, v)) => {
                out.push_str(v);
                rest = &rest[k.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The first words of `message` as the pass sends it: its first non-empty line, cut at
/// [`OPENING`] chars.
fn opening(pass: &Pass, message: &Value) -> String {
    let text = pass.text(message);
    let line = py_splitlines(&text)
        .into_iter()
        .map(py_strip)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    line.chars().take(OPENING).collect()
}

/// The one re-summarise for an OVERSIZED summary.
pub const RESUMMARIZE: &str = include_str!("../res/fold_resummarize.txt");

/// The one re-summarise for a summary that leaves out ids or paths its members name
/// (`{missing}`, `{budget}`).
pub const RESUMMARIZE_STATE: &str = include_str!("../res/fold_state_missing.txt");

/// The one re-summarise for a CUT summary.
pub const RESUMMARIZE_CUT: &str = include_str!("../res/fold_resummarize_cut.txt");

/// [`RESUMMARIZE`] for a body without a title line.
pub const RESUMMARIZE_BODY: &str = include_str!("../res/fold_resummarize_body.txt");

/// [`RESUMMARIZE_CUT`] for a body without a title line.
pub const RESUMMARIZE_BODY_CUT: &str = include_str!("../res/fold_resummarize_body_cut.txt");

/// The runtime's own lines besides the reply and fold headers (the grammar's) — never
/// "what the user said".
fn runtime_prefixes() -> [&'static str; 6] {
    [
        crate::REFUSALS.text("fold.runtime_no_call"),
        "[context-notice",
        "[recall",
        crate::REFUSALS.text("fold.runtime_late_reply"),
        "[cleared ",
        crate::REFUSALS.text("fold.runtime_fork"),
    ]
}

/// Whether `c` opens with a line the runtime wrote: a reply or fold header, or one of [`runtime_prefixes`].
fn is_runtime_line(c: &str) -> bool {
    let g = crate::grammar::Grammar::shipped();
    c.starts_with(g.header("reply"))
        || c.starts_with(g.header("fold"))
        || runtime_prefixes().iter().any(|p| c.starts_with(p))
}

fn path_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"[\w./-]+\.(?:txt|md|py|json|ya?ml|js|ts|rs|swift|toml|csv|log|sh|html|css)\b",
        )
        .expect("path pattern")
    })
}

fn ident_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\b[0-9a-f]{8,}\b").expect("ident pattern"))
}

/// The files and identifiers the members of `chain` name.
fn named_in<R: AsRow>(rows: &[R], chain: &[usize]) -> (Vec<String>, Vec<String>) {
    let text = chain
        .iter()
        .map(|&i| {
            rows[i]
                .stored()
                .get("content")
                .map_or_else(String::new, crate::helpers::shown)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut words = String::new();
    decoded(&text, &mut words);
    let (files, idents) = named(&words);
    // AN AGENT'S OR A TASK'S ID IS A NAME, of no fixed shape: it is read where a row holds one
    // as an id, in a reply or a call, and where a call was sent
    let targets = chain
        .iter()
        .filter(|&&i| row_role(rows[i].stored()) == "assistant")
        .flat_map(|&i| {
            crate::tool_parse::calls_of(
                crate::grammar::Grammar::shipped(),
                crate::folds::row_content(rows[i].stored()),
            )
        })
        .filter_map(|c| Some(c.arguments.get("target_id")?.as_str()?.to_string()));
    let idents: BTreeSet<String> = id_re()
        .captures_iter(&text)
        .map(|c| c[1].to_string())
        .chain(targets)
        .filter(|id| is_state_id(id))
        .chain(idents)
        .collect();
    (files, idents.into_iter().collect())
}

/// `text` with every JSON object and list in it (a reply, a call, a text of theirs that is
/// JSON too) as its decoded names and values, each on a line of its own: a line break in one
/// is written `\n`, and a path after it would take the `n`.
fn decoded(text: &str, out: &mut String) {
    fn value(v: &Value, out: &mut String) {
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    out.push('\n');
                    out.push_str(k);
                    value(v, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|v| value(v, out)),
            Value::String(s) => {
                out.push('\n');
                decoded(s, out);
            }
            other => {
                out.push('\n');
                out.push_str(&other.to_string());
            }
        }
    }
    let mut rest = text;
    while let Some(at) = rest.find(['{', '[']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let mut json = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        if let Some(Ok(v)) = json.next() {
            value(&v, out);
            out.push('\n');
            rest = &rest[json.byte_offset()..];
        } else {
            out.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
}

/// The value of a JSON object's `id`.
fn id_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r#""id"\s*:\s*"([^"\\]+)""#).expect("id pattern"))
}

/// An id counts as state only with a letter AND a digit: a bare number or a word is not.
fn is_state_id(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_digit()) && s.chars().any(|c| c.is_ascii_alphabetic())
}

/// The files and identifiers `text` names, each once, sorted.
fn named(text: &str) -> (Vec<String>, Vec<String>) {
    let find = |re: &regex::Regex| -> Vec<String> {
        re.find_iter(text)
            .map(|m| m.as_str().to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };
    (find(path_re()), find(ident_re()))
}

/// The most files and identifiers a check or an index names.
const FILES: usize = 30;
const IDENTS: usize = 20;

/// The ids and paths the members of `chain` name and `summary` lacks: the STATE items it
/// dropped. The summariser was shown every member whole (#1401). An id counts only with a letter
/// AND a digit — a bare number or a word is not state; a path only with a directory in it
/// (`out/result.md`) — a bare name with an extension may be a word (`Node.js`). The chat's
/// `own` id, which its calls to itself name, is no state.
fn dropped_state<R: AsRow>(rows: &[R], chain: &[usize], own: &str, summary: &str) -> Vec<String> {
    let (files, idents) = named_in(rows, chain);
    files
        .into_iter()
        .filter(|f| f.contains('/'))
        .take(FILES)
        .chain(
            idents
                .into_iter()
                .filter(|i| i != own && is_state_id(i))
                .take(IDENTS),
        )
        .filter(|item| !summary.contains(item.as_str()))
        .collect()
}

/// What a fold must never lose, extracted WITHOUT the model: the files and the
/// identifiers its members name, and what the USER said, verbatim (newest kept
/// first when over the cap). Appended to the summary — no summariser can drop it.
/// The mechanical index of a span.
#[must_use]
pub fn mechanical_index<R: AsRow>(rows: &[R], chain: &[usize]) -> String {
    let content = |r: &Value| {
        r.get("content")
            .map_or_else(String::new, crate::helpers::shown)
    };
    let (mut files, mut idents) = named_in(rows, chain);
    files.truncate(FILES);
    idents.truncate(IDENTS);
    let mut said: Vec<String> = Vec::new();
    let mut used = 0usize;
    for &i in chain.iter().rev() {
        let r = rows[i].stored();
        let c = content(r);
        let c = py_strip(&c);
        let user = r.get("role").and_then(Value::as_str) == Some("user");
        let kinded = r.get("kind").is_some_and(|k| !k.is_null());
        if !user || kinded || c.is_empty() || is_runtime_line(c) {
            continue;
        }
        let mut c = py_split_whitespace(c).join(" ");
        if used + c.chars().count() > INDEX_USER_CHARS {
            let room = INDEX_USER_CHARS.saturating_sub(used);
            c = format!("{} …", c.chars().take(room).collect::<String>());
        }
        used += c.chars().count();
        said.insert(0, c);
        if used >= INDEX_USER_CHARS {
            break;
        }
    }
    let mut lines: Vec<String> = Vec::new();
    if !files.is_empty() {
        lines.push(format!("files: {}", files.join(", ")));
    }
    if !idents.is_empty() {
        lines.push(format!("identifiers: {}", idents.join(", ")));
    }
    lines.extend(
        said.into_iter()
            .map(|u| crate::REFUSALS.render("fold.user_said", &[("u", &u)])),
    );
    if lines.is_empty() {
        String::new()
    } else {
        format!("INDEX (mechanical):\n{}", lines.join("\n"))
    }
}

/// A span's summary stayed over its budget (or was cut at it) after
/// every re-summarise — the fold fails the pass, loud. `FoldSummaryError(RuntimeError)`.
#[derive(Debug, Clone)]
pub struct FoldSummaryError(pub String);

impl std::fmt::Display for FoldSummaryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FoldSummaryError: {}", self.0)
    }
}

impl std::error::Error for FoldSummaryError {}

/// Why a fold wrote nothing: the store refused the row, the summary would not
/// fit, or the fold's anchor cannot be known.
#[derive(Debug)]
pub enum FoldFail {
    /// The memory store refused a fold row.
    Store(MemoryStoreError),
    /// The summary stayed over its budget after every re-summarise.
    Summary(FoldSummaryError),
    /// A member of the span has no known place (`member_anchor`'s
    /// `ValueError`).
    Anchor(FoldAnchorError),
    /// A summary's task answer has not come yet (#795): the step that runs the fold
    /// sends its request and runs the fold again ([`crate::model_format::pass::drive`]).
    Pending,
}

impl From<MemoryStoreError> for FoldFail {
    fn from(e: MemoryStoreError) -> Self {
        Self::Store(e)
    }
}

impl From<Pending> for FoldFail {
    fn from(_: Pending) -> Self {
        Self::Pending
    }
}

/// `(title, body)` off a summary's text — `None` when it is no summary (empty, or
/// still opening a think block).
fn split(text: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = py_splitlines(text)
        .into_iter()
        .map(py_strip)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() || lines[0].starts_with("<think") {
        return None;
    }
    let title = py_strip(lines[0].trim_matches('"').trim_matches(['*', '#']));
    let joined = lines[1..].join("\n");
    let body = py_strip(&joined);
    let cut = cut_title(title);
    Some((
        if cut.is_empty() {
            "(untitled)".to_string()
        } else {
            cut
        },
        // `body or title` — THE UNCUT TITLE.
        if body.is_empty() {
            title.to_string()
        } else {
            body.to_string()
        },
    ))
}

/// The title of an operator-given summary: its first non-empty line, read the way
/// [`split`] reads a summarised one's. `(untitled)` when nothing is left.
#[must_use]
pub fn summary_title(text: &str) -> String {
    let first = py_splitlines(text)
        .into_iter()
        .map(py_strip)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let title = py_strip(first.trim_matches('"').trim_matches(['*', '#']));
    let cut = cut_title(title);
    if cut.is_empty() {
        "(untitled)".to_string()
    } else {
        cut
    }
}

/// The body of a summary written without a title line: its non-empty lines —
/// `None` when it is no summary (empty, or still opening a think block).
fn body_only(text: &str) -> Option<String> {
    let lines: Vec<&str> = py_splitlines(text)
        .into_iter()
        .map(py_strip)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() || lines[0].starts_with("<think") {
        return None;
    }
    Some(lines.join("\n"))
}

/// `(title, body, degraded)`. THE CHAT ITSELF IS ASKED (#1401): the request is the chat's
/// own (`asking.head`, then `body`, every message as its pass sends it, cache marks
/// included), with ONE ask at its end that names the stretch by the first words of its
/// first and last message; nothing of the conversation is retold or cut. A request the
/// provider's window cannot hold loses messages from its END, never one of the stretch
/// ([`Pass::side_room`]); a stretch that is itself over the window is asked as it is, and
/// a provider that refuses it leaves the fold degraded, as any summary that failed. The ask and its answer are no rows and are never read as calls
/// ([`Pass::aside`]).
///
/// The model is told the budget (`asking.tokens`);
/// the call's `max_tokens` is the budget plus the room for thinking
/// ([`Pass::side_bound`]: a reasoning model's thought counts against it). An answer OVER the budget, or CUT OFF by
/// it, is asked again IN THE SAME REQUEST, after that answer, telling the model the
/// numbers — up to `asking.retries` times; then [`FoldSummaryError`], never a truncated
/// summary and never a silent unfolded span.
///
/// `line`: the stretch's latest `line_summary` (#709). Given, it IS the title and
/// the summariser writes only the body ([`FOLD_BODY_PROMPT`]); absent, the summariser
/// writes both, as before.
///
/// # Errors
/// The summary would not fit after every re-summarise ([`FoldFail::Summary`]); a task
/// answer has not come yet ([`FoldFail::Pending`]).
pub(crate) fn summarize<R: AsRow>(
    pass: &Pass,
    rows: &[R],
    chain: &[usize],
    line: Option<&str>,
    asking: &Asking<'_>,
    body: &[Value],
) -> Result<(String, String, bool), FoldFail> {
    let degraded = || {
        let t = titles_of(rows, chain);
        Ok((line.map_or_else(|| cut_title(&t), str::to_string), t, true))
    };
    let (prompt, resummarize, resummarize_cut) = if line.is_some() {
        (FOLD_BODY_PROMPT, RESUMMARIZE_BODY, RESUMMARIZE_BODY_CUT)
    } else {
        (FOLD_PROMPT, RESUMMARIZE, RESUMMARIZE_CUT)
    };
    let budget = asking.tokens;
    let ids: BTreeSet<i64> = chain
        .iter()
        .filter_map(|&i| row_id(rows[i].stored()))
        .collect();
    let request: Vec<Value> = asking.head.iter().chain(body).cloned().collect();
    let member = |m: &Value| {
        m.get("id")
            .and_then(Value::as_i64)
            .is_some_and(|id| ids.contains(&id))
    };
    // the stretch in the request: a request that does not hold it asks nothing
    let (Some(first), Some(last)) = (
        request.iter().position(member),
        request.iter().rposition(member),
    ) else {
        return degraded();
    };
    let (from, to) = (
        opening(pass, &request[first]),
        opening(pass, &request[last]),
    );
    let budget_text = budget.to_string();
    let asked = |after: usize| {
        let after = after.to_string();
        let text = filled(
            prompt,
            &[
                ("budget", budget_text.as_str()),
                ("from", from.as_str()),
                ("to", to.as_str()),
                ("after", after.as_str()),
            ],
        );
        json!({"role": "user", "content": text})
    };
    // WHAT THE WINDOW HOLDS: the request loses its newest messages, after the stretch,
    // until the ask and the answer's room fit; the count is fixed here, so every
    // re-summarise extends the same request
    let mut keep = request.len();
    if let Some(room) = pass.side_room(budget) {
        let ask_tokens = pass.tokens(&asked(keep - 1 - last));
        let mut used = pass.tokens_all(&request) + ask_tokens;
        while keep > last + 1 && used > room {
            keep -= 1;
            used -= pass.tokens(&request[keep]);
        }
    }
    let mut sent: Vec<Value> = request[..keep].to_vec();
    if let Some(primer) = asking.marks {
        crate::caching::mark(&mut sent, primer);
    }
    let ask = |said: &[Value]| -> Result<(String, bool), Pending> {
        let all: Vec<Value> = sent.iter().chain(said).cloned().collect();
        let bound = pass.side_bound(&all, budget);
        // a failed request reads as an empty text, as every summary's
        let (text, cut) = pass
            .aside(&sent, said, Some(bound))?
            .map(|done| {
                let cut = done.report.stop_reason.as_deref() == Some("max_tokens");
                (done.text, cut)
            })
            .unwrap_or_default();
        Ok((py_strip(&text).to_string(), cut))
    };
    let says = |role: &str, text: &str| json!({"role": role, "content": text});
    let mut said = vec![asked(keep - 1 - last)];
    let (mut text, mut cut) = ask(&said)?;
    if text.is_empty() {
        return degraded();
    }
    said.push(says("assistant", &text));
    let mut got = estimate_one(&json!({"role": "user", "content": text}));
    let mut retries = 0usize;
    let mut dropped = dropped_state(rows, chain, &pass.own, &text);
    while cut || got > budget || !dropped.is_empty() {
        if retries == asking.retries && !(cut || got > budget) {
            // Only STATE items missing after every retry: kept as is — the mechanical
            // index beside the summary still names them.
            break;
        }
        if retries == asking.retries {
            return Err(FoldFail::Summary(FoldSummaryError(crate::REFUSALS.render(
                "fold.failed",
                &[
                    ("from", &ids.first().copied().unwrap_or(0).to_string()),
                    ("to", &ids.last().copied().unwrap_or(0).to_string()),
                    (
                        "how",
                        &if cut {
                            crate::REFUSALS.text("fold.cut_off_at").to_string()
                        } else {
                            format!("~{got} tokens, over")
                        },
                    ),
                    ("budget", &budget.to_string()),
                    ("retries", &asking.retries.to_string()),
                ],
            ))));
        }
        retries += 1;
        let tell = if cut {
            resummarize_cut.replace("{budget}", &budget.to_string())
        } else if got <= budget {
            RESUMMARIZE_STATE
                .replace("{missing}", &dropped.join(", "))
                .replace("{budget}", &budget.to_string())
        } else {
            resummarize
                .replace("{got}", &got.to_string())
                .replace("{budget}", &budget.to_string())
        };
        // THE RE-ASK FOLLOWS THE ANSWER IT IS ABOUT, in the same request
        said.push(says("user", tell.trim_end()));
        let (again, again_cut) = ask(&said)?;
        if got <= budget
            && !cut
            && (again_cut || estimate_one(&json!({"role": "user", "content": again})) > budget)
        {
            // A STATE retry that no longer fits is dropped: the acceptable summary stands.
            break;
        }
        cut = again_cut;
        if again.is_empty() {
            // an ask that got no text is not left standing: the next one takes its place
            said.pop();
        } else {
            said.push(says("assistant", &again));
            text = again;
        }
        got = estimate_one(&json!({"role": "user", "content": text}));
        dropped = dropped_state(rows, chain, &pass.own, &text);
    }
    match line {
        Some(title) => match body_only(&text) {
            None => degraded(),
            Some(body) => Ok((title.to_string(), body, false)),
        },
        None => match split(&text) {
            None => degraded(),
            Some((title, body)) => Ok((title, body, false)),
        },
    }
}

/// Summarize `idxs` and make ONE fold row for them, not yet written: the caller writes
/// it with its view row in one append (a summary that will not fit is
/// [`FoldFail::Summary`], a member with no known place [`FoldFail::Anchor`]).
/// A fold row in `idxs` is just a
/// member — that is how folds nest: the next fold over this stretch of the view
/// takes the earlier fold as one of its rows, and its level is one above the
/// deepest member.
pub(crate) fn summarize_fold<R: AsRow>(
    ctx: &ProjectionCtx<'_>,
    rows: &[R],
    idxs: &[usize],
    body: &[Value],
) -> Result<Value, FoldFail> {
    let anchor = member_anchor(rows, idxs).map_err(FoldFail::Anchor)?;
    let line = crate::line_summary::of_span(ctx.self_id, ctx.kernel, rows, idxs);
    let (title, text, degraded) =
        summarize_span(ctx.pass, rows, idxs, line.as_deref(), &ctx.asking, body)?;
    Ok(fold_row(rows, idxs, anchor, &title, &text, degraded))
}

/// The summarised `(title, body, degraded)` of a span, the mechanical index riding
/// beside the summary. Shared by the automatic fold and `context_fold`. `line`: the
/// span's latest `line_summary`, its title when given ([`summarize`]). `asking` and
/// `body`: the chat's request the summary is asked in ([`summarize`]).
///
/// # Errors
/// The summary would not fit after every re-summarise; a task answer has not come yet.
pub(crate) fn summarize_span<R: AsRow>(
    pass: &Pass,
    rows: &[R],
    idxs: &[usize],
    line: Option<&str>,
    asking: &Asking<'_>,
    body: &[Value],
) -> Result<(String, String, bool), FoldFail> {
    // THE INDEX RIDES BESIDE THE SUMMARY, outside its budget.
    let index = mechanical_index(rows, idxs);
    let (title, mut text, degraded) = summarize(pass, rows, idxs, line, asking, body)?;
    if !index.is_empty() {
        text = format!("{text}\n\n{index}");
    }
    Ok((title, text, degraded))
}

/// ONE fold row over `rows[idxs]` carrying `title` and `body` as given, placed at
/// `anchor` (the smallest leaf id it covers), under a provisional id
/// ([`crate::folds::provisional_id`] of `rows`), NOT written. The one maker both folds
/// share: the automatic fold, after its summarizer, and `context_fold`. Each writes its
/// fold rows and the view row that shows them in ONE store append
/// ([`crate::memory::save_view`]), which mints the fold's id and rewrites the
/// provisional one: a crash leaves both or neither (#766 RS5), and the fold's id is
/// above every row appended before that append (#766, fold id order).
#[must_use]
pub fn fold_row<R: AsRow>(
    rows: &[R],
    idxs: &[usize],
    anchor: i64,
    title: &str,
    body: &str,
    degraded: bool,
) -> Value {
    let members = || idxs.iter().map(|&i| rows[i].stored());
    let ids: Vec<i64> = members().filter_map(row_id).collect();
    let lvl = 1 + members()
        .filter(|r| is_fold(r))
        .map(|r| level(rows, r))
        .max()
        .unwrap_or(0);
    let id = crate::folds::provisional_id(rows);
    let parent = members().next().and_then(row_parent);
    let mut fr = make_fold(&ids, title, body, degraded, id, anchor, lvl, parent);
    // stamped now: the view this request shows carries the `ts` its row keeps
    // (and its UTC offset, #766 1.13, set once here beside the `ts`)
    let ts = json!(crate::helpers::now_secs());
    let offset = crate::row_attrs::offset_at(&ts);
    fr["attributes"] = json!({"ts": ts});
    if let Some(off) = offset {
        fr["attributes"][crate::row_attrs::UTC_OFFSET] = off;
    }
    fr
}

/// The oldest foldable stretch of the VIEW, as indices into `rows`.
///
/// Never the goal message, never the last `keep_tail` rows, and never ending
/// between a call and its answer. Folds are ordinary members, but NOT the first
/// pick: a stretch that starts on the previous fold wraps it, and doing that
/// every time builds a linked list of summaries-of-summaries the model gets lost
/// in. So: skip the folds at the head and take the oldest NON-fold rows;
/// only when `FOLD_RUN` folds sit adjacent at the head do they become the span
/// themselves. Depth then grows with the log of the history, not its length.
#[must_use]
pub fn next_span<R: AsRow>(
    rows: &[R],
    view: &[R],
    keep_tail: usize,
    need: i64,
    size: &dyn Fn(&Value) -> i64,
) -> Vec<usize> {
    let by_id: HashMap<i64, usize> = values(rows)
        .enumerate()
        .filter_map(|(i, r)| row_id(r).map(|id| (id, i)))
        .collect();
    let head: Vec<&Value> = if view.len() > keep_tail + 1 {
        values(&view[1..view.len() - keep_tail])
            .filter(|r| row_id(r).is_some_and(|id| by_id.contains_key(&id)))
            .collect()
    } else {
        Vec::new()
    };
    let mut lead = 0;
    while lead < head.len() && is_fold(head[lead]) {
        lead += 1;
    }
    let take: Vec<&Value> = if lead >= FOLD_RUN {
        head[..lead].to_vec() // fold the folds — same operation, same summarizer
    } else {
        // the oldest rows whose tokens reach `need` — never a row count
        let mut t: Vec<&Value> = Vec::new();
        let mut got = 0i64;
        for r in &head[lead..] {
            if is_fold(r) || got >= need {
                break;
            }
            t.push(r);
            got += size(r);
        }
        while t.last().is_some_and(|r| row_role(r) == "assistant") {
            t.pop();
        }
        t
    };
    if take.len() < 2 {
        return Vec::new();
    }
    take.iter()
        .filter_map(|r| row_id(r).and_then(|id| by_id.get(&id)).copied())
        .collect()
}

/// FOLD WHEN NEAR FULL: once the rendered view passes `FOLD_AT` of `budget`, ONE
/// fold takes the oldest rows, by tokens, down to `LOW` of it; then tidy the head
/// (`FOLD_RUN` adjacent folds become one parent — the fold tree), budget or no
/// budget. Returns `(rows + the fold rows made, the view, the fold rows made,
/// unanchored)`. The fold rows are NOT written: the caller writes them with its view
/// row in one append ([`crate::memory::save_view`]). The pass's `fold` projection and `context_recall`
/// (a store longer than the window, e.g. written under a larger one) share it.
/// What [`fold_down`] gives: the rows with the fold rows added, the view, the fold rows
/// made, and how many rows were lost.
pub type FoldedDown<R> = (Vec<R>, Vec<R>, Vec<Value>, usize);

/// Fold a span down.
///
/// Folds are placed by their own `anchor`, so a body rebuilt from the view array,
/// which holds folds without their members, keeps every fold in place.
///
/// # Errors
/// A summary would not fit, or a span member has no known place; a summary's task
/// answer has not come yet.
pub fn fold_down<R: AsRow>(
    rows: &[R],
    ctx: &ProjectionCtx<'_>,
    budget: i64,
) -> Result<FoldedDown<R>, FoldFail> {
    let mut rows: Vec<R> = rows.to_vec();
    let size = |m: &Value| ctx.pass.tokens(m);
    let total = |ms: &[R]| -> i64 { values(ms).map(size).sum() };
    let mut view = render(&rows);
    let mut folds: Vec<Value> = Vec::new();
    // A QUESTION TO THE PERSON STILL OPEN (#1260) is never folded: its row stays in the view
    // until the answer comes ([`crate::asked`])
    let held = crate::asked::held_rows(&rows, ctx.self_id.as_str());
    let unheld = |span: Vec<usize>, rows: &[R]| -> Vec<usize> {
        span.into_iter()
            .filter(|&i| !row_id(rows[i].stored()).is_some_and(|id| held.contains(&id)))
            .collect()
    };
    // THE REQUEST A SUMMARY IS ASKED IN (#1401) is the chat's own: the view as it stood
    // before this projection folded anything. Only a stretch that holds a fold made here
    // is asked over the view as it stands after that fold, which alone shows it.
    let base: Vec<Value> = values(&view).cloned().collect();
    let based: BTreeSet<i64> = base.iter().filter_map(row_id).collect();
    let body_of = |span: &[usize], rows: &[R], view: &[R]| -> Vec<Value> {
        let own = span
            .iter()
            .all(|&i| row_id(rows[i].stored()).is_some_and(|id| based.contains(&id)));
        if own {
            base.clone()
        } else {
            values(view).cloned().collect()
        }
    };
    if total(&view) > (budget as f64 * ctx.marks.fold_at) as i64 && rows.len() > 2 {
        let target = (budget as f64 * ctx.marks.low) as i64;
        // ONE FOLD, SIZED BY TOKENS: the oldest rows that bring the view to LOW,
        // plus room for the fold row itself (its summary budget). Repeated only if
        // that still leaves the view over LOW, or nothing foldable is left.
        while total(&view) > target {
            let need = total(&view) - target + ctx.asking.tokens;
            let span = unheld(next_span(&rows, &view, KEEP_TAIL, need, &size), &rows);
            if span.len() < 2 {
                break;
            }
            let body = body_of(&span, &rows, &view);
            let fr = summarize_fold(ctx, &rows, &span, &body)?;
            rows.push(R::from(fr.clone()));
            folds.push(fr);
            view = render(&rows);
        }
    }
    // TIDY THE HEAD, budget or no budget. Coalescing only while the view is OVER
    // the watermark would leave the adjacent folds of a projection that dropped
    // under it standing — and a session would grow one fold per span at the
    // head, forever.
    //
    // Terminates: each pass replaces `FOLD_RUN` adjacent folds with ONE, so the
    // run shrinks by `FOLD_RUN - 1` every time and `next_span` stops selecting
    // once fewer than `FOLD_RUN` remain.
    loop {
        let span = next_span(&rows, &view, KEEP_TAIL, 0, &size); // only a FOLD_RUN of folds qualifies here
        if span.is_empty() || !span.iter().all(|&i| is_fold(rows[i].stored())) {
            break;
        }
        let body = body_of(&span, &rows, &view);
        let fr = summarize_fold(ctx, &rows, &span, &body)?;
        rows.push(R::from(fr.clone()));
        folds.push(fr);
        view = render(&rows);
    }
    let lost = unanchored(&rows);
    Ok((rows, view, folds, lost))
}

/// Fold the oldest stretches of the view down to the low watermark, tidy the
/// head, then hand what is left to `strip`. The fold rows ride the projection
/// ([`Projection::folds`]) to the view row they are written with.
pub fn fold(body: &[Value], ctx: &ProjectionCtx<'_>) -> Result<Projection, FoldFail> {
    let (_, view, folds, lost) = fold_down(body, ctx, ctx.budget - NOTICE_ENVELOPE_RESERVE)?;
    // Stage two and three: strip bodies in what is left, then cut — strip's own
    // logic.
    let out = strip(&view, ctx);
    Ok(Projection {
        body: out.body,
        summary: None,
        omitted_marker: out.omitted_marker,
        stripped: out.stripped,
        stripped_bytes: out.stripped_bytes,
        folds,
        unanchored: lost,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Provider, ProviderError, ProviderEvent, ProviderReport, ProviderStream};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    /// A provider that answers each call with the next scripted completion, and
    /// reports `max_tokens` as its stop reason for the first `cuts` calls. Logs
    /// the `max_tokens` it was handed and the ask it was sent.
    struct Scripted {
        answers: Mutex<Vec<String>>,
        cuts: usize,
        asked: Mutex<Vec<(Option<i64>, String)>>,
        /// Every request, whole.
        sent: Mutex<Vec<Vec<Value>>>,
        report: Mutex<ProviderReport>,
    }

    impl Scripted {
        fn new(answers: &[&str], cuts: usize) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(answers.iter().rev().map(|s| s.to_string()).collect()),
                cuts,
                asked: Mutex::new(Vec::new()),
                sent: Mutex::new(Vec::new()),
                report: Mutex::new(ProviderReport::default()),
            })
        }
    }

    #[async_trait]
    impl Provider for Scripted {
        async fn chat(
            &self,
            messages: &[Value],
            max_tokens: Option<i64>,
        ) -> Result<ProviderStream, ProviderError> {
            let ask = messages
                .last()
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            self.sent.lock().unwrap().push(messages.to_vec());
            let n = {
                let mut a = self.asked.lock().unwrap();
                a.push((max_tokens, ask));
                a.len()
            };
            self.report.lock().unwrap().stop_reason =
                (n <= self.cuts).then(|| "max_tokens".to_string());
            let text = self.answers.lock().unwrap().pop().unwrap_or_default();
            let ev: Vec<Result<ProviderEvent, ProviderError>> =
                vec![Ok(ProviderEvent::Token(text))];
            Ok(Box::pin(futures_util::stream::iter(ev)))
        }
        fn model(&self) -> String {
            "scripted".to_string()
        }
        fn report(&self) -> ProviderReport {
            self.report.lock().unwrap().clone()
        }
        fn clear_stop_reason(&self) {
            self.report.lock().unwrap().stop_reason = None;
        }
    }

    fn one(content: &str) -> Vec<Value> {
        vec![json!({"role": "user", "id": 1, "content": content})]
    }

    /// The fold summary run to its end over a request that is `rows`, with a record's
    /// defaults; its task requests read here.
    async fn summarize(
        dp: &Pass,
        rows: &[Value],
        chain: &[usize],
        line: Option<&str>,
    ) -> Result<(String, String, bool), FoldSummaryError> {
        summarize_with(dp, rows, chain, line, &Asking::defaults()).await
    }

    /// [`summarize`] with the chat's own settings.
    async fn summarize_with(
        dp: &Pass,
        rows: &[Value],
        chain: &[usize],
        line: Option<&str>,
        asking: &Asking<'_>,
    ) -> Result<(String, String, bool), FoldSummaryError> {
        crate::model_format::pass::settled(dp, None, |p| {
            match super::summarize(p, rows, chain, line, asking, rows) {
                Ok(v) => Ok(Ok(v)),
                Err(FoldFail::Summary(e)) => Ok(Err(e)),
                Err(FoldFail::Pending) => Err(Pending),
                Err(other) => panic!("a summary fails only by its budget: {other:?}"),
            }
        })
        .await
    }

    fn rows6() -> Vec<Value> {
        let mut rows =
            vec![json!({"role": "user", "id": 1, "content": "the goal: write report.md"})];
        for i in 0..6 {
            rows.push(json!({"role": "assistant", "id": 10 + i, "content": "x".repeat(2000)}));
        }
        rows
    }

    /// #1260: a question to the person still open is never folded; once answered it folds
    /// like any row.
    #[tokio::test]
    async fn a_fold_leaves_an_open_question_to_the_person_in_the_view() {
        let own = "asker_ai";
        let g = crate::grammar::Grammar::shipped();
        let tag = crate::route::header::reply_head(g, "2", (own, "inquiry"), None, None, None);
        let asked = json!({"role": "user", "id": 2, "content": format!("{tag}\n{}", json!({"accepted": true, "re": 2, "text": "which one?", "kind": "text"})), "attributes": {"source": own}});
        let mut rows = vec![
            json!({"role": "user", "id": 1, "content": "the goal"}),
            asked,
        ];
        for i in 0..12 {
            rows.push(json!({"role": "assistant", "id": 10 + 2 * i, "content": "x".repeat(2000)}));
            rows.push(json!({"role": "user", "id": 11 + 2 * i, "content": "ok", "attributes": {"source": "p"}}));
        }
        let kernel = Arc::new(fantastic_kernel::Kernel::new());
        let me = fantastic_kernel::AgentId::from(own);
        let run = |rows: Vec<Value>| {
            let answers: Vec<String> = (0..8)
                .map(|_| "TITLE\n\nwhat happened".to_string())
                .collect();
            let refs: Vec<&str> = answers.iter().map(String::as_str).collect();
            let dp = Pass::for_test(Scripted::new(&refs, 0));
            let (kernel, me) = (Arc::clone(&kernel), me.clone());
            async move {
                let ctx = ProjectionCtx {
                    budget: 4000,
                    recent_n: 6,
                    pass: &dp,
                    self_id: &me,
                    kernel: &kernel,
                    client_id: "cli",
                    marks: crate::context::Marks::of(crate::constants::FOLD_THRESHOLD),
                    asking: Asking::defaults(),
                };
                crate::model_format::pass::settled(&dp, None, |_| {
                    match fold_down(&rows, &ctx, 4000) {
                        Ok(v) => Ok(v),
                        Err(FoldFail::Pending) => Err(Pending),
                        Err(other) => panic!("{other:?}"),
                    }
                })
                .await
            }
        };
        let (_, view, folds, _) = run(rows.clone()).await;
        assert!(!folds.is_empty(), "the view was over the watermark");
        assert!(
            view.iter().any(|r| row_id(r) == Some(2)),
            "the open question stays"
        );
        assert!(folds.iter().all(|f| !crate::folds::refs_of(f).contains(&2)));
        // answered: the question row folds like the rest
        let head = crate::route::header::from_head(g, "p", &[], None, Some(2), &[]);
        rows.insert(2, json!({"role": "user", "id": 3, "content": format!("{head}\nthe first"), "attributes": {"source": "p"}}));
        let (_, _, folds, _) = run(rows).await;
        assert!(folds.iter().any(|f| crate::folds::refs_of(f).contains(&2)));
    }

    #[tokio::test]
    async fn summary_body_falls_back_to_the_uncut_title() {
        let long = "t".repeat(200);
        let p = Scripted::new(&[&long], 0);
        let dp = Pass::for_test(p);
        // a span big enough that a 200-char answer is inside its summary budget
        let span = "x".repeat(20_000);
        let (title, body, degraded) = summarize(&dp, &one(&span), &[0], None).await.unwrap();
        assert!(!degraded);
        assert_eq!(title.chars().count(), MAX_TITLE, "the TITLE is cut");
        assert_eq!(body, long, "the BODY is the uncut title");
    }

    #[tokio::test]
    async fn summary_lines_split_on_every_unicode_line_break() {
        let dp = Pass::for_test(Scripted::new(&["the title\u{1c}the body"], 0));
        let (title, body, _) = summarize(&dp, &one("x"), &[0], None).await.unwrap();
        assert_eq!(title, "the title");
        assert_eq!(body, "the body");
        let dp = Pass::for_test(Scripted::new(&["\r\n\"A title\"\r\n\r\nthe body\r\n"], 0));
        let (title, body, _) = summarize(&dp, &one("x"), &[0], None).await.unwrap();
        assert_eq!(title, "A title");
        assert_eq!(body, "the body");
        let dp = Pass::for_test(Scripted::new(&["**\"t\"**"], 0));
        let (title, _, _) = summarize(&dp, &one("x"), &[0], None).await.unwrap();
        assert_eq!(title, "\"t\"");
    }

    #[tokio::test]
    async fn an_empty_summary_degrades_to_titles() {
        let dp = Pass::for_test(Scripted::new(&["   \u{1d} "], 0));
        let (_, _, degraded) = summarize(&dp, &one("x"), &[0], None).await.unwrap();
        assert!(degraded, "the information separators are stripped too");
    }

    #[tokio::test]
    async fn an_oversized_summary_is_resummarised_then_fails_loud() {
        let big = format!("TITLE\n\n{}", "word ".repeat(5000));
        let p = Scripted::new(&[big.as_str(); 11], 0);
        let dp = Pass::for_test(p.clone());
        let out = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None).await;
        let err = out.expect_err("over budget after every retry — a loud error");
        assert!(
            err.0
                .contains("over its 1024-token budget after 10 re-summarises"),
            "{err}"
        );
        let asked = p.asked.lock().unwrap();
        assert_eq!(
            asked.len(),
            11,
            "the first ask and the default ten after it"
        );
        assert!(asked[1..].iter().all(|a| a.1.contains("Rewrite it to fit")));
        assert!(asked[0].1.contains("AT MOST ~1024 tokens") && asked[0].1.contains("ERRORS:"));
    }

    /// A stretch of a hundred long messages, each with a mark at its head, its middle and
    /// its end.
    fn hundred() -> Vec<Value> {
        let mut rows =
            vec![json!({"role": "user", "id": 1, "content": "the goal: write report.md"})];
        for i in 0..100 {
            let pad = "lorem ipsum dolor ".repeat(80);
            let role = if i % 2 == 0 { "assistant" } else { "user" };
            rows.push(json!({"role": role, "id": 10 + i,
                "content": format!("head-{i}-mark {pad} middle-{i}-mark {pad} tail-{i}-mark")}));
        }
        for i in 0..6 {
            rows.push(json!({"role": "user", "id": 500 + i, "content": format!("recent {i}")}));
        }
        rows
    }

    /// #1401: THE CHAT ITSELF IS ASKED. The summary's request holds every message of a long
    /// stretch whole, as the chat's own request sends it, and one ask after them.
    #[tokio::test]
    async fn the_summary_request_holds_a_hundred_long_messages_whole() {
        let rows = hundred();
        let chain: Vec<usize> = (1..=100).collect();
        let p = Scripted::new(&["TITLE\n\nASKED: a.\nDONE: b."], 0);
        let dp = Pass::for_test(p.clone());
        summarize(&dp, &rows, &chain, None).await.unwrap();
        let sent = p.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "one request");
        let (ask, before) = sent[0].split_last().expect("a request");
        // every byte before the ask is the chat's request
        assert_eq!(
            before,
            crate::model_format::map::messages(dp.decl, &dp.own, &rows).as_slice()
        );
        let text: String = before
            .iter()
            .map(|m| m["content"].as_str().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        for i in 0..100 {
            for part in ["head", "middle", "tail"] {
                let mark = format!("{part}-{i}-mark");
                assert!(text.contains(&mark), "{mark} is not in the request");
            }
        }
        let ask = ask["content"].as_str().unwrap();
        assert_eq!(sent[0].last().unwrap()["role"], json!("user"));
        assert!(ask.starts_with("FOLD this finished piece of work in AT MOST ~1024 tokens."));
        assert!(
            ask.contains("from the message that begins \"head-0-mark lorem")
                && ask.contains("to the message that begins \"head-99-mark lorem")
                && ask.contains("which stands 6 messages before this one"),
            "{ask}"
        );
        assert!(!ask.contains("middle-0-mark"), "the ask retells nothing");
    }

    /// #1401: a re-summarise follows in the same request, after the answer it is about.
    #[tokio::test]
    async fn a_resummarise_extends_the_request_it_follows() {
        let big = format!("TITLE\n\n{}", "word ".repeat(5000));
        let p = Scripted::new(&[&big, &big, "TITLE\n\nshort summary"], 0);
        let dp = Pass::for_test(p.clone());
        let (_, body, _) = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None)
            .await
            .unwrap();
        assert_eq!(body, "short summary");
        let sent = p.sent.lock().unwrap();
        assert_eq!(sent.len(), 3);
        for k in 1..3 {
            let (prev, next) = (&sent[k - 1], &sent[k]);
            assert_eq!(next.len(), prev.len() + 2, "request {k}");
            assert_eq!(
                &next[..prev.len()],
                prev.as_slice(),
                "request {k} extends {}",
                k - 1
            );
            let (said, tell) = (&next[prev.len()], &next[prev.len() + 1]);
            assert_eq!(said["role"], json!("assistant"));
            assert_eq!(said["content"].as_str().unwrap(), big.trim());
            assert_eq!(tell["role"], json!("user"));
            assert!(
                tell["content"]
                    .as_str()
                    .unwrap()
                    .starts_with("Your summary above is ~"),
                "{tell}"
            );
        }
    }

    /// #1401: ten answers over the budget are each asked again; the one after them fits and
    /// is taken.
    #[tokio::test]
    async fn the_answer_after_ten_too_long_ones_is_taken() {
        let big = format!("TITLE\n\n{}", "word ".repeat(5000));
        let mut answers = vec![big.as_str(); 10];
        answers.push("TITLE\n\nshort summary");
        let p = Scripted::new(&answers, 0);
        let dp = Pass::for_test(p.clone());
        let (_, body, degraded) = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None)
            .await
            .unwrap();
        assert_eq!((body.as_str(), degraded), ("short summary", false));
        assert_eq!(p.asked.lock().unwrap().len(), 11);
    }

    /// #1401: a chat's own `summary_tokens` is the number in the ask, in the check and in
    /// the bound.
    #[tokio::test]
    async fn a_chats_own_summary_tokens_is_asked_and_checked() {
        // ~500 tokens: inside the default budget, over this chat's
        let mid = format!("TITLE\n\n{}", "word ".repeat(400));
        let p = Scripted::new(&[&mid, "TITLE\n\nshort summary"], 0);
        let dp = Pass::for_test(p.clone());
        let asking = Asking {
            tokens: 300,
            ..Asking::defaults()
        };
        let (_, body, _) = summarize_with(&dp, &rows6(), &[1, 2, 3, 4, 5], None, &asking)
            .await
            .unwrap();
        assert_eq!(body, "short summary");
        let asked = p.asked.lock().unwrap();
        assert_eq!(asked.len(), 2, "over 300 tokens is asked again");
        assert!(asked[0].1.contains("AT MOST ~300 tokens"), "{}", asked[0].1);
        assert!(asked[1].1.contains("the budget is 300."), "{}", asked[1].1);
        assert_eq!(asked[0].0, Some(300 + crate::constants::THINK_ALLOWANCE));
        // the same answer under the default budget is taken at once
        let p = Scripted::new(&[&mid], 0);
        let dp = Pass::for_test(p.clone());
        summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None)
            .await
            .unwrap();
        assert_eq!(p.asked.lock().unwrap().len(), 1);
    }

    /// #1401: a chat's own `summary_retries` ends the re-summarises; 0 asks never again.
    #[tokio::test]
    async fn a_chats_own_summary_retries_ends_the_asking() {
        let big = format!("TITLE\n\n{}", "word ".repeat(5000));
        for retries in [2usize, 0] {
            let p = Scripted::new(&[big.as_str(); 11], 0);
            let dp = Pass::for_test(p.clone());
            let asking = Asking {
                retries,
                ..Asking::defaults()
            };
            let err = summarize_with(&dp, &rows6(), &[1, 2, 3, 4, 5], None, &asking)
                .await
                .expect_err("loud");
            assert!(
                err.0.contains(&format!("after {retries} re-summarises")),
                "{err}"
            );
            assert_eq!(p.asked.lock().unwrap().len(), 1 + retries);
        }
    }

    /// #1401: a request the provider's window cannot hold loses its newest messages, after
    /// the stretch; the stretch stays whole and the ask counts what is left after it.
    #[tokio::test]
    async fn a_request_over_the_window_loses_its_end_never_the_stretch() {
        let mut rows = rows6();
        for i in 0..10 {
            rows.push(json!({"role": "user", "id": 100 + i, "content": format!("late-{i} {}", "y".repeat(2000))}));
        }
        let whole: i64 = {
            let dp = Pass::for_test(Scripted::new(&[], 0));
            dp.tokens_all(&rows)
        };
        // room for about half of the request
        let window = whole / 2 + 2048;
        let p = Scripted::new(&["TITLE\n\nbody"], 0);
        let dp = Pass::for_test(p.clone()).bounded_for_test(Some(window), None);
        summarize(&dp, &rows, &[1, 2, 3, 4, 5], None).await.unwrap();
        let sent = p.sent.lock().unwrap();
        let (ask, before) = sent[0].split_last().unwrap();
        assert!(before.len() < rows.len(), "the end is left out");
        assert!(before.len() >= 6, "the stretch is whole: {}", before.len());
        assert_eq!(
            before,
            &crate::model_format::map::messages(dp.decl, &dp.own, &rows)[..before.len()]
        );
        let after = before.len() - 6;
        assert!(
            ask["content"]
                .as_str()
                .unwrap()
                .contains(&format!("which stands {after} messages before this one")),
            "{ask}"
        );
        assert!(
            dp.tokens_all(&sent[0]) + 2048 <= window,
            "it fits the window"
        );
    }

    /// #1401: the record's defaults, and the marks of a threshold.
    #[test]
    fn the_defaults_are_todays_numbers() {
        use crate::context::{fold_threshold, summary_retries, summary_tokens, Marks};
        let none = serde_json::Map::new();
        assert_eq!(summary_tokens(&none), 1024);
        assert_eq!(summary_retries(&none), 10);
        assert_eq!(fold_threshold(&none), 80);
        assert_eq!(
            Marks::of(80),
            Marks {
                trigger: 0.8,
                low: 0.6,
                fold_at: 0.95,
                strip_at: 1.0
            }
        );
        let own = json!({"summary_tokens": 300, "summary_retries": 0, "fold_threshold": 50});
        let own = own.as_object().unwrap();
        assert_eq!(
            (
                summary_tokens(own),
                summary_retries(own),
                fold_threshold(own)
            ),
            (300, 0, 50)
        );
        let half = Marks::of(50);
        assert_eq!((half.trigger, half.strip_at), (0.5, 0.625));
        assert!((half.low - 0.375).abs() < 1e-12, "{}", half.low);
        assert!((half.fold_at - 0.59375).abs() < 1e-12, "{}", half.fold_at);
        // a compaction lands under its trigger at every threshold
        for t in 1..=100 {
            let m = Marks::of(t);
            assert!(
                m.low < m.trigger && m.low < m.fold_at && m.low < m.strip_at,
                "{t}: {m:?}"
            );
            assert!(m.fold_at <= 1.0 && m.strip_at <= 1.0, "{t}: {m:?}");
        }
    }

    #[tokio::test]
    async fn a_retry_that_fits_is_the_summary() {
        let big = format!("TITLE\n\n{}", "word ".repeat(5000));
        let dp = Pass::for_test(Scripted::new(&[&big, "TITLE\n\nshort summary"], 0));
        let (title, body, degraded) = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None)
            .await
            .unwrap();
        assert_eq!(title, "TITLE");
        assert_eq!(body, "short summary");
        assert!(!degraded);
    }

    #[tokio::test]
    async fn a_summary_cut_at_its_budget_is_resummarised() {
        let p = Scripted::new(
            &[
                "TITLE\n\npartial",
                "TITLE\n\npartial",
                "TITLE\n\npartial",
                "TITLE\n\nwhole summary",
            ],
            3,
        );
        let dp = Pass::for_test(p.clone());
        let (_, body, _) = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None)
            .await
            .unwrap();
        assert_eq!(body, "whole summary");
        let bound = 1024 + crate::constants::THINK_ALLOWANCE; // the thought counts against max_tokens
        let asked: Vec<Option<i64>> = p.asked.lock().unwrap().iter().map(|(m, _)| *m).collect();
        assert_eq!(asked, vec![Some(bound); 4]);
    }

    /// The room a summary's thinking gets ends where the provider's window or its own
    /// `max_tokens` ends, and is never under the least one.
    #[tokio::test]
    async fn a_summary_asks_no_more_than_its_provider_has_room_for() {
        use crate::constants::{THINK_ALLOWANCE, THINK_ALLOWANCE_MIN};
        let least = 1024 + THINK_ALLOWANCE_MIN;
        let whole = 1024 + THINK_ALLOWANCE;
        for (window, most, want) in [
            (None, None, whole..=whole),
            (Some(262_144), Some(131_072), whole..=whole),
            (Some(262_144), Some(8192), 8192..=8192),
            (Some(12_000), None, least + 1..=11_999),
            (Some(4096), Some(1000), least..=least),
        ] {
            let p = Scripted::new(&["TITLE\n\nbody"], 0);
            let dp = Pass::for_test(p.clone()).bounded_for_test(window, most);
            summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None)
                .await
                .unwrap();
            let asked = p.asked.lock().unwrap()[0].0.expect("a bound");
            assert!(want.contains(&asked), "{window:?} {most:?}: {asked}");
        }
    }

    #[tokio::test]
    async fn a_summary_cut_past_every_retry_fails_loud() {
        let dp = Pass::for_test(Scripted::new(&["TITLE\n\npartial"; 11], 11));
        let err = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], None)
            .await
            .expect_err("loud");
        assert!(err.0.contains("cut off at its 1024-token budget"), "{err}");
    }

    #[tokio::test]
    async fn given_a_line_the_title_is_the_line_and_the_summariser_writes_only_the_body() {
        let p = Scripted::new(&["ASKED: a.\n\nDONE: b."], 0);
        let dp = Pass::for_test(p.clone());
        let (title, body, degraded) = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], Some("LINE"))
            .await
            .unwrap();
        assert_eq!(
            (title.as_str(), body.as_str(), degraded),
            ("LINE", "ASKED: a.\nDONE: b.", false)
        );
        let asked = p.asked.lock().unwrap();
        assert!(
            asked[0]
                .1
                .starts_with("FOLD this finished piece of work in AT MOST ~1024 tokens. Its title is written already"),
            "the body-only ask"
        );
        assert!(!asked[0].1.contains("First line:"));
    }

    #[tokio::test]
    async fn given_a_line_an_oversized_body_is_resummarised_without_a_title_line() {
        let big = "word ".repeat(5000);
        let p = Scripted::new(&[&big, "short body"], 0);
        let dp = Pass::for_test(p.clone());
        let (title, body, _) = summarize(&dp, &rows6(), &[1, 2, 3, 4, 5], Some("LINE"))
            .await
            .unwrap();
        assert_eq!((title.as_str(), body.as_str()), ("LINE", "short body"));
        let asked = p.asked.lock().unwrap();
        assert!(
            asked[1].1.contains("keep the reasons") && !asked[1].1.contains("title line"),
            "{}",
            asked[1].1
        );
    }

    #[tokio::test]
    async fn given_a_line_an_empty_summary_degrades_and_keeps_the_line() {
        let dp = Pass::for_test(Scripted::new(&["  "], 0));
        let (title, _, degraded) = summarize(&dp, &one("x"), &[0], Some("LINE")).await.unwrap();
        assert_eq!((title.as_str(), degraded), ("LINE", true));
    }

    #[test]
    fn a_given_summarys_title_is_its_first_line() {
        assert_eq!(summary_title("TITLE\n\nbody"), "TITLE");
        assert_eq!(summary_title("\n  \n\"Quoted\"\nbody"), "Quoted");
        assert_eq!(summary_title("**bold**"), "bold");
        assert_eq!(summary_title("   \n\n"), "(untitled)");
        let long = "t".repeat(MAX_TITLE + 10);
        assert_eq!(summary_title(&long).chars().count(), MAX_TITLE);
    }

    #[test]
    fn the_mechanical_index_keeps_files_ids_and_the_users_words() {
        let rows = vec![
            json!({"role": "user", "id": 1, "content": "please check filler_3.txt for deadbeef99"}),
            json!({"role": "assistant", "id": 2, "content": "reading notes/a.md"}),
            json!({"role": "user", "id": 3, "content": "[reply to 9 · notes read]\nbody"}),
        ];
        let idx = mechanical_index(&rows, &[0, 1, 2]);
        assert!(
            idx.contains("filler_3.txt") && idx.contains("notes/a.md"),
            "{idx}"
        );
        assert!(idx.contains("deadbeef99"));
        assert!(idx.contains("user said: please check filler_3.txt for deadbeef99"));
        assert!(
            !idx.contains("[reply to"),
            "runtime lines are not the user's words"
        );
    }

    #[test]
    fn the_fold_prompt_has_a_state_section() {
        for p in [FOLD_PROMPT, FOLD_BODY_PROMPT] {
            assert!(p.contains("STATE:") && p.contains("open task ids"), "{p}");
        }
        assert!(RESUMMARIZE_STATE.contains("STATE"));
    }

    /// Rows that create an agent, start a task and write a path.
    fn working_rows() -> Vec<Value> {
        vec![
            json!({"role": "user", "id": 1, "content": "goal"}),
            json!({"role": "assistant", "id": 2, "content": "created agent a1b2c3d4e5f6"}),
            json!({"role": "assistant", "id": 3, "content": "started task 0badcafe1234"}),
            json!({"role": "assistant", "id": 4, "content": "wrote out/result.md"}),
        ]
    }

    #[tokio::test]
    async fn a_state_retry_that_overflows_leaves_the_acceptable_summary() {
        let big = format!("T\n\nSTATE: a1b2c3d4e5f6\n{}", "word ".repeat(5000));
        let p = Scripted::new(&["T\n\nDONE: all\nSTATE: none", &big, &big, &big], 0);
        let dp = Pass::for_test(p.clone());
        let (_, body, degraded) = summarize(&dp, &working_rows(), &[1, 2, 3], None)
            .await
            .unwrap();
        assert!(!degraded);
        assert!(body.contains("STATE: none"), "{body}");
        assert_eq!(
            p.asked.lock().unwrap().len(),
            2,
            "the overflow ends the retries"
        );
    }

    #[test]
    fn bare_numbers_and_words_are_not_state_ids() {
        let rows = vec![
            json!({"role": "assistant", "id": 1, "content": "at 1700000000 the defaced page, id a1b2c3d4e5f6"}),
        ];
        assert_eq!(
            dropped_state(&rows, &[0], "ai", ""),
            vec!["a1b2c3d4e5f6".to_string()]
        );
    }

    /// A word with an extension is no path: only a name with a directory in it is
    /// demanded in STATE.
    #[test]
    fn words_with_an_extension_are_not_state_paths() {
        let rows = vec![
            json!({"role": "assistant", "id": 1, "content": "built on Node.js and Next.js, wrote out/result.md"}),
        ];
        assert_eq!(
            dropped_state(&rows, &[0], "ai", ""),
            vec!["out/result.md".to_string()]
        );
    }

    /// An id and a path in the middle of a long row are shown to the summariser like the
    /// rest of it (#1401): a summary that leaves them out is asked again, naming them.
    #[tokio::test]
    async fn state_items_in_the_middle_of_a_long_row_are_asked_for() {
        let pad = "word ".repeat(6000);
        let rows = vec![
            json!({"role": "user", "id": 1, "content": "goal"}),
            json!({"role": "assistant", "id": 2, "content": format!("{pad} started task 0badcafe1234, wrote out/hidden.md {pad}")}),
        ];
        let full = "T\n\nSTATE: task 0badcafe1234 open, out/hidden.md";
        let p = Scripted::new(&["T\n\nDONE: all\nSTATE: none", full], 0);
        let dp = Pass::for_test(p.clone());
        summarize(&dp, &rows, &[0, 1], None).await.unwrap();
        let asked = p.asked.lock().unwrap();
        assert_eq!(asked.len(), 2, "one re-summarise");
        assert!(
            asked[1].1.contains("0badcafe1234") && asked[1].1.contains("out/hidden.md"),
            "{}",
            asked[1].1
        );
    }

    #[tokio::test]
    async fn a_summary_that_drops_state_items_is_asked_again() {
        let full = "STATE: agent a1b2c3d4e5f6 (row 2), task 0badcafe1234 open (row 3), out/result.md (row 4)";
        let p = Scripted::new(&["T\n\nDONE: all\nSTATE: none", full], 0);
        let dp = Pass::for_test(p.clone());
        let (_, body, _) = summarize(&dp, &working_rows(), &[1, 2, 3], None)
            .await
            .unwrap();
        assert!(
            body.contains("a1b2c3d4e5f6") && body.contains("out/result.md"),
            "{body}"
        );
        let asked = p.asked.lock().unwrap();
        assert_eq!(asked.len(), 2, "one re-summarise");
        assert!(
            asked[1].1.contains("0badcafe1234") && asked[1].1.contains("out/result.md"),
            "{}",
            asked[1].1
        );
    }

    #[tokio::test]
    async fn a_summary_that_keeps_every_state_item_is_accepted() {
        let full = "T\n\nSTATE: agent a1b2c3d4e5f6 (row 2), task 0badcafe1234 open (row 3), out/result.md (row 4)";
        let p = Scripted::new(&[full], 0);
        let dp = Pass::for_test(p.clone());
        summarize(&dp, &working_rows(), &[1, 2, 3], None)
            .await
            .unwrap();
        assert_eq!(p.asked.lock().unwrap().len(), 1);
    }

    /// A path at the start of a line is the path itself (#1319): the line break before it is
    /// no part of it, so a summary that names it is taken at once.
    #[tokio::test]
    async fn a_path_that_opens_a_line_is_read_as_it_is() {
        let rows = vec![
            json!({"role": "assistant", "id": 1, "content": "diff --stat:\nsrc/a.rs\n\tout/result.md"}),
            json!({"role": "user", "id": 2, "content": format!(
                "[reply to 7 · sh run]\n{}",
                crate::tool_parse::render_reply(&json!({
                    "stdout": "diff --stat:\nsrc/b.rs\n\tout/b.md",
                    "log": json!({"line": "read\nnotes/c.md"}).to_string(),
                })),
            )}),
            json!({"role": "assistant", "id": 3, "content": crate::tests::call_text(
                "send",
                json!({"target_id": "files", "payload": {"type": "write", "data": "see\ndocs/d.md"}})
                    .as_object()
                    .unwrap(),
            )}),
        ];
        let named = "src/a.rs, out/result.md, src/b.rs, out/b.md, notes/c.md, docs/d.md";
        let p = Scripted::new(&[&format!("T\n\nSTATE: {named}")], 0);
        let dp = Pass::for_test(p.clone());
        summarize(&dp, &rows, &[0, 1, 2], None).await.unwrap();
        let asked = p.asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "asked for a false path: {asked:?}");
        let mut files: Vec<&str> = named.split(", ").collect();
        files.sort_unstable();
        assert_eq!(
            mechanical_index(&rows, &[0, 1, 2]),
            format!("INDEX (mechanical):\nfiles: {}", files.join(", "))
        );
    }

    /// The ids of agents and tasks as the kernel mints them and the chat names them (#1319):
    /// one the summary drops is asked for, and the index names it.
    #[tokio::test]
    async fn an_agent_and_a_task_the_summary_drops_are_asked_for() {
        let call = crate::tests::call_text(
            "send",
            json!({"target_id": "helper_0d4e5f", "payload": {"type": "reflect"}})
                .as_object()
                .unwrap(),
        );
        let rows = vec![
            json!({"role": "user", "id": 1, "content": "[reply to 7 · kernel create_agent]\n{\"id\":\"worker_1a2b3c\",\"handler_module\":\"w.tools\"}"}),
            json!({"role": "user", "id": 2, "content": "[reply to 8 · tasks add]\n{\"id\": \"fix-12\", \"state\": \"open\"}"}),
            json!({"role": "assistant", "id": 3, "content": call}),
        ];
        let full = "T\n\nSTATE: worker_1a2b3c, helper_0d4e5f awaited, fix-12 open";
        let p = Scripted::new(&["T\n\nDONE: all\nSTATE: none", full], 0);
        let dp = Pass::for_test(p.clone());
        summarize(&dp, &rows, &[0, 1, 2], None).await.unwrap();
        let asked = p.asked.lock().unwrap();
        assert_eq!(asked.len(), 2, "one re-summarise");
        let index = mechanical_index(&rows, &[0, 1, 2]);
        for id in ["worker_1a2b3c", "helper_0d4e5f", "fix-12"] {
            assert!(asked[1].1.contains(id), "{id}: {}", asked[1].1);
            assert!(index.contains(id), "{id}: {index}");
        }
    }

    /// The chat's own id, which its calls to itself name, is no state to keep (#1319): a
    /// summary without it is taken at once.
    #[tokio::test]
    async fn the_chats_own_id_is_not_asked_for() {
        let p = Scripted::new(&["T\n\nSTATE: none"], 0);
        let mut dp = Pass::for_test(p.clone());
        dp.own = "ai_0d4e5f".to_string();
        let call = crate::tests::call_text(
            "send",
            json!({"target_id": dp.own, "payload": {"type": "context_status"}})
                .as_object()
                .unwrap(),
        );
        let rows = vec![json!({"role": "assistant", "id": 1, "content": call})];
        summarize(&dp, &rows, &[0], None).await.unwrap();
        assert_eq!(p.asked.lock().unwrap().len(), 1, "asked for its own id");
    }
}
