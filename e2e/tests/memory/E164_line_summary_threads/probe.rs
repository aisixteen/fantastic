//! memory/line_summary_threads (#709) — THREADS: across a `context_clear` (a new thread), each
//! thread's stretches fold under their own lines, and nothing leaks between threads. NO MODEL: a
//! scripted vLLM mock plays the model.
//!
//! Why whole product: a `context_clear` and the folds of two threads are read on the packaged host over ws, with a live HTTP server for the model.
//!
//! Rust lane only. The rig of E163 (`fixtures::line_fold`): one `ai_chat.tools` chat with
//! `line_summaries` on, folding over a 6000 token window, watched over the ws face.
//!
//!   A1  thread A: each answer writes `line_summary` A-<k> until a fold lands; its title is the
//!       latest A line its members write;
//!   C   the person clears the context (`context_clear`): a new thread starts at the clear row;
//!   R   a `context_fold` whose range starts on the clear row is refused, and the reply's hint
//!       says a whole fold may be taken into a range (#1355);
//!   B1  thread B: answers write NO line until a fold lands: that fold has no line, so it keeps the
//!       summariser's title (asked for a title line), never an A line, and holds no A row;
//!   B2  thread B goes on, each answer writing `line_summary` B-<k>, until a fold lands that holds
//!       a row which wrote a line: its title is the latest B line its members write, and it holds
//!       no A row;
//!   V   the view: the chat published every line of both threads, each once and in order;
//!       reflect returns the latest B line.

use fantastic_e2e::host::{ensure_runtime, runtime};
use fantastic_e2e::fixtures::line_fold::{filler, line, Fold, Rig, AI, BODY_ASK, DONE, TITLED_ASK};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::{oslayer, Result};
use serde_json::json;
use std::collections::HashSet;

pub const PROBE: Probe = Probe { id: "line_summary_threads", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-line-threads-")?;
    let token = token_hex(4);
    let body = format!("ASKED: the steps. DONE: noted BODY-{token}. BINDING: none. ERRORS: none. OPEN: none.");
    let title = format!("SUMTITLE-{token}");
    let mut rig = Rig::new(&spec, &work, &body, &title).await?;
    let out = steps(&mut rig, &ctx.runtime, &token, &title).await;
    rig.close().await;
    let _ = std::fs::remove_dir_all(&work);
    match out? {
        Some(early) => Ok(early),
        None => Ok(rig.checks.outcome(&ctx.runtime)),
    }
}

/// The members of fold `f` from thread A: row ids come from the kernel's one counter,
/// so every row of A is older than the clear row.
fn a_member(f: &Fold, cleared: i64) -> Vec<i64> {
    f.members.iter().map(|m| m.id).filter(|id| *id < cleared).collect()
}

