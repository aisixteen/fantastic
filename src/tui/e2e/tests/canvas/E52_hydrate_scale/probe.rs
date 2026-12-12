//! E52 hydrate_scale — the dara-sized load regression (55 s → 5 s), at 300 cells.
//!
//! Why whole product: the time is measured until 300 frames are drawn in a real browser page against the built host, with the canvas auto-placing the cells at boot; no unit sees the page render.

use fantastic_e2e::browser::rig::{Rig, FOLDER};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Instant;

pub const PROBE: Probe = Probe { id: "hydrate_scale", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// Cell `n`: a file view agent (`file_bridge view: file`) on `cells/c<n>.txt`, a child of
/// the canvas with no place yet (the canvas places it at boot).
fn cell(n: i64) -> Value {
    json!({"id": format!("c{n}"), "handler_module": "file_bridge.tools", "display_name": format!("Cell {n}"), "view": "file",
           "bridge": "files", "path": format!("cells/c{n}.txt"), "can": {"files": {"call": ["read", "watch_path", "unwatch_path"]}}})
}

async fn drive(rig: &mut Rig) -> Result<(bool, f64, serde_json::Value)> {
    let render = rig.limits["render_seconds"].as_f64().unwrap_or(0.0);
    let rp = rig.page(1900, 1100, &[]).await?;
    let t0 = Instant::now();
    let ui = Ui::new(&rp);
    let ok = ui.until(render, || async { Ok(ui.canvas().cells().await?.len() >= 300) }).await?;
    let secs = t0.elapsed().as_secs_f64();
    let n = json!(ui.canvas().cells().await?.len());
    rig.close_page(rp).await?;
    Ok((ok, secs, n))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    // 300 children on disk in one batch before the boot: the canvas auto-places them
    std::fs::create_dir_all(rig.proj.join("cells"))?;
    let mut seeds = Vec::new();
    for n in 0..300_i64 {
        std::fs::write(rig.proj.join("cells").join(format!("c{n}.txt")), n.to_string())?;
        seeds.push((FOLDER.to_string(), cell(n)));
    }
    rig.init(&[], &seeds, false).await?;
    let res = drive(&mut rig).await;
    rig.stop().await;
    let (ok, secs, n) = res?;
    rig.summary.insert("frames".into(), n.clone());
    rig.summary.insert("seconds".into(), json!((secs * 10.0).round() / 10.0));
    let bound = rig.limits["render_seconds"].clone();
    Ok(rig.finish(ok, &format!("{n} frames in {secs:.1} s (bound {bound} s)")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_an_unplaced_file_view() {
        let c = cell(7);
        assert_eq!((c["id"].as_str(), c["path"].as_str(), c["view"].as_str()), (Some("c7"), Some("cells/c7.txt"), Some("file")));
        assert!(c.get("x").is_none() && c.get("meta").is_none());
    }
}
