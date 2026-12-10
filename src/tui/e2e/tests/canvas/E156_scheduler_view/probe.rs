//! E156 scheduler_view — the canvas scheduler view over a real `scheduler.tools` (#507).
//!
//! Why whole product: the canvas draws the scheduler bundle's renderer in a real browser over the binary's own seeded scheduler.
//!
//! The fantastic binary's own scheduler, seeded under the canvas; its frame draws the
//! scheduler bundle's renderer, which shows an empty schedule. The verbs are unit tests of
//! fantastic-scheduler.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::host_view::{lines, shown, until_line};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "scheduler_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const SCHED: &str = "e156_sched";
const VIEW: &str = "scheduler";
const CANVAS: &str = "canvas_root";

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let placed = rig.rects(CANVAS).await?.get(SCHED).cloned().unwrap_or(Value::Null);
    info.insert("placed".into(), placed.clone());
    r.set("0b it is placed; the view shows no jobs", placed.get("w").is_some() && until_line(pg, VIEW, |t| t == "nothing scheduled", 30.0).await?);
    shown(info, "view_rows", &lines(pg, VIEW).await?);
    let errs = page_errors(&pg.logs());
    r.set("5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    // the scheduler: a seeded child of the canvas, placed by its x/y/w/h
    let sch = json!({"id": SCHED, "handler_module": "scheduler.tools", "x": 40, "y": 40, "w": 640, "h": 360});
    rig.init(&[sch], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
