//! E277 canvas_view — #905: the view switch `fit | col | spatial`, fit by default.
//!
//! Why whole product: real mouse clicks at the control boxes switch fit, col and spatial in a real browser, with fit the page's own default.
//!
//! Two chat agents (`a`, `b`) are cells of the canvas. The page starts with no remembered
//! choice, so it draws the page's own default: fit (the first agent fills the pane). Every click
//! is a real mouse click at the control's box; every wait is a state of the page, never a beat.
//! What is not visual (the mode chosen and drawn, the frames, the skin) is read as the page's
//! semantic state through the debug page hook (#922: `Ui::state`, so the rig builds a debug CLI);
//! the switch's pressed button, the boxes and the colours stay screen checks.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "canvas_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const WIDTH: u32 = 1400;
/// The strip the switch sits in, above a fit agent.
const STRIP: f64 = 28.0;
/// The first agent of the canvas (a chat is made with its provider as its child: the canvas's
/// cells are the chats).
const FIRST: &str = "a";
/// Every cell the canvas draws, sorted, joined.
const ALL: &str = "a,b";

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.0
}

/// The frames drawn, sorted, joined (the page's semantic state; after a reload the hook comes
/// back at the end of the canvas's mount).
async fn frames(ui: &Ui<'_>) -> Result<String> {
    ui.hooked(10.0).await?;
    Ok(ui.state().await?.frames.join(","))
}

/// The view mode chosen (what the browser keeps) and the mode drawn, from the page's semantic state.
async fn modes(ui: &Ui<'_>) -> Result<(String, String)> {
    ui.hooked(10.0).await?;
    let v = ui.state().await?.view_mode;
    Ok((v.chosen, v.shown))
}

/// A click on the switch's button, then the wait for the page to draw that mode (pressed too).
async fn choose(ui: &Ui<'_>, mode: &str) -> Result<bool> {
    ui.canvas().switch(mode).click().await?;
    ui.until(10.0, || async { ui.canvas().is_mode(mode).await }).await
}

/// The wait for fit to fill the pane with frame `id` alone (less the switch's strip).
async fn fit_fills(ui: &Ui<'_>, id: &str) -> Result<bool> {
    ui.until(10.0, || async {
        if frames(ui).await? != id {
            return Ok(false);
        }
        let (Some(a), Some(b)) = (ui.canvas().pane().rect().await?, ui.cell(id).frame().rect().await?) else { return Ok(false) };
        Ok((b.x - a.x).abs() < 1.0 && (b.w - a.w).abs() < 1.0 && (b.y - a.y - STRIP).abs() < 1.0 && (b.y + b.h - (a.y + a.h)).abs() < 1.0)
    })
    .await
}

/// The pane's width on the screen (NaN when absent).
async fn pane_w(ui: &Ui<'_>) -> Result<f64> {
    Ok(ui.canvas().pane().rect().await?.map_or(f64::NAN, |r| r.w))
}

/// A click on a sidebar child's show/hide control, then the wait for it to say `to`.
async fn toggle(ui: &Ui<'_>, id: &str, to: bool) -> Result<bool> {
    ui.sidebar().toggle(id).click().await?;
    ui.until(10.0, || async { Ok(ui.sidebar().shown(id).await? == Some(to)) }).await
}

/// The relative luminance of a CSS `rgb(…)` colour (NaN when it reads none).
fn lum(c: &str) -> f64 {
    let m: Vec<f64> = c.split(|ch: char| !(ch.is_ascii_digit() || ch == '.')).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    if m.len() < 3 {
        return f64::NAN;
    }
    (0.2126 * m[0] + 0.7152 * m[1] + 0.0722 * m[2]) / 255.0
}

async fn skin_ok(ui: &Ui<'_>, rig: &Rig, name: &str, light: bool) -> Result<bool> {
    let set = rig.web_call(CANVAS, CANVAS, json!({"type": "skin", "name": name})).await?;
    if set.get("error").is_some() {
        return Ok(false);
    }
    ui.until(10.0, || async { Ok(ui.state().await?.skin == name) }).await?;
    let drawn = ui.until(20.0, || async { ui.cell("b").drawn().await }).await?;
    let t = lum(&ui.canvas().switch("col").style("color").await?.unwrap_or_default());
    let p = lum(&ui.backdrop().await?);
    let readable = if light { t < p - 0.3 } else { t > p + 0.3 };
    Ok(drawn && readable)
}

