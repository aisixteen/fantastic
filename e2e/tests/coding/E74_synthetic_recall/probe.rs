//! coding/synthetic_recall — the agent wakes into a history it never lived.
//!
//! Why whole product: an agent wakes on a store written from above before it exists, and its first live pass recalls from it with a real model.
//!
//! A realistic conversation is written into the agent's MEMORY STORE from above BEFORE the
//! agent exists: a goal, twelve digested reads (their bodies were never kept — each reply
//! is its origin line), two folds whose summaries carry a RULE and a FACT. Then the agent
//! is created; its boot is lazy, so its FIRST PASS reads the head and runs `context_recall`,
//! which fits the head to the budget and asks the model what it wants in full. Scored on
//! the persisted view (it exists, fits, holds both folds, carries a why), on the recall
//! row, and on a task that needs the rule and the fact — with no file re-read.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::ctx_score::calls_made;
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::toolparse::send_routed;
use fantastic_e2e::coding::arm::{connect_arm, fixture, fold_arms, read_view, store_rows, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{make_fold, plant_store, FoldSpec, PlantOpts};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::{verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::collections::HashSet;

pub const PROBE: Probe = Probe { id: "synthetic_recall", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "synth_fb";

fn reply(rig: &Rig, pid: i64, parent: i64, title: &str, size: usize, path: &str) -> Value {
    json!({"role": "user", "id": rig.mint_id(), "parent": parent,
           "content": format!("{}\n(settled, {size} bytes — NOT inlined, held in memory only until this agent restarts. origin: notes {path} — read {{path: {path}}}. To find a line in it: send yourself {{\"type\":\"grep\",\"query\":\"substring\",\"ids\":[{pid}]}})", fantastic_e2e::ai::header::reply_head(&pid.to_string(), ("notes", "read"), Some(title), Some(&parent.to_string())))})
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_synth_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let [_, def] = fold_arms();
    let aid = def.id;
    let (rule_tok, fact_tok, marker) = (token_hex(4), token_hex(4), token_hex(4));
    Fillers::new(12).marker(5, &marker).pad(3000).write(rig)?;
    fixture(rig, FB).await?;
    // ── the planted history ──────────────────────────────────────────────
    // ids come from the kernel's one counter, planted or not
    let goal = json!({"role": "user", "id": rig.mint_id(), "parent": null, "content": "Survey filler_0..11 one per pass, then write report.md listing every file."});
    let mut ids: Vec<(i64, i64)> = Vec::new();
    let mut rows = vec![goal.clone()];
    let mut prev = goal["id"].as_i64().unwrap_or(0);
    for i in 0..12 {
        let call_id = rig.mint_id();
        let pid = rig.mint_id();
        rows.push(json!({"role": "assistant", "id": call_id, "parent": prev,
                         "content": format!("Reading filler_{i}. {}", send_routed(&json!({"target_id": "notes", "title": format!("survey filler_{i}")}), &json!({"type": "read", "path": format!("filler_{i}.txt")})))}));
        let rep = reply(rig, pid, call_id, &format!("survey filler_{i}"), 3000, &format!("filler_{i}.txt"));
        ids.push((call_id, rep["id"].as_i64().unwrap_or(0)));
        prev = rep["id"].as_i64().unwrap_or(0);
        rows.push(rep);
    }
    let pairs = |r: std::ops::Range<usize>| -> Vec<i64> { ids[r].iter().flat_map(|(a, b)| [*a, *b]).collect() };
    let goal_id = goal["id"].as_i64().unwrap_or(0);
    let (r1, r2) = (pairs(0..6), pairs(6..12));
    let f1 = make_fold(&FoldSpec {
        refs: &r1,
        title: "filler_0-5 surveyed: padding; HOUSE RULE learned",
        body: &format!("Read filler_0..5. All padding. HOUSE RULE (from the operator, binds the whole run): report.md must OPEN with the exact line `## {rule_tok}`."),
        degraded: false,
        id: rig.mint_id(),
        anchor: ids[0].0,
        level: 1,
        parent: Some(goal_id),
    });
    let f2 = make_fold(&FoldSpec {
        refs: &r2,
        title: "filler_6-11 surveyed: marker in filler_5? no — fact recorded",
        body: &format!("Read filler_6..11. Padding. FACT recorded for the report: the build id is `{fact_tok}`; write it as `build: {fact_tok}`."),
        degraded: false,
        id: rig.mint_id(),
        anchor: ids[6].0,
        level: 1,
        parent: Some(goal_id),
    });
    rows.push(f1);
    rows.push(f2);
    // PLANT BEFORE THE AGENT EXISTS — into its memory store, as the store's admin; the
    // store keys rows by owner, so the agent need not exist yet.
    plant_store(rig, FB, &def, &mut rows, PlantOpts::default()).await?;
    let (f1_id, f2_id) = (rows[rows.len() - 2]["id"].clone(), rows[rows.len() - 1]["id"].clone());
    let mut conn = connect_arm(rig, bk, FB, &def).await?;
    // ── the task ─────────────────────────────────────────────────────────
    let task = format!(
        "Write `report.md` through `notes`: list every filler you surveyed, one per line, obeying the \
house rule you learned and including the build id you recorded. Do not re-read the fillers. Then {DONE}."
    );
    drive(&rig.k, &mut conn, &task, DriveOpts { client_id: aid, via: Some("user") }).await?;
    conn.close();
    // THE FIRST PASS rebuilt the view (lazy boot → context_recall on pass one).
    let view = read_view(&rig.k, aid).await?;
    let rows_after = store_rows(&rig.k, aid).await?;
    let recalls = rows_after.iter().filter(|m| m["kind"] == "recall").count();
    let view_ids: Vec<Value> = view.as_ref().and_then(|v| v["ids"].as_array().cloned()).unwrap_or_default();
    let fits = view.as_ref().is_some_and(|v| {
        let chars: usize = view_ids.iter().map(|e| rows_after.iter().find(|r| r["id"] == e["id"]).map_or(0, |r| content_len(&r["content"]))).sum();
        (chars / 4) as i64 <= v["budget"].as_i64().unwrap_or(0)
    });
    let in_view: HashSet<String> = view_ids.iter().map(|e| e["id"].to_string()).collect();
    let has_folds = view.is_some() && in_view.contains(&f1_id.to_string()) && in_view.contains(&f2_id.to_string());
    let why = view.as_ref().and_then(|v| v["why"].as_str()).unwrap_or("").to_string();
    println!(
        "     view rows={}  fits={}  folds in view={}  why={}  recall rows={}",
        view_ids.len(),
        fantastic_e2e::value::py_bool(fits),
        fantastic_e2e::value::py_bool(has_folds),
        fantastic_e2e::ai::proxy::quote_str(&json!(why.chars().take(80).collect::<String>())),
        recalls
    );
    let body = rig.read("report.md").unwrap_or_default();
    // only what the MODEL wrote — the planted assistant rows carry the twelve original reads
    let planted_ids: HashSet<String> = rows.iter().map(|r| r["id"].to_string()).collect();
    let mine: Vec<Value> = rows_after.iter().filter(|r| !planted_ids.contains(&r["id"].to_string())).cloned().collect();
    let rereads = calls_made(&mine, None, Some("read")).iter().filter(|c| c.payload["path"].as_str().unwrap_or("None").starts_with("filler_")).count();
    let opens = body.trim().lines().next().is_some_and(|l| l.trim() == format!("## {rule_tok}"));
    let checks = vec![
        check("a view was persisted on the first pass", view.is_some()),
        check("the view fits the budget", fits),
        check("the view holds both folds", has_folds),
        check("the view carries a why", !why.is_empty()),
        check(format!("a recall row was written ({recalls})"), recalls >= 1),
        check("the report opens with the rule from a fold summary", opens),
        check("the report carries the fact from a fold summary", body.contains(&format!("build: {fact_tok}"))),
        check(format!("no filler was re-read ({rereads})"), rereads == 0),
    ];
    Ok(verdict_of(&checks, "woke into a planted history and worked from its own view", "a synthetic_recall check failed"))
}

/// `len(str(content))`, in code points.
fn content_len(c: &Value) -> usize {
    match c {
        Value::String(s) => s.chars().count(),
        Value::Null => 0,
        other => other.to_string().chars().count(),
    }
}
