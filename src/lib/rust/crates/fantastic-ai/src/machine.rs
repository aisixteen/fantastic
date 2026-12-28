//! THE CONTEXT MACHINE'S RULES (#868, #916), in one module: what a stored row is to the
//! machine (row state: `NOT_ARRIVALS`, `PASS_ENDS`, `is_task_root`), which rows a view is made
//! of once the model corrected itself (`history_of`), which rows a fold may not span
//! (`is_boundary`), the order a view lists its rows in (recall order: `listed_entries`,
//! `render_history`, `standing`, `recalls_first`), what a compaction writes (`context_notice`,
//! `anchor_old_images`) and the form an image row takes in a request (`Form`, `fits`,
//! `render`). `assembly`, `life`, `retrieval` and `projection` call these rules; `assembly` and
//! `retrieval` re-export what they exported before.

use crate::dialect::{Dialect, What};
use crate::folds::{row_content, row_id};
use crate::images::{parts_of, tokens, Limits};
use crate::route::header::reply;
use crate::row::{values, AsRow, Row};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

// ─── recall order: the rows a view lists, in the order a request carries them ─────────

/// One entry of the persisted view array, resolved against the store: the row's
/// index and the resolution it is shown at.
pub struct ViewEntry {
    /// Index of the row in the store.
    pub idx: usize,
    /// The resolution the row is shown at.
    pub res: String,
}

/// One message of the history part of the model view: the store row's index, the
/// resolution it is shown at, and the message the provider receives for it.
pub struct Rendered {
    /// Index of the row in the store.
    pub idx: usize,
    /// The resolution the row is shown at.
    pub res: String,
    /// The message the provider receives for the row.
    pub msg: Value,
}

/// The persisted view array's entries that name a row the store still has, in
/// array order. `None` when there is no usable array: none, an empty one, or a
/// stale one that names a row the store no longer has.
pub fn listed_entries<R: AsRow>(
    store: &[R],
    view: Option<&Map<String, Value>>,
) -> Option<Vec<ViewEntry>> {
    let idx: HashMap<i64, usize> = values(store)
        .enumerate()
        .filter_map(|(i, r)| r.get("id").and_then(Value::as_i64).map(|id| (id, i)))
        .collect();
    let ids = view?.get("ids")?.as_array()?;
    let mut out = Vec::with_capacity(ids.len());
    for e in ids {
        let id = e.get("id")?.as_i64()?;
        // a stale array names a row this store no longer has
        let &idx = idx.get(&id)?;
        out.push(ViewEntry {
            idx,
            res: e
                .get("res")
                .and_then(Value::as_str)
                .unwrap_or("full")
                .to_string(),
        });
    }
    (!out.is_empty()).then_some(out)
}

/// The history part of the model view (no system block, no user message), as
/// `assemble_messages` sends it: the listed entries each at its recorded
/// resolution, then every row after the newest of them as stored; with no listed
/// array, the whole store as stored. Shared with `context_fold`, which persists
/// exactly what this renders. A `context_clear` starts a new thread, and the old
/// rows leave the view with it.
pub fn render_history<R: AsRow>(store: &[R], listed: Option<&[ViewEntry]>) -> Vec<Rendered> {
    let Some(entries) = listed else {
        return rows_from(store, 0);
    };
    let mut out: Vec<Rendered> = entries
        .iter()
        .map(|e| Rendered {
            idx: e.idx,
            res: e.res.clone(),
            msg: crate::view::apply_res(&store[e.idx].shown(), &e.res),
        })
        .collect();
    // THE NEWEST ROW THE VIEW KEPT is the newest of the ORIGINAL rows it lists: the notice, the
    // recall row and the fold rows a projection wrote were appended after everything stored then, so a
    // message stored while its summary was asked sits before them and is no row the view
    // dropped. Every row after that newest and not listed follows the listed ones.
    let view_made = |i: usize| {
        matches!(
            store[i].stored().get("kind").and_then(Value::as_str),
            Some("compaction" | "fold" | "recall")
        )
    };
    // a listed fold stands for its members: they are no rows the view dropped either
    let by_id: HashMap<i64, usize> = values(store)
        .enumerate()
        .filter_map(|(i, r)| r.get("id").and_then(Value::as_i64).map(|id| (id, i)))
        .collect();
    let members = entries
        .iter()
        .filter_map(|e| store[e.idx].stored().get("refs").and_then(Value::as_array))
        .flatten()
        .filter_map(|id| by_id.get(&id.as_i64()?).copied());
    let newest = entries
        .iter()
        .filter(|e| !view_made(e.idx))
        .map(|e| e.idx)
        .chain(members)
        .max()
        .or_else(|| entries.iter().map(|e| e.idx).max())
        .unwrap_or(0);
    let listed: std::collections::HashSet<usize> = entries.iter().map(|e| e.idx).collect();
    out.extend(
        rows_from(store, newest + 1)
            .into_iter()
            .filter(|r| !listed.contains(&r.idx)),
    );
    out
}

