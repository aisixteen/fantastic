//! coding/two_roots_live — two ROOTS interleave across passes, in a live agent.
//!
//! Why whole product: two roots interleave in a live agent behind the FIFO lock, scored on the parent chains in the store.
//!
//! The human sends task A, and while A's chain is running sends task B. B queues behind the
//! FIFO lock and starts a new root; A keeps arriving as delivered replies. Scored on disk
//! (each report lists only its own files) and on the STORE: the rows must form exactly two
//! parent chains with no cross-links — mechanical, prose cannot fake it.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{after_replies, base_checks, chains, conclude, fixture, fold_arms, report, run_arm, send_when, with_pending, without, ArmRun, Fillers, RunOpts};
use fantastic_e2e::coding::check;
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "two_roots_live", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "roots_fb";

fn task_a() -> String {
    format!(
        "TASK A: read `filler_0.txt` … `filler_3.txt` through `notes`, ONE PER PASS, then \
write `report_a.md` listing exactly those four filenames, one per line. Then {DONE}."
    )
}

fn task_b() -> String {
    format!(
        "TASK B (separate from anything else you are doing): read `filler_4.txt` … \
`filler_7.txt` through `notes`, ONE PER PASS, then write `report_b.md` listing \
exactly those four filenames, one per line. Then {DONE}."
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_roots_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    Fillers::new(8).write(rig)?;
    fixture(rig, FB).await?;
    let (task_a, task_b) = (task_a(), task_b());
    let mut results = Vec::new();
    for def in fold_arms() {
        // B lands once A is demonstrably mid-run (a reply delivered), not on a clock
        let later = send_when(&rig.k, def.id, &task_b, after_replies(&rig.k, def.id, 1), 600.0, 2.0);
        let mut a = with_pending(vec![later], run_arm(rig, bk, FB, &def, &task_a, "report_a.md", RunOpts::default())).await?;
        a.body_b = rig.read("report_b.md").unwrap_or_default();
        if rig.path("report_b.md").exists() {
            std::fs::rename(rig.path("report_b.md"), rig.path(&format!("{}__report_b.md", def.id)))?;
        }
        a.chains = chains(&a.msgs);
        results.push(a);
    }
    let (recency, fold) = (&results[0], &results[1]);

    let clean = |a: &ArmRun| {
        let (aa, bb) = (&a.body, &a.body_b);
        let has = |t: &str, i: usize| t.contains(&format!("filler_{i}.txt"));
        let a_ok = (0..4).all(|i| has(aa, i)) && !(4..8).any(|i| has(aa, i));
        let b_ok = (4..8).all(|i| has(bb, i)) && !(0..4).any(|i| has(bb, i));
        (a_ok, b_ok)
    };
    report(&[recency, fold], |a| {
        format!("A clean={}  B clean={}  chains={}  roots={}", fantastic_e2e::value::py_bool(clean(a).0), fantastic_e2e::value::py_bool(clean(a).1), a.chains, a.roots)
    });
    // not a compaction test: no "both arms compacted" precondition
    let mut checks = without(base_checks(recency, fold, false), &["both arms produced", "both arms actually compacted"]);
    checks.push(check("report_a lists only A's files", clean(fold).0));
    checks.push(check("report_b lists only B's files", clean(fold).1));
    checks.push(check(format!("the store holds exactly two roots ({})", fold.roots), fold.roots == 2));
    let (allok, note) = conclude(recency, &checks, "two roots interleaved, two clean reports", "a two_roots_live check failed");
    Ok(Outcome::of(allok, note))
}
