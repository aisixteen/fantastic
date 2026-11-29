//! E52 hydrate_scale — the dara-sized load regression (55 s → 5 s), at 300 cells.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E52_hydrate_scale`.

use fantastic_e2e::browser::rig::{html_cell, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;
use std::time::Instant;

pub const PROBE: Probe = Probe { id: "hydrate_scale", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn drive(rig: &mut Rig) -> Result<(bool, f64, serde_json::Value)> {
    let render = rig.limits["render_seconds"].as_f64().unwrap_or(0.0);
    let rp = rig.page(1900, 1100, &[]).await?;
    let t0 = Instant::now();
    let ok = rp.until("document.querySelectorAll('.agent-frame').length >= 300", render).await?;
    let secs = t0.elapsed().as_secs_f64();
    let n = rp.js("document.querySelectorAll('.agent-frame').length").await?;
    rig.close_page(rp).await?;
    Ok((ok, secs, n))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let cells: Vec<_> =
        (0..300_i64).map(|n| html_cell(&format!("c{n}"), &format!("Cell {n}"), 700 + 120 * (n % 20), 40 + 90 * (n / 20), &format!("<p>{n}</p>"), 110, 80)).collect();
    rig.init(&cells, &[], false).await?;
    let res = drive(&mut rig).await;
    rig.stop().await;
    let (ok, secs, n) = res?;
    rig.summary.insert("frames".into(), n.clone());
    rig.summary.insert("seconds".into(), json!((secs * 10.0).round() / 10.0));
    let bound = rig.limits["render_seconds"].clone();
    Ok(rig.finish(ok, &format!("{n} frames in {secs:.1} s (bound {bound} s)")))
}
