//! E158 sidebar_render — THE TREE GROUP (#925): the agents list (E158), the live file tree and
//! previewer (E89) and the drags from the file tree (E90) on ONE host, each case reset by calls.
//!
//! Why whole product: a real browser drives the real page on a real host: the agents list, the
//! file tree and its previews, and drags onto the canvas, read through the semantic driver.
//!
//! The cases its `test.yaml` lists under `cases:` run in that order ([`group::run`]), each its own
//! pass or fail under its own budget (its old test's `limits.seconds`); each check is named for its
//! case (`E89: 1 the tree lists …`). A case's body is its folder's `case.rs`.
//!
//! THE LAUNCH (one for the group): a debug CLI with the vLLM feature (the page hook), the parity
//! OpenAI chat stub, and what E158 needs at boot that no page call makes ([`e158::launch`]): its
//! tree cell with its lines, `files` placed in the canvas, the chats A and B with their lines on
//! the stub, the exec agent A starts a job on. Each case writes its own project files at its start
//! (`docs/a.md` differs between them) and makes its cells by the page's `create`.
//!
//! THE RESET before each case but the first: what the last case made by `create` and is still
//! there, then every other new child of the canvas (a drop, a row's open button: ids the page
//! picks), deleted; the lists' watches let go ([`let_go`]); E158's seeds hidden for the other cases
//! (they would overlap their cells, and a hidden cell draws no frame or column). Each case's last
//! page clears the page's storage as it closes. E158 runs first, on the launch as it is.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{split_place, Rig, TREE_CELL};
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::mocks::Mock;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[path = "case.rs"]
mod e158;
#[path = "../E89_file_tree/case.rs"]
mod e89;
#[path = "../E90_tree_drag/case.rs"]
mod e90;

pub const PROBE: Probe = Probe {
    id: "sidebar_render",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The group's one launch state.
const LAUNCH: &str = "tree";
/// The main canvas: every case's cells are its children, made and deleted through it.
const CANVAS: &str = "canvas_root";
/// E158's seeded cells, hidden for the other cases (E158 shows or hides its tree cell itself, per run).
const SEEDS: [&str; 4] = [TREE_CELL.0, e158::A, e158::B, e158::EXEC];
/// The lists that hold watches on `files` as themselves, one per folder they show: the agents
/// column's (the sidebar's `agents`) and E158's tree cell.
const LISTS: [&str; 2] = ["agents", TREE_CELL.0];

/// A case's budget, the reset and the play together: its old test's `limits.seconds`.
fn budget(id: &str) -> Option<f64> {
    match id {
        "E158" => Some(300.0),
        "E89" => Some(600.0),
        "E90" => Some(300.0),
        _ => None,
    }
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// The launch's rig, checks and info once its cases are done (or its launch failed after the rig
/// was made): `main` finishes with them.
static DONE: Mutex<Option<(Rig, Checks, Map<String, Value>)>> = Mutex::new(None);

/// One case's checks on the group's one [`Checks`]: each name starts with the case id
/// (`E89: 1 the tree lists …`; a run's own prefix stays inside: `E90: wide: a1 …`).
pub struct Pre<'a> {
    id: &'static str,
    r: &'a mut Checks,
}

impl Pre<'_> {
    /// [`Checks::set`] of `<id>: <name>`.
    pub fn set(&mut self, name: &str, ok: bool) {
        self.r.set(&format!("{}: {name}", self.id), ok);
    }
}

/// What a case plays on: the host, its checks, its info (under its id in the group's info) and
/// what it makes by `create` (for the reset).
pub struct On<'a> {
    rig: &'a mut Rig,
    r: Pre<'a>,
    info: &'a mut Map<String, Value>,
    made: &'a mut Vec<(String, String, String)>,
}

/// THE GROUP'S WORLD: one host, the stub, the one set of checks.
struct World {
    rig: Rig,
    stub: Mock,
    r: Checks,
    /// Each case's info, under its id.
    info: BTreeMap<String, Map<String, Value>>,
    /// What the running case made by `create`: (canvas, the agent that holds it, its id).
    made: Vec<(String, String, String)>,
    /// The canvas's children before the running case.
    before: BTreeSet<String>,
    /// A case has run on this launch.
    ran: bool,
}

