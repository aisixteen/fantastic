//! E78 fit — a panel sizes its frame to what it draws (`ctx.fit()`, open point O5's default).
//! A case of E155's Renderers group (#925).
//!
//! Why whole product: the page measures a panel's body in a real browser and sends the canvas `move` with the new size.
//!
//! The spec has no `fit` verb. Each panel here is a py_agent, made by the page's `create` in the
//! case, whose own verb `fit` emits
//! `{type: fit, max_width?}`; its renderer hears it (`ctx.agent.on`), calls the page's
//! `ctx.fit({max_width?})` (the page measures the body and sends the canvas `move` with
//! the new w/h) and reports what it got back through `ctx.agent.call({type: fitted, …})`,
//! which the agent keeps for its `last` verb. The probe asks through the page: the
//! program's verbs `fit` and `last`, as the page calls them.
//!
//! It runs once in each run its registry entry's tag lists (#926), each check named by its run:
//! wide fits frames on the free canvas; webkit holds the wide run's checks in a WebKitGTK window
//! (Linux), the free canvas picked on the view switch. Narrow (under 768 px) forces col, which draws each panel as
//! a leaf of the dock, mounted as an embed (`renderers.js`): its `ctx.fit` measures the same and
//! moves no cell. The narrow run puts the seeded rects back first (the canvas's `move`, as the
//! page sends it), then holds the measured replies, the refusal, and that the layout keeps those
//! rects; a frame's size and overflow are not there (no frame), its info says so.

use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// Its entry in the UI test registry: the runs its tag lists are the runs this case makes.
const ENTRY: &str = "E78_fit";

/// The three panels: id, name, seeded rect `[x, y, w, h]`.
const PANELS: [(&str, &str, [i64; 4]); 3] = [("sb", "e78_sb", [100, 100, 200, 120]), ("tb", "e78_tb", [100, 600, 200, 120]), ("tx", "e78_tx", [900, 100, 200, 120])];

const BOX: &str = "<div style='width:640px;height:360px;background:#246'>box</div>";
const VERBS: &str = "fit: {doc: \"Asks the renderer to size the frame to its content. Returns {asked}.\", schema: {type: object, properties: {max_width: {type: integer}}, additionalProperties: false}}\n\
fitted: {doc: \"The renderer's report of a fit: keeps {width, height, overflowed}. Returns {ok}.\", schema: {type: object, properties: {width: {type: number}, height: {type: number}, overflowed: {type: boolean}}, additionalProperties: false}}\n\
last: {doc: \"What the last fit measured: {width, height, overflowed}, or {} before one.\", schema: {type: object, properties: {}, additionalProperties: false}}\n";
const PROGRAM: &str = "import fantastic_agent as fa\n\
last = {}\n\
def fit(p):\n    global last\n    last = {}\n    fa.emit({\"type\": \"fit\", **({\"max_width\": p[\"max_width\"]} if \"max_width\" in p else {})})\n    return {\"asked\": True}\n\
def latest(p):\n    return last\n\
def got(p):\n    global last\n    last = {k: p.get(k) for k in (\"width\", \"height\", \"overflowed\")}\n    return {\"ok\": True}\n\
fa.serve({\"fit\": fit, \"fitted\": got, \"last\": latest})\n";

/// The renderer: draws `html` with the 8 px margin a page body has, and fits on its agent's ask.
fn renderer(html: &str) -> String {
    format!(
        "export function mount(ctx) {{\n  ctx.body.style.margin = '0';\n  ctx.body.style.padding = '8px';\n  ctx.body.innerHTML = {};\n  \
return ctx.agent.on(async (p) => {{\n    if (p.type !== 'fit') return;\n    const r = await ctx.fit(p.max_width ? {{ max_width: p.max_width }} : {{}});\n    \
await ctx.agent.call({{ type: 'fitted', width: r.width, height: r.height, overflowed: r.overflowed }});\n  }});\n}}\n",
        serde_json::to_string(html).unwrap_or_default()
    )
}

fn text() -> String {
    format!("<p style='margin:0;font:16px sans-serif'>{}</p>", "fit to content wraps this paragraph at the width it is given. ".repeat(12))
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 4.0
}

fn num(v: &Value, k: &str, default: f64) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(default)
}

