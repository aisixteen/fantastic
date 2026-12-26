//! kernel/delete_purges_memory — a deleted chat's history is gone for good. NO MODEL.
//!
//! Why whole product: the delete goes through the packaged kernel over REST, the purge
//! runs as the kernel's own task against the sqlite file, the process is stopped and a
//! new kernel boots the same directory; the store's file is read from the disk.
//!
//! The PACKAGED rust host, every call over `web_rest`:
//!
//!   1. BUILD: a `sqlite_store` on the record's `path`, one `vllm_backend` provider, two
//!      `ai_chat` agents (`gone`, `stays`) on that store; each runs one scripted pass,
//!      so each has its question and its answer in the store;
//!   2. DELETE `gone` with a plain `delete_agent`: the store holds no row and no fold of
//!      `gone`; `stays` has the same rows, same ids and content;
//!   3. STOP: the store's file and its WAL hold `stays`'s text and none of `gone`'s;
//!   4. BOOT the same directory: no row of `gone`, the same rows of `stays`;
//!   5. A chat made AGAIN on the deleted id has no rows; its first request carries the
//!      new message and nothing of the old conversation.

use fantastic_e2e::fixtures::provider;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::{idle, poll};
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{same, short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "delete_purges_memory", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const GONE: &str = "gone";
const STAYS: &str = "stays";
const STORE: &str = "hist";
const PROV: &str = "chat_prov";
const DB: &str = "stores/hist.db";
const MODEL: &str = "mock-scripted";
const DONE: &str = "\n{\"name\":\"done\",\"arguments\":{}}";

fn tok(p: &str) -> String {
    format!("{p}{}", fantastic_e2e::fixtures::token_hex(6))
}

/// The store's tables, as its `dump` gives them.
async fn tables(hk: &HostKernel) -> Result<Value> {
    let d = hk.send(STORE, json!({"type": "dump"})).await?;
    if !truthy(&d["tables"]) {
        return Err(format!("the store's dump was refused: {}", d.data).into());
    }
    Ok(d["tables"].clone())
}

fn owned_by(entry: &Value, aid: &str) -> bool {
    entry["owner"].as_str().is_some_and(|o| o.rsplit('|').next() == Some(aid))
}

/// The rows of one agent, oldest first.
fn rows_of(tables: &Value, aid: &str) -> Vec<Value> {
    let mut rows: Vec<Value> = tables["rows"].as_array().into_iter().flatten().filter(|x| owned_by(x, aid)).map(|x| x["row"].clone()).collect();
    rows.sort_by_key(|r| r["id"].as_i64().unwrap_or(0));
    rows
}

/// How many entries of any table but `rows` name the agent as their owner.
fn others_of(tables: &Value, aid: &str) -> usize {
    tables
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.as_str() != "rows")
        .map(|(_, t)| t.as_array().into_iter().flatten().filter(|x| owned_by(x, aid)).count())
        .sum()
}

fn same_rows(a: &[Value], b: &[Value]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
}

/// Whether the store's file or its WAL holds `text`.
fn on_disk(work: &Path, text: &str) -> bool {
    [DB.to_string(), format!("{DB}-wal")].iter().any(|f| {
        std::fs::read(work.join(f)).is_ok_and(|b| b.windows(text.len()).any(|w| w == text.as_bytes()))
    })
}

async fn chat(hk: &HostKernel, c: &mut Checks, id: &str) -> Result<()> {
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": id, "provider_id": PROV, "model": MODEL,
                       "context_window": 262144, "memory_store_id": STORE,
                       "can": {STORE: all(), PROV: provider()}}))
        .await?;
    c.need(rec["id"] == id, format!("create the chat {id} on the store: {}", short(&rec, 200)));
    Ok(())
}

