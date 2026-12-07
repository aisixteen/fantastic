//! E69 column — the same cells in two layouts (owner 2026-10-11): a phone-wide
//! tab (under 768px) stacks the canvas's cells in ONE column; a desktop tab keeps
//! the free canvas rects (the canvas's state); the cell records carry no geometry.

use fantastic_e2e::browser::rig::{Rig, GEOMETRY};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "column", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const COLUMN_X: f64 = 0.0;
const COLUMN_W: f64 = 400.0;
/// The canvas the cells are on.
const CANVAS: &str = "canvas_root";
/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// A renderer that draws `html` into its frame body.
fn html_renderer(html: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n}}\n", serde_json::to_string(html).expect("a string is JSON"))
}

/// Where the phone draws cell `cell` in its column (its frame's own style): `{x, y, width, height}`, or `{}`.
async fn column_rect(pg: &Page, cell: &str) -> Result<Value> {
    let v = pg
        .js(&format!(
            "(()=>{{const e=document.querySelector('.agent-frame[data-id={cell}]'); return e ? {{x: parseFloat(e.style.left), y: parseFloat(e.style.top), width: parseFloat(e.style.width), height: parseFloat(e.style.height)}} : {{}}}})()"
        ))
        .await?;
    Ok(if v.is_object() { v } else { json!({}) })
}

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
    // the loader flushes the placed rects: the page has drawn them when it has settled
    pg.settled().await?;
    info.insert("phone_a".into(), left_top(&pg, "a").await?);
    info.insert("phone_b".into(), left_top(&pg, "b").await?);
    // the column is the phone's own layout: where it draws each cell
    info.insert("mobile_rects".into(), json!({"a": column_rect(&pg, "a").await?, "b": column_rect(&pg, "b").await?}));
    // the pin: B held on the screen's bottom, still there after the column scrolls
    if let Some(body) = pg.rect(".agent-frame[data-id=b] .frame-body").await? {
        // the head's chrome shows while the cell is pointed at
        pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": body.x + 20.0, "y": body.y + 20.0})).await?;
        pg.settled().await?;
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
    pg.settled().await?;
    info.insert("pinned_after_scroll".into(), pg.js(bottom).await?);
    info.insert("phone_a_after_scroll".into(), left_top(&pg, "a").await?);
    info.insert("a_top_after_scroll".into(), pg.js("document.querySelector('.agent-frame[data-id=a]').getBoundingClientRect().top").await?);
    rig.close_page(pg).await
}

async fn desktop(rig: &mut Rig, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    pg.until("document.querySelectorAll('.agent-frame').length === 2", 20.0).await?;
    // the sidebar comes after the frames and moves the canvas over once drawn: measure after it is drawn
    pg.until("(s => !!s && !s.hidden && s.getBoundingClientRect().width > 1)(document.getElementById('side'))", 20.0).await?;
    pg.settled().await?;
    // under load the cell is first drawn at a default rect and moves to its placed one when the
    // canvas has loaded the layout: wait until the cell sits where it was placed (the check then
    // reads it; a cell that never gets there is read as it is, and the check fails)
    pg.until("(e => !!e && parseFloat(e.style.left) === 900 && parseFloat(e.style.top) === 100)(document.querySelector('.agent-frame[data-id=a]'))", 20.0).await?;
    pg.settled().await?;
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
        rig.init(&[], &[], false).await?;
        rig.panel("a", "e69_a", [900, 100, 340, 240], &html_renderer("<p>A</p>"), "", STILL_PY, &json!({"display_name": "A"})).await?;
        rig.panel("b", "e69_b", [100, 500, 300, 200], &html_renderer("<p>B</p>"), "", STILL_PY, &json!({"display_name": "B"})).await?;
        phone(&mut rig, &mut info).await?;
        let mobile = info["mobile_rects"].as_object().cloned().unwrap_or_default();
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
        // the pin is the canvas's state (`place.pin`), written a moment after the click: waited for
        // the file system's own events (the canvas's state is saved in its folder) wake each
        // read; 10 s is the guard
        let watch = fantastic_e2e::fswatch::Watch::tree(&rig.state().join(fantastic_e2e::browser::rig::FOLDER));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while rig.pinned(CANVAS).await?.as_deref() != Some("b") {
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() || tokio::time::timeout(left, watch.event()).await.is_err() {
                break;
            }
        }
        r.push(("pin_saved_in_layout", rig.pinned(CANVAS).await?.as_deref() == Some("b")));
        desktop(&mut rig, &mut info).await?;
        let desk = nums(&info["desk_a"], 2);
        r.push(("canvas_kept", desk == [900.0, 100.0] && rig.rects(CANVAS).await?.get("a").map(|a| num_of(a, "x")) == Some(900.0)));
        // the records carry no geometry (neither the seed's keys nor the old ones)
        let records: Vec<Value> = ["a", "b"].iter().map(|id| rig.host_record(id).unwrap_or_else(|| json!({}))).collect();
        info.insert("records".into(), json!(records));
        r.push(("cells_carry_no_geometry", records.iter().all(|c| c.get("id").is_some() && GEOMETRY.iter().chain(&["width", "height"]).all(|k| c.get(*k).is_none()))));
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
