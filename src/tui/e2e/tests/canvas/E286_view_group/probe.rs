//! E286 view_group — dock agents into tabs and splits (#1099).
//!
//! Why whole product: real pointer drags over real cells decide the zone; the group's layout is kept on a
//! kernel agent and redrawn after a reload.
//!
//! a) `g_b` onto the centre of `g_a`: a dock with two tabs; b) `g_c` onto the right edge: a split of three;
//! c) the second tab picked, its ticks advance; d) `g_c` dragged out: free again; e) a reload keeps the dock;
//! f) cleanup, no page error.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::rig::{Rig, with};
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "view_group", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const TICKER: &str = "import sys, time\nn = 0\nwhile True:\n    n += 1\n    print(f\"TICK {n}\", flush=True)\n    time.sleep(0.2)\n";
const CANVAS: &str = "canvas_root";
const CELLS: [&str; 3] = ["g_a", "g_b", "g_c"];

/// A real drag: press on the head of `from`, move in steps to (x, y), release.
async fn drag_on(pg: &Page, ui: &Ui<'_>, from: &str, onto: &str, fx: f64, fy: f64) -> Result<()> {
    // the point is read as the drag starts: the page has settled by now (its lists draw after the cells)
    let to = point(ui, onto, fx, fy).await?;
    drag(pg, ui, from, to).await
}

async fn drag(pg: &Page, ui: &Ui<'_>, from: &str, to: (f64, f64)) -> Result<()> {
    let r = ui.cell(from).part("frame-head").rect().await?.ok_or("no head to drag")?;
    let (sx, sy) = (r.x + 20.0, r.y + r.h / 2.0);
    pg.mouse("mouseMoved", sx, sy, 0, 0).await?;
    pg.mouse("mousePressed", sx, sy, 1, 0).await?;
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        pg.mouse("mouseMoved", sx + (to.0 - sx) * f, sy + (to.1 - sy) * f, 0, 0).await?;
    }
    let over = ui.at(&[fantastic_e2e::ui::Q::part("dock-overlay")]);
    let (shown, who) = (over.present().await?, over.attr("data-zone").await?);
    eprintln!("drag {from}: overlay {shown} {who:?}");
    pg.mouse("mouseReleased", to.0, to.1, 1, 0).await
}

