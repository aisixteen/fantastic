//! E69 column — the same cells in two layouts (owner 2026-10-11): a phone-wide
//! tab (under 768px) draws the canvas's cells as the columns of one dock; a desktop tab keeps
//! the free canvas rects (the canvas's state); the cell records carry no geometry.
//!
//! Why whole product: the page's width, under or over 768px, changes the layout of the same cells in a real browser, and the records stay free of geometry.

use fantastic_e2e::browser::rig::{Rig, GEOMETRY};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "column", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The least width the column view gives a column (`dock_styles.js`).
const COLUMN_MIN_W: f64 = 320.0;
/// The canvas the cells are on.
const CANVAS: &str = "canvas_root";
/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// A renderer that draws `html` into its frame body.
fn html_renderer(html: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = {};\n}}\n", serde_json::to_string(html).expect("a string is JSON"))
}

/// A leaf's box on the screen: `{x, y, width, height}`, or `{}`.
async fn leaf_rect(ui: &Ui<'_>, cell: &str) -> Result<Value> {
    Ok(ui.leaf(cell).rect().await?.map_or_else(|| json!({}), |r| json!({"x": r.x.round(), "y": r.y.round(), "width": r.w.round(), "height": r.h.round()})))
}

/// The array's first `n` entries as numbers (a missing or non-numeric one is NaN).
fn nums(v: &Value, n: usize) -> Vec<f64> {
    (0..n).map(|i| v.get(i).and_then(Value::as_f64).unwrap_or(f64::NAN)).collect()
}

async fn left_top(ui: &Ui<'_>, cell: &str) -> Result<Value> {
    Ok(ui.cell(cell).placed().await?.map_or_else(|| json!([]), |[x, y, w, _]| json!([x, y, w])))
}

async fn phone(rig: &mut Rig, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(390, 800, &[]).await?;
    let ui = Ui::new(&pg);
    ui.until(20.0, || async { Ok(ui.leaves().await?.len() == 2) }).await?;
    pg.settled().await?;
    info.insert("leaves".into(), json!(ui.leaves().await?));
    // the column view is one dock: each cell a column of it
    info.insert("mobile_rects".into(), json!({"a": leaf_rect(&ui, "a").await?, "b": leaf_rect(&ui, "b").await?}));
    info.insert("frames_drawn".into(), json!(ui.frames().await?.len()));
    rig.close_page(pg).await
}

async fn desktop(rig: &mut Rig, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    let ui = Ui::new(&pg);
    ui.until(20.0, || async { Ok(ui.frames().await?.len() == 2) }).await?;
    // the sidebar comes after the frames and moves the canvas over once drawn: measure after it is drawn
    let list = ui.agents_list();
    ui.until(20.0, || list.shown()).await?;
    pg.settled().await?;
    info.insert("desk_a".into(), left_top(&ui, "a").await?);
    rig.close_page(pg).await
}

fn num_of(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(f64::NAN)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.page_hook = true;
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
        r.push(("mobile_layout_made", has(&a) && has(&b) && info["frames_drawn"] == 0));
        // a split row: the columns side by side (one top), the first on the left, each at least the dock's minimum wide
        r.push(("one_row_of_columns", num_of(&a, "y") == num_of(&b, "y") && num_of(&a, "x") < num_of(&b, "x") && num_of(&a, "width") >= COLUMN_MIN_W && num_of(&b, "width") >= COLUMN_MIN_W));
        r.push(("columns_in_the_canvas_order", info["leaves"] == json!(["a", "b"])));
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
