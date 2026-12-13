//! backends/provider_contract — what ai_core needs from a provider, measured through a
//! live AI agent on whichever backend plug `BACKEND` names.
//!
//! Why whole product: three live agents on a real backend plug are measured end to end: streaming on the agent's id, a call run, the pass ending `done/ok`, a cut, and no thinking stored in the rows.
//!
//! The wire probe (`wire_responses`) checks the endpoint alone; this checks the
//! provider AS THE KERNEL USES IT. Three agents on one kernel, one ask each:
//!
//!   ai         — reads a planted file through `notes` and reports the code word in it:
//!                tokens stream on its id, the call it wrote runs, the reply reaches
//!                it, the answer carries the word, the pass ends `done/ok`, and NO stored
//!                assistant row carries thinking;
//!   ai_cut     — the same backend with a 16-token budget: the send is taken, the cut
//!                main pass FAILS naming the cut (never a fake finish) and stores no
//!                assistant row;
//!   ai_cancel  — a long generation cancelled mid-stream through `ps` → `cancel` of the
//!                pass's request (its `complete` on the provider, #795): the pass closes
//!                `done/cancelled`, the token stream stops, nothing is left in flight.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::ctx_score;
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::grammar::think_open;
use fantastic_e2e::ai::mem_probe::{self, agent, AgentOpts, DONE};
use fantastic_e2e::ai::memstore;
use fantastic_e2e::ai::passes::{at_work, ps_rows};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::ai::sse::check;
use fantastic_e2e::fixtures::passes::Watch;
use fantastic_e2e::ai::wire;
use fantastic_e2e::host::{ensure_runtime, runtime, Faces, HostKernel};
use fantastic_e2e::oslayer;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "provider_contract", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AIS: [&str; 3] = ["ai", "ai_cut", "ai_cancel"];
/// A bound the model cannot finish a pass inside, thinking included.
const CUT_BUDGET: u64 = 16;

/// The reasons of `watch`'s `phase` status events (`done`: ok, cancelled; `failed`:
/// error, timeout, gave_up — #714).
fn reasons(watch: &Watch, phase: &str) -> Vec<Value> {
    watch.of("status").into_iter().filter(|e| e["phase"] == phase).map(|e| e["detail"]["reason"].clone()).collect()
}

/// LIVE BEFORE ITS FIRST EVENT: the watch answers once its subscription is up (no guessed
/// sleep before the first token).
async fn watch_on(k: &HostKernel, aid: &str) -> Result<Watch> {
    Watch::start(k.port, aid).await
}

fn reasons_text(v: &[Value]) -> String {
    fantastic_e2e::ai::proxy::quote_str(&Value::Array(v.to_vec()))
}

/// The kernel's task table (`ps`), without the `ps` call itself.
async fn tasks(k: &HostKernel) -> Result<Vec<Value>> {
    Ok(ps_rows(k).await?.into_iter().filter(|t| t["verb"] != "ps").collect())
}

fn is_err(v: &Value) -> bool {
    v.is_object() && fantastic_e2e::value::truthy(&v["error"])
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let blockers = bk.blockers();
    if !blockers.is_empty() {
        return Ok(Outcome::Fail(blockers.join("; ")));
    }
    let rt = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &rt)?;
    let work = oslayer::mkdtemp(&format!("{rt}_backend_contract_"))?;
    let faces = Faces { reach: ["work_fb", "notes", "cli", "user"].iter().chain(AIS.iter()).map(|s| (*s).to_string()).collect(), ..Faces::default() };
    let mut k = HostKernel::boot_with(&spec, &work, faces).await?;
    let out = steps(&k, &bk, &work).await;
    k.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out
}

