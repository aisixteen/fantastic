//! E71 full return — an agent viewed full, then Esc back to its canvas (owner
//! 2026-10-11: "agent → canvas: for a moment the agents show over the old
//! background"). The order must be: 1) the full agent goes, 2) the background
//! draws, 3) the cells show. Measured in the page, every animation frame: the
//! WebGL draw calls on the background canvas, and whether the world (the cells) is
//! visible — no frame may show a cell before the background's first draw.
//!
//! Why whole product: every animation frame of a real browser is read for the order of the background draw and the cells' visibility on Esc back to the canvas.
//!
//! It runs once in each run its registry tag lists (#926), each check named by its run:
//! wide is the full view and its way back above; webkit views a cell full and leaves it by Esc in a
//! WebKitGTK window (Linux) and holds what each round ends on (the frames' order is wide's); narrow (under 768 px) forces col, which draws
//! the cells as the dock's leaves with no frame, no ⤢ and no view switch: there is no full view to
//! leave, so the narrow run holds that both cells are leaves, and says why the rest is not there.
//!
//! It runs as a case of E87's group (#925, `../E87_skins/probe.rs`): on the group's one launch,
//! its two panels made by the page's `create`; its checks named `E71: <run>: <name>`.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{with, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{term, Ui};
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// Its registry entry (#926): the runs its tag lists.
const TEST: &str = "E71_full_return";

/// The background the probe picks on the background agent (#845): a plain full-screen shader of
/// the page's list, by name.
const BG: &str = "violet-pulse";
/// The canvas the cells are on.
const CANVAS: &str = "canvas_root";
/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// A white panel showing `t`.
fn white(t: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = \"<div style='background:#fff;height:100%'>{t}</div>\";\n}}\n")
}

/// One round's samples `[draws, cells shown, full view]` read into the round's facts.
fn round_facts(full_draws: &Value, d0: i64, s: &[Value]) -> Value {
    let at = |x: &Value, i: usize| x.get(i).cloned().unwrap_or(Value::Null);
    let shown = |x: &Value| at(x, 1).as_i64().unwrap_or(0);
    let draws = |x: &Value| at(x, 0).as_i64().unwrap_or(0);
    let full = |x: &Value| at(x, 2).as_bool().unwrap_or(false);
    // samples still FULL are before the Esc landed (the full agent itself shows)
    let early = s.iter().filter(|x| shown(x) > 0 && draws(x) == d0 && !full(x)).count();
    let first_cells = s.iter().position(|x| shown(x) > 0 && !full(x));
    let first_draw = s.iter().position(|x| draws(x) > d0);
    let last = s.last().cloned().unwrap_or(Value::Null);
    json!({"full_view_bg_draws_per_300ms": full_draws, "first_bg_draw_frame": first_draw,
           "first_cells_frame": first_cells, "cells_before_bg_frames": early,
           "cells_at_end": at(&last, 1), "full_at_end": at(&last, 2)})
}

/// The wide run: the free canvas, a cell viewed full by its ⤢ and left by Esc, three rounds.
async fn wide(rig: &Rig, pg: &Page, info: &mut Map<String, Value>, throttle: f64) -> Result<()> {
    let ui = Ui::new(pg);
    pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": term::COUNT_DRAWS})).await?;
    ui.expect("two cells", 20.0, || async { Ok(ui.canvas().cells().await?.len() == 2) }).await?;
    // the page opens in fit (#905); the full view and the cells' background are read on the free canvas
    ui.canvas().set_view_mode("spatial").await?;
    // the page's background, picked by name on the background agent, as a person or an AI does
    let bg = rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "background", "background": BG})).await?;
    info.insert("bg_set".into(), json!(bg.get("updated") == Some(&json!(true))));
    // the old document is marked, so the new one (its mark gone) is told from it
    pg.js("window.__stale = true; location.reload()").await?;
    ui.expect("the reloaded page", 20.0, || async { Ok(pg.js("!window.__stale && window.__draws > 0").await? == json!(true) && ui.canvas().cells().await?.len() == 2) }).await?;
    ui.canvas().set_view_mode("spatial").await?;
    // the lists beside the canvas come after it and move it: they are there before a cell is pressed
    ui.expect("the lists", 20.0, || async { ui.agents_list().shown().await }).await?;
    pg.settled().await?;
    // a slow machine: the CPU throttled (the order must hold however long each step takes)
    pg.cdp("Emulation.setCPUThrottlingRate", json!({"rate": throttle})).await?;
    for round in 0..3 {
        // the page enters full view by the cell's own full control (no address hash is read)
        // the pointer comes onto the button first: an unhovered head takes none
        ui.cell("a").part("max").hover().await?;
        ui.cell("a").control("max").await?;
        if let Err(e) = ui.expect("the full view", 10.0, || async { ui.canvas().full_view().await }).await {
            let state = rig.canvas_state(CANVAS).await?;
            return Err(format!("{e}; round {round}; the canvas holds {}; the button at {:?}", state["cells"], ui.cell("a").part("max").rect().await?).into());
        }
        pg.settled().await?;
        // the draws counted over a window of the page's own frames are the quantity (`full_view_bg_draws_per_300ms`)
        let drawn0 = pg.js("window.__draws").await?.as_i64().unwrap_or(0);
        pg.frames(18).await?;
        let full_draws = json!(pg.js("window.__draws").await?.as_i64().unwrap_or(0) - drawn0);
        let d0 = pg.js(&term::watch_cells_expr()).await?.as_i64().unwrap_or(0);
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
        ui.expect("120 samples", 40.0, || async { Ok(pg.js("window.__s.length >= 120").await? == json!(true)) }).await?;
        let s = pg.js("window.__s").await?;
        info.insert(format!("round{round}"), round_facts(&full_draws, d0, s.as_array().map_or(&[][..], Vec::as_slice)));
        pg.settled().await?;
    }
    Ok(())
}

