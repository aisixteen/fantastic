//! E48 set_scene — the background singleton, as dara's sunset / unified_vis's motif.
//!
//! Why whole product: the background singleton's fragment shader runs in a real browser and its console logs and the canvas's own state are read.

use fantastic_e2e::browser::rig::{ask, Rig, DEFAULT_SIZE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "set_scene", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn drive(rig: &mut Rig) -> Result<(String, Vec<String>, Value)> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let total = rig.limits["total_seconds"].as_f64().unwrap_or(0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let (_done, said) = ask(rig, &rp, 250, 300, "Make the canvas background a slow blue gradient.", total, quiet).await?;
    // NO EVENT: the scene's console logs arrive with no mark of the last one
    tokio::time::sleep(Duration::from_secs(2)).await;
    let logs = rp.logs();
    // the background is the canvas's own state, read while the host runs
    let state = rig.canvas_state("canvas_root").await?;
    rig.close_page(rp).await?;
    Ok((said, logs, state))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;
    rig.init(&[], &[], false).await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (said, logs, state) = res?;
    // the lock is the canvas agent's own record
    let bg = rig.host_record("canvas_root").unwrap_or_else(|| json!({}));
    let src = state["bg"]["source"].as_str().unwrap_or("").to_string();
    let syntax: Vec<&String> = logs.iter().filter(|e| e.contains("SyntaxError") || e.contains("ReferenceError")).collect();
    let n = src.chars().count();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("bg_source".into(), json!(src));
    rig.summary.insert("errors".into(), json!(syntax));
    println!(
        "bg_source ({n} chars): {:?} · still locked: {}",
        src.chars().take(300).collect::<String>(),
        match &bg["delete_lock"] {
            Value::Null => "None".to_string(),
            Value::Bool(b) => py_bool(*b).to_string(),
            o => o.to_string(),
        }
    );
    let ok = n > 0 && syntax.is_empty() && bg["delete_lock"] == Value::Bool(true);
    Ok(rig.finish(ok, &format!("background set ({n} chars), no script error, still delete-locked: {}", py_bool(ok))))
}
