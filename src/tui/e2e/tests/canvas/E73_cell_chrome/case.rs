//! E73 cell chrome (owner 2026-10-11): the controls in a cell's head show when the pointer is just
//! OUTSIDE a cell, on its real border (not only over the content); a handle on
//! every corner resizes it with the opposite corner fixed; and the hover costs
//! nothing measurable — the frame rate and the GPU process's CPU while the pointer
//! sweeps over the cells match the pointer at rest, over an animated background;
//! its minimize button makes the cell its head alone and back (as a double click on the
//! head does), and its full view button shows it alone (as a click on it in the tree does)
//! and, viewed full, takes it back to its view.
//!
//! Every head control reaches the canvas (#923): each is pressed through the driver and read
//! back from the canvas's own state (its `state` call) or the agent's record on disk — lock locks
//! and unlocks, reload asks the kernel for the renderer again, hide hides (the agent stays), Shift+hide
//! deletes it, a double click on the head minimizes and back, a drag of the head moves the cell,
//! the head's menu hides and deletes.
//!
//! Why whole product: the chrome shows on the pointer outside a cell, corner handles resize it, and the frame rate and GPU process CPU are measured in a real browser.
//!
//! It runs once in each run its registry tag lists (#926), each check named by its run:
//! wide is the free canvas above; webkit presses minimize, full view, lock, reload and hide in a WebKitGTK window (Linux)
//! with the window's own pointer and click, each read back as wide reads it; narrow (under 768 px) forces col, which draws the cells as the
//! dock's leaves with no frame, so no chrome, corner or head control: the narrow run holds that the
//! leaves are every shown cell, and says why the rest is not there.
//!
//! It runs as a case of E87's group (#925, `../E87_skins/probe.rs`): on the group's one launch,
//! its six file views made by the page's `create`; its checks named `E73: <run>: <name>`.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{calls_to, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::lines::ROOT;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::ui::{Ui, ACT_S, Q};
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Instant;

/// Its registry entry (#926): the runs its tag lists.
const TEST: &str = "E73_cell_chrome";

/// The animated background behind the cells: a plain shader of the page's list, picked by name
/// on the background agent (#845).
const BG: &str = "plasma-waves";
/// The canvas the cells are on.
const CANVAS: &str = "canvas_root";

/// Cell `i`: a file view agent (`file_bridge view: file`) on `cells/c<i>.txt`, placed in a 3-wide grid.
fn cell(i: i64) -> Value {
    json!({"id": format!("c{i}"), "handler_module": "file_bridge.tools", "display_name": format!("C{i}"), "view": "file", "bridge": "files",
           "path": format!("cells/c{i}.txt"), "can": {"files": {"call": ["read", "watch_path", "unwatch_path"]}},
           "x": 120 + (i % 3) * 420, "y": 120 + (i / 3) * 360, "w": 360, "h": 280})
}

const FPS: &str = "new Promise(res=>{let n=0;const t=performance.now();const f=()=>{n++; if(performance.now()-t<1000) requestAnimationFrame(f); else res(n)}; requestAnimationFrame(f)})";
const COUNT: &str = "(()=>{window.__n=0; window.__t0=performance.now(); const f=()=>{window.__n++; requestAnimationFrame(f)}; if(!window.__counting){window.__counting=1; requestAnimationFrame(f)}})()";
/// The cell whose ▁ and ⤢ buttons are pressed.
const BUTTONS: &str = "c1";

async fn mv(pg: &Page, x: f64, y: f64) -> Result<()> {
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    Ok(())
}

