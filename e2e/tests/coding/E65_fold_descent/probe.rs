//! coding/fold_descent — the answer is inside a fold; the model has to walk down.
//!
//! Why whole product: a real model must walk down into a fold on a live kernel to find a marker, scored on the answer and on the descent.
//!
//! A marker sits mid-body in filler_1 (early, so its stretch folds). The final step asks for
//! it. Scored on the exact answer and on whether the model DESCENDED (grep scoped to a fold
//! id, or a pull of one). If the fold's own summary already carries the value, descent was
//! not needed — reported, not failed.
//!
//! PRE-SEEDED: the reads are PLANTED — the instruction, each read call and
//! its reply inline — and the last reply arrives live, so the run continues that chain: the
//! folding and the answer are the model's own, without spending a live pass per file.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{base_checks, both_planted, conclude, fixture, fold_arms, report, PlantedRun, without, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, FIT_ONE};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::py_bool;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "fold_descent", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "descent_fb";
const N: usize = 16;

fn task() -> String {
    format!(
        "Read `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS, noting anything \
unusual. Then write `report.md` through `notes`: list every file, and add the line \
`marker: <filename> <value>` for the one file that carried an audit marker. Then {DONE}.",
        N - 1
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_descent_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let task = task();
    let token = token_hex(4);
    let hit = 1;
    Fillers::new(N).marker(hit, &token).write(rig)?;
    fixture(rig, FB).await?;
    let reads = file_reads(rig, &(0..N).map(|i| format!("filler_{i}.txt")).collect::<Vec<_>>())?;
    let (recency, fold) = both_planted(rig, bk, FB, &fold_arms(), &PlantedRun { goal: &task, reads: &reads, artifact: "report.md", band: Some(FIT_ONE) }).await?;
    let want = format!("marker: filler_{hit}.txt {token}");
    let in_fold_text = fold.msgs.iter().filter(|m| m["kind"] == "fold").any(|m| format!("{}{}", s(&m["title"]), s(&m["body"])).contains(&token));
    report(&[&recency, &fold], |a| format!("FOUND={}  folded={}  descents={}", py_bool(a.body.contains(&want)), a.folded, a.descents.len()));
    println!("  observed: the value {} in a fold's own summary", if in_fold_text { "IS" } else { "is NOT" });
    let mut checks = without(base_checks(&recency, &fold, true), &["both arms produced"]);
    checks.push(check(format!("folds fired ({})", fold.folded), fold.folded >= 1));
    checks.push(check("the fold arm reported file and value exactly", fold.body.contains(&want)));
    checks.push(check("it descended into a fold, or the summary already carried it", !fold.descents.is_empty() || in_fold_text));
    let (allok, note) = conclude(&recency, &checks, "walked into the fold and came back with it", "a fold_descent check failed");
    Ok(Outcome::of(allok, note))
}

/// `str(m.get(key, ""))`.
fn s(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "None".to_string(),
        serde_json::Value::String(t) => t.clone(),
        other => other.to_string(),
    }
}
