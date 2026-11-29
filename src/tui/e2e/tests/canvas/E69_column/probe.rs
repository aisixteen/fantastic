//! E69 column — the same cells in two layouts (owner 2026-10-11): a phone-wide
//! tab (under 768px) stacks the canvas's cells in ONE column; a desktop tab keeps
//! the free canvas rects; the cell records carry no geometry.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E69_column`.

use fantastic_e2e::browser::rig::{html_cell, Rig, GEOMETRY};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "column", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const COLUMN_X: f64 = 0.0;
const COLUMN_W: f64 = 400.0;

async fn left_top(pg: &Page, cell: &str) -> Result<Value> {
    let v = pg
        .js(&format!(
            "(()=>{{const e=document.querySelector('.agent-frame[data-id={cell}]'); return e ? [parseFloat(e.style.left), parseFloat(e.style.top), parseFloat(e.style.width)] : null}})()"
        ))
        .await?;
    Ok(if v.is_null() { json!([]) } else { v })
}

/// The array's first `n` entries as numbers (a missing or non-numeric one is NaN).
fn nums(v: &Value, n: usize) -> Vec<f64> {
    (0..n).map(|i| v.get(i).and_then(Value::as_f64).unwrap_or(f64::NAN)).collect()
}

fn len(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

async fn phone(rig: &mut Rig, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(390, 800, &[]).await?;
    pg.until("document.querySelectorAll('.agent-frame').length === 2", 20.0).await?;
    tokio::time::sleep(Duration::from_secs(2)).await; // the loader flushes the placed rects
    info.insert("phone_a".into(), left_top(&pg, "a").await?);
    info.insert("phone_b".into(), left_top(&pg, "b").await?);
    // the pin: B held on the screen's bottom, still there after the column scrolls
    if let Some(body) = pg.rect(".agent-frame[data-id=b] .frame-body").await? {
        // the head's chrome shows while the cell is pointed at
        pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": body.x + 20.0, "y": body.y + 20.0})).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let pin = pg.rect(".agent-frame[data-id=b] .frame-head .pin").await?;
    info.insert("pin_chip".into(), pin.map_or(Value::Null, |p| json!({"x": p.x, "y": p.y, "w": p.w, "h": p.h})));
    if let Some(p) = pin {
        let (x, y) = p.center();
        pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
        pg.mouse("mousePressed", x, y, 1, 0).await?;
        pg.mouse("mouseReleased", x, y, 1, 0).await?;
    }
    pg.until("document.querySelector('.agent-frame[data-id=b]')?.classList.contains('pinned')", 10.0).await?;
    let bottom = "(()=>{const r=document.querySelector('.agent-frame[data-id=b]').getBoundingClientRect(); return [Math.round(r.left), Math.round(r.bottom), Math.round(r.width)]})()";
    info.insert("pinned_at".into(), pg.js(bottom).await?);
    // the canvas as drawn (a headless window is at least ~500px wide)
    info.insert(
        "canvas_box".into(),
        pg.js("(()=>{const r=document.getElementById('canvas').getBoundingClientRect(); return [Math.round(r.width), Math.round(r.bottom)]})()").await?,
    );
    // the column fills the width edge to edge (the column is flat, owner 2026-10-12) and its chrome shows without hover
    info.insert("a_screen_w".into(), pg.js("Math.round(document.querySelector('.agent-frame[data-id=a]').getBoundingClientRect().width)").await?);
    info.insert("a_head_opacity".into(), pg.js("getComputedStyle(document.querySelector('.agent-frame[data-id=a] > .frame-head')).opacity").await?);
    // the wheel over A's head bar (no gutter now; an iframe takes its own wheel)
    let head = pg.rect(".agent-frame[data-id=a] > .frame-head").await?;
    let wheel_x = head.map_or(0.0, |h| h.x) + 12.0;
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": wheel_x, "y": head.map_or(0.0, |h| h.y) + 16.0, "deltaX": 0, "deltaY": 300})).await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    info.insert("pinned_after_scroll".into(), pg.js(bottom).await?);
    info.insert("phone_a_after_scroll".into(), left_top(&pg, "a").await?);
    info.insert("a_top_after_scroll".into(), pg.js("document.querySelector('.agent-frame[data-id=a]').getBoundingClientRect().top").await?);
    rig.close_page(pg).await
}

async fn desktop(rig: &mut Rig, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    pg.until("document.querySelectorAll('.agent-frame').length === 2", 20.0).await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    info.insert("desk_a".into(), left_top(&pg, "a").await?);
    rig.close_page(pg).await
}

fn num_of(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(f64::NAN)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut r: Vec<(&str, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        rig.init(&[html_cell("a", "A", 900, 100, "<p>A</p>", 340, 240), html_cell("b", "B", 100, 500, "<p>B</p>", 300, 200)], &[], false).await?;
        phone(&mut rig, &mut info).await?;
        let mobile = rig.rects("mobile");
        info.insert("mobile_rects".into(), Value::Object(mobile.clone()));
        let (a, b) = (mobile.get("a").cloned().unwrap_or(json!({})), mobile.get("b").cloned().unwrap_or(json!({})));
        let has = |v: &Value| fantastic_e2e::value::truthy(v);
        r.push(("mobile_layout_made", has(&a) && has(&b)));
        r.push(("one_column", [&a, &b].iter().all(|x| num_of(x, "x") == COLUMN_X && num_of(x, "width") == COLUMN_W)));
        r.push((
            "stacked_no_overlap",
            has(&a)
                && has(&b)
                && (num_of(&a, "y") + num_of(&a, "height") <= num_of(&b, "y") || num_of(&b, "y") + num_of(&b, "height") <= num_of(&a, "y")),
        ));
        r.push(("drawn_in_column", nums(&info["phone_a"], 1) == [COLUMN_X] && len(&info["phone_a"]) >= 1 && nums(&info["phone_b"], 1) == [COLUMN_X] && len(&info["phone_b"]) >= 1));
        let (pa, ps) = (&info["pinned_at"], &info["pinned_after_scroll"]);
        let cb = nums(&info["canvas_box"], 2);
        let (cw, cbottom) = (if cb[0].is_nan() { 0.0 } else { cb[0] }, if cb[1].is_nan() { 0.0 } else { cb[1] });
        let pn = nums(pa, 3);
        r.push(("pinned_on_screen_bottom", len(pa) == 3 && pn[0] == 8.0 && (pn[1] - (cbottom - 8.0)).abs() <= 2.0 && (pn[2] - (cw - 16.0)).abs() <= 1.0));
        r.push(("column_full_width", info["a_screen_w"].is_number() && (info["a_screen_w"].as_f64().unwrap_or(f64::NAN) - cw).abs() <= 2.0));
        r.push(("chrome_always_shown", info["a_head_opacity"] == "1"));
        r.push(("column_scrolled", info["a_top_after_scroll"].is_number() && info["a_top_after_scroll"].as_f64().unwrap_or(f64::NAN) < 0.0));
        r.push(("pin_holds_while_scrolling", ps == pa));
        // the layout is written a moment after the pin (the loader's flush): waited for
        for _ in 0..40 {
            if rig.pinned("mobile").as_deref() == Some("b") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        r.push(("pin_saved_in_layout", rig.pinned("mobile").as_deref() == Some("b")));
        desktop(&mut rig, &mut info).await?;
        let desk = nums(&info["desk_a"], 2);
        r.push(("canvas_kept", desk == [900.0, 100.0] && rig.rects("canvas").get("a").map(|a| num_of(a, "x")) == Some(900.0)));
        r.push(("cells_carry_no_geometry", rig.cells().iter().all(|c| GEOMETRY.iter().all(|k| c.get(*k).is_none()))));
        Ok(())
    }
    .await;
    rig.stop().await;
    println!("{}", serde_json::to_string_pretty(&info)?);
    res?;
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect();
    Ok(rig.finish(ok, &if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) }))
}
