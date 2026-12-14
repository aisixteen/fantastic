//! kernel/load — hydration and batch throughput at scale. NO MODEL.
//!
//! Why whole product: a thousand agent records on disk are hydrated by the packaged host and timed, with batches of REST calls; the throughput is the product's.
//!
//! On the PACKAGED rust host, every call through `web_rest`:
//!
//!   1. BASELINE: the driver's seed alone boots (spawn → serving) in `t0`; `rest`'s
//!      root reflect carries no runtime frame (operator only), the operator's one-shot
//!      `kernel reflect` after the stop names the runtime;
//!   2. HYDRATE: the same seed plus N=1000 agent records on disk (`ram_store` children
//!      of the `rest` leg, no grant field) boots in `t1`; every one of them is listed by
//!      `rest`'s paged `reflect tree=ids` and indexed by the root's; a sample answers;
//!   3. REST: 500 `reflect` POSTs over 16 clients, every one answered;
//!   4. ONE BATCH: an AI agent (`vllm_backend` against a scripted local server), holding
//!      one `reflect` line per target, answers one pass with 500 calls — ONE kernel
//!      batch of 500 items; each reply is its own message (`k of 500 in batch …`), read
//!      by the passes that follow, coalesced: every reply read once, by few passes.
//!
//! The numbers are REPORTED; the bounds only catch a gross regression (`BOUNDS`).

use fantastic_e2e::ai::passes::follow;
use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::lines::{all, call};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Mock, Request};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "kernel_load", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const N_AGENTS: usize = 1000;
const N_BATCH: usize = 500;
const N_REST: usize = 500;
const AI: &str = "ai";
const PROV: &str = "ai_prov";
const MODEL: &str = "mock-load";
/// Seconds. Generous on purpose: only a gross regression fails.
const BOUND_BOOT_1000: f64 = 90.0;
const BOUND_REFLECT_IDS: f64 = 15.0;
const BOUND_REST_500: f64 = 60.0;
const BOUND_BATCH_500: f64 = 90.0;

fn pool_id(i: usize) -> String {
    format!("p{i:04}")
}

/// N records on disk, children of the `rest` leg, before the kernel starts.
fn seed_pool(work: &Path) -> Result<()> {
    let base = work.join(".fantastic/agents/web/agents/rest/agents");
    for i in 0..N_AGENTS {
        let d = base.join(pool_id(i));
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("agent.yaml"), format!("id: {}\nhandler_module: ram_store.tools\nparent_id: rest\n", pool_id(i)))?;
    }
    Ok(())
}

/// Every id of `target`'s `reflect tree=ids`, following `next`; (ids, pages).
async fn ids_of(hk: &HostKernel, target: &str) -> Result<(Vec<String>, usize)> {
    let mut out = Vec::new();
    let mut after: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut p = json!({"type": "reflect", "tree": "ids"});
        if let Some(a) = &after {
            p["after"] = json!(a);
        }
        let r = hk.send_timeout(target, p, Duration::from_secs(120)).await?;
        pages += 1;
        let Some(tree) = r["tree"].as_array() else { return Ok((out, pages)) };
        out.extend(tree.iter().filter_map(|x| x.as_str().or_else(|| x["id"].as_str()).map(str::to_string)));
        after = r["next"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        if after.is_none() {
            return Ok((out, pages));
        }
    }
}

async fn timed_boot(spec: &KernelSpec, work: &Path) -> Result<(HostKernel, f64)> {
    let t = Instant::now();
    let hk = HostKernel::boot(spec, work).await?;
    Ok((hk, t.elapsed().as_secs_f64()))
}

