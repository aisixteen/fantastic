//! E50 remember — a dialog survives a closed cell and a host restart, and is reopened to recall.
//!
//! Why whole product: a dialog survives a closed cell and a host restart and is reopened on the canvas in a real browser.

use fantastic_e2e::browser::rig::{answer, open_chat, say, wait_quiet, Rig, DEFAULT_SIZE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "remember", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn first(rig: &mut Rig) -> Result<String> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    let ai = open_chat(rig, &rp, 250, 300).await?;
    say(&rp, "Remember this: my build code is ZEBRA-42. Just say OK.", 0).await?;
    wait_quiet(&rp, rig.limits["total_seconds"].as_f64().unwrap_or(0.0), rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0), 0).await?;
    rig.close_page(rp).await?;
    Ok(ai)
}

async fn second(rig: &mut Rig, ai: &str) -> Result<String> {
    let rp = rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
    // the dialog's agent lives on; the canvas reopens it (`reopen`, placed by its `meta`)
    let placed = rig
        .web_call("canvas_root", "canvas_root", json!({"type": "reopen", "id": ai, "meta": {"x": 900, "y": 150, "w": 440, "h": 520}}))
        .await?;
    if placed.get("id").is_none() {
        return Err(format!("the dialog was not reopened: {placed}").into());
    }
    rp.until("[...document.querySelectorAll('.agent-frame .frame-body')].some(b=>b.shadowRoot && b.shadowRoot.getElementById('dialog'))", 20.0).await?;
    // NO EVENT: the reopened dialog's renderer mounts with no mark
    tokio::time::sleep(Duration::from_secs(2)).await;
    say(&rp, "What is my build code?", 0).await?;
    wait_quiet(&rp, rig.limits["total_seconds"].as_f64().unwrap_or(0.0), rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0), 0).await?;
    let said = answer(&rp, 0).await?;
    rig.close_page(rp).await?;
    Ok(said)
}

async fn both(rig: &mut Rig) -> Result<String> {
    let ai = first(rig).await?;
    rig.stop().await;
    rig.start().await?;
    second(rig, &ai).await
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

    let res = both(&mut rig).await;
    rig.stop().await;
    let said = res?;
    rig.summary.insert("answer".into(), json!(said));
    println!("recalled: {:?}", said.chars().take(300).collect::<String>());
    let ok = said.contains("ZEBRA-42");
    Ok(rig.finish(ok, &format!("recalled after restart + reopen: {}", py_bool(ok))))
}
