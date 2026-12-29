//! E286 view_group — dock agents into tabs and splits (#1099).
//!
//! Why whole product: real pointer drags over real cells decide the zone; the group's layout is kept on a
//! kernel agent and redrawn after a reload.
//!
//! a) `g_b` onto the centre of `g_a`: a dock with two tabs; b) `g_c` onto the right edge: a split of three;
//! c) the first tab picked, then the second, each pick waited until the group holds it; its ticks advance, and then both picked
//! with no wait between them: no painted frame shows the first again (#1423); d) `g_c` dragged out: free again; e) a reload keeps the dock;
//! f) cleanup, no page error.
//!
//! It runs once in each Chrome run its registry tag lists (#926), each run with its own three
//! terminals, and the check names carry the run. `wide` (1400 x 900) drags the frames' heads on
//! the free canvas, as above. `narrow` (390 x 844) forces col: the cells are the columns of one
//! dock and a drag is a column's head (`dock_view.js`); a drop there edits the column tree the
//! browser keeps (`dock_vm.js` `editColumns`), not a group agent. So in narrow: a) the centre drop
//! makes tabs inside the column; b) the edge drop is onto the BOTTOM edge (the columns are one
//! row already, so a right-edge drop would draw nothing new) and puts `g_c` under the tabs;
//! c) has no picks without a wait (no group answers them); d) does not apply (the column view has no free canvas: its dock takes no drag out,
//! `dock_page.js`); e) the reload keeps the tabs from the browser's storage.
//!
//! THE FIRST CASE of the docks group (#925) that this folder's `probe.rs` hosts: the host made the
//! launch (the debug page hook, init) and resets between cases; this case writes its ticker, sets
//! the spatial view and makes each run's terminals by the page's `create` (no host restart).
//! Every check name starts `E286: `.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{Rig, with};
use fantastic_e2e::browser::term_probe::term_cell;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{Ui, Q};
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// The case id: the first word of every check name.
const ID: &str = "E286";
const TICKER: &str = "import sys, time\nn = 0\nwhile True:\n    n += 1\n    print(f\"TICK {n}\", flush=True)\n    time.sleep(0.2)\n";
const CANVAS: &str = "canvas_root";
const CELLS: [&str; 3] = ["g_a", "g_b", "g_c"];
/// A view group's bundle (`dock_state.js` `GROUP`).
const GROUP: &str = "view_group.tools";

/// The three terminals of `run`: [`CELLS`] in wide, suffixed by the run's name in the others.
fn cells_of(run: Run) -> [String; 3] {
    let tail = if run == Run::Wide { String::new() } else { format!("_{}", run.name()) };
    CELLS.map(|c| format!("{c}{tail}"))
}

/// A real drag: press on the head of `from`, move in steps to (x, y), release.
async fn drag_on(pg: &Page, ui: &Ui<'_>, from: &str, onto: &str, fx: f64, fy: f64) -> Result<()> {
    // the point is read as the drag starts: the page has settled by now (its lists draw after the cells)
    let to = point(ui, onto, fx, fy).await?;
    drag(pg, ui, from, to).await
}

async fn drag(pg: &Page, ui: &Ui<'_>, from: &str, to: (f64, f64)) -> Result<()> {
    let r = ui.cell(from).part("frame-head").rect().await?.ok_or("no head to drag")?;
    let (sx, sy) = (r.x + 20.0, r.y + r.h / 2.0);
    pointer_drag(pg, (sx, sy), to).await
}

/// Press at `from`, move in eight steps to `to`, release there.
async fn pointer_drag(pg: &Page, from: (f64, f64), to: (f64, f64)) -> Result<()> {
    let (sx, sy) = from;
    pg.mouse("mouseMoved", sx, sy, 0, 0).await?;
    pg.mouse("mousePressed", sx, sy, 1, 0).await?;
    for i in 1..=8 {
        let f = f64::from(i) / 8.0;
        pg.mouse("mouseMoved", sx + (to.0 - sx) * f, sy + (to.1 - sy) * f, 0, 0).await?;
    }
    pg.mouse("mouseReleased", to.0, to.1, 1, 0).await
}

