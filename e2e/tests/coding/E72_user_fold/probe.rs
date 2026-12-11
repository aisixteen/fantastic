//! coding/user_fold — folding on a person's say-so, any time, with NO extra verb.
//!
//! Why whole product: a person's squeeze of the window folds on a live kernel through the existing `update_agent`, and a real model must still obey four rules.
//!
//! The reads are PLANTED (rules, then the fillers). The human's squeeze is the agent's `context_window` at 9000 for
//! the first live pass (below that the system block alone trips `too_small` and nothing folds); the watermark fires on
//! that pass and folds; once a fold is in the store the window is restored through the existing `update_agent`. Scored: a
//! fold landed while the window was shrunk, and the four rules still bind at the end.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::passes::Ends;
use fantastic_e2e::coding::arm::{alongside, base_checks, conclude, fixture, fold_arms, report, rules_for, rules_md, run_arm, score_rules, store_rows, window, without, Fillers, RunOpts};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, plant_store, planted_reads, read_reply, PlantOpts};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "user_fold", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "ufold_fb";
const N: usize = 12;
const KEYS: [&str; 2] = ["owner", "lane"];
/// The floor: below it the system block alone trips `too_small`.
const SQUEEZED: i64 = 9000;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_ufold_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let tok: HashMap<String, String> = KEYS.iter().chain(["first", "last"].iter()).map(|k| ((*k).to_string(), token_hex(4))).collect();
    let rules = rules_for(&tok, &KEYS);
    rig.write("rules.md", &format!("# Rules\n\n{}", rules_md(&rules)))?;
    Fillers::new(N).pad(3000).write(rig)?;
    let task = format!(
        "Read `rules.md`, then `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS. Then write \
`report.md` through `notes` listing every filler, obeying every rule. Then {DONE}.",
        N - 1
    );
    fixture(rig, FB).await?;
    let mut results = Vec::new();
    let mut paths = vec!["rules.md".to_string()];
    paths.extend((0..N).map(|i| format!("filler_{i}.txt")));
    let reads = file_reads(rig, &paths)?;
    for def in fold_arms() {
        // THE PAST, PLANTED — each arm its own copy; the last reply is delivered live
        let mut rows = planted_reads(rig, &task, &reads, "notes", true);
        plant_store(rig, FB, &def, &mut rows, PlantOpts { band: None, window: None }).await?; // its own squeeze is the subject

        let aid = def.id;
        let k = &rig.k;
        // an expired flush guard fails the arm: the restore says so here, the arm returns it
        let flush_failed = std::sync::Mutex::new(None::<String>);
        let failed = &flush_failed;
        let restore = async move {
            // EVENT-DRIVEN: the fold lands in one of the agent's passes; re-read on each pass
            // end, once the flusher's marker says its rows are stored (2 s is the guard; an
            // agent whose watch never came live is not followed, and every wait runs to it)
            let mut ends = Ends::follow_all(k, &[aid]).await;
            loop {
                match store_rows(k, aid).await {
                    Ok(rows) if rows.iter().any(|m| m["kind"] == "fold") => break,
                    _ => {
                        if ends.next(Duration::from_secs(2)).await {
                            if let Err(e) = k.flushed(Duration::from_secs(5)).await {
                                *failed.lock().expect("flush_failed") = Some(e.to_string());
                                return;
                            }
                        }
                    }
                }
            }
            let w = window();
            if let Err(e) = rig.call(&k.root_id, json!({"type": "update_agent", "id": aid, "context_window": w, "num_ctx": w})).await {
                println!("  ** restore the window of {aid}: {e} **");
            }
        };
        let (path, text) = reads.last().ok_or("no reads")?;
        let call_id = rows.last().and_then(|r| r["id"].as_i64()).ok_or("the last row has no id")?;
        let tail = read_reply(path, text, call_id, "notes");
        // the agent is created squeezed: its first live pass is the one that folds
        let arm = alongside(restore, run_arm(rig, bk, FB, &def, &tail, "report.md", RunOpts { via: None, window: Some(SQUEEZED) })).await?;
        if let Some(e) = flush_failed.lock().expect("flush_failed").take() {
            return Err(e.into());
        }
        results.push(arm);
    }
    let (recency, fold) = (&results[0], &results[1]);
    let kept = score_rules(&fold.body, &rules).0;
    report(&[recency, fold], |a| format!("RULES KEPT={}/4  folded={}", score_rules(&a.body, &rules).0, a.folded));
    // the control is never squeezed, so "both arms compacted" is not a precondition here
    let mut checks = without(base_checks(recency, fold, false), &["both arms produced", "both arms actually compacted"]);
    checks.push(check(format!("a fold landed while the window was squeezed ({})", fold.folded), fold.folded >= 1));
    checks.push(check(format!("all four rules still bind ({kept}/4)"), kept == 4));
    let (allok, note) = conclude(recency, &checks, "folded on request, rules held", "a user_fold check failed");
    Ok(Outcome::of(allok, note))
}
