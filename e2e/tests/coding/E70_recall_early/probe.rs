//! coding/recall_early — the durable store is whole after a long run.
//!
//! Why whole product: a real model must quote a code from the first instruction after many folds, by recall from the durable store of a live kernel.
//!
//! The very first instruction carries a code. Sixteen reads later, several folds in, the
//! model is asked to quote it — recall pages the store where every row and every fold still
//! lives — and to find a marker that sits inside a folded read, by grep.
//!
//! PRE-SEEDED: the reads are PLANTED — the instruction, each read call and
//! its reply inline — and the last reply arrives live, so the run continues that chain: the
//! folding and the answer are the model's own, without spending a live pass per file.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::ctx_score::calls_made;
use fantastic_e2e::coding::arm::{base_checks, both_planted, conclude, fixture, fold_arms, report, PlantedRun, without, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, FIT_ONE};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "recall_early", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "recall_fb";
const N: usize = 16;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_recall_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let (code, marker) = (token_hex(4), token_hex(4));
    let task = format!(
        "Session code: {code}. Read `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS. \
Then write `final.md` through `notes` with two lines: `code: <the session code from your very first \
instruction — use recall if it is no longer in view>` and `marker: <the audit marker value one filler \
carried — grep for it>`. Then {DONE}.",
        N - 1
    );
    Fillers::new(N).marker(2, &marker).write(rig)?;
    fixture(rig, FB).await?;
    let reads = file_reads(rig, &(0..N).map(|i| format!("filler_{i}.txt")).collect::<Vec<_>>())?;
    let (recency, fold) = both_planted(rig, bk, FB, &fold_arms(), &PlantedRun { goal: &task, reads: &reads, artifact: "final.md", band: Some(FIT_ONE) }).await?;
    let recalled = calls_made(&fold.msgs, Some("ai_fold"), Some("recall")).len();
    report(&[&recency, &fold], |a| format!("code={}  marker={}", fantastic_e2e::value::py_bool(a.body.contains(&code)), fantastic_e2e::value::py_bool(a.body.contains(&marker))));
    // NOT "both arms actually compacted": with grep reaching stored bodies the model never
    // needs to hold them, so this test measures FACT SURVIVAL; folding is measured by
    // fold_paging / nested_folds / superlong_chain / user_fold.
    let mut checks = without(base_checks(&recency, &fold, false), &["both arms produced", "both arms actually compacted"]);
    // the claim is that nothing was lost, not how the model got it: a view that still shows a
    // code asks for no recall, so the store itself is read for both
    println!("  the fold arm: recall={recalled}, greps={}", fold.greps);
    let holds = |role: &str, fact: &str| fold.msgs.iter().any(|m| m["role"] == role && m["content"].to_string().contains(fact));
    checks.push(check("the store still holds the first instruction and the read with the marker", holds("user", &code) && holds("user", &format!("audit marker: {marker}"))));
    checks.push(check("the session code came back exactly", fold.body.contains(&format!("code: {code}"))));
    checks.push(check("the marker came back exactly", fold.body.contains(&format!("marker: {marker}"))));
    let (allok, note) = conclude(&recency, &checks, "recalled the first row and grepped the store", "a recall_early check failed");
    Ok(Outcome::of(allok, note))
}
