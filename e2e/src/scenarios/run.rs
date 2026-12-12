//! THE SHARED BODIES of the scenarios (#924): one function of a scenario for each layer, and
//! [`scenario`] for both. Every failure starts with the scenario id; a kernel pass with a UI
//! failure says that the page's input path is broken.

use super::{steps, subset, Scenario};
use crate::browser::ordered_checks::page_errors;
use crate::browser::page_hook;
use crate::browser::rig::Rig;
use crate::ui::Ui;
use serde_json::Value;

/// The KERNEL PART: the scenario's calls in order, each answer held to its `expect`, then each
/// canvas's state held to `expect.state`. No browser. The failures, each naming the scenario.
///
/// # Errors
/// A call could not be made (the socket, the time), as opposed to a wrong answer.
pub async fn kernel(rig: &Rig, s: &Scenario) -> crate::Result<Vec<String>> {
    let mut out = Vec::new();
    for (i, c) in s.data.calls.iter().enumerate() {
        let what = format!("call {} ({} {})", i + 1, c.target, c.payload.get("type").and_then(Value::as_str).unwrap_or("?"));
        let reply = rig.web_call(&c.canvas, &c.target, c.payload.clone()).await?;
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
pub fn answer_problem(id: &str, what: &str, expect: Option<&Value>, reply: &Value) -> Option<String> {
    match expect {
        Some(w) => subset(w, reply).err().map(|e| format!("{id} kernel: {what}: {e}")),
        None => reply.get("error").map(|e| format!("{id} kernel: {what}: refused: {e}")),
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
                out.push(format!("{} UI step: {e}", s.id));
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
    out.extend(errs.into_iter().map(|e| format!("{} UI: page error: {e}", s.id)));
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
        out.push(format!("{id}: the kernel part passed and the UI part failed: the page's input path is broken"));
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
