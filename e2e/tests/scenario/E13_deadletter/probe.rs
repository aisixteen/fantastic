//! scenario/E13_deadletter, the deadline case — a call past its deadline goes to the dead
//! letter; a message to a busy AI is acked, never held (#795). NO MODEL.
//!
//! Why whole product: the 3 s `send_timeout` written into the state folder before boot is read by the packaged host, and a call past its deadline goes to the dead letter with two live model servers.
//!
//! Two local OpenAI-compatible servers play the model of a LEAD and a WORKER; the kernel's
//! own `vllm_backend` agents (ai_chat) run on the PACKAGED rust host, every call from the
//! test through `web_rest`. The root record carries `send_timeout: 3`, written into the
//! state folder before boot (an operator's hand edit: no agent may update the root). Each
//! chat holds its own lines: the store, its provider, and the lead `send` on the worker and
//! `sleep` on a `slow_probe` agent; the worker holds none on the lead, so a send from it is
//! the unknown answer.
//!
//!   1. the WORKER is busy: its scripted answer is slow (`SLOW` s);
//!   2. `status` on the busy worker answers at once (never queued behind the pass);
//!   3. the LEAD sends the busy worker `PING-<token>`: it is acked at once, once stored (the
//!      ack, `<accepted>true</accepted>` and no dead letter, is a row of the lead's that wakes
//!      no pass), and the worker reads it in ONE pass after its slow one;
//!   4. the lead calls `slow sleep` (longer than the deadline): at 3 s the call goes to the
//!      dead letter and the lead is told `hit its 3.0s deadline → dead letter <pid>; resend
//!      or drop`;
//!   5. the lead resends (`timeout` 30) and drops the dead letter
//!      (`ack_deadletter`); the resend is answered inside it, its reply reaching the lead once.
//!
//! A second part (#568): the kernel's ledger store becomes a `sqlite_store`
//! (`stores/memory.db`: the `memory` record is rewritten while the kernel is stopped), and
//!   6. the lead's slow call passes the deadline again: a dead letter on the sqlite ledger,
//!      the lead is told its id;
//!   7. the kernel is stopped and a NEW one booted on the same folder; the lead (its own
//!      `ledger` call: the ledger is scoped to its caller) sees the dead letter, `timed_out`,
//!      with the same id, and resends the call: its reply reaches the lead once. The lead's
//!      `ack_deadletter` after the restart is printed, not required.

