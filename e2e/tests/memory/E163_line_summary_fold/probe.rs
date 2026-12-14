//! memory/line_summary_fold (#709) — NO THREADS: a chat's line_summary lines become its fold's
//! title, and the view agrees. NO MODEL: a scripted vLLM mock plays the model.
//!
//! Why whole product: the chat's `line_summary` events are read over the ws face of the packaged host while a live HTTP server plays the model, and the fold's title is read from the store.
//!
//! Rust lane only. One `ai_chat.tools` chat (`line_summaries` on, `context_strategy: fold`, a 6000
//! token window) completes through a `vllm_backend` provider on the mock. The chat's events are
//! watched over the ws face.
//!
//!   L1  each scripted answer writes `line_summary` LINE-<k>: the chat publishes
//!       `line_summary_changed {text, ts}` for each, and its `reflect` returns the latest;
//!   F1  a fold lands in the one thread: its title is the latest line its members write, the
//!       summariser was asked for the body alone (no title line) and the fold's summary is that
//!       body; the next request shows the fold line `[fold N · K refs · L1] "LINE-<k>"`;
//!   F2  the view agrees: the fold's title is the line the chat published for that stretch.

use fantastic_e2e::host::{ensure_runtime, runtime};
use fantastic_e2e::fixtures::line_fold::{blob, filler, line, Rig, AI, BODY_ASK, DONE, TITLED_ASK};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::{oslayer, Result};
use serde_json::Value;
use std::collections::HashSet;

pub const PROBE: Probe = Probe { id: "line_summary_fold", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-line-fold-")?;
    let token = token_hex(4);
    let body = format!("ASKED: the steps. DONE: noted BODY-{token}. BINDING: none. ERRORS: none. OPEN: none.");
    let title = format!("SUMTITLE-{token}");
    let mut rig = Rig::new(&spec, &work, &body, &title).await?;
    let out = steps(&mut rig, &ctx.runtime, &token, &body).await;
    rig.close().await;
    let _ = std::fs::remove_dir_all(&work);
    match out? {
        Some(early) => Ok(early),
        None => Ok(rig.checks.outcome(&ctx.runtime)),
    }
}

/// `Some(verdict)` for an early end; `None` to score the checks.
async fn steps(rig: &mut Rig, rt: &str, token: &str, body: &str) -> Result<Option<Outcome>> {
    rig.wire().await?;
    let mut written: Vec<String> = Vec::new();

    // ── L1 + F1: lines are written until a fold lands ──────────────────────
    let mut known: HashSet<i64> = HashSet::new();
    let mut step = |k: usize| {
        let text = format!("LINE-{token}-{k}");
        written.push(text.clone());
        (format!("step {k}: {}", filler(&format!("s{k}"))), format!("{}\nstep {k} noted.\n{DONE}", line(&text)))
    };
    let Some(fid) = rig.until_fold("F1", &mut known, &mut step).await? else {
        return Ok(Some(Outcome::Fail(format!("{rt}: no fold"))));
    };
    let last = written.last().cloned().unwrap_or_default();
    let got = rig.reflect_line().await?;
    rig.need(got["text"] == last.as_str() && (got["ts"].is_i64() || got["ts"].is_f64()),
             format!("L1: reflect returns the latest line: {got}"));
    let seen = rig
        .chat_ev
        .as_ref()
        .expect("wired")
        .wait(|e| e["type"] == "line_summary_changed" && e["text"] == last.as_str(), 20.0)
        .await;
    rig.need(seen, "L1: the chat published the latest line");
    let lines = rig.chat_ev.as_ref().expect("wired").of("line_summary_changed");
    let texts: Vec<&str> = lines.iter().map(|e| e["text"].as_str().unwrap_or("")).collect();
    rig.need(texts == written.iter().map(String::as_str).collect::<Vec<_>>() && lines.iter().all(|e| e["source"] == AI),
             format!("L1: one event per line, in order, from the chat: {} for {} lines", lines.len(), written.len()));
    rig.need(lines.iter().all(|e| e["ts"].is_i64() || e["ts"].is_f64()), "L1: every event carries its ts");

    let f = rig.fold(fid).await?;
    let want = Rig::last_line(&f.members);
    println!("  info F1: fold {fid}: {} members, title {:?}, latest line among them {want:?}", f.members.len(), f.title);
    rig.need(want.as_ref().is_some_and(|w| written.contains(w)), "F1: the fold's members write lines");
    rig.need(f.title == want, format!("F1: the fold's title is the stretch's latest line: {:?}", f.title));
    let body_asks = rig.asks(BODY_ASK);
    let titled = rig.asks(TITLED_ASK).len();
    rig.need(!body_asks.is_empty() && !body_asks.iter().any(|a| a.contains(TITLED_ASK)),
             format!("F1: the summariser was asked for the body alone: {} body asks, {titled} titled", body_asks.len()));
    rig.need(f.summary.starts_with(body),
             format!("F1: the fold's summary is that body: {:?}", f.summary.chars().take(120).collect::<String>()));
    // the next request shows the fold under that line
    rig.exchange("one more", &format!("{}\nnoted.\n{DONE}", line("after the fold"))).await?;
    let passes = rig.mock.passes();
    let seen = blob(&passes.last().map_or(Value::Null, |p| p.body_or_empty()));
    let w = want.clone().unwrap_or_default();
    rig.need(seen.contains(&format!("{} \\\"{w}\\\"", fantastic_e2e::ai::header::fold_mark(fid, f.members.len(), 1))),
             "F1: the next request shows the fold line under its title");

    // ── F2: the view agrees ────────────────────────────────────────────────
    rig.need(want.is_some() && texts.contains(&w.as_str()), "F2: the fold's title is a line the chat published");
    Ok(None)
}
