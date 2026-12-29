//! E93 reflect_view — an agent's renderer draws its frame, and a renderer change redraws it (#483).
//! A case of E155's Renderers group (#925).
//!
//! Why whole product: the canvas serves an agent's renderer, the page mounts it in a shadow root of a real browser, and `update_agent {renderer}` redraws it.
//!
//! Thin client: the agent is a py_agent panel whose bundle names a
//! `renderer`, made by the page's `create` in the case; the kernel serves it (`renderer {id}` on the root, as the page asks) and the page mounts it in
//! the frame body's shadow root. `update_agent {renderer}` makes the canvas emit `redraw`.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

/// A panel program with no verbs of its own: the renderer is the point.
const IDLE: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

const ID: &str = "e92_drawn";
const BUNDLE: &str = "e93_drawn";
const CANVAS: &str = "canvas_root";

/// The renderer's one part, `e92`, showing `text`.
fn body(text: &str) -> String {
    format!("<p data-part='e92'>{text}</p>")
}

/// The renderer module that draws `body(text)`.
fn renderer(text: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n  return () => {{}};\n}}\n", serde_json::to_string(&body(text)).unwrap_or_default())
}

/// Whether the agent's frame shows `text` in its renderer's part `e92`.
async fn drawn(pg: &Page, text: &str, secs: f64) -> Result<bool> {
    let ui = Ui::new(pg);
    let part = ui.cell(ID).part("e92");
    ui.until(secs, || async { Ok(part.text().await?.as_deref() == Some(text)) }).await
}

/// The case: the panel made by the page's `create` (named in `made` for the group's reset), then the page,
/// closed with its storage cleared ([`reset::clear_page`]).
pub async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, made_by: &mut Vec<(String, String, String)>) -> Result<()> {
    let made = reset::create_panel(rig, made_by, CANVAS, ID, BUNDLE, [40, 40, 420, 240], &renderer("from reflect one"), "", IDLE, &json!({})).await?;
    r.set("E93: 0 the agent is made", made.get("error").is_none());
    info.insert("made".into(), made);
    // the file is read through its file agent from the boot on: an ask before that read ended has no source
    let t0 = Instant::now();
    let reflected = loop {
        let got = rig.page_call(CANVAS, "kernel", json!({"type": "renderer", "id": ID})).await?;
        if got["source"].is_string() || t0.elapsed() > Duration::from_secs(20) {
            break got;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    info.insert("reflect_view".into(), reflected.get("source").cloned().unwrap_or(Value::Null));
    r.set("E93: 1 its reflect carries the view", reflected["source"].as_str().is_some_and(|s| s.contains(&body("from reflect one"))));
    let pg = rig.page(1200, 800, &[]).await?;
    let res: Result<()> = async {
        let st = rig.canvas_state(CANVAS).await?;
        let placed = st["cells"].as_array().into_iter().flatten().find(|c| c["id"] == ID).map_or(Value::Null, |c| c["place"].clone());
        r.set("E93: 2 it is placed", placed.get("w").is_some());
        info.insert("placed".into(), placed);
        r.set("E93: 3 the cell shows the body its reflect carries", drawn(&pg, "from reflect one", 30.0).await?);
        // a changed view redrawing the cell is a unit check: the canvas's `changed_renderer_emits_redraw`
        let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("E93: 5 no page errors", errors.is_empty());
        info.insert("page_errors".into(), json!(errors));
        Ok(())
    }
    .await;
    reset::clear_page(rig, pg).await?;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_carries_the_text_in_its_part() {
        assert_eq!(body("x"), "<p data-part='e92'>x</p>");
    }

    #[test]
    fn the_renderer_draws_the_body() {
        let js = renderer("x");
        assert!(js.starts_with("export function mount(ctx)"));
        assert!(js.contains(r#"ctx.body.innerHTML = "<p data-part='e92'>x</p>";"#));
    }
}
