//! E278 canvas_fit_start — #905: a page whose canvas has no cell starts fit on the agents list's first chat agent.
//!
//! Why whole product: the page opened in a real browser starts fit on the first chat agent in the agents list, read as DOM facts.
//!
//! A chat (`a`) is a cell of `canvas_root`; the page opened is the empty peer canvas, so fit has nothing to
//! show. The list (the kernel's agents) selects its first CHAT agent row (a non-chat group head such as
//! kernel_memory is skipped: the canvas cannot load it), with the existing `select` message.
//! Every wait is a state of the page, never a beat. What is not visual (the view mode drawn, the
//! frames) is read as the page's semantic state through the debug page hook (#922: `Ui::state`,
//! so the rig builds a debug CLI); the list's highlight and its click stay screen checks.
//! It runs once in each run its registry tag lists (#926): wide starts in fit; narrow
//! (under the breakpoint) forces col, which draws no single frame, so the narrow run holds the
//! mode and the list rows, not the frames. The webkit run opens the same page in a WebKitGTK
//! window at the run's viewport (`fantastic_e2e::webdriver`, Linux): fit and its first agent are
//! read through the page hook and the window's manifest (#927), the click is the window's own
//! (hittable, then WebDriver's element click); WebDriver reads no console, so check 4 is noted
//! there, not run.
//! A CASE OF E276'S GROUP (#925), its last: E276's `probe.rs` runs it on the group's one launch,
//! where `a` and `b` are seeded; the reset before it clears the browser's storage and puts the
//! skin back; the peer canvas it makes is the next reset's to delete.

use super::World;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::page_hook::{self, PageState};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::manifest::Manifest;
use fantastic_e2e::capture::Surface;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{js, Ui, Q};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// The case id: the first word of each of its checks.
pub const ID: &str = "E278";
/// Its own entry in `e2e/ui_registry.yaml`: the runs its tag lists.
const TEST: &str = "E278_canvas_fit_start";

const PEER: &str = "canvas_second";
/// The frames the page draws, sorted and joined (its semantic state).
async fn frames(ui: &Ui<'_>) -> Result<String> {
    Ok(ui.state().await?.frames.join(","))
}
/// The debug page hook's state (#922), read in a WebKitGTK window (no CDP page for `Ui::state`).
const STATE: &str = "window.__fantastic.state()";

async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, run: Run) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    let list = ui.agents_list();
    ui.until(30.0, || async { canvas.present().await }).await?;
    ui.hooked(30.0).await?;
    let want = if run == Run::Narrow { "col" } else { "fit" };
    let ok = ui.until(30.0, || async { Ok(ui.state().await?.view_mode.shown == want) }).await?;
    // the canvas has no cell: the page draws no cell frame of its own beyond what fit shows
    let cells = rig.canvas_state(PEER).await?;
    r.set(&format!("{tag}: 1 the page starts in {want}, on a canvas with no cell"), ok && cells["cells"].as_array().is_some_and(Vec::is_empty));
    if run == Run::Narrow {
        // col draws every cell, so no single frame is the first agent's: the list still has its chat rows
        let rows = ui.until(30.0, || async { Ok(list.chats().await?.len() >= 2) }).await?;
        r.set(&format!("{tag}: 2 the list has the chat rows"), rows);
        return Ok(());
    }
    // 2: the first chat agent row of the list is shown, alone
    let first = ui.until(30.0, || async { Ok(!list.chats().await?.is_empty()) }).await?;
    let id = list.chats().await?.into_iter().next().unwrap_or_default();
    info.insert(format!("{tag} first_agent"), json!(id));
    let shown = first && !id.is_empty() && id != "root" && ui.until(30.0, || async { Ok(frames(&ui).await? == id) }).await?;
    r.set(&format!("{tag}: 2 fit shows the list's first chat agent row, alone (not the root)"), shown);
    // 3: a click on another chat agent shows that one
    let other = list.chats().await?.into_iter().find(|i| *i != id).unwrap_or_default();
    let mut ok = !other.is_empty();
    if ok {
        list.click(&other).await?;
        ok = ui.until(20.0, || async { Ok(frames(&ui).await? == other) }).await?;
    }
    r.set(&format!("{tag}: 3 a click on another agent shows that one"), ok);
    Ok(())
}

