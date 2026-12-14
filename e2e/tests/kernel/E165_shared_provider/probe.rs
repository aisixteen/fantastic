//! kernel/shared_provider — two `ai_chat.tools` chats on ONE provider (#632). NO MODEL.
//!
//! Why whole product: two chats and one provider are created, granted and updated through the packaged host's REST under the creator's own lines, and each request lands on a live HTTP server.
//!
//! Scripted OpenAI-compatible servers (`mocks`) play the model behind one `vllm_backend`
//! PROVIDER. The provider's record is its identity (endpoint, model, window, KV policy); the
//! request knobs are each chat's and ride its every request. Rust lane, driven over
//! `web_rest` on the packaged host.
//!
//!   1. lines: the creator names the provider for each chat and writes the chat's own line on
//!      it (`can: {provider: call [complete, watch, capabilities]}`); the provider's record is
//!      unchanged by either create; a writer holding `update: [can]` on a chat but no line on
//!      the provider cannot hand the chat a line on it;
//!   2. own knobs: each chat's request carries its own temperature / max_tokens / top_k;
//!   3. KV accounting: the provider's reflect shows both conversations live;
//!   4. lifecycle: a change to the provider's endpoint reaches a chat's next request; with
//!      both chats deleted the provider stays.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, passes_at_least, record};
use fantastic_e2e::lines::{all, is_unknown};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, or_empty, sorted_json, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "shared_provider", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PROV: &str = "shared_prov";
const CA: &str = "chat_a";
const CB: &str = "chat_b";
const WRITER: &str = "w";
const MODEL: &str = "mock-shared";
const DONE: &str = "\n{\"name\":\"done\",\"arguments\":{}}";

fn line_of(rec: &Value) -> Value {
    or_empty(&rec["can"])[PROV].clone()
}

async fn chat(hk: &HostKernel, c: &mut Checks, cid: &str, knobs: Value) -> Result<()> {
    let mut meta = json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": cid, "provider_id": PROV,
                          "model": MODEL, "context_window": 262144, "memory_store_id": "memory",
                          "can": {"memory": all(), PROV: provider()}});
    meta.as_object_mut().expect("a map").extend(knobs.as_object().cloned().unwrap_or_default());
    let rec = hk.create(meta).await?;
    c.need(rec["id"] == cid, format!("create chat {cid} on {PROV}: {}", cut(&rec.to_string(), 160)));
    Ok(())
}

