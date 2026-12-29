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
//! It runs once in each run its registry tag lists (#926): wide drives the switch, the
//! list and the columns; narrow (under the 768px breakpoint) is forced to col, with no switch;
//! webkit opens the same page in a WebKitGTK window (`fantastic_e2e::webdriver`, Linux) and holds
//! the switch and the kept choice there (checks 1 and 2), read through the page hook.
//! A CASE OF E276'S GROUP (#925): E276's `probe.rs` runs it on the group's one launch, where `a` and
//! `b` are seeded; the reset before it deletes E276's chats, clears the browser's storage and puts
//! the skin back.

use super::World;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{js, Ui, Q};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// The case id: the first word of each of its checks.
pub const ID: &str = "E277";
/// Its own entry in `e2e/ui_registry.yaml`: the runs its tag lists.
const TEST: &str = "E277_canvas_view";

const CANVAS: &str = "canvas_root";
/// The strip the switch sits in, above a fit agent.
const STRIP: f64 = 28.0;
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
    ui.until(10.0, || async { ui.mode_is(mode).await }).await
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
    // the skin picked by name on the skin agent (#845), as a person or an AI does
    let set = rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "skin", "skin": name})).await?;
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

/// The wide run: the switch, a reload, the agents list, the columns and the skins.
async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, run: Run) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    let list = ui.agents_list();
    ui.until(30.0, || async { Ok(canvas.present().await? && canvas.view_switch().present().await?) }).await?;
    // 1: fit at the start; the switch moves between the three
    // the page is laid out (the sidebar drawn beside the canvas) before a control is pointed at
    ui.until(30.0, || async { Ok(list.shown().await? && !list.rows().await?.is_empty()) }).await?;
    let mut ok = ui.until(30.0, || ui.mode_is("fit")).await?;
    let names = canvas.view_modes().await?.join("|");
    ok &= names == "fit|col|spatial";
    // ONE PRESS (#923): the switch is wired when a press moves the page; every mode pair is the unit
    // tests' (`canvas_state.test.js`). The other two buttons are pressed in checks 2 and 8.
    ok &= choose(&ui, "col").await?;
    r.set(&format!("{tag}: 1 fit at the start; a press on the switch moves it to col"), ok);
    // 2: the browser keeps the choice (one reload, #923: which mode is kept is the unit tests')
    let mut ok = choose(&ui, "spatial").await?;
    pg.open(&rig.url).await?;
    // a reload lays the page out again: the sidebar column draws beside the canvas and moves its
    // switch, so the next press waits for it, as at the start
    ok &= ui.until(30.0, || async { Ok(list.shown().await? && !list.rows().await?.is_empty()) }).await?;
    ok &= ui.until(30.0, || ui.mode_is("spatial")).await?;
    ok &= modes(&ui).await?.0 == "spatial";
    r.set(&format!("{tag}: 2 a reload keeps the choice"), ok);
    // the list shows the whole kernel (its Full switch): the agent fit shows, and the sidebar's own row, are rows then
    // the page was reloaded in step 2: the list is drawn again before its switch is pointed at
    choose(&ui, "fit").await?;
    ui.until(30.0, || async { Ok(list.shown().await? && !list.rows().await?.is_empty()) }).await?;
    list.set_full(true).await?;
    // 4: the agents list selects
    let found = ui.until(30.0, || async { list.row("b").present().await }).await?;
    info.insert(format!("{tag} agent_rows"), json!(list.rows().await?));
    if !found {
        return Ok(());
    }
    // b sits below the fold of the whole tree: the wheel brings its row in, as a person scrolls to it
    info.insert(format!("{tag} wheeled_to_b"), json!(list.wheel_to(&list.row("b")).await?));
    list.click("b").await?;
    let ok = fit_fills(&ui, "b").await?;
    r.set(&format!("{tag}: 4 fit: a click on b in the agents list shows b"), ok);
    // 5: a collapsed column refits the agent
    let pane0 = pane_w(&ui).await?;
    let mut ok = toggle(&ui, "kernels", false).await?;
    ok &= fit_fills(&ui, "b").await?;
    let pane1 = pane_w(&ui).await?;
    ok &= pane1 > pane0 + 10.0;
    ok &= toggle(&ui, "agents", false).await? && fit_fills(&ui, "b").await?;
    let pane2 = pane_w(&ui).await?;
    ok &= pane2 > pane1 + 10.0;
    ok &= toggle(&ui, "kernels", true).await? && toggle(&ui, "agents", true).await? && fit_fills(&ui, "b").await?;
    ok &= near(pane_w(&ui).await?, pane0);
    info.insert(format!("{tag} pane_widths"), json!([pane0, pane1, pane2]));
    r.set(&format!("{tag}: 5 fit: hiding a column refits the agent to the wider pane; showing it gives it back"), ok);
    choose(&ui, "spatial").await?;
    // 9 comes with the skins on this page
    let light = skin_ok_in_fit(&ui, rig, "day", true).await?;
    let dark = skin_ok_in_fit(&ui, rig, "dark", false).await?;
    info.insert(format!("{tag} skins"), json!({"day": light, "dark": dark}));
    r.set(&format!("{tag}: 8 both skins draw the fit agent with a readable switch"), light && dark);
    Ok(())
}

/// The skins are read in fit (the default view), on the agent the list selected (b): the choice goes to fit, then back to spatial.
async fn skin_ok_in_fit(ui: &Ui<'_>, rig: &Rig, name: &str, light: bool) -> Result<bool> {
    let fit = choose(ui, "fit").await? && fit_fills(ui, "b").await?;
    let ok = skin_ok(ui, rig, name, light).await?;
    let back = choose(ui, "spatial").await?;
    Ok(fit && ok && back)
}

