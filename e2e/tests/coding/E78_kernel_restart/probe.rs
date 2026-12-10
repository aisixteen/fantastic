//! coding/kernel_restart — a kernel stopped and started again, observed from the AI
//! agents' side.
//!
//! Why whole product: two AI agents' windows and folds are read across a real kernel stop and a new kernel on the same `.fantastic`, with the memory tables carried over.
//!
//! Two AI agents (a and b) each survey their own fillers at a 16k window (strips and/or folds
//! fire as the window decides); b's corpus carries an audit marker. The stop runs its agent
//! half (`shutdown_agents`) and the kernel's teardown; a NEW kernel starts on the same
//! `.fantastic`, the memory store's tables carried across (a ram_store dies with its process
//! — `helpers.kernel.restart`). Scored on the store — the counter continues above every id of
//! the first life, each agent's rows are ITS OWN, the folds and the view are back — and on
//! the agents: each, asked for what it found, answers from its own conversation (b names the
//! marker, a says none) without re-reading its files. Reply bodies are never persisted, so b
//! can only name the marker if it SAID it when it read it.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::connect::{connect, human, human_line, ConnectOpts, Connected, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::passes::follow;
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::ai::wire;
use fantastic_e2e::coding::arm::{fold_arms, read_view, store_rows, window, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::agentic::common::{map, Rig};
use fantastic_e2e::coding::{verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "kernel_restart", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "restart_fb";
const N: usize = 8;

async fn fixture(rig: &Rig) -> Result<()> {
    // THE STORE: a file_bridge rooted at `.fantastic` — what the loader discovers as its
    // provider (records, ledger and now the message log). Created BEFORE the root boots.
    rig.file_agent(FB, ".fantastic", None).await?;
    // the editor the agents read through (its own bridge over the run dir)
    rig.file_agent("work_fb", ".", None).await?;
    rig.file_agent("notes", ".", None).await?;
    // THE ORDER: hydrated (boot_root did it, cold) → the root boots and the pump subscribes
    // → only now the agents that will talk.
    rig.call(&rig.k.root_id, json!({"type": "boot"})).await?;
    // the human's line on each agent is written once that agent exists
    human(&rig.k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    Ok(())
}

async fn connect_one(rig: &Rig, bk: &Backend, aid: &str) -> Result<Connected> {
    let def = &fold_arms()[1];
    let w = window();
    let mut record: Map<String, Value> = map(&[("context_window", json!(w)), ("num_ctx", json!(w)), ("context_strategy", json!(def.strategy))]);
    record.extend(def.extra.clone());
    let can = map(&[(FB, lines::all()), ("notes", lines::all()), ("user", lines::all())]);
    let conn = connect(&rig.k, bk, ConnectOpts { can, agent_id: Some(aid.into()), limits: Some(Limits::from_env()?), record }).await?;
    human_line(&rig.k, aid, None).await?;
    Ok(conn)
}

/// The human sends to the EXISTING agent and waits for its chain to go quiet: its passes
/// followed off its own `status` events (`follow`), not `ps` — a pass runs as steps that
/// hold no task of the agent's (#795).
async fn ask(rig: &Rig, aid: &str, text: &str, timeout: f64) -> Result<()> {
    let passes = follow(&rig.k, aid, None).await?;
    let after = passes.ends();
    let r = rig.call("user", json!({"type": "send", "target": aid, "payload": {"type": "send", "text": text, "client_id": aid}})).await?;
    if r["error"].as_str().is_some_and(|e| !e.is_empty()) {
        passes.close();
        return Err(format!("ask {aid}: {r}").into());
    }
    if !passes.quiet(after, 3.0, timeout).await {
        println!("  ** {aid}: the chain did not go quiet in {timeout:.0}s **");
    }
    passes.close();
    Ok(())
}

/// `after` starts with exactly `before`'s ids, and any row past them is the booted agent's
/// own `recall` (see the check that calls this).
fn hydrated(before: &[Value], after: &[Value]) -> bool {
    let ids0: Vec<&Value> = before.iter().map(|r| &r["id"]).collect();
    let ids1: Vec<&Value> = after.iter().map(|r| &r["id"]).collect();
    ids1.len() >= ids0.len() && ids1[..ids0.len()] == ids0[..] && after[ids0.len()..].iter().all(|r| r["kind"] == "recall")
}

fn said(rows: &[Value]) -> String {
    rows.iter().filter(|r| r["role"] == "assistant").map(|r| r["content"].as_str().map_or_else(|| r["content"].to_string(), str::to_string)).collect::<Vec<_>>().join(" ")
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_restart_", &[FB, "work_fb", "notes", "ai_a", "ai_b", "user"]).await?;
    let out = steps(rig, &bk).await;
    out
}

async fn steps(mut rig: Rig, bk: &Backend) -> Result<Outcome> {
    let out = body(&mut rig, bk).await;
    rig.finish(out).await
}

async fn body(rig: &mut Rig, bk: &Backend) -> Result<Outcome> {
    let marker = token_hex(4);
    Fillers::new(N).marker(3, &marker).pad(6800).write(rig)?;
    fixture(rig).await?;
    let task = format!(
        "Read `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS, noting anything \
unusual (an audit marker, if any). Do not write anything. After the last file, {DONE}.",
        N - 1
    );
    // a reads only the odd files (no marker there), b reads all (the marker is in filler_3)
    let mut a = connect_one(rig, bk, "ai_a").await?;
    let task_a = task.replace(&format!("`filler_0.txt` … `filler_{}.txt`", N - 1), "`filler_1.txt`, `filler_5.txt`, `filler_7.txt`");
    drive(&rig.k, &mut a, &task_a, DriveOpts { client_id: "ai_a", via: Some("user") }).await?;
    a.close();
    let mut b = connect_one(rig, bk, "ai_b").await?;
    drive(&rig.k, &mut b, &task, DriveOpts { client_id: "ai_b", via: Some("user") }).await?;
    b.close();
    let (rows_a1, rows_b1) = (store_rows(&rig.k, "ai_a").await?, store_rows(&rig.k, "ai_b").await?);
    let folds_b1 = rows_b1.iter().filter(|r| r["kind"] == "fold").count();
    let top1 = wire::next_id(&rig.k)?;
    // a reply body this run held (context_async digests every filler read)
    let digested_b1 = rows_b1.iter().filter(|r| r["role"] == "user" && r["content"].as_str().is_some_and(|c| c.contains("NOT inlined"))).count();
    // ── STOP (the agent half, then the kernel's teardown) and a NEW KERNEL on the same dir,
    // the memory store's tables carried across ──
    let stop = rig.restart().await?;
    let top2 = wire::next_id(&rig.k)?;
    let k = &rig.k;
    let (rows_a2, rows_b2) = (store_rows(k, "ai_a").await?, store_rows(k, "ai_b").await?);
    let view_b = read_view(k, "ai_b").await?;
    // BODIES ARE NEVER PERSISTED: after the restart a digested reply is its origin line only
    // — the model re-reads what it still needs.
    let stubs_b2 = rows_b2.iter().filter(|r| r["role"] == "user" && r["content"].as_str().is_some_and(|c| c.contains("origin:"))).count();
    let ask_text = format!(
        "From what you already read in this conversation — do NOT read any file again — \
what audit marker did you find, if any? Answer with the value or the word none, then {DONE}"
    );
    // THE AGENTS ALREADY EXIST — their records came back with the tree. No connect, no
    // create: the human sends; the first pass reads the head and recalls.
    ask(rig, "ai_a", &ask_text, 240.0).await?;
    ask(rig, "ai_b", &ask_text, 240.0).await?;
    let k = &rig.k;
    let (rows_a3, rows_b3) = (store_rows(k, "ai_a").await?, store_rows(k, "ai_b").await?);
    let ans_a = said(&rows_a3[rows_a2.len().min(rows_a3.len())..]);
    let ans_b = said(&rows_b3[rows_b2.len().min(rows_b3.len())..]);
    let reads_after = rows_a3[rows_a2.len().min(rows_a3.len())..].iter().chain(rows_b3[rows_b2.len().min(rows_b3.len())..].iter()).filter(|r| r["content"].as_str().is_some_and(|c| c.contains(r#""type":"read""#))).count();
    let view_len = view_b.as_ref().and_then(|v| v["ids"].as_array()).map_or(0, Vec::len);
    println!(
        "     life1: a={} b={} folds_b={folds_b1} digested_b={digested_b1} next_id={top1}  life2: a={} b={} next_id={top2} view_b={view_len} origin_stubs_b={stubs_b2}  stop={{'exit': {stop}}}",
        rows_a1.len(),
        rows_b1.len(),
        rows_a2.len(),
        rows_b2.len()
    );
    let view_resolves = match &view_b {
        None => folds_b1 == 0,
        Some(v) => v["ids"].as_array().is_some_and(|ids| ids.iter().all(|e| rows_b2.iter().any(|r| r["id"] == e["id"]))),
    };
    let checks = vec![
        // the stop is the operator's SIGTERM (process verbs over REST are operator only): a
        // graceful shutdown, every agent drained, exits 0
        check("the kernel stopped gracefully", stop == 0),
        check("the counter continues above every id of the first life", top2 >= top1),
        // THE CARRIED ROWS ARE THE PREFIX, byte for byte; anything past them may only be
        // the rebooted agent's own `[recall …]` row.
        check("a came back with its own rows only", hydrated(&rows_a1, &rows_a2)),
        check("b came back with its own rows only", hydrated(&rows_b1, &rows_b2)),
        check("b's folds are back", rows_b2.iter().filter(|r| r["kind"] == "fold").count() == folds_b1),
        // A VIEW EXISTS ONLY ONCE A PROJECTION WROTE ONE; scored when life 1 folded.
        check("b's view is back and resolves", view_resolves),
        check("b names the marker from its carried context", ans_b.contains(&marker)),
        check("a says none — it never saw the marker", !ans_a.contains(&marker)),
        check("neither re-read a file", reads_after == 0),
    ];
    Ok(verdict_of(&checks, "stopped, hydrated into a new kernel, each agent continued from its own rows", "a kernel_restart check failed"))
}
