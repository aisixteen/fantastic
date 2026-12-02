//! backends/transport_retries — a dropped link is retried visibly, then the pass works. NO MODEL.
//!
//! The vllm mock (`mocks`) answers HTTP 503, and the kernel's own `vllm_backend`
//! agent on the PACKAGED host of `RUNTIME` (rust), every call through `web_rest`, retries:
//!
//!   A. one 503, then an answer: two requests, the second carries the `[retry 1/2]` notice
//!      row, a `retrying` status (attempt 1 of 2, the error naming 503) is emitted, the
//!      notice is stored, the planted token is the final answer, the agent ends idle;
//!   B. a 503 on every try with `transport_retries: 1`: the pass fails loud naming 503
//!      after 1 try + 1 link retry, and nothing re-runs it (#795): two requests, one
//!      `retrying` status;
//!   C. a 400 (a model-side refusal) and `transport_retries: 0` on a 503: one request
//!      each, no `retrying` status.
//!
//! Lines: the provider holds `memory`, the chat `memory` and its provider line.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::{Request as Entry, Mock, Provider, DONE};
use fantastic_e2e::fixtures::passes::{run_pass, PassOut};
use fantastic_e2e::fixtures::{provider as provider_line, sleep_ms, token_hex};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "transport_retries", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
/// The provider the chat completes through.
const PROV: &str = "ai_prov";
const MODEL: &str = "mock-retry";

fn retrying(events: &[Value]) -> Vec<Value> {
    events.iter().filter(|e| e["type"] == "status" && e["phase"] == "retrying").cloned().collect()
}

async fn idle(hk: &HostKernel, bound: f64) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(bound);
    while Instant::now() < end {
        if hk.quiet(&[AI]).await.unwrap_or(false) {
            return true;
        }
        // NO EVENT: `ps` pushes nothing; quiet is read on this grain
        sleep_ms(50).await;
    }
    false
}

/// One send (acked, #795), its pass followed to its end (`done`/`failed`) over the ws
/// face: the outcome, the requests it made.
async fn send_one(hk: &HostKernel, m: &Mock, text: &str) -> Result<(PassOut, Vec<Entry>)> {
    let before = m.passes().len();
    let out = run_pass(hk, AI, json!({"type": "send", "text": text, "client_id": "tab1"}), 15.0).await?;
    idle(hk, 30.0).await; // the pass's work settles before the next case
    let passes = m.passes();
    Ok((out, passes[before.min(passes.len())..].to_vec()))
}

async fn notices(hk: &HostKernel) -> Result<Vec<String>> {
    let h = hk.send(AI, json!({"type": "history"})).await?;
    let rows = ["rows", "history", "messages"].iter().find_map(|k| h[*k].as_array().filter(|a| !a.is_empty())).cloned().unwrap_or_default();
    Ok(rows
        .iter()
        .filter(|r| r.is_object() && r["kind"] == "notice")
        .map(|r| {
            let t = if fantastic_e2e::value::truthy(&r["head"]) { &r["head"] } else { &r["content"] };
            fantastic_e2e::fixtures::text_of(t)
        })
        .filter(|t| t.contains("[retry "))
        .collect())
}

fn messages_text(e: Option<&Entry>) -> String {
    e.map_or(Value::Array(vec![]), |e| e.body_or_empty()["messages"].clone()).to_string()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::start(Provider::Vllm, MODEL).await?;
    let work = oslayer::mkdtemp("e2e-transport-retries-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&hk, &m, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, m: &Mock, c: &mut Checks) -> Result<()> {
    let root = hk.root_id.clone();
    // a provider (the vllm_backend) and the chat (ai_chat.tools) naming it
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": PROV,
                       "endpoint": m.url(), "model": MODEL,
                       "context_window": 262_144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI,
                       "provider_id": PROV, "model": MODEL, "max_tokens": 8192,
                       "context_window": 262_144, "memory_store_id": "memory",
                       "transport_retries": 2,
                       "can": {"memory": all(), PROV: provider_line()}}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    // A · one 503, then an answer
    let token = format!("ANSWER-{}", token_hex(4));
    m.error(503, None, Some(1));
    m.reply(&[&format!("{token} {DONE}")]);
    let (out, passes) = send_one(hk, m, "hello").await?;
    c.need(!out.failed(), format!("A: the send succeeds after the retry: {}", out.note(200)));
    let answered: Vec<Option<u16>> = passes.iter().map(|t| Some(t.answered)).collect();
    c.need(answered == [Some(503), Some(200)], format!("A: 503 then 200: {answered:?}"));
    let second = messages_text(passes.get(1));
    let first = messages_text(passes.first());
    c.need(second.contains("[retry 1/2]") && !first.contains("[retry 1/2]"),
           "A: the second request carries the [retry 1/2] notice row, the first does not");
    let ret = retrying(&out.events);
    let d = ret.first().map_or(json!({}), |e| fantastic_e2e::value::or_empty(&e["detail"]));
    c.need(ret.len() == 1 && d["attempt"] == 1 && d["of"] == 2 && fantastic_e2e::fixtures::text_of(&d["error"]).contains("503"),
           format!("A: one retrying status, attempt 1 of 2, naming 503: {d}"));
    c.need(out.response.as_deref().unwrap_or("None").contains(&token), format!("A: the final answer carries {token}"));
    c.need(idle(hk, 30.0).await, "A: the agent ends idle (no task left in ps)");
    let ns = notices(hk).await?;
    c.need(ns.iter().any(|n| n.contains("[retry 1/2]")), format!("A: the notice row is stored: {ns:?}"));

    // B · a 503 on every try, one retry allowed
    hk.send(&root, json!({"type": "update_agent", "id": AI, "transport_retries": 1})).await?;
    m.error(503, None, None);
    let (out, passes) = send_one(hk, m, "again").await?;
    m.clear_error();
    c.need(out.failed() && out.dump().contains("503"), format!("B: the pass fails loud naming 503: {}", out.note(200)));
    c.need(passes.len() == 2,
           format!("B: 2 requests (1 try + 1 link retry; nothing re-runs the failed pass): {}", passes.len()));
    let n = retrying(&out.events).len();
    c.need(n == 1, format!("B: exactly one retrying status: {n}"));
    c.need(idle(hk, 30.0).await, "B: the agent ends idle");

    // C · no retry for a 400, nor with retries off
    hk.send(&root, json!({"type": "update_agent", "id": AI, "transport_retries": 2})).await?;
    m.error(400, None, None);
    let (out, passes) = send_one(hk, m, "bad request").await?;
    m.clear_error();
    let n = retrying(&out.events).len();
    c.need(out.failed() && passes.len() == 1 && n == 0,
           format!("C: a 400 is not link-retried: {} request(s), {n} retrying", passes.len()));
    hk.send(&root, json!({"type": "update_agent", "id": AI, "transport_retries": 0})).await?;
    m.error(503, None, None);
    let (out, passes) = send_one(hk, m, "no retries").await?;
    m.clear_error();
    c.need(out.failed() && passes.len() == 1 && retrying(&out.events).is_empty(),
           format!("C: transport_retries 0 → a 503 is not link-retried: {} request(s)", passes.len()));
    Ok(())
}
