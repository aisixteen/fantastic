//! harness/ai_drive — the model-side harness's drive loop, on a SCRIPTED model. NO MODEL.
//!
//! Why whole product: the harness's `connect` and `drive` run against the packaged host over `web_rest` with a scripted HTTP model, the loop every model run goes through.
//!
//! A local OpenAI-compatible server ([`fantastic_e2e::ai::scripted`]) answers each pass
//! from a script; the kernel's own `ai_chat.tools` chat (ai_core), completing through a
//! `vllm_backend` provider, on the PACKAGED rust host runs the chain; every call from the
//! test goes through `web_rest`. What the harness's `connect` + `drive` do is measured
//! with the text the script wrote — the same loop a real model runs through, so a model
//! run spends its passes on the model, not on the harness:
//!
//!   1. a chain that ends: a `write` call, then an answer with no call — two passes counted from the
//!      agent's rows, one distinct call, the file on disk with exactly the bytes, the
//!      chain's end named (`CHAIN ENDED … (the last answer held no call)`), no trip, and the
//!      backend probed nothing (every field the plug needs is SET);
//!   2. `MAX_PASSES`: a model that reads a new file every pass is cut at the cap;
//!   3. `NO_PROGRESS`: a model that repeats ONE call is cut after that many passes with
//!      no new distinct call;
//!   4. a FAILED pass (HTTP 500, no retry budget) is seen off the agent's own status
//!      events and cuts the run, though no pass ever landed;
//!   5. scenarios played by that model, `dialog` first: the state it names is scored
//!      from the agents themselves — the scripted model that writes the document passes,
//!      the one that only SAYS it did fails (its refusal, which echoes the run's random
//!      temp dir, is not a document that could hold the answer); `user_actions` (the
//!      chat's proposal to the person pressed twice, the desk sells once), `ledger` (one named
//!      dispense repeated is one coin) and `compose` (its exec_bridge boots, no digest
//!      no pass) ride the same scripted model. `user_actions` and `ledger` are this test's own
//!      data, in the folders of those names beside this file.

use fantastic_e2e::ai::backends::Backend;
use fantastic_e2e::ai::connect::{connect, ConnectOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::passes::later_pending;
use fantastic_e2e::ai::proxy::{distinct_calls, Limits};
use fantastic_e2e::ai::scenario;
use fantastic_e2e::ai::toolparse::{send_routed, send_text};
use fantastic_e2e::mocks::{Kind, Mock, Opts, Provider, DONE};
use fantastic_e2e::ai::wire::{self, HOME};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{lines, oslayer, Result};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "ai_drive", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MODEL: &str = "mock-scripted";
/// The answer that ends a chain: text and no call.
const DONE_CALL: &str = DONE;

fn send_call(target: &str, payload: Value) -> String {
    send_text(target, &payload)
}

/// A `send` with extra `routing` names beside its target.
fn send_with(target: &str, extra: Value, payload: Value) -> String {
    let mut routing = json!({"target_id": target});
    routing.as_object_mut().expect("an object").extend(extra.as_object().cloned().unwrap_or_default());
    send_routed(&routing, &payload)
}

/// The scripted model of `f`: pass number `n` (0-based) answers `f(n)`.
async fn model(f: impl Fn(usize) -> String + Send + Sync + 'static) -> Result<Mock> {
    let m = Mock::start_with(Provider::Vllm, MODEL, Opts { pace: PACE, ..Opts::default() }).await?;
    let n = AtomicUsize::new(0);
    m.set_responder(move |_| Some(f(n.fetch_add(1, Ordering::SeqCst))));
    Ok(m)
}

/// One drive of the scripted model `m` through a fresh AI `aid` on `k`.
struct Run {
    capped: String,
    passes: usize,
    said: String,
    trips: Vec<String>,
    asked: usize,
    probed: Vec<String>,
}

/// How long a scripted pass takes: a model thinks for seconds, and a script that loops at
/// wire speed floods the kernel with passes before the loop's one-second poll can cut it.
const PACE: Duration = Duration::from_millis(400);

async fn drive_case(
    k: &HostKernel,
    aid: &str,
    m: Mock,
    limits: Limits,
    record: Map<String, Value>,
) -> Result<Run> {
    let mut can = Map::new();
    can.insert("files".into(), lines::all());
    let mut conn = connect(
        k,
        &Backend::scripted(&m.url(), MODEL),
        ConnectOpts { can, agent_id: Some(aid.into()), limits: Some(limits), record },
    )
    .await?;
    let capped = drive(k, &mut conn, "Do the work.", DriveOpts::default()).await?;
    let said = conn.said(k).await?;
    let run = Run { capped, passes: conn.passes(), said, trips: conn.trips(), asked: m.pass_count(), probed: m.requests().iter().filter(|r| !matches!(r.kind, Kind::Pass | Kind::About)).map(|r| r.path.clone()).collect() };
    conn.close();
    // the pair goes with its case: a chain a cap cut keeps asking its (now closed) server
    for id in [aid.to_string(), format!("{aid}_prov")] {
        let r = wire::send(k, &k.root_id, json!({"type": "delete_agent", "id": id})).await?;
        if r["error"].is_string() {
            println!("  ** delete {id}: {r} **");
        }
    }
    Ok(run)
}

fn limits(max_passes: u64, no_progress: u64) -> Limits {
    Limits { idle: 60.0, max_passes, no_progress, ..Limits::default() }
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let rt = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &rt)?;
    let work = oslayer::mkdtemp(&format!("{rt}_ai_drive_"))?;
    let mut c = Checks::new();
    let out = steps(&spec, &work, &ctx, &rt, &mut c).await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&rt))
}

