//! E79 reload_repaint — HOST of the Terminal-A group (#925): ONE launch for the terminal
//! cases its `test.yaml` lists under `cases:`, each reset by calls, each its own pass or fail.
//!
//! Why whole product: real pages re-attach, click, type and reload real terminals whose real PTY
//! programs answer; one host serves every case.
//!
//! The cases, in order (the bodies in each member's `case.rs`):
//! * E79 (`case.rs` here): a full-screen program repaints after a page reload re-attaches it;
//! * E80 (`../E80_terminal_zoom_click/case.rs`): a click lands on the cell under the pointer at
//!   every canvas zoom;
//! * E82 (`../E82_reload_backlog/case.rs`): many reloads of a busy terminal leave no unacked
//!   output behind, its PTY never pauses;
//! * E81 (`../E81_terminal_input_box/case.rs`): the hidden input box, the popup key and the
//!   terminal's controls; it restarts the host (run again), so it runs LAST.
//!
//! The launch: the CLI built, the project holding every case's program (painter, clicks, ticker,
//! rec, mark.sh), the host started bare. Each case makes its terminals by the page's own `create`
//! and starts their programs. The reset before a case deletes what the last case made (its jobs
//! and PTY counters go with it) and gives the next case a fresh page (no remembered view, column
//! tree or dock tabs; the canvas zoom is the page's own memory, back at 1). Every check is named
//! `<case>: <its old name>`; a case that errors or runs over its budget fails by its note.

use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{split_place, Rig, DEFAULT_SIZE};
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::sync::{Mutex, PoisonError};

#[path = "case.rs"]
mod e79;
#[path = "../E80_terminal_zoom_click/case.rs"]
mod e80;
#[path = "../E81_terminal_input_box/case.rs"]
mod e81;
#[path = "../E82_reload_backlog/case.rs"]
mod e82;

pub const PROBE: Probe = Probe {
    id: "reload_repaint",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The group's one launch state: the bare host over a project holding every case's program.
const LAUNCH: &str = "programs";

/// Each case's id and its budget (s): the member's own `limits.seconds` before the group.
const BUDGETS: [(&str, f64); 4] = [
    (e79::ID, 60.0),
    (e80::ID, 120.0),
    (e82::ID, 120.0),
    (e81::ID, 210.0),
];

/// The info printed at the end, its first characters.
const INFO_PRINT: usize = 6000;

/// THE GROUP'S WORLD: the rig (one host for every case), the one set of checks every case
/// sets, the info, and what the last case made.
pub struct World {
    rig: Rig,
    r: Checks,
    info: Map<String, Value>,
    /// What the last case made: (canvas, the agent that holds it, its id).
    made: Vec<(String, String, String)>,
    /// How many checks the cases have set.
    checks: usize,
    /// How many cases have played on this launch.
    played: usize,
}

impl World {
    /// A terminal cell `rec` (an exec agent with its `x, y, w, h`, [`term_cell`]) made on the
    /// main canvas by the page's own `create`, placed at its rect; the reset deletes it.
    ///
    /// [`term_cell`]: fantastic_e2e::browser::term_probe::term_cell
    ///
    /// # Errors
    /// The record names no id, or the create was refused.
    async fn terminal(&mut self, rec: &Value) -> Result<()> {
        let (fields, meta) = split_place(rec);
        let id = fields
            .get("id")
            .and_then(Value::as_str)
            .ok_or("a terminal names its id")?
            .to_string();
        let mut p = json!({"type": "create", "record": Value::Object(fields)});
        if let Some(m) = meta {
            p["meta"] = m;
        }
        let made = self.rig.page_call(CANVAS, CANVAS, p).await?;
        if let Some(e) = made.get("error") {
            return Err(format!("create {id}: {e}").into());
        }
        self.made.push((CANVAS.to_string(), CANVAS.to_string(), id));
        Ok(())
    }

    /// Case `id`'s checks `r` and info, each under its name prefixed `<id>: `.
    fn fold<N: AsRef<str>>(&mut self, id: &str, r: Vec<(N, bool)>, info: Map<String, Value>) {
        for (name, ok) in r {
            self.checks += 1;
            self.r.set(&format!("{id}: {}", name.as_ref()), ok);
        }
        for (k, v) in info {
            self.info.insert(format!("{id}: {k}"), v);
        }
    }
}

/// The world between `main` and the launch: `group::run` launches with no argument but the
/// launch state, and its end consumes the world.
static WORLD: Mutex<Option<World>> = Mutex::new(None);

fn put(w: World) {
    *WORLD.lock().unwrap_or_else(PoisonError::into_inner) = Some(w);
}

fn take() -> Option<World> {
    WORLD.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// The CLI built, every case's program in the project, the host started bare (no garage frame,
/// no tree cell) and a Chrome left warm.
async fn up(rig: &mut Rig) -> Result<()> {
    rig.build(&[], None).await?;
    rig.make_home()?;
    std::fs::create_dir_all(&rig.proj)?;
    let files = [e79::files(), e80::files(), e82::files(), e81::files()];
    for (name, text) in files.into_iter().flatten() {
        std::fs::write(rig.proj.join(name), text)?;
    }
    rig.init(&[], &[], false).await
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let mut w = take().ok_or("the group's world is not set")?;
        match up(&mut w.rig).await {
            Ok(()) => Ok(w),
            Err(e) => {
                w.rig.stop().await;
                put(w);
                Err(e)
            }
        }
    })
}

