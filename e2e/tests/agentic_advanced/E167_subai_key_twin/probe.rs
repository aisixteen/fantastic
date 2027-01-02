//! agentic_advanced/subai_key_twin — the key line a builder hands its new chat. NO MODEL.
//!
//! Why whole product: the key line a builder hands its chat is checked against the packaged host's grant checks on every ancestor, with the completion reaching a live HTTP server.
//!
//! The free twin of the key wiring in `subai_graph` (E31): the builder `ai` holds the key
//! store line (`creds: get`, written by the operator beside its `create` line, as E31's
//! `_wire_builder` writes it) and hands the chat `hour_ai` its own in the `create_agent`
//! that makes it, before `hour_ai_prov` exists under the chat. Every ancestor of the
//! provider whose tree does not hold the key store caps its `creds` call, so the chat's
//! line is what lets the key through. The operator writes no line on a model-made agent:
//! in a GPU run of E31 an operator line written by a 2 s poll after the chat existed was
//! replaced by the builder's own `can` update, and every completion of the provider
//! failed `credentials creds/vllm: no agent 'creds'`.
//!
//! Two local OpenAI-compatible mocks play the models: `B` the builder's (no key), `H` the
//! new chat's (it refuses a request without the key). The packaged rust host runs the
//! chain, driven over `web_rest`. The builder's lines are E31's: `creds: get`, and E30's
//! `create` line on itself for the chat and provider bundles, the provider's `can` forced
//! to `creds: get`.
//!
//!   1. the builder answers `create_agent hour_ai` (its `can`: `memory`, `creds: get`),
//!      then `create_agent hour_ai_prov` under it (keyed, `credentials` on `creds`), then
//!      `done`; a tick to `hour_ai` completes on `H` WITH the key, no request refused;
//!   2. the builder rewrites `hour_ai`'s `can` without the key line, then an answer with no call; the
//!      provider's key line goes with it (#918: a narrowed line takes its children's); a
//!      tick fails `no agent 'creds'` and reaches `H` not at all (the GPU run's failure);
//!   3. the builder rewrites it with the line kept, and makes the provider again (its
//!      `can` is forced by the builder's create line, so only a create sets it), then
//!      `done`; a tick completes on `H` with the key again.

use fantastic_e2e::agentic::new_tool::call;
use fantastic_e2e::ai::connect::CHAT_MODULE;
use fantastic_e2e::ai::wire::{self, HOME};
use fantastic_e2e::fixtures::passes::run_pass;
use fantastic_e2e::fixtures::{provider, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, passes_at_least};
use fantastic_e2e::lines;
use fantastic_e2e::mocks::{Kind, Mock, Request, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::stores::{credentials, CREDS};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "subai_key_twin", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
const AI_PROV: &str = "ai_prov";
const SUB_AI: &str = "hour_ai";
const SUB_PROV: &str = "hour_ai_prov";
const SUB_CODE: &str = "hour_code";
const PROV_MODULE: &str = "vllm_backend.tools";
const EXEC_MODULE: &str = "exec_bridge.tools";
const MODEL: &str = "mock-scripted";
const REF: &str = "twin";
const KEY_VAR: &str = "E167_TWIN_KEY";
const FAILED: &str = "no agent 'creds'";

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Pass => "pass",
        Kind::Probe => "probe",
        Kind::Task => "task",
        Kind::About => "about",
        Kind::Refused => "refused",
        Kind::Other => "other",
    }
}

fn kinds(reqs: &[Request]) -> String {
    format!("[{}]", reqs.iter().map(|q| format!("'{}'", kind_name(q.kind))).collect::<Vec<_>>().join(", "))
}

fn key_line() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(CREDS.into(), fantastic_e2e::fixtures::get());
    m
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let rt = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &rt)?;
    let key = format!("twin-{}", token_hex(8)); // a test value: no model reads it
    // the STORE reads it (env backend), never a record: it goes to the kernel's own env
    spec.env.push((KEY_VAR.to_string(), key.clone()));
    let b = Mock::vllm(MODEL).await?;
    let h = Mock::vllm(MODEL).await?;
    h.require_key(Some(&key));
    let work = oslayer::mkdtemp("e2e-subai-key-twin-")?;
    let mut hk = match HostKernel::boot(&spec, &work).await {
        Ok(k) => k,
        Err(e) => {
            b.stop();
            h.stop();
            let _ = std::fs::remove_dir_all(&work);
            return Err(e);
        }
    };
    let mut c = Checks::new();
    let out = steps(&hk, &b, &h, &key, &mut c).await;
    hk.close().await;
    b.stop();
    h.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&rt))
}

