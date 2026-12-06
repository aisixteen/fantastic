//! E159 agent_page — #848 B1: ANY agent whose bundle declares a `renderer` opens as a page at
//! its URL (`…/canvas_page/file/index.html?canvas=<id>`), not only a canvas.
//!
//! A `ram_store` (a renderer, no canvas) is made under the canvas. The page opened on it asks
//! the nearest ancestor that answers `renderer {id}` for the source (the canvas, for the agents
//! under it), draws the store's own view full page, and its socket is `/<id>/ws`: a real
//! `append` shows with no click.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "agent_page", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ID: &str = "e159_store";
const CANVAS: &str = "canvas_root";

/// JS: some row of the `store` view, drawn in the shadow root of a page-level host, says `text`.
fn row_is(text: &str) -> String {
    format!(
        "[...document.body.querySelectorAll('div')].some(h => h.shadowRoot && [...h.shadowRoot.querySelectorAll('.ro-view.store .body > div')].some(d => d.textContent.trim() === {}))",
        serde_json::to_string(text).unwrap_or_default()
    )
}

async fn body(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // the page of the AGENT (its own URL), not of the canvas
    pg.open(&rig.url_of(ID)).await?;
    r.set("1 the page draws the store's view", pg.until(&row_is("no rows yet"), 30.0).await?);
    r.set("2 it is the agent's page, not a canvas", pg.js_true("!document.getElementById('canvas') && !document.querySelector('.agent-frame')").await?);
    let got = rig.op(ID, json!({"type": "append", "rows": [{"text": "first e159"}, {"text": "second e159"}]})).await;
    info.insert("append".into(), got.clone());
    r.set("3 a real append shows by itself", pg.until(&row_is("OWNERS · 1 · 2 rows"), 30.0).await?);
    let errs = page_errors(&pg.logs());
    r.set("4 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let made = rig
        .op("kernel", json!({"type": "create_agent", "parent_id": CANVAS, "id": ID, "handler_module": "ram_store.tools", "meta": {"x": 40, "y": 40, "w": 520, "h": 360}}))
        .await;
    r.set("0 the store is made", made.get("error").is_none());
    let rp = rig.page(1200, 800, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_check_reads_the_store_view_in_a_page_level_shadow_root() {
        let js = row_is("no rows yet");
        assert!(js.contains("h.shadowRoot.querySelectorAll('.ro-view.store .body > div')"), "{js}");
        assert!(js.contains("\"no rows yet\""), "{js}");
    }
}
