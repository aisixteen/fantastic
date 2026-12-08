//! kernel/summary_once — a large reply whose summary says nothing is asked ONCE (#960). NO MODEL.
//!
//! The vLLM mock with its thought channel plays the model; the kernel's own `ai_chat.tools`
//! chat, completing through a `vllm_backend` provider on the PACKAGED rust host, runs the
//! chain, every call from the test through `web_rest`.
//!
//! The script, one model answer per request:
//!
//!   1. a `read` of a file over the fold size: its reply is a large reply;
//!   2. the summary task of that reply (#868): thinking only, no text;
//!   3. `done`;
//!   - a second message to the chat;
//!   4. `done`.
//!
//! Checks: four requests, one of them a summary task; the chat stores no `keep` row with
//! an empty summary (none at all); request 3 holds the reply folded, without its body and
//! without a summary; requests 1, 3 and 4 each extend the one before, message for message.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::fixtures::provider;
use fantastic_e2e::kernel_fx::{idle, messages, passes_at_least};
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::{Mock, Request};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "summary_once", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
const FILES: &str = "files";
const PROV: &str = "ai_prov";
const MODEL: &str = "mock-scripted";
const DONE: &str = "{\"name\":\"done\",\"arguments\":{}}";
/// The summary task's system block opens with these words.
const SUMMARY_TASK: &str = "Summarize the conversation excerpt";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::thinking(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-summary-once-")?;
    std::fs::create_dir(work.join("files"))?;
    // over the fold size (16 000 tokens at four characters each)
    std::fs::write(work.join("files/big.txt"), format!("head line\n{}", "x".repeat(80_000)))?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &m, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

fn is_summary(r: &Request) -> bool {
    messages(r).first().and_then(|x| x["content"].as_str()).is_some_and(|t| t.starts_with(SUMMARY_TASK))
}

/// `None` when `prev` is a prefix of `next`; else the first message that differs.
fn break_at(prev: &[Value], next: &[Value]) -> Option<usize> {
    prev.iter().enumerate().find(|(i, p)| next.get(*i) != Some(p)).map(|(i, _)| i)
}

async fn steps(hk: &HostKernel, m: &Mock, c: &mut Checks) -> Result<()> {
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FILES, "root": "files", "allow": ["."]})).await?;
    c.need(rec["id"] == FILES, format!("create {FILES}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let can = json!({"memory": all(), FILES: all(), PROV: provider()});
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI, "provider_id": PROV,
                       "model": MODEL, "max_tokens": 8192, "context_window": 1_000_000, "memory_store_id": "memory",
                       "can": can}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    m.reply_all(vec![
        send_text(FILES, &json!({"type": "read", "path": "big.txt"})),
        "<think>The reply is long; I keep thinking about how to put it and the budget runs out.</think>".to_string(),
        format!("Read it.\n{DONE}"),
        format!("Still here.\n{DONE}"),
    ]);
    let out = hk.send(AI, json!({"type": "send", "text": "Read big.txt."})).await?;
    c.need(!truthy(&out["error"]), format!("the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, 3, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chain settles after the first message");
    let out = hk.send(AI, json!({"type": "send", "text": "Again."})).await?;
    c.need(!truthy(&out["error"]), format!("the second send is accepted: {}", short(&out, 200)));
    passes_at_least(m, 4, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chain settles after the second message");

    let passes = m.passes();
    let summaries = passes.iter().filter(|r| is_summary(r)).count();
    c.need(passes.len() == 4, format!("four requests in all: {}", passes.len()));
    c.need(summaries == 1, format!("one summary request for the large reply: {summaries}"));

    let rows = hk.send(AI, json!({"type": "rows"})).await?;
    let keeps: Vec<Value> = rows["rows"].as_array().cloned().unwrap_or_default().into_iter().filter(|r| r["kind"] == "keep").collect();
    c.need(keeps.is_empty(), format!("a summary that says nothing keeps no row: {}", short(&json!(keeps), 300)));

    let chats: Vec<Vec<Value>> = passes.iter().filter(|r| !is_summary(r)).map(messages).collect();
    c.need(chats.len() == 3, format!("three chat requests: {}", chats.len()));
    if chats.len() == 3 {
        let after = json!(chats[1]).to_string();
        c.need(after.contains("<folded id=") && !after.contains(&"x".repeat(1000)), "the reply is folded from its first send, its body not sent");
        c.need(after.contains("head=\\\"head line\\\""), "the fold carries no summary (its head line shows)");
        for k in 1..3 {
            let at = break_at(&chats[k - 1], &chats[k]);
            c.need(at.is_none(), format!("chat request {} extends chat request {} byte for byte (first difference: {at:?})", k + 1, k));
        }
    }
    Ok(())
}
