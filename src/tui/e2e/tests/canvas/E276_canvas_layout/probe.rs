//! E276 canvas_layout — THE LAYOUT GROUP (#925): E276, E277 and E278 on ONE launch.
//!
//! Why whole product: real mouse clicks in a real browser drive the canvas page's columns, its
//! view switch and its fit start, on one real host.
//!
//! The cases are the ones this folder's `test.yaml` lists under `cases:`, in that order, each a
//! member folder's body (`case.rs`): E276 the page is `kernels | agents | canvas` (#904), E277
//! the view switch `fit | col | spatial` (#905), E278 fit on a canvas with no cell (#905). Each
//! case is its own pass or fail ([`group::run`]); every check keeps its member's name, prefixed
//! with the case id (`E277: wide: 1 …`).
//!
//! THE LAUNCH: a debug CLI (the cases read the page's semantic state through the debug page
//! hook, #922), the page's own default view (fit), and every chat a case needs seeded as records,
//! each on a provider that is never asked: E276's thirty (`c00`..`c29`, enough that the agents
//! list scrolls) and `a`, `b` (E277's and E278's).
//! THE RESET before a case, calls only: the canvases the last case's calls made are deleted
//! (E278's peer), then every child of the canvas the case does not start with (what a case made,
//! as E276's `c99`, and the chats seeded for a case that has run: E276's, so `a` is the first chat
//! again for E277 and E278); the browser's storage is cleared (the view a case chose); the skin is
//! put back as the launch had it (E276 and E277 pick day, then dark).

#[path = "case.rs"]
mod e276;
#[path = "../E277_canvas_view/case.rs"]
mod e277;
#[path = "../E278_canvas_fit_start/case.rs"]
mod e278;

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset::{children, clear_page, delete_made, delete_new};
use fantastic_e2e::browser::rig::{chat_cells, idle_plug, Rig};
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui_registry::{self, Run};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const PROBE: Probe = Probe {
    id: "canvas_layout",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const CANVAS: &str = "canvas_root";
/// The one launch state: every case of the group shares it.
const PAGE: &str = "page";
/// Each case and its budget in s, the reset and the play together: its old `limits.seconds`.
const BUDGETS: [(&str, f64); 3] = [(e276::ID, 180.0), (e277::ID, 120.0), (e278::ID, 150.0)];
/// E277's and E278's chats `a` and `b`, each id and its cell. The two cases share them: E278's page
/// is the empty peer canvas, where `b`'s cell on `canvas_root` plays no part.
const CHATS: [(&str, [i64; 4]); 2] = [("a", [40, 40, 520, 360]), ("b", [640, 40, 520, 360])];

/// The group's world: one host, and the checks of every case.
pub struct World {
    rig: Rig,
    /// The checks of every case, each named `<case id>: <its member's name>`.
    r: Checks,
    info: Map<String, Value>,
    /// This folder's name: the registry entry whose runs every case runs (#926).
    test: String,
    /// The children of the canvas the next case starts with: the launch's, less the chats seeded
    /// for a case that has run.
    keep: BTreeSet<String>,
    /// What the last case's calls made, `(canvas, holder, id)`: its new canvases.
    made: Vec<(String, String, String)>,
    /// The skin agent's `skin` as the launch left it.
    skin: Value,
    /// A case has run on this launch (its pages kept what the browser keeps).
    played: bool,
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// The world, handed back by [`end`] for the verdict.
static DONE: Mutex<Option<World>> = Mutex::new(None);

/// Every chat the cases need, as records ([`chat_cells`] on [`idle_plug`]) and their cells.
fn seeds() -> (Vec<Value>, Vec<(String, Value)>) {
    let mut at = e276::chats();
    at.extend(CHATS.iter().map(|(id, cell)| ((*id).to_string(), *cell)));
    let at: Vec<(&str, [i64; 4])> = at.iter().map(|(id, cell)| (id.as_str(), *cell)).collect();
    chat_cells(&idle_plug(), &at)
}

/// The chats seeded for case `id` alone: the reset after it deletes them.
fn owned(id: &str) -> Vec<String> {
    if id == e276::ID {
        e276::chats().into_iter().map(|(c, _)| c).collect()
    } else {
        Vec::new()
    }
}

/// The skin agent's `skin` now (null: none picked).
async fn skin_of(rig: &Rig) -> Result<Value> {
    let got = rig
        .page_call(CANVAS, "skin", json!({"type": "reflect"}))
        .await?;
    if let Some(e) = got.get("error") {
        return Err(format!("the skin agent's reflect: {e}").into());
    }
    Ok(got.get("skin").cloned().unwrap_or(Value::Null))
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let test = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut rig = Rig::new(dir, false)?;
        // the page's own default view (fit), as a person gets it
        rig.view = None;
        // the cases read the page's semantic state (#922: the debug page hook)
        rig.page_hook = true;
        rig.build(&[], None).await?;
        rig.make_home()?;
        let (cells, agents) = seeds();
        let up: Result<(BTreeSet<String>, Value)> = async {
            // its cases draw the lists beside the canvas, the view switch and fit
            rig.lists = true;
            rig.init(&cells, &agents, false).await?;
            Ok((children(&rig, CANVAS).await?, skin_of(&rig).await?))
        }
        .await;
        match up {
            Ok((keep, skin)) => Ok(World {
                rig,
                r: Checks::default(),
                info: Map::new(),
                test,
                keep,
                made: Vec::new(),
                skin,
                played: false,
            }),
            Err(e) => {
                rig.stop().await;
                Err(e)
            }
        }
    })
}

