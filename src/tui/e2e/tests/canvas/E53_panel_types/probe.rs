//! E53 panel_types — the PANEL KINDS group (#925): every cell kind renders and survives reloads,
//! and media plays across a reload, on ONE launch.
//!
//! Why whole product: html, GL, terminal, stream and media panels render in a real browser and survive reloads.
//!
//! The cases its `test.yaml` lists under `cases:`, in order, each its own pass or fail, every
//! check named by its case:
//! * `E53`: E53's pass on the free canvas ([`e53::case`]);
//! * `E53_fit`: E53's pass in the page's own default view (fit, #905): its html panel is the
//!   first agent, so no other cell may be there;
//! * `E54`: E54 media ([`e54::case`]): a served video and an AudioContext, before and after a reload.
//!
//! The one launch: a debug build (E53 reads the page hook), a fresh project, E54's clip made
//! and `media/` served by the canvas's file leg. Between cases ([`reset`]), by calls only: the
//! panels the last case made by the page's `create` are deleted, then every other child it left
//! (the terminal E53's double click made, its id the page's); every page of a case closes with
//! its storage cleared, so each case sets its own view.

#[path = "case.rs"]
mod e53;
#[path = "../E54_media/case.rs"]
mod e54;

use fantastic_e2e::browser::canvas::CANVAS;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::group::{self, Case, Fut};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const PROBE: Probe = Probe {
    id: "panel_types",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// The group's one launch state: a debug build with the page hook, `media/` served, its clip made.
const LAUNCH: &str = "hook+media";

/// The group's cases in order, each with its budget. The members' old `limits.seconds` (30, 25)
/// guarded each wait; a whole pass (a terminal, two reloads, a Chrome relaunch for narrow) needs more.
const CASES: [(&str, f64); 3] = [("E53", 90.0), ("E53_fit", 90.0), ("E54", 60.0)];

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// What the world hands back as it ends ([`end`]).
static BACK: Mutex<Option<Back>> = Mutex::new(None);

/// The checks and notes the cases set, the page waits that ran out, the host's log.
struct Back {
    r: Checks,
    info: Map<String, Value>,
    misses: Vec<String>,
    log: PathBuf,
}

/// The group's world: one host, the checks of every case.
struct World {
    rig: Rig,
    /// Every check, named `<case id>: <its old name>`.
    r: Checks,
    /// Every note, keyed `<case id>: <its old key>`.
    info: Map<String, Value>,
    /// What the last case's `create` calls made: (canvas, the agent that holds it, its id).
    made: Vec<(String, String, String)>,
    /// The main canvas's children as the last case began.
    before: Option<BTreeSet<String>>,
    /// Why the launch made no clip for E54, when it made none.
    clip: Option<String>,
}

impl World {
    /// Check `name` of case `c`.
    fn check(&mut self, c: &Case, name: &str, ok: bool) {
        self.r.set(&format!("{}: {name}", c.id), ok);
    }

    /// Note `key` of case `c`.
    fn note(&mut self, c: &Case, key: &str, v: Value) {
        self.info.insert(format!("{}: {key}", c.id), v);
    }

    /// Panel `id` (see [`Rig::panel_record`]) made live on the main canvas at `rect` by the page's
    /// own `create` (no restart), kept for the reset to delete.
    async fn panel(
        &mut self,
        id: &str,
        name: &str,
        rect: [i64; 4],
        renderer_js: &str,
        program_py: &str,
        web: &Value,
    ) -> Result<()> {
        let rec = self
            .rig
            .panel_record(id, name, renderer_js, "", program_py, web)?;
        let meta = json!({"x": rect[0], "y": rect[1], "w": rect[2], "h": rect[3]});
        let r = self
            .rig
            .page_call(
                CANVAS,
                CANVAS,
                json!({"type": "create", "record": rec, "meta": meta}),
            )
            .await?;
        if let Some(e) = r.get("error") {
            return Err(format!("create {id}: {e}").into());
        }
        self.made
            .push((CANVAS.to_string(), CANVAS.to_string(), id.to_string()));
        Ok(())
    }
}

fn launch(_: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the group's test dir is not set")?;
        let mut rig = Rig::new_as(dir, false, "group")?;
        // E53 reads the page's semantic state (the debug page hook): every case runs on that build
        rig.page_hook = true;
        // the launch's page keeps no view: each case sets its own
        rig.view = None;
        rig.build(&[], None).await?;
        rig.make_home()?;
        // E54's clip, before the boot: a clip that could not be made fails E54 alone
        let clip = e54::clip(&rig).await.err().map(|e| e.to_string());
        let up = async {
            rig.init(&[], &[], false).await?;
            // the canvas's one file leg, `static_files` (deny-all): expose media/ (E54)
            rig.stop().await;
            rig.patch_host_agent("static_files", &json!({"allow": ["media/"]}))?;
            rig.start().await
        }
        .await;
        if let Err(e) = up {
            rig.stop().await;
            return Err(e);
        }
        Ok(World {
            rig,
            r: Checks::new(),
            info: Map::new(),
            made: Vec::new(),
            before: None,
            clip,
        })
    })
}

