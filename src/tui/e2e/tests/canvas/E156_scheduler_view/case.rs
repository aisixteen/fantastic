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
//!
//! c1 to c3 (team #447): a job's controls, pressed in the page. Pause marks the row PAUSED,
//! Resume clears it, Delete asks in the row and only its Yes removes the job; the scheduler's
//! own `list` agrees each time.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::resume;
use fantastic_e2e::browser::host_view::{lines, press, shown, until_line};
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

/// The scheduler's own `list`: its schedules.
async fn listed(rig: &Rig) -> Result<Vec<Value>> {
    let got = rig.cell_call(SCHED, json!({"type": "list"})).await?;
    Ok(got["schedules"].as_array().cloned().unwrap_or_default())
}

/// How many of the scheduler's schedules are paused.
async fn paused(rig: &Rig) -> Result<usize> {
    Ok(listed(rig).await?.iter().filter(|s| s["paused"] == true).count())
}

/// c1 to c3: the first job's Pause, Resume and Delete, pressed in the page.
async fn controls(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let before = listed(rig).await?.len();
    let has = |part: &'static str| move |t: &str| t.contains(part);
    let pressed = press(pg, VIEW, ".act-pause").await?;
    let marked = until_line(pg, VIEW, has("PAUSED"), 20.0).await?;
    r.set("E156: c1 Pause marks the job PAUSED and the scheduler lists it paused", pressed && marked && paused(rig).await? == 1);
    shown(info, "view_rows_paused", &lines(pg, VIEW).await?);
    let pressed = press(pg, VIEW, ".act-resume").await?;
    let mut cleared = false;
    for _ in 0..100 {
        if !lines(pg, VIEW).await?.iter().any(|t| t.contains("PAUSED")) {
            cleared = true;
            break;
        }
        // NO EVENT: CDP has no event for a row of a view; it is read on this grain
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    r.set("E156: c2 Resume clears PAUSED and the scheduler lists none paused", pressed && cleared && paused(rig).await? == 0);
    let pressed = press(pg, VIEW, ".act-delete").await?;
    let asked = until_line(pg, VIEW, has("Delete this schedule?"), 20.0).await?;
    let kept = listed(rig).await?.len() == before;
    let yes = press(pg, VIEW, ".act-yes").await?;
    let left = format!("JOBS · {}", before.saturating_sub(1));
    let gone = until_line(pg, VIEW, |t| t == left, 20.0).await?;
    r.set(
        "E156: c3 Delete asks in the row, removes nothing until Yes, then the job is gone",
        before > 0 && pressed && asked && kept && yes && gone && listed(rig).await?.len() + 1 == before,
    );
    shown(info, "view_rows_deleted", &lines(pg, VIEW).await?);
    Ok(())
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
    controls(rig, pg, r, info).await?;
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
