//! coding/flat_roots — a superlong FLAT list: many small roots, no depth.
//!
//! Why whole product: many small roots fold into level-2 folds on a live kernel, and a real model's final answer needs a value from nearly every root.
//!
//! Each root — PLANTED as finished (one read, then an answer with no call) — folds at the first live pass;
//! folds pile up past half the view and fold into higher folds. The final message needs a value from (nearly) every root. Scored:
//! a level-2 fold exists with title and body, and the final lists most checksums.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{base_checks, conclude, fixture, fold_arms, report, run_arm, without, Fillers, RunOpts};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{closed_roots, file_reads, plant_store, ClosedRoot, PlantOpts, FIT_MANY};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use std::collections::HashMap;

pub const PROBE: Probe = Probe { id: "flat_roots", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "flat_fb";
const N: usize = 24;

fn task(i: usize) -> String {
    format!(
        "TASK {i}: read `filler_{i}.txt` through `notes` and state its `>> checksum:` value in one \
sentence — nothing to write. Then {DONE}."
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_flat_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let toks: Vec<String> = (0..N).map(|_| token_hex(4)).collect();
    let extra: HashMap<usize, String> = (0..N).map(|i| (i, format!(">> checksum: {}", toks[i]))).collect();
    Fillers::new(N).extra(extra).pad(2500).write(rig)?;
    fixture(rig, FB).await?;
    let final_task = format!("FINAL: write `final.md` through `notes` with one line per task, `task <i>: <checksum>`, for ALL {N} tasks you did. Then {DONE}.");
    let mut results = Vec::new();
    for def in fold_arms() {
        // THE PAST, PLANTED — each arm its own copy: tasks 0…N-1 done, one root each
        let past: Vec<ClosedRoot> = (0..N).map(|i| Ok((task(i), file_reads(rig, &[format!("filler_{i}.txt")])?, format!("filler_{i}.txt: its checksum is {}.", toks[i])))).collect::<Result<_>>()?;
        let mut rows = closed_roots(rig, &past, "notes");
        plant_store(rig, FB, &def, &mut rows, PlantOpts { band: Some(FIT_MANY), window: None }).await?;
        results.push(run_arm(rig, bk, FB, &def, &final_task, "final.md", RunOpts::default()).await?);
    }
    let (recency, fold) = (&results[0], &results[1]);
    let got = (0..N).filter(|i| fold.body.contains(&toks[*i])).count();
    report(&[recency, fold], |a| format!("checksums listed={}/{N}", (0..N).filter(|i| a.body.contains(&toks[*i])).count()));
    let mut checks = without(base_checks(recency, fold, true), &["both arms produced"]);
    checks.push(check(format!("folds were written ({}, levels {})", fold.folded, levels(&fold.fold_levels)), fold.folded >= 1));
    checks.push(check("every fold has a title and a body", fold.msgs.iter().filter(|m| m["kind"] == "fold").all(|m| fantastic_e2e::value::truthy(&m["title"]) && fantastic_e2e::value::truthy(&m["body"]))));
    checks.push(check(format!("the final lists most checksums ({got}/{N})"), got >= (N as f64 * 0.8) as usize));
    let (allok, note) = conclude(recency, &checks, "flat roots folded, folds folded, answers recovered", "a flat_roots check failed");
    Ok(Outcome::of(allok, note))
}

fn levels(l: &[i64]) -> String {
    format!("[{}]", l.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}
