//! E275 agent_page — #848 B1: ANY agent whose bundle declares a `renderer` opens as a page at
//! its URL (`…/canvas_page/file/index.html?canvas=<id>`), not only a canvas. A case of E155's
//! Renderers group (#925).
//!
//! Why whole product: the page is opened at the agent's own URL in a real browser and the renderer served by the canvas draws the store's view full page.
//!
//! A `ram_store` (a renderer, no canvas) is seeded under the canvas at the group's launch
//! ([`seed`]). The page opened on it asks the nearest ancestor that answers `renderer {id}` for
//! the source (the canvas, for the agents under it), and draws the store's own view full page.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const ID: &str = "e159_store";
const CANVAS: &str = "canvas_root";

/// The store: a seeded child of the canvas, placed by its x/y/w/h.
pub fn seed() -> Value {
    json!({"id": ID, "handler_module": "ram_store.tools", "x": 40, "y": 40, "w": 520, "h": 360})
}

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // the page of the AGENT (its own URL), not of the canvas
    pg.open(&rig.url_of(ID)).await?;
    let ui = Ui::new(pg);
    r.set("E275: 1 the page draws the store's view", ui.until(30.0, || async { Ok(ui.store_rows().await?.iter().any(|d| d == "no rows yet")) }).await?);
    r.set("E275: 2 it is the agent's page, not a canvas", !ui.is_canvas_page().await?);
    let errs = page_errors(&pg.logs());
    r.set("E275: 4 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

/// The case: the store seeded at the launch is made (the canvas holds it, placed), then its own page.
/// The page closes with its storage cleared ([`reset::clear_page`]), for the next case.
pub async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let placed = rig.rects(CANVAS).await?.get(ID).cloned().unwrap_or(Value::Null);
    info.insert("placed".into(), placed.clone());
    r.set("E275: 0 the store is made", placed.get("w").is_some());
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}
