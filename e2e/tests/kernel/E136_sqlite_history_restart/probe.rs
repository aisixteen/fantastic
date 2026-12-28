//! kernel/sqlite_history_restart — an agent's history survives a kernel restart. NO MODEL.
//!
//! Why whole product: a second kernel process booted on the same directory must read the sqlite file the first one wrote, with the model reached over a real socket; a restart across OS processes is not reachable from a crate unit.
//!
//! A local OpenAI-compatible server plays the model; the agent is the kernel's own
//! `ai_chat` agent over a `vllm_backend` provider on the PACKAGED rust host, every call
//! from the test through `web_rest`. The agent's `memory_store_id` is a `sqlite_store`
//! agent `hist` whose file is its record's `path` (`stores/hist.db`).
//!
//! SCRIPT:
//!   1. pass one: the test sends the agent a message carrying a unique token; the model
//!      answers with another token and `done`. The store `dump` is read: the agent's rows
//!      are recorded with their ids.
//!   2. the kernel process is STOPPED and a NEW one is booted on the SAME directory
//!      (the tree and the file are all that is shared). Nothing is dumped or injected.
//!   3. pass two: a second message, a second scripted answer. (The restarted agent first
//!      asks the model to rebuild its working context from the rows it read back; the
//!      probe answers that request apart, so it takes no scripted answer.)
//!
//! Checks: the first pass left user and assistant rows under `<guid>|bot`; after the
//! restart the store holds EXACTLY those rows (ids and content); the second request to
//! the model carries the first token; the new rows have ids above the old maximum;
//! `stores/hist.db` is a file and the store's `reflect` says `durable` with the path.
//! The provider's `usage` (#1321): the requests and tokens counted before the stop are the
//! totals the new process shows, with nothing yet under `usage_since_boot`; pass two adds
//! to both.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::idle;
use fantastic_e2e::lines::{all};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "sqlite_history_restart", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "bot";
const STORE: &str = "hist";
const PROV: &str = "bot_prov";
const DB: &str = "stores/hist.db";
const MODEL: &str = "mock-scripted";
const DONE: &str = "\n{\"name\":\"done\",\"arguments\":{}}";

fn tok(p: &str) -> String {
    format!("{p}{}", fantastic_e2e::fixtures::token_hex(4))
}

/// The agent's rows in the store, as the store's `dump` holds them.
async fn agent_rows(hk: &HostKernel) -> Result<Vec<Value>> {
    let d = hk.send(STORE, json!({"type": "dump"})).await?;
    let suffix = format!("|{AI}");
    Ok(d["tables"]["rows"].as_array().into_iter().flatten()
        .filter(|r| r["owner"].as_str().unwrap_or("").ends_with(&suffix)).map(|r| r["row"].clone()).collect())
}

async fn owners(hk: &HostKernel) -> Result<Vec<String>> {
    let d = hk.send(STORE, json!({"type": "dump"})).await?;
    let mut o: Vec<String> = d["tables"]["rows"].as_array().into_iter().flatten().map(|r| r["owner"].to_string().trim_matches('"').to_string()).collect();
    o.sort();
    o.dedup();
    Ok(o)
}

/// The provider's counts from its `usage` reply: requests, input and output tokens.
fn counts(u: &Value) -> [i64; 3] {
    ["requests", "input_tokens", "output_tokens"].map(|k| u[k].as_i64().unwrap_or(-1))
}

