//! kernel/reports_reach_lead — three workers report to a lead, each report a message of
//! its own, read once (#795; it was `await_set`, removed by the owner: Q1). NO MODEL.
//!
//! Why whole product: a lead and three workers run as four AI chats against four live model servers on the packaged host, and the lead's reading of each report is read from the requests it sends.
//!
//! Four local OpenAI-compatible servers play the model of a LEAD and of three WORKERS;
//! the kernel's own AI agents (`ai_chat.tools` chats, each naming its own
//! `vllm_backend` provider, #521) run on the PACKAGED rust host, every call from the
//! test through `web_rest`. Each AI's own `can` lines are its only reach: the workers
//! hold `send` on the lead.
//!
//! EVERYTHING ASYNC: nothing waits for a set and nothing is held. The lead is told to
//! expect three reports, answers plainly + `done` and is idle. The TEST then asks the
//! three workers at once; each worker's model `send`s its report
//! (`REPORT-<token> w<n> R<n>`) to the lead, then `done`. Each report is stored on the
//! lead and acked at once; each arrival wakes the lead, and the reports that land while
//! a pass runs are read by exactly one next pass (coalesced, no batch hold).
//!
//! Checks: every send is accepted; each worker made exactly ONE request; the lead's
//! last history holds each report exactly once, as a message from its worker
//! (`[from w<n> · msg …]`); every lead pass after the kick reads a report for the
//! first time; the lead ran 1 to 3 passes after the kick; nothing is left in `ps`.

use fantastic_e2e::ai::header;
use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{content_text, idle, last_user};
use fantastic_e2e::lines::{all, call};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, ws, Result};
use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "reports_reach_lead", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const LEAD: &str = "lead";
const WORKERS: [&str; 3] = ["w1", "w2", "w3"];
const DONE: &str = "{\"name\":\"done\",\"arguments\":{}}";

/// Every user message of a chat request, as text.
fn users(req: &Value) -> Vec<String> {
    req["messages"].as_array().into_iter().flatten().filter(|m| m["role"] == "user")
        .map(|m| content_text(&m["content"])).collect()
}

/// The user messages after the request's last answer: what its pass reads anew.
fn fresh(req: &Value) -> Vec<String> {
    let msgs = req["messages"].as_array().cloned().unwrap_or_default();
    let at = msgs.iter().rposition(|m| m["role"] == "assistant").map_or(0, |i| i + 1);
    msgs[at..].iter().filter(|m| m["role"] == "user").map(|m| content_text(&m["content"])).collect()
}

fn report(token: &str, w: &str) -> String {
    let n = WORKERS.iter().position(|x| *x == w).unwrap_or(0) + 1;
    format!("REPORT-{token} {w} R{n}")
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let token = format!("E128-{}", &ws::token("t")[2..10]);
    let lead_m = Mock::vllm("mock-lead").await?;
    let mut work_m = Vec::new();
    for w in WORKERS {
        work_m.push(Mock::vllm(&format!("mock-{w}")).await?);
    }
    let work = oslayer::mkdtemp("e2e-reports-lead-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &lead_m, &work_m, &token, &mut c).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// `cond` over the lead's mock, re-read the moment a request lands there ([`Mock::until`]);
/// `bound` is the failure guard.
async fn until(what: &str, m: &Mock, cond: impl Fn(&Mock) -> bool, bound: f64) -> bool {
    if m.until(cond, Duration::from_secs_f64(bound)).await {
        return true;
    }
    println!("  (waited {bound}s for {what})");
    false
}

/// THE ABSENCE PROOF: a marker send to `aid`. Requests reach a model in order, so the
/// marker's request standing at index `n` means exactly `n` requests came before it: no
/// stray one in between. Returns that index.
async fn marker(hk: &HostKernel, c: &mut Checks, aid: &str, m: &Mock, token: &str) -> Result<usize> {
    let text = format!("MARKER-{token} for {aid}");
    let out = hk.send(aid, json!({"type": "send", "client_id": "cli", "text": text})).await?;
    c.need(out["accepted"] == true, format!("{aid}'s marker is accepted: {}", short(&out, 160)));
    let landed = until(&format!("{aid}'s marker request"), m, |m| m.passes().iter().any(|p| last_user(p).contains(&text)), 60.0).await;
    c.need(landed, format!("{aid}'s marker request reached its model"));
    Ok(m.passes().iter().position(|p| last_user(p).contains(&text)).unwrap_or_else(|| m.pass_count()))
}

async fn make(hk: &HostKernel, c: &mut Checks, aid: &str, mock: &Mock, model: &str, mut can: Map<String, Value>) -> Result<()> {
    let pv = format!("{aid}_prov");
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": pv, "kv_slots": 4, "kv_overflow": "evict",
                       "can": {"memory": all()}, "endpoint": mock.url(), "model": model, "context_window": 262144,
                       "memory_store_id": "memory"}))
        .await?;
    c.need(rec["id"] == pv.as_str(), format!("create {pv}: {}", short(&rec, 200)));
    can.insert(pv.clone(), provider());
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": aid, "provider_id": pv, "model": model,
                       "max_tokens": 8192, "context_window": 262144, "memory_store_id": "memory", "can": Value::Object(can)}))
        .await?;
    c.need(rec["id"] == aid, format!("create {aid}: {}", short(&rec, 200)));
    Ok(())
}

