//! E42 lay_out — move cells spatially: slides into one row, in order.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E42_lay_out`.

use fantastic_e2e::browser::rig::{ask, html_cell, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{py_bool};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::json;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "lay_out", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn drive(rig: &mut Rig) -> Result<(bool, String)> {
    let rp = rig.page(1800, 1000, &[]).await?;
    let total = rig.budget(rig.limits["total_seconds"].as_f64().unwrap_or(0.0), 0.0);
    let quiet = rig.limits["quiet_seconds"].as_f64().unwrap_or(0.0);
    let r = ask(rig, &rp, 250, 300, "Put the six slides in one row, in order, left to right.", total, quiet).await?;
    tokio::time::sleep(Duration::from_secs(2)).await; // the loader flushes
    rig.close_page(rp).await?;
    Ok(r)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, true)?;
    if let Some(why) = rig.plug_or_refusal()? {
        return Ok(rig.finish(false, &why));
    }
    rig.build(&[], None).await?;
    let record = rig.plug_record();
    rig.make_home(Some(&record), "plug")?;

    let spots = [(1300, 600), (760, 120), (1120, 380), (820, 700), (1500, 200), (980, 520)];
    let order = [4, 1, 6, 2, 5, 3];
    let cells: Vec<_> =
        order.iter().zip(spots).map(|(n, (x, y))| html_cell(&format!("s{n}"), &format!("Slide {n}"), x, y, &format!("<h1>Slide {n}</h1>"), 260, 180)).collect();
    rig.init(&cells, &[], false).await?;

    let res = drive(&mut rig).await;
    rig.stop().await;
    let (_done, said) = res?;
    let rects = rig.rects("canvas");
    let at = |id: &str, k: &str| rects.get(id).and_then(|r| r[k].as_f64()).unwrap_or(0.0);
    let pos: Vec<(String, (f64, f64))> =
        rig.cells().iter().filter_map(|c| c["id"].as_str()).filter(|id| id.starts_with('s')).map(|id| (id.to_string(), (at(id, "x"), at(id, "y")))).collect();
    let get = |n: usize| pos.iter().find(|(id, _)| *id == format!("s{n}")).map_or((0.0, 0.0), |(_, p)| *p);
    let xs: Vec<f64> = (1..=6).map(|n| get(n).0).collect();
    let ys: Vec<f64> = (1..=6).map(|n| get(n).1).collect();
    let in_order = xs.windows(2).all(|w| w[0] < w[1]);
    let spread = ys.iter().cloned().fold(f64::MIN, f64::max) - ys.iter().cloned().fold(f64::MAX, f64::min);
    let one_row = spread <= 180.0;
    let shown: serde_json::Map<String, serde_json::Value> = pos.iter().map(|(id, (x, y))| (id.clone(), json!([x, y]))).collect();
    rig.summary.insert("answer".into(), json!(said));
    rig.summary.insert("positions".into(), json!(shown));
    println!("positions after: {}", serde_json::Value::Object(shown));
    Ok(rig.finish(in_order && one_row, &format!("x strictly increasing 1..6: {} · one row (dy {}): {}", py_bool(in_order), spread, py_bool(one_row))))
}

