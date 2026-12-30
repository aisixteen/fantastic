//! E69 column — the same cells in two layouts (owner 2026-10-11): a phone-wide
//! tab (under 768px) draws the canvas's cells as the columns of one dock; a desktop tab keeps
//! the free canvas rects (the canvas's state); the cell records carry no geometry.
//!
//! Why whole product: the page's width, under or over 768px, changes the layout of the same cells in a real browser, and the records stay free of geometry.
//!
//! It runs once in each run its registry tag lists (#926), and the check names carry the
//! run: `wide` (1400 x 900) is the desktop tab, the frames at the canvas rects; `narrow`
//! (390 x 844, col forced) is the phone tab, the columns of one dock; `webkit` is the desktop tab
//! in a WebKitGTK window (Linux), the free canvas picked on the view switch. Each run reads the records
//! after its page (no layout writes geometry back), and the narrow run reads the canvas state
//! after the column view was drawn (the column view is never written back).
//!
//! THE LAST CASE of the docks group (#925) that E286's `probe.rs` hosts: the host made the launch
//! (the debug page hook, init) and resets between cases (the cells of earlier cases deleted, the
//! browser's storage cleared); this case sets the spatial view and makes its two panels by the
//! page's `create` (no host restart). Every check name starts `E69: `.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{with, Rig, GEOMETRY};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// The case id: the first word of every check name.
const ID: &str = "E69";
/// Its own entry in `e2e/ui_registry.yaml`: the runs its tag lists.
const TEST: &str = "E69_column";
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
    // the columns stand one under another (one left edge, #1366), the first on top, each at least the dock's minimum wide
    r.set(
        &format!("{tag}: one_under_another"),
        num_of(&a, "x") == num_of(&b, "x") && num_of(&a, "y") < num_of(&b, "y") && num_of(&a, "width") >= COLUMN_MIN_W && num_of(&b, "width") >= COLUMN_MIN_W,
    );
    // the order of the columns is `one_under_another` on the screen (a over b); the dock's ids in
    // the canvas's order are the unit tests' (`canvas_state.test.js`, #923)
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

/// The webkit run (#926): the desktop tab in a WebKitGTK window at the run's viewport, by the same
/// driver. The window opens in the page's own default view (fit); a click on the view switch makes
/// it the free canvas, where the frames stand at the canvas rects. A machine with no WebKitGTK
/// window notes why; whether the page was opened.
async fn webkit(rig: &Rig, cfg: &Config, r: &mut Checks, info: &mut Map<String, Value>, run: Run, tag: &str) -> Result<bool> {
    if let Some(why) = webdriver::no_window() {
        info.insert(format!("{tag} run"), json!(format!("not run: {why}")));
        return Ok(false);
    }
    let (w, h) = cfg.viewport(run);
    let mut wk = WebKitGtk::start(&rig.url, w, h, &rig.art).await?;
    let res: Result<()> = async {
        let ui = Ui::webkit(&wk);
        info.insert(format!("{tag} ua"), json!(wk.ua));
        let canvas = ui.canvas();
        ui.until(30.0, || canvas.present()).await?;
        // the lists come after the canvas and move its switch
        ui.expect("the lists", 20.0, || async { ui.agents_list().shown().await }).await?;
        ui.canvas().switch("spatial").click().await?;
        ui.until(20.0, || async { Ok(ui.frames().await?.len() == 2) }).await?;
        let list = ui.agents_list();
        ui.until(20.0, || list.shown()).await?;
        // WebDriver says nothing of a settled page: the frame's place is read until it is the canvas rect
        ui.until(10.0, || async { Ok(nums(&left_top(&ui, "a").await?, 2) == [900.0, 100.0]) }).await?;
        let desk_a = left_top(&ui, "a").await?;
        info.insert(format!("{tag} desk_a"), desk_a.clone());
        r.set(&format!("{tag}: canvas_kept"), nums(&desk_a, 2) == [900.0, 100.0] && rig.rects(CANVAS).await?.get("a").map(|a| num_of(a, "x")) == Some(900.0));
        Ok(())
    }
    .await;
    wk.close().await;
    res?;
    Ok(true)
}

/// The records carry no geometry (neither the seed's keys nor the old ones).
fn no_geometry(rig: &Rig, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) {
    let records: Vec<Value> = ["a", "b"].iter().map(|id| rig.host_record(id).unwrap_or_else(|| json!({}))).collect();
    let ok = records.iter().all(|c| c.get("id").is_some() && GEOMETRY.iter().chain(&["width", "height"]).all(|k| c.get(*k).is_none()));
    info.insert(format!("{tag} records"), json!(records));
    r.set(&format!("{tag}: cells_carry_no_geometry"), ok);
}

/// THE CASE, on the group's launched host: panels `a` and `b` made by the page's `create`, then one
/// page in each Chrome run of the group's registry entry.
pub(super) async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, r, info, .. } = w;
    rig.view = Some("spatial".to_string());
    let a = rig.panel_record("a", "e69_a", &html_renderer("<p>A</p>"), "", STILL_PY, &json!({"display_name": "A"}))?;
    reset::create(rig, CANVAS, &with(a, json!({"x": 900, "y": 100, "w": 340, "h": 240}))).await?;
    let b = rig.panel_record("b", "e69_b", &html_renderer("<p>B</p>"), "", STILL_PY, &json!({"display_name": "B"}))?;
    reset::create(rig, CANVAS, &with(b, json!({"x": 100, "y": 500, "w": 300, "h": 200}))).await?;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, TEST)? {
        let tag = format!("{ID}: {}", run.name());
        if cfg.driver(run) == Driver::Webkitgtk {
            if webkit(rig, &cfg, r, info, run, &tag).await? {
                no_geometry(rig, r, info, &tag);
            }
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { phone(rig, &rp, r, info, &tag).await } else { desktop(rig, &rp, r, info, &tag).await };
        rig.close_page(rp).await?;
        res?;
        no_geometry(rig, r, info, &tag);
    }
    Ok(())
}
