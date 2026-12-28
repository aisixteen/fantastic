//! kernel/chat_provider_split — an `ai_chat.tools` chat and its provider APART. NO MODEL.
//!
//! Why whole product: a chat and its provider are two agents on the packaged host and the chat completes through the provider over REST, with the scripted server seeing the request.
//!
//! Scripted OpenAI-compatible servers (`e2e/src/mocks`) play the model behind
//! `vllm_backend` PROVIDERS; the chat holds the conversation and completes through the provider
//! its `provider_id` names (`complete`, `watch`). Rust lane (`runtimes: [rust]`), driven over
//! `web_rest` on the packaged host.
//!
//!   1. local split: the chat answers `send` (the scripted server sees one request); its record
//!      names the provider and holds no `endpoint`; its `history` holds the transcript; the
//!      provider's holds none;
//!   2. swap: `update_agent` the chat's `provider_id` to a second provider (another server): the
//!      next pass reaches the second server, and that request carries the earlier rows;
//!   3. lines: a chat with no line on its provider is refused by the provider's name (`cannot
//!      watch provider …`) and the server sees no request from it; a chat HOLDING the line
//!      completes and the provider's record is byte-equal before and after (the target can
//!      neither widen nor block); a chat holding the line under an ancestor that does not (the
//!      cap) is refused at its birth (#918) and the server sees nothing;
//!   4. across the bridge (a known bug while a line naming a peer is refused, #763): the provider on a SECOND kernel that
//!      dials the first through a `ws_bridge` (as E118): the chat names it `<guid>|<id>`, the second
//!      kernel's bridge is the leg that serves the call there, and the pass completes through it.
//!
//!   5. no model (team #524, #1320), the servers listing none: a `complete` with no model on a
//!      provider whose record holds a `model` is refused in words that name that unused `model` and
//!      the field to set; a chat that names none on a provider that names none says `no_model` in
//!      its `status` after that pass, and no more once the chat names a model.
//!
//! Every line is the caller's own `can`; nothing is written on a target.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::{idle, passes_at_least, record};
use fantastic_e2e::lines::{all};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, sorted_json, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "chat_provider_split", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "chat";
const PROV: &str = "prov_a";
const PROV2: &str = "prov_b";
const NO_GRANT: &str = "chat_no_grant";
const HOLDS_LINE: &str = "chat_holds_line";
const CAPPED: &str = "chat_capped";
const MID: &str = "mid";
const NO_MODEL_PROV: &str = "prov_no_model";
const NO_MODEL_AI: &str = "chat_no_model";
const NAMELESS_PROV: &str = "prov_names_none";
const REMOTE_AI: &str = "chat_remote";
const REMOTE_PROV: &str = "prov_far";
const BRIDGE: &str = "br";
const MODEL_A: &str = "mock-a";
const MODEL_B: &str = "mock-b";
const MODEL_FAR: &str = "mock-far";
const DONE: &str = "\n{\"name\":\"done\",\"arguments\":{}}";
const B60: Duration = Duration::from_secs(60);

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let ma = Mock::vllm(MODEL_A).await?;
    let mb = Mock::vllm(MODEL_B).await?;
    let work = oslayer::mkdtemp("e2e-split-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&spec, &hk, &ma, &mb, &mut c).await;
    hk.close().await;
    ma.stop();
    mb.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

fn complete() -> Value {
    provider()
}

async fn make_provider(hk: &HostKernel, c: &mut Checks, pid: &str, mock: &Mock, model: &str) -> Result<()> {
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": pid,
                       "endpoint": mock.url(), "model": model, "context_window": 262144, "max_tokens": 8192,
                       "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory",
                       "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == pid, format!("create provider {pid}: {}", short(&rec, 160)));
    Ok(())
}

async fn chat(hk: &HostKernel, c: &mut Checks, cid: &str, provider_id: &str, model: &str, can: Value, parent: &str) -> Result<()> {
    let mut lines = Map::new();
    lines.insert("memory".into(), all());
    lines.extend(can.as_object().cloned().unwrap_or_default());
    let rec = hk
        .create(json!({"parent_id": parent, "handler_module": "ai_chat.tools", "id": cid,
                       "provider_id": provider_id, "model": model, 
                       "context_window": 262144, "memory_store_id": "memory", "can": lines}))
        .await?;
    c.need(rec["id"] == cid, format!("create chat {cid}: {}", short(&rec, 160)));
    Ok(())
}

async fn history_text(hk: &HostKernel, aid: &str) -> Result<String> {
    Ok(hk.send(aid, json!({"type": "history", "limit": 500})).await?.data.to_string())
}

/// Send a message to chat `cid`; the text, once it names the refusal of provider `pid`.
async fn refused_by_name(hk: &HostKernel, cid: &str, pid: &str, bound: Duration) -> Result<String> {
    let out = hk.send(cid, json!({"type": "send", "client_id": "cli", "text": "hello there"})).await?;
    let want = format!("cannot watch provider `{pid}`");
    let end = Instant::now() + bound;
    let mut seen = out.data.to_string();
    while !seen.contains(&want) && Instant::now() < end {
        // NO EVENT: the refusal is read off `history` and `status`, calls with no push to the run
        tokio::time::sleep(Duration::from_millis(200)).await;
        seen = format!("{}{}{}", out.data, history_text(hk, cid).await?, hk.send(cid, json!({"type": "status"})).await?.data);
    }
    Ok(seen)
}

fn messages(p: &fantastic_e2e::mocks::Request) -> String {
    p.body.as_ref().map(|b| b["messages"].clone()).filter(|m| !m.is_null()).unwrap_or(json!([])).to_string()
}

/// Part 4: the provider on a SECOND kernel, reached through a `ws_bridge`.
/// 5. No model, on providers with no `default_model` whose server lists no model (a Responses
/// server: it has no `/v1/models`). (a) A `complete` that names none, on a provider whose record
/// holds a `model`: refused, and the refusal says that `model` is not used for this and which
/// field to set. (b) A chat that names none, on a provider that names none: its pass ends for
/// want of a model and its `status` says `no_model` from then on (not before the pass), and no
/// more once its record names a model.
async fn no_model(hk: &HostKernel, c: &mut Checks) -> Result<()> {
    let mn = Mock::start(fantastic_e2e::mocks::Provider::Responses, "mock-none").await?;
    let out = no_model_steps(hk, c, &mn).await;
    mn.stop();
    out
}

async fn no_model_steps(hk: &HostKernel, c: &mut Checks, mn: &Mock) -> Result<()> {
    let endpoint = mn.url().trim_end_matches("/responses").to_string();
    // (a) the refusal: a provider whose record holds a `model`, asked to `complete` with none
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": NO_MODEL_PROV,
                       "endpoint": endpoint, "model": MODEL_A, "context_window": 262144, "max_tokens": 8192,
                       "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory",
                       "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == NO_MODEL_PROV, format!("create provider {NO_MODEL_PROV}: {}", short(&rec, 160)));
    let got = hk.send(NO_MODEL_PROV, json!({"type": "complete", "rid": "e150", "messages": [{"role": "user", "content": "hi"}]})).await?.data.to_string();
    c.need(got.contains("complete: no model") && got.contains("its `model` is not used for this: set `default_model`"),
           format!("a `complete` with no model is refused, and the refusal says the provider's own `model` is not used and which field to set: {}", got.chars().take(400).collect::<String>()));
    c.need(mn.pass_count() == 0, format!("no request reached the server: {}", mn.pass_count()));
    // (b) `status`: a chat that names no model, on a provider that names none either
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": NAMELESS_PROV,
                       "endpoint": endpoint, "context_window": 262144, "max_tokens": 8192,
                       "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory",
                       "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == NAMELESS_PROV, format!("create provider {NAMELESS_PROV}: {}", short(&rec, 160)));
    chat(hk, c, NO_MODEL_AI, NAMELESS_PROV, "", json!({NAMELESS_PROV: complete()}), "rest").await?;
    let before = hk.send(NO_MODEL_AI, json!({"type": "status"})).await?.data;
    c.need(before.get("no_model").is_none(), format!("before any pass `status` says nothing of a model: {}", short(&before, 200)));
    let out = hk.send(NO_MODEL_AI, json!({"type": "send", "client_id": "cli", "text": "Say anything."})).await?;
    c.need(!truthy(&out["error"]), format!("the chat accepts a send: {}", short(&out, 160)));
    let mut status = Value::Null;
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        status = hk.send(NO_MODEL_AI, json!({"type": "status"})).await?.data;
        if status["no_model"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    c.need(status["no_model"] == true, format!("after the pass that ended for want of a model `status` says no_model: {} · history: {}", short(&status, 300), history_text(hk, NO_MODEL_AI).await?.chars().take(500).collect::<String>()));
    c.need(mn.pass_count() == 0, format!("no request reached the server: {}", mn.pass_count()));
    // the chat's record names a model: what the last pass lacked is not said of it any more
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": NO_MODEL_AI, "model": MODEL_A})).await?;
    let after = hk.send(NO_MODEL_AI, json!({"type": "status"})).await?.data;
    c.need(r["updated"] == true && after.get("no_model").is_none(), format!("once the chat names a model `status` says it no more: {}", short(&after, 200)));
    Ok(())
}

async fn across_the_bridge(spec: &KernelSpec, hk: &HostKernel, c: &mut Checks) -> Result<()> {
    let mfar = Mock::vllm(MODEL_FAR).await?;
    let pwork = oslayer::mkdtemp("e2e-split-far-")?;
    let mut far = HostKernel::boot(spec, &pwork).await?;
    let out = bridge_steps(&far, hk, &mfar, c).await;
    far.close().await;
    mfar.stop();
    let _ = std::fs::remove_dir_all(&pwork);
    out
}

async fn bridge_steps(far: &HostKernel, hk: &HostKernel, mfar: &Mock, c: &mut Checks) -> Result<()> {
    // the far kernel dials this one: this kernel then reaches its agents as `<guid>|<id>`
    let rec = far
        .create(json!({"parent_id": "rest", "handler_module": "ws_bridge.tools", "id": BRIDGE, "transport": "ws",
                       "host": "127.0.0.1", "port": hk.port, "peer_id": "ws"}))
        .await?;
    c.need(rec["id"] == BRIDGE, format!("create {BRIDGE} → :{}: {}", hk.port, short(&rec, 160)));
    let up = far.send(BRIDGE, json!({"type": "reflect"})).await?;
    c.need(up["connected"] == true, format!("the far bridge is up: {}", short(&up, 160)));
    // the guid is the operator's frame, never on a reflect over rest: the far root's record
    // holds it once the boot's mint is written (a later write: its arrival is the event)
    let state = far.workdir.join(".fantastic");
    let root_rec = || {
        std::fs::read_to_string(state.join("agent.yaml"))
            .ok()
            .and_then(|t| serde_yaml::from_str::<Value>(&t).ok())
            .unwrap_or(Value::Null)
    };
    fantastic_e2e::fswatch::until(&state, || truthy(&root_rec()["guid"]), 10.0).await;
    let g = root_rec();
    let guid = g["guid"].clone();
    c.need(truthy(&guid), format!("the far kernel's guid: {guid} (its root record: {})", short(&g, 200)));
    // the bridge that serves this kernel's calls there holds the line on the far provider
    make_provider(far, c, REMOTE_PROV, mfar, MODEL_FAR).await?;
    let r = far.send(&far.root_id, json!({"type": "update_agent", "id": BRIDGE, "can": {REMOTE_PROV: complete()}})).await?;
    c.need(r["updated"] == true, format!("the far bridge may call its provider: {}", short(&r, 160)));
    let far_id = format!("{}|{REMOTE_PROV}", guid.as_str().unwrap_or(""));
    let made = hk
        .send(&hk.root_id, json!({"type": "create_agent", "parent_id": "rest", "handler_module": "ai_chat.tools", "id": REMOTE_AI,
                                  "provider_id": far_id, "model": MODEL_FAR, "context_window": 262144,
                                  "memory_store_id": "memory", "can": {"memory": all(), far_id.clone(): complete()}}))
        .await?;
    if !c.known_bug(763, made["id"] == REMOTE_AI, format!("a chat holding a line on the peer `{far_id}` is created: {}", short(&made.data, 200))) {
        return Ok(());
    }
    mfar.reply(&[&format!("Answer from the far kernel.{DONE}")]);
    let out = hk.send(REMOTE_AI, json!({"type": "send", "client_id": "cli", "text": "Ask the far provider."})).await?;
    c.need(!truthy(&out["error"]), format!("the chat accepts a send: {}", short(&out, 160)));
    let passes_f = passes_at_least(mfar, 1, B60).await;
    c.need(idle(hk, &[REMOTE_AI], B60).await?, "the remote-provider pass settles");
    c.need(passes_f.len() == 1, format!("the far kernel's server saw the request: {}", passes_f.len()));
    c.need(history_text(hk, REMOTE_AI).await?.contains("Answer from the far kernel."),
           "the transcript is on the chat's kernel; the provider's is on the far one");
    c.need(!history_text(far, REMOTE_PROV).await?.contains("Answer from the far kernel."),
           "the far provider holds none of it");
    Ok(())
}

async fn steps(spec: &KernelSpec, hk: &HostKernel, ma: &Mock, mb: &Mock, c: &mut Checks) -> Result<()> {
    // ── 1 · the local split ──
    println!("\n── 1 · local split ──");
    make_provider(hk, c, PROV, ma, MODEL_A).await?;
    chat(hk, c, AI, PROV, MODEL_A, json!({PROV: complete()}), "rest").await?;
    ma.reply(&[&format!("First answer.{DONE}")]);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "Say the first thing."})).await?;
    c.need(!truthy(&out["error"]), format!("the chat accepts a send: {}", short(&out, 160)));
    let passes = passes_at_least(ma, 1, B60).await;
    c.need(idle(hk, &[AI], B60).await?, "the chat's pass settles");
    c.need(passes.len() == 1, format!("the provider's server saw one request: {}", passes.len()));
    let rec = record(hk, AI).await?;
    c.need(rec["provider_id"] == PROV && rec["endpoint"].is_null(),
           format!("the chat's record names its provider and holds no endpoint: provider_id={} endpoint={}",
                   rec["provider_id"], rec["endpoint"]));
    let prec = record(hk, PROV).await?;
    c.need(prec["endpoint"] == ma.url().as_str() && prec["provider_id"].is_null(),
           "the provider's record holds the endpoint and names no provider");
    let held = history_text(hk, AI).await?;
    c.need(held.contains("First answer.") && held.contains("Say the first thing."),
           format!("the chat's history holds the transcript: {}", held.chars().take(200).collect::<String>()));
    c.need(!history_text(hk, PROV).await?.contains("First answer."), "the provider holds none of the transcript");

    // ── 2 · swap the provider ──
    println!("\n── 2 · swap ──");
    make_provider(hk, c, PROV2, mb, MODEL_B).await?;
    let mut cc = record(hk, AI).await?["can"].as_object().cloned().unwrap_or_default();
    cc.insert(PROV2.into(), complete());
    let r = hk
        .send(&hk.root_id, json!({"type": "update_agent", "id": AI, "provider_id": PROV2, "model": MODEL_B, "can": cc}))
        .await?;
    c.need(r["updated"] == true, format!("update_agent: the chat's provider_id → {PROV2}: {}", short(&r, 160)));
    mb.reply(&[&format!("Second answer.{DONE}")]);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "Now the second thing."})).await?;
    c.need(!truthy(&out["error"]), format!("the chat accepts a send: {}", short(&out, 160)));
    let passes_b = passes_at_least(mb, 1, B60).await;
    c.need(idle(hk, &[AI], B60).await?, "the swapped chat's pass settles");
    c.need(passes_b.len() == 1 && ma.pass_count() == 1,
           format!("the next pass went to the second server only: b={} a={}", passes_b.len(), ma.pass_count()));
    let sent = passes_b.first().map(messages).unwrap_or_default();
    let model_seen = passes_b.first().and_then(|p| p.body.as_ref()).map(|b| b["model"].clone());
    c.need(model_seen == Some(json!(MODEL_B)), "the request names the chat's model");
    c.need(sent.contains("First answer.") && sent.contains("Say the first thing."),
           "the request to the new provider carries the rows of the earlier pass");
    c.need(history_text(hk, AI).await?.contains("Second answer."), "the chat's history holds the second answer");

    // ── 3 · the lines: the caller's own, and the cap ──
    println!("\n── 3 · lines ──");
    chat(hk, c, NO_GRANT, PROV, MODEL_A, json!({}), "rest").await?;
    let seen = refused_by_name(hk, NO_GRANT, PROV, Duration::from_secs(30)).await?;
    c.need(seen.contains(&format!("cannot watch provider `{PROV}`")),
           format!("a chat with no line on its provider is refused by the provider's name: {}", seen.chars().take(200).collect::<String>()));
    c.need(ma.pass_count() == 1, format!("it never reached the server: {} request(s) in all", ma.pass_count()));
    // (a) a chat holding the line completes; the provider's record is untouched
    let prov_before = sorted_json(&hk.stored(PROV)?);
    chat(hk, c, HOLDS_LINE, PROV, MODEL_A, json!({PROV: complete()}), "rest").await?;
    ma.reply(&[&format!("Third answer.{DONE}")]);
    let out = hk.send(HOLDS_LINE, json!({"type": "send", "client_id": "cli", "text": "The third thing."})).await?;
    c.need(!truthy(&out["error"]), format!("the chat holding the line accepts a send: {}", short(&out, 160)));
    passes_at_least(ma, 2, B60).await;
    c.need(idle(hk, &[HOLDS_LINE], B60).await?, "its pass settles");
    c.need(ma.pass_count() == 2 && history_text(hk, HOLDS_LINE).await?.contains("Third answer."),
           format!("a chat holding the line completes: {} request(s) in all", ma.pass_count()));
    c.need(sorted_json(&hk.stored(PROV)?) == prov_before && prov_before != "{}",
           "the provider's record is byte-equal before and after (it can neither widen nor block)");
    // (b) the cap: the line held under an ancestor whose tree does not hold the provider.
    // `mid` holds the `memory` line only, so the cap cuts the provider alone.
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": MID, "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == MID, format!("create {MID} (no line on {PROV}): {}", short(&rec, 160)));
    let capped = hk
        .send(&hk.root_id, json!({"type": "create_agent", "parent_id": MID, "handler_module": "ai_chat.tools", "id": CAPPED,
                                  "provider_id": PROV, "model": MODEL_A, "context_window": 262144,
                                  "memory_store_id": "memory", "can": {"memory": all(), PROV: complete()}}))
        .await?;
    let want = format!("is over its parent's cap — '{MID}' holds no line on '{PROV}'");
    c.need(capped["error"].as_str().is_some_and(|e| e.contains(&want)) && hk.stored(CAPPED)?.as_object().is_some_and(Map::is_empty),
           format!("the cap: {MID} holds no line on {PROV}, so a child holding one is refused at its birth: {}",
                   short(&capped.data, 200)));
    c.need(ma.pass_count() == 2, format!("the capped chat never reached the server: {} in all", ma.pass_count()));

    // ── 5 · no model for a pass (team #524, #1320) ──
    println!("\n── 5 · no model ──");
    no_model(hk, c).await?;

    // ── 4 · the provider on another kernel, across the bridge ──
    println!("\n── 4 · across the bridge ──");
    across_the_bridge(spec, hk, c).await?;
    Ok(())
}
