//! kernel/peer_ring — three peers ask each other in a ring, with no deadlock (#795). NO MODEL.
//!
//! Why whole product: three AI chats on three live model servers ask each other at once on the packaged host, and a kernel kill must leave the rows on the sqlite file; the E37 deadlock showed only in the running product.
//!
//! Three local OpenAI-compatible servers (`mocks`) play the models of three peers; the
//! kernel's own `ai_chat.tools` chats, each completing through its own `vllm_backend`
//! provider, run on the PACKAGED rust host, every call from the test through `web_rest`. The
//! memory store is a `sqlite_store` (`stores/memory.db`), so the rows outlive a kill.
//!
//! THE RING (everything async): A asks B, B asks C, C asks A, all kicked at once. A scripted
//! peer reads its whole request, as a model does: a `KICK` makes it `send` its question to
//! the next peer; every question it has not answered yet makes it answer the asker with its
//! own `send`, `re` set to the question's `msg`; then `done`. The E37 deadlock was this ring:
//! each sender's call waited for the receiver's pass, which held the next question.
//!
//! Checks: each kick is acked at once (`accepted`, its `re` a row); every peer reads the
//! answer to its own question, from the peer it asked, `re` naming its question's `msg`; no
//! task of a peer is left in `ps`; the ring ends well inside the mock's own time (no 600 s
//! ceiling); each peer ran 2 or 3 passes.
//!
//! THE RESTART LEG: B is sent one more message and its model holds that request; the kernel
//! process group is KILLED while the request is out, and a new kernel boots on the same
//! folder. B's pass re-runs ONCE over the message it never answered (stored and acked before
//! the kill: nothing acked is lost), and its answer is stored once.

use fantastic_e2e::ai::toolparse::send_routed;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::sqlite_kill::{kill_group_and_wait, make_memory_durable};
use fantastic_e2e::kernel_fx::until;
use fantastic_e2e::lines::{all};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Mock, Request, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::cut;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "peer_ring", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PEERS: [&str; 3] = ["ring_a", "ring_b", "ring_c"];
const RECALL_MARK: &str = "rebuilding your own working context";

fn send_call(target: &str, text: &str, re_: Option<&str>) -> String {
    let mut routing = json!({"target_id": target});
    if let Some(r) = re_ {
        routing["re"] = json!(r);
    }
    send_routed(&routing, &json!({"type": "send", "text": text}))
}

fn text_of(c: &Value) -> String {
    c.as_str().map_or_else(|| c.to_string(), str::to_string)
}

fn users(req: &Value) -> Vec<String> {
    req["messages"].as_array().into_iter().flatten().filter(|m| m["role"] == "user").map(|m| text_of(&m["content"])).collect()
}

/// The user messages after the request's last answer: what its pass reads anew.
fn fresh(req: &Value) -> Vec<String> {
    let msgs = req["messages"].as_array().cloned().unwrap_or_default();
    let at = msgs.iter().rposition(|m| m["role"] == "assistant").map_or(0, |i| i + 1);
    msgs[at..].iter().filter(|m| m["role"] == "user").map(|m| text_of(&m["content"])).collect()
}

fn is_recall(req: &Value) -> bool {
    users(req).iter().any(|u| u.contains(RECALL_MARK))
}

/// A request held open until released (the restart leg's in-flight request).
#[derive(Default)]
struct Hold {
    released: Mutex<bool>,
    cv: Condvar,
    holding: AtomicBool,
}

impl Hold {
    fn wait(&self) {
        self.holding.store(true, Ordering::SeqCst);
        let g = self.released.lock().expect("hold");
        let _ = self.cv.wait_timeout_while(g, Duration::from_secs(120), |r| !*r).expect("hold");
    }

    fn release(&self) {
        *self.released.lock().expect("hold") = true;
        self.cv.notify_all();
    }
}

/// A scripted peer: see the module docs. `hold`: a `SLOW` message's request is held
/// until released.
fn ring_model(me: &'static str, nxt: &'static str, token: String, hold: Option<Arc<Hold>>) -> impl Fn(&Value) -> Option<String> + Send + Sync {
    let answered: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
    let q = Regex::new(r"^\[from (\S+) · msg (\d+)").expect("regex");
    move |req: &Value| {
        if is_recall(req) {
            return Some("The head is fine as it is.".into());
        }
        let mut calls = String::new();
        for u in users(req) {
            let mut slow = false;
            {
                let mut seen = answered.lock().expect("answered");
                if u.contains(&format!("KICK-{token}")) && !seen.contains("kick") {
                    seen.insert("kick".into());
                    calls.push_str(&send_call(nxt, &format!("QUESTION-{token} from {me}"), None));
                }
                if let Some(m) = q.captures(&u) {
                    if u.contains(&format!("QUESTION-{token}")) && !seen.contains(&m[2]) {
                        seen.insert(m[2].to_string());
                        calls.push_str(&send_call(&m[1], &format!("ANSWER-{token} from {me}"), Some(&m[2])));
                    }
                }
                if u.contains(&format!("SLOW-{token}")) && hold.is_some() {
                    slow = true;
                }
            }
            if slow {
                if let Some(h) = &hold {
                    tokio::task::block_in_place(|| h.wait());
                }
            }
        }
        calls.push_str(DONE);
        Some(calls)
    }
}

