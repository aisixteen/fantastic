//! backends/subagent — a chat's model starts a child as a copy of itself (#1196). NO MODEL.
//!
//! Why whole product: the model's own call goes through the chat's parse, the kernel's
//! grant check as the asker and its `create_agent`, and the child then runs its own passes
//! on the copied provider and reaches its parent by the line it was given. No crate unit
//! joins the parse, the grants and two chats on a real provider.
//!
//! The shared vLLM mock, the kernel's own `openai_backend` provider, one lead chat. See
//! README.md.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::fixtures::passes::run_pass;
use fantastic_e2e::fixtures::{provider as provider_line, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::{all, create_any};
use fantastic_e2e::mocks::{newest_message, Mock, Provider, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "subagent", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const KEY_VAR: &str = "E2E_SA_KEY";
const MODEL: &str = "mock-sub";
const PROV: &str = "sa_prov";
const LEAD: &str = "sa_lead";
const REST: &str = "rest";
const KID: &str = "sa_kid";
const FORKED: &str = "sa_forked";
const HELLO: &str = "hello from the kid";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let mock = Mock::start(Provider::Vllm, MODEL).await?;
    spec.env.push((KEY_VAR.to_string(), format!("sa-e2e-{}", token_hex(12))));
    let work = oslayer::mkdtemp("e2e-subagent-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&hk, &mock, &mut c).await;
    hk.close().await;
    mock.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// An agent's stored record: `update_agent` answers with it (its name set again).
async fn record(hk: &HostKernel, id: &str, name: &str) -> Result<Value> {
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": id, "display_name": name})).await?;
    Ok(r["agent"].clone())
}

/// Whether a request the mock got from `from` on holds `text` (as the model reads it), within `secs`.
async fn heard(mock: &Mock, from: usize, text: &str, secs: u64) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        if mock.passes().into_iter().skip(from).any(|r| r.body_or_empty()["messages"].to_string().contains(text)) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// The `subagent` call's reply, the one that holds `text`, in a request from `from` on. It reaches
/// the lead in a request of its own, after the pass that made the call, and only then is the child
/// there. Empty after 30 s.
async fn child_made(mock: &Mock, from: usize, text: &str) -> String {
    let t0 = Instant::now();
    loop {
        let said = mock.passes().into_iter().skip(from).map(|r| newest_message(&r.body_or_empty())).find(|m| m.contains(text));
        match said {
            Some(m) => return m,
            None if t0.elapsed() > Duration::from_secs(30) => return String::new(),
            None => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

async fn steps(hk: &HostKernel, mock: &Mock, c: &mut Checks) -> Result<()> {
    let refs = json!({"mock": {"host": mock.host(), "env": {"api_key": KEY_VAR}}});
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": "creds", "refs": refs})).await?;
    c.need(r["updated"] == true, format!("creds: the mock's ref: {}", short(&r, 200)));
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "openai_backend.tools", "id": PROV,
                       "endpoint": mock.url(), "model": MODEL, "context_window": 262144, "max_tokens": 8192,
                       "credentials": {"store": "creds", "ref": "mock"},
                       "memory_store_id": "memory", "can": {"memory": all(), "creds": fantastic_e2e::fixtures::get()}}))
        .await?;
    c.need(r["id"] == PROV, format!("create the provider: {}", short(&r, 200)));
    let check = json!({"all_models": {"max_loops": 2}});
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": LEAD,
                       "provider_id": PROV, "model": MODEL, "context_window": 262144,
                       "context_titles": true, "line_summaries": true, "repeat_check": check,
                       "memory_store_id": "memory",
                       // `rest`'s own create line on its tree, where the lead and its children are
                       "can": {"memory": all(), PROV: provider_line(), REST: create_any()}}))
        .await?;
    c.need(r["id"] == LEAD, format!("create the lead: {}", short(&r, 200)));

    // ── copy: the lead's model starts a child ─────────────────────────────
    let make = json!({"type": "subagent", "id": KID, "name": "kid", "fields": {"line_summaries": false}});
    mock.clear().reply_all([send_text(LEAD, &make), DONE.to_string()]);
    let out = run_pass(hk, LEAD, json!({"type": "send", "client_id": "cli", "text": "start a helper"}), 60.0).await?;
    c.need(!out.failed(), format!("copy: the lead's pass: {}", out.note(200)));
    let reply = child_made(mock, 0, &json!({"id": KID}).to_string()).await;
    c.need(!reply.is_empty(), "copy: the lead is told its child is there");
    let kid = record(hk, KID, "kid").await?;
    for (field, want) in [
        ("provider_id", json!(PROV)),
        ("model", json!(MODEL)),
        ("context_titles", json!(true)),
        ("line_summaries", json!(false)),
        ("repeat_check", check.clone()),
    ] {
        c.need(kid[field] == want, format!("copy: the child's {field} is {want}: {}", short(&kid[field], 120)));
    }
    let can = &kid["can"];
    c.need(can["$parent"] == json!({"call": ["send"]}), format!("copy: the child holds send on its parent: {}", short(can, 300)));
    c.need(can[PROV] == provider_line() && can[REST] == create_any(), format!("copy: the lead's lines are the child's: {}", short(can, 300)));

    // ── reach: the child's model sends its parent ─────────────────────────
    let from = 0;
    mock.clear().reply_all([send_text(LEAD, &json!({"type": "send", "text": HELLO})), DONE.to_string(), DONE.to_string()]);
    let out = run_pass(hk, KID, json!({"type": "send", "client_id": "cli", "text": "say hello to your parent"}), 60.0).await?;
    c.need(!out.failed(), format!("reach: the child's pass: {}", out.note(200)));
    c.need(heard(mock, from, HELLO, 30).await, "reach: a request of the lead's carries the child's message");
    let _ = hk.quiet(&[LEAD, KID]).await;

    // ── fork: the conversation is copied too ──────────────────────────────
    let from = 0;
    mock.clear().reply_all([send_text(LEAD, &json!({"type": "subagent", "id": FORKED, "fork": true})), DONE.to_string()]);
    let out = run_pass(hk, LEAD, json!({"type": "send", "client_id": "cli", "text": "fork yourself"}), 60.0).await?;
    c.need(!out.failed(), format!("fork: the lead's pass: {}", out.note(200)));
    let reply = child_made(mock, from, "\"copied\"").await;
    let copied = reply
        .split("\"copied\":")
        .nth(1)
        .and_then(|s| s.trim_start().split(|ch: char| !ch.is_ascii_digit()).next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0);
    c.need(copied > 0, format!("fork: the reply names the rows copied: {}", short(&Value::String(reply.clone()), 300)));
    let forked = record(hk, FORKED, FORKED).await?;
    c.need(forked["can"]["$parent"] == json!({"call": ["send"]}), format!("fork: the forked child holds send on its parent: {}", short(&forked["can"], 200)));
    Ok(())
}