/// A user's click on a head control: the pointer comes to the button first, which hovers the
/// cell and shows its chrome (unhovered, the head takes no pointer), then the click.
async fn press(cell: &fantastic_e2e::ui::Cell<'_>, name: &str) -> Result<()> {
    cell.part(name).hover().await?;
    cell.control(name).await?;
    Ok(())
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

/// THIS test's Chrome GPU process only (its own profile dir is on its args): every other test's headless Chrome runs at the same time.
async fn gpu_cpu(profile: &str) -> f64 {
    fantastic_e2e::oslayer::cpu_percent(&["--type=gpu-process", profile]).await
}

/// Frames counted IN the page over `secs`, the pointer moved (or not) between counts; the GPU
/// process sampled as it goes into `cpu`, so every reading is kept as evidence.
async fn sample(pg: &Page, profile: &str, sweep: bool, secs: f64, cpu: &mut Vec<f64>) -> Result<(i64, i64)> {
    pg.js(COUNT).await?;
    let mut k: i64 = 0;
    let t0 = Instant::now();
    while t0.elapsed().as_secs_f64() < secs {
        if sweep {
            mv(pg, (100 + (k * 37) % 1200) as f64, (100 + (k * 53) % 700) as f64).await?;
        }
        k += 1;
        if k % 10 == 0 {
            cpu.push(gpu_cpu(profile).await);
        }
        // the pointer sweeps and the GPU process is sampled at the page's own pace: two frames a step
        pg.frames(2).await?;
    }
    let fps = f(&pg.js("Math.round(window.__n * 1000 / (performance.now() - window.__t0))").await?).round_ties_even() as i64;
    let mean = cpu.iter().sum::<f64>() / cpu.len().max(1) as f64;
    Ok((fps, mean.round_ties_even() as i64))
}

/// The opacity of the controls in cell `id`'s head (`1`: they show).
async fn controls_shown(ui: &Ui<'_>, id: &str) -> Result<Value> {
    Ok(json!(ui.cell(id).part("controls").style("opacity").await?))
}

/// Where the canvas placed cell `id`, `[x, y, w, h]` (`null` when absent).
async fn geo(ui: &Ui<'_>, id: &str) -> Result<Value> {
    Ok(json!(ui.cell(id).placed().await?))
}

async fn state(ui: &Ui<'_>, id: &str) -> Result<Value> {
    let c = ui.cell(id);
    Ok(json!({
        "min": c.minimized().await?,
        "full": c.full().await? && ui.canvas().full_view().await?,
        "hash": ui.term_js("location.hash").await?,
        "pressed": c.part("max").attr("aria-pressed").await?,
    }))
}

fn best(v: &[(i64, i64)]) -> (i64, i64) {
    let mut b = v[0];
    for x in v {
        if x.0 > b.0 {
            b = *x;
        }
    }
    b
}

/// The wide run: the free canvas, every check of the chrome, then the head's controls.
async fn wide(rig: &Rig, pg: &Page, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    ui.until(20.0, || async { Ok(ui.frames().await?.len() == 6) }).await?;
    // the sidebar comes after the frames (the presets name it; its box shows before its renderer
    // fills it) and moves the canvas over once drawn: measure after it is drawn
    let list = ui.agents_list();
    ui.until(20.0, || list.shown()).await?;
    rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "background", "background": BG})).await?;
    pg.settled().await?;
    let c0 = ui.cell("c0").body();
    ui.until(10.0, || c0.present()).await?;
    let body = c0.rect().await?.ok_or("no c0 body")?;
    info.insert("c0".into(), json!({"x": body.x, "y": body.y, "w": body.w, "h": body.h}));
    let mut at_measure = Vec::new();
    for id in ui.frames().await? {
        at_measure.push(format!("{id}:{}", ui.cell(&id).body().present().await?));
    }
    info.insert("frames_at_measure".into(), json!(at_measure));
    // 1. the pointer 10px ABOVE the cell and 10px RIGHT of it: the chrome shows
    mv(&pg, 700.0, 880.0).await?;
    pg.settled().await?;
    info.insert("head_away".into(), controls_shown(&ui, "c0").await?);
    // (the cell begins at its head, over the body)
    let head = ui.cell("c0").part("frame-head").rect().await?.ok_or("no c0 head")?;
    mv(&pg, body.x + 60.0, head.y - 10.0).await?;
    pg.settled().await?;
    info.insert("head_above".into(), controls_shown(&ui, "c0").await?);
    mv(&pg, 700.0, 880.0).await?;
    pg.settled().await?;
    mv(&pg, body.x + body.w + 10.0, body.y + 60.0).await?;
    pg.settled().await?;
    info.insert("head_right".into(), controls_shown(&ui, "c0").await?);
    // 2. every corner resizes; the opposite corner stays
    let mut corners = Map::new();
    for (corner, dx, dy) in [("nw", -30.0, -20.0), ("ne", 30.0, -20.0), ("sw", -30.0, 20.0), ("se", 30.0, 20.0)] {
        let c4 = ui.cell("c4");
        let before = geo(&ui, "c4").await?;
        let fr = c4.body().rect().await?.ok_or("no c4 body")?;
        mv(&pg, fr.x + 40.0, fr.y + 40.0).await?;
        pg.settled().await?;
        let h = c4.part(&format!("resize:{corner}")).rect().await?.ok_or("no resize handle")?;
        let (cx, cy) = (h.x + h.w / 2.0, h.y + h.h / 2.0);
        mv(&pg, cx, cy).await?;
        pg.mouse("mousePressed", cx, cy, 1, 0).await?;
        pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": cx + dx, "y": cy + dy, "buttons": 1})).await?;
        pg.mouse("mouseReleased", cx + dx, cy + dy, 1, 0).await?;
        pg.settled().await?;
        let after = geo(&ui, "c4").await?;
        corners.insert(corner.into(), json!([before, after]));
    }
    info.insert("corners".into(), Value::Object(corners));
    // 3. the cost of hovering: at rest vs the pointer sweeping over the cells
    mv(&pg, 1390.0, 890.0).await?;
    // the runner's frame rate with nothing moving, before the samples
    info.insert("baseline_fps".into(), pg.js(FPS).await?);
    // interleaved, rest then sweep, three pairs: a shared runner's load comes and goes, and each
    // pair meets the same load. Every sample is kept as evidence
    let profile = rig.art.join("chrome").to_string_lossy().to_string();
    let (mut rests, mut sweeps) = (Vec::new(), Vec::new());
    let (mut cpu_rests, mut cpu_sweeps) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        let (mut cpu_rest, mut cpu_sweep) = (Vec::new(), Vec::new());
        rests.push(sample(&pg, &profile, false, 1.5, &mut cpu_rest).await?);
        sweeps.push(sample(&pg, &profile, true, 1.5, &mut cpu_sweep).await?);
        cpu_rests.push(cpu_rest);
        cpu_sweeps.push(cpu_sweep);
    }
    info.insert("gpu_cpu".into(), json!({"rest": cpu_rests, "sweep": cpu_sweeps}));
    info.insert("rest".into(), json!(best(&rests)));
    info.insert("sweep".into(), json!(best(&sweeps)));
    info.insert("samples".into(), json!({"rest": rests, "sweep": sweeps}));
    // 4. the ▁ and ⤢ buttons on c1
    info.insert("buttons".into(), buttons(&ui, BUTTONS).await?);
    // 5. every head control, pressed and read back from the canvas or the record (#923)
    let mut ctl = Map::new();
    ctl.insert("lock".into(), outcome(lock(rig, &ui, "c0").await));
    ctl.insert("reload".into(), outcome(reload(rig, &ui, "c0").await));
    ctl.insert("close".into(), outcome(close(rig, &ui, "c0").await));
    ctl.insert("shift_close".into(), outcome(shift_close(rig, pg, &ui).await));
    ctl.insert("head_double_click".into(), outcome(head_double_click(rig, &ui).await));
    ctl.insert("head_drag".into(), outcome(head_drag(rig, &ui).await));
    ctl.insert("menu_hide".into(), outcome(menu(rig, &ui, "c3", "hide").await));
    ctl.insert("menu_delete".into(), outcome(menu(rig, &ui, "c4", "delete").await));
    info.insert("controls".into(), Value::Object(ctl));
    Ok(())
}

