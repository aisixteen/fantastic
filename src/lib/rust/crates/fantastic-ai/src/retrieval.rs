//! Retrieval: FIND the line anywhere in memory (`grep`), start a new thread
//! (`context_clear`), and rebuild the agent's VIEW from its store
//! (`context_recall`).
//!
//! A reply too large to inline is held IN RAM under its pid for this run only and
//! the model is handed a digest + its `origin` line; grep reaches the body while
//! it is held, and the store (every row ever written, behind every clear, inside
//! every fold) plus every granted scope always. There is no `pull`: after a
//! restart the model re-reads from the origin line.
//!

use crate::assembly::system_content;
use crate::constants::{BUDGET_FLOOR, NOTICE_ENVELOPE_RESERVE};
use crate::context::{
    budget as agent_budget, estimate_one, fit_reply, inline_cap, recent_n as cfg_recent_n,
};
use crate::events::to_caller;
use crate::folds::member_anchor;
use crate::folds::{expand_ids, quoted_title, render as fold_render, row_content, row_id};
use crate::grammar::Grammar;
use crate::helpers::{agent_meta, now_secs};
use crate::machine::{
    is_boundary, is_task_root, listed_entries, recalls_first, render_history, standing, PIN_SHARE,
};
use crate::model_format::pass::{Pass, Pending};
use crate::route::header::{blocks as reply_blocks, reply};
use crate::row::{AsRow, Row};
use crate::strategies::fold::{fold_down, fold_row, summarize_span, summary_title};
use crate::strategies::ProjectionCtx;
use crate::view::{apply_res, res_of};
use fantastic_bundle::{py_split_whitespace, py_splitlines, py_strip};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A message id from a JSON number: a positive integer, nothing else.
#[must_use]
pub fn as_id(x: &Value) -> Option<i64> {
    match x {
        Value::Number(n) if !n.is_f64() => n.as_i64().filter(|&i| i > 0),
        _ => None,
    }
}

/// `grep`: find the LINE that mentions something ANYWHERE in memory — every row
/// this agent ever wrote or received (behind every clear, inside every fold), the
/// thinking its answers kept, and the reply bodies still held in memory this run.
/// The `grep` verb.
///
/// args: `query` (req — case-insensitive substring), `ids?` (row ids / pids / fold
/// ids to search; a fold id searches its members), `limit?`, `width?` (chars of
/// each matched line, from its start; default 200). Returns `{matches:[{id, line,
/// kind, role?, ts?, from?, verb?, text}], total, truncated}`.
///
/// EVERY HIT NAMES ITS SOURCE (#816), so a model tells its own past thinking from a
/// reply or a fact: `kind` is `thinking` (a line of an answer's kept thinking),
/// `answer` (an assistant row's text), `reply` (a reply block, or a held body:
/// `from` the agent that replied, `verb` its verb), `fold` (a fold or clear row),
/// `trace` or `message` (any other row; `from` its sender when that is not this
/// agent). `id` is the row (a held body's pid), `line` the line in it, `role` and
/// `ts` (epoch seconds) the row's. Nothing is filtered: NEWEST FIRST, held bodies
/// before rows, a row's lines in order.
///
/// `model_window` is the backend's own window
/// ([`crate::agent_loop::BackendConfig::model_window`]) — the inline cap a page
/// is measured against.
pub(crate) async fn grep(
    agent_id: &AgentId,
    args: crate::declared::Grep,
    kernel: &Arc<Kernel>,
    model_window: i64,
    settle: crate::steps::Settle,
) {
    // THE LABELS ARE THE ROWS': the whole store is read first (a step, #795) — the
    // roles, stamps, reply tags and kept thinking, and the folds an `ids` descends
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::rows(
        agent_id,
        kernel,
        json!({"type": "read"}),
        (args, settle),
        move |(args, settle), r| async move {
            match r {
                Ok(rows) => {
                    let rows = rows.into_iter().map(Row::from).collect();
                    search(&me, &k, args, model_window, rows, settle).await;
                }
                Err(e) => settle.with(Err::<Value, _>(e)),
            }
        },
    )
    .await;
}

/// What a grep has found so far: each line once, its address the first occurrence's.
struct Found {
    matches: Vec<Value>,
    total: usize,
    seen: HashSet<String>,
    limit: usize,
    width: usize,
}

impl Found {
    /// IDENTICAL LINES ONCE. A task the human repeats per delivery can match dozens of
    /// times in one run and push the one body hit past the inline cap. The first
    /// occurrence (in the reply's order) keeps its address and labels.
    fn take(&mut self, rid: Value, n: Value, labels: Map<String, Value>, line: &str) {
        let key = py_split_whitespace(line).join(" ");
        if !self.seen.insert(key) {
            return;
        }
        self.total += 1;
        if self.matches.len() < self.limit {
            let cut: String = py_strip(line).chars().take(self.width).collect();
            let mut m = Map::new();
            m.insert("id".to_string(), rid);
            m.insert("line".to_string(), n);
            m.extend(labels);
            m.insert("text".to_string(), json!(cut));
            self.matches.push(Value::Object(m));
        }
    }
}

/// A row's text as the store searches it (title line, then content), when its
/// content is text.
fn searched_text(row: &Value) -> Option<String> {
    let content = row.get("content").and_then(Value::as_str)?;
    Some(match row.get("title").and_then(Value::as_str) {
        Some(t) if !t.is_empty() => format!("{t}\n{content}"),
        _ => content.to_string(),
    })
}

/// THE LINES A REPLY IS SEARCHED BY: a reply body is JSON, one compact line in the store,
/// so its text (a file's lines) sits escaped in one. The lines of a JSON body are the lines
/// of its string values, in order (a number or a boolean is a line of its own), so a hit
/// is a REAL line of the text a tool returned. `None`: the body is not JSON.
fn decoded_lines(body: &str) -> Option<Vec<String>> {
    fn flatten(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.extend(py_splitlines(s).into_iter().map(str::to_string)),
            Value::Object(m) => m.values().for_each(|x| flatten(x, out)),
            Value::Array(a) => a.iter().for_each(|x| flatten(x, out)),
            Value::Null => {}
            other => out.push(other.to_string()),
        }
    }
    let v: Value = serde_json::from_str(body.trim()).ok()?;
    if !matches!(v, Value::Object(_) | Value::Array(_)) {
        return None;
    }
    let mut out = Vec::new();
    flatten(&v, &mut out);
    Some(out)
}

/// The lines of a held body: decoded when it is JSON, its own lines otherwise.
fn body_lines(text: &str) -> Vec<String> {
    decoded_lines(text).unwrap_or_else(|| {
        py_splitlines(text)
            .into_iter()
            .map(str::to_string)
            .collect()
    })
}

/// The lines an answer is searched by when it holds a call: its prose, and each value of a
/// call as the lines it is, never the JSON the row stores. `None`: it holds no call.
fn call_row_lines(row: &Value) -> Option<Vec<String>> {
    use crate::dialect::Seg;
    if row.get("role").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    let text = searched_text(row)?;
    let segs = crate::dialect::split(Grammar::shipped(), &text);
    if !segs.iter().any(|s| matches!(s, Seg::Calls(..))) {
        return None;
    }
    let mut out = Vec::new();
    for seg in segs {
        match seg {
            Seg::Text(t) => out.extend(py_splitlines(t).into_iter().map(str::to_string)),
            Seg::Calls(calls, _) => out.extend(
                calls
                    .iter()
                    .filter_map(|c| decoded_lines(&c.arguments.to_string()))
                    .flatten(),
            ),
        }
    }
    Some(out)
}

/// The lines a row is searched by when it holds a reply with a JSON body: its title and
/// content lines, each reply body decoded ([`decoded_lines`]). `None`: no such reply, the
/// store's own line hits stand.
fn reply_row_lines(row: &Value, own: &AgentId) -> Option<Vec<String>> {
    // read only on a row the chat wrote: a person's typed `[reply to …]` is plain text (#1243)
    if row.get("role").and_then(Value::as_str) != Some("user")
        || !crate::row_attrs::chat_wrote(row, own.as_str())
    {
        return None;
    }
    let text = searched_text(row)?;
    let (mut out, mut any) = (Vec::new(), false);
    for block in reply_blocks(Grammar::shipped(), &text) {
        let body = reply(Grammar::shipped(), block)
            .and_then(|_| block.split_once('\n'))
            .and_then(|(head, body)| Some((head, decoded_lines(body)?)));
        match body {
            Some((head, lines)) => {
                any = true;
                out.push(head.to_string());
                out.extend(lines);
            }
            None => out.extend(py_splitlines(block).into_iter().map(str::to_string)),
        }
    }
    any.then_some(out)
}