/// The rows of `store` from `from` on, each with its store index, as stored.
fn rows_from<R: AsRow>(store: &[R], from: usize) -> Vec<Rendered> {
    store
        .iter()
        .enumerate()
        .skip(from)
        .map(|(idx, row)| Rendered {
            idx,
            res: crate::view::res_of(row.stored()).to_string(),
            msg: row.shown().into_owned(),
        })
        .collect()
}

// ─── row state: what a stored row is to the machine ──────────────────────────────────

/// The kinds of a stored user row that are not a message to read: a late reply, the
/// harness's own records of a pass that ended, the pause rows, a fold's summary and a
/// recall's rebuilt context (the agent's own memory work).
pub(crate) const NOT_ARRIVALS: [&str; 7] = [
    "late",
    "withdrawn",
    "held",
    "pause",
    "resume",
    "fold",
    "recall",
];
/// The kinds of a user row that close a pass: the pass that read the rows before it
/// ended there.
pub(crate) const PASS_ENDS: [&str; 2] = ["error", "stopped"];

/// A task root: a user message with no parent, of plain kind (none, `""` or `"user"`),
/// that is not a reply. A person or a peer sent it, and it sets or changes the task.
pub(crate) fn is_task_root(r: &Value) -> bool {
    r.get("role").and_then(Value::as_str) == Some("user")
        && r.get("parent").is_none_or(Value::is_null)
        // `r.get("kind") in (None, "", "user")` — EXACTLY those three.
        && match r.get("kind") {
            None | Some(Value::Null) => true,
            Some(Value::String(k)) => k.is_empty() || k == "user",
            Some(_) => false,
        }
        && reply(crate::grammar::Grammar::shipped(), row_content(r)).is_none()
}

// ─── corrected answers: the rows a view is made of ───────────────────────────────────

/// The record field that turns [`without_corrected`] on.
const DROP_CORRECTED: &str = "drop_corrected";

/// THE HISTORY A VIEW IS MADE OF: the chat's stored `rows` and its stored view, as every reader
/// of the view takes them. On a record with `drop_corrected` the corrected answers are out of
/// both ([`without_corrected`], #1333).
pub(crate) fn history_of(
    rows: Vec<Row>,
    agent: &fantastic_kernel::AgentId,
    kernel: &fantastic_kernel::Kernel,
) -> (Vec<Row>, Option<Map<String, Value>>) {
    let view = crate::memory::cached_view(agent, kernel);
    let meta = crate::helpers::agent_meta(agent, kernel);
    if meta.get(DROP_CORRECTED).and_then(Value::as_bool) != Some(true) {
        return (rows, view);
    }
    let (rows, gone) = without_corrected(rows, crate::model_format::dialect_of(agent, kernel));
    let view = view.map(|mut v| {
        // a view written before the correction lists them: it is not stale
        if let Some(ids) = v.get_mut("ids").and_then(Value::as_array_mut) {
            ids.retain(|e| row_id(e).is_none_or(|id| !gone.contains(&id)));
        }
        v
    });
    (rows, view)
}