fn reset<'a>(w: &'a mut World, _: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        if w.played == 0 {
            // a fresh launch: nothing made, no page opened yet
            return Ok(());
        }
        // the last case's terminals, last made first: their jobs and PTY counters go with them
        reset::delete_made(&w.rig, std::mem::take(&mut w.made)).await?;
        // the origin's localStorage cleared through a page of the canvas, then closed: the next
        // case's page keeps no view, column tree or dock tabs of the last one's
        let (pw, ph) = DEFAULT_SIZE;
        let pg = w.rig.page(pw, ph, &[]).await?;
        reset::clear_page(&mut w.rig, pg).await
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        w.played += 1;
        let before = w.checks;
        match c.id.as_str() {
            e79::ID => e79::case(w).await?,
            e80::ID => e80::case(w).await?,
            e82::ID => e82::case(w).await?,
            e81::ID => e81::case(w).await?,
            other => return Err(format!("no body for case {other}").into()),
        }
        if w.checks == before {
            return Err("the case made no check".into());
        }
        Ok(())
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        put(w);
        Ok(())
    })
}

/// The cases `spec`'s `cases:` lists, in its order, each with its budget; and the ids it lists
/// that are no case of this group.
fn cases_of(spec: &Value) -> (Vec<Case>, Vec<String>) {
    let (mut cases, mut unknown) = (Vec::new(), Vec::new());
    for id in spec
        .get("cases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        match BUDGETS.iter().find(|(c, _)| *c == id) {
            Some((_, secs)) => cases.push(Case::new(id, LAUNCH, *secs)),
            None => unknown.push(id.to_string()),
        }
    }
    (cases, unknown)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(ctx.dir.join("test.yaml"))?)?;
    let (cases, unknown) = cases_of(&spec);
    put(World {
        rig: Rig::new(&ctx.dir, false)?,
        r: Checks::default(),
        info: Map::new(),
        made: Vec::new(),
        checks: 0,
        played: 0,
    });
    let outcomes = group::run(&cases, launch, reset, play, end).await;
    let mut w = take().ok_or("the group's world was not handed back")?;
    for id in &unknown {
        w.r.set(
            &format!("{id}: `cases:` names no case of this group"),
            false,
        );
    }
    // a case that errored, ran over its budget or made no check fails by its note
    for o in outcomes.iter().filter(|o| !o.ok) {
        w.r.set(&o.note, false);
    }
    if cases.is_empty() {
        w.r.set("the group's `cases:` names a case", false);
    }
    w.info
        .insert("cases".into(), json!(group::verdict(&outcomes).1));
    let World {
        mut rig, r, info, ..
    } = w;
    Ok(r.finish(&mut rig, info, INFO_PRINT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cases_follow_the_yaml_and_refuse_a_stranger() {
        let spec = json!({"cases": ["E79", "E80", "E99", "E81"]});
        let (cases, unknown) = cases_of(&spec);
        let ids: Vec<&str> = cases.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["E79", "E80", "E81"]);
        assert_eq!(unknown, ["E99"]);
        assert!(cases.iter().all(|c| c.launch == LAUNCH));
        assert_eq!(cases[2].budget.as_secs(), 210);
    }

    #[test]
    fn the_checked_in_yaml_lists_every_case_once_the_restart_last() {
        let dir = fantastic_e2e::repo_root().join("src/tui/e2e/tests/canvas/E79_reload_repaint");
        let spec: Value =
            serde_yaml::from_str(&std::fs::read_to_string(dir.join("test.yaml")).unwrap()).unwrap();
        let (cases, unknown) = cases_of(&spec);
        assert!(unknown.is_empty(), "{unknown:?}");
        let ids: Vec<&str> = cases.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["E79", "E80", "E82", "E81"]);
    }
}
