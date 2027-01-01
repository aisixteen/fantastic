//! E353 page_details — the HOST of a group (#925) of its own, whose cases are small promises of the
//! canvas page (#351), each its own pass or fail.
//!
//! Why whole product: each case reads what a real browser drew over the packaged host after something only the
//! whole page does (a page opened again, an event of the kernel, a file the page links), through the
//! semantic driver (`case.rs` says what, per case).
//!
//! The launch: one host on a fresh project, one stub vLLM model, and every case's chat seeded as a record.
//! The cases are the `cases:` of its `test.yaml`, in that order, each under its own budget. Between
//! two cases the reset goes through calls: what the last case made on the canvas goes, every
//! cell but the case's own is hidden (the chats share a rect), and each case closes its page with
//! the origin's storage cleared ([`reset::clear_page`]).

#[path = "case.rs"]
mod e353;

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const PROBE: Probe = Probe {
    id: "page_details",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The group's one launch state: the host with every case's chat seeded, and the stub.
const LAUNCH: &str = "page";
/// The cases of this group, each with its budget in seconds.
const CASES: [(&str, f64); 8] = [
    ("E353_newest", 150.0),
    ("E353_finished", 90.0),
    ("E353_steady", 120.0),
    ("E353_goes_on", 90.0),
    ("E353_icon", 60.0),
    ("E353_hidden", 60.0),
    ("E353_folders", 120.0),
    ("E353_opens", 120.0),
];

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// What the launch leaves once it ends (or fails): its rig, the host stopped, with the checks and
/// the notes of every case; the verdict is written on it.
static LEFT: Mutex<Option<(Rig, Checks, Map<String, Value>)>> = Mutex::new(None);

/// ONE LAUNCH FOR THE GROUP: the host, the stub, and what each case writes.
struct World {
    rig: Rig,
    stub: Mock,
    /// The canvas's children right after the launch: anything else a case made.
    launched: BTreeSet<String>,
    r: Checks,
    info: Map<String, Value>,
}

/// The build, the stub, every case's chat seeded at once, and the canvas's children then.
async fn up(rig: &mut Rig) -> Result<(Mock, BTreeSet<String>)> {
    rig.build(&["vllm"], None).await?;
    let stub = Mock::vllm("stub").await?;
    rig.make_home()?;
    let (cells, agents) = e353::seeds(&stub.url());
    // a case reads the list beside the canvas
    rig.lists = true;
    rig.init(&cells, &agents, false).await?;
    let launched = reset::children(rig, CANVAS).await?;
    Ok((stub, launched))
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new(dir, false)?;
        match up(&mut rig).await {
            Ok((stub, launched)) => Ok(World {
                rig,
                stub,
                launched,
                r: Checks::default(),
                info: Map::new(),
            }),
            Err(e) => {
                rig.stop().await;
                *LEFT.lock().map_err(|_| "a poisoned lock")? =
                    Some((rig, Checks::default(), Map::new()));
                Err(e)
            }
        }
    })
}

fn reset<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        reset::delete_new(&w.rig, CANVAS, CANVAS, &w.launched).await?;
        reset::hide_except(&w.rig, CANVAS, e353::shown(&c.id)).await
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move { e353::case(&c.id, &mut w.rig, &w.stub, &mut w.r, &mut w.info).await })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        let wrote = w.stub.write_requests(&w.rig.art.join("stub"));
        w.stub.stop();
        *LEFT.lock().map_err(|_| "a poisoned lock")? = Some((w.rig, w.r, w.info));
        wrote
    })
}

/// The cases the `cases:` of `dir`'s `test.yaml` lists, in that order, each with its budget; an
/// id that is not a case of this group is that case's failure.
fn cases(dir: &Path) -> Result<(Vec<Case>, Vec<group::Outcome>)> {
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(dir.join("test.yaml"))?)?;
    let listed: Vec<&str> = spec
        .get("cases")
        .and_then(Value::as_array)
        .map(|v| v.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let (mut run, mut out) = (Vec::new(), Vec::new());
    for id in listed {
        match CASES.iter().find(|(c, _)| *c == id) {
            Some((_, secs)) => run.push(Case::new(id, LAUNCH, *secs)),
            None => out.push(group::Outcome {
                id: id.to_string(),
                ok: false,
                note: format!("{id}: `cases:` names no case of this group"),
            }),
        }
    }
    Ok((run, out))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let _ = DIR.set(ctx.dir.clone());
    let (run, mut outcomes) = cases(&ctx.dir)?;
    outcomes.extend(group::run(&run, launch, reset, play, end).await);
    if outcomes.is_empty() {
        return Err("the group ran no case: its test.yaml lists none under `cases:`".into());
    }
    let left = LEFT.lock().map_err(|_| "a poisoned lock")?.take();
    let (mut rig, mut r, mut info) = match left {
        Some(l) => l,
        None => (Rig::new(&ctx.dir, false)?, Checks::default(), Map::new()),
    };
    // a case that ended in an error or over its budget fails as itself, its note the check
    for o in &outcomes {
        info.insert(o.id.clone(), json!(o.note));
        if !o.ok {
            r.set(&o.note, false);
        }
    }
    Ok(r.finish(&mut rig, info, 12000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_yaml_lists_the_cases_in_their_order() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../src/tui/e2e/tests/canvas/E353_page_details");
        let (run, unknown) = cases(&dir).expect("its test.yaml");
        assert!(unknown.is_empty(), "{unknown:?}");
        let listed: Vec<&str> = run.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(listed, CASES.map(|c| c.0));
    }
}
