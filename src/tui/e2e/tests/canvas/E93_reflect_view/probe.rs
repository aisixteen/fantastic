//! E93 reflect_view — an agent's renderer draws its frame, and a renderer change redraws it (#483).
//!
//! Thin client (canvas spec §1.5): the agent is a py_agent panel whose bundle names a
//! `renderer`; the canvas serves it (`web_call renderer {id}`) and the page mounts it in
//! the frame body's shadow root. `update_agent {renderer}` makes the canvas emit `redraw`.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "reflect_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A panel program with no verbs of its own: the renderer is the point.
const IDLE: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

const ID: &str = "e92_drawn";
const BUNDLE: &str = "e93_drawn";
const CANVAS: &str = "canvas_root";
const TWO: &str = "renderer_two.js";

fn body(text: &str) -> String {
    format!("<p id='e92'>{text}</p>")
}

/// The renderer module that draws `body(text)`.
fn renderer(text: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n  return () => {{}};\n}}\n", serde_json::to_string(&body(text)).unwrap_or_default())
}

/// Whether some frame of the page shows `text` in its renderer's `#e92` (each frame body's shadow root).
async fn drawn(pg: &Page, text: &str, secs: f64) -> Result<bool> {
    let expr = format!(
        "[...document.querySelectorAll('.agent-frame .frame-body')].some(b=>(b.shadowRoot?.getElementById('e92')?.textContent||'')==={})",
        json!(text)
    );
    for _ in 0..((secs * 5.0) as u64) {
        if pg.js_true(&expr).await? {
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(false)
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let made = rig.panel(ID, BUNDLE, [40, 40, 420, 240], &renderer("from reflect one"), "", IDLE, &json!({})).await?;
    r.set("0 the agent is made", made.get("error").is_none());
    info.insert("made".into(), made);
    let reflected = rig.web_call(CANVAS, CANVAS, json!({"type": "renderer", "id": ID})).await?;
    info.insert("reflect_view".into(), reflected.get("source").cloned().unwrap_or(Value::Null));
    r.set("1 its reflect carries the view", reflected["source"].as_str().is_some_and(|s| s.contains(&body("from reflect one"))));
    let pg = rig.page(1200, 800, &[]).await?;
    let res: Result<()> = async {
        let st = rig.canvas_state(CANVAS).await?;
        let placed = st["cells"].as_array().into_iter().flatten().find(|c| c["id"] == ID).map_or(Value::Null, |c| c["place"].clone());
        r.set("2 it is placed", placed.get("w").is_some());
        info.insert("placed".into(), placed);
        r.set("3 the cell shows the body its reflect carries", drawn(&pg, "from reflect one", 30.0).await?);
        std::fs::write(rig.proj.join(".fantastic/bundles").join(BUNDLE).join(TWO), renderer("from reflect two"))?;
        let upd = rig.op("kernel", json!({"type": "update_agent", "id": ID, "renderer": TWO})).await;
        info.insert("update".into(), upd);
        r.set("4 a changed view redraws the cell", drawn(&pg, "from reflect two", 30.0).await?);
        let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("5 no page errors", errors.is_empty());
        info.insert("page_errors".into(), json!(errors));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    let mut r = Checks::new();
    let mut info = Map::new();
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_carries_the_text_in_its_probe_id() {
        assert_eq!(body("x"), "<p id='e92'>x</p>");
    }

    #[test]
    fn the_renderer_draws_the_body() {
        let js = renderer("x");
        assert!(js.starts_with("export function mount(ctx)"));
        assert!(js.contains(r#"ctx.body.innerHTML = "<p id='e92'>x</p>";"#));
    }
}