/// The ▁ and ⤢ buttons on cell `id`, each pressed twice: what the page shows after each press.
async fn buttons(ui: &Ui<'_>, id: &str) -> Result<Value> {
    let mut steps = Map::new();
    let c = ui.cell(id);
    press(&c, "min").await?;
    ui.until(5.0, || c.minimized()).await?;
    steps.insert("min".into(), state(ui, id).await?);
    press(&c, "min").await?;
    ui.until(5.0, || async { Ok(!c.minimized().await?) }).await?;
    steps.insert("unmin".into(), state(ui, id).await?);
    press(&c, "max").await?;
    ui.until(5.0, || c.full()).await?;
    steps.insert("max".into(), state(ui, id).await?);
    press(&c, "max").await?;
    ui.until(5.0, || async { Ok(!ui.canvas().full_view().await?) }).await?;
    steps.insert("back".into(), state(ui, id).await?);
    Ok(Value::Object(steps))
}

/// The cells the webkit run presses: the wide run hid c0 and c3 and deleted c1 and c4.
const WEBKIT_BUTTONS: &str = "c2";
const WEBKIT_CONTROLS: &str = "c5";

/// The webkit run (#926): the free canvas in a WebKitGTK window (picked on the view switch: the
/// window opens in the page's own default view), by the same driver: the window's own pointer and
/// click. The ▁ and ⤢ buttons, 🔒, ⟳ and ×, each read back as the wide run reads it. The pointer
/// at a point beside a cell, a corner's drag, the hover's cost, Shift+×, a double click, a head
/// drag and the head's menu are made by Chrome's input: the wide run's.
async fn webkit(rig: &Rig, wk: &WebKitGtk, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::webkit(wk);
    info.insert("ua".into(), json!(wk.ua));
    let canvas = ui.canvas();
    ui.until(30.0, || canvas.present()).await?;
    // the lists come after the canvas and move its switch
    ui.expect("the lists", 20.0, || async { ui.agents_list().shown().await }).await?;
    canvas.switch("spatial").click().await?;
    ui.until(20.0, || async { Ok(ui.frames().await?.iter().any(|f| f == WEBKIT_BUTTONS) && ui.frames().await?.iter().any(|f| f == WEBKIT_CONTROLS)) }).await?;
    let list = ui.agents_list();
    ui.until(20.0, || list.shown()).await?;
    // a frame is on the page before it is laid out: its buttons have a box by then
    ui.expect("the heads laid out", 20.0, || async {
        for id in [WEBKIT_BUTTONS, WEBKIT_CONTROLS] {
            if !ui.cell(id).part("min").rect().await?.is_some_and(|r| r.w > 0.0) {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await?;
    info.insert("frames".into(), json!(ui.frames().await?));
    info.insert("buttons".into(), buttons(&ui, WEBKIT_BUTTONS).await?);
    let mut ctl = Map::new();
    ctl.insert("lock".into(), outcome(lock(rig, &ui, WEBKIT_CONTROLS).await));
    ctl.insert("reload".into(), outcome(reload(rig, &ui, WEBKIT_CONTROLS).await));
    ctl.insert("close".into(), outcome(close(rig, &ui, WEBKIT_CONTROLS).await));
    info.insert("controls".into(), Value::Object(ctl));
    info.insert("not here".into(), json!("the chrome at a point beside a cell, the corners, the hover's cost, Shift+×, the head's double click, drag and menu are made by Chrome's input (CDP): the wide run's"));
    Ok(())
}

/// The narrow run: col is forced (under 768 px), every shown cell a leaf of the dock, no frame.
async fn narrow(rig: &Rig, pg: &Page, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    ui.hooked(30.0).await?;
    // the cells the canvas shows (the wide run hid c0 and c3 and deleted c1 and c4): its own state says which
    let st = rig.canvas_state(CANVAS).await?;
    let mut shown: Vec<String> = st["cells"].as_array().into_iter().flatten().filter(|c| c["place"]["hidden"] != json!(true)).filter_map(|c| c["id"].as_str().map(str::to_string)).collect();
    shown.sort();
    let leaves_ok = ui.until(20.0, || async { let mut l = ui.leaves().await?; l.sort(); Ok(l == shown) }).await?;
    let s = ui.state().await?;
    info.insert("shown".into(), json!(shown));
    info.insert("leaves".into(), json!(ui.leaves().await?));
    info.insert("leaves_ok".into(), json!(leaves_ok));
    info.insert("mode".into(), json!(s.view_mode.shown));
    info.insert("frames".into(), json!(s.frames));
    info.insert("chrome".into(), json!("not here: col (forced under 768 px, view_mode.js effectiveMode) draws the cells as the dock's leaves (canvas_state.js planOf), which carry no frame: no chrome to show, no corner to resize, no head control or head menu to press, and so no hover cost to measure"));
    Ok(())
}

/// A control's facts, or its failure as facts (the error names the step): a control that cannot be pressed fails its own check, not the others.
fn outcome(res: Result<Value>) -> Value {
    res.unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}))
}

/// Cell `id` as the canvas's state holds it (its `state` call); `None` once the canvas holds no such cell.
async fn held(rig: &Rig, id: &str) -> Result<Option<Value>> {
    let st = rig.canvas_state(CANVAS).await?;
    Ok(st["cells"].as_array().into_iter().flatten().find(|c| c["id"] == id).cloned())
}

/// Ask the canvas's state for cell `id` again at each change of the page until `want` holds of it
/// ([`ACT_S`] the guard): whether it did, and the last answer (`null`: no such cell).
async fn until_held(rig: &Rig, ui: &Ui<'_>, id: &str, want: impl Fn(Option<&Value>) -> bool) -> Result<(bool, Value)> {
    let last = std::sync::Mutex::new(Value::Null);
    let ok = ui
        .until(ACT_S, || async {
            let c = held(rig, id).await?;
            let ok = want(c.as_ref());
            *last.lock().expect("lock") = c.unwrap_or(Value::Null);
            Ok(ok)
        })
        .await?;
    Ok((ok, last.into_inner().expect("lock")))
}

/// Whether agent `id`'s record on disk is there (`want`) once the loader has had its say ([`ACT_S`] the guard).
async fn recorded(rig: &Rig, id: &str, want: bool) -> bool {
    fantastic_e2e::fswatch::until(&rig.state(), || rig.host_record(id).is_some() == want, ACT_S).await
}

/// How many times the page asked the kernel for a renderer: the kernel root's own `renderer` rows
/// in the host's log (`kernel_state call renderer`; a frame that mounts its renderer asks once).
fn renderer_asks(log: &str) -> usize {
    calls_to(log, ROOT).iter().filter(|l| l.split_whitespace().nth(2) == Some("renderer")).count()
}

/// 🔒 on cell `id` (the wide run's c0), then again: the canvas holds the agent's delete lock on, then off.
async fn lock(rig: &Rig, ui: &Ui<'_>, id: &str) -> Result<Value> {
    let c = ui.cell(id);
    press(&c, "lock").await?;
    let (on, a) = until_held(rig, ui, id, |x| x.is_some_and(|x| x["delete_lock"] == true)).await?;
    // the page sends on or off from what it heard: it has drawn the lock shut before the second press
    ui.expect(&format!("{id}'s lock drawn shut"), ACT_S, || async { Ok(c.part("lock").attr("class").await?.is_some_and(|k| k.contains("locked"))) }).await?;
    press(&c, "lock").await?;
    let (off, b) = until_held(rig, ui, id, |x| x.is_some_and(|x| x["delete_lock"] == false)).await?;
    Ok(json!({"ok": on && off, "on": a["delete_lock"], "off": b["delete_lock"]}))
}

/// ⟳ on cell `id` (the wide run's c0): the page asks the kernel for its renderer again (the kernel's own rows) and it draws again.
async fn reload(rig: &Rig, ui: &Ui<'_>, id: &str) -> Result<Value> {
    let c = ui.cell(id);
    let before = renderer_asks(&read_lossy(&rig.log));
    press(&c, "reload").await?;
    let asked = ui.until(ACT_S, || async { Ok(renderer_asks(&read_lossy(&rig.log)) > before) }).await?;
    let drawn = ui.until(ACT_S, || c.drawn()).await?;
    let text: Option<String> = c.text().await?.map(|t| t.chars().take(120).collect());
    Ok(json!({"ok": asked && drawn, "asks_before": before, "asks_after": renderer_asks(&read_lossy(&rig.log)), "drawn": drawn, "text": text}))
}

/// × on cell `id` (the wide run's c0): the canvas holds it hidden, and its agent stays (in the canvas, its record on disk).
async fn close(rig: &Rig, ui: &Ui<'_>, id: &str) -> Result<Value> {
    press(&ui.cell(id), "close").await?;
    let (hidden, a) = until_held(rig, ui, id, |x| x.is_some_and(|x| x["place"]["hidden"] == true)).await?;
    let kept = recorded(rig, id, true).await;
    Ok(json!({"ok": hidden && kept, "place": a["place"], "record": kept}))
}

/// Shift+× on c1: the canvas no longer holds it, and its record is gone.
async fn shift_close(rig: &Rig, pg: &Page, ui: &Ui<'_>) -> Result<Value> {
    let x = ui.cell("c1").part("close");
    let r = x.rect().await?.ok_or("no c1 close button")?;
    // the pointer comes onto the button first: an unhovered head takes none
    mv(pg, r.x + r.w / 2.0, r.y + r.h / 2.0).await?;
    x.click_shift().await?;
    let (left, _) = until_held(rig, ui, "c1", |x| x.is_none()).await?;
    let gone = recorded(rig, "c1", false).await;
    Ok(json!({"ok": left && gone, "canvas_let_go": left, "record_gone": gone}))
}

/// A double click on c3's head (its picture: under the pointer the controls stand over the end of a narrow cell's name), then again: the canvas holds it minimized, then not.
async fn head_double_click(rig: &Rig, ui: &Ui<'_>) -> Result<Value> {
    let c = ui.cell("c3");
    let t = c.part("frame-face");
    t.hover().await?;
    t.double_click().await?;
    let (min, _) = until_held(rig, ui, "c3", |x| x.is_some_and(|x| x["place"]["min"] == true)).await?;
    // the bar is drawn before the second double click lands on its head
    ui.expect("c3 drawn as its bar", ACT_S, || c.minimized()).await?;
    t.hover().await?;
    t.double_click().await?;
    let (back, _) = until_held(rig, ui, "c3", |x| x.is_some_and(|x| x["place"]["min"] == false)).await?;
    ui.expect("c3 drawn whole again", ACT_S, || async { Ok(!c.minimized().await?) }).await?;
    Ok(json!({"ok": min && back, "minimized": min, "back": back}))
}

/// A drag of c3's head 30 px left and 24 px down: the canvas holds it moved that way, its size kept.
async fn head_drag(rig: &Rig, ui: &Ui<'_>) -> Result<Value> {
    let p0 = held(rig, "c3").await?.ok_or("the canvas holds no c3")?["place"].clone();
    let t = ui.cell("c3").part("frame-face");
    t.hover().await?;
    t.drag_by(-30.0, 24.0).await?;
    let (_, a) = until_held(rig, ui, "c3", |x| x.is_some_and(|x| x["place"]["x"] != p0["x"] || x["place"]["y"] != p0["y"])).await?;
    let p1 = &a["place"];
    let n = |p: &Value, k: &str| p[k].as_f64().unwrap_or(f64::NAN);
    let ok = n(p1, "x") < n(&p0, "x") && n(p1, "y") > n(&p0, "y") && p1["w"] == p0["w"] && p1["h"] == p0["h"];
    Ok(json!({"ok": ok, "before": p0, "after": p1}))
}

/// The head's menu on cell `id` (a right click on its picture), then `intent`: `hide` leaves the
/// agent in the canvas hidden, its record kept; `delete` takes it out, its record gone.
async fn menu(rig: &Rig, ui: &Ui<'_>, id: &str, intent: &str) -> Result<Value> {
    let t = ui.cell(id).part("frame-face");
    t.hover().await?;
    t.right_click().await?;
    let item = ui.at(&[Q::part("cell-menu"), Q::part(&format!("menu:{intent}"))]);
    ui.expect(&format!("{id}'s head menu"), ACT_S, || item.present()).await?;
    item.click().await?;
    if intent == "hide" {
        let (hidden, a) = until_held(rig, ui, id, |x| x.is_some_and(|x| x["place"]["hidden"] == true)).await?;
        let kept = recorded(rig, id, true).await;
        return Ok(json!({"ok": hidden && kept, "place": a["place"], "record": kept}));
    }
    let (left, _) = until_held(rig, ui, id, |x| x.is_none()).await?;
    let gone = recorded(rig, id, false).await;
    Ok(json!({"ok": left && gone, "canvas_let_go": left, "record_gone": gone}))
}

/// Each run its registry tag lists (#926): a Chrome run opens the page at the run's viewport; a
/// run WebKitGTK drives is not a page of this probe, its note says so.
async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>, test: &str) -> Result<()> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, test)? {
        let tag = run.name();
        let mut ri = Map::new();
        if cfg.driver(run) == Driver::Webkitgtk {
            if let Some(why) = webdriver::no_window() {
                info.insert(format!("{tag} run"), json!(format!("not run: {why}")));
                continue;
            }
            // the two cells left shown stand in the grid's third column, past the window's right edge beside the lists:
            // they are moved into it (the canvas's `move`, as the page sends it), where a pointer reaches their heads
            for (id, y) in [(WEBKIT_BUTTONS, 120), (WEBKIT_CONTROLS, 480)] {
                rig.move_cell(CANVAS, id, &json!({"x": 120, "y": y, "w": 360, "h": 280})).await?;
            }
            let (w, h) = cfg.viewport(run);
            let mut wk = WebKitGtk::start(&rig.url, w, h, &rig.art).await?;
            let res = webkit(rig, &wk, &mut ri).await;
            wk.close().await;
            res?;
            r.extend(webkit_checks(&ri).into_iter().map(|(k, v)| (format!("{tag}: {k}"), v)));
            info.insert(tag.into(), Value::Object(ri));
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { narrow(rig, &rp, &mut ri).await } else { wide(rig, &rp, &mut ri).await };
        ri.insert("console".into(), json!(rp.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect::<Vec<_>>()));
        // closed with its origin's localStorage cleared: the next page is a fresh one (#925)
        reset::clear_page(rig, rp).await?;
        res?;
        let named = if run == Run::Narrow { narrow_checks(&ri) } else { checks(&ri) };
        r.extend(named.into_iter().map(|(k, v)| (format!("{tag}: {k}"), v)));
        info.insert(tag.into(), Value::Object(ri));
    }
    Ok(())
}