/// What the page sends: the panel's own verbs (`fit`, `last`) as the page calls them.
async fn send(rig: &Rig, target: &str, payload: Value) -> Value {
    rig.cell_call(target, payload).await.unwrap_or_else(|e| json!({"error": e.to_string()}))
}

/// Ask the panel to fit, then its report once the renderer sent it (`{}` when it never did):
/// asked again at each change of the page, 10 s the guard.
async fn fit(rig: &Rig, ui: &Ui<'_>, cid: &str, payload: Value) -> Value {
    let asked = send(rig, cid, payload).await;
    if asked.get("asked").is_none() {
        return asked;
    }
    let report = std::sync::Mutex::new(json!({}));
    let _ = ui
        .until(10.0, || async {
            let got = send(rig, cid, json!({"type": "last"})).await;
            let done = got.get("width").is_some_and(|w| !w.is_null());
            if done {
                *report.lock().expect("lock") = got;
            }
            Ok(done)
        })
        .await;
    report.into_inner().expect("lock")
}

/// The canvas's placement of each child, from its state (`{id: {x,y,w,h,…}}`).
async fn places(rig: &Rig) -> Result<Map<String, Value>> {
    let st = rig.canvas_state("canvas_root").await?;
    Ok(st["cells"].as_array().into_iter().flatten().map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["place"].clone())).collect())
}

fn held(rs: &Map<String, Value>, info: &Map<String, Value>) -> bool {
    ["sb", "tb", "tx"].iter().all(|k| near(rs.get(*k).map_or(0.0, |r| num(r, "w", 0.0)), num(&info[&format!("{k}_reply")], "width", -99.0)))
}

/// The wide run: each panel fits its frame on the free canvas.
async fn wide(rig: &Rig, pg: &Page, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    frames(rig, &Ui::new(pg), Some(pg), r, info).await
}

/// The webkit run (#926): the wide run's checks in a WebKitGTK window, by the same driver. The
/// window opens in the page's own default view (fit); a click on the view switch makes it the
/// free canvas, where every panel has its frame.
async fn webkit(rig: &Rig, wk: &WebKitGtk, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::webkit(wk);
    info.insert("ua".into(), json!(wk.ua));
    let canvas = ui.canvas();
    ui.until(30.0, || canvas.present()).await?;
    // the lists come after the canvas and move its switch
    ui.expect("the lists", 20.0, || async { ui.agents_list().shown().await }).await?;
    canvas.switch("spatial").click().await?;
    frames(rig, &ui, None, r, info).await
}