/// A run driven by WebKitGTK: the peer canvas in a WebKitGTK window at the run's viewport. A
/// machine with no window (not Linux, no driver or display) notes why; E88 is the probe that
/// requires one.
async fn webkit(rig: &mut Rig, cfg: &Config, r: &mut Checks, info: &mut Map<String, Value>, run: Run) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    let why = if cfg!(target_os = "linux") { webdriver::missing() } else { Some(format!("WebKitGTK is Linux only (this is {})", std::env::consts::OS)) };
    if let Some(why) = why {
        info.insert(format!("{tag} run"), json!(format!("not run: {why}")));
        return Ok(());
    }
    let (w, h) = cfg.viewport(run);
    let mut wk = WebKitGtk::start(&rig.url_of(PEER), w, h, &rig.art).await?;
    let res = webkit_body(rig, &mut wk, r, info, run).await;
    wk.close().await;
    let log = wk.logs();
    info.insert(format!("{tag} webkitgtk_log"), json!(&log[log.len().saturating_sub(6)..]));
    info.insert(format!("{tag} webkitgtk_misses"), json!(wk.misses));
    res?;
    info.insert(format!("{tag}: 4 no page error"), json!("not judged: WebDriver reads no page console"));
    Ok(())
}

async fn webkit_body(rig: &Rig, wk: &mut WebKitGtk, r: &mut Checks, info: &mut Map<String, Value>, run: Run) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    info.insert(format!("{tag} ua"), json!(wk.ua));
    // the page's viewport, as the window gave it (the window's own chrome takes some of its height)
    info.insert(format!("{tag} viewport"), wk.js("[innerWidth, innerHeight]").await?);
    if !wk.until(page_hook::PRESENT, 30.0).await? {
        return Err(format!("{tag}: no window.__fantastic after 30 s in the WebKitGTK window").into());
    }
    let want = "fit";
    let ok = wk.until(&format!("{STATE}.view_mode.shown === {}", js::lit(want)), 30.0).await?;
    let cells = rig.canvas_state(PEER).await?;
    r.set(&format!("{tag}: 1 the page starts in {want}, on a canvas with no cell"), ok && cells["cells"].as_array().is_some_and(Vec::is_empty));
    // 2: fit draws the agent the list selected (a frame is drawn once it has); the list's first
    // chat row is read off the window's manifest, in the list's order
    let drawn = wk.until(&format!("{STATE}.frames.length === 1"), 30.0).await?;
    let m = Manifest::of(tag, &Surface::WebKit(&*wk).manifest().await?)?;
    let id = m.all("agent-row:chat").first().and_then(|p| p.agent.clone()).unwrap_or_default();
    info.insert(format!("{tag} first_agent"), json!(id));
    let shown = drawn && !id.is_empty() && id != "root" && wk.until(&format!("{STATE}.frames.join(',') === {}", js::lit(&id)), 30.0).await?;
    let st = PageState::parse(&wk.js(STATE).await?)?;
    info.insert(format!("{tag} frames"), json!(st.frames));
    r.set(&format!("{tag}: 2 fit shows the list's first chat agent row, alone (not the root)"), shown);
    // 3: a click on another chat agent's row (the window's click: hittable, then clicked) shows that one
    let other = m.all("agent-row:chat").into_iter().filter_map(|p| p.agent.clone()).find(|a| *a != id).unwrap_or_default();
    let mut ok = !other.is_empty();
    if ok {
        wk.click(&format!("agents_list.click({other})"), &[Q::part("agents-list"), Q::of(&other, "agent-row:chat"), Q::part("row-main")]).await?;
        ok = wk.until(&format!("{STATE}.frames.join(',') === {}", js::lit(&other)), 20.0).await?;
    }
    r.set(&format!("{tag}: 3 a click on another agent shows that one"), ok);
    Ok(())
}

/// THE CASE (#925): each run its group's registry entry lists, on the group's host. Chat `a`
/// (a provider that is never asked) and a second chat `b` were seeded as records at the group's
/// launch (the host's `CHATS`): the click of check 4 needs another chat row (a non-chat row is no
/// cell the canvas can load).
pub async fn case(w: &mut World) -> Result<()> {
    let World { rig, r, info, made, .. } = w;
    let peer = rig.page_call("canvas_root", "canvas_root", json!({"type": "new_canvas", "name": "second"})).await?;
    if peer["id"].as_str() != Some(PEER) {
        return Err(format!("no peer canvas: {peer}").into());
    }
    // the canvas this case made: the next reset deletes it
    made.push(("canvas_root".into(), "canvas_root".into(), PEER.into()));
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    for run in ui_registry::runs_of(&cfg, &all, TEST)? {
        if cfg.driver(run) == Driver::Webkitgtk {
            webkit(rig, &cfg, r, info, run).await?;
            continue;
        }
        let rp = rig.run_page(&cfg, run, &[]).await?;
        rp.open(&rig.url_of(PEER)).await?;
        let res = body(rig, &rp, r, info, run).await;
        let errs = page_errors(&rp.logs());
        info.insert(format!("{ID}: {} page_errors", run.name()), json!(errs));
        rig.close_page(rp).await?;
        res?;
        r.set(&format!("{ID}: {}: 4 no page error", run.name()), errs.is_empty());
    }
    Ok(())
}