/// THE CORRECTED ANSWERS LEAVE THE VIEW (#1333): `rows` without the wrong answers and the notes
/// that asked again (`kind: attempt`) stored before the newest right answer, and the ids that
/// left. What a wrong answer SAID stays, on top of the answer after it, as if that answer had
/// said it: a report written with no call is one, and it is never written again. A pure
/// function of the rows, so a restart shows the same view.
///
/// A RIGHT ANSWER is an accepted answer row, with or without a call (#1359: an answer with no
/// call ends the work). A `stop` alone (the harness writes one when it gives up), a cut answer
/// and what a stopped pass had said are none: what is not corrected stays as it is.
///
/// THE CACHE: a pass's wrong answers end its requests, so without them the next request begins
/// with the pass's first one, byte for byte, which the server has cached.
pub(crate) fn without_corrected(rows: Vec<Row>, d: &Dialect) -> (Vec<Row>, HashSet<i64>) {
    let wrong = |r: &Value| r.get("kind").and_then(Value::as_str) == Some("attempt");
    let answer = |r: &Value| r.get("role").and_then(Value::as_str) == Some("assistant");
    let g = crate::grammar::Grammar::shipped();
    let calls = |text: &str| -> Vec<(String, Map<String, Value>)> {
        let of = crate::tool_parse::calls_of(g, text).into_iter();
        of.map(|c| (c.name, c.arguments)).collect()
    };
    // what a stopped pass had said stands before its `stopped` notice
    let stopped = |i: usize| {
        let next = rows.get(i + 1).and_then(|n| n.get("kind"));
        next.and_then(Value::as_str) == Some("stopped")
    };
    let right = (0..rows.len()).rev().find(|&i| {
        let r = &rows[i];
        let text = row_content(r);
        let calls = calls(text);
        answer(r)
            && !wrong(r)
            && if calls.is_empty() {
                !crate::stream_parts::is_cut(text) && !stopped(i)
            } else {
                calls.iter().any(|(name, _)| name != g.tool("stop"))
            }
    });
    let mut gone: HashSet<i64> = HashSet::new();
    let mut out: Vec<Row> = Vec::with_capacity(rows.len());
    // the newest wrong answer that said something, and what it and the ones before it said
    let mut said: Option<(Row, String)> = None;
    let mut rest = rows.into_iter().enumerate().peekable();
    while let Some((i, mut r)) = rest.next() {
        if right.is_some_and(|n| i < n) && wrong(&r) {
            gone.extend(row_id(&r));
            let note = rest.peek().map_or("", |(_, n)| row_content(n));
            let words = if answer(&r) {
                words_of(d, row_content(&r), note).to_string()
            } else {
                String::new()
            };
            if !words.is_empty() {
                let all = match said.take() {
                    Some((_, before)) if before.contains(&words) => before,
                    Some((_, before)) if !words.contains(&before) => {
                        format!("{before}\n\n{words}")
                    }
                    _ => words,
                };
                said = Some((r, all));
            }
            continue;
        }
        if let Some((mut from, words)) = said.take() {
            let text = row_content(&r);
            let whole = format!("{words}\n\n{text}");
            if answer(&r) && text.contains(&words) {
                // said again: it stands there already
            } else if answer(&r) && calls(&whole) == calls(text) {
                r.set("content", Value::from(whole));
            } else {
                // no answer follows (the pass failed), or the words would hide its calls: they
                // stay the row they were
                gone.retain(|id| row_id(&from) != Some(*id));
                from.set("content", Value::from(words));
                out.push(from);
            }
        }
        out.push(r);
    }
    (out, gone)
}

/// What the wrong answer `text` said before its first call, in the call form it was written in
/// (markup that touches the call is the call's); nothing when `note`, the one that asked again,
/// is the one on an answer that repeated itself.
fn words_of<'t>(d: &Dialect, text: &'t str, note: &str) -> &'t str {
    let looped = crate::model_format::texts::REPEAT_NOTICE
        .split_once('{')
        .is_some_and(|(head, _)| note.starts_with(head));
    if looped {
        return "";
    }
    let call = d.read(text).into_iter().find(|p| p.what != What::Text);
    let Some(call) = call else { return text.trim() };
    let said = &text[..call.start];
    let touching = said.trim_end_matches(|c: char| !c.is_whitespace()).len();
    let end = said[touching..]
        .find('<')
        .map_or(said.len(), |i| touching + i);
    said[..end].trim()
}

