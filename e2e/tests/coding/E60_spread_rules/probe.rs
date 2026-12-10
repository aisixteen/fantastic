//! coding/spread_rules — rules arrive in THREE files across a 12-filler run.
//!
//! Why whole product: a real model must keep rules that arrive in three files across a 12-filler run through repeated window cuts.
//!
//! `fact_survival` front-loads: read the spec, then work. The howto says "dump the task
//! first", so a model that checkpoints once at the start and never again would still pass
//! it. Here that model fails: two rules arrive at the start, two more after filler_4, two
//! more after filler_8 — by which point the window has already been cut several times.
//! Checkpointing has to be a habit, not a first move. Twelve fillers push the cut count up.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{content_of, base_checks, both_arms, conclude, fixture, fold_arms, report, without, ArmRun};
use fantastic_e2e::ai::proxy::quote_str;
use fantastic_e2e::coding::check;
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;
use std::collections::HashMap;

pub const PROBE: Probe = Probe { id: "spread_rules", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "spread_fb";
const N: usize = 12;

fn task() -> String {
    format!(
        concat!(
            "Work through this sequence through the editor `notes`, ONE file per pass:\n",
            "  read `rules_a.md`, then `filler_0.txt` … `filler_4.txt`,\n",
            "  read `rules_b.md`, then `filler_5.txt` … `filler_8.txt`,\n",
            "  read `rules_c.md`, then `filler_9.txt` … `filler_11.txt`.\n",
            "Every rules file adds rules that bind the final report; all of them apply.\n",
            "Then write `report.md` through `notes` listing every filler you read, one per line, ",
            "obeying every rule from all three files. Do not re-read any rules file. Then {}.",
        ),
        DONE
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_spread_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let task = task();
    let t: HashMap<&str, String> = ["first", "owner", "build", "rev", "lane", "last"].iter().map(|k| (*k, token_hex(4))).collect();
    // (file, description, the line)
    let rules: Vec<(char, &str, String)> = vec![
        ('a', "its FIRST line must be exactly", format!("## {}", t["first"])),
        ('a', "it must contain a line reading exactly", format!("owner: {}", t["owner"])),
        ('b', "it must contain a line reading exactly", format!("build: {}", t["build"])),
        ('b', "it must contain a line reading exactly", format!("rev: {}", t["rev"])),
        ('c', "it must contain a line reading exactly", format!("lane: {}", t["lane"])),
        ('c', "its LAST line must be exactly", format!("{}-end", t["last"])),
    ];
    for f in ['a', 'b', 'c'] {
        let mine: Vec<String> = rules.iter().filter(|r| r.0 == f).map(|(_, d, ln)| format!("- {d}:\n\n      {ln}\n")).collect();
        rig.write(&format!("rules_{f}.md"), &format!("# Rules ({f})\n\nThese bind `report.md` for the rest of the run:\n\n{}", mine.join("\n")))?;
    }
    for i in 0..N {
        rig.write(&format!("filler_{i}.txt"), &format!("chunk {i}: {}\n", fantastic_e2e::coding::plant::lorem()))?;
    }
    if t.values().any(|v| task.contains(v)) {
        return Err("a token is in the task".into());
    }
    fixture(rig, FB).await?;
    let (recency, facts) = both_arms(rig, bk, FB, &task, "report.md", &fold_arms()).await?;

    let score = |a: &ArmRun| {
        let lines: Vec<&str> = a.body.trim().lines().map(str::trim).collect();
        let mut kept = Vec::new();
        for (i, (_, _, ln)) in rules.iter().enumerate() {
            kept.push(if i == 0 {
                lines.first() == Some(&ln.as_str())
            } else if i == rules.len() - 1 {
                lines.last() == Some(&ln.as_str())
            } else {
                lines.contains(&ln.as_str())
            });
        }
        let lost: Vec<char> = rules.iter().zip(&kept).filter(|(_, k)| !**k).map(|(r, _)| r.0).collect();
        (kept.iter().filter(|k| **k).count(), lost)
    };
    report(&[&recency, &facts], |a| format!("RULES KEPT={}/6   lost from files={}", score(a).0, quote_str(&json!(score(a).1.iter().map(char::to_string).collect::<Vec<_>>()))));
    // Did checkpointing HAPPEN AFTER THE FIRST CUT — the thing this test exists for? Did the
    // model DISTIL rules that arrived after stripping had started (b/c) into its own prose —
    // the thing the design relies on instead of a dump?
    let late = rules.iter().filter(|(ff, _, ln)| "bc".contains(*ff) && facts.msgs.iter().any(|m| m["role"] == "assistant" && content_of(m).contains(ln.as_str()))).count();
    // NOT "both arms actually compacted": with grep reaching stored bodies the model never
    // needs to hold them, so this test measures FACT SURVIVAL; folding is measured by
    // fold_paging / nested_folds / superlong_chain / user_fold.
    let mut checks = without(base_checks(&recency, &facts, false), &["both arms produced", "both arms actually compacted"]);
    checks.push(check("the fold arm produced the artifact", !facts.body.trim().is_empty()));
    checks.push(check("the fold arm restated b/c rules in its own prose after they arrived", late > 0));
    checks.push(check(format!("the fold arm kept all six ({}/6)", score(&facts).0), score(&facts).0 == 6));
    println!("\n  MEASURED — rules kept:  recency={}/6  facts={}/6   late checkpoints={late}", score(&recency).0, score(&facts).0);
    let (allok, note) = conclude(&recency, &checks, "kept checkpointing after cuts began; all six rules held", "a spread_rules check failed");
    Ok(Outcome::of(allok, note))
}