async fn until_msg<F, Fut>(what: &str, bound: u64, f: F) -> Result<bool>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool>>,
{
    let ok = until(Duration::from_secs(bound), f).await?;
    if !ok {
        println!("  (waited {bound}s for {what})");
    }
    Ok(ok)
}

fn passes(m: &Mock) -> Vec<Request> {
    m.passes().into_iter().filter(|t| !is_recall(&t.body_or_empty())).collect()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let mut mocks = Vec::new();
    for p in PEERS {
        mocks.push(Mock::vllm(&format!("mock-{p}")).await?);
    }
    let work = oslayer::mkdtemp("e2e-peer-ring-")?;
    let hold = Arc::new(Hold::default());
    let mut c = Checks::new();
    let out = steps(&spec, &work, &mocks, &hold, &mut c).await;
    hold.release();
    for m in &mocks {
        m.stop();
    }
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &KernelSpec, work: &Path, mocks: &[Mock], hold: &Arc<Hold>, c: &mut Checks) -> Result<()> {
    let token = fantastic_e2e::ws::token("t");
    let mut hk = HostKernel::boot(spec, work).await?;
    for (i, p) in PEERS.iter().enumerate() {
        let prov = format!("{p}_prov");
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": prov, "endpoint": mocks[i].url(),
                           "model": mocks[i].model(), "kv_slots": 4, "kv_overflow": "evict", "context_window": 262144,
                           "memory_store_id": "memory", "can": {"memory": all()}}))
            .await?;
        c.need(rec["id"] == prov.as_str(), format!("create {prov}: {}", cut(&rec.to_string(), 200)));
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": p, "provider_id": prov,
                           "model": mocks[i].model(), "max_tokens": 8192, "context_window": 262144,
                           "memory_store_id": "memory", "can": {"memory": all(), prov.as_str(): provider()}}))
            .await?;
        c.need(rec["id"] == *p, format!("create {p}: {}", cut(&rec.to_string(), 200)));
    }
    // each peer's lines on the other two, once all three exist
    for p in PEERS {
        let mut can = Map::new();
        can.insert("memory".into(), all());
        can.insert(format!("{p}_prov"), provider());
        for q in PEERS.iter().filter(|q| **q != p) {
            can.insert((*q).to_string(), all());
        }
        let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": p, "can": can})).await?;
        c.need(!fantastic_e2e::value::truthy(&r["error"]), format!("{p}: its lines on the other peers: {}", cut(&r.to_string(), 200)));
    }

    // the rows go to a durable store, for the restart leg
    hk.close().await;
    make_memory_durable(work)?;
    hk = HostKernel::boot(spec, work).await?;

    for (i, p) in PEERS.iter().enumerate() {
        let nxt = PEERS[(i + 1) % PEERS.len()];
        let h = (*p == "ring_b").then(|| hold.clone());
        mocks[i].set_responder(ring_model(p, nxt, token.clone(), h));
    }
    let mock = |p: &str| &mocks[PEERS.iter().position(|q| *q == p).expect("a peer")];

    // 1 · the kicks: each acked at once, before any pass
    let started = Instant::now();
    for p in PEERS {
        let t0 = Instant::now();
        let ack = hk.send_timeout(p, json!({"type": "send", "text": format!("KICK-{token}: ask the next peer.")}), Duration::from_secs(30)).await?;
        let took = t0.elapsed().as_secs_f64();
        c.need(ack["accepted"] == true && ack["re"].is_i64() && took < 5.0,
               format!("{p}: the kick is acked at once ({took:.2}s): {}", cut(&ack.to_string(), 200)));
    }

    // 2 · every peer reads the answer to its own question
    let answered = |p: &str, frm: &str| -> Vec<String> {
        passes(mock(p))
            .iter()
            .flat_map(|t| users(&t.body_or_empty()))
            .filter(|u| u.contains(&format!("ANSWER-{token} from {frm}")))
            .collect()
    };
    for (i, p) in PEERS.iter().enumerate() {
        let nxt = PEERS[(i + 1) % PEERS.len()];
        let ok = until_msg(&format!("{p}'s answer"), 60, || async { Ok(!answered(p, nxt).is_empty()) }).await?;
        c.need(ok, format!("{p} reads the answer to its question, from {nxt}"));
    }
    let ok = until_msg("the ring to settle", 60, || async { hk.quiet(&PEERS).await }).await?;
    c.need(ok, "no task of a peer is left in `ps`");
    let took = started.elapsed().as_secs_f64();
    c.need(took < 60.0, format!("the ring ends inside the mock's own time, no ceiling: {took:.1}s"));

    let from_msg = Regex::new(r"^\[from \S+ · msg (\d+)").expect("regex");
    let re_of = Regex::new(r" · re (\d+)").expect("regex");
    for (i, p) in PEERS.iter().enumerate() {
        let nxt = PEERS[(i + 1) % PEERS.len()];
        // the question `p` sent, as `nxt` read it: `[from p · msg M`
        let asked: Vec<String> = passes(mock(nxt))
            .iter()
            .flat_map(|t| users(&t.body_or_empty()))
            .filter(|u| u.starts_with(&format!("[from {p} · msg ")) && u.contains(&format!("QUESTION-{token} from {p}")))
            .filter_map(|u| from_msg.captures(&u).map(|m| m[1].to_string()))
            .collect();
        let got = answered(p, nxt);
        let mut res: Vec<String> = got.iter().filter_map(|u| re_of.captures(u).map(|m| m[1].to_string())).collect();
        res.sort();
        res.dedup();
        c.need(!asked.is_empty() && res == vec![asked[0].clone()],
               format!("{p}: the answer's `re` names its question's `msg`: asked {:?}, re {res:?}", &asked[..asked.len().min(1)]));
        let n = passes(mock(p)).len();
        c.need(n == 2 || n == 3, format!("{p}: {n} passes (2, or 3 when the answer came in a pass of its own)"));
    }

    // 3 · THE RESTART LEG: B's request held, the kernel killed, a new one booted
    let ack = hk.send_timeout("ring_b", json!({"type": "send", "text": format!("SLOW-{token}: one more thing.")}), Duration::from_secs(30)).await?;
    c.need(ack["accepted"] == true, format!("the last message is acked: {}", cut(&ack.to_string(), 200)));
    let held = until_msg("B's held request", 60, || async { Ok(hold.holding.load(Ordering::SeqCst)) }).await?;
    c.need(held, "B's model holds the request (it is out)");
    // the rows are in the store before the kill: the flusher's own marker says so, not a beat
    // (a wait, not a check: a marker late past its 10 s guard is said and the run goes on)
    if !matches!(hk.flushed(Duration::from_secs(10)).await, Ok(true)) {
        println!("  [flush] the marker did not land in 10 s before the kill");
    }
    let before_kill: Vec<usize> = ["ring_a", "ring_c"].iter().map(|p| passes(mock(p)).len()).collect();
    let dead = kill_group_and_wait(&hk).await;
    c.need(dead, "the first kernel process is killed");
    hk.close().await;
    // free the mock's held handler (its answer reaches nobody); the mock records a
    // request once answered, so the held one is counted from now on
    let held_n = passes(mock("ring_b")).len();
    hold.release();
    until_msg("the held request to be recorded", 10, || async { Ok(passes(mock("ring_b")).len() > held_n) }).await?;
    let n_b = passes(mock("ring_b")).len();
    hk = HostKernel::boot(spec, work).await?;

    let slow_passes = || -> Vec<Request> {
        // the passes that read the unanswered message anew (later ones carry it in
        // their history, above an answer)
        passes(mock("ring_b"))
            .into_iter()
            .skip(n_b)
            .filter(|t| fresh(&t.body_or_empty()).iter().any(|u| u.contains(&format!("SLOW-{token}"))))
            .collect()
    };
    let ok = until_msg("B's pass after the restart", 60, || async { Ok(!slow_passes().is_empty()) }).await?;
    c.need(ok, "after the restart, B's pass re-runs over the message it never answered");
    let ok = until_msg("the agents to settle", 60, || async { hk.quiet(&PEERS).await }).await?;
    c.need(ok, "nothing of the peers is left in `ps`");
    tokio::time::sleep(Duration::from_secs(1)).await; // an ABSENCE window: no event says nothing more came, so a short beat is the check
    let later: Vec<String> = passes(mock("ring_b"))
        .iter()
        .skip(n_b)
        .filter_map(|t| fresh(&t.body_or_empty()).last().map(|u| cut(u, 160)))
        .collect();
    c.need(slow_passes().len() == 1, format!("B's pass re-runs ONCE over the message: {}: {later:?}", slow_passes().len()));
    let after: Vec<usize> = ["ring_a", "ring_c"].iter().map(|p| passes(mock(p)).len()).collect();
    c.need(after == before_kill, format!("nothing else runs after the restart: {before_kill:?} -> {after:?}"));
    hk.close().await;
    Ok(())
}