/// Between cases, by calls: the panels the last case made, then every other child it left. Its
/// pages closed with their storage cleared ([`reset::clear_page`]): the next page remembers no
/// view, column tree or tab.
fn reset<'a>(w: &'a mut World, _: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        // the panels the last case made, last made first
        reset::delete_made(&w.rig, std::mem::take(&mut w.made)).await?;
        // what the page made itself (E53's double-click terminal): every child the last case left
        if let Some(before) = w.before.take() {
            reset::delete_new(&w.rig, CANVAS, CANVAS, &before).await?;
        }
        w.before = Some(reset::children(&w.rig, CANVAS).await?);
        Ok(())
    })
}

/// Case `c`'s body; it fails when one of its own checks does.
fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        match c.id.as_str() {
            "E53" => e53::case(w, c, false).await?,
            "E53_fit" => e53::case(w, c, true).await?,
            "E54" => e54::case(w, c).await?,
            other => return Err(format!("{other}: no such case in this group").into()),
        }
        let own = format!("{}: ", c.id);
        let failed = w.r.failed().iter().filter(|n| n.starts_with(&own)).count();
        if failed > 0 {
            return Err(format!("{failed} of its checks failed").into());
        }
        Ok(())
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        let back = Back {
            r: w.r,
            info: w.info,
            misses: std::mem::take(&mut w.rig.misses),
            log: w.rig.log.clone(),
        };
        *BACK.lock().map_err(|_| "a poisoned lock")? = Some(back);
        Ok(())
    })
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let _ = DIR.set(ctx.dir.clone());
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(ctx.dir.join("test.yaml"))?)?;
    let want: Vec<String> = spec["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let all: Vec<Case> = CASES
        .iter()
        .map(|(id, secs)| Case::new(id, LAUNCH, *secs))
        .collect();
    // one launch for the cases: each reset by calls, each its own pass or fail
    let outcomes = group::run(&group::pick(&all, &want)?, launch, reset, play, end).await;
    let back = BACK.lock().map_err(|_| "a poisoned lock")?.take();
    let (r, mut info) = match back {
        Some(b) => {
            rig.misses = b.misses;
            rig.log = b.log;
            (b.r, b.info)
        }
        None => (Checks::new(), Map::new()),
    };
    for o in &outcomes {
        info.insert(o.id.clone(), json!(o.note));
    }
    // a case that failed or did not run to its end (its launch, its reset, an error, its budget) fails the group
    let (passed, why) = group::verdict(&outcomes);
    r.record(&mut rig, info, 3000);
    let note = if passed {
        r.note_count()
    } else {
        format!("{} · {why}", r.note_count())
    };
    Ok(rig.finish(passed && r.all(), &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_yaml_lists_every_case_in_order() {
        let dir = fantastic_e2e::repo_root().join("src/tui/e2e/tests/canvas/E53_panel_types");
        let spec: Value =
            serde_yaml::from_str(&std::fs::read_to_string(dir.join("test.yaml")).unwrap()).unwrap();
        let ids: Vec<&str> = CASES.iter().map(|(id, _)| *id).collect();
        assert_eq!(spec["cases"], json!(ids));
    }
}
