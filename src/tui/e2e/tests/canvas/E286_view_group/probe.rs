//! E286 view_group — THE DOCKS GROUP (#925): E286, E287 and E69 on one launch.
//!
//! Why whole product: real pointer drags over real cells decide where a cell docks, and the
//! page's width decides how the same cells are laid out, in a real browser on a real host.
//!
//! The cases its `test.yaml` lists under `cases:`, in that order, on ONE host (a debug build
//! with the page hook; init: the garage hidden, no tree cell), each its own pass or fail:
//! * E286 (`case.rs` here): view groups by drags: tabs, a split, a tab click, a drag out, a reload;
//! * E287 (`../E287_column_dock/case.rs`): the column view as a dock;
//! * E69 (`../E69_column/case.rs`): the phone column against the desktop rects.
//!
//! Each case makes its cells by the page's `create` on the running host and plays the Chrome
//! runs of this folder's registry entry (all three were `layout`). THE RESET before each case,
//! through calls only: every child of the main canvas the launch did not hold is deleted (what
//! the last case made, by `create` or by a drop: E286's group agent goes too), and a page opened
//! only for it clears the origin's localStorage (the column trees E286 and E287 leave, the
//! remembered view), so each case opens a fresh page in the view it chooses. Every check name
//! starts with its case id; a case that errors or runs out of its budget fails the group, and
//! the next case still runs.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{split_place, Rig};
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Mutex;

#[path = "case.rs"]
mod e286;
#[path = "../E287_column_dock/case.rs"]
mod e287;
#[path = "../E69_column/case.rs"]
mod e69;

pub const PROBE: Probe = Probe {
    id: "view_group",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The canvas every case draws on.
const CANVAS: &str = "canvas_root";
/// The one launch state: the debug page hook, init.
const HOOK: &str = "hook";
/// The cases in `cases:` order, each with its budget: its old probe's `limits.seconds`.
const CASES: [(&str, f64); 3] = [("E286", 300.0), ("E287", 240.0), ("E69", 120.0)];
/// How much of the info the verdict prints: the three old probes' limits together.
const INFO_SHOWN: usize = 12_000;
/// The page a reset opens only to clear the browser's storage (the wide run's size).
const CLEAR_PAGE: (u32, u32) = (1400, 900);

/// THE GROUP'S WORLD: the host, the one set of checks and info every case writes to, the
/// registry entry whose runs every case plays, and the main canvas's children at launch.
struct World {
    rig: Rig,
    r: Checks,
    info: Map<String, Value>,
    /// The group's registry entry: the host folder's name.
    test: String,
    /// The main canvas's children the launch left: a reset deletes every other.
    launched: BTreeSet<String>,
    /// The browser's storage holds nothing a case left (no case has opened a page since the
    /// launch or the last clear).
    fresh: bool,
}

/// The world while the group's plain-fn steps do not hold it: before the launch, after a failed
/// launch, after the end.
static PARKED: Mutex<Option<World>> = Mutex::new(None);

fn park(w: World) {
    if let Ok(mut p) = PARKED.lock() {
        *p = Some(w);
    }
}

fn unpark() -> Result<World> {
    PARKED
        .lock()
        .map_err(|_| "a poisoned lock")?
        .take()
        .ok_or_else(|| "the group's world is not parked".into())
}

/// Make `rec` a child of the main canvas on the running host, as the page makes a cell: the
/// canvas's `create`, the record's geometry keys the cell's `meta`. A refusal is an error.
async fn create(rig: &Rig, rec: &Value) -> Result<()> {
    let (record, meta) = split_place(rec);
    let mut p = json!({"type": "create", "record": record});
    if let Some(m) = meta {
        p["meta"] = m;
    }
    let got = rig.page_call(CANVAS, CANVAS, p).await?;
    match got.get("error") {
        Some(e) => Err(format!("create {}: {e}", rec["id"]).into()),
        None => Ok(()),
    }
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let mut w = unpark()?;
        w.rig.page_hook = true;
        let up: Result<BTreeSet<String>> = async {
            w.rig.build(&[], None).await?;
            w.rig.make_home()?;
            w.rig.init(&[], &[], false).await?;
            reset::children(&w.rig, CANVAS).await
        }
        .await;
        match up {
            Ok(launched) => {
                w.launched = launched;
                Ok(w)
            }
            Err(e) => {
                w.rig.stop().await;
                park(w);
                Err(e)
            }
        }
    })
}

/// THE RESET before a case: the children of the main canvas the launch did not hold deleted;
/// once a case has opened its pages, a page opened only to clear the origin's localStorage
/// (the view chosen, the column tree, the dock tabs) and closed.
fn reset_case<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let gone = reset::delete_new(&w.rig, CANVAS, CANVAS, &w.launched).await?;
        w.info
            .insert(format!("{} reset deleted", c.id), json!(gone));
        if !w.fresh {
            let rp = w.rig.page(CLEAR_PAGE.0, CLEAR_PAGE.1, &[]).await?;
            reset::clear_page(&mut w.rig, rp).await?;
            w.fresh = true;
        }
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        w.fresh = false;
        match c.id.as_str() {
            "E286" => e286::case(w).await,
            "E287" => e287::case(w).await,
            "E69" => e69::case(w).await,
            other => Err(format!("{other}: no such case in this group").into()),
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        park(w);
        Ok(())
    })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let test = ctx
        .dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    park(World {
        rig: Rig::new(&ctx.dir, false)?,
        r: Checks::new(),
        info: Map::new(),
        test,
        launched: BTreeSet::new(),
        fresh: true,
    });
    let cases: Vec<Case> = CASES
        .iter()
        .map(|(id, secs)| Case::new(id, HOOK, *secs))
        .collect();
    let outcomes = group::run(&cases, launch, reset_case, play, end).await;
    let mut w = unpark()?;
    for o in &outcomes {
        w.info.insert(format!("{} case", o.id), json!(o.note));
    }
    // the checks every case set, and every case that did not run to its end
    let (ran, cases_note) = group::verdict(&outcomes);
    w.r.record(&mut w.rig, std::mem::take(&mut w.info), INFO_SHOWN);
    let note = if ran {
        w.r.note_count()
    } else {
        format!("{} · {}", w.r.note_count(), cases_note.replace('\n', " · "))
    };
    Ok(w.rig.finish(ran && w.r.all(), &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cases_run_in_the_order_test_yaml_lists_them() {
        let spec: Value =
            serde_yaml::from_str(include_str!("test.yaml")).expect("test.yaml parses");
        let listed: Vec<&str> = spec["cases"]
            .as_array()
            .expect("test.yaml lists cases")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let ids: Vec<&str> = CASES.iter().map(|(id, _)| *id).collect();
        assert_eq!(listed, ids);
    }
}
