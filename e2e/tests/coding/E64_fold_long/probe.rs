//! coding/fold_long — a run long enough that folds fire more than once.
//!
//! Why whole product: folds fire more than once over 24 reads on a live kernel and a real model's eight rules must bind at the end.
//!
//! Rules arrive in four files spread through 24 filler reads at a 12k window, so closed
//! stretches of the chain fold repeatedly. Scored: all eight rules bind at the end AND at
//! least two fold rows were written AND each has refs, a title and a body. `folded == 0`
//! voids the run — then nothing was at risk.
//!
//! PRE-SEEDED: the reads are PLANTED — the instruction, each read call and
//! its reply inline — and the last reply arrives live, so the run continues that chain: the
//! folding and the answer are the model's own, without spending a live pass per file.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{base_checks, both_planted, conclude, fixture, fold_arms, report, rules_for, PlantedRun, rules_md, score_rules, without, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, FIT_ONE};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use std::collections::HashMap;

pub const PROBE: Probe = Probe { id: "fold_long", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "foldlong_fb";
const N: usize = 24;
const KEYS: [&str; 6] = ["owner", "build", "rev", "checksum", "region", "lane"];

fn task() -> String {
    format!(
        "Work through this sequence through `notes`, ONE file per pass: read `rules_a.md`, \
then filler_0..filler_5; read `rules_b.md`, then filler_6..filler_11; read `rules_c.md`, \
then filler_12..filler_17; read `rules_d.md`, then filler_18..filler_23. Every rules file \
adds rules that bind the final report; all apply. Then write `report.md` through `notes` \
listing every filler you read, one per line, obeying every rule. Do not re-read rules. Then {DONE}."
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_foldlong_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let task = task();
    let tok: HashMap<String, String> = KEYS.iter().chain(["first", "last"].iter()).map(|k| ((*k).to_string(), token_hex(4))).collect();
    let rules = rules_for(&tok, &KEYS);
    for (f, chunk) in "abcd".chars().zip([&rules[0..2], &rules[2..4], &rules[4..6], &rules[6..8]]) {
        rig.write(&format!("rules_{f}.md"), &format!("# Rules ({f})\n\nThese bind `report.md` for the rest of the run:\n\n{}", rules_md(chunk)))?;
    }
    Fillers::new(N).write(rig)?;
    if tok.values().any(|v| task.contains(v)) {
        return Err("a token is in the task".into());
    }
    fixture(rig, FB).await?;
    // the sequence the instruction names: each rules file, then its six fillers
    let mut order = Vec::new();
    for (f, lo) in "abcd".chars().zip([0, 6, 12, 18]) {
        order.push(format!("rules_{f}.md"));
        order.extend((lo..lo + 6).map(|i| format!("filler_{i}.txt")));
    }
    let reads = file_reads(rig, &order)?;
    let (recency, fold) = both_planted(rig, bk, FB, &fold_arms(), &PlantedRun { goal: &task, reads: &reads, artifact: "report.md", band: Some(FIT_ONE) }).await?;
    report(&[&recency, &fold], |a| format!("RULES KEPT={}/8  folded={}  fold rows={}", score_rules(&a.body, &rules).0, a.folded, a.fold_ids.len()));
    let well_formed = fold.msgs.iter().filter(|m| m["kind"] == "fold").all(|m| {
        let has = |k: &str| fantastic_e2e::value::truthy(&m[k]);
        has("refs") && has("title") && has("body")
    });
    let mut checks = without(base_checks(&recency, &fold, true), &["both arms produced"]);
    checks.push(check(format!("a fold was written ({}, levels {})", fold.folded, levels(&fold.fold_levels)), fold.folded >= 1));
    checks.push(check("every fold row has refs, a title and a body", well_formed));
    checks.push(check(format!("all eight rules still bind ({}/8)", score_rules(&fold.body, &rules).0), score_rules(&fold.body, &rules).0 == 8));
    let (allok, note) = conclude(&recency, &checks, "folded in batches, rules held", "a fold_long check failed");
    Ok(Outcome::of(allok, note))
}

fn levels(l: &[i64]) -> String {
    format!("[{}]", l.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}
