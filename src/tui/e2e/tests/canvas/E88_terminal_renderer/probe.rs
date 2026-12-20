//! E88 terminal_renderer — the HOST of the Terminal-B group (#925): see README.
//!
//! Why whole product: four streaming terminals run in real Chrome and real WebKitGTK webviews, and each renderer's keystroke latency and its choice by user agent are measured; a phone-wide real browser scrolls a live terminal by wheel, and the frame rate and the host's call rate are measured.
//!
//! ONE LAUNCH for the cases its `test.yaml` lists under `cases:` (`group::run`): a fresh
//! project holding E65's `ticker.py`, the canvas with no cell, the free canvas (spatial). The
//! cases, in order: E88 (`case.rs` beside this file: the terminals' renderer per webview) and
//! E70 (`../E70_mobile_scroll/case.rs`: the phone column scrolled under a live terminal). Each
//! case makes its own cells by the page's `create` ([`World::create`]), and the reset before
//! each case puts the launch back through calls, never a restart: what the cases made is deleted
//! (last made first), then every other child the canvas did not have at launch (E70 counts the
//! host's call lines at rest: E88's four streaming terminals are gone before it), the canvas's
//! `terminal_renderer` is `auto` again, and the page's storage is cleared. Each case has its
//! member's old time budget; a failing case is that case's fail only. Every check name starts
//! with its case (`E88: wide: auto is webgl in Chrome`, `E70: narrow: host_quiet_at_rest`).