/// `Some(verdict)` for an early end; `None` to score the checks.
async fn steps(rig: &mut Rig, rt: &str, token: &str, summariser_title: &str) -> Result<Option<Outcome>> {
    rig.wire().await?;
    let mut written: Vec<String> = Vec::new();
    let mut known: HashSet<i64> = HashSet::new();

    // ── A1 · thread A folds under its own line ────────────────────────────
    let mut lined_a = |k: usize| {
        let text = format!("A-{token}-{k}");
        written.push(text.clone());
        (format!("A step {k}: {}", filler(&format!("A{k}"))), format!("{}\nA step {k} noted.\n{DONE}", line(&text)))
    };
    let Some(fa) = rig.until_fold("A1", &mut known, &mut lined_a).await? else {
        return Ok(Some(Outcome::Fail(format!("{rt}: no fold in thread A"))));
    };
    let a_lines = written.clone();
    let f = rig.fold(fa).await?;
    let want = Rig::last_line(&f.members);
    rig.need(want.as_ref().is_some_and(|w| a_lines.contains(w)) && f.title == want,
             format!("A1: thread A's fold is titled by its latest line: {:?} (latest {want:?})", f.title));

    // ── C · a new thread ──────────────────────────────────────────────────
    let r = rig.hk.send(AI, json!({"type": "context_clear", "why": "a new thread"})).await?;
    let cleared = r["cleared"].as_i64();
    rig.need(cleared.is_some(), format!("C: the context is cleared: {}", short(&r, 200)));
    let head = rig.history().await?;
    let Some(cleared) = cleared else {
        return Ok(Some(Outcome::Fail(format!("{rt}: no clear row"))));
    };
    let stale = head.iter().any(|x| x["id"].as_i64().is_some_and(|i| i < cleared));
    let ids: Vec<&serde_json::Value> = head.iter().map(|x| &x["id"]).take(12).collect();
    rig.need(!stale, format!("C: the new thread holds none of thread A's rows: {ids:?}"));

    // ── R · a range that holds the clear row is refused, with the hint ────
    rig.exchange("B0 first step", &format!("B0 first step noted.\n{DONE}")).await?;
    let rows = rig.history().await?;
    let to = rows.iter().rev().find(|x| x["role"] == "assistant").and_then(|x| x["id"].as_i64());
    let r = rig.hk.send(AI, json!({"type": "context_fold", "from": cleared, "to": to, "summary": "x"})).await?;
    rig.need(r["error"].as_str().is_some_and(|e| e.contains("crosses a fold or clear row")), format!("R: the range is refused: {}", short(&r, 200)));
    rig.need(r["hint"].as_str().is_some_and(|h| h.starts_with("take the whole fold into the range")), format!("R: the reply's hint says a whole fold may be taken: {:?}", r["hint"]));

    // ── B1 · thread B, no lines: its fold keeps the summariser's title ─────
    let titled_before = rig.asks(TITLED_ASK).len();
    let mut bare = |k: usize| (format!("B0 step {k}: {}", filler(&format!("B0{k}"))), format!("B0 step {k} noted.\n{DONE}"));
    let Some(fb1) = rig.until_fold("B1", &mut known, &mut bare).await? else {
        return Ok(Some(Outcome::Fail(format!("{rt}: no fold in thread B"))));
    };
    let f = rig.fold(fb1).await?;
    rig.need(Rig::last_line(&f.members).is_none(), "B1: the stretch writes no line");
    rig.need(f.title.as_deref() == Some(summariser_title), format!("B1: the fold keeps the summariser's title: {:?}", f.title));
    rig.need(!a_lines.iter().any(|t| f.title.as_deref() == Some(t.as_str())), "B1: no line of thread A titles it");
    let titled_now = rig.asks(TITLED_ASK).len();
    rig.need(titled_now > titled_before, "B1: the summariser was asked for a title line");
    rig.need(a_member(&f, cleared).is_empty(), format!("B1: the fold holds no row of thread A: {:?}", a_member(&f, cleared)));

    // ── B2 · thread B with lines: its own line titles its fold ────────────
    let b_from = written.len();
    // the steps are numbered through every fold of B2: each line is written once
    let mut step = 0usize;
    let mut lined_b = |_: usize| {
        let k = step;
        step += 1;
        let text = format!("B-{token}-{k}");
        written.push(text.clone());
        (format!("B step {k}: {}", filler(&format!("B{k}"))), format!("{}\nB step {k} noted.\n{DONE}", line(&text)))
    };
    // a fold takes the oldest rows first: the first ones after B1 may still hold only rows
    // that wrote no line, or only folds, so thread B goes on until a fold holds an answer
    // that wrote one
    let mut lined = None;
    for _ in 0..4 {
        let Some(id) = rig.until_fold("B2", &mut known, &mut lined_b).await? else {
            return Ok(Some(Outcome::Fail(format!("{rt}: no second fold in thread B"))));
        };
        let f = rig.fold(id).await?;
        if Rig::last_line(&f.members).is_some() {
            lined = Some((id, f));
            break;
        }
    }
    let Some((fb2, f)) = lined else {
        return Ok(Some(Outcome::Fail(format!("{rt}: no fold of thread B's lined rows"))));
    };
    let b_lines: Vec<String> = written[b_from..].to_vec();
    let want = Rig::last_line(&f.members);
    println!("  info B2: fold {fb2}: {} refs, members {:?}", f.refs, f.members.iter().map(|m| m.id).collect::<Vec<_>>());
    rig.need(want.as_ref().is_some_and(|w| b_lines.contains(w)) && f.title == want,
             format!("B2: thread B's fold is titled by its latest line: {:?} (latest {want:?})", f.title));
    rig.need(a_member(&f, cleared).is_empty(), format!("B2: the fold holds no row of thread A: {:?}", a_member(&f, cleared)));
    let n = rig.asks(BODY_ASK).len();
    rig.need(n >= 2, format!("B2: both lined folds asked for the body alone: {n}"));

    // ── V · the view ───────────────────────────────────────────────────────
    let lines = rig.chat_ev.as_ref().expect("wired").of("line_summary_changed");
    let texts: Vec<&str> = lines.iter().map(|e| e["text"].as_str().unwrap_or("")).collect();
    rig.need(texts == written.iter().map(String::as_str).collect::<Vec<_>>(),
             format!("V: the chat published every line once, in order: {} for {}", lines.len(), written.len()));
    let got = rig.reflect_line().await?;
    rig.need(got["text"] == written.last().map_or("", String::as_str), format!("V: reflect returns the latest B line: {got}"));
    Ok(None)
}