/// One corner: it grew both ways, and the corner opposite the one dragged did not move.
fn fixed(corner: &str, pair: &Value) -> bool {
    let n = |side: &Value, i: usize| side.get(i).and_then(Value::as_f64).unwrap_or(f64::NAN);
    let (b, a) = (&pair[0], &pair[1]);
    let (l0, t0, w0, h0) = (n(b, 0), n(b, 1), n(b, 2), n(b, 3));
    let (l1, t1, w1, h1) = (n(a, 0), n(a, 1), n(a, 2), n(a, 3));
    let (right0, bottom0, right1, bottom1) = (l0 + w0, t0 + h0, l1 + w1, t1 + h1);
    let grew = w1 != w0 && h1 != h0;
    let keep = match corner {
        "nw" => right1 == right0 && bottom1 == bottom0,
        "ne" => l1 == l0 && bottom1 == bottom0,
        "sw" => right1 == right0 && t1 == t0,
        _ => l1 == l0 && t1 == t0,
    };
    grew && keep
}

/// The webkit run's checks: the wide run's own, of the controls the window's pointer and click press.
const IN_WEBKIT: [&str; 6] =
    ["min_button_minimizes", "max_button_views_full", "max_button_goes_back", "lock_button_locks_and_unlocks", "reload_button_asks_the_renderer_again", "close_hides_the_cell_and_the_agent_stays"];