fn ids(rows: &[Value]) -> Vec<i64> {
    let mut v: Vec<i64> = rows.iter().filter_map(|r| r["id"].as_i64()).collect();
    v.sort_unstable();
    v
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
    let work = oslayer::mkdtemp("e2e-sqlite-history-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&mut hk, &spec, &m, &work, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &mut HostKernel, spec: &fantastic_e2e::host::KernelSpec, m: &Mock, work: &std::path::Path, c: &mut Checks) -> Result<()> {
    let (q1, a1, q2, a2) = (tok("E136-q-"), tok("E136-a-"), tok("E136-q-"), tok("E136-a-"));
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "sqlite_store.tools", "id": STORE, "path": DB})).await?;
    c.need(rec["id"] == STORE && !truthy(&rec["error"]), format!("create the sqlite store from its record's path: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV, "endpoint": m.url(), "model": MODEL,
                       "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict", "memory_store_id": STORE,
                       "can": {STORE: all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI, "provider_id": PROV, "model": MODEL,
                       "context_window": 262144, "memory_store_id": STORE,
                       "can": {STORE: all(), PROV: provider()}}))
        .await?;
    c.need(rec["id"] == AI, format!("create the agent on that store: {}", short(&rec, 200)));

    // ── pass one
    m.reply(&[&format!("Noted {a1}.{DONE}")]);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": format!("Remember {q1}.")})).await?;
    c.need(!truthy(&out["error"]), format!("the first send is accepted: {}", short(&out, 200)));
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "pass one settles");
    let before = agent_rows(hk).await?;
    let text = Value::Array(before.clone()).to_string();
    c.need(text.contains(&q1) && text.contains(&a1), format!("the store holds the agent's question and answer: {} rows", before.len()));
    let old_ids = ids(&before);
    let old_max = old_ids.last().copied().unwrap_or(0);
    let mut dedup = old_ids.clone();
    dedup.dedup();
    c.need(before.len() >= 2 && dedup.len() == old_ids.len(), format!("user, assistant (and call) rows with distinct ids: {old_ids:?}"));
    let old_owners = owners(hk).await?;
    c.need(old_owners.iter().any(|o| o.ends_with(&format!("|{AI}"))), format!("rows are keyed by the agent: {old_owners:?}"));

    let used = hk.send(PROV, json!({"type": "usage"})).await?.data;
    let old_counts = counts(&used);
    c.need(old_counts[0] >= 1 && old_counts[1] > 0 && old_counts[2] > 0, format!("the provider counted pass one (requests, input, output): {old_counts:?}"));

    // ── stop the process, boot a NEW one on the same dir; nothing is injected
    let old_pid = hk.pid();
    hk.close().await;
    c.need(old_pid.is_some_and(oslayer::reaped), format!("the first kernel process is gone: pid {old_pid:?}"));
    *hk = HostKernel::boot(spec, work).await?;
    c.need(work.join(DB).is_file(), format!("the file is on disk: {DB}"));
    let after = agent_rows(hk).await?;
    c.need(ids(&after) == old_ids, format!("the same row ids after the restart: {:?} vs {old_ids:?}", ids(&after)));
    c.need(
        before.iter().all(|r| after.iter().find(|x| x["id"] == r["id"]).is_some_and(|x| fantastic_e2e::value::same(x, r))),
        "every old row is back with the same content",
    );
    let now_owners = owners(hk).await?;
    c.need(now_owners == old_owners, format!("the same owners (same guid): {now_owners:?} vs {old_owners:?}"));

    let used = hk.send(PROV, json!({"type": "usage"})).await?.data;
    c.need(counts(&used) == old_counts, format!("the provider's usage totals are the ones before the restart: {:?} vs {old_counts:?}", counts(&used)));
    c.need(counts(&used["usage_since_boot"]) == [0, 0, 0], format!("…and the new process has counted nothing of its own yet: {}", short(&used["usage_since_boot"], 200)));

    // ── pass two: the agent hydrated its history
    let seen = m.pass_count();
    m.reply(&[&format!("Also noted {a2}.{DONE}")]);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": format!("And now {q2}.")})).await?;
    c.need(!truthy(&out["error"]), format!("the second send is accepted: {}", short(&out, 200)));
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "pass two settles");
    let passes: Vec<_> = m.passes().into_iter().skip(seen).collect();
    c.need(!passes.is_empty(), "the second message reached the model");
    let req = passes.last().map(|t| json!(t.body_or_empty()["messages"]).to_string()).unwrap_or_else(|| "[]".into());
    c.need(req.contains(&q1) && req.contains(&a1), "the second request carries the first pass: the agent read its history from the file");
    c.need(req.contains(&q2), "…and the new message");
    for (i, t) in passes.iter().enumerate() {
        let ms = t.body_or_empty()["messages"].as_array().cloned().unwrap_or_default();
        let last: String = json!(ms.last()).to_string().chars().take(200).collect();
        println!("  ── request {} of pass two: {} messages, last: {last}", i + 1, ms.len());
    }
    let fin = agent_rows(hk).await?;
    let new: Vec<Value> = fin.into_iter().filter(|r| r["id"].as_i64().is_some_and(|i| !old_ids.contains(&i))).collect();
    let nt = Value::Array(new.clone()).to_string();
    c.need(nt.contains(&q2) && nt.contains(&a2), format!("the second pass's rows were appended: {} new rows", new.len()));
    c.need(ids(&new).first().is_some_and(|i| *i > old_max), format!("new ids are above the old maximum {old_max}: {:?}", ids(&new)));

    let used = hk.send(PROV, json!({"type": "usage"})).await?.data;
    let (total, boot) = (counts(&used), counts(&used["usage_since_boot"]));
    c.need(boot[0] >= 1 && (0..3).all(|i| total[i] == old_counts[i] + boot[i]),
           format!("pass two adds to the total and to the new process's own counts: total {total:?} = before {old_counts:?} + since boot {boot:?}"));

    // ── the store says what it is
    let refl = hk.send(STORE, json!({"type": "reflect"})).await?;
    c.need(refl["durable"] == true && refl["path"] == DB, format!("reflect says durable and names the record's path: {}", short(&refl, 200)));
    Ok(())
}
