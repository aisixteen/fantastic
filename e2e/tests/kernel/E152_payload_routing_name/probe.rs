//! kernel/payload_routing_name — a routing name beside `routing` reaches its target. NO MODEL.
//!
//! Why whole product: the name `id` among the arguments a model's call gives its verb is routed through the packaged host's `create_agent` and the result is read in the tree; the routing happens on the whole send path.
//!
//! A local OpenAI-compatible server (`mocks`) plays the model; the kernel's own
//! `ai_chat.tools` chat completes through a `vllm_backend` provider on the PACKAGED Rust host,
//! every call from the test through `web_rest`. The target is the kernel's own `create_agent`,
//! which takes `id` (the new agent's id), and `id` is also a routing name (the call's label):
//! the one name that shows both readings.
//!
//! SCRIPT, one model answer per request:
//!   1. the routing form: `routing` names the target and a routing `id` that labels the
//!      call; beside it stand `type` create_agent and the verb's own `id`. They are delivered
//!      WHOLE: the new agent `made` exists under the verb's id and the label appears nowhere in
//!      its record;
//!   2. the same call in the INLINE form (`target_id` directly among the verb's arguments, no
//!      `routing`): the reader refuses it (one call form, #528), the refusal names what is
//!      missing, and `made2` is never created;
//!   3. the routing form again, its `arguments` written as their JSON text (#1345): the call
//!      runs, `made3` exists;
//!   4. a plain answer + `done`.

use fantastic_e2e::ai::grammar::render as grammar_call;
use fantastic_e2e::ai::toolparse::send_routed;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, last_user, passes_at_least, record};
use fantastic_e2e::lines::{all, create};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Mock, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::json;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "payload_routing_name", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
const PROV: &str = "ai_prov";
const MADE: &str = "made";
const MADE2: &str = "made2";
const MADE3: &str = "made3";
const MODEL: &str = "mock-scripted";

fn made(aid: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut p = json!({"type": "create_agent", "handler_module": "ram_store.tools", "parent_id": "rest", "id": aid});
    p.as_object_mut().expect("an object").extend(extra.as_object().cloned().unwrap_or_default());
    p
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-payload-routing-")?;
    let m = Mock::vllm(MODEL).await?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &m, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, m: &Mock, c: &mut Checks) -> Result<()> {
    let token = fantastic_e2e::ws::token("t");
    let label = format!("make-notes-{token}");
    let routed = send_routed(&json!({"target_id": "kernel", "id": label}), &made(MADE, json!({})));
    let mut inline_args = made(MADE2, json!({}));
    inline_args["target_id"] = json!("kernel");
    let inline = grammar_call("send", &inline_args);
    let mut twice: serde_json::Value = serde_json::from_str(&send_routed(&json!({"target_id": "kernel"}), &made(MADE3, json!({}))))?;
    twice["arguments"] = json!(twice["arguments"].to_string());
    let script = [routed, inline, twice.to_string(), format!("Saw them. {DONE}")];
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI, "provider_id": PROV, "model": MODEL,
                       "context_window": 262144, "memory_store_id": "memory",
                       // the AI may create exactly these three ids under `rest`, as ram stores;
                       // `rest` hands the line out from its own `create *` on itself
                       "can": {"rest": create(&[MADE, MADE2, MADE3], json!({"ram_store.tools": {"*": "*"}})),
                               "memory": all(), PROV: provider()}}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    m.reply_all(script.iter().cloned());
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": format!("Make notes ({token}).")})).await?;
    c.need(!fantastic_e2e::value::truthy(&out["error"]), format!("the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, script.len(), Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chain settles (no AI task left in `ps`)");
    let passes = m.passes();
    for (i, t) in passes.iter().enumerate() {
        let lu: String = last_user(t).chars().take(500).collect();
        println!("  ── request {}: last user message ──\n{}", i + 1, lu.lines().map(|l| format!("     {l}")).collect::<Vec<_>>().join("\n"));
    }
    c.need(passes.len() == script.len(), format!("one request per scripted answer: {} for {}", passes.len(), script.len()));
    let mut u: Vec<String> = passes.iter().map(last_user).collect();
    u.resize(script.len().max(u.len()), String::new());

    // 1 · the routing form: the verb's arguments are delivered whole, their own `id` makes the agent
    let rec = record(hk, MADE).await?;
    c.need(rec["id"] == MADE && rec["handler_module"] == "ram_store.tools",
           format!("the new agent exists under the verb's own id: {rec}"));
    c.need(!rec.to_string().contains(&label), "the routing id labels the call, it was not delivered");
    c.need(u[1].contains(MADE) && !u[1].to_lowercase().contains("error"),
           format!("request 2 carries the create reply: {:?}", fantastic_e2e::value::cut(&u[1], 300)));
    // 2 · the inline form: refused by the parser, which names the routing, nothing made
    let rec2 = record(hk, MADE2).await?;
    c.need(u[2].contains("a send needs `routing`")
           && !fantastic_e2e::value::truthy(&rec2),
           format!("the inline call is refused, told what it lacks, and creates nothing: {:?} {rec2}",
                   fantastic_e2e::value::cut(&u[2], 300)));
    // 3 · arguments written as their JSON text are the arguments
    let rec3 = record(hk, MADE3).await?;
    c.need(rec3["id"] == MADE3 && u[3].contains(MADE3) && !u[3].to_lowercase().contains("error"),
           format!("the call whose arguments came as a JSON text ran: {:?} {rec3}", fantastic_e2e::value::cut(&u[3], 300)));
    Ok(())
}