impl World {
    fn on(&mut self, id: &'static str) -> On<'_> {
        On {
            rig: &mut self.rig,
            r: Pre { id, r: &mut self.r },
            info: self.info.entry(id.to_string()).or_default(),
            made: &mut self.made,
        }
    }
}

/// A cell made as the page makes one: the canvas's `create` of `rec` (its place, when it names
/// one, the create's `meta`), kept in `made` for the reset.
///
/// # Errors
/// The create was refused: the case cannot play without its cell.
async fn create(rig: &Rig, made: &mut Vec<(String, String, String)>, rec: &Value) -> Result<Value> {
    let (fields, meta) = split_place(rec);
    let id = fields
        .get("id")
        .and_then(Value::as_str)
        .ok_or("a cell names its id")?
        .to_string();
    let mut p = json!({"type": "create", "record": fields});
    if let Some(m) = meta {
        p["meta"] = m;
    }
    let r = rig.page_call(CANVAS, CANVAS, p).await?;
    if let Some(e) = r.get("error") {
        return Err(format!("{CANVAS} create {id}: {e}").into());
    }
    made.push((CANVAS.to_string(), CANVAS.to_string(), id));
    Ok(r)
}

/// The lists' watches let go. Each list (the agents column's, E158's tree cell) holds one watch per
/// folder it shows as itself, and lets go when its Files switch goes off; a page that ended
/// mid-case let go of nothing, and E89 reads every path the bridge holds. Each held path is let go
/// as each list lets go of it (`unwatch_path`, the verb the list sends; a path a list does not
/// hold is not touched). The paths let go of, by list.
///
/// # Errors
/// A call could not be made.
async fn let_go(rig: &Rig) -> Result<Value> {
    let mut out = Map::new();
    for list in LISTS {
        // its answer names every path the bridge holds now, whoever holds it
        let held = rig
            .page_call(CANVAS, list, json!({"type": "unwatch_path", "path": "."}))
            .await?;
        let paths: Vec<String> = held["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        for p in &paths {
            rig.page_call(CANVAS, list, json!({"type": "unwatch_path", "path": p}))
                .await?;
        }
        out.insert(
            list.to_string(),
            json!({"held": paths, "error": held.get("error")}),
        );
    }
    Ok(Value::Object(out))
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new(dir, false)?;
        rig.page_hook = true;
        let mut info = BTreeMap::new();
        let built = rig.build(&["vllm"], None).await;
        let stub = match built {
            Ok(()) => Mock::vllm("stub").await,
            Err(e) => Err(e),
        };
        let stub = match stub {
            Ok(s) => s,
            Err(e) => {
                *DONE.lock().map_err(|_| "a poisoned lock")? =
                    Some((rig, Checks::new(), Map::new()));
                return Err(e);
            }
        };
        stub.set_script(e158::responder);
        let mut seeded = Map::new();
        let up = match rig.make_home() {
            Ok(()) => e158::launch(&mut rig, &stub.url(), &mut seeded).await,
            Err(e) => Err(e),
        };
        info.insert("E158".to_string(), seeded);
        let w = World {
            rig,
            stub,
            r: Checks::new(),
            info,
            made: Vec::new(),
            before: BTreeSet::new(),
            ran: false,
        };
        match up {
            Ok(()) => Ok(w),
            Err(e) => {
                end(w).await?;
                Err(e)
            }
        }
    })
}

fn reset<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let mut done = Map::new();
        if w.ran {
            // what the last case made by `create` and is still there (a case deletes some of its own)
            let now = reset::children(&w.rig, CANVAS).await?;
            let made: Vec<_> = std::mem::take(&mut w.made)
                .into_iter()
                .filter(|(_, _, id)| now.contains(id))
                .collect();
            done.insert(
                "deleted_made".into(),
                json!(made.iter().map(|m| &m.2).collect::<Vec<_>>()),
            );
            reset::delete_made(&w.rig, made).await?;
            // every other new child: a drop, a row's open button (ids the page picks)
            let new = reset::delete_new(&w.rig, CANVAS, CANVAS, &w.before).await?;
            done.insert("deleted_new".into(), json!(new));
            done.insert("let_go".into(), let_go(&w.rig).await?);
        }
        if c.id != "E158" {
            for id in SEEDS {
                let r = w
                    .rig
                    .page_call(CANVAS, CANVAS, json!({"type": "hide", "id": id}))
                    .await?;
                if let Some(e) = r.get("error") {
                    return Err(format!("{CANVAS} hide {id}: {e}").into());
                }
            }
            done.insert("hidden".into(), json!(SEEDS));
        }
        w.ran = true;
        w.before = reset::children(&w.rig, CANVAS).await?;
        done.insert("before".into(), json!(w.before));
        w.info
            .entry(c.id.clone())
            .or_default()
            .insert("reset".into(), Value::Object(done));
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        match c.id.as_str() {
            "E158" => e158::case(w.on("E158")).await,
            "E89" => e89::case(w.on("E89")).await,
            "E90" => e90::case(w.on("E90")).await,
            other => Err(format!("{other}: no such case in this group").into()),
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        let wrote = w.stub.write_requests(&w.rig.art.join("stub").join("stub"));
        w.stub.stop();
        let info: Map<String, Value> = w
            .info
            .into_iter()
            .map(|(k, v)| (k, Value::Object(v)))
            .collect();
        *DONE.lock().map_err(|_| "a poisoned lock")? = Some((w.rig, w.r, info));
        wrote
    })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let _ = DIR.set(ctx.dir.clone());
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(ctx.dir.join("test.yaml"))?)?;
    let (mut cases, mut outcomes) = (Vec::new(), Vec::new());
    for id in spec["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        match budget(id) {
            Some(secs) => cases.push(Case::new(id, LAUNCH, secs)),
            None => outcomes.push(group::Outcome {
                id: id.to_string(),
                ok: false,
                note: format!("{id}: `cases:` names no case of this group"),
            }),
        }
    }
    outcomes.extend(group::run(&cases, launch, reset, play, end).await);
    let (all_ran, note) = group::verdict(&outcomes);
    let done = DONE.lock().map_err(|_| "a poisoned lock")?.take();
    let Some((mut rig, r, mut info)) = done else {
        return Err(format!("the group's launch made no rig: {note}").into());
    };
    info.insert(
        "cases".into(),
        json!(outcomes.iter().map(|o| o.note.as_str()).collect::<Vec<_>>()),
    );
    // a case that failed, erred or ran out of its budget fails the group, as an error ended its probe
    let ok = all_ran && r.all();
    let note = format!("{}; {note}", r.note_count());
    r.record(&mut rig, info, 12000);
    Ok(rig.finish(ok, &note))
}