async fn steps(k: &HostKernel, bk: &Backend, work: &std::path::Path) -> Result<Outcome> {
    let mut checks: Vec<(String, bool)> = Vec::new();
    let c = &mut checks;
    let code = format!("KITE-{}", token_hex(3));
    std::fs::write(work.join("probe_code.txt"), format!("The code word is {code}.\n"))?;
    mem_probe::files(k).await?;

    // ── ai: stream, call, reply, answer, stripped thinking ─────────────────
    let mut conn = agent(k, bk, "ai", AgentOpts::default()).await?;
    let spy = watch_on(k, "ai").await?;
    let task = format!("Read `probe_code.txt` through `notes` and tell the user the code word written in it. {DONE}");
    let capped = drive(k, &mut conn, &task, DriveOpts { client_id: "ai", via: Some("user") }).await?;
    let rows = memstore::rows_of(k, "ai", true).await?;
    let said = mem_probe::answers(&rows, 0);
    let toks = spy.of("token");
    // `drive` reports a chain that simply finished as `CHAIN ENDED — nothing in flight`;
    // only a runaway / no-progress / max-passes cap or a failed pass is a chain that did
    // not run to its end.
    let ended = capped.is_empty() || capped.starts_with("CHAIN ENDED");
    let trips = conn.trips();
    check(c, "ai: the chain ran to its end", ended && trips.is_empty(), &if capped.is_empty() { trips.last().cloned().unwrap_or_default() } else { capped.clone() });
    check(c, "ai: tokens streamed on its id", !toks.is_empty(), &format!("{} token events", toks.len()));
    check(c, "ai: a pass ended done/ok", reasons(&spy, "done").iter().any(|r| *r == "ok"), &reasons_text(&reasons(&spy, "done")));
    let reads: Vec<String> = ctx_score::calls_made(&rows, Some("notes"), Some("read"))
        .iter()
        .map(|c| c.payload["path"].as_str().unwrap_or("None").to_string())
        .collect();
    check(c, "ai: its call to notes.read ran", reads.iter().any(|r| r == "probe_code.txt"), &format!("{reads:?}"));
    check(c, "ai: the read reply reached it", mem_probe::seen(&rows, "probe_")?.contains("probe_code.txt"), "");
    check(c, "ai: the answer carries the code word", said.contains(&code), &code);
    let leaked: Vec<Value> = rows.iter().filter(|r| r["role"] == "assistant" && r["content"].as_str().is_some_and(|t| t.contains(think_open()))).map(|r| r["id"].clone()).collect();
    let thought = toks.iter().any(|e| e["text"].as_str().is_some_and(|t| t.contains(think_open())));
    check(
        c,
        "ai: no stored assistant row carries thinking",
        leaked.is_empty(),
        &format!("leaked={} (streamed thinking: {})", Value::Array(leaked), if thought { "yes" } else { "none seen" }),
    );
    let st = mem_probe::status(k, "ai").await?;
    println!("     reported_prompt_tokens={} calibration={}  (reported only)", fantastic_e2e::ai::proxy::quote_str(&st["reported_prompt_tokens"]), fantastic_e2e::ai::proxy::quote_str(&st["calibration"]));
    conn.close();

    // ── ai_cut: a main pass cut by the budget is an error, never a finish ──
    let mut record = Map::new();
    record.insert("max_tokens".into(), json!(CUT_BUDGET));
    let _cut = agent(k, bk, "ai_cut", AgentOpts { record, ..AgentOpts::default() }).await?;
    let spy_cut = watch_on(k, "ai_cut").await?;
    let res = wire::send(k, "ai_cut", json!({"type": "send", "text": "Explain in detail how rivers form.", "client_id": "ai_cut"})).await?;
    // THE SEND IS TAKEN, THE PASS ANSWERS LATER (#795): the send's settle is the message
    // stored; the cut pass ends with its own `failed` status, naming the cut, on the
    // agent's event stream. Bounded wait for it — never a pass by timeout.
    check(c, "ai_cut: the send was taken", !is_err(&res), &res.to_string().chars().take(120).collect::<String>());
    let failed = spy_cut.wait(|e| e["type"] == "status" && e["phase"] == "failed", 240.0).await;
    let err = spy_cut.of("status").iter().find(|e| e["phase"] == "failed").and_then(|f| f["detail"]["error"].as_str()).unwrap_or("").to_string();
    check(c, "ai_cut: the cut pass FAILED", failed, &reasons_text(&reasons(&spy_cut, "failed")));
    check(c, "ai_cut: the error names the cut", err.contains("max_tokens") || err.contains("max_output_tokens"), &err.chars().take(160).collect::<String>());
    check(c, "ai_cut: the pass closed failed/error", reasons(&spy_cut, "failed").iter().any(|r| *r == "error"), &reasons_text(&reasons(&spy_cut, "failed")));
    let cut_rows = memstore::rows_of(k, "ai_cut", true).await?;
    check(c, "ai_cut: no assistant row stored", !cut_rows.iter().any(|r| r["role"] == "assistant"), &format!("{} rows", cut_rows.len()));

    // ── ai_cancel: ps → cancel mid-stream ─────────────────────────────────
    let _cancel = agent(k, bk, "ai_cancel", AgentOpts::default()).await?;
    let spy_c = watch_on(k, "ai_cancel").await?;
    let sres = wire::send(
        k,
        "ai_cancel",
        json!({"type": "send", "client_id": "ai_cancel",
               "text": "Write a long, detailed 3000-word essay on the history of rivers. Call no tools."}),
    )
    .await?;
    check(c, "ai_cancel: the send was taken", !is_err(&sres), &sres.to_string().chars().take(120).collect::<String>());
    spy_c.wait(|e| e["type"] == "token", 240.0).await;
    let streaming = !spy_c.of("token").is_empty();
    check(c, "ai_cancel: streaming before the cancel", streaming, "");
    // THE PASS'S REQUEST is the task to cancel: a pass runs as steps (#795), and its
    // model call is a `complete` on the chat's provider — `ps` lists it there.
    let prov = wire::record(k, "ai_cancel").await?["provider_id"].as_str().unwrap_or_default().to_string();
    let live: Vec<Value> = tasks(k)
        .await?
        .into_iter()
        .filter(|t| t["verb"] == "complete" && (t["agent"] == prov.as_str() || t["agent"] == "ai_cancel"))
        .collect();
    let mut cancels = Vec::new();
    for t in &live {
        cancels.push(k.send("kernel", json!({"type": "cancel", "task_id": t["id"]})).await?.data);
    }
    check(
        c,
        "ai_cancel: ps listed its request and the cancel took it",
        !live.is_empty() && !cancels.iter().any(is_err),
        &format!(
            "live={:?} cancels={}",
            live.iter().map(|t| (t["agent"].as_str().unwrap_or(""), t["verb"].as_str().unwrap_or(""))).collect::<Vec<_>>(),
            Value::Array(cancels.clone()).to_string().chars().take(120).collect::<String>()
        ),
    );
    let closed = spy_c.wait(|e| e["type"] == "status" && matches!(e["phase"].as_str(), Some("done" | "failed")), 60.0).await;
    // an ABSENCE window, bounded: nothing may stream for 3 s after the cancel took (a
    // token already on the wire gets half a second to land)
    tokio::time::sleep(Duration::from_millis(500)).await;
    let settled = spy_c.of("token").len();
    // (the ABSENCE window itself: no event says no token came)
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let late = spy_c.of("token").len() - settled;
    check(c, "ai_cancel: the token stream stopped", streaming && late == 0, &format!("{late} tokens after cancel"));
    check(
        c,
        "ai_cancel: the pass closed done/cancelled",
        closed && reasons(&spy_c, "done").iter().any(|r| *r == "cancelled"),
        &reasons_text(&reasons(&spy_c, "done")),
    );
    let left: Vec<Value> = tasks(k).await?.into_iter().filter(|t| t["agent"] == prov.as_str() || t["agent"] == "ai_cancel").collect();
    check(c, "ai_cancel: nothing left in flight", left.is_empty() && !at_work(k, "ai_cancel").await?, &Value::Array(left).to_string());

    let n_ok = checks.iter().filter(|(_, ok)| *ok).count();
    let ok = n_ok == checks.len();
    Ok(Outcome::of(ok, format!("{n_ok}/{} contract checks on {}{}", checks.len(), bk.name, if ok { "" } else { " — see XX lines" })))
}