/// The webkit run (#926): the free canvas in a WebKitGTK window (picked on the view switch: the
/// window opens in the page's own default view), a cell viewed full by its ⤢ and left by Esc, three
/// rounds, by the same driver: the window's own pointer, click and key. What each round ends on is
/// read; the order of the frames on the way back is the wide run's measurement.
async fn webkit(rig: &Rig, wk: &WebKitGtk, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::webkit(wk);
    info.insert("ua".into(), json!(wk.ua));
    let canvas = ui.canvas();
    ui.until(30.0, || canvas.present()).await?;
    // the lists beside the canvas come after it and move its switch: a press before they are there lands beside it
    ui.expect("the lists", 20.0, || async { ui.agents_list().shown().await }).await?;
    canvas.switch("spatial").click().await?;
    ui.expect("two cells", 20.0, || async { Ok(ui.canvas().cells().await?.len() == 2) }).await?;
    let bg = rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "background", "background": BG})).await?;
    info.insert("bg_set".into(), json!(bg.get("updated") == Some(&json!(true))));
    for round in 0..3 {
        // the pointer comes onto the button first: an unhovered head takes none
        ui.cell("a").part("max").hover().await?;
        ui.cell("a").control("max").await?;
        ui.expect("the full view", 10.0, || async { ui.canvas().full_view().await }).await?;
        wk.key(webdriver::ESCAPE).await?;
        ui.until(10.0, || async { Ok(!ui.canvas().full_view().await? && ui.canvas().cells().await?.len() == 2) }).await?;
        info.insert(format!("round{round}"), json!({"cells_at_end": ui.canvas().cells().await?.len(), "full_at_end": ui.canvas().full_view().await?}));
    }
    info.insert("no_cell_before_bg".into(), json!("not here: the frames are read by a script Chrome adds to the new document (CDP), under a throttled CPU: the wide run's"));
    Ok(())
}

/// The narrow run: col is forced (under 768 px), both cells leaves of the dock, no frame.
async fn narrow(pg: &Page, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let leaves_ok = ui.until(20.0, || async { let mut l = ui.leaves().await?; l.sort(); Ok(l == ["a", "b"]) }).await?;
    info.insert("leaves".into(), json!(ui.leaves().await?));
    info.insert("leaves_ok".into(), json!(leaves_ok));
    info.insert("mode".into(), json!(ui.canvas().shown_mode().await?));
    info.insert("frames".into(), json!(ui.canvas().cells().await?));
    info.insert("full_return".into(), json!("not here: col (forced under 768 px, view_mode.js effectiveMode) draws the cells as the dock's leaves (canvas_state.js planOf): no frame, so no ⤢ to view a cell full, and no view switch (switchOf hides it under 768 px): there is no full view to leave"));
    Ok(())
}

/// The checks of run `run`, from its facts.
fn checks(run: Run, info: &Map<String, Value>) -> Vec<(&'static str, bool)> {
    if run == Run::Narrow {
        let frames = info.get("frames").and_then(Value::as_array).is_some_and(Vec::is_empty);
        let col = info.get("mode").and_then(Value::as_str) == Some("col");
        return vec![("col_draws_both_cells_as_leaves_and_no_frame", frames && col && info.get("leaves_ok") == Some(&json!(true)))];
    }
    let rounds: Vec<Value> = (0..3).map(|i| info.get(&format!("round{i}")).cloned().unwrap_or_else(|| json!({}))).collect();
    let mut all = vec![
        ("bg_set", info.get("bg_set").and_then(Value::as_bool).unwrap_or(false)),
        ("cells_back", rounds.iter().all(|x| x["cells_at_end"] == 2 && x["full_at_end"] == false)),
        (
            "no_cell_before_bg",
            rounds.iter().all(|x| x.get("cells_before_bg_frames").map_or(1, |v| v.as_i64().unwrap_or(1)) == 0 && !x["first_bg_draw_frame"].is_null()),
        ),
    ];
    if run == Run::Webkit {
        // the frames' order is the wide run's measurement (`webkit`)
        all.retain(|(k, _)| *k != "no_cell_before_bg");
    }
    all
}

