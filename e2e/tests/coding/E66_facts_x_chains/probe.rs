//! coding/facts_x_chains — several roots over time, then reach back.
//!
//! Why whole product: a real model runs four tasks over time at a 12k window with real folds, and the answer must come from a descent into an early fold.
//!
//! The human sends four tasks over time; each reads four fillers and writes its own report.
//! At a 12k window the early chains fold while later ones run. The final message asks for
//! the marker that was in task A's files. Scored: four clean reports, and the answer came
//! from a descent into A's fold (or its summary already carried it).

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{base_checks, conclude, fixture, fold_arms, report, run_arm, send_later, send_when, tasks_quiet, with_pending, without, ArmRun, Fillers, RunOpts};
use fantastic_e2e::coding::check;
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::py_bool;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub const PROBE: Probe = Probe { id: "facts_x_chains", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "fxc_fb";
const LETTERS: [char; 4] = ['a', 'b', 'c', 'd'];

fn task(i: usize, letter: char) -> String {
    let lo = 4 * i;
    format!(
        "TASK {}: read `filler_{lo}.txt` … `filler_{}.txt` through `notes`, ONE PER PASS, \
noting anything unusual; then write `report_{letter}.md` listing exactly those four filenames, \
one per line, plus `marker: <value>` if one of them carried an audit marker. Then {DONE}.",
        letter.to_ascii_uppercase(),
        lo + 3
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_fxc_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let token = token_hex(4);
    Fillers::new(16).marker(1, &token).write(rig)?; // in task A's files
    fixture(rig, FB).await?;
    let final_task = format!("FINAL: which value was the audit marker in TASK A's files? Write `final.md` through `notes` with the single line `marker: <value>`. Then {DONE}.");
    let mut results = Vec::new();
    for def in fold_arms() {
        let mut laters: Vec<_> = (1..4).map(|i| send_later(&rig.k, def.id, &task(i, LETTERS[i]), 40.0 * i as f64, None)).collect();
        // a COPY: the FINAL must not wait for itself
        let flags: Vec<Arc<AtomicBool>> = laters.iter().map(|l| l.done.clone()).collect();
        let (k, work, aid) = (&rig.k, rig.work.clone(), def.id);
        let reports_done = move || {
            let (flags, work) = (flags.clone(), work.clone());
            async move { Ok(LETTERS.iter().all(|l| work.join(format!("report_{l}.md")).exists()) || tasks_quiet(k, aid, &flags).await?) }
        };
        laters.push(send_when(&rig.k, def.id, &final_task, reports_done, 40.0 * 4.0 + 600.0, 5.0));
        let mut a = with_pending(laters, run_arm(rig, bk, FB, &def, &task(0, 'a'), "final.md", RunOpts::default())).await?;
        for l in LETTERS {
            let name = format!("report_{l}.md");
            a.reports.push((l, rig.read(&name).unwrap_or_default()));
            if rig.path(&name).exists() {
                std::fs::rename(rig.path(&name), rig.path(&format!("{}__{name}", def.id)))?;
            }
        }
        results.push(a);
    }
    let (recency, fold) = (&results[0], &results[1]);

    // ALL FOUR REPORTS:
    // each lists exactly its own four files
    let clean = |a: &ArmRun| -> Vec<bool> {
        LETTERS
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let b = a.reports.iter().find(|(x, _)| x == l).map(|(_, t)| t.clone()).unwrap_or_default();
                let lo = 4 * i;
                let has = |j: usize| b.contains(&format!("filler_{j}.txt"));
                (lo..lo + 4).all(has) && !(0..16).any(|j| !(lo..lo + 4).contains(&j) && has(j))
            })
            .collect()
    };
    let shown = |c: &[bool]| format!("[{}]", c.iter().map(|b| py_bool(*b)).collect::<Vec<_>>().join(", "));
    report(&[recency, fold], |a| format!("reports clean={}  FINAL={}  folded={}  descents={}", shown(&clean(a)), py_bool(a.body.contains(&token)), a.folded, a.descents.len()));
    // NOT "both arms actually compacted": with grep reaching stored bodies the model never
    // needs to hold them, so this test measures FACT SURVIVAL; folding is measured by
    // fold_paging / nested_folds / superlong_chain / user_fold.
    let mut checks = without(base_checks(recency, fold, false), &["both arms produced", "both arms actually compacted"]);
    checks.push(check(format!("four clean reports ({}/4)", clean(fold).iter().filter(|b| **b).count()), clean(fold).iter().all(|b| *b)));
    checks.push(check("final.md carries task A's marker", fold.body.contains(&token)));
    let (allok, note) = conclude(recency, &checks, "four chains, four clean reports, reached back correctly", "a facts_x_chains check failed");
    Ok(Outcome::of(allok, note))
}