#[path = "case.rs"]
mod e88;
#[path = "../E70_mobile_scroll/case.rs"]
mod e70;

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{split_place, Rig, DEFAULT_SIZE};
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const PROBE: Probe = Probe { id: "terminal_renderer", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The canvas the cases' cells are on.
const CANVAS: &str = "canvas_root";
/// The group's one launch state.
const LAUNCH: &str = "ticker";
/// Each case's budget: its member's old `limits.seconds`.
const BUDGETS: [(&str, f64); 2] = [(e88::ID, 540.0), (e70::ID, 180.0)];
// E65's stream: a timestamp every 200 ms (~5 lines/s), in any shell — and it READS its
// input: a Windows console echoes typed keys only to a program reading them (a unix tty
// echoes them regardless)
const TICKER: &str = "import sys, threading, time\n\
threading.Thread(target=lambda: [None for _ in sys.stdin], daemon=True).start()\n\
while True:\n    print(f'{time.time():.6f}', flush=True)\n    time.sleep(0.2)\n";

static DIR: OnceLock<PathBuf> = OnceLock::new();
/// The world once its launch has ended (or failed): the verdict is read off it.
static ENDED: Mutex<Option<World>> = Mutex::new(None);

/// The group's one launch: the host, the checks every case sets, and what a reset puts back.
struct World {
    rig: Rig,
    /// the group's one set of checks: each name starts with its case's id
    r: Checks,
    /// each case's information, under its id
    info: Map<String, Value>,
    /// what a case adds to the verdict line (E88: its latency table)
    notes: Vec<String>,
    /// the canvas's children at launch: a reset deletes every other
    before: BTreeSet<String>,
    /// what the cases' `create` calls made: (canvas, the agent that holds it, its id)
    made: Vec<(String, String, String)>,
    /// a case has played on this launch: the page's storage it kept is cleared before the next
    played: bool,
}

impl World {
    /// Make `rec` a cell of the canvas by the page's `create`, as the page makes one: its
    /// geometry (`x`, `y`, `w`, `h`) the create's `meta`. The next reset deletes it.
    ///
    /// # Errors
    /// The record names no id, or the create was refused.
    async fn create(&mut self, rec: &Value) -> Result<Value> {
        let (fields, meta) = split_place(rec);
        let id = fields.get("id").and_then(Value::as_str).ok_or("a made cell names its id")?.to_string();
        let mut p = json!({"type": "create", "record": fields});
        if let Some(m) = meta {
            p["meta"] = m;
        }
        let made = self.rig.page_call(CANVAS, CANVAS, p).await?;
        if let Some(e) = made.get("error") {
            return Err(format!("create {id}: {e}").into());
        }
        self.made.push((CANVAS.to_string(), CANVAS.to_string(), id));
        Ok(made)
    }
}

/// Keep the world for the verdict.
fn park(w: World) {
    if let Ok(mut slot) = ENDED.lock() {
        *slot = Some(w);
    }
}

/// The launch: the CLI, a throwaway home, `ticker.py` in the project, the first boot (garage
/// hidden, no tree cell) and a page load; then the canvas's children, which every reset keeps.
async fn up(rig: &mut Rig) -> Result<BTreeSet<String>> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    rig.init(&[], &[], false).await?;
    reset::children(rig, CANVAS).await
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut w = World { rig: Rig::new(dir, false)?, r: Checks::new(), info: Map::new(), notes: Vec::new(), before: BTreeSet::new(), made: Vec::new(), played: false };
        match up(&mut w.rig).await {
            Ok(before) => {
                w.before = before;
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

fn reset_case<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        // last made first, then any other new child of the canvas
        reset::delete_made(&w.rig, std::mem::take(&mut w.made)).await?;
        let others = reset::delete_new(&w.rig, CANVAS, CANVAS, &w.before).await?;
        // the canvas's terminal renderer back to auto (E88 switches it)
        let st = w.rig.canvas_state(CANVAS).await?;
        let renderer = st["terminal_renderer"].clone();
        if renderer != "auto" {
            let set = w.rig.page_call(CANVAS, CANVAS, json!({"type": "terminal_renderer", "value": "auto"})).await?;
            if let Some(e) = set.get("error") {
                return Err(format!("terminal_renderer auto: {e}").into());
            }
        }
        // the page's storage the last case kept (the view, the column tree): cleared on a page of
        // the origin, which closes (the first case starts on a fresh launch: nothing kept)
        if w.played {
            let rp = w.rig.page(DEFAULT_SIZE.0, DEFAULT_SIZE.1, &[]).await?;
            reset::clear_page(&mut w.rig, rp).await?;
        }
        println!("  {}: reset: the cases' cells deleted (others: {others:?}), terminal_renderer {renderer} -> auto, page storage cleared: {}", c.id, w.played);
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let mut info = Map::new();
        w.played = true;
        let res = match c.id.as_str() {
            e88::ID => e88::case(w, &mut info).await,
            e70::ID => e70::case(w, &mut info).await,
            other => Err(format!("{other}: no such case in this group").into()),
        };
        w.info.insert(c.id.clone(), Value::Object(info));
        res?;
        let mine = format!("{}: ", c.id);
        // a case that made no check proved nothing (on main: `!r.is_empty() && failed.is_empty()`)
        if !w.r.to_value().as_object().is_some_and(|m| m.keys().any(|k| k.starts_with(&mine))) {
            return Err("it made no check".into());
        }
        let failed: Vec<&str> = w.r.failed().into_iter().filter(|n| n.starts_with(&mine)).collect();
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
        park(w);
        Ok(())
    })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let _ = DIR.set(ctx.dir.clone());
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(ctx.dir.join("test.yaml"))?)?;
    let named: Vec<String> = spec["cases"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let mut cases = Vec::new();
    let mut outcomes = Vec::new();
    for id in &named {
        match BUDGETS.iter().find(|(c, _)| *c == id.as_str()) {
            Some((_, secs)) => cases.push(Case::new(id, LAUNCH, *secs)),
            None => outcomes.push(group::Outcome { id: id.clone(), ok: false, note: format!("{id}: `cases:` names no case of this group") }),
        }
    }
    outcomes.extend(group::run(&cases, launch, reset_case, play, end).await);
    let (cases_ok, cases_note) = group::verdict(&outcomes);
    let Some(w) = ENDED.lock().ok().and_then(|mut slot| slot.take()) else {
        return Err(format!("the group made no host: {cases_note}").into());
    };
    let World { mut rig, r, info, notes, .. } = w;
    let mut note = format!("{} — {cases_note}", r.note_count());
    for n in &notes {
        note.push_str(" — ");
        note.push_str(n);
    }
    let ok = cases_ok && r.all();
    r.record(&mut rig, info, 6000);
    Ok(rig.finish(ok, &note))
}