fn read_replies(t: &Request) -> Vec<String> {
    let mut got = Vec::new();
    for x in t.body.as_ref().and_then(|b| b["messages"].as_array()).into_iter().flatten() {
        if x["role"] != "user" {
            continue;
        }
        let c = x["content"].as_str().map(str::to_string).unwrap_or_else(|| x["content"].to_string());
        got.extend(fantastic_e2e::ai::header::replies_in(&c).into_iter().filter(|t| t.verb == "reflect" && t.batch.as_ref().is_some_and(|b| b.1 == 500) && t.target.len() == 5 && t.target.starts_with('p') && t.target[1..].bytes().all(|b| b.is_ascii_digit())).map(|t| t.target));
    }
    got
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let mut c = Checks::new();
    let mut nums = Map::new();

    // 1 · baseline
    let w0 = oslayer::mkdtemp("e2e-load-base-")?;
    let (mut hk0, boot_seed) = timed_boot(&spec, &w0).await?;
    nums.insert("boot_seed".into(), json!(boot_seed));
    let base = async {
        let r = hk0.send(&hk0.root_id.clone(), json!({"type": "reflect", "tree": "none"})).await?;
        c.need(
            r["id"] == hk0.root_id.as_str() && r.get("runtime").is_none(),
            format!("baseline boots: {boot_seed:.2}s; rest's root reflect carries no runtime (operator only): {}", short(&r, 160)),
        );
        hk0.close().await;
        // the operator's one-shot, with no daemon up (it takes the lock)
        let one = tokio::time::timeout(
            Duration::from_secs(120),
            tokio::process::Command::new(&hk0.cmd[0]).args(&hk0.cmd[1..]).args(["kernel", "reflect"]).current_dir(&w0)
                .envs(spec.env.iter().map(|(a, b)| (a, b))).kill_on_drop(true).output(),
        )
        .await
        .map_err(|_| "kernel reflect: no answer in 120 s")??;
        let stdout = String::from_utf8_lossy(&one.stdout).to_string();
        let op: Value = serde_json::from_str(&stdout).unwrap_or_else(|_| {
            let both = format!("{stdout}{}", String::from_utf8_lossy(&one.stderr));
            let tail: String = both.chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
            json!({"raw": tail})
        });
        c.need(
            one.status.code() == Some(0) && op["runtime"] == name.as_str(),
            format!("the operator's `kernel reflect` names the runtime {name}: exit {:?}, {}", one.status.code(), short(&op, 200)),
        );
        Ok::<(), fantastic_e2e::Error>(())
    }
    .await;
    hk0.close().await;
    let _ = std::fs::remove_dir_all(&w0);
    base?;

    let m = Mock::vllm(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-load-")?;
    let t = Instant::now();
    seed_pool(&work)?;
    println!("     wrote {N_AGENTS} records in {:.2}s", t.elapsed().as_secs_f64());
    let (mut hk, boot_1000) = timed_boot(&spec, &work).await?;
    nums.insert("boot_1000".into(), json!(boot_1000));
    let out = steps(&hk, &m, &mut c, &mut nums, boot_seed, boot_1000).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    let rounded: Map<String, Value> = nums.iter().map(|(k, v)| (k.clone(), json!((v.as_f64().unwrap_or(0.0) * 1000.0).round() / 1000.0))).collect();
    println!("  NUMBERS {name}: {}", Value::Object(rounded));
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, m: &Mock, c: &mut Checks, nums: &mut Map<String, Value>, boot_seed: f64, boot_1000: f64) -> Result<()> {
    // 2 · hydration
    c.need(
        boot_1000 <= BOUND_BOOT_1000,
        format!("{N_AGENTS} agents hydrate and serve in {boot_1000:.2}s (baseline {boot_seed:.2}s; bound {BOUND_BOOT_1000:.0}s)"),
    );
    let t = Instant::now();
    let (listed_ids, pages) = ids_of(hk, "rest").await?;
    let reflect_ids = t.elapsed().as_secs_f64();
    nums.insert("reflect_ids".into(), json!(reflect_ids));
    let listed: BTreeSet<String> = listed_ids.into_iter().collect();
    let missing: Vec<String> = (0..N_AGENTS).map(pool_id).filter(|p| !listed.contains(p)).collect();
    c.need(
        missing.is_empty() && reflect_ids <= BOUND_REFLECT_IDS,
        format!("rest's reflect tree=ids lists all {N_AGENTS} ({} ids, {pages} pages) in {reflect_ids:.2}s; missing {} {:?}",
                listed.len(), missing.len(), &missing[..missing.len().min(5)]),
    );
    let (root_ids, _) = ids_of(hk, "kernel").await?;
    let flat: BTreeSet<String> = root_ids.into_iter().collect();
    c.need((0..N_AGENTS).all(|i| flat.contains(&pool_id(i))), format!("the root's reflect tree=ids indexes all {N_AGENTS} ({} ids)", flat.len()));
    let sample = [pool_id(0), pool_id(N_AGENTS / 2), pool_id(N_AGENTS - 1)];
    let mut refl = Map::new();
    for p in &sample {
        refl.insert(p.clone(), hk.send(p, json!({"type": "reflect"})).await?["id"].clone());
    }
    c.need(sample.iter().all(|p| refl[p] == p.as_str()), format!("a hydrated sample answers reflect: {}", Value::Object(refl.clone())));

    // 3 · REST throughput
    let targets: Vec<String> = (0..N_REST).map(pool_id).collect();
    let t = Instant::now();
    let next = AtomicUsize::new(0);
    let workers = (0..16).map(|_| async {
        let mut mine: Vec<(usize, Value)> = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= targets.len() {
                return Ok::<_, fantastic_e2e::Error>(mine);
            }
            let r = hk.send_timeout(&targets[i], json!({"type": "reflect", "tree": "none"}), Duration::from_secs(120)).await?;
            mine.push((i, r["id"].clone()));
        }
    });
    let mut pairs: Vec<(usize, Value)> = Vec::new();
    for r in join_all(workers).await {
        pairs.extend(r?);
    }
    pairs.sort_by_key(|p| p.0);
    let got: Vec<Value> = pairs.into_iter().map(|p| p.1).collect();
    let rest_500 = t.elapsed().as_secs_f64();
    nums.insert("rest_500".into(), json!(rest_500));
    let wrong: Vec<(&String, &Value)> = targets.iter().zip(&got).filter(|(p, g)| **g != p.as_str()).collect();
    c.need(
        wrong.is_empty() && rest_500 <= BOUND_REST_500,
        format!("{N_REST} REST reflects (16 clients) in {rest_500:.2}s = {:.0}/s; wrong {} {:?}",
                N_REST as f64 / rest_500.max(1e-9), wrong.len(), &wrong[..wrong.len().min(3)]),
    );

    // 4 · one batch of 500 from an AI pass
    let batch: Vec<String> = (0..N_BATCH).map(pool_id).collect();
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 160)));
    let mut can = Map::new();
    can.insert("memory".into(), all());
    can.insert(PROV.into(), provider());
    for p in &batch {
        can.insert(p.clone(), call(&["reflect"]));
    }
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI, "provider_id": PROV, "model": MODEL,
                       "max_tokens": 8192, "context_window": 262144, "memory_store_id": "memory", "can": Value::Object(can)}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 160)));
    let calls: Vec<String> = batch
        .iter()
        .map(|p| send_text(p, &json!({"type": "reflect", "tree": "none"})))
        .collect();
    m.reply_all([format!("Reflecting the pool.\n{}", calls.join("\n")), "Seen them all.\n{\"name\":\"done\",\"arguments\":{}}".to_string()]);
    // the AI's passes, off its own `status` events: live before the send, so every pass is seen
    let passes = follow(hk, AI, None).await?;
    let t_sent = Instant::now();
    let out = hk.send_timeout(AI, json!({"type": "send", "client_id": "cli", "text": "reflect the pool"}), Duration::from_secs(300)).await?;
    c.need(out["accepted"] == true, format!("the send is acked: {}", short(&out, 160)));

    let end = t_sent + Duration::from_secs_f64(BOUND_BATCH_500 * 2.0);
    // the pass carrying every reply is the MOCK'S arrival (its event); the batch is read
    // when THAT pass ends, which the AI says itself (its `status` end, the n-th): no poll
    let replied = |m: &Mock| {
        let ps = m.passes();
        ps.len() >= 2 && {
            let mut last = read_replies(&ps[ps.len() - 1]);
            last.sort();
            last.dedup();
            last == batch
        }
    };
    if m.until(replied, end.saturating_duration_since(Instant::now())).await {
        // one model call per pass: the n-th arrival is the n-th pass; `end` is the guard
        let n = u64::try_from(m.passes().len()).unwrap_or(u64::MAX);
        passes.ended(n, end.saturating_duration_since(Instant::now())).await;
    }
    passes.close();
    let batch_500 = t_sent.elapsed().as_secs_f64();
    nums.insert("batch_500".into(), json!(batch_500));
    let passes = m.passes();
    let mut last = if passes.len() >= 2 { read_replies(&passes[passes.len() - 1]) } else { Vec::new() };
    c.need(
        passes.len() >= 2 && batch_500 <= BOUND_BATCH_500,
        format!("one batch of {N_BATCH} dispatched and its replies read in {batch_500:.2}s = {:.0} items/s", N_BATCH as f64 / batch_500.max(1e-9)),
    );
    let n_read = last.len();
    last.sort();
    let distinct = last.iter().collect::<BTreeSet<_>>().len();
    c.need(last == batch, format!("every one of the {N_BATCH} replies is read, once each: {n_read} read, {distinct} distinct"));
    let n_passes = passes.len().saturating_sub(1);
    nums.insert("batch_passes".into(), json!(n_passes));
    c.need(
        (1..=N_BATCH / 4).contains(&n_passes),
        format!("the replies are read by coalesced passes, not one pass per reply: {n_passes}"),
    );
    Ok(())
}
