//! E69 column — the same cells in two layouts (owner 2026-10-11): a phone-wide
//! tab (under 768px) draws the canvas's cells as the columns of one dock; a desktop tab keeps
//! the free canvas rects (the canvas's state); the cell records carry no geometry.
//!
//! Why whole product: the page's width, under or over 768px, changes the layout of the same cells in a real browser, and the records stay free of geometry.
//!
//! It runs once in each Chrome run its registry tag lists (#926), and the check names carry the
//! run: `wide` (1400 x 900) is the desktop tab, the frames at the canvas rects; `narrow`
//! (390 x 844, col forced) is the phone tab, the columns of one dock. Each run reads the records
//! after its page (no layout writes geometry back), and the narrow run reads the canvas state
//! after the column view was drawn (the column view is never written back).

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{Rig, GEOMETRY};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::ui_registry::{self, Driver, Run};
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

fn num_of(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(f64::NAN)
}

/// The phone tab (the narrow run): the column view is one dock, each cell a column of it.
async fn phone(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    ui.until(20.0, || async { Ok(ui.leaves().await?.len() == 2) }).await?;
    pg.settled().await?;
    let leaves = ui.leaves().await?;
    let (a, b) = (leaf_rect(&ui, "a").await?, leaf_rect(&ui, "b").await?);
    let frames = ui.frames().await?.len();
    info.insert(format!("{tag} leaves"), json!(leaves));
    info.insert(format!("{tag} mobile_rects"), json!({"a": a, "b": b}));
    info.insert(format!("{tag} frames_drawn"), json!(frames));
    let has = |v: &Value| fantastic_e2e::value::truthy(v);
    r.set(&format!("{tag}: mobile_layout_made"), has(&a) && has(&b) && frames == 0);
    // a split row: the columns side by side (one top), the first on the left, each at least the dock's minimum wide
    r.set(
        &format!("{tag}: one_row_of_columns"),
        num_of(&a, "y") == num_of(&b, "y") && num_of(&a, "x") < num_of(&b, "x") && num_of(&a, "width") >= COLUMN_MIN_W && num_of(&b, "width") >= COLUMN_MIN_W,
    );
    r.set(&format!("{tag}: columns_in_the_canvas_order"), leaves == ["a", "b"]);
    // the desktop half of canvas_kept reads a frame's place, which the column view does not draw:
    // here the canvas state alone, read after the columns were drawn (never written back)
    r.set(&format!("{tag}: canvas_kept (the state, after the column view)"), rig.rects(CANVAS).await?.get("a").map(|a| num_of(a, "x")) == Some(900.0));
    Ok(())
}

/// The desktop tab (the wide run): the frames at the canvas rects.
async fn desktop(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let ui = Ui::new(pg);
    ui.until(20.0, || async { Ok(ui.frames().await?.len() == 2) }).await?;
    // the sidebar comes after the frames and moves the canvas over once drawn: measure after it is drawn
    let list = ui.agents_list();
    ui.until(20.0, || list.shown()).await?;
    pg.settled().await?;
    let desk_a = left_top(&ui, "a").await?;
    info.insert(format!("{tag} desk_a"), desk_a.clone());
    r.set(&format!("{tag}: canvas_kept"), nums(&desk_a, 2) == [900.0, 100.0] && rig.rects(CANVAS).await?.get("a").map(|a| num_of(a, "x")) == Some(900.0));
    Ok(())
}

/// The records carry no geometry (neither the seed's keys nor the old ones).
fn no_geometry(rig: &Rig, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) {
    let records: Vec<Value> = ["a", "b"].iter().map(|id| rig.host_record(id).unwrap_or_else(|| json!({}))).collect();
    let ok = records.iter().all(|c| c.get("id").is_some() && GEOMETRY.iter().chain(&["width", "height"]).all(|k| c.get(*k).is_none()));
    info.insert(format!("{tag} records"), json!(records));
    r.set(&format!("{tag}: cells_carry_no_geometry"), ok);
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, test: &str) -> Result<()> {
    rig.init(&[], &[], false).await?;
    rig.panel("a", "e69_a", [900, 100, 340, 240], &html_renderer("<p>A</p>"), "", STILL_PY, &json!({"display_name": "A"})).await?;
    rig.panel("b", "e69_b", [100, 500, 300, 200], &html_renderer("<p>B</p>"), "", STILL_PY, &json!({"display_name": "B"})).await?;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, test)? {
        let tag = run.name();
        if cfg.driver(run) != Driver::Chrome {
            info.insert(format!("{tag} run"), json!("not here: WebKitGTK is driven by its own probe (E88)"));
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { phone(rig, &rp, r, info, tag).await } else { desktop(rig, &rp, r, info, tag).await };
        rig.close_page(rp).await?;
        res?;
        no_geometry(rig, r, info, tag);
    }
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.page_hook = true;
    rig.build(&[], None).await?;
    rig.make_home()?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let test = ctx.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let res = run(&mut rig, &mut r, &mut info, &test).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 6000))
}