fn reset<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        // the canvases the last case's calls made, last made first
        delete_made(&w.rig, std::mem::take(&mut w.made)).await?;
        // every other child the case does not start with: what a case made, the chats of a case that has run
        let gone = delete_new(&w.rig, CANVAS, CANVAS, &w.keep).await?;
        if !gone.is_empty() {
            w.info
                .insert(format!("{}: the reset deleted", c.id), json!(gone));
        }
        if w.played {
            // a page at the wide run's size, its origin's storage cleared as it closes: no view an earlier case chose
            let (cfg, _) = ui_registry::load(&fantastic_e2e::repo_root())?;
            let rp = w.rig.run_page(&cfg, Run::Wide, &[]).await?;
            clear_page(&mut w.rig, rp).await?;
        }
        // the skin as the launch left it
        if skin_of(&w.rig).await? != w.skin {
            let set = w
                .rig
                .page_call(
                    CANVAS,
                    "kernel",
                    json!({"type": "update_agent", "id": "skin", "skin": w.skin}),
                )
                .await?;
            if let Some(e) = set.get("error") {
                return Err(format!("the skin back to {}: {e}", w.skin).into());
            }
        }
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        w.played = true;
        // the chats seeded for this case alone go at the next reset, whatever this play does
        let own = owned(&c.id);
        w.keep.retain(|id| !own.contains(id));
        match c.id.as_str() {
            e276::ID => e276::case(w).await?,
            e277::ID => e277::case(w).await?,
            e278::ID => e278::case(w).await?,
            other => return Err(format!("{other}: no case of this group").into()),
        }
        let mine = format!("{}: ", c.id);
        let failed: Vec<&str> =
            w.r.failed()
                .into_iter()
                .filter(|n| n.starts_with(&mine))
                .collect();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(format!("failed: {}", failed.join("; ")).into())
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
    let named: Vec<String> = spec["cases"]
        .as_array()
        .map(|v| {
            v.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut cases = Vec::new();
    let mut out = Vec::new();
    for id in &named {
        match BUDGETS.iter().find(|(c, _)| *c == id.as_str()) {
            Some((_, secs)) => cases.push(Case::new(id, PAGE, *secs)),
            None => out.push(group::Outcome {
                id: id.clone(),
                ok: false,
                note: format!("{id}: `cases:` names no case of this group"),
            }),
        }
    }
    out.extend(group::run(&cases, launch, reset, play, end).await);
    let (ok, note) = group::verdict(&out);
    let done = DONE.lock().map_err(|_| "a poisoned lock")?.take();
    match done {
        Some(mut w) => {
            w.r.record(&mut w.rig, w.info, 3000);
            let all = ok && w.r.all();
            Ok(w.rig.finish(all, &format!("{} · {note}", w.r.note_count())))
        }
        // the launch failed: no world to read the checks from
        None => Ok(Rig::new_as(&ctx.dir, false, "verdict")?.finish(false, &note)),
    }
}
