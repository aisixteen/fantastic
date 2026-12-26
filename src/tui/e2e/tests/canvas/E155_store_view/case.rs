//! E155 store_view — the canvas store view over an empty `ram_store.tools` (#505): a case of
//! this folder's Renderers group (#925, `probe.rs`).
//!
//! Why whole product: the canvas draws the store bundle's renderer in a real browser over an empty `ram_store.tools`, a seeded child of the canvas.
//!
//! The store is a child of the canvas seeded at the group's launch ([`seed`]; the canvas places
//! it); its frame draws the store bundle's renderer, which reads the empty store. The dump shape
//! and the verbs are unit tests of fantastic-ram-store.
//!
//! r1 to r3 (#1251): the view's model reads the store again by itself. A row appended from
//! outside the page is drawn live; one appended while the page's socket is down is drawn once
//! the socket is back; one whose event the page never got is drawn when the page is told events
//! were dropped; one appended while the cell is closed is drawn when the cell is shown again
//! ([`resume::resumes`]).

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::resume;
use fantastic_e2e::browser::host_view::{lines, shown, until_line};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const ID: &str = "e155_store";
const VIEW: &str = "store";
const CANVAS: &str = "canvas_root";

/// The store: a seeded child of the canvas, placed by its x/y/w/h; no grant fields.
pub fn seed() -> Value {
    json!({"id": ID, "handler_module": "ram_store.tools", "x": 40, "y": 40, "w": 520, "h": 360})
}

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let placed = rig.rects(CANVAS).await?.get(ID).cloned().unwrap_or(Value::Null);
    info.insert("placed".into(), placed.clone());
    r.set("E155: 0b it is placed", placed.get("w").is_some());
    r.set("E155: 0c the view reads the empty store", until_line(pg, VIEW, |t| t == "no rows yet", 30.0).await?);
    shown(info, "view_rows", &lines(pg, VIEW).await?);
    // r1 to r3: rows appended from outside the page; the view's head line counts them
    let found = resume::resumes(
        rig,
        pg,
        CANVAS,
        ID,
        |n| async move {
            let got = rig.cell_call(ID, json!({"type": "append", "rows": [{"id": n, "content": format!("row {n}")}]})).await?;
            match got.get("error") {
                Some(e) => Err(format!("{ID} append: {e}").into()),
                None => Ok(()),
            }
        },
        |n| async move { Ok(lines(pg, VIEW).await?.contains(&format!("OWNERS · 1 · {n} rows"))) },
    )
    .await?;
    for (name, ok) in found.named("E155: r", "the store view") {
        r.set(&name, ok);
    }
    shown(info, "view_rows_resumed", &lines(pg, VIEW).await?);
    let errs = page_errors(&pg.logs());
    r.set("E155: 5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

/// The case: the canvas page at 1200 x 800, its store's frame the one shown.
/// The page closes with its storage cleared ([`reset::clear_page`]), for the next case.
pub async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}
