//! E156 scheduler_view — the canvas scheduler view over a real `scheduler.tools` (#507).
//!
//! Create, schedule, tick, unschedule on the fantastic binary's own scheduler; the view
//! lists the job and its last result, and a fire reaches it through `schedule_fired`.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::host_view::{lines, refresh, shown, until_line};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "scheduler_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const TGT: &str = "e156_tgt";
const SCHED: &str = "e156_sched";
const VIEW: &str = "scheduler";
const CANVAS: &str = "canvas_root";

/// The row that lists a job: its id, target and verb, the interval, and its run count.
fn lists_job(t: &str, sid: &str, runs: u32, with_interval: bool) -> bool {
    let head = format!("{sid}  ");
    if with_interval {
        t.starts_with(&format!("{sid}  {TGT} · reflect  every 3600s")) && t.contains(&format!("runs {runs}"))
    } else {
        t.starts_with(&head) && t.contains(&format!("runs {runs}"))
    }
}

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let placed = rig.rects(CANVAS).await?.get(SCHED).cloned().unwrap_or(Value::Null);
    info.insert("placed".into(), placed.clone());
    r.set("0b it is placed; the view shows no jobs", placed.get("w").is_some() && until_line(pg, VIEW, |t| t == "nothing scheduled", 30.0).await?);
    let made = rig.op(SCHED, json!({"type": "schedule", "target": TGT, "payload": {"type": "reflect"}, "interval_seconds": 3600})).await;
    let sid = made["schedule_id"].as_str().unwrap_or("").to_string();
    info.insert("schedule".into(), made);
    r.set("1a schedule answers a schedule_id", !sid.is_empty());
    refresh(pg, VIEW).await?;
    r.set("1b the view lists the job", until_line(pg, VIEW, |t| lists_job(t, &sid, 0, true), 20.0).await?);
    r.set("1c and no run yet", until_line(pg, VIEW, |t| t == "last: no runs yet", 5.0).await?);
    let tick = rig.op(SCHED, json!({"type": "tick_now", "schedule_id": sid})).await;
    info.insert("tick".into(), tick.clone());
    r.set("2 tick_now fires it with no error", tick["fired"] == json!(true) && !fantastic_e2e::value::truthy(&tick["error"]));
    r.set("3a the view shows the run with no click", until_line(pg, VIEW, |t| lists_job(t, &sid, 1, false), 30.0).await?);
    r.set("3b and its last result", until_line(pg, VIEW, |t| t.starts_with("last: ok"), 10.0).await?);
    let gone = rig.op(SCHED, json!({"type": "unschedule", "schedule_id": sid})).await;
    r.set("4a unschedule answers without error", gone.get("error").is_none());
    refresh(pg, VIEW).await?;
    r.set("4b the view shows nothing scheduled", until_line(pg, VIEW, |t| t == "nothing scheduled", 20.0).await?);
    shown(info, "view_rows", &lines(pg, VIEW).await?);
    let errs = page_errors(&pg.logs());
    r.set("5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // the scheduler: a child of the canvas, placed by its `meta`; its target: the scheduler's own
    // child, which it reaches by position (no grant fields)
    let sch = rig
        .op("kernel", json!({"type": "create_agent", "parent_id": CANVAS, "id": SCHED, "handler_module": "scheduler.tools", "meta": {"x": 40, "y": 40, "w": 640, "h": 360}}))
        .await;
    let tgt = rig.op("kernel", json!({"type": "create_agent", "parent_id": SCHED, "id": TGT, "handler_module": "ram_store.tools"})).await;
    info.insert("made".into(), json!([tgt.get("error"), sch.get("error")]));
    r.set("0a both agents are made", tgt.get("error").is_none() && sch.get("error").is_none());
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_row_names_its_runs() {
        let row = format!("s1  {TGT} · reflect  every 3600s  runs 0");
        assert!(lists_job(&row, "s1", 0, true));
        assert!(!lists_job(&row, "s1", 1, true));
        assert!(lists_job("s1  x  runs 1", "s1", 1, false));
    }
}
