//! THE SHARED BODIES of the scenarios (#924): one function of a scenario for each layer, and
//! [`scenario`] for both. Every failure starts with the scenario id; a kernel pass with a UI
//! failure says that the page's input path is broken.

use super::{load_all, root_dir, steps, subset, Scenario};
use crate::browser::ordered_checks::page_errors;
use crate::browser::page_hook;
use crate::browser::rig::Rig;
use crate::group::{self, Case, Fut};
use crate::ui::Ui;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The KERNEL PART: the scenario's calls in order, each answer held to its `expect`, then each
/// canvas's state held to `expect.state`. No browser. The failures, each naming the scenario.
///
/// # Errors
/// A call could not be made (the socket, the time), as opposed to a wrong answer.
pub async fn kernel(rig: &Rig, s: &Scenario) -> crate::Result<Vec<String>> {
    let mut out = Vec::new();
    for (i, c) in s.data.calls.iter().enumerate() {
        let what = format!(
            "call {} ({} {})",
            i + 1,
            c.target,
            c.payload.get("type").and_then(Value::as_str).unwrap_or("?")
        );
        let reply = rig
            .page_call(&c.canvas, &c.target, c.payload.clone())
            .await?;
        let want = s.data.expect.settles.get(i).and_then(Option::as_ref);
        out.extend(answer_problem(&s.id, &what, want, &reply));
    }
    for (canvas, want) in &s.data.expect.state {
        let got = rig.canvas_state(canvas).await?;
        if let Err(e) = subset(want, &got) {
            out.push(format!("{} kernel: the state of {canvas}: {e}", s.id));
        }
    }
    Ok(out)
}

/// What is wrong with a call's answer: an error where none was expected, or an answer that does
/// not hold its `expect.settles` entry.
#[must_use]
pub fn answer_problem(
    id: &str,
    what: &str,
    expect: Option<&Value>,
    reply: &Value,
) -> Option<String> {
    match expect {
        Some(w) => subset(w, reply)
            .err()
            .map(|e| format!("{id} kernel: {what}: {e}")),
        None => reply
            .get("error")
            .map(|e| format!("{id} kernel: {what}: refused: {e}")),
    }
}

/// THE UI PART: the page opens on `data.page` at `data.viewport`, the scenario's UI step runs
/// (when it has one), and the agents list must show `expect.rows` (when given) and the page's semantic state must then hold `expect.page`. The rig's CLI
/// must be a debug build (the page hook is in debug builds only). The failures, each naming the scenario.
///
/// # Errors
/// The page could not be opened or read.
pub async fn ui(rig: &mut Rig, s: &Scenario) -> crate::Result<Vec<String>> {
    let step = steps::step(&s.id);
    if step.is_none() && s.data.expect.page.is_none() {
        return Ok(Vec::new());
    }
    let [w, h] = s.data.viewport;
    let rp = rig.page(w, h, &[]).await?;
    let res: crate::Result<Vec<String>> = async {
        rp.open(&rig.url_of(&s.data.page)).await?;
        let ui = Ui::new(&rp);
        let canvas = ui.canvas();
        ui.expect("the canvas is on the page", 30.0, || async { canvas.present().await }).await?;
        if !page_hook::ready(&rp, 30.0).await? {
            return Err(format!("{}: the page has no debug page hook (window.__fantastic): the UI part needs a debug CLI", s.id).into());
        }
        let mut out = Vec::new();
        if let Some(step) = step {
            if let Err(e) = step(&ui, s).await {
                // the step carries its registry name, so the failure names the entry it stands for (#926)
                let (_, entries) = crate::ui_registry::load(&crate::repo_root())?;
                let named = crate::ui_registry::step(&entries, &format!("{}-{}", s.id, s.slug), "UI step")?;
                out.push(format!("{named}: {e}"));
                return Ok(out);
            }
        }
        if let Some(want) = &s.data.expect.rows {
            let list = ui.agents_list();
            let held = ui.until(20.0, || async { Ok(list.rows().await? == *want) }).await?;
            if !held {
                out.push(format!("{} UI: the agents list's rows: want {want:?}, got {:?}", s.id, list.rows().await?));
            }
        }
        if let Some(want) = &s.data.expect.page {
            // the last difference seen, for the failure line
            let last = std::sync::Mutex::new(String::new());
            let held = ui
                .until(20.0, || async {
                    let got = page_hook::state(&rp).await?;
                    let diff = subset(want, &got).err().unwrap_or_default();
                    let same = diff.is_empty();
                    *last.lock().map_err(|_| "a poisoned lock")? = diff;
                    Ok(same)
                })
                .await?;
            if !held {
                let diff = last.lock().map_err(|_| "a poisoned lock")?.clone();
                out.push(format!("{} UI: the page state: {diff}", s.id));
            }
        }
        Ok(out)
    }
    .await;
    let errs = page_errors(&rp.logs());
    rig.close_page(rp).await?;
    let mut out = res?;
    out.extend(
        errs.into_iter()
            .map(|e| format!("{} UI: page error: {e}", s.id)),
    );
    Ok(out)
}

