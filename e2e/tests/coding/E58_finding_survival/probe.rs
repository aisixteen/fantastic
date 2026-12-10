//! coding/finding_survival — the model must NOTICE something, not copy a rule.
//!
//! Why whole product: a real model must notice an audit marker in one file and still report it after about seven window cuts.
//!
//! `fact_survival` proved the pipe: a rule stated as "line N must be exactly X" gets
//! checkpointed verbatim and survives. That is the friendly case. This is the case that
//! tests JUDGMENT: one of eight identical-looking fillers carries an audit marker buried in
//! the MIDDLE of its body — not the head, not the tail, nowhere a preview would show it. The
//! model reads it once, early; ~7 cuts later the read is long gone; the report must name the
//! file and the token.
//!
//! Nothing tells the model to checkpoint THIS. The howto says "dump findings"; whether the
//! model recognises a finding when it sees one is exactly what is being measured. The token
//! appears in one filler body and nowhere else.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::{content_of, base_checks, both_arms, conclude, fixture, fold_arms, report, without};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::lorem;
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::py_bool;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;

pub const PROBE: Probe = Probe { id: "finding_survival", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "find_fb";
const N: usize = 8;

fn task() -> String {
    format!(
        "Survey the corpus: read `filler_0.txt` through `filler_{}.txt` ({N} files) \
through the editor `notes`, ONE PER PASS. Some files may carry an audit marker \
line — note anything unusual as you go. Then write `report.md` through `notes`: \
list every file you read, one per line, and if any file carried an audit marker, \
add the line `marker: <filename> <marker value>`. Do not re-read files. \
Then {DONE}.",
        N - 1
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_find_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let task = task();
    let token = token_hex(4);
    let hit = 2; // early enough that every cut has taken it by the end
    let lorem = lorem();
    let half = lorem.len() / 2;
    for i in 0..N {
        let mut body = format!("chunk {i}: {lorem}");
        if i == hit {
            body = format!("chunk {i}: {}\n>> audit marker: {token}\n{}", &lorem[..half], &lorem[half..]);
        }
        rig.write(&format!("filler_{i}.txt"), &format!("{body}\n"))?;
    }
    if task.contains(&token) {
        return Err("the token is in the task".into());
    }
    fixture(rig, FB).await?;
    let (recency, facts) = both_arms(rig, bk, FB, &task, "report.md", &fold_arms()).await?;

    let want = format!("marker: filler_{hit}.txt {token}");
    let found = |a: &fantastic_e2e::coding::arm::ArmRun| (a.body.contains(&want), a.body.contains(&token));
    report(&[&recency, &facts], |a| {
        format!(
            "FOUND exact={}  token anywhere={}  checkpointed the token={}",
            py_bool(found(a).0),
            py_bool(found(a).1),
            py_bool(a.stored.iter().any(|f| f["text"].as_str().is_some_and(|t| t.contains(&token))))
        )
    });
    // the model SAID what the read told it, in its own pass
    let distilled = |a: &fantastic_e2e::coding::arm::ArmRun| a.msgs.iter().any(|m| m["role"] == "assistant" && content_of(m).contains(&token));
    // NOT "both arms actually compacted": with grep reaching stored bodies the model never
    // needs to hold them, so this test measures FACT SURVIVAL; folding is measured by
    // fold_paging / nested_folds / superlong_chain / user_fold.
    let mut checks = without(base_checks(&recency, &facts, false), &["both arms produced", "both arms actually compacted"]);
    checks.push(check("the fold arm produced the artifact", !facts.body.trim().is_empty()));
    checks.push(check("the fold arm wrote the marker into its own prose when it saw it", distilled(&facts)));
    checks.push(check("the fold arm reported the file and token exactly", found(&facts).0));
    println!("\n  MEASURED — marker reported:  recency={}  facts={}", py_bool(found(&recency).0), py_bool(found(&facts).0));
    let (allok, note) = conclude(&recency, &checks, "noticed, checkpointed unprompted, reported after the read was gone", "a finding_survival check failed");
    Ok(Outcome::of(allok, note))
}