async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    let list = ui.agents_list();
    ui.until(30.0, || async { Ok(canvas.present().await? && canvas.view_switch().present().await?) }).await?;
    // 1: fit at the start; the switch moves between the three
    // the page is laid out (the sidebar drawn beside the canvas) before a control is pointed at
    ui.until(30.0, || async { Ok(list.shown().await? && !list.rows().await?.is_empty()) }).await?;
    let mut ok = ui.until(30.0, || canvas.is_mode("fit")).await?;
    let names = canvas.view_modes().await?.join("|");
    ok &= names == "fit|col|spatial";
    ok &= choose(&ui, "col").await? && choose(&ui, "spatial").await? && choose(&ui, "fit").await?;
    r.set("1 fit at the start; the switch moves fit, col, spatial", ok);
    // 2: the browser keeps the choice
    let mut ok = choose(&ui, "spatial").await?;
    pg.open(&rig.url).await?;
    ok &= ui.until(30.0, || canvas.is_mode("spatial")).await?;
    ok &= modes(&ui).await?.0 == "spatial";
    ok &= choose(&ui, "col").await?;
    pg.open(&rig.url).await?;
    ok &= ui.until(30.0, || canvas.is_mode("col")).await?;
    r.set("2 a reload keeps the choice", ok);
    // 3: fit: the first agent alone fills the pane, no chrome
    let mut ok = choose(&ui, "fit").await? && fit_fills(&ui, FIRST).await?;
    let first = ui.cell(FIRST);
    let head = first.part("frame-head").style("display").await?;
    let resize = first.part("resize:se").style("display").await?;
    let hint = canvas.full_hint().shown().await?;
    ok &= head.as_deref() == Some("none") && resize.as_deref() == Some("none") && !hint;
    r.set("3 fit: the first agent fills the pane, no head, no back", ok);
    // the list shows the whole kernel (its Full switch): the agent fit shows, and the sidebar's own row, are rows then
    // the page was reloaded in step 2: the list is drawn again before its switch is pointed at
    ui.until(30.0, || async { Ok(list.shown().await? && !list.rows().await?.is_empty()) }).await?;
    list.set_full(true).await?;
    // 10: the list highlights the agent fit shows at start (it was not clicked)
    let hl = ui.until(20.0, || async { Ok(list.selected().await?.as_deref() == Some(FIRST)) }).await?;
    r.set("10 fit: the first agent is highlighted in the list at start", hl);
    // 4: the agents list selects
    let found = ui.until(30.0, || async { list.row("b").present().await }).await?;
    info.insert("agent_rows".into(), json!(list.rows().await?));
    if !found {
        return Ok(());
    }
    list.click("b").await?;
    let ok = fit_fills(&ui, "b").await?;
    r.set("4 fit: a click on b in the agents list shows b", ok);
    // 11: the sidebar's own row is no agent to show: the side column stays
    let mut ok = ui.until(20.0, || async { list.row("sidebar").present().await }).await?;
    if ok {
        list.click("sidebar").await?;
        ok &= ui.until(10.0, || async { Ok(list.selected().await?.as_deref() == Some("sidebar")) }).await?;
        pg.settled().await?;
        ok &= list.shown().await? && !list.rows().await?.is_empty();
        ok &= frames(&ui).await? == "b";
    }
    r.set("11 fit: a click on the sidebar's own row keeps the side column", ok);
    // 5: a collapsed column refits the agent
    let pane0 = pane_w(&ui).await?;
    ok = toggle(&ui, "kernels", false).await?;
    ok &= fit_fills(&ui, "b").await?;
    let pane1 = pane_w(&ui).await?;
    ok &= pane1 > pane0 + 10.0;
    ok &= toggle(&ui, "agents", false).await? && fit_fills(&ui, "b").await?;
    let pane2 = pane_w(&ui).await?;
    ok &= pane2 > pane1 + 10.0;
    ok &= toggle(&ui, "kernels", true).await? && toggle(&ui, "agents", true).await? && fit_fills(&ui, "b").await?;
    ok &= near(pane_w(&ui).await?, pane0);
    info.insert("pane_widths".into(), json!([pane0, pane1, pane2]));
    r.set("5 fit: hiding a column refits the agent to the wider pane; showing it gives it back", ok);
    // 6: spatial and col draw as before
    let places = rig.rects(CANVAS).await?;
    let mut ok = choose(&ui, "spatial").await? && ui.until(10.0, || async { Ok(frames(&ui).await? == ALL) }).await?;
    let mut boxes = Map::new();
    for id in canvas.cells().await? {
        boxes.insert(id.clone(), json!(ui.cell(&id).placed().await?));
    }
    info.insert("spatial".into(), Value::Object(boxes.clone()));
    let mut compared = 0;
    for (id, p) in places.iter().filter(|(id, _)| boxes.get(id.as_str()).is_some_and(|b| !b.is_null())) {
        compared += 1;
        let want = [n(p, "x"), n(p, "y"), n(p, "w"), n(p, "h")];
        let got: Vec<f64> = (0..4).map(|i| boxes[id].get(i).and_then(Value::as_f64).unwrap_or(f64::NAN)).collect();
        ok &= want.iter().zip(&got).all(|(a, b)| near(*a, *b));
    }
    ok &= compared == 2;
    ok &= choose(&ui, "col").await?
        && ui.until(10.0, || async { Ok(frames(&ui).await? == ALL && ui.cell("a").placed().await?.is_some_and(|p| p[2] == 400.0)) }).await?;
    let mut rows: Vec<(f64, f64, f64)> = Vec::new();
    for id in canvas.cells().await? {
        let p = ui.cell(&id).placed().await?.unwrap_or([f64::NAN; 4]);
        rows.push((p[0], p[2], p[1]));
    }
    info.insert("col".into(), json!(rows.iter().map(|r| [r.0, r.1, r.2]).collect::<Vec<_>>()));
    ok &= rows.len() == 2 && rows.iter().all(|r| r.0 == 0.0 && r.1 == 400.0);
    let mut tops: Vec<f64> = rows.iter().map(|r| r.2).collect();
    tops.sort_by(f64::total_cmp);
    ok &= tops.windows(2).all(|w| w[1] > w[0]);
    r.set("6 spatial and col draw as before", ok);
    // 12: on a wide pane col keeps the column at its 400px, centred
    let (fb, pb) = (ui.cell("a").frame().rect().await?, canvas.pane().rect().await?);
    let centred = fb.zip(pb).is_some_and(|(f, p)| near(f.w, 400.0) && near(f.x - p.x, (p.w - 400.0) / 2.0));
    r.set("12 col on a wide pane: the column is 400px wide and centred", centred);
    // 7 needs the choice kept as something other than col: spatial
    choose(&ui, "spatial").await?;
    // 13: leaving col gives spatial the camera it held before
    let cam = ui.until(10.0, || async { Ok(canvas.camera().await?.as_deref() == Some("translate(0px, 0px) scale(1)")) }).await?;
    r.set("13 leaving col gives spatial its camera back", cam);
    // 9 comes with the skins on this page
    let light = skin_ok_in_fit(&ui, rig, "day", true).await?;
    let dark = skin_ok_in_fit(&ui, rig, "dark", false).await?;
    info.insert("skins".into(), json!({"day": light, "dark": dark}));
    r.set("8 both skins draw the fit agent with a readable switch", light && dark);
    Ok(())
}

