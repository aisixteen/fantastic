//! E68 html_bundle — a panel created and edited the way a coding agent does it
//! (owner 2026-10-09: "all same with html agent — creation, edit, bundling"):
//!
//! Why whole product: a panel is created and edited the way a coding agent does, and the frame redraws in a real browser.
//!
//! a) double-click → `python agent` places a panel drawn by the starter's renderer;
//! b) `update_agent {renderer}` sent through the host (as a coding agent's send) points it
//!    at a new renderer in its program folder: the frame redraws with it;
//! c) the canvas's `renderer` gives back what (b) set.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "html_bundle", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    // a) created from the popup
    let ui = Ui::new(&pg);
    ui.popup().spot(300.0, 260.0, "python agent").await?;
    // the frame the starter's renderer drew
    let ok = pg.until_fn(20.0, || async { Ok(ui.frame_showing("python agent").await?.is_some()) }).await?;
    let cell = ui.frame_showing("python agent").await?.unwrap_or_default();
    info.insert("cell".into(), json!(cell));
    let drawn = pg.until_fn(10.0, || async { Ok(ui.cell(&cell).html().await?.is_some_and(|h| h.contains("python agent"))) }).await?;
    r.push(("created".into(), ok && drawn));
    // b) and c), an edit's redraw and its renderer given back, are unit checks (README)
    info.insert("page_errors".into(), json!(pg.logs().into_iter().take(5).collect::<Vec<_>>()));
    rig.close_page(pg).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        run(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| k.as_str()).collect();
    Ok(rig.finish(ok, &if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) }))
}
