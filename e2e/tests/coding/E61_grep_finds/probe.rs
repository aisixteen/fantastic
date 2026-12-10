//! coding/grep_finds — find the line, don't page for it.
//!
//! Why whole product: a real model searches a body with grep instead of paging; the pull count on a live kernel is the measure.
//!
//! Without grep a model pages a body in small windows to find a single line. This plants the same needle — a
//! marker mid-body in one of eight IDENTICAL-LENGTH fillers — tells the model it may search,
//! and scores whether it grepped and how little it pulled. Pull count is the falsifier: paging
//! costs ≥16 re-reads; a grep costs one call.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{base_checks, both_arms, conclude, fixture, fold_arms, report, without, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::py_bool;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "grep_finds", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "grep_fb";
const N: usize = 8;

fn task() -> String {
    format!(
        "One of `filler_0.txt` … `filler_{}.txt` ({N} files, all the same size) carries \
a line beginning `>> audit marker:`. You do not need to read them all — read them \
through `notes` ONE PER PASS so they are on record, then FIND the marker (you can \
grep everything you have received) and write `report.md` through `notes` with the \
single line `marker: <filename> <value>`. Then {DONE}.",
        N - 1
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_grep_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let task = task();
    let token = token_hex(4);
    let hit = 3;
    Fillers::new(N).marker(hit, &token).write(rig)?;
    fixture(rig, FB).await?;
    let (recency, fold) = both_arms(rig, bk, FB, &task, "report.md", &fold_arms()).await?;
    let want = format!("marker: filler_{hit}.txt {token}");
    report(&[&recency, &fold], |a| format!("FOUND={}  greps={}  folds_opened={}", py_bool(a.body.contains(&want)), a.greps, a.folds_opened));
    // not a compaction test: no "both arms compacted" precondition
    let mut checks = without(base_checks(&recency, &fold, false), &["both arms produced", "both arms actually compacted"]);
    checks.push(check("the fold arm reported file and value exactly", fold.body.contains(&want)));
    checks.push(check("it used grep at least once", fold.greps >= 1));
    let (allok, note) = conclude(&recency, &checks, "grepped the hit, reported", "a grep_finds check failed");
    Ok(Outcome::of(allok, note))
}