async fn steps(hk: &HostKernel, lead_m: &Mock, work_m: &[Mock], token: &str, c: &mut Checks) -> Result<()> {
    let mut quiet_ids = vec![LEAD];
    quiet_ids.extend(WORKERS);
    // the lead first: the workers' lines name it
    let mut can = Map::new();
    can.insert("memory".into(), all());
    make(hk, c, LEAD, lead_m, "mock-lead", can).await?;
    for (i, w) in WORKERS.iter().enumerate() {
        let mut can = Map::new();
        can.insert("memory".into(), all());
        can.insert(LEAD.into(), call(&["send"]));
        make(hk, c, w, &work_m[i], &format!("mock-{w}"), can).await?;
        let answered = Arc::new(AtomicBool::new(false));
        let (tok, wname) = (token.to_string(), (*w).to_string());
        work_m[i].set_responder(move |req| {
            let task = format!("TASK-{tok}");
            if users(req).iter().any(|u| u.contains(&task)) && !answered.swap(true, Ordering::SeqCst) {
                return Some(format!("{}{DONE}", send_text(LEAD, &json!({"type": "send", "text": report(&tok, &wname)}))));
            }
            Some(DONE.to_string())
        });
    }
    lead_m.set_responder(|_| Some(format!("Noted.{DONE}")));

    let out = hk.send(LEAD, json!({"type": "send", "client_id": "cli", "text": format!("Expect three reports ({token}).")})).await?;
    c.need(out["accepted"] == true, format!("the kick is accepted: {}", short(&out, 200)));
    let first = until("the lead's first pass", lead_m, |m| m.pass_count() >= 1, 60.0).await;
    c.need(first && idle(hk, &quiet_ids, Duration::from_secs(60)).await?, "the lead answered the kick and is idle");
    let kicked = lead_m.pass_count();

    // the three workers are asked AT ONCE: their reports land close together
    let asks = WORKERS.iter().map(|w| async move {
        hk.send_timeout(w, json!({"type": "send", "client_id": "cli", "text": format!("TASK-{token}: do your task and report to {LEAD}.")}), Duration::from_secs(120)).await
    });
    let outs: Vec<Result<_>> = join_all(asks).await;
    for (w, o) in WORKERS.iter().zip(&outs) {
        let o = o.as_ref().map(|r| r.data.clone()).unwrap_or(Value::Null);
        c.need(o["accepted"] == true, format!("{w}'s task is accepted: {}", short(&o, 160)));
    }
    let all_read = until(
        "every report in the lead's requests",
        lead_m,
        |m| {
            let ps = m.passes();
            WORKERS.iter().all(|w| ps.iter().any(|t| users(&t.body_or_empty()).iter().any(|u| u.contains(&report(token, w)))))
        },
        60.0,
    )
    .await;
    c.need(all_read && idle(hk, &quiet_ids, Duration::from_secs(60)).await?, "the lead read every report and every AI is quiet");
    // a stray extra pass would stand before a later marker's request: the lead's marker
    // closes its passes, each worker's marker its own
    let lead_end = marker(hk, c, LEAD, lead_m, token).await?;
    let mut worker_end = Vec::new();
    for (w, m) in WORKERS.iter().zip(work_m) {
        worker_end.push(marker(hk, c, w, m, token).await?);
    }
    c.need(idle(hk, &quiet_ids, Duration::from_secs(60)).await?, "every AI is quiet after the markers");

    let passes = lead_m.passes();
    let passes = &passes[..lead_end.min(passes.len())];
    let after = &passes[kicked.min(passes.len())..];
    for (i, t) in after.iter().enumerate() {
        let msgs: Vec<String> = fresh(&t.body_or_empty()).iter().flat_map(|u| u.chars().take(300).collect::<String>().lines().map(|l| format!("     {l}")).collect::<Vec<_>>()).collect();
        println!("  ── lead pass {} after the kick: new user messages ──\n{}", i + 1, msgs.join("\n"));
    }
    c.need(
        (1..=WORKERS.len()).contains(&after.len()),
        format!("the lead ran 1..{} passes over the reports (coalesced, one per arrival at most): {}", WORKERS.len(), after.len()),
    );
    // NO WAKE WITHOUT NEWS: every pass after the kick reads a report for the first time
    for (i, t) in after.iter().enumerate() {
        let seen_before: Vec<&str> = WORKERS.iter().copied()
            .filter(|w| after[..i].iter().any(|tt| users(&tt.body_or_empty()).iter().any(|u| u.contains(&report(token, w)))))
            .collect();
        let news: Vec<&str> = WORKERS.iter().copied()
            .filter(|w| !seen_before.contains(w) && users(&t.body_or_empty()).iter().any(|u| u.contains(&report(token, w))))
            .collect();
        c.need(!news.is_empty(), format!("lead pass {} reads a report for the first time: {news:?}", i + 1));
    }
    let hist = passes.last().map(|t| users(&t.body_or_empty())).unwrap_or_default();
    for (i, w) in WORKERS.iter().enumerate() {
        let held: Vec<&String> = hist.iter().filter(|u| u.contains(&report(token, w))).collect();
        c.need(held.len() == 1, format!("the lead's history holds {w}'s report once: {}", held.len()));
        c.need(
            held.first().is_some_and(|h| header::from(h.trim_start()).is_some_and(|v| v.from == *w && v.msg.is_some())),
            format!("it is a message of its own from {w}: {:?}", held.first().map(|h| h.chars().take(80).collect::<String>()).unwrap_or_default()),
        );
        let first = after.iter().position(|t| users(&t.body_or_empty()).iter().any(|u| u.contains(&report(token, w))));
        c.need(first.is_some(), format!("a lead pass read {w}'s report: first in pass {first:?}"));
        let n = worker_end[i];
        c.need(n == 1, format!("{w} made exactly one request before its marker (its send's ack woke nothing): {n}"));
    }
    let ps = hk.send("kernel", json!({"type": "ps"})).await?;
    let provs: Vec<String> = quiet_ids.iter().map(|a| format!("{a}_prov")).collect();
    let mine: Vec<Value> = ps["tasks"].as_array().into_iter().flatten()
        .filter(|t| t["agent"].as_str().is_some_and(|a| quiet_ids.contains(&a) || provs.iter().any(|p| p == a))).cloned().collect();
    c.need(mine.is_empty(), format!("nothing is left in `ps`: {}", Value::Array(mine.clone())));
    Ok(())
}