/// The failures of both parts, read together: a kernel pass with UI failures adds the line that
/// names the broken input path.
#[must_use]
pub fn verdict(id: &str, kernel: Vec<String>, ui: Vec<String>) -> Vec<String> {
    let input_path = kernel.is_empty() && !ui.is_empty();
    let mut out = kernel;
    out.extend(ui);
    if input_path {
        out.push(format!(
            "{id}: the kernel part passed and the UI part failed: the page's input path is broken"
        ));
    }
    out
}

/// A SCENARIO, both parts: the kernel part, then the UI part on the state it left.
///
/// # Errors
/// As [`kernel`] and [`ui`].
pub async fn scenario(rig: &mut Rig, s: &Scenario) -> crate::Result<Vec<String>> {
    let k = kernel(rig, s).await?;
    let u = ui(rig, s).await?;
    Ok(verdict(&s.id, k, u))
}

/// Each scenario's own time budget in a group, the reset and the play together.
pub const CASE_SECS: f64 = 240.0;
/// The launch state of the scenarios' kernel parts (no browser).
pub const KERNEL: &str = "kernel";
/// The launch state of the scenarios' page parts.
pub const PAGE: &str = "page";

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// ONE LAUNCH FOR THE SCENARIOS (#925): a host, started once; each scenario is reset by calls
/// (the agents and canvases the last one made are deleted), never by a relaunch.
pub struct World {
    rig: Rig,
    all: Vec<Scenario>,
    /// What the last case made: (canvas, the agent that holds it, its id).
    made: Vec<(String, String, String)>,
}

/// What `s`'s calls make, in call order: (canvas, the holder, id). A `create` makes the agent its
/// record names; a `new_canvas` makes `canvas_<name>`, deleted through the same holder.
#[must_use]
pub fn made_by(s: &Scenario) -> Vec<(String, String, String)> {
    s.data
        .calls
        .iter()
        .filter_map(|c| {
            let id = match c.payload.get("type").and_then(Value::as_str)? {
                "create" => c
                    .payload
                    .pointer("/record/id")
                    .and_then(Value::as_str)?
                    .to_string(),
                "new_canvas" => {
                    format!("canvas_{}", c.payload.get("name").and_then(Value::as_str)?)
                }
                _ => return None,
            };
            Some((c.canvas.clone(), c.target.clone(), id))
        })
        .collect()
}

fn launch(state: &str) -> Fut<'_, World> {
    Box::pin(async move {
        let dir = DIR.get().ok_or("the scenarios' test dir is not set")?;
        let page = state == PAGE;
        let mut rig = Rig::new_as(dir, false, "scenarios")?;
        if page {
            // the page's own default view (no remembered choice), and the debug page hook
            rig.view = None;
            rig.page_hook = true;
        }
        rig.build(&[], None).await?;
        rig.make_home(None, "plug")?;
        let up = if page {
            rig.init(&[], &[], false).await
        } else {
            rig.start().await
        };
        if let Err(e) = up {
            rig.stop().await;
            return Err(e);
        }
        Ok(World {
            rig,
            all: load_all(&root_dir())?,
            made: Vec::new(),
        })
    })
}

fn reset<'a>(w: &'a mut World, _: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        // last made first: an agent a scenario made on a new canvas goes before that canvas does
        for (canvas, holder, id) in std::mem::take(&mut w.made).into_iter().rev() {
            let gone = w
                .rig
                .page_call(&canvas, &holder, json!({"type": "delete", "id": id}))
                .await?;
            if let Some(e) = gone.get("error") {
                return Err(format!("delete {id}: {e}").into());
            }
        }
        Ok(())
    })
}

fn play<'a>(w: &'a mut World, c: &'a Case) -> Fut<'a, ()> {
    Box::pin(async move {
        let s = w
            .all
            .iter()
            .find(|s| s.id == c.id)
            .ok_or_else(|| format!("{}: no such scenario", c.id))?
            .clone();
        w.made = made_by(&s);
        let fails = if w.rig.page_hook {
            scenario(&mut w.rig, &s).await?
        } else {
            kernel(&w.rig, &s).await?
        };
        if fails.is_empty() {
            Ok(())
        } else {
            Err(fails.join("\n").into())
        }
    })
}

fn end(mut w: World) -> Fut<'static, ()> {
    Box::pin(async move {
        w.rig.stop().await;
        Ok(())
    })
}

/// The scenarios named by the `cases:` of `dir`'s `test.yaml` on ONE launch of `state` ([`KERNEL`] or
/// [`PAGE`]): each its own pass or fail. A case that is not a scenario
/// folder is a failure of that case.
///
/// # Errors
/// The scenarios do not load.
pub async fn group(dir: &Path, state: &str) -> crate::Result<Vec<group::Outcome>> {
    let _ = DIR.set(dir.to_path_buf());
    let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(dir.join("test.yaml"))?)?;
    let cases: Vec<String> = spec
        .get("cases")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let all = load_all(&root_dir())?;
    let mut run = Vec::new();
    let mut out = Vec::new();
    for id in &cases {
        if all.iter().any(|s| &s.id == id) {
            run.push(Case::new(id, state, CASE_SECS));
        } else {
            out.push(group::Outcome {
                id: id.clone(),
                ok: false,
                note: format!("{id}: `cases:` names no scenario folder"),
            });
        }
    }
    out.extend(group::run(&run, launch, reset, play, end).await);
    Ok(out)
}