/// The reply tag (`from`, `verb`) of the last tag line at or above line `n` (1-based) of
/// `lines`.
fn tag_in(lines: &[String], n: usize) -> Option<(String, String)> {
    lines
        .iter()
        .take(n)
        .rev()
        .find_map(|l| reply(Grammar::shipped(), l).map(|t| (t.target, t.verb)))
}

/// The reply tag (`from`, `verb`) line `n` (1-based) of a row falls under: the last
/// `[reply to …]` tag line at or above it.
fn tag_at(row: &Value, n: usize) -> Option<(String, String)> {
    let text = searched_text(row)?;
    let mut tag = None;
    for line in py_splitlines(&text).into_iter().take(n) {
        if let Some(t) = reply(Grammar::shipped(), line) {
            tag = Some((t.target, t.verb));
        }
    }
    tag
}

/// The labels of a hit in `row` (#816): `kind`, then `role`, `ts`, `from`, `verb` when
/// known. `thinking`: the line is in the row's kept thinking; `tag`: the reply
/// (`from`, `verb`) the line belongs to.
fn labels(
    row: Option<&Value>,
    me: &AgentId,
    thinking: bool,
    tag: Option<(String, String)>,
) -> Map<String, Value> {
    let role = row.and_then(|r| r.get("role")).and_then(Value::as_str);
    let rkind = row.and_then(|r| r.get("kind")).and_then(Value::as_str);
    let kind = if thinking {
        "thinking"
    } else if rkind == Some(crate::model_format::trace::KIND) {
        "trace"
    } else if matches!(rkind, Some("fold" | "clear")) {
        "fold"
    } else if role == Some("assistant") {
        "answer"
    } else if tag.is_some() {
        "reply"
    } else {
        "message"
    };
    let mut m = Map::new();
    m.insert("kind".to_string(), json!(kind));
    if let Some(r) = role {
        m.insert("role".to_string(), json!(r));
    }
    if let Some(ts) = row
        .and_then(|r| r.pointer("/attributes/ts"))
        .and_then(Value::as_f64)
    {
        m.insert("ts".to_string(), json!(ts.floor() as i64));
    }
    if kind == "reply" {
        if let Some((from, verb)) = tag {
            m.insert("from".to_string(), json!(from));
            m.insert("verb".to_string(), json!(verb));
        }
    } else if kind == "message" {
        // a message's sender, when it is not this agent
        if let Some(src) = row
            .and_then(|r| r.pointer("/attributes/source"))
            .and_then(Value::as_str)
            .filter(|s| *s != me.as_str())
        {
            m.insert("from".to_string(), json!(src));
        }
    }
    m
}

/// The grep over the bodies held this run, the kept thinking of `rows` (the whole
/// store), then the store's own `search` (a step); the hits labeled from `rows`.
async fn search(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    args: crate::declared::Grep,
    model_window: i64,
    rows: Vec<Row>,
    settle: crate::steps::Settle,
) {
    let q = args.query.to_lowercase();
    let limit = args.limit as usize;
    let width = args.width as usize;
    let ids: Option<Vec<i64>> = args.ids.clone();
    let found = Found {
        matches: Vec::new(),
        total: 0,
        seen: HashSet::new(),
        limit,
        width,
    };
    // A HELD BODY'S LABELS are its reply row's: the row whose block carries its pid
    let mut holder: HashMap<i64, (usize, String, String)> = HashMap::new();
    for (i, m) in rows.iter().enumerate() {
        if m.get("role").and_then(Value::as_str) != Some("user")
            || !crate::row_attrs::chat_wrote(m, agent_id.as_str())
        {
            continue;
        }
        let c = m.get("content").and_then(Value::as_str).unwrap_or("");
        for block in reply_blocks(Grammar::shipped(), c) {
            if let Some((p, t)) = reply(Grammar::shipped(), block).and_then(|t| Some((t.pid?, t))) {
                holder.insert(p, (i, t.target, t.verb));
            }
        }
    }
    let mut scope: Option<HashSet<i64>> = None;
    let mut in_reach: Option<HashSet<i64>> = None;
    if let Some(ids) = &ids {
        // A fold id is a DESCENT: its members are reply rows, and their bodies
        // hang off the pids on their tags (a descent that ignores them finds
        // nothing). An id that is itself a pid counts.
        let chat = crate::memory::chat_rows(rows.clone(), agent_id.as_str());
        let s: HashSet<i64> = expand_ids(&chat, ids).into_iter().collect();
        let mut reach: HashSet<i64> = ids.iter().copied().collect();
        reach.extend(s.iter().copied());
        for m in &chat {
            if !row_id(m).is_some_and(|i| s.contains(&i)) {
                continue;
            }
            if m.get("role").and_then(Value::as_str) != Some("user")
                || !crate::row_attrs::chat_wrote(m, agent_id.as_str())
            {
                continue;
            }
            let c = m.get("content").and_then(Value::as_str).unwrap_or("");
            for block in reply_blocks(Grammar::shipped(), c) {
                if let Some(p) = reply(Grammar::shipped(), block).and_then(|t| t.pid) {
                    reach.insert(p);
                }
            }
        }
        scope = Some(s);
        in_reach = Some(reach);
    }
    // BODIES FIRST: what a grep is for is the line inside a body never read
    // whole — rows that merely mention the query come after, so the content hit is
    // never the one the inline cap cuts. Bodies live in RAM for this run only; the
    // newest first.
    let mut hits: Vec<(Value, Value, Map<String, Value>, String)> = Vec::new();
    for (pid, text) in crate::memory::bodies(agent_id, kernel).iter().rev() {
        if in_reach.as_ref().is_some_and(|r| !r.contains(pid)) {
            continue;
        }
        let held = holder.get(pid);
        let mut lab = labels(
            held.map(|(i, _, _)| &*rows[*i]),
            agent_id,
            false,
            held.map(|(_, a, v)| (a.clone(), v.clone())),
        );
        // a body is a reply, its row read or not
        lab.insert("kind".to_string(), json!("reply"));
        for (n, line) in body_lines(text).into_iter().enumerate() {
            if line.to_lowercase().contains(&q) {
                hits.push((json!(pid), json!(n + 1), lab.clone(), line));
            }
        }
    }
    // A DROPPED BODY answers that it is gone and why, never an empty match.
    for pid in in_reach.iter().flatten().copied() {
        if crate::memory::dropped(agent_id, kernel, pid) {
            let text = crate::model_format::texts::BODY_GONE
                .replace("{pid}", &pid.to_string())
                .replace(
                    "{cap_mb}",
                    &(crate::memory::HELD_BODIES_CAP / (1024 * 1024)).to_string(),
                );
            let held = holder.get(&pid);
            let mut lab = labels(
                held.map(|(i, _, _)| &*rows[*i]),
                agent_id,
                false,
                held.map(|(_, a, v)| (a.clone(), v.clone())),
            );
            lab.insert("kind".to_string(), json!("reply"));
            hits.push((json!(pid), json!(0), lab, text));
        }
    }
    // THE KEPT THINKING of the answers in scope, by row (the store searches content)
    let pos: HashMap<i64, usize> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| row_id(r).map(|id| (id, i)))
        .collect();
    let mut thought: HashMap<usize, Vec<(usize, String)>> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        if r.get("role").and_then(Value::as_str) != Some("assistant")
            || scope
                .as_ref()
                .is_some_and(|s| !row_id(r).is_some_and(|id| s.contains(&id)))
        {
            continue;
        }
        let t = r.get("thinking").and_then(Value::as_str).unwrap_or("");
        for (n, line) in py_splitlines(t).into_iter().enumerate() {
            if line.to_lowercase().contains(&q) {
                thought
                    .entry(i)
                    .or_default()
                    .push((n + 1, line.to_string()));
            }
        }
    }
    // the rows of the scope that hold a reply with a JSON body: searched by decoded lines
    let decoded_rows: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            scope
                .as_ref()
                .is_none_or(|s| row_id(r).is_some_and(|id| s.contains(&id)))
                && reply_row_lines(r, agent_id).is_some()
        })
        .map(|(i, _)| i)
        .collect();
    // YOUR ROWS — the WHOLE conversation, searched by the store itself (a step).
    let mut req = Map::new();
    req.insert("type".to_string(), json!("search"));
    req.insert("query".to_string(), json!(q));
    req.insert("limit".to_string(), json!(1000));
    req.insert("width".to_string(), json!(width));
    if let Some(ids) = &ids {
        req.insert("ids".to_string(), json!(ids));
    }
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::store(
        agent_id,
        kernel,
        Value::Object(req),
        None,
        (found, hits, settle),
        move |(mut found, mut hits, settle), r| async move {
            let res = match r {
                Ok((res, _)) => res,
                Err(e) => return settle.with(Err::<Value, _>(e)),
            };
            // the store's hits grouped by row, each row's lines in order
            let mut by_row: HashMap<usize, Vec<(Value, Value, String)>> = HashMap::new();
            let mut loose: Vec<(Value, Value, String)> = Vec::new();
            for m in res
                .get("matches")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let text = m
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let rid = m.get("id").cloned().unwrap_or(Value::Null);
                let n = m.get("line").cloned().unwrap_or(json!(0));
                match rid.as_i64().and_then(|id| pos.get(&id)) {
                    Some(&i) => by_row.entry(i).or_default().push((rid, n, text)),
                    None => loose.push((rid, n, text)),
                }
            }
            // NEWEST ROW FIRST; in a row its thinking, then its text
            let mut order: Vec<usize> = by_row
                .keys()
                .chain(thought.keys())
                .chain(&decoded_rows)
                .copied()
                .collect();
            order.sort_unstable_by(|a, b| b.cmp(a));
            order.dedup();
            for i in order {
                let row: &Value = &rows[i];
                let rid = row.get("id").cloned().unwrap_or(Value::Null);
                for (n, line) in thought.remove(&i).unwrap_or_default() {
                    hits.push((
                        rid.clone(),
                        json!(n),
                        labels(Some(row), &me, true, None),
                        line,
                    ));
                }
                // a reply row with a JSON body is searched by its decoded lines, not the store's
                // (its escaped text is one line there)
                if let Some(lines) = reply_row_lines(row, &me).or_else(|| call_row_lines(row)) {
                    by_row.remove(&i);
                    for (n, line) in lines.iter().enumerate() {
                        if line.to_lowercase().contains(&q) {
                            let tag = tag_in(&lines, n + 1);
                            hits.push((
                                rid.clone(),
                                json!(n + 1),
                                labels(Some(row), &me, false, tag),
                                line.clone(),
                            ));
                        }
                    }
                    continue;
                }
                for (id, n, line) in by_row.remove(&i).unwrap_or_default() {
                    let tag = n.as_u64().and_then(|n| tag_at(row, n as usize));
                    hits.push((id, n, labels(Some(row), &me, false, tag), line));
                }
            }
            for (id, n, line) in loose {
                hits.push((id, n, labels(None, &me, false, None), line));
            }
            for (id, n, lab, line) in hits {
                found.take(id, n, lab, &line);
            }
            let (kept, cut) = fit_reply(
                &found.matches,
                Value::clone,
                inline_cap(&agent_meta(&me, &k), model_window),
                Some(found.limit as i64),
                crate::model_format::dialect_of(&me, &k),
                "grep",
            );
            let more = cut || found.total > kept.len();
            // KEY ORDER: matches, total, truncated, next.
            let mut out = Map::new();
            out.insert("matches".to_string(), json!(kept));
            out.insert("total".to_string(), json!(found.total));
            out.insert("truncated".to_string(), json!(more));
            if more {
                if let Some(last) = kept.last() {
                    out.insert(
                        "next".to_string(),
                        json!({"id": last.get("id"), "line": last.get("line")}),
                    );
                }
            }
            settle.with(Ok::<_, crate::memory::MemoryStoreError>(Value::Object(out)));
        },
    )
    .await;
}

