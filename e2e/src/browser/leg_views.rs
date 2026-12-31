//! THE VIEW OF A CONNECTION (#1465, #1466): what the cases of the page's leg and of the coding CLI's leg share. The
//! rights a leg's reflect tells, as its view has to say them; the page's rights a case adds to its own tree; the view's
//! pictures.

use super::canvas::CANVAS;
use super::rig::Rig;
use crate::capture::png;
use crate::cdp::{Page, Rect};
use crate::ui::Ui;
use serde_json::{json, Map, Value};

/// The page reads and follows every agent of the tree, and sets the fields `update` of agent `id`: the lines on the
/// page's leg and on its host, in this tree (host stopped).
///
/// # Errors
/// A record is missing or cannot be written.
pub fn page_rights(rig: &Rig, id: &str, update: &[&str]) -> crate::Result<()> {
    for leg in ["web", "canvas_ws"] {
        let mut can = rig.host_record(leg).ok_or("no such record")?["can"].clone();
        can["kernel_state"] = json!({"call": ["reflect", "watch"]});
        can[id] = json!({"update": update});
        rig.patch_host_agent(leg, &json!({"can": can}))?;
    }
    Ok(())
}

fn names(v: &Value) -> Vec<String> {
    let all: Vec<String> = match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Value::Object(o) => o.keys().cloned().collect(),
        _ => Vec::new(),
    };
    if all.iter().any(|n| n == "*") {
        vec!["everything".to_string()]
    } else {
        all
    }
}

/// The rights of a reflect's `can` as a view says them ([`crate::ui::facts::Facts::rights`]): by agent, each line its
/// word and its names.
#[must_use]
pub fn rights_of(can: &Value) -> Value {
    let said = can
        .as_object()
        .into_iter()
        .flatten()
        .map(|(target, line)| {
            let lines: Vec<Vec<String>> = [
                ("may call", &line["call"]),
                ("may set", &line["update"]),
                ("may create", &line["create"]["what"]),
            ]
            .into_iter()
            .map(|(word, v)| (word, names(v)))
            .filter(|(_, n)| !n.is_empty())
            .map(|(word, n)| [vec![word.to_string()], n].concat())
            .collect();
            json!([target, lines])
        })
        .collect::<Vec<_>>();
    json!(said)
}

/// The view of `id` comes to say `want`, an object of facts by key and `rights`: whether it did, and both for the run's
/// record.
///
/// # Errors
/// The page's.
pub async fn says(ui: &Ui<'_>, id: &str, want: &Value) -> crate::Result<(bool, Value)> {
    let drawn = || async {
        let view = ui.facts(id);
        let mut now = Map::new();
        for key in want.as_object().into_iter().flatten().map(|(k, _)| k) {
            let said = match key.as_str() {
                "rights" => view.rights().await?,
                "count" => json!(view.count("rights").text().await?),
                k => json!(view.fact(k).text().await?),
            };
            now.insert(key.clone(), said);
        }
        Ok(Value::Object(now))
    };
    let ok = ui
        .until(10.0, || async {
            let now: crate::Result<Value> = drawn().await;
            Ok(now? == *want)
        })
        .await?;
    Ok((ok, json!({"agent": want, "view": drawn().await?})))
}

/// The cell of `id` set to `[x, y, w, h]`, drawn at that width; whether its view stands in it without a sideways scroll.
///
/// # Errors
/// The move was refused, or the page's.
pub async fn sized(rig: &Rig, ui: &Ui<'_>, id: &str, at: [i64; 4]) -> crate::Result<bool> {
    let [x, y, w, h] = at;
    rig.move_cell(CANVAS, id, &json!({"x": x, "y": y, "w": w, "h": h}))
        .await?;
    #[allow(clippy::cast_precision_loss)]
    let wide = w as f64;
    ui.expect("the cell at its size", 10.0, || async {
        Ok(ui
            .cell(id)
            .size()
            .await?
            .is_some_and(|[now, _]| (now - wide).abs() < 40.0))
    })
    .await?;
    Ok(ui
        .cell(id)
        .overflows()
        .await?
        .is_some_and(|[across, _]| !across))
}

/// The pictures of the cell of `id` as it is now, in both skins, the pointer away from it: `<name>-<dark|day>.png`
/// beside the run's other files.
///
/// # Errors
/// The skin was refused, the page's, or a file cannot be written.
pub async fn pictures(
    rig: &Rig,
    pg: &Page,
    ui: &Ui<'_>,
    id: &str,
    name: &str,
) -> crate::Result<()> {
    pg.mouse("mouseMoved", 1390.0, 880.0, 0, 0).await?;
    for skin in ["day", "dark"] {
        let r = rig
            .page_call(
                CANVAS,
                "kernel",
                json!({"type": "update_agent", "id": "skin", "skin": skin}),
            )
            .await?;
        if r.get("error").is_some() {
            return Err(format!("skin {skin}: {r}").into());
        }
        ui.expect(&format!("the {skin} skin"), 10.0, || async {
            Ok(ui.skin().await?.as_deref() == Some(skin))
        })
        .await?;
        pg.settled().await?;
        let Rect { x, y, w, h, .. } = ui
            .cell(id)
            .frame()
            .rect()
            .await?
            .ok_or("no cell to picture")?;
        let shot = pg
            .cdp("Page.captureScreenshot", json!({"format": "png", "clip": {"x": x - 12.0, "y": y - 12.0, "width": w + 24.0, "height": h + 24.0, "scale": 2}}))
            .await?;
        std::fs::write(
            rig.art.join(format!("{name}-{skin}.png")),
            png::base64(shot["data"].as_str().unwrap_or_default())?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rights_are_said_by_agent_a_star_as_everything() {
        let can = json!({
            "files": {"call": ["list", "read"]},
            "board": {"call": ["*"], "create": {"who": ["*"], "what": {"file_bridge.tools": {"root": "*"}}}},
            "skin": {"update": ["skin"]},
        });
        assert_eq!(
            rights_of(&can),
            json!([
                ["files", [["may call", "list", "read"]]],
                [
                    "board",
                    [
                        ["may call", "everything"],
                        ["may create", "file_bridge.tools"]
                    ]
                ],
                ["skin", [["may set", "skin"]]],
            ])
        );
        assert_eq!(rights_of(&Value::Null), json!([]));
    }
}