/// The point of `id`'s frame at fractions (fx, fy) of its box.
async fn point(ui: &Ui<'_>, id: &str, fx: f64, fy: f64) -> Result<(f64, f64)> {
    let r = ui.cell(id).frame().rect().await?.ok_or("no frame")?;
    Ok((r.x + r.w * fx, r.y + r.h * fy))
}

/// A column's head dragged (from the middle of the part of it on the page: the row of columns
/// scrolls past the page's edge) to `to`.
async fn drag_column(pg: &Page, ui: &Ui<'_>, from: &str, to: (f64, f64), page_w: f64) -> Result<()> {
    let h = ui.at(&[Q::of(from, "leaf"), Q::part("leaf-head")]).rect().await?.ok_or("no column head to drag")?;
    let (left, right) = (h.x.max(0.0), (h.x + h.w).min(page_w));
    if right <= left {
        return Err(format!("the head of column {from} is off the page ({h:?}, page {page_w} wide)").into());
    }
    pointer_drag(pg, ((left + right) / 2.0, h.y + h.h / 2.0), to).await
}

/// The point of column `id` (its leaf) at fractions (fx, fy) of its box.
async fn leaf_point(ui: &Ui<'_>, id: &str, fx: f64, fy: f64) -> Result<(f64, f64)> {
    let r = ui.leaf(id).rect().await?.ok_or("no column")?;
    Ok((r.x + r.w * fx, r.y + r.h * fy))
}

/// The centre of tab `n` of the first tab strip.
async fn tab_point(ui: &Ui<'_>, n: usize) -> Result<Option<(f64, f64)>> {
    let at = ui.at(&[Q::keyed("tab")]).eval(&format!("(e) => {{ const r = e.parentNode.children[{n}].getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }}")).await?;
    Ok(at[0].as_f64().zip(at[1].as_f64()))
}

/// Tab `n` of the first tab strip, clicked; whether it is then selected.
async fn pick_tab(pg: &Page, ui: &Ui<'_>, n: usize) -> Result<bool> {
    let tab = ui.at(&[Q::keyed("tab")]);
    if let Some((x, y)) = tab_point(ui, n).await? {
        pg.click_at(x, y).await?;
    }
    let selected = format!("(e) => e.parentNode.children[{n}].getAttribute('aria-selected')");
    ui.until(10.0, || async { Ok(tab.eval(&selected).await? == json!("true")) }).await
}

/// The second tab picked from the first (the drop left the second shown); whether it is then selected.
async fn second_tab(pg: &Page, ui: &Ui<'_>) -> Result<bool> {
    Ok(pick_tab(pg, ui, 0).await? && pick_tab(pg, ui, 1).await?)
}

/// The tab group `group` holds as the shown one (its root's `active`, by its own `reflect`); `None`: its root is no tabs.
async fn held_tab(rig: &Rig, group: &str) -> Result<Option<u64>> {
    Ok(rig.page_call(CANVAS, group, json!({"type": "reflect"})).await?["layout"]["active"].as_u64())
}