fn recall_prompt() -> &'static str {
    crate::REFUSALS.text("recall.prompt")
}
/// What a recall prompt line shows in place of the id of a fold this recall made:
/// its provisional id (`-1`, `-2`, …) is never minted, so it is not shown.
fn new_fold_mark() -> &'static str {
    crate::REFUSALS.text("recall.new_fold")
}

/// A row id as a recall prompt line shows it: a minted id as is, a provisional
/// (fold made by this recall) as [`new_fold_mark`].
fn shown_id(id: i64) -> String {
    if id > 0 {
        id.to_string()
    } else {
        new_fold_mark().to_string()
    }
}

/// One plain completion, reasoning stripped. A TASK PASS (#766): the
/// prompt is rendered for the pass's model type, and the answer is never parsed; read
/// from the pass's book (#795), [`Pending`] until it came.
fn compose(pass: &Pass, prompt: &str) -> Result<String, Pending> {
    Ok(pass
        .task(&[json!({"role": "user", "content": prompt})], None)?
        .map_or_else(|_| String::new(), |done| done.text))
}

/// `context_clear`: a NEW THREAD on the same store — a CLEAR-FOLD: one row whose
/// members are every row since the previous clear (no summary), and the model's
/// view begins at its `[cleared <id> · N rows]` line. Nothing is deleted or
/// forgotten: grep, recall and `history {fold: <id>}` reach every member.
///
/// The pass in flight ends first, its rows with the old thread; what its calls bring is
/// `late` ([`crate::route::Born`]).
///
/// args: `why?` (a sentence, whitespace-collapsed and capped at 200). Returns
/// `{cleared, rows}`.
pub(crate) async fn context_clear(
    agent_id: &AgentId,
    why: Option<String>,
    kernel: &Arc<Kernel>,
    model_window: i64,
    settle: crate::steps::Settle,
) {
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::verbs::stop_by(
        agent_id,
        None,
        crate::verbs::stopper(),
        crate::life::supersede,
        kernel,
        settle,
        move |settle, _| async move { new_thread(&me, why, &k, model_window, settle).await },
    )
    .await;
}

/// [`context_clear`] once no pass runs: the clear row and the emptied view.
async fn new_thread(
    agent_id: &AgentId,
    why: Option<String>,
    kernel: &Arc<Kernel>,
    model_window: i64,
    settle: crate::steps::Settle,
) {
    // the head (a step), the clear row and the emptied view (one append each, steps)
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::head(
        agent_id,
        kernel,
        (why, settle),
        move |(why, settle), head| async move {
            let setup = crate::setup::cleared(&me, &k);
            let (members, paused): (Vec<i64>, _) = match head {
                Ok(h) => (
                    h.iter()
                        .filter(|r| {
                            !r.get("kind")
                                .and_then(Value::as_str)
                                .is_some_and(|k| crate::memory::BOOKKEEPING.contains(&k))
                        })
                        .filter_map(|r| r.get("id").and_then(Value::as_i64))
                        .collect(),
                    crate::pause::held(&k, &me).then(|| crate::pause::again(&h)),
                ),
                Err(e) => {
                    // no new thread: what the ended pass left unread is still to be read
                    crate::life::wake(&k, &me);
                    return settle.with(Err::<Value, _>(e));
                }
            };
            let why: String = py_split_whitespace(why.as_deref().unwrap_or(""))
                .join(" ")
                .chars()
                .take(200)
                .collect();
            let rid = k.mint_id();
            let row = json!({
                "role": "user",
                "id": rid,
                "parent": Value::Null,
                "kind": "clear",
                "refs": members,
                "title": if why.is_empty() { "cleared" } else { why.as_str() },
                "content": crate::REFUSALS.render(
                    "recall.cleared",
                    &[
                        ("rid", &rid.to_string()),
                        ("count", &members.len().to_string()),
                        (
                            "why",
                            &if why.is_empty() { String::new() } else { format!(" {why}") },
                        ),
                    ],
                ),
            });
            let (me2, k2) = (me.clone(), Arc::clone(&k));
            let rows: Vec<Value> = std::iter::once(row).chain(paused).chain(setup.clone()).collect();
            crate::steps::append(&me, &k, &rows, settle, move |settle, r| async move {
                if let Err(e) = r {
                    crate::life::wake(&k2, &me2);
                    return settle.with(Err::<Value, _>(e));
                }
                // A NEW THREAD: what the old one left ends with it, the jobs its calls started
                // included (#961)
                if let Some(old) = crate::life::new_thread(&k2, &me2) {
                    crate::verbs::end_request(&old, &k2).await;
                    crate::life::wake(&k2, &me2);
                }
                // The persisted view names rows behind the clear — empty it, so the view is the
                // store from the clear on. RAM is scratch; the store is never cleared.
                let budget = agent_budget(&agent_meta(&me2, &k2), model_window);
                let (me3, k3) = (me2.clone(), Arc::clone(&k2));
                crate::steps::save_view(
                    &me2,
                    &k2,
                    &[],
                    &[],
                    budget,
                    "cleared",
                    settle,
                    move |settle, r| async move {
                        if let Err(e) = r {
                            return settle.with(Err::<Value, _>(e));
                        }
                        crate::pause::changed_outside_a_pass(&me3, &k3).await;
                        let st = crate::state::state_for(&k3, &me3);
                        *st.projection.lock().expect("projection poisoned") = None;
                        *st.compaction_mark.lock().expect("mark poisoned") = None;
                        crate::strategies::strip::forget(&k3, me3.as_str());
                        *st.folds_since.lock().expect("folds_since poisoned") = 0;
                        *st.recall_due.lock().expect("recall_due poisoned") = false;
                        *st.view_source.lock().expect("view_source poisoned") = None;
                        crate::setup::again(&me3, &k3, setup).await;
                        settle.with(Ok::<_, crate::memory::MemoryStoreError>(
                            json!({"cleared": rid, "rows": members.len()}),
                        ));
                    },
                )
                .await;
            })
            .await;
        },
    )
    .await;
}

