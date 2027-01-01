//! E287 column_dock — the column view as a dock (#1099).
//!
//! Why whole product: the column view and its drag zones are drawn by the page from real pointer drags.
//!
//! It runs once in each Chrome run its registry tag lists (#926), and the check names carry the
//! run: `wide` (1400 x 900) draws col because it is chosen; `narrow` (390 x 844) because the width
//! forces it. Each run makes its own two terminals and deletes them after, so the column tree the
//! browser keeps (its storage, per canvas) holds no column of another run. In narrow the row of
//! columns is wider than the page and scrolls: the drag starts on the part of the second column's
//! head that is on the page.
//!
//! A CASE of the docks group (#925) that E286's `probe.rs` hosts: the host made the launch (the
//! debug page hook, init) and resets between cases (the browser's storage cleared, so no column
//! tree of an earlier case is kept); this case writes its ticker, chooses col and makes each run's
//! terminals by the page's `create` (no host restart). Every check name starts `E287: `.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{Ui, Q};
use fantastic_e2e::ui_registry::{self, Run};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// The case id: the first word of every check name.
const ID: &str = "E287";
/// Its own entry in `e2e/ui_registry.yaml`: the runs its tag lists.
const TEST: &str = "E287_column_dock";
const TICKER: &str = "import time\nn = 0\nwhile True:\n    n += 1\n    print(f\"TICK {n}\", flush=True)\n    time.sleep(0.2)\n";
const CANVAS: &str = "canvas_root";

/// The two terminals of `run`: `c_a`, `c_b` in wide, suffixed by the run's name in the others.
fn cells_of(run: Run) -> [String; 2] {
    let tail = if run == Run::Wide { String::new() } else { format!("_{}", run.name()) };
    [format!("c_a{tail}"), format!("c_b{tail}")]
}

async fn body(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, run: Run, page_w: f64) -> Result<()> {
    let tag = format!("{ID}: {}", run.name());
    let [ca, cb] = cells_of(run);
    let (ca, cb) = (ca.as_str(), cb.as_str());
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    ui.until(30.0, || canvas.present()).await?;
    if run == Run::Narrow {
        // under 768 px the sidebar is not drawn (the canvas is edge to edge): it moves nothing, so there is no list to wait for
        info.insert(format!("{tag} sidebar"), json!("not drawn under 768 px (canvas_state.js sideHidden): no wait for its lists"));
    } else {
        // the sidebar fills its lists after the canvas and takes its width from the column view: the drag is measured after
        ui.until(30.0, || async { Ok(!ui.kernels_list().rows().await?.is_empty() && !ui.agents_list().rows().await?.is_empty()) }).await?;
    }
    let dock = ui.dock();
    r.set(&format!("{tag}: 1 the column view is one dock"), ui.until(30.0, || dock.present()).await?);
    let both = ui.until(30.0, || async { Ok(ui.leaves().await? == [ca, cb]) }).await?;
    let (a, b) = (ui.leaf(ca).rect().await?, ui.leaf(cb).rect().await?);
    let stand = a.zip(b).is_some_and(|(a, b)| (a.x - b.x).abs() < 1.0 && a.y + a.h <= b.y && a.h > 400.0);
    r.set(&format!("{tag}: 2 every cell is drawn, one under another, in the canvas's order"), both && stand && ui.frames().await?.is_empty());
    info.insert(format!("{tag} columns"), json!([a.map(|r| [r.x, r.y, r.w, r.h]), b.map(|r| [r.x, r.y, r.w, r.h])]));
    // the list on the left is the way to one further down: a press on it scrolls there (no list on a narrow page)
    if run == Run::Wide {
        // the short list leaves terminals out
        ui.agents_list().set_full(true).await?;
        ui.agents_list().set_filter(cb).await?;
        ui.until(10.0, || async { ui.agents_list().row(cb).shown().await }).await?;
        ui.agents_list().click(cb).await?;
        let there = ui.until(10.0, || async { Ok(ui.leaf(cb).rect().await?.zip(ui.dock().rect().await?).is_some_and(|(l, d)| l.y >= d.y - 1.0 && l.y + l.h <= d.y + d.h + 1.0)) }).await?;
        r.set(&format!("{tag}: 5 a press on a cell's row in the list scrolls to it: the last one is whole on the page"), there);
        ui.agents_list().set_filter(ca).await?;
        ui.until(10.0, || async { ui.agents_list().row(ca).shown().await }).await?;
        ui.agents_list().click(ca).await?;
        ui.until(10.0, || async { Ok(ui.leaf(ca).rect().await?.zip(ui.dock().rect().await?).is_some_and(|(l, d)| (l.y - d.y).abs() < 40.0)) }).await?;
        ui.agents_list().set_filter("").await?;
        ui.agents_list().set_full(false).await?;
    }
    // the second one's head dragged onto the centre of the first
    let (a, h) = (ui.leaf(ca).rect().await?.ok_or("no first column")?, ui.at(&[Q::of(cb, "leaf"), Q::part("leaf-head")]).rect().await?.ok_or("no second head")?);
    let (left, right) = (h.x.max(0.0), (h.x + h.w).min(page_w));
    if right <= left {
        return Err(format!("{tag}: the second column's head is off the page ({h:?}, page {page_w} wide)").into());
    }
    let (sx, sy) = ((left + right) / 2.0, h.y + h.h / 2.0);
    let (tx, ty) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
    pg.mouse("mouseMoved", sx, sy, 0, 0).await?;
    pg.mouse("mousePressed", sx, sy, 1, 0).await?;
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        pg.mouse("mouseMoved", sx + (tx - sx) * f, sy + (ty - sy) * f, 0, 0).await?;
    }
    pg.mouse("mouseReleased", tx, ty, 1, 0).await?;
    let tabbed = ui.until(20.0, || async { Ok(ui.tabs().await? == [ca, cb]) }).await?;
    r.set(&format!("{tag}: 3 a centre drop makes tabs inside the column"), tabbed);
    info.insert(format!("{tag} tabs"), json!(ui.tabs().await?));
    let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
    r.set(&format!("{tag}: 4 no page errors"), errors.is_empty());
    info.insert(format!("{tag} page_errors"), json!(errors));
    Ok(())
}

/// THE CASE, on the group's launched host: once in each Chrome run of the group's registry entry,
/// col chosen, each run with its own two terminals made by the page's `create` and deleted after.
pub(super) async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, r, info, .. } = w;
    rig.view = Some("col".to_string());
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    if let Some(why) = ui_registry::no_webkit(&all, TEST) {
        info.insert(format!("{ID}: webkit run"), json!(why));
    }
    for run in ui_registry::runs_of(&cfg, &all, TEST)? {
        let ids = cells_of(run);
        let mut argvs = Vec::new();
        for (i, c) in ids.iter().enumerate() {
            let (rec, argv) = term_cell(c, "ticker.py", [40 + 440 * i as i64, 60, 420, 300]);
            reset::create(rig, CANVAS, &rec).await?;
            argvs.push((c.as_str(), argv));
        }
        for (c, argv) in argvs {
            rig.start_term(c, &argv).await?;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = body(&rp, r, info, run, f64::from(cfg.viewport(run).0)).await;
        rig.close_page(rp).await?;
        res?;
        for c in &ids {
            rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": c})).await?;
        }
    }
    Ok(())
}