/// One builder chain: the scripted answers, then wait for it to settle.
async fn build(hk: &HostKernel, b: &Mock, c: &mut Checks, script: &[String]) -> Result<()> {
    let start = b.pass_count();
    b.reply_all(script.iter().cloned());
    let out = wire::send(hk, AI, json!({"type": "send", "client_id": "cli", "text": "Build the routine."})).await?;
    c.need(out["accepted"] == true, format!("the builder's send is accepted: {}", short(&out, 300)));
    // the send is acked at once (#795): the chain is over once every scripted answer was
    // asked for and nothing of the twin runs
    passes_at_least(b, start + script.len(), Duration::from_secs(90)).await;
    c.need(idle(hk, &[AI, SUB_AI], Duration::from_secs(90)).await?, "the builder's chain settles");
    // an ABSENCE window: no event says nothing more came, so a short beat is the check
    tokio::time::sleep(Duration::from_millis(500)).await;
    c.need(
        b.pass_count() - start == script.len(),
        format!("one builder request per scripted answer: {} for {}", b.pass_count() - start, script.len()),
    );
    Ok(())
}

/// A message to the new chat, as the clock's would be: `H`'s requests it made, and the
/// chat's rows after it, as text. `refused`: the provider pass fails on the key store, and
/// a failed pass raises out of the send.
async fn tick(hk: &HostKernel, h: &Mock, c: &mut Checks, refused: bool) -> Result<(Vec<Request>, String)> {
    let start = h.requests().len();
    let out = run_pass(hk, SUB_AI, json!({"type": "send", "client_id": "cli", "text": "tick"}), 60.0).await?;
    if refused {
        c.need(out.error.as_deref().unwrap_or("").contains(FAILED), format!("the tick fails on the key store ({FAILED}): {}", out.note(300)));
    } else {
        c.need(!out.failed(), format!("the tick is accepted: {}", out.note(300)));
    }
    c.need(idle(hk, &[AI, SUB_AI], Duration::from_secs(90)).await?, "the new chat's chain settles");
    let rows = wire::send(hk, SUB_AI, json!({"type": "rows"})).await?["rows"].clone();
    let rows = if rows.is_null() { json!([]) } else { rows };
    Ok((h.requests()[start..].to_vec(), rows.to_string()))
}

async fn sub_can(hk: &HostKernel) -> Result<Value> {
    Ok(fantastic_e2e::value::or_empty(&wire::send(hk, SUB_AI, json!({"type": "reflect"})).await?["can"]))
}