/// The persisted view entry for a row the view keeps: its id and resolution, and
/// its body when a trimmer changed it, so the next pass renders the same message
/// the model saw before the fold.
pub(crate) fn kept_entry(row: &Row, msg: &Value, res: &str) -> Value {
    let mut e = json!({"id": row_id(row), "res": res});
    if msg != &apply_res(&row.shown(), res) {
        e["content"] = msg["content"].clone();
    }
    e
}

/// The refusal of a `verb` that rewrites the view while a pass runs: a pass in flight reads
/// the view, it must not move under it.
pub(crate) fn under_a_pass(agent_id: &AgentId, kernel: &Kernel, verb: &str) -> Option<Value> {
    let state = crate::state::state_for(kernel, agent_id);
    let running = state.life.lock().expect("life poisoned").running;
    running.then(|| pass_runs(agent_id, verb))
}

/// The refusal itself of [`under_a_pass`].
fn pass_runs(agent_id: &AgentId, verb: &str) -> Value {
    fantastic_kernel::refusal::refusal_hint(
        fantastic_kernel::refusal::LOCKED,
        crate::REFUSALS.render(
            "recall.running",
            &[("verb", verb), ("agent_id", agent_id.as_str())],
        ),
        crate::REFUSALS.text("recall.running_hint"),
    )
}

/// `context_fold` (operator only — not in the model's howto): fold a chosen
/// stretch of the agent's VIEW into ONE fold row, the same kind and shape an
/// automatic fold writes (members in `refs`, reachable by `history {fold}`,
/// `recall`, `grep`). Nothing is deleted; the view becomes the rows before the
/// range (unchanged), the fold, then the rows after.
///
/// args: `from?` / `to?` (row ids, inclusive, consecutive in the view; default
/// `from` = the first row after the last fold or clear in the view, default `to`
/// = the last row), `summary?` (the fold's text, used verbatim; absent, the fold
/// summarizer writes it). Returns `{folded, rows, summarized}`; `summarized` is
/// false only when the summarizer gave nothing and the fold carries its titles.
///
/// Refused, with the reason named: an empty range, an id not in the view, a range
/// crossing a clear row or holding part of a fold (a fold is taken whole, #1355), a pass
/// running for this agent.
///
/// AS STEPS (#795): the history read, the fold reckoned over the pass's book (its
/// summary a task request, [`crate::model_format::pass::drive`]), then the view row
/// written; `settle` settles the verb. It fails — the memory store refused a read or a
/// write; a summary would not fit its budget after every re-summarise; a member has no
/// known place — loud, as an automatic fold does.
pub(crate) async fn context_fold(
    agent_id: &AgentId,
    args: crate::declared::ContextFold,
    kernel: &Arc<Kernel>,
    pass: Pass,
    model_window: i64,
    me_reflect: Value,
    settle: crate::steps::Settle,
) {
    use fantastic_kernel::refusal::{bad, refusal_hint, with, BAD_ARG};
    let verb = "context_fold";
    if let Some(refused) = under_a_pass(agent_id, kernel, verb) {
        return settle.with(Ok::<_, crate::assembly::BlockFail>(refused));
    }
    // The view is rendered as the next pass renders it, so the fold
    // persists exactly the view the next pass will send. A primer pins its prefix.
    let meta = agent_meta(agent_id, kernel);
    let (mode, primer) = match crate::caching::settings(&meta) {
        Ok(s) => s,
        Err(why) => {
            let mut v = refusal_hint(
                BAD_ARG,
                format!("{verb}: {why}"),
                crate::REFUSALS.text("recall.caching_hint"),
            );
            with(&mut v, "arg", Value::from("caching"));
            return settle.with(Ok::<_, crate::assembly::BlockFail>(v));
        }
    };
    // `from` / `to`: absent is the default.
    let (from, to) = (args.from, args.to);
    // `summary`: absent writes the summarizer's; a given one is the text.
    let summary = match args.summary {
        None => None,
        Some(s) if !s.trim().is_empty() => Some(s),
        Some(_) => {
            return settle.with(Ok::<_, crate::assembly::BlockFail>(bad(
                verb,
                "summary",
                crate::REFUSALS.text("recall.non_empty"),
            )))
        }
    };
    // WHAT ARRIVES FROM HERE WAITS FOR THE FOLD (#1319): its pass reads the folded view
    let Some(epoch) = crate::life::hold(kernel, agent_id) else {
        return settle.with(Ok::<_, crate::assembly::BlockFail>(pass_runs(
            agent_id, verb,
        )));
    };
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    let ended = move |settle: crate::steps::Settle,
                      r: Result<Value, crate::assembly::BlockFail>| {
        crate::life::end(&k, &me, epoch);
        settle.with(r);
    };
    // the history (a step: the head brought up to the store), then the fold reckoned
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::history(agent_id, kernel, (pass, settle), move |(pass, settle), rows| async move {
        let rows = match rows {
            Ok(r) => r,
            Err(e) => return ended(settle, Err(crate::assembly::BlockFail::Store(e))),
        };
        // THE CHAT'S OWN REQUEST, as its next pass would send it: a summary the summarizer
        // writes is asked inside it (#1401); a given summary asks nothing
        let request = match &summary {
            Some(_) => Vec::new(),
            None => {
                let st = crate::state::state_for(&k, &me);
                match crate::assembly::request_over(&me, &st, &k, mode, rows.clone(), &me_reflect) {
                    Ok(r) => r,
                    Err(e) => return ended(settle, Err(e)),
                }
            }
        };
        let (rows, view_doc) = crate::machine::history_of(rows, &me, &k);
        let (k2, me2) = (Arc::clone(&k), me.clone());
        let helper = move |pass: &Pass, _: &mut crate::steps::Settle| {
            match plan_fold(pass, &me2, &k2, &rows, view_doc.as_ref(), (from, to), summary.as_deref(), primer, &meta, model_window, &request) {
                Err(crate::assembly::BlockFail::Pending) => Err(Pending),
                other => Ok(other),
            }
        };
        let (k3, me3) = (Arc::clone(&k), me.clone());
        crate::model_format::pass::drive(k, me, pass, settle, helper, move |settle, _pass, plan| async move {
            match plan {
                Err(e) => ended(settle, Err(e)),
                Ok(FoldPlan::Answer(v)) => ended(settle, Ok(v)),
                Ok(FoldPlan::Write { fold, ids, budget, rows, summarized }) => {
                    let fid = row_id(&fold).unwrap_or_default();
                    let (k4, me4) = (Arc::clone(&k3), me3.clone());
                    crate::steps::save_view(&me3, &k3, std::slice::from_ref(&fold), &ids, budget, verb, settle, move |settle, minted| async move {
                        let reply = match minted {
                            Ok(minted) => {
                                let fid = minted.get(&fid).copied().unwrap_or(fid);
                                json!({"folded": fid, "rows": rows, "summarized": summarized})
                            }
                            Err(e) => return ended(settle, Err(crate::assembly::BlockFail::Store(e))),
                        };
                        // A WAY BACK (#1355) closes the questions asked in the rows it set aside
                        let (k5, me5) = (Arc::clone(&k4), me4.clone());
                        crate::asked::went_back(&me4, &k4, settle, move |settle, read| async move {
                            crate::pause::changed_outside_a_pass(&me5, &k5).await;
                            ended(settle, read.map(|()| reply).map_err(crate::assembly::BlockFail::Store));
                        })
                        .await;
                    })
                    .await;
                }
            }
        })
        .await;
    })
    .await;
}

/// What a `context_fold` comes to: its answer as it is (a refusal), or the fold row and
/// the view to write with it.
enum FoldPlan {
    Answer(Value),
    Write {
        fold: Value,
        ids: Vec<Value>,
        budget: i64,
        rows: usize,
        summarized: bool,
    },
}

