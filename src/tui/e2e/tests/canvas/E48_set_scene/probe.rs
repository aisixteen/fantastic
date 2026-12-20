//! E48 set_scene — the background singleton (a GL scene behind the cells): an AI picks a stock
//! background by name on the background agent (#845).
//!
//! Why whole product: the background's scene runs in a real browser and its console logs and the background agent's record are read.

use fantastic_e2e::browser::rig::{ask_seeded, Rig, DEFAULT_SIZE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "set_scene", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The background agent (the blueprint's id), and the stock background the AI is asked for.
const BACKGROUND: &str = "background";
const ASKED: &str = "moire-lagoon";

async fn drive(rig: &mut Rig) -> Result<(String, Vec<String>, Value)> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask_seeded(&rp, "Make the canvas background the Moire scene in its Lagoon colours.", total, quiet).await?;
    // NO EVENT: the scene script marks nothing when it has finished logging; the settled page is the stand-in
    rp.settled().await?;
    let logs = rp.logs();
    // the background agent's reflect, read while the host runs: the name its record picks
    let state = rig.page_call("canvas_root", BACKGROUND, json!({"type": "reflect"})).await?;
    rig.close_page(rp).await?;
    Ok((said, logs, state))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    rig.make_home()?;
    // the AI's line to pick the background (the canvas holds its cap)
    rig.init_with_chat((250, 300), &json!({BACKGROUND: {"update": [BACKGROUND]}}), &[], &[]).await?;
    // the background agent is delete-locked: the AI's pick must leave the lock on
    rig.stop().await;
    rig.patch_host_agent(BACKGROUND, &json!({"delete_lock": true}))?;
    rig.start().await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (said, logs, state) = res?;
    // the lock is the background agent's own record
    let bg = rig.host_record(BACKGROUND).unwrap_or_else(|| json!({}));
    let picked = state[BACKGROUND].as_str().unwrap_or("").to_string();
    let syntax: Vec<&String> = logs.iter().filter(|e| e.contains("SyntaxError") || e.contains("ReferenceError")).collect();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("background".into(), json!(picked));
    rig.summary.insert("errors".into(), json!(syntax));
    println!(
        "background: {picked:?} · still locked: {}",
        match &bg["delete_lock"] {
            Value::Null => "None".to_string(),
            Value::Bool(b) => py_bool(*b).to_string(),
            o => o.to_string(),
        }
    );
    let ok = picked == ASKED && syntax.is_empty() && bg["delete_lock"] == Value::Bool(true);
    Ok(rig.finish(ok, &format!("background {picked:?} picked (asked {ASKED}), no script error, still delete-locked: {}", py_bool(ok))))
}
