//! kernel/call_fault_forms — one call fault, told in each call form (#1159), against a
//! SCRIPTED model. NO MODEL.
//!
//! Why whole product: the hint is read in the request a live model server receives after a refused call, on the packaged host, for a chat of each call form.
//!
//! A local OpenAI-compatible server plays the model; the kernel's own `ai_chat.tools` chat
//! (`call_form` `json`, then `xml`) completes through a `vllm_backend` provider on the
//! PACKAGED Rust host, every call from the test through `web_rest`.
//!
//! SCRIPT, per form: a call naming no tool, written in the chat's form; then a plain answer
//! and `done`. The request after the first answer holds the report: the malformed-call
//! head, a `send` shown in the chat's own form, and none of the other form's call syntax.

use fantastic_e2e::ai::grammar::{render, render_xml};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, last_user, passes_at_least};
use fantastic_e2e::lines::all;
use fantastic_e2e::fixtures::provider;
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "call_fault_forms", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MODEL: &str = "mock-scripted";
const HEAD: &str = "[malformed call — nothing ran]";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-call-fault-forms-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let mut out = Ok(());
    for form in ["json", "xml"] {
        let m = Mock::vllm(MODEL).await?;
        out = steps(&hk, &m, form, &mut c).await;
        m.stop();
        if out.is_err() {
            break;
        }
    }
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// One call of `form`: `name` with `arguments`.
fn written(form: &str, name: &str, arguments: &Value) -> String {
    if form == "xml" {
        render_xml(name, arguments)
    } else {
        render(name, arguments)
    }
}

async fn steps(hk: &HostKernel, m: &Mock, form: &str, c: &mut Checks) -> Result<()> {
    let ai = format!("ai_{form}");
    let prov = format!("prov_{form}");
    let fault = written(form, "no_such_tool", &json!({}));
    let done = written(form, "done", &json!({}));
    // the skeleton the hint shows is a `send` in the chat's own form: its opening, up to the
    // first comma or line break
    let opening = |f: &str| written(f, "send", &json!({})).split([',', '\n']).next().unwrap_or_default().to_string();
    let (own, other) = (opening(form), opening(if form == "xml" { "json" } else { "xml" }));
    let script = [format!("Trying.\n{fault}"), format!("Done now. {done}")];
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": prov, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == prov.as_str(), format!("create {prov}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": ai, "provider_id": prov, "model": MODEL,
                       "call_form": form, "context_window": 262144, "memory_store_id": "memory",
                       "can": {"memory": all(), prov.as_str(): provider()}}))
        .await?;
    c.need(rec["id"] == ai.as_str(), format!("create {ai}: {}", short(&rec, 200)));

    m.reply_all(script.iter().cloned());
    let out = hk.send(&ai, json!({"type": "send", "client_id": "cli", "text": "Go."})).await?;
    c.need(!fantastic_e2e::value::truthy(&out["error"]), format!("{form}: the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, script.len(), Duration::from_secs(60)).await;
    c.need(idle(hk, &[ai.as_str()], Duration::from_secs(60)).await?, format!("{form}: the chain settles"));
    let passes = m.passes();
    c.need(passes.len() == script.len(), format!("{form}: one request per scripted answer: {} for {}", passes.len(), script.len()));
    let report = passes.get(1).map(last_user).unwrap_or_default();
    c.need(report.starts_with(HEAD), format!("{form}: the report opens with the head: {:?}", cut(&report, 300)));
    c.need(report.contains(&own), format!("{form}: the hint writes a call in the chat's form: {:?}", cut(&report, 400)));
    c.need(!report.contains(&other), format!("{form}: no call of the other form in the hint: {:?}", cut(&report, 400)));
    Ok(())
}