/// THE FOLD RECKONED over `rows` and the stored view `view_doc`, plain code over the
/// pass's book (#795): the range checked, the summary (a task answer, or the given
/// text), the fold row and the new view. [`crate::assembly::BlockFail::Pending`]: the
/// summary's answer has not come yet.
#[allow(clippy::too_many_arguments)]
fn plan_fold(
    pass: &Pass,
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    rows: &[Row],
    view_doc: Option<&Map<String, Value>>,
    (from, to): (Option<i64>, Option<i64>),
    summary: Option<&str>,
    primer: Option<i64>,
    meta: &Map<String, Value>,
    model_window: i64,
    request: &[Value],
) -> Result<FoldPlan, crate::assembly::BlockFail> {
    use fantastic_kernel::refusal::{bad, refusal_hint, with, BAD_ARG};
    let verb = "context_fold";
    let listed = listed_entries(rows, view_doc);
    let view = render_history(rows, listed.as_deref());
    let pos_of = |id: i64| view.iter().position(|r| row_id(&rows[r.idx]) == Some(id));
    let empty = |arg: &str, why: &str| {
        let mut v = refusal_hint(
            BAD_ARG,
            crate::REFUSALS.render("recall.range_empty", &[("verb", verb), ("why", why)]),
            crate::REFUSALS.text("recall.range_empty_hint"),
        );
        with(&mut v, "arg", Value::from(arg));
        v
    };
    if view.is_empty() {
        return Ok(FoldPlan::Answer(empty(
            "from",
            crate::REFUSALS.text("recall.no_rows"),
        )));
    }
    // The default `from` is the row after the last fold or clear in the view.
    let default_from = view
        .iter()
        .rposition(|r| is_boundary(&rows[r.idx]))
        .map_or(0, |p| p + 1);
    let from_p = match from {
        None => default_from,
        Some(id) => match pos_of(id) {
            Some(p) => p,
            None => {
                return Ok(FoldPlan::Answer(bad(
                    verb,
                    "from",
                    crate::REFUSALS.text("recall.row_id"),
                )))
            }
        },
    };
    let to_p = match to {
        None => view.len() - 1,
        Some(id) => match pos_of(id) {
            Some(p) => p,
            None => {
                return Ok(FoldPlan::Answer(bad(
                    verb,
                    "to",
                    crate::REFUSALS.text("recall.row_id"),
                )))
            }
        },
    };
    if from_p > to_p {
        return Ok(FoldPlan::Answer(empty(
            "to",
            crate::REFUSALS.text("recall.to_before_from"),
        )));
    }
    // THE PRIMER IS PINNED: the cached prefix ends at its row, so a range that starts at
    // or before that row (a range before it, or one that includes it) would move bytes
    // the provider has cached. A primer not in this view pins nothing.
    if let Some(pp) = primer.and_then(pos_of) {
        if from_p <= pp {
            let mut v = refusal_hint(
                BAD_ARG,
                crate::REFUSALS.render(
                    "recall.primer_pinned",
                    &[
                        ("verb", verb),
                        ("row", &primer.unwrap_or_default().to_string()),
                    ],
                ),
                crate::REFUSALS.text("recall.primer_pinned_hint"),
            );
            with(&mut v, "arg", Value::from("from"));
            return Ok(FoldPlan::Answer(v));
        }
    }
    let span: Vec<usize> = view[from_p..=to_p].iter().map(|r| r.idx).collect();
    // A CLEAR IS NEVER IN A RANGE. A FOLD IS TAKEN WHOLE (#1355): the range holds a fold
    // row with every member of it the view still shows, or none of them. (A member the
    // view does not show is no row of the view: a range cannot start or end on it.)
    let cleared = |i: usize| rows[i].get("kind").and_then(Value::as_str) == Some("clear");
    let cut = |fold: usize| {
        let refs = crate::folds::refs_of(&rows[fold]);
        let shown = view
            .iter()
            .filter(|r| row_id(&rows[r.idx]).is_some_and(|id| refs.contains(&id)));
        let whole: Vec<usize> = std::iter::once(fold).chain(shown.map(|r| r.idx)).collect();
        let held = whole.iter().filter(|i| span.contains(i)).count();
        held != 0 && held != whole.len()
    };
    let mut folds = view
        .iter()
        .map(|r| r.idx)
        .filter(|&i| crate::folds::is_fold(&rows[i]));
    if span.iter().any(|&i| cleared(i)) || folds.any(cut) {
        let mut v = refusal_hint(
            BAD_ARG,
            crate::REFUSALS.render("recall.crosses_fold", &[("verb", verb)]),
            crate::REFUSALS.text("recall.crosses_fold_hint"),
        );
        with(&mut v, "arg", Value::from("from"));
        return Ok(FoldPlan::Answer(v));
    }
    let anchor = member_anchor(rows, &span).map_err(crate::assembly::BlockFail::FoldAnchor)?;
    let (title, body, summarized) = match summary {
        // Verbatim: the body IS the given text, its first line the title.
        Some(text) => (summary_title(text), text.to_string(), true),
        None => {
            let line = crate::line_summary::of_span(agent_id, kernel, rows, &span);
            let (head, rest) = request.split_at(request.len().min(1));
            let asking = crate::strategies::fold::Asking::of(meta, head);
            let (title, body, degraded) =
                summarize_span(pass, rows, &span, line.as_deref(), &asking, rest)?;
            (title, body, !degraded)
        }
    };
    // the fold row is written below, with its view row, in ONE append (#766 RS5); its
    // id is minted there (#766, fold id order)
    let fold = fold_row(rows, &span, anchor, &title, &body, !summarized);
    let fid = row_id(&fold).unwrap_or_default();
    // THE NEW VIEW: the rows before the range as they were rendered (a trimmed body
    // kept as trimmed, a dropped row left out), the fold where the range began, then
    // the rows after. The fold is the newest row, so the array carries every kept row.
    let mut ids: Vec<Value> = Vec::with_capacity(view.len() - span.len() + 1);
    for (p, r) in view.iter().enumerate() {
        if p == from_p {
            ids.push(json!({"id": fid, "res": "fold"}));
        }
        if (from_p..=to_p).contains(&p) {
            continue;
        }
        ids.push(kept_entry(&rows[r.idx], &r.msg, &r.res));
    }
    Ok(FoldPlan::Write {
        fold,
        ids,
        budget: agent_budget(meta, model_window),
        rows: span.len(),
        summarized,
    })
}

/// `context_forget`: compact this agent's OWN store — drop the rows the model can
/// no longer see and keep every fold.
/// refused while a pass runs, ONE `prune {ids}`, and the head cache read again from
/// the store (the prune cascaded each pruned member out of every fold's refs).
///
/// # Errors
/// The memory store refused a read, the append or the prune.
pub(crate) async fn context_forget(
    agent_id: &AgentId,
    include_cleared: bool,
    kernel: &Arc<Kernel>,
    settle: crate::steps::Settle,
) {
    // A pass in flight reads the store: it must not move under it.
    if crate::state::state_for(kernel, agent_id)
        .life
        .lock()
        .expect("life poisoned")
        .running
    {
        return settle.with(Ok::<_, crate::memory::MemoryStoreError>(
            fantastic_kernel::refusal::refusal_hint(
                fantastic_kernel::refusal::LOCKED,
                crate::REFUSALS.render(
                    "recall.forget_running",
                    &[("agent_id", &agent_id.to_string())],
                ),
                crate::REFUSALS.text("recall.forget_running_hint"),
            ),
        ));
    }
    // the head and the whole store (steps, #795), then ONE prune (a step) and the head
    // read again (a step)
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::refreshed(
        agent_id,
        kernel,
        settle,
        move |settle, head_rows| async move {
            let head_rows = match head_rows {
                Ok(h) => h,
                Err(e) => return settle.with(Err::<Value, _>(e)),
            };
            let (me2, k2) = (me.clone(), Arc::clone(&k));
            crate::steps::rows(
                &me,
                &k,
                json!({"type": "read"}),
                settle,
                move |settle, everything| async move {
                    let everything = match everything {
                        Ok(e) => e,
                        Err(e) => return settle.with(Err::<Value, _>(e)),
                    };
                    let doomed = forgettable(&head_rows, &everything, include_cleared);
                    let (me3, k3) = (me2.clone(), Arc::clone(&k2));
                    let reread = move |settle: crate::steps::Settle, pruned: i64| async move {
                        // THE STORE IS THE TRUTH: the prune cascaded each pruned member out of
                        // every fold's refs, so the head cache is read again, not patched.
                        crate::memory::forget_head(&me3, &k3);
                        crate::steps::head(&me3, &k3, settle, move |settle, fresh| async move {
                            settle.with(fresh.map(|fresh| {
                        use crate::folds::{is_fold, own_anchor};
                        let left: Vec<&Row> = fresh.iter().filter(|r| is_fold(r)).collect();
                        let lost = left.iter().filter(|f| own_anchor(f).is_none()).count();
                        json!({"pruned": pruned, "kept_folds": left.len(), "unanchored": lost})
                    }));
                        })
                        .await;
                    };
                    if doomed.is_empty() {
                        return reread(settle, 0).await;
                    }
                    let prune = json!({"type": "prune", "ids": doomed.iter().collect::<Vec<_>>()});
                    crate::steps::store(
                        &me2,
                        &k2,
                        prune,
                        None,
                        settle,
                        move |settle, r| async move {
                            match r {
                                Ok((res, _)) => {
                                    let pruned =
                                        res.get("pruned").and_then(Value::as_i64).unwrap_or(0);
                                    reread(settle, pruned).await;
                                }
                                Err(e) => settle.with(Err::<Value, _>(e)),
                            }
                        },
                    )
                    .await;
                },
            )
            .await;
        },
    )
    .await;
}

