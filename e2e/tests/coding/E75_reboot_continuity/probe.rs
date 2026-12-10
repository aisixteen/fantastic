//! coding/reboot_continuity — kill the process state, keep the store, continue.
//!
//! Why whole product: an agent is deleted and re-created over its memory store, and the rows survive while the reply bodies in RAM do not; a real model reads the sixteen files after the reboot.
//!
//! Sixteen reads. After the eighth the agent is deleted and re-created on the same id: its
//! rows and view stay in its memory store (delete_agent keep_memory:true keeps store data), while reply
//! bodies — held in RAM only — are gone. The boot is lazy; the first pass after it reads
//! the head and runs `context_recall`. Scored: the report lists all sixteen, reads after
//! the reboot do not repeat the first eight, and the post-reboot view is a subset of the
//! store.
//!
//! PRE-SEEDED: the first eight reads are PLANTED — each read call and its
//! reply inline, then the model's `done` — the agent boots over them, and the reboot and the
//! second half run live.

use fantastic_e2e::ai::backends::{backend, Backend};
use fantastic_e2e::ai::ctx_score::calls_made;
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::coding::arm::{connect_arm, fixture, fold_arms, read_view, reboot_agent, store_rows, Fillers};
use fantastic_e2e::coding::check;
use fantastic_e2e::coding::plant::{file_reads, plant_store, planted_reads, PlantOpts};
use fantastic_e2e::agentic::common::Rig;
use fantastic_e2e::coding::{verdict_of, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::collections::HashSet;

pub const PROBE: Probe = Probe { id: "reboot_continuity", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FB: &str = "reboot_fb";
const N: usize = 16;

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let rig = Rig::open(&ctx, "coding_reboot_", &[FB, "notes", "ai_recency", "ai_fold", "user"]).await?;
    let out = steps(&rig, &bk).await;
    rig.finish(out).await
}

async fn steps(rig: &Rig, bk: &Backend) -> Result<Outcome> {
    let k = &rig.k;
    let [_, def] = fold_arms();
    let aid = def.id;
    Fillers::new(N).pad(3000).write(rig)?;
    fixture(rig, FB).await?;
    let half = format!(
        "Read ONLY `filler_0.txt` through `filler_7.txt` (eight files) through `notes`, ONE PER PASS. \
Do NOT read filler_8 or beyond, do NOT write anything. After filler_7, {DONE}."
    );
    // PHASE ONE, PLANTED: the instruction, eight reads, the model's `done`.
    let reads = file_reads(rig, &(0..8).map(|i| format!("filler_{i}.txt")).collect::<Vec<_>>())?;
    let mut rows = planted_reads(rig, &half, &reads, "notes", false);
    let last = rows.last().map_or(Value::Null, |r| r["id"].clone());
    rows.push(json!({"role": "assistant", "id": rig.mint_id(), "parent": last, "content": "{\"name\":\"done\",\"arguments\":{}}"}));
    plant_store(rig, FB, &def, &mut rows, PlantOpts::default()).await?;
    let conn = connect_arm(rig, bk, FB, &def).await?;
    let before = store_rows(k, aid).await?;
    let reads_before = calls_made(&before, Some("notes"), Some("read")).len();
    // ── REBOOT ───────────────────────────────────────────────────────────
    let mut conn = reboot_agent(rig, bk, FB, &def, Some(conn)).await?;
    // WHAT WAS READ IS MEASURED, NOT ASSUMED. Phase one is bounded at 14 passes, so the
    // first instruction is usually unfinished; a second instruction that claims "you already
    // have 0..7" is false and the model rightly re-reads the gap. Name the files it has; ask
    // for the rest.
    let read_calls = calls_made(&before, Some("notes"), Some("read"));
    let have: Vec<usize> = (0..N).filter(|i| read_calls.iter().any(|c| c.payload.to_string().contains(&format!("filler_{i}.txt")))).collect();
    let have_txt = if have.is_empty() { "none".to_string() } else { have.iter().map(|i| format!("filler_{i}.txt")).collect::<Vec<_>>().join(", ") };
    let rest = format!(
        "Continue. Files you ALREADY read (in your history — do NOT re-read them): {have_txt}. \
Read every OTHER file of `filler_0.txt` … `filler_{}.txt` through `notes`, ONE PER PASS. \
Then write `report.md` through `notes` listing ALL {N} files you read across both instructions, \
one per line. Then {DONE}.",
        N - 1
    );
    drive(k, &mut conn, &rest, DriveOpts { client_id: aid, via: Some("user") }).await?;
    conn.close();
    // THE BOOT IS LAZY: the first pass after it read the head and rebuilt the view.
    let view = read_view(k, aid).await?;
    let store_ids: HashSet<String> = store_rows(k, aid).await?.iter().map(|m| m["id"].to_string()).collect();
    let view_ids: Vec<Value> = view.as_ref().and_then(|v| v["ids"].as_array().cloned()).unwrap_or_default();
    let view_ok = view.is_some() && view_ids.iter().all(|e| store_ids.contains(&e["id"].to_string()));
    let after = store_rows(k, aid).await?;
    let reads_after = (calls_made(&after, Some("notes"), Some("read")).len() as i64) - reads_before as i64;
    let rereads = calls_made(&after[before.len().min(after.len())..], Some("notes"), Some("read")).iter().filter(|c| have.iter().any(|i| c.payload.to_string().contains(&format!("filler_{i}.txt")))).count();
    let body = rig.read("report.md").unwrap_or_default();
    let listed = (0..N).filter(|i| body.contains(&format!("filler_{i}.txt"))).count();
    println!(
        "     reads before={reads_before} after={reads_after} re-reads of already-read={rereads}  listed={listed}/{N}  post-reboot view={} rows ok={}",
        view_ids.len(),
        fantastic_e2e::value::py_bool(view_ok)
    );
    let checks = vec![
        check("the reboot produced a view over the surviving store", view_ok),
        check(format!("the report lists all files ({listed}/{N})"), listed == N),
        check(format!("no re-reads of files it already had ({rereads})"), rereads == 0),
        check(format!("reads after reboot ≈ the files it lacked ({reads_after})"), reads_after <= (N - have.len()) as i64 + 1),
    ];
    Ok(verdict_of(&checks, "rebooted on the same store; continued without re-reading", "a reboot_continuity check failed"))
}