#[allow(clippy::too_many_lines)]
async fn steps(hk: &HostKernel, b: &Mock, h: &Mock, key: &str, c: &mut Checks) -> Result<()> {
    let root = hk.root_id.clone();
    let sh = |v: &Value| short(v, 300);
    let creator_line = json!({"can": {CREDS: fantastic_e2e::fixtures::get()}});
    let mut prov_what = json!({"*": "*"});
    prov_what["can"] = creator_line["can"].clone();
    let own = lines::create(&[SUB_AI, SUB_PROV, SUB_CODE], json!({CHAT_MODULE: {"*": "*"}, PROV_MODULE: prov_what, EXEC_MODULE: {"*": "*"}}));
    let mut can = Map::new();
    can.insert("memory".into(), lines::all());
    can.insert(AI_PROV.into(), provider());
    let mut chat_can = Map::new();
    chat_can.insert("memory".into(), lines::all());
    chat_can.extend(key_line());

    let r = wire::send(
        hk,
        &root,
        json!({"type": "update_agent", "id": CREDS, "refs": {REF: {"host": h.host(), "env": {"api_key": KEY_VAR}}}}),
    )
    .await?;
    c.need(r["updated"] == true, format!("creds: the twin's ref, bound to H: {}", sh(&r)));
    let rec = hk
        .create(json!({"parent_id": HOME, "handler_module": PROV_MODULE, "id": AI_PROV, "endpoint": b.url(), "model": MODEL,
                       "max_tokens": 8192, "context_window": 262_144, "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": "memory",
                       "can": {"memory": lines::all()}}))
        .await?;
    c.need(rec["id"] == AI_PROV, format!("create {AI_PROV}: {}", sh(&rec)));
    let rec = hk
        .create(json!({"parent_id": HOME, "handler_module": CHAT_MODULE, "id": AI, "provider_id": AI_PROV, "model": MODEL,
                       "context_window": 262_144, "memory_store_id": "memory", "can": can.clone()}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", sh(&rec)));
    // the operator's lines on the builder, once it exists (E31 `_wire_builder`)
    let mut held = can.clone();
    held.insert(AI.into(), own);
    held.extend(key_line());
    let r = wire::send(hk, &root, json!({"type": "update_agent", "id": AI, "can": held})).await?;
    c.need(r["updated"] == true, format!("the builder's create and key lines: {}", sh(&r)));

    // the provider's create, keyed: its `can` is the one the builder's create line forces
    let make_prov = || {
        call(
            "kernel",
            "create_agent",
            &[
                ("handler_module", json!(PROV_MODULE)),
                ("parent_id", json!(SUB_AI)),
                ("id", json!(SUB_PROV)),
                ("endpoint", json!(h.url())),
                ("model", json!(MODEL)),
                ("max_tokens", json!(8192)),
                ("context_window", json!(262_144)),
                ("kv_slots", json!(4)),
                ("kv_overflow", json!("evict")),
                ("memory_store_id", json!("memory")),
                ("credentials", credentials(REF)),
                ("can", Value::Object(key_line())),
            ],
        )
    };

    // 1 · the key line handed in the create, before the provider exists
    build(
        hk,
        b,
        c,
        &[
            call(
                "kernel",
                "create_agent",
                &[
                    ("handler_module", json!(CHAT_MODULE)),
                    ("parent_id", json!(AI)),
                    ("id", json!(SUB_AI)),
                    ("provider_id", json!(SUB_PROV)),
                    ("model", json!(MODEL)),
                    ("context_window", json!(262_144)),
                    ("memory_store_id", json!("memory")),
                    ("can", Value::Object(chat_can.clone())),
                ],
            ),
            make_prov(),
            DONE.to_string(),
        ],
    )
    .await?;
    let got = sub_can(hk).await?;
    c.need(fantastic_e2e::value::same(&got, &Value::Object(chat_can.clone())), format!("{SUB_AI} holds the handed lines: {}", sh(&got)));
    let prov = wire::send(hk, SUB_PROV, json!({"type": "reflect"})).await?;
    c.need(
        prov["parent_id"] == SUB_AI && fantastic_e2e::value::same(&fantastic_e2e::value::or_empty(&prov["can"]), &Value::Object(key_line())),
        format!("{SUB_PROV} is under {SUB_AI}, holding only the key line: {}", sh(&prov)),
    );
    let (reqs, rows) = tick(hk, h, c, false).await?;
    let passes: Vec<&Request> = reqs.iter().filter(|q| q.kind == Kind::Pass).collect();
    c.need(
        !passes.is_empty() && passes.iter().all(|q| q.key.as_deref() == Some(key)),
        format!("the first completion carries the key: {} pass(es)", passes.len()),
    );
    c.need(
        !reqs.iter().any(|q| q.kind == Kind::Refused),
        format!("no request to H went without the key: {}", kinds(&reqs)),
    );
    c.need(!rows.contains(FAILED), "no pass of the new chat failed on the key store");

    // 2 · a `can` rewrite that drops the line: the key is refused
    build(
        hk,
        b,
        c,
        &[call("kernel", "update_agent", &[("id", json!(SUB_AI)), ("can", json!({"memory": lines::all()}))]), DONE.to_string()],
    )
    .await?;
    let got = sub_can(hk).await?;
    c.need(fantastic_e2e::value::same(&got, &json!({"memory": lines::all()})), format!("the rewrite replaced the field: {}", sh(&got)));
    let prov = wire::send(hk, SUB_PROV, json!({"type": "reflect"})).await?;
    c.need(fantastic_e2e::value::or_empty(&prov["can"]).get(CREDS).is_none(),
           format!("the provider's key line went with the chat's: {}", sh(&prov["can"])));
    let (reqs, rows) = tick(hk, h, c, true).await?;
    c.need(reqs.is_empty(), format!("nothing reached H without the line: {}", kinds(&reqs)));
    c.need(rows.contains(FAILED), format!("the new chat's pass failed on the key store ({FAILED})"));

    // 3 · the rewrite that keeps it: the key goes through again
    build(
        hk,
        b,
        c,
        &[
            call("kernel", "update_agent", &[("id", json!(SUB_AI)), ("can", Value::Object(chat_can.clone()))]),
            call("kernel", "delete_agent", &[("id", json!(SUB_PROV))]),
            make_prov(),
            DONE.to_string(),
        ],
    )
    .await?;
    let got = sub_can(hk).await?;
    c.need(fantastic_e2e::value::same(&got, &Value::Object(chat_can)), format!("the line is back: {}", sh(&got)));
    let prov = wire::send(hk, SUB_PROV, json!({"type": "reflect"})).await?;
    c.need(fantastic_e2e::value::same(&fantastic_e2e::value::or_empty(&prov["can"]), &Value::Object(key_line())),
           format!("the provider made again holds its key line: {}", sh(&prov["can"])));
    let (reqs, _) = tick(hk, h, c, false).await?;
    let passes: Vec<&Request> = reqs.iter().filter(|q| q.kind == Kind::Pass).collect();
    c.need(
        !passes.is_empty() && passes.iter().all(|q| q.key.as_deref() == Some(key)),
        format!("the completion carries the key again: {} pass(es)", passes.len()),
    );
    c.need(
        !reqs.iter().any(|q| q.kind == Kind::Refused),
        format!("no request to H went without the key: {}", kinds(&reqs)),
    );
    Ok(())
}
