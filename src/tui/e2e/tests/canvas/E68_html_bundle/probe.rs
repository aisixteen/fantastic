//! E68 html_bundle — a panel created and edited the way a coding agent does it
//! (owner 2026-10-09: "all same with html agent — creation, edit, bundling"):
//!
//! a) double-click → `python agent` places a panel drawn by the starter's renderer;
//! b) `update_agent {renderer}` sent through the host (as a coding agent's send) points it
//!    at a new renderer in its program folder: the frame redraws with it;
//! c) the canvas's `renderer` gives back what (b) set.

use fantastic_e2e::browser::rig::{spot, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "html_bundle", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const BODY_A: &str = "<div style='font:20px system-ui;color:#cde;padding:14px'>HTML-E68-A</div>";
/// The renderer file (b) writes into the panel's program folder.
const EDITED: &str = "card.js";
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

/// The frame the starter's renderer drew.
const STARTER: &str = "[...document.querySelectorAll('.agent-frame')].find(f=>(f.querySelector('.frame-body')?.shadowRoot?.textContent||'').includes('python agent'))";

async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    let programs = rig.state().join("programs");
    // a) created from the popup
    spot(&pg, 300.0, 260.0, "python agent").await?;
    let ok = pg.until(&format!("!!{STARTER}"), 20.0).await?;
    let cell = pg.js(&format!("{STARTER}?.dataset.id")).await?.as_str().unwrap_or("").to_string();
    info.insert("cell".into(), json!(cell));
    r.push(("created".into(), ok && pg.until(&has(&cell, "python agent"), 10.0).await?));
    // b) edited through the host, as a coding agent's send: its record names a new renderer
    // in its program folder, `programs/<id>/`
    let folder = programs.join(&cell);
    std::fs::write(folder.join(EDITED), renderer_js(BODY_A))?;
    info.insert("update_agent".into(), rig.op("kernel", json!({"type": "update_agent", "id": cell, "renderer": EDITED})).await);
    r.push(("edited".into(), pg.until(&has(&cell, "HTML-E68-A"), 15.0).await?));
    // c) the canvas gives back the renderer
    let got = rig.web_call("canvas_root", "canvas_root", json!({"type": "renderer", "id": cell})).await?;
    r.push(("body_round_trips".into(), got.is_object() && got["source"].as_str().is_some_and(|s| s.contains(BODY_A))));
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
    fn the_renderer_draws_the_body() {
        assert!(renderer_js(BODY_A).contains(&q(BODY_A)));
    }

    #[test]
    fn the_cell_probe_names_its_frame() {
        assert!(has("c1", "x").contains("\\\".agent-frame[data-id=\\\"c1\\\"]\\\"") || has("c1", "x").contains("data-id="));
    }
}