/// The narrow run: under the 768px breakpoint the canvas draws col whatever was chosen, and hides
/// the switch; no sidebar is drawn (`sideHidden`, `canvas_state.js`).
async fn narrow(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, run: Run) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    ui.until(30.0, || async { canvas.present().await }).await?;
    ui.hooked(30.0).await?;
    let col = ui.until(30.0, || async { Ok(ui.state().await?.view_mode.shown == "col") }).await?;
    let v = ui.state().await?.view_mode;
    let no_switch = !canvas.view_switch().shown().await?;
    info.insert(format!("{tag} view_mode"), json!({"chosen": v.chosen, "shown": v.shown, "switch_shown": !no_switch}));
    r.set(&format!("{tag}: 7 a tab narrower than 768px is forced to col, with no switch"), col && no_switch);
    info.insert(
        format!("{tag} not here"),
        json!("checks 1, 2, 4, 5 and 8 are the wide run's: under 768px col is forced and the view switch hidden, and no sidebar is drawn (sideHidden, canvas_state.js), so there is no switch to press, no agents list row and no column to hide, and fit is never drawn"),
    );
    Ok(())
}

/// The debug page hook's state (#922), read in a WebKitGTK window (no CDP page for `Ui::state`).
const STATE: &str = "window.__fantastic.state()";

/// JS: the page's hook says `mode` is both chosen and drawn.
fn mode_is(mode: &str) -> String {
    format!("{} && {STATE}.view_mode.chosen === {m} && {STATE}.view_mode.shown === {m}", page_hook::PRESENT, m = js::lit(mode))
}

/// A run driven by WebKitGTK (#926): the canvas in a WebKitGTK window at the run's viewport, the
/// switch pressed by the window's own click. A machine with no window (not Linux, no driver or
/// display) notes why; E88 is the probe that requires one.
async fn webkit(rig: &mut Rig, cfg: &Config, r: &mut Checks, info: &mut Map<String, Value>, run: Run) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    let why = if cfg!(target_os = "linux") { webdriver::missing() } else { Some(format!("WebKitGTK is Linux only (this is {})", std::env::consts::OS)) };
    if let Some(why) = why {
        info.insert(format!("{tag} run"), json!(format!("not run: {why}")));
        return Ok(());
    }
    let (w, h) = cfg.viewport(run);
    let mut wk = WebKitGtk::start(&rig.url, w, h, &rig.art).await?;
    let res = webkit_body(&mut wk, r, info, tag).await;
    wk.close().await;
    let log = wk.logs();
    info.insert(format!("{tag} webkitgtk_log"), json!(&log[log.len().saturating_sub(6)..]));
    info.insert(format!("{tag} webkitgtk_misses"), json!(wk.misses));
    res?;
    info.insert(format!("{tag} not here"), json!("checks 4, 5 and 8 are the Chrome wide run's (the list's click in a WebKitGTK window is E278's check 3); 9 is not judged: WebDriver reads no page console"));
    Ok(())
}

/// The window's two checks: the switch (1) and the choice a reload keeps (2).
async fn webkit_body(wk: &mut WebKitGtk, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    info.insert(format!("{tag} ua"), json!(wk.ua));
    if !wk.until(page_hook::PRESENT, 30.0).await? {
        return Err(format!("{tag}: no window.__fantastic after 30 s in the WebKitGTK window").into());
    }
    // 1: fit at the start; a press moves it
    // the page is laid out (the sidebar drawn beside the canvas) before a control is pointed at:
    // the list pushes the canvas, its switch too
    {
        let ui = Ui::webkit(wk);
        let list = ui.agents_list();
        ui.until(30.0, || async { Ok(list.shown().await? && !list.rows().await?.is_empty()) }).await?;
    }
    let mut ok = wk.until(&mode_is("fit"), 30.0).await?;
    wk.click("the view switch's col", &[Q::part("view:col")]).await?;
    ok &= wk.until(&mode_is("col"), 10.0).await?;
    r.set(&format!("{tag}: 1 fit at the start; a press on the switch moves it to col"), ok);
    // 2: the window keeps the choice over a reload (the old document is marked, so the new one is told from it)
    wk.click("the view switch's spatial", &[Q::part("view:spatial")]).await?;
    let mut ok = wk.until(&mode_is("spatial"), 10.0).await?;
    wk.js("(window.__stale = true, location.reload(), true)").await?;
    ok &= wk.until(&format!("!window.__stale && {}", mode_is("spatial")), 30.0).await?;
    r.set(&format!("{tag}: 2 a reload keeps the choice"), ok);
    Ok(())
}

/// THE CASE (#925): each run its group's registry entry lists, on the group's host. The two chats
/// (rows of the agents list, on a provider that is never asked) were seeded as records at the
/// group's launch (the host's `CHATS`).
pub async fn case(w: &mut World) -> Result<()> {
    let World { rig, r, info, .. } = w;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, TEST)? {
        if cfg.driver(run) == Driver::Webkitgtk {
            webkit(rig, &cfg, r, info, run).await?;
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { narrow(&rp, r, info, run).await } else { body(rig, &rp, r, info, run).await };
        let errs = page_errors(&rp.logs());
        info.insert(format!("{ID}: {} page_errors", run.name()), json!(errs));
        rig.close_page(rp).await?;
        res?;
        r.set(&format!("{ID}: {}: 9 no page error", run.name()), errs.is_empty());
    }
    Ok(())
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
