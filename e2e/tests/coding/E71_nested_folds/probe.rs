//! coding/nested_folds — folds of folds, with a needle two levels down.
//!
//! Why whole product: the fold mechanism folds a planted past at a small window on a live kernel, and a real model must find a needle two folds down.
//!
//! PRESYNTHESIZED: the 32 reads are PLANTED in each arm's memory store — the read calls and
//! their replies, the filler text inline — instead of spending 32 live passes producing
//! them. The subject is unchanged: the FOLD MECHANISM folds that long past — spans fold,
//! then folds fold — at a small window, and a marker sits in filler_2, under a level-1 fold
//! that may itself sit under a level-2 fold. Scored: the past folded (levels reported), every fold
//! has a summary, and the final names the marker — by grep through the nesting, or because
//! a summary carried it.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::toolparse::send_routed;
use fantastic_e2e::coding::arm::{base_checks, both_arms, conclude, fixture, fold_arms, report, without, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{plant_store, PlantOpts, FIT_MANY};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::DONE;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::py_bool;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "nested_folds", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "nest_fb";
const N: usize = 32;

/// The past a live run would have produced: the goal, then per filler the model's `read`
/// call and the reply to it, the file's text INLINE (a planted history carries its replies
/// inline — bodies are never persisted). Ids from the kernel's counter.
fn planted_reads(rig: &Rig) -> Result<Vec<Value>> {
    let goal = json!({"role": "user", "id": rig.mint_id(), "parent": null,
                      "content": format!("Read `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS, noting anything unusual.", N - 1)});
    let mut prev = goal["id"].clone();
    let mut rows = vec![goal];
    for i in 0..N {
        let (call_id, pid) = (rig.mint_id(), rig.mint_id());
        rows.push(json!({"role": "assistant", "id": call_id, "parent": prev,
                         "content": format!("Reading filler_{i}. {}", send_routed(&json!({"target_id": "notes", "title": format!("read filler_{i}")}), &json!({"type": "read", "path": format!("filler_{i}.txt")})))}));
        let text = std::fs::read_to_string(rig.path(&format!("filler_{i}.txt")))?;
        let reply = json!({"role": "user", "id": rig.mint_id(), "parent": call_id,
                           "content": format!("{}\n{}", fantastic_e2e::ai::header::reply_head(&pid.to_string(), ("notes", "read"), Some(&format!("read filler_{i}")), Some(&call_id.to_string())), json!({"path": format!("filler_{i}.txt"), "text": text}))});
        prev = reply["id"].clone();
        rows.push(reply);
    }
    Ok(rows)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_nest_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let marker = token_hex(4);
    Fillers::new(N).marker(2, &marker).pad(4000).write(rig)?;
    fixture(rig, FB).await?;
    // THE PAST, PLANTED — each arm gets its own copy, under its own id.
    for def in fold_arms() {
        let mut rows = planted_reads(rig)?;
        plant_store(rig, FB, &def, &mut rows, PlantOpts { band: Some(FIT_MANY), window: None }).await?;
    }
    let task = format!(
        "Your history holds your reads of `filler_0.txt` … `filler_{}.txt`. Write `final.md` through \
`notes` with the line `marker: <filename> <value>` for the one file that carried an audit marker \
(grep your memory for it if it is no longer in view — do not re-read the files). Then {DONE}.",
        N - 1
    );
    let (recency, fold) = both_arms(rig, bk, FB, &task, "final.md", &fold_arms()).await?;
    let want = format!("marker: filler_2.txt {marker}");
    report(&[&recency, &fold], |a| format!("FOUND={}", py_bool(a.body.contains(&want))));
    let mut checks = without(base_checks(&recency, &fold, true), &["both arms produced"]);
    checks.push(check(format!("the past folded (levels {} — nesting reported, not required)", levels(&fold.fold_levels)), !fold.fold_ids.is_empty()));
    checks.push(check("every fold has a title and a body", fold.msgs.iter().filter(|m| m["kind"] == "fold").all(|m| fantastic_e2e::value::truthy(&m["title"]) && fantastic_e2e::value::truthy(&m["body"]))));
    checks.push(check("the marker came back exactly through the nesting", fold.body.contains(&want)));
    let (allok, note) = conclude(&recency, &checks, "nested folds, summarized at every level, needle found", "a nested_folds check failed");
    Ok(Outcome::of(allok, note))
}

fn levels(l: &[i64]) -> String {
    format!("[{}]", l.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}