/// One pass of `cid`; the request the server saw (its `n`-th), or `{}`.
async fn pass_of(hk: &HostKernel, c: &mut Checks, m: &Mock, cid: &str, text: &str, answer: &str, n: usize) -> Result<Value> {
    m.reply(&[&format!("{answer}{DONE}")]);
    let out = hk.send(cid, json!({"type": "send", "client_id": "cli", "text": text})).await?;
    c.need(!truthy(&out["error"]), format!("{cid} accepts a send: {}", cut(&out.to_string(), 160)));
    let seen = passes_at_least(m, n, Duration::from_secs(60)).await;
    c.need(idle(hk, &[cid], Duration::from_secs(60)).await?, format!("{cid}'s pass settles"));
    let h = hk.send(cid, json!({"type": "history", "limit": 500})).await?;
    c.need(h.to_string().contains(answer), format!("{cid}'s history holds its answer"));
    Ok(if seen.len() >= n { seen[n - 1].body_or_empty() } else { json!({}) })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::vllm(MODEL).await?;
    let m2 = Mock::vllm(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-shared-provider-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &m, &m2, &mut c).await;
    hk.close().await;
    m.stop();
    m2.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, m: &Mock, m2: &Mock, c: &mut Checks) -> Result<()> {
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create provider {PROV}: {}", cut(&rec.to_string(), 160)));

    // ── 1 · two chats named on it, each holding its own line ──
    println!("\n── 1 · lines ──");
    let prov_before = sorted_json(&record(hk, PROV).await?);
    chat(hk, c, CA, json!({"temperature": 0.3, "max_tokens": 8192})).await?;
    chat(hk, c, CB, json!({"temperature": 0.9, "max_tokens": 4096, "top_k": 7})).await?;
    let lines = [line_of(&record(hk, CA).await?), line_of(&record(hk, CB).await?)];
    c.need(lines.iter().all(|l| *l == provider()), format!("each chat holds its own line on the provider: {lines:?}"));
    c.need(sorted_json(&record(hk, PROV).await?) == prov_before,
           "the provider's record is unchanged by either chat's create (it keeps no list)");
    // the writer subset: `w` may write CB's `can` but holds no line on the provider
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": WRITER,
                       "can": {CB: {"update": ["can"]}}}))
        .await?;
    c.need(rec["id"] == WRITER, format!("create {WRITER} (update: [can] on {CB}): {}", cut(&rec.to_string(), 160)));
    // A line kept or narrowed is no hand-out, so `w` tries to WIDEN CB's line on the provider.
    let cb_can = or_empty(&record(hk, CB).await?["can"]);
    let mut widened = cb_can.clone();
    widened.as_object_mut().expect("a map").insert(PROV.into(), all());
    let sent = hk
        .send(WRITER, json!({"type": "send", "target": "kernel", "payload": {"type": "update_agent", "id": CB, "can": widened}}))
        .await?;
    let wr = or_empty(&sent["result"]);
    c.need((wr["reason"] == "not_allowed" && wr["arg"] == "can") || is_unknown(&wr, PROV),
           format!("{WRITER} cannot hand out a line it does not hold: {}", cut(&wr.to_string(), 200)));
    let now = or_empty(&record(hk, CB).await?["can"]);
    c.need(now == cb_can, format!("{CB}'s can is unchanged by the refused write: {now}"));

    // ── 2 · each request carries its own chat's knobs ──
    println!("\n── 2 · own knobs ──");
    let a = pass_of(hk, c, m, CA, "Say the first thing.", "Answer A.", 1).await?;
    let b = pass_of(hk, c, m, CB, "Now something else entirely.", "Answer B.", 2).await?;
    c.need(a["temperature"] == json!(0.3) && a["max_tokens"] == 8192,
           format!("{CA}'s request carries its own knobs: temperature={} max_tokens={}", a["temperature"], a["max_tokens"]));
    c.need(b["temperature"] == json!(0.9) && b["max_tokens"] == 4096 && b["top_k"] == 7,
           format!("{CB}'s request carries its own knobs: temperature={} max_tokens={} top_k={}",
                   b["temperature"], b["max_tokens"], b["top_k"]));
    c.need(a.get("top_k").is_none(), format!("a knob {CA} leaves out is not sent (the server's own default applies): top_k={}", a["top_k"]));
    c.need(a["model"] == MODEL && b["model"] == MODEL, "both requests name the provider's model");

    // ── 3 · the provider's KV table sees both conversations ──
    println!("\n── 3 · KV accounting ──");
    let kv = or_empty(&hk.send(PROV, json!({"type": "reflect"})).await?["kv"]);
    c.need(kv["live"] == 2 && kv["conversations"].as_array().is_some_and(|a| a.len() == 2),
           format!("the provider's KV table holds both chats' conversations: {}", cut(&kv.to_string(), 300)));

    // ── 4 · lifecycle: a provider change reaches its chats; the provider outlives them ──
    println!("\n── 4 · lifecycle ──");
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": PROV, "endpoint": m2.url()})).await?;
    c.need(r["updated"] == true, format!("the provider's endpoint changed: {}", cut(&r.to_string(), 160)));
    let cc = pass_of(hk, c, m2, CA, "Once more.", "Answer C.", 1).await?;
    c.need(cc["temperature"] == json!(0.3) && m.pass_count() == 2,
           format!("{CA}'s next request reached the new endpoint with its own knobs: temperature={} first server={}",
                   cc["temperature"], m.pass_count()));
    for cid in [CA, CB] {
        let r = hk.send(&hk.root_id, json!({"type": "delete_agent", "id": cid})).await?;
        c.need(r["deleted"] == true, format!("delete {cid}: {}", cut(&r.to_string(), 160)));
    }
    c.need(record(hk, PROV).await?["id"] == PROV, "the provider stays when its last chat goes");
    Ok(())
}