fn webkit_checks(info: &Map<String, Value>) -> Vec<(&'static str, bool)> {
    checks_of(info, WEBKIT_BUTTONS).into_iter().filter(|(k, _)| IN_WEBKIT.contains(k)).collect()
}

fn checks(info: &Map<String, Value>) -> Vec<(&'static str, bool)> {
    checks_of(info, BUTTONS)
}

/// The checks from a run's facts; `buttons` is the cell whose ▁ and ⤢ were pressed (the address names it viewed full).
fn checks_of(info: &Map<String, Value>, buttons: &str) -> Vec<(&'static str, bool)> {
    let s = |k: &str| info.get(k).and_then(Value::as_str).map(str::to_string);
    let b = info.get("buttons").cloned().unwrap_or_else(|| json!({}));
    let flag = |step: &str, k: &str, default: bool| b[step][k].as_bool().unwrap_or(default);
    let corners = info.get("corners").cloned().unwrap_or_else(|| json!({}));
    let ctl = |k: &str| info.get("controls").and_then(|c| c.get(k)).and_then(|c| c.get("ok")) == Some(&json!(true));
    vec![
        ("chrome_hidden_away", s("head_away").as_deref() == Some("0")),
        ("chrome_shows_above_the_cell", s("head_above").as_deref() == Some("1")),
        ("chrome_shows_beside_the_cell", s("head_right").as_deref() == Some("1")),
        ("every_corner_resizes", ["nw", "ne", "sw", "se"].iter().all(|c| fixed(c, &corners[c]))),
        ("min_button_minimizes", flag("min", "min", false) && !flag("unmin", "min", true)),
        ("max_button_views_full", flag("max", "full", false) && b["max"]["hash"].as_str().unwrap_or("").contains(buttons) && b["max"]["pressed"] == "true"),
        ("max_button_goes_back", b["back"]["full"].as_bool() == Some(false) && b["back"]["pressed"] == "false"),
        ("lock_button_locks_and_unlocks", ctl("lock")),
        ("reload_button_asks_the_renderer_again", ctl("reload")),
        ("close_hides_the_cell_and_the_agent_stays", ctl("close")),
        ("shift_close_deletes_the_agent", ctl("shift_close")),
        ("head_double_click_minimizes_and_back", ctl("head_double_click")),
        ("head_drag_moves_the_cell", ctl("head_drag")),
        ("head_menu_hide_hides_the_cell", ctl("menu_hide")),
        ("head_menu_delete_deletes_the_agent", ctl("menu_delete")),
    ]
}

