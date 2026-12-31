//! What the browser cases of an agent's small view share (`client/agent_view.js`): the page's lines on the agents a case
//! opens, whether the view fits its cell, and its pictures in both skins.

use super::canvas::CANVAS;
use super::rig::Rig;
use crate::capture::png;
use crate::cdp::{Page, Rect};
use crate::ui::Ui;
use serde_json::{json, Value};

/// The page's connection may read and follow each of `agents`: the line in the case's own tree, under its web host's cap.
/// The host is stopped.
///
/// # Errors
/// A record is missing or cannot be written.
pub fn page_reads(rig: &Rig, agents: &[&str]) -> crate::Result<()> {
    for id in ["web", "canvas_ws"] {
        let mut can = rig.host_record(id).ok_or("no such record")?["can"].clone();
        for agent in agents {
            can[*agent] = json!({"call": ["reflect", "watch"]});
        }
        rig.patch_host_agent(id, &json!({"can": can}))?;
    }
    Ok(())
}

/// Whether cell `id` holds its view without a sideways scroll.
///
/// # Errors
/// The page's.
pub async fn fits(ui: &Ui<'_>, id: &str) -> crate::Result<bool> {
    let over = ui.cell(id).overflows().await?;
    Ok(over.is_some_and(|[across, _]| !across))
}

/// Cell `id` alone on the canvas and `size` (x, y, w, h) large.
///
/// # Errors
/// A call was refused, or the cell never got the size.
pub async fn alone(rig: &Rig, ui: &Ui<'_>, id: &str, size: [i64; 4]) -> crate::Result<()> {
    let [x, y, w, h] = size;
    super::reset::hide_except(rig, CANVAS, &[id]).await?;
    rig.move_cell(CANVAS, id, &json!({"x": x, "y": y, "w": w, "h": h}))
        .await?;
    ui.expect("the cell at its size", 10.0, || async {
        let now = ui.cell(id).size().await?;
        Ok(now.is_some_and(|[now, _]| (now - w as f64).abs() < 30.0))
    })
    .await
}

/// The pictures of cell `id` as it is now, from its top, the pointer away from it: `<name>-day.png` and
/// `<name>-dark.png` beside the run's files.
///
/// # Errors
/// A skin was refused, or the page gave no picture.
pub async fn pictures(
    rig: &Rig,
    pg: &Page,
    ui: &Ui<'_>,
    id: &str,
    name: &str,
) -> crate::Result<()> {
    ui.facts(id)
        .title()
        .eval("(e) => (e.scrollIntoView({block: 'end'}), true)")
        .await?;
    pg.mouse("mouseMoved", 1390.0, 880.0, 0, 0).await?;
    for skin in ["day", "dark"] {
        let set = json!({"type": "update_agent", "id": "skin", "skin": skin});
        let r = rig.page_call(CANVAS, "kernel", set).await?;
        if r.get("error").is_some() {
            return Err(format!("skin {skin}: {r}").into());
        }
        ui.expect(&format!("the {skin} skin"), 10.0, || async {
            Ok(ui.skin().await?.as_deref() == Some(skin))
        })
        .await?;
        pg.settled().await?;
        let at = ui.cell(id).frame().rect().await?;
        let Rect { x, y, w, h, .. } = at.ok_or("no cell to picture")?;
        let clip = json!({"x": x - 12.0, "y": y - 12.0, "width": w + 24.0, "height": h + 24.0, "scale": 2});
        let shot = pg
            .cdp(
                "Page.captureScreenshot",
                json!({"format": "png", "clip": clip}),
            )
            .await?;
        let bytes = png::base64(shot["data"].as_str().unwrap_or_default())?;
        std::fs::write(rig.art.join(format!("{name}-{skin}.png")), bytes)?;
    }
    Ok(())
}

/// The rights a reflect's `can` holds, as the view draws them: `[agent, what it may call]`, in their order.
#[must_use]
pub fn rights_of(reflect: &Value) -> Vec<(String, Vec<String>)> {
    let names = |v: &Value| -> Vec<String> {
        let all = v.as_array().into_iter().flatten();
        all.filter_map(Value::as_str).map(str::to_string).collect()
    };
    let can = reflect["can"].as_object().into_iter().flatten();
    can.map(|(target, line)| (target.clone(), names(&line["call"])))
        .collect()
}
