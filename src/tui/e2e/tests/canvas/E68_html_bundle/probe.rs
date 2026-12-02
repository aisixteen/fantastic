//! E68 html_bundle — a panel created, edited and bundled the way a coding agent does it
//! (owner 2026-10-09: "all same with html agent — creation, edit, bundling"):
//!
//! a) double-click → `python agent` places a panel drawn by the starter's renderer;
//! b) `update_agent {renderer}` sent through the host (as a coding agent's send) points it
//!    at a new renderer in its bundle folder: the frame redraws with it;
//! c) its renderer (the canvas's `renderer` gives back what (b) set) as a folder bundle
//!    (`.fantastic/bundles/card_e68/`, `base: py_agent`, the renderer drawing that body,
//!    on disk before the page opens) is a tile in the popup's `host · bundles` group;
//! d) that tile places an instance showing the body;
//! e) the edited cell of (b) keeps its own body.

use fantastic_e2e::browser::rig::{spot, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "html_bundle", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const NAME: &str = "card_e68";
const BODY_A: &str = "<div style='font:20px system-ui;color:#cde;padding:14px'>HTML-E68-A</div>";
/// The renderer file (b) writes into the panel's bundle folder.
const EDITED: &str = "card.js";
/// A program with no verbs and no web handlers: the card only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// A renderer that draws `body` into its frame body.
fn renderer_js(body: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n}}\n", q(body))
}

fn q(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

/// JS: the cell's rendered body contains `text` (its frame body's shadow root, or the frame's own DOM).
fn has(cell: &str, text: &str) -> String {
    let sel = format!(".agent-frame[data-id={}]", q(cell));
    format!(
        "(()=>{{const f=document.querySelector({}); if(!f) return false; return ((f.querySelector('.frame-body')?.shadowRoot?.innerHTML||'')+f.innerHTML).includes({})}})()",
        q(&sel),
        q(text)
    )
}

const CELLS: &str = "[...document.querySelectorAll('.agent-frame')].map(f=>f.dataset.id)";
/// The frame the starter's renderer drew.
const STARTER: &str = "[...document.querySelectorAll('.agent-frame')].find(f=>(f.querySelector('.frame-body')?.shadowRoot?.textContent||'').includes('python agent'))";

async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    let bundles = rig.state().join("bundles");
    // a) created from the popup
    spot(&pg, 300.0, 260.0, "python agent").await?;
    let ok = pg.until(&format!("!!{STARTER}"), 20.0).await?;
    let cell = pg.js(&format!("{STARTER}?.dataset.id")).await?.as_str().unwrap_or("").to_string();
    info.insert("cell".into(), json!(cell));
    r.push(("created".into(), ok && pg.until(&has(&cell, "python agent"), 10.0).await?));
    // b) edited through the host, as a coding agent's send: its record names a new renderer
    // its record reaches the disk after the create settled (the store writes it async)
    let mut rec = rig.host_record(&cell);
    for _ in 0..40 {
        if rec.is_some() || cell.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        rec = rig.host_record(&cell);
    }
    let folder = rec.and_then(|rec| rec["handler_module"].as_str().map(|b| bundles.join(b)));
    if let Some(f) = &folder {
        std::fs::write(f.join(EDITED), renderer_js(BODY_A))?;
    }
    info.insert("update_agent".into(), rig.op("kernel", json!({"type": "update_agent", "id": cell, "renderer": EDITED})).await);
    r.push(("edited".into(), folder.is_some() && pg.until(&has(&cell, "HTML-E68-A"), 15.0).await?));
    // c) bundled: the body as a folder bundle → a popup tile
    let got = rig.web_call("canvas_root", "canvas_root", json!({"type": "renderer", "id": cell})).await?;
    r.push(("body_round_trips".into(), got.is_object() && got["source"].as_str().is_some_and(|s| s.contains(BODY_A))));
    for c in [1, 2] {
        pg.mouse("mousePressed", 900.0, 200.0, c, 0).await?;
        pg.mouse("mouseReleased", 900.0, 200.0, c, 0).await?;
    }
    pg.until("!!document.querySelector('.action-popup .tile')", 10.0).await?;
    let tiles = pg.js("[...document.querySelectorAll('.action-popup .tile[data-section=bundles] .lb')].map(e=>e.textContent)").await?;
    info.insert("bundle_tiles".into(), tiles.clone());
    r.push(("bundle_is_a_tile".into(), tiles.as_array().is_some_and(|a| a.iter().any(|t| t == NAME))));
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    // d) placed from the popup, showing the body
    spot(&pg, 900.0, 200.0, NAME).await?;
    let starts = format!("{CELLS}.some(id=>id.startsWith({}))", q(&format!("{NAME}_")));
    pg.until(&starts, 15.0).await?;
    let inst = pg.js(&format!("{CELLS}.find(id=>id.startsWith({}))", q(&format!("{NAME}_")))).await?.as_str().unwrap_or("").to_string();
    info.insert("instance".into(), json!(inst));
    r.push(("instance_placed".into(), !inst.is_empty() && pg.until(&has(&inst, "HTML-E68-A"), 15.0).await?));
    // e) the edited cell keeps its own body
    r.push(("own_body_kept".into(), pg.js_true(&has(&cell, "HTML-E68-A")).await?));
    info.insert("page_errors".into(), json!(pg.logs().into_iter().take(5).collect::<Vec<_>>()));
    rig.close_page(pg).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        // the bundle is on disk before the page opens, its renderer drawing the body (b) sets
        rig.panel_bundle(NAME, &renderer_js(BODY_A), "", STILL_PY)?;
        run(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| k.as_str()).collect();
    Ok(rig.finish(ok, &if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_e2e::browser::rig::panel_bundle_yaml;

    #[test]
    fn the_bundle_is_a_py_agent_drawing_the_body() {
        let v: Value = serde_yaml::from_str(&panel_bundle_yaml(NAME, "").unwrap()).unwrap();
        assert_eq!(v["base"], "py_agent");
        assert_eq!(v["record"]["renderer"], "renderer.js");
        assert!(renderer_js(BODY_A).contains(&q(BODY_A)));
    }

    #[test]
    fn the_cell_probe_names_its_frame() {
        assert!(has("c1", "x").contains("\\\".agent-frame[data-id=\\\"c1\\\"]\\\"") || has("c1", "x").contains("data-id="));
    }
}
