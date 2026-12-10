//! kernel/chain_restart — a chain in flight survives a kernel KILL (#726, #733). NO MODEL.
//!
//! Why whole product: a chain in flight survives a kill of the kernel process; the sqlite memory file and the exec job are real and the restart is a new process.
//!
//! Two local OpenAI-compatible servers (`mocks`) play the model of a LEAD and a WORKER; the
//! kernel's own `vllm_backend` agents (ai_core) run on the PACKAGED rust host, every call
//! from the test through `web_rest`. An `exec_bridge` agent `ex` runs the slow job. The
//! kernel's memory store (its ledger and the AIs' rows) is a `sqlite_store`
//! (`stores/memory.db`: the `memory` record is rewritten while the kernel is stopped), so
//! what was flushed outlives the process.
//!
//!   1. the LEAD's work: it runs a 30 s job on `ex` (`run`): the call is out;
//!   2. the WORKER sends the lead a message: acked at once once stored (#795), and the lead
//!      reads it in a pass of its own while the job runs — nothing is held;
//!   3. the kernel process group is KILLED (SIGKILL: no hook, no drain) and a NEW kernel
//!      booted on the same folder.
//!
//! Checks: the kernel's own rows in the store hold a `settle` for the cut call (`cancelled`,
//! the restart's error: a dead letter) and every call of the first life is settled; the
//! lead's first request after the restart tells it its job's reply will not come (`[reply to
//! <pid> · ex run] … dead letter <pid>; resend or drop`); the worker's message was not cut
//! (its ack is stored, and the worker is told nothing); the lead's work goes on: it resends
//! the job and its next request carries the job's output.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::pyexec::allowed_dash_c;
use fantastic_e2e::kernel_fx::sqlite_kill::{kill_group_and_wait, make_memory_durable, DB};
use fantastic_e2e::kernel_fx::{last_user, until};
use fantastic_e2e::lines::{all};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::cut;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "chain_restart", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const LEAD: &str = "lead";
const WORKER: &str = "worker";
const EX: &str = "ex";
const RECALL_MARK: &str = "rebuilding your own working context";
const SLOW: &str = "__import__('time').sleep(30)";
const HEAD_OK: &str = "The head is fine as it is.";

fn user_of(req: &Value) -> String {
    req["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|m| m["role"] == "user")
        .map(|m| m["content"].as_str().map_or_else(|| m["content"].to_string(), str::to_string))
        .unwrap_or_default()
}

fn run_call(py: &str, program: &str) -> String {
    send_text(EX, &json!({"type": "run", "command": py, "args": ["-c", program]}))
}

/// The last user message of the first request carrying `needle`, waited for.
async fn asked(m: &Mock, needle: &str, bound: u64) -> String {
    let hit = |m: &Mock| m.passes().iter().map(last_user).find(|u| u.contains(needle) && !u.contains(RECALL_MARK));
    // re-read the moment a request lands at the mock (its arrival event); `bound` the guard
    m.until(|m| hit(m).is_some(), Duration::from_secs(bound)).await;
    hit(m).unwrap_or_default()
}

async fn until_msg(what: &str, bound: u64, hk: &HostKernel, f: impl Fn(&Value) -> bool, via: &str) -> Result<bool> {
    let ok = until(Duration::from_secs(bound), || async {
        let st = hk.send(via, json!({"type": "status"})).await?;
        Ok(f(&st))
    })
    .await?;
    if !ok {
        println!("  (waited {bound}s for {what})");
    }
    Ok(ok)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let lead_m = Mock::vllm("mock-lead").await?;
    let work_m = Mock::vllm("mock-worker").await?;
    let work = oslayer::mkdtemp("e2e-chain-restart-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&spec, &work, &mut hk, &lead_m, &work_m, &mut c).await;
    hk.close().await;
    lead_m.stop();
    work_m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn make_ai(hk: &HostKernel, c: &mut Checks, aid: &str, mock: &Mock, can: Value) -> Result<()> {
    let prov = format!("{aid}_prov");
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": prov, "endpoint": mock.url(),
                       "model": mock.model(), "kv_slots": 4, "kv_overflow": "evict", "context_window": 262144,
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == prov.as_str(), format!("create {prov}: {}", cut(&rec.to_string(), 200)));
    let mut can = can;
    can.as_object_mut().expect("a map").insert(prov.clone(), provider());
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": aid, "provider_id": prov,
                       "model": mock.model(), "max_tokens": 8192, "context_window": 262144,
                       "memory_store_id": "memory", "can": can}))
        .await?;
    c.need(rec["id"] == aid, format!("create {aid}: {}", cut(&rec.to_string(), 200)));
    Ok(())
}

