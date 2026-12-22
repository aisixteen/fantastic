//! kernel/summary_once — a large reply whose summary says nothing is asked ONCE (#960). NO MODEL.
//!
//! Why whole product: the count of summary requests is read at a live HTTP model server while the packaged host runs the chain; a unit cannot see how many requests reach the wire.
//!
//! The vLLM mock with its thought channel plays the model; the kernel's own `ai_chat.tools`
//! chat, completing through a `vllm_backend` provider on the PACKAGED rust host, runs the
//! chain, every call from the test through `web_rest`.
//!
//! The script, one model answer per chat request:
//!
//!   1. a `read` of a file over the fold size: its reply is a large reply;
//!   2. `done` (before it, the summary task of the reply (#868), which the mock answers
//!      with thinking only, no text; its answer is held while a message arrives);
//!   3. `done`: this request is the first to hold that message;
//!   - a last message to the chat;
//!   4. `done`.
//!
//! Checks: four chat requests and one summary task; the chat stores no `keep` row with
//! an empty summary (none at all); chat request 2 holds the reply folded, without its body
//! and without a summary, and not the message that arrived during the summary, which request 3
//! holds; each chat request extends the one before, message for message.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::fixtures::provider;
use fantastic_e2e::kernel_fx::{idle, messages, passes_at_least};
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::{Kind, Mock};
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
/// The message sent while the summary is written.
const ARRIVED: &str = "ARRIVED-DURING-SUMMARY";
const DONE: &str = "{\"name\":\"done\",\"arguments\":{}}";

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

/// `None` when `prev` is a prefix of `next`; else the first message that differs.
fn break_at(prev: &[Value], next: &[Value]) -> Option<usize> {
    prev.iter().enumerate().find(|(i, p)| next.get(*i) != Some(p)).map(|(i, _)| i)
}

async fn steps(hk: &HostKernel, m: &Mock, c: &mut Checks) -> Result<()> {
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FILES, "root": "files", "allow": ["."]})).await?;
    c.need(rec["id"] == FILES, format!("create {FILES}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let can = json!({"memory": all(), FILES: all(), PROV: provider()});
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI, "provider_id": PROV,
                       "model": MODEL, "context_window": 1_000_000, "memory_store_id": "memory",
                       "can": can}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    m.task_answer("<think>The reply is long; I keep thinking about how to put it and the budget runs out.</think>");
    m.reply_all(vec![
        send_text(FILES, &json!({"type": "read", "path": "big.txt"})),
        format!("Read it.\n{DONE}"),
        format!("Noted.\n{DONE}"),
        format!("Still here.\n{DONE}"),
    ]);
    let gate = m.hold_task();
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "Read big.txt."})).await?;
    c.need(!truthy(&out["error"]), format!("the send is accepted: {}", short(&out, 200)));
    let asked = |m: &Mock| m.requests().iter().any(|r| r.kind == Kind::Task);
    c.need(m.until(asked, Duration::from_secs(60)).await, "the summary is asked");
    // the summary's answer is held: this message arrives while it is written
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": ARRIVED})).await?;
    c.need(!truthy(&out["error"]), format!("the send during the summary is accepted: {}", short(&out, 200)));
    c.need(m.pass_count() == 1, "the chat request waits for the summary");
    gate.notify_one();
    passes_at_least(m, 3, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chain settles after the first message");
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "Again."})).await?;
    c.need(!truthy(&out["error"]), format!("the last send is accepted: {}", short(&out, 200)));
    passes_at_least(m, 4, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chain settles after the last message");

    let summaries = m.requests().iter().filter(|r| r.kind == Kind::Task).count();
    c.need(summaries == 1, format!("one summary request for the large reply: {summaries}"));

    let rows = hk.send(AI, json!({"type": "rows"})).await?;
    let keeps: Vec<Value> = rows["rows"].as_array().cloned().unwrap_or_default().into_iter().filter(|r| r["kind"] == "keep").collect();
    c.need(keeps.is_empty(), format!("a summary that says nothing keeps no row: {}", short(&json!(keeps), 300)));

    let chats: Vec<Vec<Value>> = m.passes().iter().map(messages).collect();
    c.need(chats.len() == 4, format!("four chat requests: {}", chats.len()));
    if chats.len() == 4 {
        let after = json!(chats[1]).to_string();
        c.need(after.contains("<folded id=") && !after.contains(&"x".repeat(1000)), "the reply is folded from its first send, its body not sent");
        // a fold with no summary shows the body's first line in its `head`; a kept one does not
        c.need(after.contains("<folded id=") && after.contains(" head=\\\""), "the fold carries no summary (its head shows)");
        c.need(!after.contains(ARRIVED), "the request built after the summary holds no message that arrived during it");
        c.need(json!(chats[2]).to_string().contains(ARRIVED), "the next request holds the message that arrived during the summary");
        for k in 1..4 {
            let at = break_at(&chats[k - 1], &chats[k]);
            c.need(at.is_none(), format!("chat request {} extends chat request {} byte for byte (first difference: {at:?})", k + 1, k));
        }
    }
    Ok(())
}