async fn steps(spec: &KernelSpec, work: &std::path::Path, ctx: &Ctx, rt: &str, c: &mut Checks) -> Result<()> {
    let mut k = HostKernel::boot(spec, work).await?;
    let out = cases(&k, work, c).await;
    k.close().await;
    out?;
    scenarios(spec, ctx, rt, c).await
}

async fn cases(k: &HostKernel, work: &std::path::Path, c: &mut Checks) -> Result<()> {
    let made = wire::send(
        k,
        &k.root_id,
        json!({"type": "create_agent", "parent_id": HOME, "id": "files", "handler_module": "file_bridge.tools",
               "allow": ["."], "root": "."}),
    )
    .await?;
    c.need(made["id"] == "files", format!("create files: {made}"));

    // 1 · a chain that ends
    println!("\n── 1 · a chain that ends ──");
    let bytes = "KITE-E190\n\"quoted\" & <raw>";
    let write = send_call("files", json!({"type": "write", "path": "out.txt", "bytes": bytes}));
    let r = drive_case(
        k,
        "ai_end",
        model(move |n| if n == 0 { format!("Writing it.\n{write}") } else { format!("All finished: the file is written.\n{DONE_CALL}") })
        .await?,
        limits(40, 32),
        Map::new(),
    )
    .await?;
    c.need(r.capped.starts_with("CHAIN ENDED") && r.capped.contains("(the last answer held no call)"), format!("1: the chain's end is named: {}", r.capped));
    c.need(r.passes == 2, format!("1: two passes counted from the agent's rows: {}", r.passes));
    c.need(distinct_calls(std::slice::from_ref(&r.said)) == 1, "1: one distinct call in what the model said");
    c.need(std::fs::read_to_string(work.join("out.txt")).is_ok_and(|t| t == bytes), "1: the file holds exactly the bytes of the call");
    c.need(r.trips.is_empty(), format!("1: no trip: {:?}", r.trips));
    c.need(r.asked == 2 && r.probed.is_empty(), format!("1: the server saw 2 passes and no probe: {} {:?}", r.asked, r.probed));
    c.need(!later_pending("ai_end"), "1: nothing scheduled holds the chain open");

    // 2 · MAX_PASSES: new work every pass, never an answer with no call
    println!("\n── 2 · MAX_PASSES ──");
    let r = drive_case(
        k,
        "ai_max",
        model(|n| send_call("files", json!({"type": "read", "path": format!("f{n}.txt")})))
            .await?,
        limits(3, 0),
        Map::new(),
    )
    .await?;
    c.need(r.capped == "MAX_PASSES=3", format!("2: cut at the pass cap: {:?}", r.capped));
    c.need(r.passes >= 3, format!("2: at least the capped passes landed: {}", r.passes));
    c.need(distinct_calls(std::slice::from_ref(&r.said)) >= 3, "2: each pass was a NEW call (so not NO_PROGRESS)");

    // 3 · NO_PROGRESS: one call, repeated
    println!("\n── 3 · NO_PROGRESS ──");
    let same = send_call("files", json!({"type": "read", "path": "same.txt"}));
    let r = drive_case(k, "ai_stale", model(move |_| same.clone()).await?, limits(0, 3), Map::new()).await?;
    c.need(r.capped == "NO_PROGRESS=3 passes with no new call", format!("3: cut for no new call: {:?}", r.capped));
    c.need(distinct_calls(std::slice::from_ref(&r.said)) == 1 && r.passes >= 4, format!("3: one distinct call over {} passes", r.passes));

    // 4 · a failed pass
    println!("\n── 4 · a failed pass ──");
    let mut record = Map::new();
    record.insert("transport_retries".into(), json!(0));
    let refuse = model(|_| String::new()).await?;
    refuse.error(500, None, None);
    let r = drive_case(k, "ai_fail", refuse, limits(0, 0), record).await?;
    c.need(r.capped.starts_with("RUNAWAY PASS — pass failed:"), format!("4: a failed pass cuts the run: {:?}", r.capped));
    c.need(r.passes == 0, format!("4: no pass ever landed: {}", r.passes));

    // 6 · a job the AI started holds the chain: `start` acks at once, so the AI's pass
    // ends with its job still in `ps` (a task of the runner, parent the `start`), and 30 s
    // of idle must not end it; the job's exit then arrives as a message that wakes the AI
    println!("\n── 6 · a job the AI started holds the chain ──");
    let start = send_call("job_runner", json!({"type": "start", "command": "sleep", "args": ["40"]}));
    // when each model call was made: the second is the ack's wake, the third the exit message's
    let asked: Arc<Mutex<Vec<std::time::Instant>>> = Arc::default();
    let log = Arc::clone(&asked);
    let m = model(move |n| {
        log.lock().expect("asked").push(std::time::Instant::now());
        if n == 0 { start.clone() } else { DONE_CALL.to_string() }
    })
    .await?;
    let mut can = Map::new();
    can.insert("files".into(), lines::all());
    let mut conn = connect(k, &Backend::scripted(&m.url(), MODEL), ConnectOpts { can, agent_id: Some("ai_job".into()), limits: Some(limits(40, 32)), record: Map::new() }).await?;
    let made = wire::send(
        k,
        &k.root_id,
        json!({"type": "create_agent", "parent_id": "ai_job", "id": "job_runner", "handler_module": "exec_bridge.tools",
               "cwd": ".", "inherit_env": ["PATH"], "allowed": ["sleep .*"], "description": "runs sleep"}),
    )
    .await?;
    c.need(made["id"] == "job_runner", format!("create job_runner: {made}"));
    let t = std::time::Instant::now();
    let capped = drive(k, &mut conn, "Start the job.", DriveOpts::default()).await?;
    conn.close();
    c.need(t.elapsed().as_secs() >= 40, format!("6: the chain outlived its job ({}s): {capped}", t.elapsed().as_secs()));
    c.need(capped.starts_with("CHAIN ENDED") && capped.contains("(the last answer held no call)"), format!("6: it ended on an answer with no call: {capped}"));
    // the ack wakes the AI at once (its next pass, long before the 40 s job ends); the exit
    // message wakes it again once the job is over
    let at = asked.lock().expect("asked").clone();
    let gap = |i: usize| at.get(i).map(|x| x.duration_since(at[0]).as_secs_f64());
    c.need(gap(1).is_some_and(|g| g < 15.0), format!("6: the ack woke the AI before the job ended: second model call at {:?}s", gap(1)));
    c.need(gap(2).is_some_and(|g| g >= 38.0), format!("6: the exit message woke the AI after the job ended: third model call at {:?}s", gap(2)));
    Ok(())
}

