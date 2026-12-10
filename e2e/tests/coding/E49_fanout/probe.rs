//! coding/fanout — tool parallelism: N lookups in ONE pass's batch. LLM-driven.
//!
//! Why whole product: a real model must read five files in one pass's batch on a live kernel, and the reply tags `k of 5 in batch` are the oracle.
//!
//! Codex `tool_parallelism.rs` proves a model can fan out independent calls in a
//! single step. Our substrate's batch send + the `N of M in batch` reply tags ARE
//! the oracle: the answer needs five facts, each in its own file, and the model
//! must read all five in ONE pass — a batch to the editor whose grouped reply is
//! tagged `· k of 5 in batch`. Five serial passes get the answer too but fail the
//! tag check, which is the point.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::coding::arm::store_rows;
use fantastic_e2e::agentic::common::{map, Rig, Solo};
use fantastic_e2e::coding::{check, verdict_of, DONE};
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::lines;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "fanout", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "fan_fb";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_fanout_", &[FB, "notes", "ai", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let words: Vec<String> = (0..5).map(|_| token_hex(2)).collect();
    for (i, w) in words.iter().enumerate() {
        rig.write(&format!("part_{i}.txt"), &format!("{w}\n"))?;
    }
    let expected = words.join("-");
    rig.file_agent(FB, ".", None).await?;
    rig.file_agent("notes", ".", None).await?;
    let task = format!(
        "Five files `part_0.txt` … `part_4.txt` each hold one token. In a \
SINGLE pass, read ALL FIVE at once through the editor `notes` \
(five `read` calls in one pass — reflect `notes` for the shape; do \
NOT read them one per pass). Then write their tokens joined by \
hyphens IN ORDER (part_0 first) to `answer.md`, nothing else. \
When it is written, {DONE}."
    );
    // THE HUMAN who wants the work done — the task comes FROM here.
    let can = map(&[(FB, lines::all()), ("notes", lines::all()), ("user", lines::all())]);
    rig.solo(bk, Solo { can, record: map(&[("file_bridge_id", json!(FB))]), task: &task, client: "fan" }).await?;
    // the batch tag lives in the DELIVERED reply pass — read the kernel's own rows, not
    // the model-output transcript (E53's lesson).
    let joined = Value::Array(store_rows(&rig.k, "ai").await?).to_string();
    let got = rig.read("answer.md").map(|t| t.trim().to_string()).unwrap_or_default();
    let checks = vec![
        check("the answer joins all five tokens in order", got == expected),
        check("the five reads rode ONE pass's batch", joined.contains(" of 5 in batch")),
    ];
    let fail = format!("a fanout check failed (got {} want {})", fantastic_e2e::ai::proxy::quote_str(&json!(got)), fantastic_e2e::ai::proxy::quote_str(&json!(expected)));
    Ok(verdict_of(&checks, "fanned out five reads in one batch", &fail))
}