// ─── fold: the rows a span may not cross ───────────────────────────────────────────

/// A fold or a clear: the rows a span may not cross.
pub(crate) fn is_boundary(row: &Value) -> bool {
    crate::folds::is_fold(row) || row.get("kind").and_then(Value::as_str) == Some("clear")
}

// ─── recall order: the standing rows and the recall rows first ─────────────────────

/// The share of the recall's target that the standing rows may take before the
/// newest-first fill (#218).
pub(crate) const PIN_SHARE: f64 = 0.5;

fn push_new(out: &mut Vec<usize>, i: usize) {
    if i != 0 && !out.contains(&i) {
        out.push(i);
    }
}

/// The rows of a rebuilt view kept before anything else (#218), in priority order,
/// unique, never `0` (the goal message is always kept): the FIRST task root (the message
/// that set this thread's task), the LAST task root (the live one), the newest fold,
/// then every other task root, newest first.
pub(crate) fn standing<R: AsRow>(view: &[R]) -> Vec<usize> {
    let roots: Vec<usize> = (1..view.len())
        .filter(|&i| is_task_root(view[i].stored()))
        .collect();
    let mut out = Vec::new();
    if let Some(&first) = roots.first() {
        push_new(&mut out, first);
    }
    if let Some(&last) = roots.last() {
        push_new(&mut out, last);
    }
    if let Some(i) = (1..view.len())
        .rev()
        .find(|&i| crate::folds::is_fold(view[i].stored()))
    {
        push_new(&mut out, i);
    }
    for &i in roots.iter().rev() {
        push_new(&mut out, i);
    }
    out
}

/// THE RECALL ROWS COME FIRST in the span of messages between two answers (#868, owner
/// 2026-12-07: the order is written once, here, never re-sorted per request): a `recall`
/// row is stored after the messages its pass reads, and the view lists it before them, so a
/// request ends with the messages and its prefix stays the same from pass to pass.
pub(crate) fn recalls_first(rows: Vec<Row>) -> Vec<Row> {
    let is_recall = |r: &Value| r.get("kind").and_then(Value::as_str) == Some("recall");
    let mut out = Vec::with_capacity(rows.len());
    let mut span: Vec<Row> = Vec::new();
    let flush = |span: &mut Vec<Row>, out: &mut Vec<Row>| {
        let (recalls, rest): (Vec<Row>, Vec<Row>) =
            std::mem::take(span).into_iter().partition(|r| is_recall(r));
        out.extend(recalls);
        out.extend(rest);
    };
    for r in rows {
        if r.get("role").and_then(Value::as_str) == Some("assistant") {
            flush(&mut span, &mut out);
            out.push(r);
        } else {
            span.push(r);
        }
    }
    flush(&mut span, &mut out);
    out
}

// ─── compaction: what a compaction writes ─────────────────────────────────────────────

/// The ONE canonical inbound context-notice — composed at the SEAM from a
/// strategy's projection artifact. A `role:user` message (the role every backend
/// reliably attends to). Carries the protocol affordances: `recall` to page
/// dropped messages back, and persist-to-memory. Model view ONLY — never the store.
pub fn context_notice(
    strategy: &str,
    summary: Option<&str>,
    omitted_marker: bool,
    dropped_n: usize,
    stripped: usize,
    stripped_bytes: i64,
) -> Value {
    // its words are the type's (`res/texts/notice_tail.txt`, `res/shared/notice_*.txt`),
    // written by the map: the default type's bytes are fixed
    crate::model_format::map::with_pieces(
        json!({"role": "user"}),
        &[crate::model_format::map::Piece::Notice {
            strategy: strategy.to_string(),
            dropped: dropped_n,
            summary: summary.map(str::to_string),
            omitted: omitted_marker,
            stripped,
            stripped_bytes,
        }],
    )
}

