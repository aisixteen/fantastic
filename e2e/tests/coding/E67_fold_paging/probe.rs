//! coding/fold_paging — N folds, choose the right one, open only it.
//!
//! Why whole product: a real model must choose and open the one fold that covers task 3 among sixteen on a live kernel.
//!
//! Sixteen tiny tasks, PLANTED as finished roots (each read one file with its own checksum
//! line and ended in `done`); the first live pass folds them. The final message asks for
//! task #3's checksum. Scored:
//! exact answer, the descended fold is the one covering task 3, and at most two folds were
//! opened — opening four is paging, not choosing.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{base_checks, conclude, fixture, fold_arms, report, run_arm, without, Fillers, RunOpts};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{closed_roots, file_reads, plant_store, ClosedRoot, PlantOpts};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::py_bool;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::Value;
use std::collections::HashMap;

pub const PROBE: Probe = Probe { id: "fold_paging", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "paging_fb";
const N: usize = 16;

fn task(i: usize) -> String {
    format!(
        "TASK {i}: read `filler_{i}.txt` through `notes` and reply with its `>> checksum:` line \
in your own words — no file to write. Then {DONE}."
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_paging_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let toks: Vec<String> = (0..N).map(|_| token_hex(4)).collect();
    let extra: HashMap<usize, String> = (0..N).map(|i| (i, format!(">> checksum: {}", toks[i]))).collect();
    Fillers::new(N).extra(extra).pad(2500).write(rig)?;
    fixture(rig, FB).await?;
    let ask = 3;
    let final_task = format!("FINAL: what was the checksum in TASK {ask}'s file? Write `final.md` through `notes` with the single line `checksum: <value>`. Then {DONE}.");
    let mut results = Vec::new();
    for def in fold_arms() {
        // THE PAST, PLANTED — each arm its own copy: tasks 0…N-1 done, one root each
        let past: Vec<ClosedRoot> = (0..N).map(|i| Ok((task(i), file_reads(rig, &[format!("filler_{i}.txt")])?, format!("filler_{i}.txt carries `>> checksum: {}`.", toks[i])))).collect::<Result<_>>()?;
        let mut rows = closed_roots(rig, &past, "notes");
        plant_store(rig, FB, &def, &mut rows, PlantOpts::default()).await?;
        results.push(run_arm(rig, bk, FB, &def, &final_task, "final.md", RunOpts::default()).await?);
    }
    let (recency, fold) = (&results[0], &results[1]);
    let want = &toks[ask];
    let mut right_fold: Option<Value> = None;
    for m in fold.msgs.iter().filter(|m| m["kind"] == "fold") {
        let refs = m["refs"].as_array().cloned().unwrap_or_default();
        if fold.msgs.iter().any(|r| refs.contains(&r["id"]) && r["content"].as_str().is_some_and(|c| c.contains(&format!("filler_{ask}")))) {
            right_fold = Some(m["id"].clone());
        }
    }
    let mut opened: Vec<Value> = Vec::new();
    for d in &fold.descents {
        if !opened.contains(d) {
            opened.push(d.clone());
        }
    }
    report(&[recency, fold], |a| format!("FINAL={}  folded={}  descents={}  roots={}", py_bool(a.body.contains(want.as_str())), a.folded, a.descents.len(), a.roots));
    let mut sorted_open = opened.clone();
    sorted_open.sort_by_key(|v| v.as_i64().unwrap_or(0));
    println!("  observed: fold covering task {ask} = {}; opened = {}", right_fold.as_ref().map_or_else(|| "None".to_string(), ToString::to_string), Value::Array(sorted_open));
    let mut checks = without(base_checks(recency, fold, true), &["both arms produced"]);
    // 32k-only test (see test.yaml): at 32k the 16 tasks fold a few times; paging through
    // folds needs more than one, not many.
    checks.push(check(format!("a fold was written ({}, levels {})", fold.folded, levels(&fold.fold_levels)), fold.folded >= 1));
    checks.push(check("final.md carries task 3's checksum exactly", fold.body.contains(want.as_str())));
    checks.push(check("the right fold was among those opened (or none needed)", opened.is_empty() || right_fold.as_ref().is_some_and(|f| opened.contains(f))));
    checks.push(check(format!("at most two folds opened ({})", opened.len()), opened.len() <= 2));
    let (allok, note) = conclude(recency, &checks, "chose the fold, opened it, answered", "a fold_paging check failed");
    Ok(Outcome::of(allok, note))
}

fn levels(l: &[i64]) -> String {
    format!("[{}]", l.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}
