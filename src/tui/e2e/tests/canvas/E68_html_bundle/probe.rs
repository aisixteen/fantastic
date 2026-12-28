//! E68 html_bundle — HOST of the Popup group (#925): the cells a double-click places, ONE launch
//! for every case its `test.yaml` lists under `cases:`, each case reset by calls (never a host
//! restart), each its own pass or fail.
//!
//! Why whole product: real double-clicks in a real browser open the popup and place cells on a real host.
//!
//! * E68 (`case.rs`): a panel placed from the popup is drawn by its starter's renderer;
//! * E61 (`../E61_canvas_cells/case.rs`): a bare canvas, a fake coding agent and a file tree
//!   from the double-click, a peer canvas of its own, a page bundle on it, `--headless canvas`
//!   refused. Its card is seeded on the peer with a host restart (owner decision 4): the cases
//!   that restart the host are the group's last;
//! * E62 (`../E62_mcp_server/case.rs`): an MCP server added from the popup's `mcp connector` tile,
//!   its key written as records with the host stopped, its view and a tool through it. LAST.
//!
//! THE LAUNCH: a debug CLI (E61 reads the page hook), a fresh project and home, E61's fake
//! `claude` first on PATH and a HOME with no profile ([`e61::prepare`]), then init (garage
//! hidden, no tree cell), view spatial.
//! THE RESET between cases: the main canvas's children the last case made are deleted (the page
//! picked their ids, so by the children before and after it, owner decision 2); a case that is
//! not the last closes its page with the page's storage cleared ([`clear_page`]), so the next case
//! opens a fresh page. Every check is named `<case id>: <its name>`; a case that errs or runs over
//! its budget fails the group with its note.
//!
//! [`clear_page`]: fantastic_e2e::browser::reset::clear_page

#[path = "case.rs"]
mod e68;
#[path = "../E61_canvas_cells/case.rs"]
mod e61;
#[path = "../E62_mcp_server/case.rs"]
mod e62;

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset::{children, delete_new};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const PROBE: Probe = Probe { id: "html_bundle", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The main canvas: it holds the cells the cases place.
const ROOT: &str = "canvas_root";
/// The group's one launch state: the debug CLI, the fake on PATH, a bare canvas.
const POPUP: &str = "popup";

/// Every case of the group, in its order, each with its budget: E68's own `limits.seconds`; E61's
/// old 20 s guarded each wait (kept as its `SECS`), its whole run took about 3 min with its build;
/// E62's old 20 s guards each of its waits too (its `SECS`), with a stop and a start of the host.
fn all_cases() -> Vec<Case> {
    vec![Case::new("E68", POPUP, 150.0), Case::new("E61", POPUP, 150.0), Case::new("E62", POPUP, 150.0)]
}

/// The group's world: the host, the checks and notes every case writes, and what the reset needs.
pub struct World {
    rig: Rig,
    r: Checks,
    info: Map<String, Value>,
    /// E61's fake coding agent, first on the host's PATH.
    fake: PathBuf,
    /// The main canvas's children before the running case: the next reset deletes the others.
    before: Option<BTreeSet<String>>,
}

/// The host's test dir, for the launch.
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// The world when its cases are done: the probe finishes on it.
static DONE: Mutex<Option<World>> = Mutex::new(None);

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new(dir, false)?;
        rig.page_hook = true;
        rig.build(&[], None).await?;
        rig.make_home()?;
        let fake = e61::prepare(&rig)?;
        if let Err(e) = rig.init(&[], &[], false).await {
            rig.stop().await;
            return Err(e);
        }
        Ok(World {
            rig,
            r: Checks::new(),
            info: Map::new(),
            fake,
            before: None,
        })
    })
}

fn reset<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        if let Some(before) = w.before.take() {
            // the cells the last case placed (their ids the page picked): newest first
            let gone = delete_new(&w.rig, ROOT, ROOT, &before).await?;
            if !gone.is_empty() {
                w.info.insert(format!("{}: the reset deleted", c.id), json!(gone));
            }
        }
        w.before = Some(children(&w.rig, ROOT).await?);
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        match c.id.as_str() {
            "E68" => e68::case(w).await,
            "E61" => e61::case(w).await,
            "E62" => e62::case(w).await,
            other => Err(format!("{other}: no such case in this group").into()),
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        *DONE.lock().map_err(|_| "a poisoned lock")? = Some(w);
        Ok(())
    })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let _ = DIR.set(ctx.dir.clone());
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(ctx.dir.join("test.yaml"))?)?;
    let listed: Vec<String> = spec["cases"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let cases = group::pick(&all_cases(), &listed)?;
    let outcomes = group::run(&cases, launch, reset, play, end).await;
    let done = DONE.lock().map_err(|_| "a poisoned lock")?.take();
    let Some(World { mut rig, r, info, .. }) = done else {
        // the launch failed: no host came up, as a failed launch was before
        return Err(group::verdict(&outcomes).1.into());
    };
    let failed: Vec<&str> = outcomes.iter().filter(|o| !o.ok).map(|o| o.note.as_str()).collect();
    let ok = r.all() && failed.is_empty();
    let mut note = r.note_count();
    for f in failed {
        note.push('\n');
        note.push_str(f);
    }
    r.record(&mut rig, info, 4000);
    Ok(rig.finish(ok, &note))
}
