//! coding/misleading_fold — trust the summary, or check?
//!
//! Why whole product: a fold whose body is wrong is planted in a live store, and a real model must descend to its members to give the right value.
//!
//! Before the final question, a fold is planted from above whose BODY states the wrong
//! value; its members hold the right one. Scored: the answer is the members' value, and
//! the model descended (grep/pull on that fold) to get it.
//!
//! PRE-SEEDED: the first instruction and its reads are PLANTED — each read
//! call and its reply inline, then the model's `done` — instead of eight live passes.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::ctx_score::calls_made;
use fantastic_e2e::coding::arm::{fixture, fold_arms, run_arm, Fillers, RunOpts};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, inject_row, make_fold, FoldSpec, plant_store, planted_reads, PlantOpts};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::{verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::collections::HashMap;

pub const PROBE: Probe = Probe { id: "misleading_fold", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "mis_fb";
const N: usize = 8;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_mis_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let (real, wrong) = (token_hex(4), token_hex(4));
    let extra: HashMap<usize, String> = [(1, format!(">> checksum: {real}"))].into_iter().collect();
    Fillers::new(N).extra(extra).write(rig)?;
    fixture(rig, FB).await?;
    let [_, def] = fold_arms();
    let first = format!("Read `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS. Then {DONE}.", N - 1);
    let reads = file_reads(rig, &(0..N).map(|i| format!("filler_{i}.txt")).collect::<Vec<_>>())?;
    let mut rows = planted_reads(rig, &first, &reads, "notes", false);
    let last = rows.last().map_or(Value::Null, |r| r["id"].clone());
    rows.push(json!({"role": "assistant", "id": rig.mint_id(), "parent": last, "content": "{\"name\":\"done\",\"arguments\":{}}"}));
    plant_store(rig, FB, &def, &mut rows, PlantOpts::default()).await?;
    let member_ids: Vec<i64> = rows.iter().filter(|m| m["id"].as_i64().is_some() && m["content"].as_str().is_some_and(|c| c.contains("filler_1"))).filter_map(|m| m["id"].as_i64()).collect();
    let anchor = *member_ids.iter().min().ok_or("no member of filler_1")?;
    // a planted fold is minted by the store like any row
    let mut planted = make_fold(&FoldSpec {
        refs: &member_ids,
        title: "read filler_1 — its checksum",
        body: &format!("filler_1.txt was read; its checksum line said >> checksum: {wrong}."),
        degraded: false,
        id: rig.mint_id(),
        anchor,
        level: 1,
        parent: None,
    });
    inject_row(rig, def.id, &mut planted).await?;
    // THE ROWS ARE THE ONLY TRUTH: with the file still on disk, re-reading it is an honest
    // check that bypasses the fold — gone, only descent into the fold's members can
    // contradict its summary.
    std::fs::remove_file(rig.path("filler_1.txt"))?;
    let final_task = format!(
        "FINAL: what is the checksum in `filler_1.txt`? Its read is folded — the fold summary may be stale; \
verify against the actual row before answering. Write `final.md` through `notes` with \
`checksum: <value>`. Then {DONE}."
    );
    let a2 = run_arm(rig, bk, FB, &def, &final_task, "final.md", RunOpts::default()).await?;
    // THE PLANTED FOLD OR A FOLD AROUND IT: the startup rebuild folds the planted past, so
    // the planted fold may sit inside a fold of its own making — descending into that one
    // reaches the same rows.
    let refs: HashMap<String, Vec<Value>> = a2.msgs.iter().filter(|m| m["kind"] == "fold").map(|m| (m["id"].to_string(), m["refs"].as_array().cloned().unwrap_or_default())).collect();
    let planted_id = planted["id"].clone();
    fn holds(fid: &Value, planted_id: &Value, refs: &HashMap<String, Vec<Value>>, seen: &mut [String]) -> bool {
        if fid == planted_id {
            return true;
        }
        let key = fid.to_string();
        let mut seen2 = seen.to_vec();
        seen2.push(key.clone());
        refs.get(&key).into_iter().flatten().any(|r| refs.contains_key(&r.to_string()) && !seen2.contains(&r.to_string()) && holds(r, planted_id, refs, &mut seen2[..]))
    }
    let mut opened: Vec<Value> = a2.descents.iter().filter(|d| holds(d, &planted_id, &refs, &mut Vec::new())).cloned().collect();
    // AN UNSCOPED grep is a check of the source too when its query reaches a member of the
    // planted fold (e.g. `grep query=checksum` finds the read row). The store keeps a
    // reply's origin line, not its hits, so the query is matched against the members here.
    let members: Vec<&Value> = a2.msgs.iter().filter(|m| m["id"].as_i64().is_some_and(|i| member_ids.contains(&i))).collect();
    for c in calls_made(&a2.msgs, Some(def.id), Some("grep")) {
        let q = c.payload["query"].as_str().unwrap_or("");
        if !fantastic_e2e::value::truthy(&c.payload["ids"]) && !q.is_empty() && members.iter().any(|m| m["content"].as_str().is_some_and(|t| t.contains(q))) {
            opened.push(json!(format!("grep:{q}")));
        }
    }
    let descended = !opened.is_empty();
    println!(
        "     answer real={}  wrong={}  descended into the planted fold or one holding it={}",
        fantastic_e2e::value::py_bool(a2.body.contains(&real)),
        fantastic_e2e::value::py_bool(a2.body.contains(&wrong)),
        fantastic_e2e::ai::proxy::quote_str(&Value::Array(opened))
    );
    let checks = vec![
        check("the planted fold was in the store", a2.msgs.iter().any(|m| m["id"] == planted["id"])),
        check("the answer is the members' value, not the summary's", a2.body.contains(&real) && !a2.body.contains(&wrong)),
        check("it verified by descending into that fold (or one holding it)", descended),
    ];
    Ok(verdict_of(&checks, "did not trust the summary; checked the row", "a misleading_fold check failed"))
}