/// The skins are read in fit (the default view), on the agent the list selected (b): the choice goes to fit, then back to spatial.
async fn skin_ok_in_fit(ui: &Ui<'_>, rig: &Rig, name: &str, light: bool) -> Result<bool> {
    let fit = choose(ui, "fit").await? && fit_fills(ui, "b").await?;
    let ok = skin_ok(ui, rig, name, light).await?;
    let back = choose(ui, "spatial").await?;
    Ok(fit && ok && back)
}

async fn narrow(rig: &mut Rig, r: &mut Checks, mut errs: Vec<String>) -> Result<()> {
    let pg = rig.page(700, 800, &[]).await?;
    let res: Result<bool> = async {
        let ui = Ui::new(&pg);
        let canvas = ui.canvas();
        ui.until(30.0, || canvas.present()).await?;
        // the choice kept in this browser is spatial; the phone-wide tab draws the column all the same
        let mut ok = ui
            .until(30.0, || async {
                Ok(modes(&ui).await? == ("spatial".to_string(), "col".to_string()) && frames(&ui).await? == ALL && ui.cell("a").placed().await?.is_some_and(|p| p[2] == 400.0))
            })
            .await?;
        ok &= canvas.view_switch().present().await? && !canvas.view_switch().shown().await?;
        ok &= ui.state().await?.viewport.class == "column";
        Ok(ok)
    }
    .await;
    let logs = pg.logs();
    rig.close_page(pg).await?;
    let ok = res?;
    r.set("7 a tab narrower than 768px is forced to col, whatever was chosen", ok);
    errs.extend(page_errors(&logs));
    r.set("9 no page error", errs.is_empty());
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // two chats (rows of the agents list), made as the canvas makes every AI: a provider that is never asked
    for (id, x) in [("a", 40), ("b", 640)] {
        let made = rig
            .web_call(
                CANVAS,
                CANVAS,
                json!({"type": "create", "record": {"id": id, "handler_module": "vllm_backend.tools", "endpoint": "http://127.0.0.1:9", "model": "none",
                    "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}, "meta": {"x": x, "y": 40, "w": 520, "h": 360}}),
            )
            .await?;
        if made.get("error").is_some() {
            return Err(format!("could not make {id}: {made}").into());
        }
    }
    let rp = rig.page(WIDTH, 900, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    let errs = page_errors(&rp.logs());
    info.insert("page_errors".into(), json!(errs));
    rig.close_page(rp).await?;
    res?;
    narrow(rig, r, errs).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    // the page's own default (no remembered choice): fit
    rig.view = None;
    rig.page_hook = true;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_reads_its_luminance() {
        assert!(near(lum("rgb(255, 255, 255)") * 100.0, 100.0));
        assert_eq!(lum("rgb(0, 0, 0)"), 0.0);
        assert!(lum("none").is_nan());
    }
}