async fn pass(hk: &HostKernel, m: &Mock, c: &mut Checks, id: &str, question: &str, answer: &str) -> Result<()> {
    m.reply(&[&format!("Noted {answer}.{DONE}")]);
    let out = hk.send(id, json!({"type": "send", "client_id": "cli", "text": format!("Remember {question}.")})).await?;
    c.need(!truthy(&out["error"]), format!("{id}: the send is accepted: {}", short(&out, 200)));
    c.need(idle(hk, &[id], Duration::from_secs(60)).await?, format!("{id}: the pass settles"));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::vllm(MODEL).await?;
    // a restarted agent first asks the model to rebuild its working context from the rows
    // it read back: answered here with a plain line, so it never takes a scripted pass answer
    m.set_responder(|req| {
        let lu = req["messages"].as_array().into_iter().flatten().rev().find(|x| x["role"] == "user")
            .map(|x| fantastic_e2e::kernel_fx::content_text(&x["content"])).unwrap_or_default();
        lu.contains("rebuilding your own working context").then(|| "The head is fine as it is.".to_string())
    });
    let work = oslayer::mkdtemp("e2e-delete-purges-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&mut hk, &spec, &m, &work, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &mut HostKernel, spec: &KernelSpec, m: &Mock, work: &Path, c: &mut Checks) -> Result<()> {
    let (q_gone, a_gone, q_stays, a_stays, q_new) = (tok("E348-gone-q-"), tok("E348-gone-a-"), tok("E348-stays-q-"), tok("E348-stays-a-"), tok("E348-new-q-"));

    // 1 · build: one store, one provider, two chats, one pass each
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "sqlite_store.tools", "id": STORE, "path": DB})).await?;
    c.need(rec["id"] == STORE && !truthy(&rec["error"]), format!("create the sqlite store from its record's path: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV, "endpoint": m.url(), "model": MODEL,
                       "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": STORE,
                       "can": {STORE: all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    chat(hk, c, GONE).await?;
    chat(hk, c, STAYS).await?;
    pass(hk, m, c, GONE, &q_gone, &a_gone).await?;
    pass(hk, m, c, STAYS, &q_stays, &a_stays).await?;
    let t = tables(hk).await?;
    let (gone_before, stays_before) = (rows_of(&t, GONE), rows_of(&t, STAYS));
    let text = Value::Array(gone_before.clone()).to_string();
    c.need(text.contains(&q_gone) && text.contains(&a_gone), format!("the store holds {GONE}'s question and answer: {} rows", gone_before.len()));
    let text = Value::Array(stays_before.clone()).to_string();
    c.need(text.contains(&q_stays) && text.contains(&a_stays), format!("the store holds {STAYS}'s question and answer: {} rows", stays_before.len()));

    // 2 · a plain delete: the purge is its own task, so the store is read until it landed
    let r = hk.send(&hk.root_id, json!({"type": "delete_agent", "id": GONE})).await?;
    c.need(r["deleted"] == true, format!("delete_agent {GONE}: {}", short(&r, 200)));
    let live: &HostKernel = hk;
    let purged = poll(Duration::from_secs(30), Duration::from_millis(100), || async {
        let t = tables(live).await?;
        Ok((rows_of(&t, GONE).is_empty() && others_of(&t, GONE) == 0).then_some(t))
    })
    .await?;
    c.need(purged.is_some(), format!("after the delete the store holds no row and no fold of {GONE}"));
    let t = tables(hk).await?;
    c.need(
        rows_of(&t, GONE).is_empty() && others_of(&t, GONE) == 0,
        format!("{GONE} after the delete: {} rows, {} other entries", rows_of(&t, GONE).len(), others_of(&t, GONE)),
    );
    c.need(same_rows(&rows_of(&t, STAYS), &stays_before), format!("{STAYS} keeps its rows: {} of {}", rows_of(&t, STAYS).len(), stays_before.len()));

    // 3 · stop: the file
    let old_pid = hk.pid();
    hk.close().await;
    c.need(old_pid.is_some_and(oslayer::reaped), format!("the first kernel process is gone: pid {old_pid:?}"));
    c.need(work.join(DB).is_file(), format!("the file is on disk: {DB}"));
    c.need(on_disk(work, &q_stays) && on_disk(work, &a_stays), format!("the file holds {STAYS}'s text"));
    c.need(!on_disk(work, &q_gone) && !on_disk(work, &a_gone), format!("neither the file nor its WAL holds {GONE}'s text"));

    // 4 · a new process on the same directory
    *hk = HostKernel::boot(spec, work).await?;
    let t = tables(hk).await?;
    c.need(
        rows_of(&t, GONE).is_empty() && others_of(&t, GONE) == 0,
        format!("{GONE} after the restart: {} rows, {} other entries", rows_of(&t, GONE).len(), others_of(&t, GONE)),
    );
    c.need(same_rows(&rows_of(&t, STAYS), &stays_before), format!("{STAYS} has the same rows after the restart: {} of {}", rows_of(&t, STAYS).len(), stays_before.len()));

    // 5 · a chat made again on the deleted id starts empty
    chat(hk, c, GONE).await?;
    let t = tables(hk).await?;
    c.need(rows_of(&t, GONE).is_empty(), format!("the chat made again on the id has no rows: {}", rows_of(&t, GONE).len()));
    let seen = m.pass_count();
    m.reply(&[&format!("Noted.{DONE}")]);
    let out = hk.send(GONE, json!({"type": "send", "client_id": "cli", "text": format!("Remember {q_new}.")})).await?;
    c.need(!truthy(&out["error"]), format!("the new chat's send is accepted: {}", short(&out, 200)));
    c.need(idle(hk, &[GONE], Duration::from_secs(60)).await?, "the new chat's pass settles");
    let passes: Vec<_> = m.passes().into_iter().skip(seen).collect();
    c.need(!passes.is_empty(), "the new chat's message reached the model");
    let sent: String = passes.iter().map(|p| p.body_or_empty().to_string()).collect();
    c.need(sent.contains(&q_new), "the request carries the new message");
    c.need(!sent.contains(&q_gone) && !sent.contains(&a_gone), "the request carries nothing of the deleted conversation");
    let t = tables(hk).await?;
    let text = Value::Array(rows_of(&t, GONE)).to_string();
    c.need(text.contains(&q_new) && !text.contains(&q_gone), format!("the new chat's rows are its own: {} rows", rows_of(&t, GONE).len()));
    Ok(())
}