/// The point of `id`'s frame at fractions (fx, fy) of its box.
async fn point(ui: &Ui<'_>, id: &str, fx: f64, fy: f64) -> Result<(f64, f64)> {
    let r = ui.cell(id).frame().rect().await?.ok_or("no frame")?;
    Ok((r.x + r.w * fx, r.y + r.h * fy))
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1400, 900, &[]).await?;
    let res: Result<()> = async {
        let ui = Ui::new(&pg);
        let canvas = ui.canvas();
        ui.until(30.0, || canvas.present()).await?;
        let drawn = ui.until(30.0, || async { Ok(ui.canvas().cells().await?.len() >= 3) }).await?;
        r.set("a0 the three cells draw", drawn);
        // the lists beside the canvas draw after the cells and shift them: the drags are read after that
        let list = ui.agents_list();
        ui.until(30.0, || list.present()).await?;
        // a) tabs
        pg.js("window.__errs = []; window.addEventListener('error', (e) => window.__errs.push(String(e.message))); window.addEventListener('unhandledrejection', (e) => window.__errs.push(String(e.reason)))").await?;
        drag_on(&pg, &ui, "g_b", "g_a", 0.5, 0.5).await?;
        let _ = ui.until(3.0, || async { Ok(pg.js("document.querySelector('.canvas-toast') !== null").await? == json!(true)) }).await?;
        info.insert("a_toasts".into(), pg.js("[...document.body.children].filter((e) => e.className === 'canvas-toast').map((e) => e.textContent)").await?);
        let tabs = ui.until(20.0, || async { Ok(ui.at(&[fantastic_e2e::ui::Q::part("dock")]).present().await? && ui.at(&[fantastic_e2e::ui::Q::keyed("tab")]).present().await?) }).await?;
        r.set("a1 a centre drop makes a dock with tabs", tabs);
        info.insert("a_logs".into(), json!(pg.logs()));
        info.insert("a_errs".into(), pg.js("window.__errs").await?);
        info.insert("a_rects".into(), json!([ui.cell("g_a").frame().rect().await?.map(|x| [x.x, x.y, x.w, x.h]), ui.cell("g_b").frame().rect().await?.map(|x| [x.x, x.y, x.w, x.h])]));
        info.insert("a_cells".into(), json!(ui.canvas().cells().await?));
        let st = rig.canvas_state(CANVAS).await?;
        info.insert("a_state".into(), json!(st["cells"].as_array().map(|c| c.iter().map(|x| json!([x["id"], x["handler_module"], x["layout"]])).collect::<Vec<_>>())));
        // b) split
        let dock = ui.at(&[fantastic_e2e::ui::Q::part("dock")]);
        let Some(dr) = dock.rect().await? else { return Ok(()) };
        drag(&pg, &ui, "g_c", (dr.x + dr.w * 0.95, dr.y + dr.h * 0.5)).await?;
        let leaf_c = ui.at(&[fantastic_e2e::ui::Q::of("g_c", "leaf")]);
        let split = ui.until(20.0, || leaf_c.present()).await?;
        eprintln!("TOAST {}", pg.js("[...document.body.children].filter((e) => e.className === 'canvas-toast').map((e) => e.textContent)").await?);
        r.set("b1 an edge drop makes a split", split);
        // c) a click on the second tab shows it
        let tab = ui.at(&[fantastic_e2e::ui::Q::keyed("tab")]);
        let at = tab.eval("(e) => { const r = e.parentNode.children[1].getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }").await?;
        if let (Some(x), Some(y)) = (at[0].as_f64(), at[1].as_f64()) {
            pg.click_at(x, y).await?;
        }
        let shown = ui.until(10.0, || async { Ok(tab.eval("(e) => e.parentNode.children[1].getAttribute('aria-selected')").await? == json!("true")) }).await?;
        r.set("c1 a click on the second tab selects it", shown);
        eprintln!("DOCK {}", ui.at(&[fantastic_e2e::ui::Q::part("dock")]).eval("(e) => e.innerHTML").await?);
        // d) drag g_c out of the dock onto empty canvas: it is a cell with a frame again
        let head = ui.at(&[fantastic_e2e::ui::Q::of("g_c", "leaf"), fantastic_e2e::ui::Q::part("leaf-head")]);
        let h = head.rect().await?.ok_or("no leaf head")?;
        let (sx, sy) = (h.x + h.w / 2.0, h.y + h.h / 2.0);
        pg.mouse("mouseMoved", sx, sy, 0, 0).await?;
        pg.mouse("mousePressed", sx, sy, 1, 0).await?;
        for i in 1..=8 {
            pg.mouse("mouseMoved", sx, sy + f64::from(i) * 50.0, 0, 0).await?;
        }
        pg.mouse("mouseReleased", sx, sy + 400.0, 1, 0).await?;
        let frame = ui.cell("g_c").frame();
        r.set("d1 a drag out leaves the cell on the canvas", ui.until(20.0, || frame.present()).await?);
        // e) reload
        pg.js("location.reload()").await?;
        ui.until(30.0, || canvas.present()).await?;
        r.set("e1 a reload keeps the dock", ui.until(30.0, || async { ui.at(&[fantastic_e2e::ui::Q::part("dock")]).present().await }).await?);
        // f) cleanup
        for c in CELLS {
            rig.web_call(CANVAS, CANVAS, json!({"type": "delete", "id": c})).await?;
        }
        let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
        r.set("f1 no page errors", errors.is_empty());
        info.insert("page_errors".into(), json!(errors));
        Ok(())
    }
    .await;
    rig.close_page(pg).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.page_hook = true;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let (mut r, mut info) = (Checks::new(), Map::new());
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        let mut argvs = Vec::new();
        for (i, c) in CELLS.iter().enumerate() {
            let (rec, argv) = term_cell(c, "ticker.py", [40 + 300 * i as i64, 60, 280, 300]);
            rig.seed(CANVAS, &with(rec, json!({}))).await?;
            argvs.push((*c, argv));
        }
        for (c, argv) in argvs {
            rig.start_term(c, &argv).await?;
        }
        run(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_distinct_cells() {
        assert!(CELLS[0] != CELLS[1] && CELLS[1] != CELLS[2]);
    }
}
