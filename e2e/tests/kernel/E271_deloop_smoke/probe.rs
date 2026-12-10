//! kernel/deloop_smoke — the shipped kernel loads the DE-LOOPED AI agents and the script executor,
//! and a durable authored agent (a "mind") boots and is addressable. NO MODEL.
//!
//! Why whole product: the shipped kernel loads the de-looped AI agents and the script executor and boots a durable authored agent, all read over REST on the packaged binary.
//!
//! Every LLM backend is a context-managed conversational completion with the tool loop REMOVED
//! (the chat's verbs are `send`, `history`, `recall`, `context_status`, … and NO `refresh_menu`);
//! the agentic loop is emergent — an authored agent on the ONE script executor (`exec_bridge`)
//! drives the tool loop itself. On the packaged rust kernel, over `web_rest`:
//!
//!   1. the AI agent (`ai_chat`) answers `reflect part=docs` with the context verbs `recall` and
//!      `context_status`, with `send` and `history`, and WITHOUT `refresh_menu`;
//!   2. the bundle catalog carries the AI backends (`ollama_backend`, `anthropic_backend`) and
//!      `exec_bridge`;
//!   3. a durable authored agent started on `exec_bridge` (the reference wire client plus an echo
//!      program that declares a `ping` verb) returns a `job_id`, and a `ping` to the agent is
//!      queued to its inbox (`{queued: true}`, polled until the program has declared the verb):
//!      the emergent-loop seat receives its messages through `on_message`.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "deloop_smoke", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A durable authored agent: on each `ping` in its inbox it echoes back.
const ECHO: &str = "import time
kernel.send(kernel.self_id, {'type': 'declare_verbs', 'verbs': [{'name': 'ping', 'description': 'a ping', 'inputSchema': {'type': 'object'}}]})
def _on(m):
    if isinstance(m, dict) and m.get('type') == 'ping':
        kernel.emit({'type': 'echo', 'text': m.get('text'), 'client_id': m.get('client_id')})
kernel.on_message(_on)
kernel.reflect('kernel')  # FIFO round-trip: on_message registered upstream
print('READY', flush=True)
while True:
    time.sleep(3600)
";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let work = oslayer::mkdtemp("e2e-deloop-smoke-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let r = steps(&hk, &work, &py, &mut c).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, work: &Path, py: &str, c: &mut Checks) -> Result<()> {
    // 1 · the AI agent loaded DE-LOOPED: context verbs present, the tool-loop menu gone.
    let made = hk.send(&hk.root_id, json!({"type": "create_agent", "parent_id": "rest", "handler_module": "ai_chat.tools", "id": "the_ai"})).await?;
    c.need(made["id"] == "the_ai", format!("create the AI agent: {}", short(&made.data, 200)));
    let docs = hk.send("the_ai", json!({"type": "reflect", "part": "docs"})).await?;
    let verbs: BTreeSet<String> = docs["verbs"].as_object().map(|v| v.keys().cloned().collect()).unwrap_or_default();
    c.need(verbs.contains("recall") && verbs.contains("context_status"), format!("the de-looped context verbs are present: {verbs:?}"));
    c.need(!verbs.contains("refresh_menu"), "refresh_menu is gone (the loop is removed)");
    c.need(verbs.contains("send") && verbs.contains("history"), "send and history are present");

    // 2 · the catalog carries the AI backends and the script executor.
    let cat = hk.send("rest", json!({"type": "reflect", "bundles": "all", "tree": "none"})).await?;
    let kinds: BTreeSet<String> = cat["bundles"].as_array().into_iter().flatten().filter_map(|b| b["name"].as_str().map(str::to_string)).collect();
    let want = ["ollama_backend", "anthropic_backend", "exec_bridge"];
    let missing: Vec<&str> = want.iter().copied().filter(|k| !kinds.contains(*k)).collect();
    c.need(missing.is_empty(), format!("the catalog carries the de-looped backends and exec_bridge; missing {missing:?} of {kinds:?}"));

    // 3 · a durable authored agent boots on the script executor and is addressable.
    let made = hk
        .create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": "the_mind",
                       "cwd": work.to_string_lossy(), "inherit_env": ["PATH"], "allowed": [".*"]}))
        .await?;
    c.need(made["id"] == "the_mind", format!("create the exec_bridge agent: {}", short(&made.data, 200)));
    let conn = hk.send("the_mind", json!({"type": "connector"})).await?;
    let source = conn["source"].as_str().unwrap_or_default().to_string();
    c.need(!source.is_empty(), format!("the reference wire client is served: {}", short(&conn.data, 120)));
    let program = format!("{source}\n{ECHO}");
    let started = hk.send("the_mind", json!({"type": "start", "command": py, "args": ["-u", "-c", program]})).await?;
    c.need(started["job_id"].is_i64(), format!("exec_bridge start returns a job_id: {}", short(&started.data, 200)));
    let ack = poll(Duration::from_secs(30), Duration::from_millis(200), || async {
        let r = hk.send("the_mind", json!({"type": "ping", "text": "hi", "client_id": "c"})).await?;
        Ok((r["queued"] == true).then_some(r.data))
    })
    .await?;
    c.need(ack.is_some(), "the addressable inbox acks the message `ping` as queued {queued: true}");
    Ok(())
}