use fantastic_e2e::ai::toolparse::{send_routed, send_text};
use fantastic_e2e::fixtures::{provider, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::{content_text, idle, last_user, passes_at_least, until};
use fantastic_e2e::lines::{all, call, is_unknown};
use fantastic_e2e::mocks::{Mock, Plan};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "deadletter_deadline", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const LEAD: &str = "lead";
const WORKER: &str = "worker";
const SLOWP: &str = "slow";
const RECALL_MARK: &str = "rebuilding your own working context";
const DB: &str = "stores/memory.db";
const SLOW: f64 = 8.0;
/// The slow call's length: past the 3 s deadline, well inside the resend's 30 s.
const NAP: u64 = 5;
const DONE: &str = "finished";

/// The last user message of a request body, as text.
fn last_user_of(req: &Value) -> String {
    req["messages"].as_array().into_iter().flatten().rev().find(|m| m["role"] == "user").map(|m| content_text(&m["content"])).unwrap_or_default()
}

fn send_call(text: &str) -> String {
    send_text(WORKER, &json!({"type": "send", "text": text}))
}

fn sleep_call(timeout: &str) -> String {
    let mut routing = json!({"target_id": SLOWP});
    if !timeout.is_empty() {
        routing["timeout"] = serde_json::from_str(timeout).unwrap_or_else(|_| json!(timeout));
    }
    send_routed(&routing, &json!({"type": "sleep", "seconds": NAP}))
}

fn ack_call(root: &str, pid: &str) -> String {
    format!("\n{}", send_text(root, &json!({"type": "ack_deadletter", "id": pid})))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let lead_m = Mock::vllm("mock-lead").await?;
    let work_m = Mock::vllm("mock-worker").await?;
    let work = oslayer::mkdtemp("e2e-deadletter-deadline-")?;
    // THE DEADLINE ON THE ROOT, before boot: `rest` holds no `update` there
    std::fs::create_dir_all(work.join(".fantastic"))?;
    std::fs::write(
        work.join(".fantastic/agent.yaml"),
        serde_yaml::to_string(&json!({"id": spec.root_id, "handler_module": "kernel_state.tools", "send_timeout": 3, "daemon": true}))?,
    )?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&mut hk, &spec, &lead_m, &work_m, &work, &mut c).await;
    hk.close().await;
    lead_m.stop();
    work_m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn make_ai(hk: &HostKernel, c: &mut Checks, aid: &str, mock: &Mock, mut can: Map<String, Value>) -> Result<()> {
    let prov = format!("{aid}_prov");
    let model = mock.model().to_string();
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": prov, "endpoint": mock.url(), "model": model,
                       "kv_slots": 4, "kv_overflow": "evict", "context_window": 262144, "memory_store_id": "memory",
                       "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == prov.as_str(), format!("create {prov}: {}", short(&rec, 200)));
    can.insert("memory".into(), all());
    can.insert(prov.clone(), provider());
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": aid, "provider_id": prov, "model": model,
                       "context_window": 262144, "memory_store_id": "memory", "can": Value::Object(can)}))
        .await?;
    c.need(rec["id"] == aid, format!("create {aid}: {}", short(&rec, 200)));
    Ok(())
}

/// The ack row of the lead's message to the busy worker, once stored (`""` before).
async fn ack_row(hk: &HostKernel) -> Result<String> {
    let r = hk.send(LEAD, json!({"type": "rows"})).await?;
    Ok(r["rows"].as_array().into_iter().flatten()
        .filter(|row| row["role"] == "user")
        .map(|row| content_text(&row["content"]))
        .find(|t| t.contains(&format!("· {WORKER} send")))
        .unwrap_or_default())
}

async fn settle(hk: &HostKernel, c: &mut Checks, bound: u64, what: &str) -> Result<()> {
    let ok = idle(hk, &[LEAD, WORKER, SLOWP], Duration::from_secs(bound)).await?;
    c.need(ok, what.to_string());
    Ok(())
}

