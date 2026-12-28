//! kernel/failed_pass_retry — a failed pass is retried only by `transport_retries`,
//! inside the pass (#533, #795). NO MODEL.
//!
//! Why whole product: a live HTTP server returns a 500 and cuts a stream the way a provider does, and the retry is seen in the requests it receives and in the stored history.
//!
//! A scripted OpenAI-compatible server fails the way a provider does, for the kernel's
//! own `vllm_backend` agent (ai_core) on the PACKAGED rust host; the chat has
//! `transport_retries: 1`:
//!
//!   1. an HTTP 500 error reply, then a plain `done`: request 2 is the same pass retried
//!      on the link, it answers, and the history holds no `error` row; the chain settles;
//!   2. a stream cut at `max_tokens` (`finish_reason: length`): no link failure, so one
//!      request; the history holds an `error` row naming `max_tokens`; the chain settles;
//!   3. HTTP 500 on every request: exactly 1 + transport_retries (2) requests, then the
//!      pass fails — the agent goes idle and no further request arrives;
//!   4. an HTTP 429 that states `Retry-After: 4` (#1320), then a plain `done`: the retry
//!      reaches the server no earlier than 4 s after the refused request (the chat's own
//!      first backoff is 2 s), it answers, and no `error` row is added.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, last_user, passes_at_least};
use fantastic_e2e::lines::{all};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Mock, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "failed_pass_retry", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
const PROV: &str = "prov";
const MODEL: &str = "mock-failing";
const RETRIES: usize = 1;
/// What the server's `Retry-After` states, in seconds: more than the chat's first backoff (2 s).
const STATED: u64 = 4;
const CUT: &str = "<cut>";
const B60: Duration = Duration::from_secs(60);

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::vllm(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-failed-pass-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &m, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn error_rows(hk: &HostKernel) -> Result<Vec<Value>> {
    let r = hk.send(AI, json!({"type": "history", "limit": 500})).await?;
    Ok(r["rows"].as_array().into_iter().flatten().filter(|x| x["kind"] == "error").cloned().collect())
}

async fn say(hk: &HostKernel, c: &mut Checks, text: &str) -> Result<()> {
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": text})).await?;
    // a failed pass's reply may carry the error; only a refusal of the send fails
    c.need(!out.to_string().contains("chat's verb"), format!("the send reached the chat: {}", short(&out, 160)));
    Ok(())
}

/// THE ABSENCE PROOF: a following marker send. Requests reach the model in order, so the
/// marker's request standing at index `n` means exactly `n` requests came before it: no
/// stray one in between. Returns that index.
async fn marker(hk: &HostKernel, c: &mut Checks, m: &Mock, label: &str) -> Result<usize> {
    let text = format!("marker-{label}");
    m.reply(&[DONE]);
    say(hk, c, &text).await?;
    let landed = m.until(|m| m.passes().iter().any(|p| last_user(p).contains(&text)), B60).await;
    c.need(landed, format!("{label}: the marker's request reached the model"));
    c.need(idle(hk, &[AI], B60).await?, format!("{label}: the marker's pass settles"));
    Ok(m.passes().iter().position(|p| last_user(p).contains(&text)).unwrap_or_else(|| m.pass_count()))
}

async fn steps(hk: &HostKernel, m: &Mock, c: &mut Checks) -> Result<()> {
    // a provider (the vllm_backend) and the chat (ai_chat.tools) naming it
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV,
                       "endpoint": m.url(), "model": MODEL,
                       "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI,
                       "provider_id": PROV, "model": MODEL, 
                       "transport_retries": RETRIES,
                       "context_window": 262144, "memory_store_id": "memory",
                       "can": {"memory": all(), PROV: provider()}}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    // ── 1 · an error reply, retried on the link inside the pass ──────
    m.error(500, None, Some(1)).reply(&[&format!("Recovered.\n{DONE}")]);
    say(hk, c, "first").await?;
    passes_at_least(m, 2, B60).await;
    c.need(idle(hk, &[AI], B60).await?, "1: the chain settles");
    let at = marker(hk, c, m, "one").await?;
    let passes = m.passes();
    c.need(at == 2, format!("1: the failed request and its link retry, then the marker: {at} requests before it"));
    c.need(passes.first().is_some_and(|p| p.answered == 500), "1: the first request was answered with the error");
    let rows = error_rows(hk).await?;
    c.need(rows.is_empty(), format!("1: the retried pass answered, no error row: {}", Value::Array(rows.clone())));

    // ── 2 · a stream cut at max_tokens ────────────────────────────────
    m.clear();
    m.reply(&[&format!("{CUT}a long answer that never finishes"), &format!("Recovered.\n{DONE}")]);
    say(hk, c, "second").await?;
    passes_at_least(m, 1, B60).await;
    c.need(idle(hk, &[AI], B60).await?, "2: the chain settles");
    let n = marker(hk, c, m, "two").await?;
    c.need(n == 1, format!("2: a cut is no link failure, one request before the marker: {n} requests"));
    let rows = error_rows(hk).await?;
    c.need(rows.len() == 1 && rows[0].to_string().contains("max_tokens"),
           format!("2: one error row naming max_tokens: {}", Value::Array(rows.clone())));

    // ── 3 · failures on every request end the pass ────────────────────
    m.clear();
    m.error(500, None, None);
    say(hk, c, "third").await?;
    passes_at_least(m, 1 + RETRIES, B60).await;
    c.need(idle(hk, &[AI], B60).await?, "3: the pass ends (the agent has no task in `ps`)");
    m.clear_error();
    let n = marker(hk, c, m, "three").await?;
    c.need(n == 1 + RETRIES, format!("3: exactly 1 + transport_retries ({}) requests before the marker, no hang, none after the failure: {n}", 1 + RETRIES));
    let k = error_rows(hk).await?.len();
    c.need(k == 2, format!("3: the failed pass wrote its error row: {k}"));

    // ── 4 · the server states when to ask again ───────────────────────
    m.clear();
    m.error_retry_after(429, STATED, Some(1)).reply(&[&format!("Recovered.\n{DONE}")]);
    say(hk, c, "fourth").await?;
    passes_at_least(m, 2, B60).await;
    c.need(idle(hk, &[AI], B60).await?, "4: the chain settles");
    let passes = m.passes();
    c.need(passes.first().is_some_and(|p| p.answered == 429), "4: the first request was answered 429 with Retry-After");
    let gap = match (passes.first(), passes.get(1)) {
        (Some(a), Some(b)) => Some(b.at.duration_since(a.at)),
        _ => None,
    };
    c.need(gap.is_some_and(|g| g >= Duration::from_secs(STATED) && g < Duration::from_secs(STATED + 10)),
           format!("4: the retry came no earlier than the {STATED} s the server stated: {gap:?} after the refused request"));
    c.need(passes.get(1).is_some_and(|p| p.answered == 200), "4: the retry was answered");
    let k = error_rows(hk).await?.len();
    c.need(k == 2, format!("4: the retried pass answered, no new error row: {k}"));
    Ok(())
}