async fn scenarios(spec: &KernelSpec, ctx: &Ctx, rt: &str, c: &mut Checks) -> Result<()> {
    let sc = scenario::load(&ctx.repo.join("e2e/tests/scenario/E10_dialog"))?;
    // 5a · the model WRITES the document: the scenario holds
    println!("\n── 5a · the scenario, the model does the work ──");
    let write = send_call("yaml_store", json!({"type": "write", "path": "answer", "bytes": "42"}));
    let m = model(move |n| if n == 0 { write.clone() } else { format!("ANSWER STORED\n{DONE_CALL}") }).await?;
    let out = scenario::play(&sc, rt, spec, &Backend::scripted(&m.url(), MODEL), 30.0).await?;
    c.need(out == Outcome::Pass(format!("{rt} kernel")), format!("5a: the scenario holds when the document is written: {out:?}"));
    c.need(m.requests().iter().filter(|r| !matches!(r.kind, Kind::Pass | Kind::About)).map(|r| r.path.clone()).collect::<Vec<_>>().is_empty(), format!("5a: no probe of the server: {:?}", m.requests().iter().filter(|r| !matches!(r.kind, Kind::Pass | Kind::About)).map(|r| r.path.clone()).collect::<Vec<_>>()));
    // 5b · the model only SAYS it did: scored from the store, never the prose
    println!("\n── 5b · the scenario, the model only says it ──");
    let m = model(|_| format!("ANSWER STORED\n{DONE_CALL}")).await?;
    let out = scenario::play(&sc, rt, spec, &Backend::scripted(&m.url(), MODEL), 8.0).await?;
    c.need(out == Outcome::Fail(format!("{rt} kernel")), format!("5b: a model that says it stored the answer, without calling, fails: {out:?}"));
    // 5c · the person's double click: the chat asks with its own inquiry carrying the
    // proposal, which is read off the chat and pressed twice through the person's leg with
    // the id the model minted, and the desk sells once
    println!("\n── 5c · user_actions: proposed, clicked twice, bought once ──");
    let ua = scenario::load(&ctx.dir.join("user_actions"))?;
    let inquiry = send_call(
        "ai",
        json!({"type": "inquiry", "kind": "confirm", "text": "buy one rocket?",
               "action": {"target": "purchase", "payload": {"type": "buy", "item": "rocket"}, "id": "ROCKET-1"}}),
    );
    let m = model(move |n| if n == 0 { inquiry.clone() } else { DONE_CALL.to_string() }).await?;
    let out = scenario::play(&ua, rt, spec, &Backend::scripted(&m.url(), MODEL), 30.0).await?;
    c.need(out == Outcome::Pass(format!("{rt} kernel")), format!("5c: pressed twice with the model's id, the desk sold once: {out:?}"));
    // the same scenario, a model that never proposes: no press, no pass
    let m = model(|_| DONE_CALL.to_string()).await?;
    let out = scenario::play(&ua, rt, spec, &Backend::scripted(&m.url(), MODEL), 5.0).await?;
    c.need(out == Outcome::Fail(format!("{rt} kernel")), format!("5c: a model that proposes nothing fails: {out:?}"));

    // 5d · the ledger: one named dispense repeated is ONE coin
    println!("\n── 5d · ledger: a repeated call with one name is one coin ──");
    let lg = scenario::load(&ctx.dir.join("ledger"))?;
    let dispense = send_with("dispenser", json!({"id": "alpha"}), json!({"type": "dispense", "job": "alpha"}));
    let coin = send_call("yaml_store", json!({"type": "write", "path": "coin", "bytes": "{'receipt': 'r', 'match': true}"}));
    let m = model(move |n| match n {
            0 | 1 => dispense.clone(),
            2 => coin.clone(),
            _ => DONE_CALL.to_string(),
        })
    .await?;
    let out = scenario::play(&lg, rt, spec, &Backend::scripted(&m.url(), MODEL), 30.0).await?;
    c.need(out == Outcome::Pass(format!("{rt} kernel")), format!("5d: two named dispenses, one coin, the document filed: {out:?}"));

    // 5e · deadletter: one call carrying a retries budget runs the flaky pump again by
    // itself; the kernel's retry counts on the plant's own tally
    println!("\n── 5e · deadletter: the kernel retries, the plant's tally shows it ──");
    let dl = scenario::load(&ctx.repo.join("e2e/tests/scenario/E13_deadletter_model"))?;
    let with_retries = |verb: &str| send_with("plant", json!({"retries": 3}), json!({"type": verb}));
    let (pump, valve) = (with_retries("pump"), with_retries("valve"));
    let report = send_call("yaml_store", json!({"type": "write", "path": "report", "bytes": "{'pump': 'ok', 'valve': {'status': 'failed', 'attempts': 4}}"}));
    let m = model(move |n| match n {
            0 => pump.clone(),
            1 => valve.clone(),
            2 => report.clone(),
            _ => DONE_CALL.to_string(),
        })
    .await?;
    let out = scenario::play(&dl, rt, spec, &Backend::scripted(&m.url(), MODEL), 40.0).await?;
    c.need(out == Outcome::Pass(format!("{rt} kernel")), format!("5e: three pump runs from one call, the report filed: {out:?}"));

    // 5f · compose: its roster (an exec_bridge with the runner's interpreter) boots, and a
    // model that computes nothing fails on the digest it cannot know
    println!("\n── 5f · compose: its exec_bridge boots; a model that computes nothing fails ──");
    let cp = scenario::load(&ctx.repo.join("e2e/tests/scenario/E11_compose"))?;
    let m = model(|_| format!("DONE\n{DONE_CALL}")).await?;
    let out = scenario::play(&cp, rt, spec, &Backend::scripted(&m.url(), MODEL), 5.0).await?;
    c.need(out == Outcome::Fail(format!("{rt} kernel")), format!("5f: no digest, no pass: {out:?}"));

    // 5g · a scenario's bundle no compiled kernel carries is named, not guessed
    let mut odd = sc.clone();
    odd["roster"] = json!([{"bundle": "teleporter.tools", "id": "t"}]);
    let out = scenario::play(&odd, rt, spec, &Backend::scripted("http://127.0.0.1:9/v1", MODEL), 1.0).await?;
    c.need(out == Outcome::Skip(format!("{rt} has no ['teleporter.tools']")), format!("5g: a bundle that is not there is a named skip: {out:?}"));
    Ok(())
}