async fn steps(hk: &mut HostKernel, spec: &KernelSpec, lead_m: &Mock, work_m: &Mock, work: &Path, c: &mut Checks) -> Result<()> {
    let root = hk.root_id.clone();
    let (token, token2) = (token_hex(4), token_hex(4));
    let on_disk = serde_yaml::from_str::<Value>(&std::fs::read_to_string(work.join(".fantastic/agent.yaml"))?)?;
    c.need(on_disk["send_timeout"] == 3, "the root record carries send_timeout 3");

    // the worker's script: a slow first answer, then the ping's pass; a restarted agent's
    // recall request is answered apart
    let n = Arc::new(AtomicUsize::new(0));
    work_m.set_script(move |req| {
        if last_user_of(req).contains(RECALL_MARK) {
            return ("The head is fine as it is.".to_string(), Plan::default());
        }
        match n.fetch_add(1, Ordering::SeqCst) {
            0 => ("busy".to_string(), Plan::stalled(SLOW)),
            1 => ("Read the ping.".to_string(), Plan::default()),
            _ => (DONE.to_string(), Plan::default()),
        }
    });

    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "slow_probe.tools", "id": SLOWP})).await?;
    c.need(rec["id"] == SLOWP, format!("create {SLOWP}: {}", short(&rec, 200)));
    // `ledger` and `ack_deadletter` need no line: each answers the caller's own
    make_ai(hk, c, WORKER, work_m, Map::new()).await?;
    // the lead's lines name ids that exist now
    let mut can = Map::new();
    can.insert(WORKER.into(), call(&["send"]));
    can.insert(SLOWP.into(), call(&["sleep"]));
    make_ai(hk, c, LEAD, lead_m, can).await?;
    // NO LINE, NO SEND: a hand holding the worker's exact lines sends to the lead — the
    // unknown answer (the lead holds a line on the worker, never the reverse)
    let wcan = hk.send(WORKER, json!({"type": "reflect"})).await?["can"].clone();
    let wcan = if wcan.is_null() { json!({}) } else { wcan };
    let hand = hk.create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": "worker_hand", "answer": "no", "can": wcan})).await?;
    c.need(hand["id"] == "worker_hand", format!("create worker_hand: {}", short(&hand, 200)));
    let r = hk.send("worker_hand", json!({"type": "send", "target": LEAD, "payload": {"type": "send", "client_id": "cli", "text": "x"}})).await?;
    c.need(
        r.get("sent").is_some() && is_unknown(&r["result"], LEAD),
        format!("worker → lead send is the unknown answer: {}", short(&r, 200)),
    );
    let r = hk.send(&root, json!({"type": "delete_agent", "id": "worker_hand"})).await?;
    c.need(!truthy(&r["error"]), format!("delete worker_hand: {}", short(&r, 200)));

    // 1 · the worker is busy on a slow answer
    let busy = hk.send(WORKER, json!({"type": "send", "client_id": "cli", "text": "work on something slow"})).await?;
    c.need(busy["accepted"] == true, format!("the worker's message is acked: {}", short(&busy, 200)));
    let gen = until(Duration::from_secs(20), || async { Ok(truthy(&hk.send(WORKER, json!({"type": "status"})).await?["generating"])) }).await?;
    c.need(gen, "the worker is generating (busy)");
    // 2 · status answers at once while the pass runs
    let t0 = std::time::Instant::now();
    let st = hk.send(WORKER, json!({"type": "status"})).await?;
    let took = t0.elapsed().as_secs_f64();
    c.need(took < 1.0 && st["generating"] == true, format!("status answers at once on a busy agent: {took:.2}s"));

    // 3 · the lead pings the busy worker: acked at once, never held. The ack is stored on
    //     the lead and wakes no pass of its own (#795, Q2)
    let tk = token.clone();
    let sent = Arc::new(Mutex::new((false, false)));
    let (root_r, st1) = (root.clone(), sent.clone());
    lead_m.set_responder(move |req| {
        let u = last_user_of(req);
        if u.contains(RECALL_MARK) {
            return Some("The head is fine as it is.".into());
        }
        if u.contains(&tk) && u.contains("Ping the worker") {
            return Some(send_call(&format!("PING-{tk}")));
        }
        if u.contains(&tk) && u.contains("Take a nap") {
            return Some(sleep_call(""));
        }
        let re = Regex::new(r"dead letter (\d+); resend or drop").expect("regex");
        if let Some(m) = re.captures(&u) {
            let mut s = st1.lock().expect("state");
            if !s.0 {
                s.0 = true;
                return Some(sleep_call("30") + &ack_call(&root_r, &m[1]));
            }
        }
        Some(DONE.to_string())
    });
    let t_ping = std::time::Instant::now();
    hk.send(LEAD, json!({"type": "send", "client_id": "cli", "text": format!("Ping the worker ({token}).")})).await?;
    let have = until(Duration::from_secs(30), || async { Ok(!ack_row(hk).await?.is_empty()) }).await?;
    let took = t_ping.elapsed().as_secs_f64();
    let told = if have { ack_row(hk).await? } else { String::new() };
    // the kernel's own word that it came inside the 3 s deadline: past it the row is a dead letter.
    // `took` is the lead's whole pass and this test's reads too, so it judges nothing
    c.need(
        told.contains("\"accepted\":true") && !told.contains("dead letter"),
        format!("the lead holds the ack of its message to the busy worker, no dead letter (row seen after {took:.2}s): {:?}", told.chars().take(300).collect::<String>()),
    );
    settle(hk, c, 60, "the passes settle (no AI task left in `ps`)").await?;
    c.need(lead_m.pass_count() == 1, format!("the ack woke no pass of the lead: {} requests", lead_m.pass_count()));
    let w_passes = passes_at_least(work_m, 2, Duration::from_secs(60)).await;
    c.need(
        w_passes.len() == 2 && w_passes[1].body_or_empty()["messages"].to_string().contains(&format!("PING-{token}")),
        format!("the worker reads the ping in ONE pass after its slow one: {} requests", w_passes.len()),
    );

    // 4 · a call past its deadline: the dead letter, and the lead is told its id
    let seen_l = lead_m.pass_count();
    hk.send(LEAD, json!({"type": "send", "client_id": "cli", "text": format!("Take a nap ({token}).")})).await?;
    let got: Vec<_> = passes_at_least(lead_m, seen_l + 2, Duration::from_secs(60)).await.into_iter().skip(seen_l).collect();
    let second = got.get(1).map(last_user).unwrap_or_default();
    let note = Regex::new(&format!(r"your message to {SLOWP} hit its 3\.0s deadline → dead letter (\d+); resend or drop")).expect("regex").is_match(&second);
    c.need(note, format!("the lead's request carries the dead-letter notice: {:?}", second.chars().take(300).collect::<String>()));

    // 5 · resend + drop; the resend's reply reaches the lead once
    passes_at_least(lead_m, seen_l + 3, Duration::from_secs(NAP + 30)).await;
    settle(hk, c, NAP + 30, "the passes settle (no AI task left in `ps`)").await?;
    tokio::time::sleep(Duration::from_millis(500)).await; // an ABSENCE window: no event says nothing more came, so a short beat is the check
    let after: Vec<String> = lead_m.passes().iter().skip(seen_l).map(last_user).collect();
    let back = after.iter().filter(|u| u.contains(&format!("· {SLOWP} sleep")) && u.contains("\"slept\"") && !u.contains("\"error\"")).count();
    c.need(
        back == 1,
        format!("the resend, inside its 30 s deadline, is answered and its reply reaches the lead once: {:?}", after.iter().map(|u| u.chars().take(200).collect::<String>()).collect::<Vec<_>>()),
    );
    c.need(after.iter().any(|u| u.contains("\"acked\":true")), "the dead letter was dropped (ack_deadletter)");

    // ── part 2: the dead letter survives a restart on a sqlite ledger (#568) ──
    hk.close().await;
    let rec_path = work.join(".fantastic/agents/web/agents/rest/agents/memory/agent.yaml");
    let mut rec: Value = serde_yaml::from_str(&std::fs::read_to_string(&rec_path)?)?;
    rec["handler_module"] = json!("sqlite_store.tools");
    rec["path"] = json!(DB);
    std::fs::write(&rec_path, serde_yaml::to_string(&rec)?)?;
    // a restarted agent first asks its model to rebuild its working context from the rows it
    // read back: answered apart, it takes no scripted answer (the worker's script does)
    *hk = HostKernel::boot(spec, work).await?;
    let refl = hk.send("memory", json!({"type": "reflect"})).await?;
    c.need(refl["durable"] == true && refl["path"] == DB, format!("the kernel's ledger store is a sqlite_store: {}", short(&refl, 200)));
    c.need(work.join(DB).is_file(), format!("the ledger file is on disk: {DB}"));

    // 6 · the lead's call passes its deadline again
    let seen_l = lead_m.pass_count();
    let pid_cell: Arc<Mutex<(Option<String>, bool)>> = Arc::new(Mutex::new((None, false)));
    let (tk2, cell, root_r) = (token2.clone(), pid_cell.clone(), root.clone());
    lead_m.set_responder(move |req| {
        let u = last_user_of(req);
        if u.contains(RECALL_MARK) {
            return Some("The head is fine as it is.".into());
        }
        if u.contains(&tk2) && u.contains("Take a nap again") {
            return Some(sleep_call(""));
        }
        if u.contains("Check the ledger") {
            return Some(send_text(&root_r, &json!({"type": "ledger"})));
        }
        let mut s = cell.lock().expect("state");
        if let Some(pid) = s.0.clone() {
            if u.contains(&pid) && u.contains("timed_out") && !s.1 {
                s.1 = true;
                return Some(sleep_call("30") + &ack_call(&root_r, &pid));
            }
        }
        Some(DONE.to_string())
    });
    hk.send(LEAD, json!({"type": "send", "client_id": "cli", "text": format!("Take a nap again ({token2}).")})).await?;
    let got: Vec<_> = passes_at_least(lead_m, seen_l + 2, Duration::from_secs(60)).await.into_iter().skip(seen_l).collect();
    let second = got.get(1).map(last_user).unwrap_or_default();
    let note = Regex::new(r"hit its 3\.0s deadline → dead letter (\d+); resend or drop").expect("regex").captures(&second).map(|m| m[1].to_string());
    c.need(
        note.is_some(),
        format!("part 2: the lead is told the dead letter's id on the sqlite ledger: {:?}", second.chars().take(300).collect::<String>()),
    );
    let pid2 = note.unwrap_or_else(|| "?".into());
    pid_cell.lock().expect("state").0 = Some(pid2.clone());
    settle(hk, c, NAP + 30, "part 2: the passes settle before the restart").await?;
    // the rows are in the store before the kill: the flusher's own marker says so, not a beat
    hk.flushed(Duration::from_secs(10)).await?; // past its 10 s guard the test fails

    // 7 · the kernel is stopped and a new one booted on the same folder
    let old_pid = hk.pid();
    hk.close().await;
    c.need(old_pid.is_some_and(|p| !oslayer::pid_alive(p)), "the first kernel process is gone");
    *hk = HostKernel::boot(spec, work).await?;
    c.need(work.join(DB).is_file(), format!("the ledger file is still on disk: {DB}"));
    let seen_l = lead_m.pass_count();
    hk.send(LEAD, json!({"type": "send", "client_id": "cli", "text": "Check the ledger, then deal with it."})).await?;
    // the resent call's reply is a pass of its own: wait for it, bounded, before the settle
    until(Duration::from_secs(NAP + 30), || async {
        Ok(lead_m.passes().iter().skip(seen_l).any(|t| {
            let u = last_user(t);
            u.contains(&format!("· {SLOWP} sleep")) && u.contains("\"slept\"")
        }))
    })
    .await?;
    settle(hk, c, NAP + 30, "part 2: the passes settle after the restart").await?;
    tokio::time::sleep(Duration::from_millis(500)).await; // an ABSENCE window: no event says nothing more came, so a short beat is the check
    let l_after: Vec<String> = lead_m.passes().iter().skip(seen_l).map(last_user).collect();
    let seen = l_after.iter().any(|u| u.contains("timed_out") && u.contains(&pid2));
    c.need(
        seen,
        format!("after the restart the lead's ledger still holds dead letter {pid2} as timed_out: {:?}", l_after.iter().map(|u| u.chars().take(200).collect::<String>()).collect::<Vec<_>>()),
    );
    let back = l_after.iter().filter(|u| u.contains(&format!("· {SLOWP} sleep")) && u.contains("\"slept\"") && !u.contains("\"error\"")).count();
    c.need(back == 1, format!("the resent call's reply reaches the lead once: {back}"));
    println!("  info: ack_deadletter after the restart: {}", if l_after.iter().any(|u| u.contains("\"acked\":true")) { "acked" } else { "not acked" });
    Ok(())
}