/// The narrow run's checks: col draws every shown cell as a leaf of the dock, and no frame.
fn narrow_checks(info: &Map<String, Value>) -> Vec<(&'static str, bool)> {
    let shown = info.get("shown").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    let frames = info.get("frames").and_then(Value::as_array).is_some_and(Vec::is_empty);
    let col = info.get("mode").and_then(Value::as_str) == Some("col");
    vec![("col_draws_every_shown_cell_as_a_leaf_and_no_frame", shown && frames && col && info.get("leaves_ok") == Some(&json!(true)))]
}

/// THE CASE (#925): the six file views made by the page's `create` on the group's host, then each
/// run; its checks on `r` as `<id>: <run>: <name>`, its facts in `info` under `id`.
pub async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, id: &str) -> Result<()> {
    let mut facts: Map<String, Value> = Map::new();
    let mut named: Vec<(String, bool)> = Vec::new();
    let res: Result<()> = async {
        std::fs::create_dir_all(rig.proj.join("cells"))?;
        for i in 0..6 {
            std::fs::write(rig.proj.join("cells").join(format!("c{i}.txt")), format!("cell {i}\n"))?;
        }
        for i in 0..6 {
            reset::create(rig, CANVAS, &cell(i)).await?;
        }
        run(rig, &mut named, &mut facts, TEST).await
    }
    .await;
    for (k, v) in &named {
        r.set(&format!("{id}: {k}"), *v);
    }
    println!("{}", serde_json::to_string_pretty(&facts)?.chars().take(2500).collect::<String>());
    // the frame-cost evidence on every run
    let wide = facts.get(Run::Wide.name()).cloned().unwrap_or(Value::Null);
    let g = |k: &str| wide.get(k).cloned().unwrap_or(Value::Null);
    let evidence = json!({"baseline_fps": g("baseline_fps"), "rest": g("samples")["rest"], "sweep": g("samples")["sweep"],
        "gpu_cpu": g("gpu_cpu"), "best_rest": g("rest"), "best_sweep": g("sweep")});
    println!("E73 evidence: {evidence}");
    info.insert(id.into(), Value::Object(facts));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corner_resize_keeps_the_opposite_corner() {
        let pair = json!([[100.0, 100.0, 360.0, 280.0], [70.0, 80.0, 390.0, 300.0]]);
        assert!(fixed("nw", &pair));
        assert!(!fixed("se", &pair));
        assert!(!fixed("nw", &json!([[1.0, 1.0, 5.0, 5.0], [1.0, 1.0, 5.0, 5.0]])));
    }

    #[test]
    fn the_cells_are_placed_file_views() {
        let c = cell(4);
        assert_eq!((c["x"].as_i64(), c["y"].as_i64(), c["w"].as_i64(), c["h"].as_i64()), (Some(540), Some(480), Some(360), Some(280)));
        assert_eq!((c["view"].as_str(), c["path"].as_str()), (Some("file"), Some("cells/c4.txt")));
    }

    #[test]
    fn the_best_sample_is_the_first_fastest() {
        assert_eq!(best(&[(20, 1), (24, 2), (24, 3)]), (24, 2));
    }

    #[test]
    fn the_verdict_reads_the_buttons() {
        let mut info = Map::new();
        info.insert("head_away".into(), json!("0"));
        let r = checks(&info);
        assert!(r[0].1 && !r[1].1);
    }

    #[test]
    fn the_verdict_reads_each_head_control() {
        let names = ["lock", "reload", "close", "shift_close", "head_double_click", "head_drag", "menu_hide", "menu_delete"];
        let mut info = Map::new();
        info.insert("controls".into(), Value::Object(names.iter().map(|n| ((*n).to_string(), json!({"ok": true}))).collect()));
        let r = checks(&info);
        assert_eq!(r.len(), 15);
        assert!(r[7..].iter().all(|(_, ok)| *ok));
        info["controls"]["head_drag"] = outcome(Err("ui step `drag_by` failed".into()));
        assert!(!checks(&info).iter().find(|(k, _)| *k == "head_drag_moves_the_cell").unwrap().1);
        assert_eq!(info["controls"]["head_drag"]["error"], json!("ui step `drag_by` failed"));
    }

    #[test]
    fn the_renderer_asks_are_the_kernels_renderer_rows() {
        let log = "[3] kernel_state call renderer\n[4] kernel_state call renderers\n[5] c0 call renderer\n[6] kernel_state settle \nnoise\n[9] kernel_state call renderer by page\n";
        assert_eq!(renderer_asks(log), 2);
    }

    #[test]
    fn the_narrow_verdict_wants_col_every_shown_cell_a_leaf_and_no_frame() {
        let mut info = Map::new();
        info.insert("shown".into(), json!(["c2", "c5"]));
        info.insert("frames".into(), json!([]));
        info.insert("leaves_ok".into(), json!(true));
        info.insert("mode".into(), json!("col"));
        assert!(narrow_checks(&info)[0].1);
        info.insert("frames".into(), json!(["c2"]));
        assert!(!narrow_checks(&info)[0].1);
    }
}