/// The rows a `context_forget` prunes, from the head and the whole store: the rows folds
/// already summarise, every view row but the one in force, and (on request) the rows
/// behind the last clear.
fn forgettable(
    head_rows: &[Row],
    everything: &[Value],
    include_cleared: bool,
) -> std::collections::BTreeSet<i64> {
    use crate::folds::{chains, is_fold, is_open, own_anchor, refs_of};
    use crate::memory::{BOOKKEEPING, CHAT_ROLES};
    let kind = |r: &Value| r.get("kind").and_then(Value::as_str).map(str::to_string);
    let by_id: std::collections::HashMap<i64, &Row> = head_rows
        .iter()
        .filter_map(|r| row_id(r).map(|id| (id, r)))
        .collect();
    let head_folds: Vec<&Row> = head_rows.iter().filter(|r| is_fold(r)).collect();
    let rows: Vec<Row> = head_rows
        .iter()
        .filter(|r| !kind(r).is_some_and(|k| BOOKKEEPING.contains(&k.as_str())))
        .filter(|r| {
            r.get("role")
                .and_then(Value::as_str)
                .is_some_and(|role| CHAT_ROLES.contains(&role))
        })
        .cloned()
        .collect();
    let open_ids: HashSet<i64> = chains(&rows)
        .into_iter()
        .filter(|c| is_open(&rows, c))
        .flat_map(|c| {
            c.into_iter()
                .filter_map(|i| row_id(&rows[i]))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut doomed: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    // 1. the rows folds already summarise — under a fold whose place is known
    for f in &head_folds {
        if own_anchor(f).is_none() {
            continue;
        }
        let mut stack = refs_of(f);
        let mut seen: HashSet<i64> = HashSet::new();
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            let Some(r) = by_id.get(&x) else {
                continue;
            };
            if is_fold(r) {
                stack.extend(refs_of(r));
            } else if !open_ids.contains(&x) {
                doomed.insert(x);
            }
        }
    }
    // 2. every view row but the one in force
    let current = head_rows
        .iter()
        .rev()
        .find(|r| kind(r).as_deref() == Some("view"))
        .and_then(|r| row_id(r));
    doomed.extend(
        everything
            .iter()
            .filter(|r| kind(r).as_deref() == Some("view"))
            .filter_map(row_id)
            .filter(|id| Some(*id) != current),
    );
    // 3. behind the last clear, on request; the clear row itself stays. Trace rows
    // (#766) are the trace cap's alone: the chat's count of them stays true.
    if include_cleared {
        if let Some(last) = everything
            .iter()
            .rposition(|r| kind(r).as_deref() == Some("clear"))
        {
            doomed.extend(
                everything[..last]
                    .iter()
                    .filter(|r| kind(r).as_deref() != Some(crate::model_format::trace::KIND))
                    .filter_map(row_id),
            );
        }
    }
    doomed
}

/// `context_recall`: rebuild this agent's VIEW from its store — with
/// `context_strategy` fold, a head longer than the budget is FOLDED first (oldest
/// spans into fold rows, as a pass's projection folds); then fit the head to the
/// budget at digest resolution, ask the model which rows it wants in full,
/// persist the id list, log the decision as a row, and drop RAM scratch. Runs on
/// boot, after a fold batch, or on request. `client_id` is the pass's caller
/// (none for the verb); a recall that folded tells it, as a projection does.
///
/// args: `dry?` (mechanical fit only — no model call). Returns
/// `{kept, expanded, dropped, folded, budget, why, degraded}`. `pass`: the chat's pass
/// path, for the folds' summaries and the choice (task passes); none, no model call.
/// `unread`: the rows of the messages the pass that owes the recall reads (#795) —
/// stored, but not yet history: the recall is over the rows before the first of them,
/// and they follow its view.
///
/// AS STEPS (#795): the history read, the recall reckoned over the pass's book (each
/// fold summary and the choice a task request, [`crate::model_format::pass::drive`]),
/// then the view row and the recall row written; `next` gets the pass back and the
/// reply, or why it failed.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn context_recall<R, F, Fut>(
    agent_id: &AgentId,
    dry: bool,
    kernel: &Arc<Kernel>,
    pass: Option<Pass>,
    decl: &'static crate::model_format::Decl,
    model_window: i64,
    client_id: Option<String>,
    unread: Vec<i64>,
    me: Value,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, Option<Pass>, Result<Value, crate::assembly::BlockFail>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (me_id, k) = (agent_id.clone(), Arc::clone(kernel));
    crate::steps::history(
        agent_id,
        kernel,
        (pass, rec, next),
        move |(pass, rec, next), rows| async move {
            let rows = match rows {
                Ok(r) => r,
                Err(e) => return next(rec, pass, Err(crate::assembly::BlockFail::Store(e))).await,
            };
            let client = client_id.unwrap_or_default();
            let at = Recall {
                agent_id: me_id.clone(),
                kernel: Arc::clone(&k),
                decl,
                model_window,
                client: client.clone(),
                unread,
                me,
            };
            // A dry recall makes no model call: no pass, nothing asked
            let Some(pass) = pass.filter(|_| !dry) else {
                let plan = reckon_recall(None, &at, rows);
                return written(at, plan, (), move |(), r| next(rec, None, r)).await;
            };
            let (k2, me2) = (Arc::clone(&k), me_id.clone());
            let at2 = at.clone();
            let helper =
                move |p: &Pass, _: &mut (R, F)| match reckon_recall(Some(p), &at2, rows.clone()) {
                    Err(crate::assembly::BlockFail::Pending) => Err(Pending),
                    other => Ok(other),
                };
            crate::model_format::pass::drive(
                k2,
                me2,
                pass,
                (rec, next),
                helper,
                move |(rec, next), pass, plan| async move {
                    written(at, plan, (rec, pass), move |(rec, pass), r| {
                        next(rec, Some(pass), r)
                    })
                    .await;
                },
            )
            .await;
        },
    )
    .await;
}

/// TESTS: [`context_recall`] run to its end, its reply handed back here.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn recalled(
    agent_id: &AgentId,
    dry: bool,
    kernel: &Arc<Kernel>,
    pass: Option<Pass>,
    decl: &'static crate::model_format::Decl,
    model_window: i64,
    client_id: Option<&str>,
    unread: &[i64],
    me: &Value,
) -> Result<Value, crate::assembly::BlockFail> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    context_recall(
        agent_id,
        dry,
        kernel,
        pass,
        decl,
        model_window,
        client_id.map(str::to_string),
        unread.to_vec(),
        me.clone(),
        tx,
        |tx, _pass, r| async move {
            let _ = tx.send(r);
        },
    )
    .await;
    rx.await.expect("the recall ran its last step")
}

/// Who a recall is for, owned, so its steps carry it.
#[derive(Clone)]
struct Recall {
    agent_id: AgentId,
    kernel: Arc<Kernel>,
    decl: &'static crate::model_format::Decl,
    model_window: i64,
    client: String,
    unread: Vec<i64>,
    me: Value,
}

/// What a recall comes to: its answer as it is (nothing to rebuild), or the view and
/// the decision row to write.
enum RecallPlan {
    Answer(Value),
    Write {
        folds: Vec<Value>,
        ids: Vec<Value>,
        body_budget: i64,
        why: String,
        kept: usize,
        expanded: usize,
        view_len: usize,
        live_txt: String,
        degraded: bool,
    },
}