/// The second tab picked from the first, each pick waited until the group holds it: the page draws a
/// pick at once and tells the group. Two picks with no wait between them are [`quick_picks`].
async fn second_tab_held(rig: &Rig, pg: &Page, ui: &Ui<'_>, group: &str) -> Result<bool> {
    for n in 0..2 {
        if !pick_tab(pg, ui, n).await? || !ui.until(10.0, || async { Ok(held_tab(rig, group).await? == Some(n as u64)) }).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// How many times [`quick_picks`] picks the first tab, then the second.
const PAIRS: u64 = 10;

/// c3) THE FIRST TAB PICKED, THEN THE SECOND RIGHT AFTER IT (#1423), [`PAIRS`] times over with no wait: the group's
/// `layout` event of a pick comes while a later one is made. In every painted frame after a second pick, until the
/// next first one, the second tab is shown; it is the one shown at the end, and the one the group holds. Called with
/// the second tab (`second`) shown and held.
async fn quick_picks(rig: &Rig, pg: &Page, ui: &Ui<'_>, group: &str, second: &str, info: &mut Map<String, Value>, tag: &str) -> Result<bool> {
    let (one, two) = (tab_point(ui, 0).await?.ok_or("no first tab")?, tab_point(ui, 1).await?.ok_or("no second tab")?);
    ui.note_tabs().await?;
    for _ in 0..PAIRS {
        pg.click_at(one.0, one.1).await?;
        pg.click_at(two.0, two.1).await?;
    }
    // the ticks drawn after the group held the last pick came behind its news of them, on the page's one socket
    let held = ui.until(10.0, || async { Ok(held_tab(rig, group).await? == Some(1)) }).await?;
    let ticks = ticks_on(ui, second).await?;
    let seen = ui.tabs_noted().await?;
    let back: Vec<_> = seen.iter().filter(|s| s.picks % 2 == 0 && s.shown != second).collect();
    let ended = seen.last().is_some_and(|s| s.picks == 2 * PAIRS && s.shown == second);
    let ok = held && ticks && ended && back.is_empty() && held_tab(rig, group).await? == Some(1);
    info.insert(format!("{tag} c3_picks"), json!({"held": held, "ticks": ticks, "stepped_back": format!("{back:?}"), "last": format!("{:?}", seen.last())}));
    Ok(ok)
}

/// The last tick on the screen of `id`, a terminal shown in a dock (0: none).
async fn last_tick(ui: &Ui<'_>, id: &str) -> Result<i64> {
    let text = ui.column_terminal(id).text(None).await?.unwrap_or_default();
    Ok(text.lines().filter_map(|l| l.trim().strip_prefix("TICK ")?.parse().ok()).max().unwrap_or(0))
}

/// Whether the terminal of `id` draws ticks, then later ones.
async fn ticks_on(ui: &Ui<'_>, id: &str) -> Result<bool> {
    if !ui.until(10.0, || async { Ok(last_tick(ui, id).await? > 0) }).await? {
        return Ok(false);
    }
    let from = last_tick(ui, id).await?;
    ui.until(10.0, || async { Ok(last_tick(ui, id).await? > from) }).await
}

async fn wide(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, ids: &[String; 3]) -> Result<()> {
    let tag = format!("{ID}: {}", Run::Wide.name());
    let [ga, gb, gc] = ids;
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    ui.until(30.0, || canvas.present()).await?;
    let drawn = ui.until(30.0, || async { Ok(ui.canvas().cells().await?.len() >= 3) }).await?;
    r.set(&format!("{tag}: a0 the three cells draw"), drawn);
    // the lists beside the canvas draw after the cells and shift them: the drags are read after that
    let list = ui.agents_list();
    ui.until(30.0, || list.present()).await?;
    // a) tabs
    drag_on(pg, &ui, gb, ga, 0.5, 0.5).await?;
    let tabs = ui.until(20.0, || async { Ok(ui.at(&[Q::part("dock")]).present().await? && ui.at(&[Q::keyed("tab")]).present().await?) }).await?;
    r.set(&format!("{tag}: a1 a centre drop makes a dock with tabs"), tabs);
    info.insert(format!("{tag} a_logs"), json!(pg.logs()));
    info.insert(format!("{tag} a_rects"), json!([ui.cell(ga).frame().rect().await?.map(|x| [x.x, x.y, x.w, x.h]), ui.cell(gb).frame().rect().await?.map(|x| [x.x, x.y, x.w, x.h])]));
    info.insert(format!("{tag} a_cells"), json!(ui.canvas().cells().await?));
    let st = rig.canvas_state(CANVAS).await?;
    info.insert(format!("{tag} a_state"), json!(st["cells"].as_array().map(|c| c.iter().map(|x| json!([x["id"], x["handler_module"], x["layout"]])).collect::<Vec<_>>())));
    // b) split
    let dock = ui.at(&[Q::part("dock")]);
    let Some(dr) = dock.rect().await? else { return Ok(()) };
    drag(pg, &ui, gc, (dr.x + dr.w * 0.95, dr.y + dr.h * 0.5)).await?;
    let leaf_c = ui.at(&[Q::of(gc, "leaf")]);
    let split = ui.until(20.0, || leaf_c.present()).await?;
    r.set(&format!("{tag}: b1 an edge drop makes a split"), split);
    // c) a click on the second tab shows it
    let group = dock.attr("data-agent").await?.unwrap_or_default();
    r.set(&format!("{tag}: c1 a click on the second tab selects it"), second_tab_held(rig, pg, &ui, &group).await?);
    // a tick drawn after the group held the pick came down the page's socket behind the group's
    // answer: the dock is drawn from it, and stays as it is for the drag
    r.set(&format!("{tag}: c2 the terminal in it goes on ticking"), ticks_on(&ui, gb).await?);
    r.set(&format!("{tag}: c3 two picks right after each other end on the second, the first is not drawn again"), quick_picks(rig, pg, &ui, &group, gb, info, &tag).await?);
    // d) drag g_c out of the dock onto empty canvas: it is a cell with a frame again
    let head = ui.at(&[Q::of(gc, "leaf"), Q::part("leaf-head")]);
    let h = head.rect().await?.ok_or("no leaf head")?;
    let (sx, sy) = (h.x + h.w / 2.0, h.y + h.h / 2.0);
    pg.mouse("mouseMoved", sx, sy, 0, 0).await?;
    pg.mouse("mousePressed", sx, sy, 1, 0).await?;
    for i in 1..=8 {
        pg.mouse("mouseMoved", sx, sy + f64::from(i) * 50.0, 0, 0).await?;
    }
    pg.mouse("mouseReleased", sx, sy + 400.0, 1, 0).await?;
    let frame = ui.cell(gc).frame();
    let out = ui.until(20.0, || frame.present()).await?;
    if !out {
        info.insert(
            format!("{tag} d_not_out"),
            json!({"leaf_still": ui.at(&[Q::of(gc, "leaf")]).present().await?, "overlay": ui.at(&[Q::part("dock-overlay")]).present().await?,
                "group": rig.page_call(CANVAS, &group, json!({"type": "reflect"})).await?.get("layout"), "head": [h.x, h.y, h.w, h.h], "logs": pg.logs()}),
        );
    }
    r.set(&format!("{tag}: d1 a drag out leaves the cell on the canvas"), out);
    // e) reload
    let at = pg.js("location.href").await?;
    pg.open(at.as_str().ok_or("the page has no address")?).await?;
    ui.until(30.0, || canvas.present()).await?;
    r.set(&format!("{tag}: e1 a reload keeps the dock"), ui.until(30.0, || async { ui.at(&[Q::part("dock")]).present().await }).await?);
    // the reloaded page asks for each view's renderer; the cleanup deletes the cells, and a renderer
    // asked for a cell deleted meanwhile is refused (a page error): every view is mounted first
    let mounted = ui.until(30.0, || async { Ok(ui.column_terminal(ga).present().await? && ui.column_terminal(gb).present().await? && ui.terminal(gc).present().await?) }).await?;
    info.insert(format!("{tag} e_views_mounted"), json!(mounted));
    Ok(())
}

async fn narrow(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, ids: &[String; 3], page_w: f64) -> Result<()> {
    let tag = format!("{ID}: {}", Run::Narrow.name());
    let [ga, gb, gc] = ids;
    let (ga, gb, gc) = (ga.as_str(), gb.as_str(), gc.as_str());
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    ui.until(30.0, || canvas.present()).await?;
    // col forced: the three cells are the columns of one dock, in the canvas's order, no frame
    let drawn = ui.until(30.0, || async { Ok(ui.leaves().await? == [ga, gb, gc]) }).await?;
    r.set(&format!("{tag}: a0 the three cells draw (as the columns of one dock)"), drawn && ui.frames().await?.is_empty());
    info.insert(format!("{tag} a_columns"), json!(ui.leaves().await?));
    // a) the second column's head onto the centre of the first: tabs inside the column
    drag_column(pg, &ui, gb, leaf_point(&ui, ga, 0.5, 0.5).await?, page_w).await?;
    let tabs = ui.until(20.0, || async { Ok(ui.tabs().await? == [ga, gb]) }).await?;
    r.set(&format!("{tag}: a1 a centre drop makes a dock with tabs (inside the column)"), tabs);
    info.insert(format!("{tag} a_tabs"), json!(ui.tabs().await?));
    // b) the third column's head onto the bottom edge of the shown tab: g_c drawn under the tabs
    let top_b = ui.leaf(gb).rect().await?.map_or(f64::NAN, |x| x.y);
    drag_column(pg, &ui, gc, leaf_point(&ui, gb, 0.5, 0.95).await?, page_w).await?;
    let under = ui.until(20.0, || async { Ok(ui.leaf(gc).rect().await?.is_some_and(|c| c.y > top_b + 1.0) && ui.tabs().await? == [ga, gb]) }).await?;
    r.set(&format!("{tag}: b1 an edge drop makes a split (g_c under the tabs)"), under);
    info.insert(format!("{tag} b_rects"), json!([ui.leaf(gb).rect().await?.map(|x| [x.x, x.y, x.w, x.h]), ui.leaf(gc).rect().await?.map(|x| [x.x, x.y, x.w, x.h])]));
    // c) a click on the second tab shows it
    r.set(&format!("{tag}: c1 a click on the second tab selects it"), second_tab(pg, &ui).await?);
    r.set(&format!("{tag}: c2 the terminal in it goes on ticking"), ticks_on(&ui, gb).await?);
    // d) does not apply in the column view
    info.insert(format!("{tag} d1"), json!("not here: the column view has no free canvas to drag a cell out onto (its dock takes no drag out, dock_page.js)"));
    // e) reload: the column tree is the browser's own, kept in its storage
    let at = pg.js("location.href").await?;
    pg.open(at.as_str().ok_or("the page has no address")?).await?;
    ui.until(30.0, || canvas.present()).await?;
    r.set(&format!("{tag}: e1 a reload keeps the dock (the column's tabs)"), ui.until(30.0, || async { Ok(ui.tabs().await? == [ga, gb]) }).await?);
    // as in wide: every view is mounted before the cleanup deletes its cell
    let mounted = ui.until(30.0, || async { Ok(ui.column_terminal(ga).present().await? && ui.column_terminal(gb).present().await? && ui.column_terminal(gc).present().await?) }).await?;
    info.insert(format!("{tag} e_views_mounted"), json!(mounted));
    Ok(())
}

/// THE CASE, on the group's launched host: once in each Chrome run of the group's registry entry,
/// each run with its own three terminals made by the page's `create`.
pub(super) async fn case(w: &mut super::World) -> Result<()> {
    let super::World { rig, r, info, test, .. } = w;
    rig.view = Some("spatial".to_string());
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, test.as_str())? {
        let tag = format!("{ID}: {}", run.name());
        if cfg.driver(run) != Driver::Chrome {
            info.insert(format!("{tag} run"), json!("not here: WebKitGTK is driven by its own probe (E88)"));
            continue;
        }
        let ids = cells_of(run);
        let mut argvs = Vec::new();
        for (i, c) in ids.iter().enumerate() {
            let (rec, argv) = term_cell(c, "ticker.py", [40 + 300 * i as i64, 60, 280, 300]);
            reset::create(rig, CANVAS, &with(rec, json!({}))).await?;
            argvs.push((c.as_str(), argv));
        }
        for (c, argv) in argvs {
            rig.start_term(c, &argv).await?;
        }
        let pg = rig.run_page(&cfg, run, &[]).await?;
        let res: Result<()> = async {
            if run == Run::Narrow {
                narrow(&pg, r, info, &ids, f64::from(cfg.viewport(run).0)).await?;
            } else {
                wide(rig, &pg, r, info, &ids).await?;
            }
            // f) cleanup
            for c in &ids {
                rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": c})).await?;
            }
            // the group goes with its members (its canvas deletes a group left with fewer than two, on
            // the page's layout write): the next run's page starts with no group of this one
            let ui = Ui::new(&pg);
            let gone = ui.until(15.0, || async { Ok(!rig.canvas_state(CANVAS).await?["cells"].as_array().is_some_and(|c| c.iter().any(|x| x["handler_module"] == GROUP))) }).await?;
            info.insert(format!("{tag} group_gone"), json!(gone));
            let errors: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(8).collect();
            r.set(&format!("{tag}: f1 no page errors"), errors.is_empty());
            info.insert(format!("{tag} page_errors"), json!(errors));
            Ok(())
        }
        .await;
        rig.close_page(pg).await?;
        res?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_distinct_cells() {
        assert!(CELLS[0] != CELLS[1] && CELLS[1] != CELLS[2]);
    }

    #[test]
    fn each_run_has_its_own_cells() {
        assert_eq!(cells_of(Run::Wide), ["g_a", "g_b", "g_c"]);
        assert_eq!(cells_of(Run::Narrow), ["g_a_narrow", "g_b_narrow", "g_c_narrow"]);
    }
}
