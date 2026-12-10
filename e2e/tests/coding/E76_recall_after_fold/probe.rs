//! coding/recall_after_fold — fold, recall, keep working.
//!
//! Why whole product: recall rows after each fold batch and the cap invariant (no dehydrated self-reply) are read from a live kernel's store with a real model.
//!
//! `fold_descent`'s fixture: a marker mid-body in filler_1, sixteen reads at a 12k window.
//! Scored: a recall row follows each fold batch, every self-reply the agent got back was
//! inline (the cap invariant — 0 dehydrated), and the marker is reported.
//!
//! PRE-SEEDED: the reads are PLANTED — the instruction, each read call and
//! its reply inline — and the last reply arrives live, so the run continues that chain: the
//! folding and the answer are the model's own, without spending a live pass per file.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{fixture, fold_arms, run_planted, Fillers, PlantedRun};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, FIT_ONE};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::{verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::py_bool;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "recall_after_fold", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "raf_fb";
const N: usize = 16;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_raf_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let [_, def] = fold_arms();
    let marker = token_hex(4);
    Fillers::new(N).marker(1, &marker).write(rig)?;
    fixture(rig, FB).await?;
    let task = format!(
        "Read `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS, noting anything unusual. Then \
write `report.md` through `notes`: list every file, and add `marker: <filename> <value>` for the one \
file that carried an audit marker (grep for it if it is no longer in view). Then {DONE}.",
        N - 1
    );
    let reads = file_reads(rig, &(0..N).map(|i| format!("filler_{i}.txt")).collect::<Vec<_>>())?;
    let a = run_planted(rig, bk, FB, &def, &PlantedRun { goal: &task, reads: &reads, artifact: "report.md", band: Some(FIT_ONE) }).await?;
    let want = format!("marker: filler_1.txt {marker}");
    let tags = if a.dehydrated_self > 0 { format!(" {}", a.dehydrated_self_tags.join("; ")) } else { String::new() };
    println!(
        "     passes={}  folded={}  recalls={}  greps={}  folds_opened={}  self-replies dehydrated={}{tags}  FOUND={}",
        a.passes,
        a.folded,
        a.recall_rows,
        a.greps,
        a.folds_opened,
        a.dehydrated_self,
        py_bool(a.body.contains(&want))
    );
    let checks = vec![
        check(format!("folds fired ({})", a.folded), a.folded >= 1),
        check(format!("a recall followed the folds ({})", a.recall_rows), a.recall_rows >= 1),
        check(format!("no self-reply was dehydrated ({})", a.dehydrated_self), a.dehydrated_self == 0),
        check("the marker came back exactly", a.body.contains(&want)),
    ];
    Ok(verdict_of(&checks, "folded, recalled, answered inline", "a recall_after_fold check failed"))
}