/// THE RECALL RECKONED over `rows`, plain code over the pass's book (#795): the fold of
/// a head past the budget (its summaries task answers), the mechanical fit, the model's
/// choice (a task answer). `pass`: none for a dry recall, which asks nothing.
/// [`crate::assembly::BlockFail::Pending`]: a task answer has not come yet.
fn reckon_recall(
    pass: Option<&Pass>,
    at: &Recall,
    rows_in: Vec<Row>,
) -> Result<RecallPlan, crate::assembly::BlockFail> {
    let (agent_id, kernel, decl, model_window, client_id, unread, me) = (
        &at.agent_id,
        &at.kernel,
        at.decl,
        at.model_window,
        at.client.as_str(),
        at.unread.as_slice(),
        &at.me,
    );
    let meta = agent_meta(agent_id, kernel);
    // the thread as it is: its first row dates the environment section
    let thread = rows_in.clone();
    let (mut rows, stored) = crate::machine::history_of(rows_in, agent_id, kernel);
    // A COMPACTED VIEW IS REBUILT FROM ITSELF: its notice stands for every row it left out, so
    // the notice, the rows it lists and the rows after them are the history, not the store
    let is_notice = |r: &Value| r.get("kind").and_then(Value::as_str) == Some("compaction");
    let mut notice: Option<Row> = None;
    if let Some(listed) =
        listed_entries(&rows, stored.as_ref()).filter(|l| is_notice(&rows[l[0].idx]))
    {
        rows = render_history(&rows, Some(&listed))
            .iter()
            .map(|r| rows[r.idx].clone())
            .collect();
        notice = Some(rows.remove(0));
    }
    // the history BEFORE the pass's messages: they, and whatever landed after them
    // (another message meanwhile), follow the view
    // A FOLD stored after them (written while they waited) summarises rows before
    // them: it stays, or its members come back unfolded
    let mut after: Vec<i64> = Vec::new();
    if let Some(first) = unread.iter().copied().min() {
        rows.retain(|r| {
            let later = row_id(r).filter(|id| !crate::folds::is_fold(r) && *id >= first);
            after.extend(later);
            later.is_none()
        });
    }
    if rows.is_empty() {
        return Ok(RecallPlan::Answer(
            json!({"kept": 0, "expanded": 0, "dropped": 0, "folded": 0, "why": crate::REFUSALS.text("recall.empty_store"), "degraded": false}),
        ));
    }
    // THE TYPE THE NEXT PASS IS SENT IN (`decl`: the pass's, else the one the chat's
    // model resolves to); the sizes below are of the bytes it is sent. The block the pass
    // will actually use (`system_content`), not the default one: a record or per-call
    // `system_prompt` changes how much room the body gets.
    let sys_tokens = estimate_one(&json!({
        "role": "system",
        "content": system_content(agent_id, kernel, decl, me, &thread)?,
    }));
    let body_budget = (agent_budget(&meta, model_window) - sys_tokens - NOTICE_ENVELOPE_RESERVE)
        .max(BUDGET_FLOOR);
    let marks = crate::context::marks(&meta);
    let target = (body_budget as f64 * marks.low) as i64;
    // A HEAD LONGER THAN THE BUDGET FOLDS FIRST. A store
    // written under a larger window — another model, a planted past — is folded
    // the way the pass's own `fold` projection folds it: oldest spans into fold
    // rows, folds of folds as they pile up; the fit below then only stubs replies
    // and drops what still does not fit. Folding takes the model (a summary per
    // span), so a `dry` recall does not fold.
    // the fold rows made here are written with the view row below, in ONE append
    // (#766 RS5)
    let mut folds: Vec<Value> = Vec::new();
    if let Some(p) = pass {
        if meta.get("context_strategy").and_then(Value::as_str) == Some("fold") {
            // a summary is asked over the system block and the view as it is rebuilt here
            let head = [crate::assembly::system_message(agent_id, kernel, me, &thread)?];
            let fctx = ProjectionCtx {
                budget: body_budget,
                recent_n: cfg_recent_n(&meta),
                pass: p,
                self_id: agent_id,
                kernel,
                client_id,
                marks,
                // the store folds once the system block and its view pass the threshold
                fold_over: (agent_budget(&meta, model_window) as f64 * marks.trigger) as i64
                    - sys_tokens,
                asking: crate::strategies::fold::Asking::of(&meta, &head),
            };
            let (r, _, f, _) = fold_down(&rows, &fctx, body_budget)?;
            rows = r;
            folds = f;
        }
    }
    let mut view: Vec<Row> = recalls_first(
        fold_render(&rows)
            .into_iter()
            .filter(|r| row_id(r).is_some())
            .collect(),
    );
    if view.is_empty() {
        return Ok(RecallPlan::Answer(
            json!({"kept": 0, "expanded": 0, "dropped": 0, "folded": 0, "why": crate::REFUSALS.text("recall.no_addressable"), "degraded": false}),
        ));
    }
    // the goal message is the first after the notice, and as always in
    let goal = usize::from(notice.is_some());
    if let Some(n) = notice {
        view.insert(0, n);
    }
    let digest = |r: &Value| -> Value {
        if res_of(r) == "full" && row_content(r).starts_with(Grammar::shipped().header("reply")) {
            apply_res(r, "stub")
        } else {
            r.clone()
        }
    };
    let cost = |r: &Value| -> i64 {
        let mut m = json!({
            "role": r.get("role").and_then(Value::as_str).unwrap_or("user"),
            "content": row_content(r),
        });
        if let Some(p) = r.get("pieces") {
            m["pieces"] = p.clone();
        }
        estimate_one(&crate::model_format::map::message(
            decl,
            agent_id.as_str(),
            &crate::model_format::map::Shown::of(&m),
        ))
    };
    // 1. MECHANICAL FIT — never fails. The goal message always in; then the STANDING
    // rows (#218) — the message that set the task, the live one, the newest fold, the
    // other roots — within PIN_SHARE of the target, so a reboot after a long run of
    // polling still sees why it is running; then newest first.
    let mut picked: HashSet<usize> = HashSet::from_iter(0..=goal);
    let mut used: i64 = view[..=goal].iter().map(|r| cost(&digest(r))).sum();
    let pin_cap = (target as f64 * PIN_SHARE) as i64;
    for i in standing(&view).into_iter().filter(|i| *i > goal) {
        let c = cost(&digest(&view[i]));
        if used + c <= pin_cap {
            picked.insert(i);
            used += c;
        }
    }
    for i in (1..view.len()).rev() {
        if picked.contains(&i) {
            continue;
        }
        let c = cost(&digest(&view[i]));
        if used + c > target {
            break;
        }
        picked.insert(i);
        used += c;
    }
    let mut head: Vec<usize> = picked.into_iter().collect();
    head.sort_unstable();

    // 2. ONE MODEL CALL — the model chooses expansions; a bad answer changes nothing.
    let mut why = crate::REFUSALS.text("recall.mechanical_fit").to_string();
    let mut degraded = true;
    let mut expand: HashSet<i64> = HashSet::new();
    if let Some(pass) = pass {
        let lines: Vec<String> = head
            .iter()
            .map(|&i| {
                let r = &view[i];
                let content = row_content(r);
                // the row's own title, else the quoted title, else the content's head
                let title = match r.get("title").and_then(Value::as_str) {
                    Some(t) => t.to_string(),
                    None => match quoted_title(content) {
                        Some(t) => t,
                        None => content
                            .chars()
                            .take(80)
                            .collect::<String>()
                            .replace('\n', " "),
                    },
                };
                // the row's kind, else its role
                let kind = match r.get("kind").filter(|k| !k.is_null()) {
                    Some(k) => crate::helpers::shown(k),
                    None => r
                        .get("role")
                        .map_or_else(String::new, crate::helpers::shown),
                };
                let parent = match r.get("parent").filter(|p| !p.is_null()) {
                    Some(p) => match p.as_i64() {
                        Some(n) => shown_id(n),
                        None => crate::helpers::shown(p),
                    },
                    None => "-".to_string(),
                };
                format!(
                    "{} · {kind} · \"{title}\" · {}B · ↑{parent}",
                    shown_id(row_id(r).unwrap_or(0)),
                    content.chars().count()
                )
            })
            .collect();
        // What the store already answers: every reply row names the call it
        // closed, so a rebooted model does not re-run reads whose results it is
        // about to see.
        let mut done: Vec<String> = Vec::new();
        for r in &view {
            let content = row_content(r);
            let Some(tag) = reply(Grammar::shipped(), content) else {
                continue;
            };
            let (agent, verb) = (tag.target.as_str(), tag.verb.as_str());
            let line = crate::route::header::reply_what(
                Grammar::shipped(),
                (agent, verb),
                quoted_title(content).as_deref(),
            );
            if !done.contains(&line) {
                done.push(line);
            }
        }
        let done_text = if done.is_empty() {
            crate::REFUSALS.text("recall.nothing_yet").to_string()
        } else {
            done[done.len().saturating_sub(40)..].join("\n")
        };
        let prompt = recall_prompt()
            .replace("{budget}", &body_budget.to_string())
            .replace("{used}", &used.to_string())
            .replace("{done}", &done_text)
            .replace("{lines}", &lines.join("\n"))
            .replace(
                "{answer}",
                &pass
                    .decl
                    .dialect
                    .value(&json!({"expand": ["<id>", "<id>"], "why": crate::REFUSALS.text("recall.why_place")})),
            );
        // `if ans:` — an EMPTY object is no answer at all, so `degraded`
        // stays true and `why` stays `mechanical fit`.
        let answered = pass
            .decl
            .dialect
            .value_in(&compose(pass, &prompt)?)
            .filter(|a| !a.is_empty());
        if let Some(ans) = answered {
            let head_ids: HashSet<i64> = head.iter().filter_map(|&i| row_id(&view[i])).collect();
            // `_as_list(ans.get("expand"))`: a list as is, a scalar
            // wrapped, falsy empty.
            let raw_expand = ans.get("expand").unwrap_or(&Value::Null);
            let items: Vec<Value> = match raw_expand {
                Value::Null => Vec::new(),
                Value::Array(a) => a.clone(),
                other => vec![other.clone()],
            };
            let want: Vec<i64> = items
                .iter()
                // a form that marks no types gives the id as its text
                .filter_map(|x| as_id(x).or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())))
                .filter(|x| head_ids.contains(x))
                .collect();
            // the model's own words, at most 300 characters; none is `chosen`
            why = match ans.get("why").and_then(Value::as_str) {
                Some(w) => w.chars().take(300).collect::<String>(),
                None => String::new(),
            };
            if why.is_empty() {
                why = "chosen".to_string();
            }
            degraded = false;
            // charge each expansion at full size, newest first; drop what does not fit
            let mut total = used;
            for x in want.iter().rev() {
                let Some(r) = view.iter().find(|v| row_id(v) == Some(*x)) else {
                    continue;
                };
                let extra = cost(r) - cost(&digest(r));
                if total + extra <= body_budget {
                    expand.insert(*x);
                    total += extra;
                }
            }
        }
    }
    let mut ids: Vec<Value> = head
        .iter()
        .map(|&i| {
            let r = &view[i];
            let id = row_id(r).unwrap_or(0);
            let res = if r.get("kind").and_then(Value::as_str) == Some("fold") {
                "fold"
            } else if expand.contains(&id)
                || !row_content(r).starts_with(Grammar::shipped().header("reply"))
            {
                "full"
            } else {
                "stub"
            };
            json!({"id": id, "res": res})
        })
        .collect();
    // THE MESSAGES THE PASS READS stay in the view, whole and last (#795), and every row
    // that stands among or after them in its place: an ack or a late reply stored between
    // two of them, the answer they arrived under, a resume row
    let kept = ids.len();
    ids.extend(after.iter().map(|id| json!({"id": id, "res": "full"})));
    // THE LIVE TASK IS NAMED. The view keeps the first root (the goal) at the top,
    // and after a recall a model with several roots can re-answer the FIRST one
    // and end there. The newest root is
    // what is live; say so. Over the STORE, not the folded render: a root a fold
    // collapsed is still the live one if nothing newer came.
    let live = rows.iter().rev().find(|r| is_task_root(r));
    let live_txt = live.map_or(String::new(), |l| {
        let text: String = py_split_whitespace(row_content(l))
            .join(" ")
            .chars()
            .take(100)
            .collect();
        crate::REFUSALS.render(
            "recall.live_task",
            &[
                ("row", &row_id(l).unwrap_or(0).to_string()),
                ("text", &text),
            ],
        )
    });
    Ok(RecallPlan::Write {
        folds,
        ids,
        body_budget,
        why,
        kept,
        expanded: expand.len(),
        view_len: view.len(),
        live_txt,
        degraded,
    })
}