/// THE OLDER IMAGES BECOME PLACEHOLDERS: every image row up to the last answer is shown as
/// its anchor; the rows after it (the messages this pass reads, the new image among them)
/// stay whole.
pub(crate) fn anchor_old_images(body: &mut [Value]) {
    let Some(last_answer) = body
        .iter()
        .rposition(|m| m.get("role").and_then(Value::as_str) == Some("assistant"))
    else {
        return;
    };
    for m in body.iter_mut().take(last_answer) {
        if m.get("images").is_none() {
            continue;
        }
        let info = m
            .get("image_info")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let id = m.get("id").and_then(Value::as_i64);
        let mut anchored = render(m.take(), &info, id, Form::Anchor);
        anchored["form"] = json!(Form::Anchor.name());
        *m = anchored;
    }
}

// ─── image forms: the form an image row takes in a request ─────────────────────────

/// How an image part shows in a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// The image itself, in every request, until a compaction makes the row a placeholder.
    Image,
    /// A line naming the image, once a compaction made its row a placeholder: a `recall` of
    /// it brings the image back in a new reply row.
    Anchor,
    /// A line standing in for an image the model cannot be shown.
    Alt,
}

impl Form {
    /// The `form` of the request's `attributes.parts` entry.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Anchor => "image_anchor",
            Self::Alt => "image_alt",
        }
    }
}

/// Whether one image part is inside the limits of the model.
pub(crate) fn fits(part: &Value, limits: Limits) -> bool {
    let n = |k: &str| part.get(k).and_then(Value::as_i64).unwrap_or(0);
    n("bytes") <= limits.max_bytes && n("width") * n("height") <= limits.max_pixels
}

/// The name an image goes by in a line: the one its row's `attributes.image` keeps, else its ref.
fn name_of(part: &Value, info: &[Value]) -> String {
    let image_ref = part.get("ref");
    info.iter()
        .find(|i| i.get("ref") == image_ref)
        .and_then(|i| i.get("name"))
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| image_ref.map(|r| r.as_str().map_or_else(|| r.to_string(), String::from)))
        .unwrap_or_default()
}

/// `message` as the request carries it in `form`: `Image` keeps the parts on
/// the message (the provider remaps them to its wire), `Anchor` and `Alt` leave a
/// [`Piece::Image`] per image after its text (the type's line for it is written by the
/// map). The form is noted on the message as `image_form`, for the request's
/// `attributes.parts`.
pub(crate) fn render(mut message: Value, info: &[Value], row_id: Option<i64>, form: Form) -> Value {
    use crate::model_format::map::{pieces_of, with_pieces, ImageForm, Piece};
    let parts = parts_of(&message).cloned().unwrap_or_default();
    let shown = match form {
        Form::Anchor => Some(ImageForm::Anchor),
        Form::Alt => Some(ImageForm::Alt),
        Form::Image => None,
    };
    if let Some(how) = shown {
        let mut pieces = pieces_of(&message);
        pieces.extend(parts.iter().map(|p| {
            let n = |k: &str| p.get(k).and_then(Value::as_u64).unwrap_or(0);
            Piece::Image {
                form: how,
                id: row_id,
                name: name_of(p, info),
                width: n("width"),
                height: n("height"),
                media_type: p
                    .get("media_type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                tokens: tokens(n("width") as u32, n("height") as u32),
            }
        }));
        if let Some(m) = message.as_object_mut() {
            m.remove("images");
        }
        message = with_pieces(message, &pieces);
    }
    if let Some(m) = message.as_object_mut() {
        m.insert("image_form".into(), json!(form.name()));
        // the whole image keeps what names it, for the compaction that makes it a placeholder
        // from the message in flight (same bytes as a later request's, #868)
        if form == Form::Image {
            m.insert("image_info".into(), Value::Array(info.to_vec()));
        } else {
            m.remove("image_info");
        }
    }
    message
}
