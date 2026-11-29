//! E68 html_bundle — an html cell created, edited and bundled the way a coding
//! agent does it (owner 2026-10-09: "all same with html agent — creation, edit,
//! bundling"):
//!
//! a) double-click → `html` places an html cell with its starter body;
//! b) `set_html` sent to `<guid>|<cell>` through the host re-renders it;
//! c) its body (`get_html` gives back what (b) set) as a page folder bundle
//!    (`.fantastic/web/bundles/card_e68/`, `base: html_agent`, on disk before the page
//!    opens: a page loads its folder bundles when it opens) is a tile in the popup's
//!    `page · bundles` group;
//! d) that tile places an instance showing the body;
//! e) the edited cell of (b) keeps its own body.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E68_html_bundle`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::rig::{spot, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "html_bundle", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const NAME: &str = "card_e68";
const BODY_A: &str = "<div style='font:20px system-ui;color:#cde;padding:14px'>HTML-E68-A</div>";

fn bundle_yaml(body: &str) -> String {
    format!("base: html_agent\nsentence: A card (E68).\nhtml: |\n  {body}\n")
}

fn q(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

/// JS: the cell's rendered body contains `text` (an iframe's srcdoc or the cell's own DOM).
fn has(cell: &str, text: &str) -> String {
    let sel = format!(".agent-frame[data-id={}]", q(cell));
    format!(
        "(()=>{{const f=document.querySelector({}); if(!f) return false; const i=f.querySelector('iframe'); return ((i?.srcdoc||'')+(i?.contentDocument?.body?.innerHTML||'')+f.innerHTML).includes({})}})()",
        q(&sel),
        q(text)
    )
}

const CELLS: &str = "[...document.querySelectorAll('.agent-frame')].map(f=>f.dataset.id)";

async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    // a) created from the popup
    spot(&pg, 300.0, 260.0, "html").await?;
    let ok = pg.until(&format!("{CELLS}.some(id=>id.startsWith('html_'))"), 20.0).await?;
    let cell = pg.js(&format!("{CELLS}.find(id=>id.startsWith('html_'))")).await?.as_str().unwrap_or("").to_string();
    info.insert("cell".into(), json!(cell));
    r.push(("created".into(), ok && pg.until(&has(&cell, "an empty html panel"), 10.0).await?));
    // b) edited through the host, as a coding agent's send
    let guid = rig.page_guid();
    info.insert("set_html".into(), host_call(rig.port, &format!("{guid}|{cell}"), json!({"type": "set_html", "bytes": BODY_A})).await?);
    r.push(("edited".into(), pg.until(&has(&cell, "HTML-E68-A"), 15.0).await?));
    // c) bundled: the body as a page folder → a popup tile
    let got = host_call(rig.port, &format!("{guid}|{cell}"), json!({"type": "get_html"})).await?;
    r.push(("body_round_trips".into(), got.is_object() && got["html"] == BODY_A));
    for c in [1, 2] {
        pg.mouse("mousePressed", 900.0, 200.0, c, 0).await?;
        pg.mouse("mouseReleased", 900.0, 200.0, c, 0).await?;
    }
    pg.until("!!document.querySelector('.action-popup .tile')", 10.0).await?;
    let tiles = pg.js("[...document.querySelectorAll('.action-popup .tile[data-section=page_bundles] .lb')].map(e=>e.textContent)").await?;
    info.insert("page_bundle_tiles".into(), tiles.clone());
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
        // the page loads its folder bundles when it OPENS (the live page-bundle watch went with
        // `bundles_watch`, #620): the bundle is on disk before the page opens, with the body (b) sets
        let folder = rig.proj.join(".fantastic").join("web").join("bundles").join(NAME);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("bundle.yaml"), bundle_yaml(BODY_A))?;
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

    #[test]
    fn the_bundle_yaml_carries_the_body_as_a_block() {
        let v: Value = serde_yaml::from_str(&bundle_yaml(BODY_A)).unwrap();
        assert_eq!(v["base"], "html_agent");
        assert_eq!(v["html"].as_str().unwrap().trim_end(), BODY_A);
    }

    #[test]
    fn the_cell_probe_names_its_frame() {
        assert!(has("c1", "x").contains("\\\".agent-frame[data-id=\\\"c1\\\"]\\\"") || has("c1", "x").contains("data-id="));
    }
}
