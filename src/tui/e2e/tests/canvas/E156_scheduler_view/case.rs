//! E156 scheduler_view — the canvas scheduler view over a real `scheduler.tools` (#507): a case
//! of E155's Renderers group (#925).
//!
//! Why whole product: the canvas draws the scheduler bundle's renderer in a real browser over the binary's own seeded scheduler.
//!
//! The fantastic binary's own scheduler, seeded under the canvas at the group's launch
//! ([`seed`]); its frame draws the scheduler bundle's renderer, which shows an empty schedule.
//! The verbs are unit tests of fantastic-scheduler.
//!
//! r1 to r3 (#1251): the view's model reads the schedules again by itself. A schedule added from
//! outside the page is drawn live; one added while the page's socket is down is drawn once the
//! socket is back; one whose event the page never got is drawn when the page is told events were
//! dropped; one added while the cell is closed is drawn when the cell is shown again
//! ([`resume::resumes`]). No schedule here ever fires: each runs once an hour.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::resume;
use fantastic_e2e::browser::host_view::{lines, shown, until_line};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const SCHED: &str = "e156_sched";
const VIEW: &str = "scheduler";
const CANVAS: &str = "canvas_root";

/// The scheduler: a seeded child of the canvas, placed by its x/y/w/h.
pub fn seed() -> Value {
    json!({"id": SCHED, "handler_module": "scheduler.tools", "x": 40, "y": 40, "w": 640, "h": 360})
}

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let placed = rig.rects(CANVAS).await?.get(SCHED).cloned().unwrap_or(Value::Null);
    info.insert("placed".into(), placed.clone());
    r.set("E156: 0b it is placed; the view shows no jobs", placed.get("w").is_some() && until_line(pg, VIEW, |t| t == "nothing scheduled", 30.0).await?);
    shown(info, "view_rows", &lines(pg, VIEW).await?);
    // r1 to r3: schedules added from outside the page; the view's head line counts them
    let found = resume::resumes(
        rig,
        pg,
        CANVAS,
        SCHED,
        |_| async move {
            let got = rig.cell_call(SCHED, json!({"type": "schedule", "target": SCHED, "payload": {"type": "list"}, "interval_seconds": 3600})).await?;
            match got.get("error") {
                Some(e) => Err(format!("{SCHED} schedule: {e}").into()),
                None => Ok(()),
            }
        },
        |n| async move { Ok(lines(pg, VIEW).await?.contains(&format!("JOBS · {n}"))) },
    )
    .await?;
    for (name, ok) in found.named("E156: r", "the scheduler view") {
        r.set(&name, ok);
    }
    shown(info, "view_rows_resumed", &lines(pg, VIEW).await?);
    let errs = page_errors(&pg.logs());
    r.set("E156: 5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

/// The case: the canvas page at 1200 x 800, the scheduler's frame the one shown.
/// The page closes with its storage cleared ([`reset::clear_page`]), for the next case.
pub async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}