/// Each panel fits its frame on the free canvas under `ui`. `pg` is Chrome's page, whose settled
/// frame ends each fit's wait; a WebKitGTK window (none) reads the frame until it is the size the
/// fit answered.
async fn frames(rig: &Rig, ui: &Ui<'_>, pg: Option<&Page>, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    // each panel's renderer has drawn its content
    ui.until(20.0, || async {
        for cid in ["sb", "tb", "tx"] {
            if ui.cell(cid).text().await?.is_none_or(|t| t.trim().is_empty()) {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await?;
    for cid in ["sb", "tb"] {
        let rep = fit(rig, ui, cid, json!({"type": "fit"})).await;
        info.insert(format!("{cid}_reply"), rep.clone());
        match pg {
            Some(pg) => pg.settled().await?,
            None => {
                ui.until(10.0, || async { Ok(ui.cell(cid).size().await?.is_some_and(|s| near(s[0], num(&rep, "width", -99.0)) && near(s[1], num(&rep, "height", -99.0)))) }).await?;
            }
        }
        let fr = json!(ui.cell(cid).size().await?.unwrap_or([0.0, 0.0]));
        info.insert(format!("{cid}_frame"), fr.clone());
        let (w, h) = (num(&rep, "width", 0.0), num(&rep, "height", 0.0));
        // the box plus the panel body's 8px margins
        r.push((format!("{cid}: fitted to the 640×360 box"), near(w, 656.0) && near(h, 376.0) && rep.get("overflowed") == Some(&json!(false))));
        let (fw, fh) = (fr[0].as_f64().unwrap_or(0.0), fr[1].as_f64().unwrap_or(0.0));
        r.push((format!("{cid}: the frame on the page is that size"), near(fw, num(&rep, "width", -99.0)) && near(fh, num(&rep, "height", -99.0))));
    }
    info.insert("tb_overflow".into(), json!(ui.cell("tb").overflows().await?));
    r.push(("tb: its document no longer overflows".into(), info["tb_overflow"] == json!([false, false])));
    let rep = fit(rig, ui, "tx", json!({"type": "fit", "max_width": 400})).await;
    info.insert("tx_reply".into(), rep.clone());
    match pg {
        Some(pg) => pg.settled().await?,
        None => {
            ui.until(10.0, || async { Ok(ui.cell("tx").size().await?.is_some_and(|s| near(s[0], num(&rep, "width", -99.0)))) }).await?;
        }
    }
    info.insert("tx_overflow".into(), json!(ui.cell("tx").overflows().await?));
    r.push((
        "tx: the paragraph wraps at the max width, its height fitted".into(),
        rep.get("width").and_then(Value::as_f64) == Some(400.0) && num(&rep, "height", 0.0) > 120.0 && rep.get("overflowed") == Some(&json!(false)),
    ));
    r.push(("tx: nothing overflows at that size".into(), info["tx_overflow"] == json!([false, false])));
    // a fit's resize is the canvas's `move` (what `ctx.fit` sends): of no cell, refused
    let nope = rig.page_call("canvas_root", "canvas_root", json!({"type": "move", "id": "nope", "x": 0, "y": 0, "w": 100, "h": 100})).await?;
    info.insert("nope_reply".into(), nope.clone());
    r.push(("fit refuses what is not its cell".into(), nope.get("reason") == Some(&json!("not_found"))));
    // the canvas state holds it (a reload keeps it)
    let rects_now = std::sync::Mutex::new(Map::new());
    ui.until(10.0, || async {
        let now = places(rig).await?;
        let ok = held(&now, info);
        *rects_now.lock().expect("lock") = now;
        Ok(ok)
    })
    .await?;
    let rects = rects_now.into_inner().expect("lock");
    info.insert("rects".into(), Value::Object(["sb", "tb", "tx"].iter().map(|k| ((*k).to_string(), rects.get(*k).cloned().unwrap_or(Value::Null))).collect()));
    r.push(("the layout holds the fitted rects".into(), held(&rects, info)));
    Ok(())
}

/// The narrow run: col draws each panel as a leaf of the dock (an embed): its fit measures as a
/// frame's does and moves no cell, so the layout keeps the rects it held.
async fn narrow(rig: &Rig, pg: &Page, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    // each panel's renderer has drawn its content in its leaf
    ui.until(20.0, || async {
        for (cid, _, _) in PANELS {
            if ui.leaf(cid).part("leaf-body").text().await?.is_none_or(|t| t.trim().is_empty()) {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await?;
    let before = places(rig).await?;
    for cid in ["sb", "tb"] {
        let rep = fit(rig, &ui, cid, json!({"type": "fit"})).await;
        info.insert(format!("{cid}_reply"), rep.clone());
        let (w, h) = (num(&rep, "width", 0.0), num(&rep, "height", 0.0));
        r.push((format!("{cid}: fitted to the 640×360 box"), near(w, 656.0) && near(h, 376.0) && rep.get("overflowed") == Some(&json!(false))));
    }
    let rep = fit(rig, &ui, "tx", json!({"type": "fit", "max_width": 400})).await;
    info.insert("tx_reply".into(), rep.clone());
    r.push((
        "tx: the paragraph wraps at the max width, its height fitted".into(),
        rep.get("width").and_then(Value::as_f64) == Some(400.0) && num(&rep, "height", 0.0) > 120.0 && rep.get("overflowed") == Some(&json!(false)),
    ));
    let nope = rig.page_call("canvas_root", "canvas_root", json!({"type": "move", "id": "nope", "x": 0, "y": 0, "w": 100, "h": 100})).await?;
    info.insert("nope_reply".into(), nope.clone());
    r.push(("fit refuses what is not its cell".into(), nope.get("reason") == Some(&json!("not_found"))));
    // every reply came after its fit settled (a frame's fit answers once its move did): nothing is left to land
    let after = places(rig).await?;
    let kept = PANELS.iter().all(|(cid, _, _)| before.get(*cid).is_some_and(|p| after.get(*cid) == Some(p)));
    info.insert("rects".into(), json!({"before": before, "after": after}));
    r.push(("the layout keeps the rects it held (a leaf's fit moves no cell)".into(), kept && !before.is_empty()));
    info.insert("frame".into(), json!("not here: col (forced under 768 px, view_mode.js effectiveMode) draws no frame (canvas_state.js planOf): a leaf is as wide as its column, so neither the frame's size nor its overflow is the fit's"));
    Ok(())
}

/// Each run its registry tag lists (#926): a Chrome run opens the page at the run's viewport; a
/// run WebKitGTK drives is not a page of this probe, its note says so. The last Chrome run's page
/// closes with its storage cleared ([`reset::clear_page`]), for the next case.
async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, ENTRY)?;
    let last = runs.iter().rev().find(|x| cfg.driver(**x) == Driver::Chrome).copied();
    for run in runs {
        let tag = run.name();
        if cfg.driver(run) == Driver::Webkitgtk {
            if let Some(why) = webdriver::no_window() {
                info.insert(format!("{tag} run"), json!(format!("not run: {why}")));
                continue;
            }
        }
        if run != Run::Wide {
            // the seeded rects back (an earlier run fitted them), so a move this run's fits send shows
            for (cid, _, [x, y, w, h]) in PANELS {
                rig.move_cell("canvas_root", cid, &json!({"x": x, "y": y, "w": w, "h": h})).await?;
            }
        }
        let (mut rr, mut ri) = (Vec::new(), Map::new());
        if cfg.driver(run) == Driver::Webkitgtk {
            let (w, h) = cfg.viewport(run);
            let mut wk = WebKitGtk::start(&rig.url, w, h, &rig.art).await?;
            let res = webkit(rig, &wk, &mut rr, &mut ri).await;
            wk.close().await;
            res?;
            for (k, v) in rr {
                r.set(&format!("E78: {tag}: {k}"), v);
            }
            info.insert(tag.into(), Value::Object(ri));
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { narrow(rig, &rp, &mut rr, &mut ri).await } else { wide(rig, &rp, &mut rr, &mut ri).await };
        if Some(run) == last {
            reset::clear_page(rig, rp).await?;
        } else {
            rig.close_page(rp).await?;
        }
        res?;
        for (k, v) in rr {
            r.set(&format!("E78: {tag}: {k}"), v);
        }
        info.insert(tag.into(), Value::Object(ri));
    }
    Ok(())
}

/// The case: the three panels made by the page's `create` (each named in `made` for the group's
/// reset; a refusal fails the case, as a panel that was not made did), then each run.
pub async fn case(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, made: &mut Vec<(String, String, String)>) -> Result<()> {
    for (cid, name, rect) in PANELS {
        let html = if cid == "tx" { text() } else { BOX.to_string() };
        let got = reset::create_panel(rig, made, "canvas_root", cid, name, rect, &renderer(&html), VERBS, PROGRAM, &json!({})).await?;
        if got.get("error").is_some() {
            return Err(format!("the page's create of panel {cid}: {got}").into());
        }
    }
    run(rig, r, info).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panels_are_two_boxes_and_a_paragraph_seeded_small() {
        assert_eq!(PANELS.map(|p| p.0), ["sb", "tb", "tx"]);
        assert!(PANELS.iter().all(|p| p.2[2] == 200 && p.2[3] == 120));
    }

    #[test]
    fn near_is_four_pixels() {
        assert!(near(656.0, 660.0) && !near(656.0, 661.0));
    }

    #[test]
    fn the_paragraph_is_twelve_sentences() {
        assert_eq!(text().matches("fit to content").count(), 12);
    }

    #[test]
    fn the_renderer_fits_on_its_agents_ask_and_reports_back() {
        let js = renderer(BOX);
        assert!(js.starts_with("export function mount(ctx)"));
        assert!(js.contains("ctx.fit(") && js.contains("type: 'fitted'"));
        assert!(js.contains("padding = '8px'"));
        assert!(PROGRAM.contains("fa.serve({\"fit\": fit, \"fitted\": got, \"last\": latest})"));
        assert!(VERBS.contains("fit:") && VERBS.contains("fitted:") && VERBS.contains("last:"));
    }
}