/// A recall's end, as steps: its view row written with its folds (one append), then the
/// decision row; RAM scratch dropped and the caller told of a fold; `next` gets the reply.
async fn written<R, F, Fut>(
    at: Recall,
    plan: Result<RecallPlan, crate::assembly::BlockFail>,
    rec: R,
    next: F,
) where
    R: Send + 'static,
    F: FnOnce(R, Result<Value, crate::assembly::BlockFail>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (folds, ids, body_budget, why, kept, expanded, view_len, live_txt, degraded) = match plan {
        Err(e) => return next(rec, Err(e)).await,
        Ok(RecallPlan::Answer(v)) => return next(rec, Ok(v)).await,
        Ok(RecallPlan::Write {
            folds,
            ids,
            body_budget,
            why,
            kept,
            expanded,
            view_len,
            live_txt,
            degraded,
        }) => (
            folds,
            ids,
            body_budget,
            why,
            kept,
            expanded,
            view_len,
            live_txt,
            degraded,
        ),
    };
    let folded = folds.len();
    let (agent_id, kernel) = (at.agent_id.clone(), Arc::clone(&at.kernel));
    let w = why.clone();
    // THE DECISION IS A ROW — the next reload reads why the last recall chose as it did. It is
    // written in its FINAL ORDER, with the view row in one append (#868, owner 2026-12-07):
    // listed before the messages the pass reads, which were stored before it, so no request
    // re-sorts it
    let rid = kernel.mint_id();
    let row = json!({
        "role": "user",
        "id": rid,
        "parent": Value::Null,
        "kind": "recall",
        "title": why,
        "content": crate::REFUSALS.render(
            "recall.header",
            &[
                ("rid", &rid.to_string()),
                ("kept", &kept.to_string()),
                ("expanded", &expanded.to_string()),
                ("why", &why),
                ("live_txt", &live_txt),
            ],
        ),
    });
    let mut ids = ids;
    ids.insert(kept, json!({"id": rid, "res": "full"}));
    let mut rows_out = folds;
    rows_out.push(row);
    crate::steps::save_view(
        &agent_id,
        &kernel,
        &rows_out,
        &ids,
        body_budget,
        &w,
        (at, rec, next),
        move |(at, rec, next), r| async move {
            if let Err(e) = r {
                return next(rec, Err(crate::assembly::BlockFail::Store(e))).await;
            }
            {
                let (agent_id, kernel) = (&at.agent_id, &at.kernel);
                // RAM is scratch, reconstructible by definition; the store is never cleared.
                let st = crate::state::state_for(kernel, agent_id);
                *st.projection.lock().expect("projection poisoned") = None;
                *st.compaction_mark.lock().expect("mark poisoned") = None;
                crate::strategies::strip::forget(kernel, agent_id.as_str());
                if folded > 0 && !at.client.is_empty() {
                    // The caller is told its context was compacted, as by a pass's projection.
                    to_caller(
                        kernel,
                        agent_id,
                        &at.client,
                        json!({
                            "type": "context", "source": agent_id.as_str(), "ts": now_secs(),
                            "phase": "compacted",
                            "detail": {
                                "strategy": "fold",
                                "recall": true,
                                "dropped_messages": view_len - kept,
                                "kept_messages": kept,
                                "summarized": false,
                                "pinned_facts": 0,
                                "stripped": 0,
                                "stripped_bytes": 0,
                                "folded": folded,
                            },
                        }),
                    )
                    .await;
                }
                next(
                    rec,
                    Ok(json!({
                        "kept": kept,
                        "expanded": expanded,
                        "dropped": view_len - kept,
                        "folded": folded,
                        "budget": body_budget,
                        "why": why,
                        "degraded": degraded,
                    })),
                )
                .await;
            }
        },
    )
    .await;
}

#[cfg(test)]
mod tests_decoded {
    use super::*;

    /// A file's text inside a reply keeps its real lines for a grep (a folded read reply:
    /// one JSON line in the store, the file's lines in its string value).
    #[test]
    fn a_json_reply_is_searched_by_the_lines_of_its_string_values() {
        let body =
            json!({"path": "big.txt", "bytes": "L001 a\nL002 b\nL050 needle here\n", "eof": true})
                .to_string();
        let lines = body_lines(&body);
        assert_eq!(
            lines,
            ["big.txt", "L001 a", "L002 b", "L050 needle here", "true"]
        );
        assert_eq!(lines.iter().position(|l| l.contains("needle")), Some(3));
        // text that is no JSON keeps its own lines
        assert_eq!(body_lines("one\ntwo"), ["one", "two"]);
        assert_eq!(body_lines("\"just a string\""), ["\"just a string\""]);
    }

    #[test]
    fn a_reply_row_is_searched_by_its_decoded_lines_under_its_tag() {
        let row = json!({"role": "user", "content": format!(
            "[reply to 7 · files read]\n{}",
            json!({"bytes": "a\nb needle\nc"})
        )});
        let lines = reply_row_lines(&row, &AgentId::from("ai")).expect("a reply with a JSON body");
        assert_eq!(lines, ["[reply to 7 · files read]", "a", "b needle", "c"]);
        assert_eq!(
            tag_in(&lines, 3),
            Some(("files".to_string(), "read".to_string()))
        );
        assert!(reply_row_lines(
            &json!({"role": "user", "content": "plain"}),
            &AgentId::from("ai")
        )
        .is_none());
        assert!(reply_row_lines(
            &json!({"role": "assistant", "content": "[reply to 7 · files read]\n{}"}),
            &AgentId::from("ai")
        )
        .is_none());
    }

    /// A person's typed reply with a JSON body is searched as the store has it: no decoded lines (#1243).
    #[test]
    fn a_persons_typed_reply_is_not_searched_by_decoded_lines() {
        let content = format!("[reply to 7 · files read]\n{}", json!({"bytes": "a\nb"}));
        let me = AgentId::from("ai");
        let person =
            json!({"role": "user", "content": content, "attributes": {"source": "client-1"}});
        let own = json!({"role": "user", "content": content, "attributes": {"source": "ai"}});
        assert!(reply_row_lines(&person, &me).is_none());
        assert!(reply_row_lines(&own, &me).is_some());
    }
}