async fn steps(spec: &fantastic_e2e::host::KernelSpec, work: &Path, hk: &mut HostKernel, lead_m: &Mock, work_m: &Mock, c: &mut Checks) -> Result<()> {
    let token = fantastic_e2e::ws::token("t");
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let resumed = format!("print('resumed-{token}')");
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": EX, "cwd": work.display().to_string(),
                       "env": {}, "allowed": [allowed_dash_c(&py)]}))
        .await?;
    c.need(rec["id"] == EX, format!("create {EX}: {}", cut(&rec.to_string(), 200)));

    // every line is the caller's own; the worker's names the lead, so it comes second
    make_ai(hk, c, LEAD, lead_m, json!({"memory": all(), EX: all()})).await?;
    make_ai(hk, c, WORKER, work_m, json!({"memory": all(), LEAD: all()})).await?;

    // the kernel's ledger and the AIs' rows go to a durable store
    hk.close().await;
    make_memory_durable(work)?;
    *hk = HostKernel::boot(spec, work).await?;
    let refl = hk.send("memory", json!({"type": "reflect"})).await?;
    c.need(refl["durable"] == true && refl["path"] == DB, format!("the kernel's ledger store is a sqlite_store: {}", cut(&refl.to_string(), 200)));

    // 1 · the lead's chain: a slow job is out
    {
        let (tk, py, slow) = (token.clone(), py.clone(), SLOW.to_string());
        lead_m.set_responder(move |req| {
            let u = user_of(req);
            if u.contains(RECALL_MARK) {
                return Some(HEAD_OK.into());
            }
            u.contains(&format!("Run the slow job ({tk})")).then(|| run_call(&py, &slow))
        });
    }
    let r = hk.send_timeout(LEAD, json!({"type": "send", "text": format!("Run the slow job ({token}).")}), Duration::from_secs(60)).await?;
    c.need(!fantastic_e2e::value::truthy(&r["error"]), format!("the lead takes the task: {}", cut(&r.to_string(), 200)));
    let running = until_msg("the slow job", 30, hk, |st| st["jobs"].as_array().is_some_and(|j| j.iter().any(|j| j["status"] == "running")), EX).await?;
    c.need(running, "the lead's slow job is running on ex");

    // 2 · the worker's message to the lead: acked, and read by the lead at once
    {
        let tk = token.clone();
        work_m.set_responder(move |req| {
            let u = user_of(req);
            if u.contains(RECALL_MARK) {
                return Some(HEAD_OK.into());
            }
            u.contains(&format!("Ask the lead ({tk})")).then(|| {
                send_text(LEAD, &json!({"type": "send", "text": format!("QUESTION-{tk}")}))
            })
        });
    }
    let r = hk.send_timeout(WORKER, json!({"type": "send", "text": format!("Ask the lead ({token}).")}), Duration::from_secs(60)).await?;
    c.need(!fantastic_e2e::value::truthy(&r["error"]), format!("the worker takes the task: {}", cut(&r.to_string(), 200)));
    c.need(!asked(lead_m, &format!("QUESTION-{token}"), 30).await.is_empty(),
           "the lead reads the worker's message in a pass of its own while its job runs");
    // the call rows are in the store before the kill: the flusher's own marker says so, not a beat
    // (a wait, not a check: a marker late past its 10 s guard is said and the run goes on)
    if !matches!(hk.flushed(Duration::from_secs(10)).await, Ok(true)) {
        println!("  [flush] the marker did not land in 10 s before the kill");
    }

    // 3 · KILL the kernel; a new one on the same folder
    let dead = kill_group_and_wait(hk).await;
    c.need(dead, "the first kernel process is killed");
    hk.close().await;
    let (n_lead, n_work) = (lead_m.pass_count(), work_m.pass_count());

    // a restarted agent first asks its model to rebuild its working context from the rows
    // it read back: answered apart, it takes no scripted answer
    {
        let (py, resumed) = (py.clone(), resumed.clone());
        lead_m.set_responder(move |req| {
            let u = user_of(req);
            if u.contains(RECALL_MARK) {
                return Some(HEAD_OK.into());
            }
            u.contains("[restart]").then(|| run_call(&py, &resumed))
        });
    }
    work_m.set_responder(|req| user_of(req).contains(RECALL_MARK).then(|| HEAD_OK.to_string()));
    *hk = HostKernel::boot(spec, work).await?;
    c.need(work.join(DB).is_file(), format!("the ledger file is on disk: {DB}"));

    // the lead is told: its job's reply will not come
    let lead_told = asked(lead_m, "[restart]", 90).await;
    println!("  lead was told: {:?}", cut(&lead_told, 600));
    let job = Regex::new(r"\[reply to (\d+) · ex run\] no reply will come → dead letter (\d+); resend or drop")?.captures(&lead_told).map(|m| (m[1].to_string(), m[2].to_string()));
    c.need(job.as_ref().is_some_and(|(a, b)| a == b), "the lead is told its job's reply will not come: a dead letter to resend or drop");
    c.need(!lead_told.contains(&format!("from {WORKER} · dead letter")), "the worker's message was not cut: it was stored and read before the kill");

    // THE RECORDS (the `ledger` verb is scoped to its caller, here the `rest` leg): the
    // kernel's own rows in the store hold a `settle` for both cut calls, `cancelled` with
    // the restart's error, and every call of the first life has its settle
    // the second life's rows are in the store before the read: the marker, not a beat (a
    // wait, not a check: a marker late past its 10 s guard is said and the read goes on)
    if !matches!(hk.flushed(Duration::from_secs(10)).await, Ok(true)) {
        println!("  [flush] the marker did not land in 10 s before the read");
    }
    let dump = hk.send("memory", json!({"type": "dump"})).await?;
    let krows: Vec<Value> = dump["tables"]["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["owner"].as_str().unwrap_or("").ends_with("|kernel"))
        .map(|r| if r["row"].is_object() { r["row"].clone() } else { json!({}) })
        .collect();
    let settles: Vec<&Value> = krows.iter().filter(|r| r["kind"] == "settle").collect();
    let job_id: Option<i64> = job.as_ref().and_then(|(a, _)| a.parse().ok());
    let st = job_id.and_then(|j| settles.iter().find(|r| r["parent"].as_i64() == Some(j)).copied());
    let oc = st.map(|s| s["outcome"].clone()).unwrap_or(json!({}));
    c.need(oc["status"] == "cancelled" && oc["error"].to_string().contains("cut by the restart"),
           format!("the job is a dead letter on the kernel's records: {}", cut(&st.map_or("None".into(), Value::to_string), 300)));
    let settled: HashSet<i64> = settles.iter().filter_map(|r| r["parent"].as_i64()).collect();
    let stale: Vec<Value> = match job_id {
        Some(j) => krows
            .iter()
            .filter(|r| r["kind"] == "call" && !fantastic_e2e::value::truthy(&r["internal"]) && r.get("attempts").is_some()
                && r["id"].as_i64().unwrap_or(0) <= j && !r["id"].as_i64().is_some_and(|i| settled.contains(&i)))
            .map(|r| r["id"].clone())
            .collect(),
        None => Vec::new(),
    };
    c.need(!krows.is_empty() && stale.is_empty(),
           format!("every call of the first life is settled on the records: {} kernel rows, unsettled {:?}", krows.len(), &stale[..stale.len().min(10)]));

    // the lead's chain goes on: the resent job is answered
    let back = asked(lead_m, &format!("resumed-{token}"), 90).await;
    c.need(!back.is_empty() && back.contains("ex run"), format!("the lead's chain goes on: its resent job's reply reaches it: {:?}", cut(&back, 300)));
    let ok = until(Duration::from_secs(90), || async { hk.quiet(&[LEAD, WORKER, EX]).await }).await?;
    if !ok {
        println!("  (waited 90s for the chains to settle)");
    }
    c.need(ok, "the chains settle after the restart");
    let after_l: Vec<String> = lead_m.passes().iter().skip(n_lead).map(last_user).filter(|u| !u.contains(RECALL_MARK)).collect();
    c.need(after_l.iter().filter(|u| u.contains("[restart]")).count() == 1, "the lead is told once");
    let after_w: Vec<String> = work_m.passes().iter().skip(n_work).map(last_user).filter(|u| !u.contains(RECALL_MARK)).collect();
    c.need(after_w.iter().filter(|u| u.contains("[restart]")).count() == 0, "the worker is told nothing: its message was acked and read");
    Ok(())
}
