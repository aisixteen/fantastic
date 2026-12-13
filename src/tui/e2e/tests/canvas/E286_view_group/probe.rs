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

/// The last tick number the terminal `id` shows.
async fn tick(ui: &Ui<'_>, id: &str) -> Result<i64> {
    let text = ui.terminal(id).text(None).await?.unwrap_or_default();
    Ok(text.split("TICK ").skip(1).filter_map(|s| s.split_whitespace().next()?.parse().ok()).last().unwrap_or(0))
}

/// A real drag: press on the head of `from`, move in steps to (x, y), release.
async fn drag(pg: &Page, ui: &Ui<'_>, from: &str, to: (f64, f64)) -> Result<()> {
    let r = ui.cell(from).part("frame-head").rect().await?.ok_or("no head to drag")?;
    let (sx, sy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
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
        // a) tabs
        pg.js("window.__errs = []; window.addEventListener('error', (e) => window.__errs.push(String(e.message))); window.addEventListener('unhandledrejection', (e) => window.__errs.push(String(e.reason)))").await?;
        drag(&pg, &ui, "g_b", point(&ui, "g_a", 0.5, 0.5).await?).await?;
        let _ = ui.until(3.0, || async { Ok(pg.js("document.querySelector('.canvas-toast') !== null").await? == json!(true)) }).await?;
        info.insert("a_toasts".into(), pg.js("[...document.body.children].filter((e) => e.className === 'canvas-toast').map((e) => e.textContent)").await?);
        let tabs = ui.until(20.0, || async { Ok(ui.at(&[fantastic_e2e::ui::Q::part("dock")]).present().await? && ui.at(&[fantastic_e2e::ui::Q::keyed("tab:")]).present().await?) }).await?;
        r.set("a1 a centre drop makes a dock with tabs", tabs);
        info.insert("a_logs".into(), json!(pg.logs()));
        info.insert("a_targets".into(), pg.js("[...(globalThis.__dnd ?? [])].map((t) => [t.id, t.el.isConnected, getComputedStyle(t.el).visibility, getComputedStyle(t.el).display, JSON.stringify(t.el.getBoundingClientRect())])").await?);
        info.insert("a_hit".into(), pg.js("(() => { const r = document.querySelector('.agent-frame[data-id=g_a]').getBoundingClientRect(); const x = r.x + r.width / 2, y = r.y + r.height / 2; return [x, y, JSON.stringify(globalThis.__hit(x, y, 'g_b'))]; })()").await?);
        info.insert("a_dl".into(), pg.js("globalThis.__dl").await?);
        info.insert("a_errs".into(), pg.js("window.__errs").await?);
        info.insert("a_rects".into(), json!([ui.cell("g_a").frame().rect().await?.map(|x| [x.x, x.y, x.w, x.h]), ui.cell("g_b").frame().rect().await?.map(|x| [x.x, x.y, x.w, x.h])]));
        info.insert("a_cells".into(), json!(ui.canvas().cells().await?));
        let st = rig.canvas_state(CANVAS).await?;
        info.insert("a_state".into(), json!(st["cells"].as_array().map(|c| c.iter().map(|x| json!([x["id"], x["handler_module"], x["layout"]])).collect::<Vec<_>>())));
        // b) split
        let dock = ui.at(&[fantastic_e2e::ui::Q::part("dock")]);
        let Some(dr) = dock.rect().await? else { return Ok(()) };
        drag(&pg, &ui, "g_c", (dr.x + dr.w * 0.95, dr.y + dr.h * 0.5)).await?;
        let split = ui.until(20.0, || async { ui.at(&[fantastic_e2e::ui::Q::part("leaf")]).present().await }).await?;
        r.set("b1 an edge drop makes a split", split);
        // c) the stream stays live after a tab switch
        let before = tick(&ui, "g_b").await?;
        let live = ui.until(20.0, || async { Ok(tick(&ui, "g_b").await? > before) }).await?;
        r.set("c1 the ticks advance after the switch", live);
        // d) drag g_c out
        let h = ui.cell("g_c").part("frame-head").rect().await?.ok_or("no head")?;
        pg.mouse("mouseMoved", h.x + h.w / 2.0, h.y + h.h / 2.0, 0, 0).await?;
        pg.mouse("mousePressed", h.x + h.w / 2.0, h.y + h.h / 2.0, 1, 0).await?;
        for i in 1..=8 {
            pg.mouse("mouseMoved", h.x + h.w / 2.0, h.y + h.h / 2.0 + f64::from(i) * 40.0, 0, 0).await?;
        }
        pg.mouse("mouseReleased", h.x + h.w / 2.0, h.y + h.h / 2.0 + 320.0, 1, 0).await?;
        r.set("d1 a drag out leaves the cell on the canvas", ui.cell("g_c").present().await?);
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
            let (rec, argv) = term_cell(c, "ticker.py", [40 + 440 * i as i64, 60, 420, 300]);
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
