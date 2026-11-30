//! E93 reflect_view — a host bundle agent's html view is drawn from its reflect (#483).
//!
//! The Rust twin of `probe.py` (#779 wave 5b). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E93_reflect_view`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::dev_surface::frame_eval;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "reflect_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ID: &str = "e92_drawn";

fn body(text: &str) -> String {
    format!("<p id='e92'>{text}</p>")
}

/// Whether some frame of the page shows `text` in the cell's `#e92`.
async fn drawn(pg: &Page, text: &str, secs: f64) -> Result<bool> {
    let expr = "(document.getElementById('e92')?.textContent||'')";
    for _ in 0..((secs * 5.0) as u64) {
        if frame_eval(pg, expr, None).await?.iter().any(|v| v.as_str() == Some(text)) {
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(false)
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let guid = rig.page_guid();
    let made = host_call(
        rig.port,
        "kernel",
        json!({
            "type": "create_agent", "parent_id": "user", "id": ID, "handler_module": "ram_store.tools",
            "callable_by": {"user": ["reflect", "watch"]}, "view": {"kind": "html", "bytes": body("from reflect one"), "calls": ["reflect"]}}),
    )
    .await?;
    r.set("0 the agent is made", made.get("error").is_none());
    let reflected = host_call(rig.port, ID, json!({"type": "reflect", "tree": "none"})).await?;
    info.insert("reflect_view".into(), reflected.get("view").cloned().unwrap_or(Value::Null));
    r.set("1 its reflect carries the view", reflected["view"]["bytes"] == json!(body("from reflect one")));
    let pg = rig.page(1200, 800, &[]).await?;
    let res: Result<()> = async {
        let placed = host_call(rig.port, &format!("{guid}|view_root"), json!({"type": "place", "backend_id": ID, "x": 40, "y": 40, "width": 420, "height": 240})).await?;
        r.set("2 it is placed", placed.get("placed").is_some());
        r.set("3 the cell shows the body its reflect carries", drawn(&pg, "from reflect one", 30.0).await?);
        host_call(rig.port, "kernel", json!({"type": "update_agent", "id": ID, "view": {"kind": "html", "bytes": body("from reflect two"), "calls": ["reflect"]}})).await?;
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
}
