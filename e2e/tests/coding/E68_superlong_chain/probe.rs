//! coding/superlong_chain — ONE chain that never closes, far past the window.
//!
//! Why whole product: one open chain far past the window is folded in spans on a live kernel, and the real model's report is scored on the store and the last view.
//!
//! A single open chain has no closed subtree to fold, so the fold strategy folds its closed
//! PREFIX in spans, keeping only the live tail. Scored from the store and the last view:
//! several folds written, and the final view holds no row that any fold covers — after the
//! cut the model sees folds and the tail, nothing else. The report must still name (almost)
//! every file, which means the summaries carried them or the model went into a fold.
//!
//! PRE-SEEDED: the reads are PLANTED — the instruction, each read call and
//! its reply inline — and the last reply arrives live, so the run continues that chain: the
//! folding and the answer are the model's own, without spending a live pass per file.
//! The live reply CONTINUES the planted chain, so it is still ONE chain that never closed.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{base_checks, both_planted, conclude, fixture, fold_arms, report, PlantedRun, without, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, FIT_MANY};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::Value;

pub const PROBE: Probe = Probe { id: "superlong_chain", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "long_fb";
const N: usize = 40;

fn task() -> String {
    format!(
        "Read `filler_0.txt` … `filler_{}.txt` ({N} files) through `notes`, ONE PER PASS. Then write \
`report.md` through `notes` listing every file you read, one per line. Then {DONE}.",
        N - 1
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_long_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let task = task();
    Fillers::new(N).pad(4000).write(rig)?;
    fixture(rig, FB).await?;
    let reads = file_reads(rig, &(0..N).map(|i| format!("filler_{i}.txt")).collect::<Vec<_>>())?;
    let (recency, fold) = both_planted(rig, bk, FB, &fold_arms(), &PlantedRun { goal: &task, reads: &reads, artifact: "report.md", band: Some(FIT_MANY) }).await?;
    let covered: Vec<&Value> = fold.msgs.iter().filter(|m| m["kind"] == "fold").flat_map(|m| m["refs"].as_array().into_iter().flatten()).collect();
    let leaked: Vec<&Value> = fold.view_ids.iter().filter(|i| covered.contains(i)).collect();
    let listed = (0..N).filter(|i| fold.body.contains(&format!("filler_{i}.txt"))).count();
    report(&[&recency, &fold], |a| format!("listed={}/{N}  view rows={}", (0..N).filter(|i| a.body.contains(&format!("filler_{i}.txt"))).count(), a.view_ids.len()));
    let mut checks = without(base_checks(&recency, &fold, true), &["both arms produced"]);
    checks.push(check(format!("a span fold was written ({}, levels {})", fold.folded, levels(&fold.fold_levels)), fold.folded >= 1));
    checks.push(check(format!("the last view holds no folded row ({} leaked)", leaked.len()), leaked.is_empty()));
    checks.push(check(format!("the report names nearly every file ({listed}/{N})"), listed >= (N as f64 * 0.9) as usize));
    let (allok, note) = conclude(&recency, &checks, "folded its own past in spans; view = folds + tail", "a superlong_chain check failed");
    Ok(Outcome::of(allok, note))
}

fn levels(l: &[i64]) -> String {
    format!("[{}]", l.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}
