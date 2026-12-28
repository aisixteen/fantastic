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
//!
//! The fold's summary is asked by the chat itself (#1401); the chat's record sets
//! `fold_threshold: 50` and `summary_tokens: 300`:
//!   T1  the fold lands in the pass whose prompt crosses half the budget, and no pass before it
//!       was over that half;
//!   S1  the summary's request is the chat's request of the pass before it, the rows since, and
//!       one ask at its end;
//!   S2  the first scripted summary is over `summary_tokens`: it is asked again in the same
//!       request, after that answer, the ask naming both sizes; one fold lands;
//!   P1  a person's `context_fold` without `summary` asks the same way: the scripted answer is
//!       the fold's text, under the stretch's line.

use fantastic_e2e::host::{ensure_runtime, runtime};
use fantastic_e2e::fixtures::line_fold::{blob, content_of, filler, line, messages, own_ask, Rig, AI, BODY_ASK, DONE, FOLD_ASK, RECALL_ASK, TITLED_ASK};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The chat's own threshold, in percent of its budget, and its summary's tokens.
const THRESHOLD: u64 = 50;
const SUMMARY_TOKENS: u64 = 300;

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
    rig.update(json!({"fold_threshold": THRESHOLD, "summary_tokens": SUMMARY_TOKENS})).await?;
    // the first summary a fold is asked for is over `summary_tokens`, the next ones fit
    let long = format!("{body} {}", "and more words ".repeat(160));
    let (first, short_body, long_body) = (Arc::new(AtomicBool::new(true)), body.to_string(), long.clone());
    rig.mock.set_responder(move |req| {
        let ask = own_ask(req);
        if ask.contains(FOLD_ASK) {
            return Some(if first.swap(false, Ordering::SeqCst) { long_body.clone() } else { short_body.clone() });
        }
        ask.contains(RECALL_ASK).then(|| "{}".to_string())
    });
    let mut written: Vec<String> = Vec::new();

    // ── L1 + F1: lines are written until a fold lands ──────────────────────
    let mut known: HashSet<i64> = HashSet::new();
    // the endpoint's count of each pass's request, as the chat reports it
    let mut reported: Vec<f64> = Vec::new();
    let mut budget = 0.0;
    let mut landed = None;
    for k in 0..40 {
        let text = format!("LINE-{token}-{k}");
        written.push(text.clone());
        rig.exchange(&format!("step {k}: {}", filler(&format!("s{k}"))), &format!("{}\nstep {k} noted.\n{DONE}", line(&text))).await?;
        let cs = rig.hk.send(AI, json!({"type": "context_status"})).await?;
        budget = cs["budget"].as_f64().unwrap_or(0.0);
        let fresh: Vec<i64> = rig.fold_ids().await?.into_iter().filter(|f| !known.contains(f)).collect();
        if let Some(f) = fresh.first() {
            println!("  info F1: a fold after {} passes: {fresh:?}", k + 1);
            rig.need(fresh.len() == 1, format!("S2: one fold lands: {fresh:?}"));
            known.extend(fresh.iter().copied());
            landed = Some(*f);
            break;
        }
        reported.push(cs["reported_prompt_tokens"].as_f64().unwrap_or(0.0));
    }
    let Some(fid) = landed else {
        return Ok(Some(Outcome::Fail(format!("{rt}: no fold"))));
    };

    // ── T1: the fold lands in the pass that crosses the chat's threshold ───
    let mark = budget * THRESHOLD as f64 / 100.0;
    let n = reported.len();
    println!("  info T1: budget {budget}, mark {mark}, the passes before the fold were sent {reported:?}");
    rig.need(n >= 2 && reported.iter().all(|r| *r <= mark),
             format!("T1: no pass before the fold was over {THRESHOLD} % of the budget: {reported:?} against {mark}"));
    // the pass that folded held one more exchange than the one before it
    let step = if n >= 2 { reported[n - 1] - reported[n - 2] } else { 0.0 };
    rig.need(n >= 2 && reported[n - 1] + step > mark,
             format!("T1: the fold came with the first pass over it: {} + {step} against {mark}", reported.last().copied().unwrap_or(0.0)));

    // ── S1 + S2: the chat itself is asked, at the end of its own request ───
    let passes = rig.mock.passes();
    let bodies: Vec<Value> = passes.iter().map(|p| p.body_or_empty()).collect();
    let asks: Vec<usize> = (0..bodies.len()).filter(|&i| own_ask(&bodies[i]).contains(FOLD_ASK)).collect();
    rig.need(asks.len() == 2, format!("S2: the summary was asked for twice: {}", asks.len()));
    if let (Some(&a), Some(&b)) = (asks.first(), asks.get(1)) {
        let before = (0..a).rev().find(|&i| own_ask(&bodies[i]).is_empty()).map(|i| messages(&bodies[i])).unwrap_or_default();
        let ask = messages(&bodies[a]);
        let head = ask.len().saturating_sub(1);
        rig.need(!before.is_empty() && before.len() < head && before[..] == ask[..before.len()],
                 format!("S1: the summary's request opens with the request of the pass before it: {} of its {} messages", before.len(), ask.len()));
        rig.need(ask.first().is_some_and(|m| m["role"] == "system") && ask.first() == before.first(), "S1: under the same system block");
        let last = ask.last().cloned().unwrap_or(Value::Null);
        rig.need(last["role"] == "user" && content_of(&last).starts_with(FOLD_ASK) && !ask[..head].iter().any(|m| content_of(m).contains(FOLD_ASK)),
                 "S1: the ask is its last message and no other");
        rig.need(content_of(&last).contains(&format!("in at most ~{SUMMARY_TOKENS} tokens")), "S1: the ask names the chat's own `summary_tokens`");
        let again = messages(&bodies[b]);
        let m = again.len();
        rig.need(m == ask.len() + 2 && again[..ask.len()] == ask[..],
                 format!("S2: the second ask follows in the same request: {m} messages after {}", ask.len()));
        let (answer, tell) = (again.get(m.saturating_sub(2)).cloned().unwrap_or(Value::Null), again.last().cloned().unwrap_or(Value::Null));
        rig.need(answer["role"] == "assistant" && content_of(&answer) == long.trim(), "S2: after the answer that was too long");
        rig.need(tell["role"] == "user" && content_of(&tell).contains("Your summary above is ~") && content_of(&tell).contains(&format!("the budget is {SUMMARY_TOKENS}")),
                 format!("S2: the second ask names both sizes: {:?}", content_of(&tell).chars().take(120).collect::<String>()));
    }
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

    // ── P1: a person's fold without a summary asks the chat the same way ───
    let rows = rig.history().await?;
    let from = rows.iter().rev().find(|r| r["role"] == "user" && r["head"].to_string().contains("one more")).and_then(|r| r["id"].as_i64());
    let to = rows.iter().rev().find(|r| r["role"] == "assistant").and_then(|r| r["id"].as_i64());
    let asked = rig.asks(BODY_ASK).len();
    let out = rig.hk.send(AI, json!({"type": "context_fold", "from": from, "to": to})).await?;
    let pid = out["folded"].as_i64();
    rig.need(pid.is_some() && out["summarized"] == true, format!("P1: the person's fold lands, summarised: {}", out.to_string().chars().take(200).collect::<String>()));
    if let Some(pid) = pid {
        let pf = rig.fold(pid).await?;
        rig.need(pf.summary.starts_with(body), format!("P1: the scripted answer is the fold's text: {:?}", pf.summary.chars().take(120).collect::<String>()));
        rig.need(pf.title.as_deref() == Some("after the fold"), format!("P1: under the stretch's line: {:?}", pf.title));
        let now = rig.asks(BODY_ASK);
        rig.need(now.len() == asked + 1, format!("P1: the chat was asked once more: {} after {asked}", now.len()));
        let last_ask = rig.mock.passes().iter().map(|p| p.body_or_empty()).filter(|b| own_ask(b).contains(FOLD_ASK)).next_back().map(|b| messages(&b)).unwrap_or_default();
        rig.need(last_ask.first().is_some_and(|m| m["role"] == "system") && last_ask.len() > 2
                     && last_ask.last().is_some_and(|m| content_of(m).starts_with(FOLD_ASK)),
                 format!("P1: at the end of the chat's own request: {} messages", last_ask.len()));
    }
    Ok(None)
}