/// Each run its registry tag lists (#926): a Chrome run opens the page at the run's viewport; a
/// run WebKitGTK drives is not a page of this probe, its note says so.
async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>, throttle: f64, test: &str) -> Result<()> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, test)? {
        let tag = run.name();
        let mut ri = Map::new();
        if cfg.driver(run) == Driver::Webkitgtk {
            if let Some(why) = webdriver::no_window() {
                info.insert(format!("{tag} run"), json!(format!("not run: {why}")));
                continue;
            }
            let (w, h) = cfg.viewport(run);
            let mut wk = WebKitGtk::start(&rig.url, w, h, &rig.art).await?;
            let res = webkit(rig, &wk, &mut ri).await;
            wk.close().await;
            res?;
            r.extend(checks(run, &ri).into_iter().map(|(k, v)| (format!("{tag}: {k}"), v)));
            info.insert(tag.into(), Value::Object(ri));
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { narrow(&rp, &mut ri).await } else { wide(rig, &rp, &mut ri, throttle).await };
        // closed with its origin's localStorage cleared: the next page is a fresh one (#925)
        reset::clear_page(rig, rp).await?;
        res?;
        r.extend(checks(run, &ri).into_iter().map(|(k, v)| (format!("{tag}: {k}"), v)));
        info.insert(tag.into(), Value::Object(ri));
    }
    Ok(())
}

/// THE CASE (#925): the two white panels made by the page's `create` on the group's host, then
/// each run; its checks on `r` as `<id>: <run>: <name>`, its facts in `info` under `id`.
pub async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, id: &str) -> Result<()> {
    let throttle = fantastic_e2e::probe::knob("E71_THROTTLE").and_then(|v| v.parse().ok()).unwrap_or(8.0);
    let mut facts: Map<String, Value> = Map::new();
    let mut named: Vec<(String, bool)> = Vec::new();
    let res: Result<()> = async {
        let a = rig.panel_record("a", "e71_a", &white("A"), "", STILL_PY, &json!({"display_name": "A"}))?;
        reset::create(rig, CANVAS, &with(a, json!({"x": 100, "y": 100, "w": 300, "h": 200}))).await?;
        let b = rig.panel_record("b", "e71_b", &white("B"), "", STILL_PY, &json!({"display_name": "B"}))?;
        reset::create(rig, CANVAS, &with(b, json!({"x": 500, "y": 300, "w": 300, "h": 200}))).await?;
        run(rig, &mut named, &mut facts, throttle, TEST).await
    }
    .await;
    for (k, v) in &named {
        r.set(&format!("{id}: {k}"), *v);
    }
    info.insert(id.into(), Value::Object(facts));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_before_the_first_draw_is_counted_and_the_first_frames_are_found() {
        // [draws, cells shown, full view]
        let s = [json!([5, 0, true]), json!([5, 2, false]), json!([6, 2, false])];
        let f = round_facts(&json!(4), 5, &s);
        assert_eq!(f["cells_before_bg_frames"], 1);
        assert_eq!(f["first_bg_draw_frame"], 2);
        assert_eq!(f["first_cells_frame"], 1);
        assert_eq!((f["cells_at_end"].clone(), f["full_at_end"].clone()), (json!(2), json!(false)));
        let ok = round_facts(&json!(0), 5, &[json!([6, 2, false])]);
        assert_eq!(ok["cells_before_bg_frames"], 0);
        assert!(round_facts(&json!(0), 5, &[])["first_bg_draw_frame"].is_null());
        assert!(white("A").contains("<div style='background:#fff;height:100%'>A</div>"));
    }

    #[test]
    fn each_run_has_its_checks() {
        let mut wide = Map::new();
        wide.insert("bg_set".into(), json!(true));
        for i in 0..3 {
            wide.insert(format!("round{i}"), round_facts(&json!(0), 5, &[json!([6, 2, false])]));
        }
        assert!(checks(Run::Wide, &wide).iter().all(|(_, ok)| *ok));
        let mut narrow = Map::new();
        narrow.insert("leaves_ok".into(), json!(true));
        narrow.insert("mode".into(), json!("col"));
        narrow.insert("frames".into(), json!([]));
        assert_eq!(checks(Run::Narrow, &narrow), vec![("col_draws_both_cells_as_leaves_and_no_frame", true)]);
        narrow.insert("mode".into(), json!("spatial"));
        assert!(!checks(Run::Narrow, &narrow)[0].1);
    }
}
