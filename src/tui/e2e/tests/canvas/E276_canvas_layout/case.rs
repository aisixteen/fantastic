//! E276 canvas_layout — #904: the canvas page is `kernels | agents | canvas`.
//!
//! Why whole product: real mouse clicks in a real browser hide and show the kernels and agents columns, and the canvas box takes the freed width.
//!
//! The sidebar agent's renderer is mounted beside the canvas (a shadow root on `#side`); it mounts
//! the `kernels` and `agents` renderers as two columns, each with its own show/hide control. A
//! click on a control (a real mouse click at its box) hides or shows that column alone; the
//! canvas's box takes the whole width it had, and a hidden column's control stands at the left of the
//! title row of the other one, or with both hidden in one narrow strip (#1366). Both skins (`day`, `dark`) draw the lists. A kernel that
//! dials in is a row of the kernels list; a click on it says `select_kernel` on the page bus.
//! It runs once in each run its registry tag lists (#926): wide drives the columns; narrow
//! (under the 768px breakpoint) draws no sidebar beside the canvas, so it holds the canvas edge to
//! edge, and its `lists` button opens the sidebar over the column and closes it (#1288); webkit
//! drives the columns, the skins and the kernel row in a WebKitGTK window (Linux), by the same driver.
//! THE FIRST CASE OF ITS GROUP (#925): this folder's `probe.rs` runs E276, E277 and E278 on one
//! launch; this case's chats are seeded at that launch, and the reset after it deletes them.

use super::World;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{Ui, Q};
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::ws::PeerKernel;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

/// The case id: the first word of each of its checks.
pub const ID: &str = "E276";

const CANVAS: &str = "canvas_root";
/// The narrow run's guest (check 7c): a chat on the garage sub-canvas, so no cell of the main canvas.
const GUEST: &str = "g276";
/// The sub-canvas the guest is made on (the blueprint's).
const GARAGE: &str = "canvas_garage";

/// The guid of the kernel that dials in (check 10): a kernel names its own.
const PEER: &str = "e276peer";

/// The 1px line between the two columns (`sidebar_renderer.js`) and the one between the sidebar and the canvas: the columns' boxes this probe reads do not include them.
const LINE: f64 = 1.0;
/// The width of the strip that holds the controls when both columns are hidden (`sidebar_renderer.js`).
const STRIP: f64 = 28.0;

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// A box as `{x, y, r, w, h}`, rounded; null when the element is absent.
fn rounded(r: Option<fantastic_e2e::cdp::Rect>) -> Value {
    r.map_or(Value::Null, |b| json!({"x": b.x.round(), "y": b.y.round(), "r": (b.x + b.w).round(), "w": b.w.round(), "h": b.h.round()}))
}

/// The three boxes now: kernels column, agents column (each the slot its list is drawn in, no width when hidden), canvas.
async fn boxes(ui: &Ui<'_>) -> Result<(Value, Value, Value)> {
    let slot = |id: &str| ui.at(&[Q::of(id, "slot")]);
    Ok((rounded(slot("kernels").rect().await?), rounded(slot("agents").rect().await?), rounded(ui.canvas().pane().rect().await?)))
}

/// The two controls' boxes now: kernels', agents'.
async fn controls(ui: &Ui<'_>) -> Result<(Value, Value)> {
    let sb = ui.sidebar();
    Ok((rounded(sb.toggle("kernels").rect().await?), rounded(sb.toggle("agents").rect().await?)))
}

/// Whether the control of the hidden column `id` stands at the left of the title row of the shown one, small, and says it shows `id`.
async fn beside(ui: &Ui<'_>, id: &str) -> Result<bool> {
    let (k, a) = controls(ui).await?;
    let (hidden, shown) = if id == "kernels" { (k, a) } else { (a, k) };
    let named = ui.sidebar().toggle(id).attr("aria-label").await?;
    Ok(named == Some(format!("Show {id}")) && n(&hidden, "x") == 0.0 && n(&hidden, "w") > 0.0 && n(&hidden, "w") < STRIP && n(&hidden, "y") == n(&shown, "y") && (n(&hidden, "r") - n(&shown, "x")).abs() <= 1.0)
}

async fn open_of(ui: &Ui<'_>, id: &str) -> Result<String> {
    Ok(ui.sidebar().shown(id).await?.map_or(String::new(), |b| b.to_string()))
}

/// A real click on a column's show/hide control, then the wait for the column's new state.
async fn toggle(ui: &Ui<'_>, id: &str, to: &str) -> Result<bool> {
    ui.sidebar().set_shown(id, to == "true").await?;
    // the canvas's box settles on the page's width: its left edge meets the right edge of what the sidebar still draws
    ui.until(10.0, || async {
        let ((k, a, c), (ks, as_)) = (boxes(ui).await?, controls(ui).await?);
        let edge = [&k, &a, &ks, &as_].iter().map(|b| n(b, "r")).fold(0.0, f64::max);
        Ok(c.is_object() && (n(&c, "x") - edge).abs() <= LINE)
    })
    .await
}

/// The lists drawn: a kernel row, an agent row.
async fn drawn(ui: &Ui<'_>) -> Result<bool> {
    Ok(!ui.kernels_list().rows().await?.is_empty() && !ui.agents_list().rows().await?.is_empty())
}

async fn skin_ok(ui: &Ui<'_>, rig: &Rig, name: &str, light: bool) -> Result<bool> {
    // the skin picked by name on the skin agent (#845), as a person or an AI does
    let set = rig.page_call(CANVAS, "kernel", json!({"type": "update_agent", "id": "skin", "skin": name})).await?;
    if set.get("error").is_some() {
        return Ok(false);
    }
    ui.until(10.0, || async { Ok(ui.skin().await?.as_deref() == Some(name)) }).await?;
    ui.until(20.0, || async { drawn(ui).await }).await?;
    // the control's text against the page behind it
    ui.sidebar().readable("agents", light).await
}

/// The wide run: the columns, their controls, the skins, the list's scroll and the kernel row.
async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, run: Run, width: f64) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    let ui = &Ui::new(pg);
    columns(rig, ui, r, info, tag, width).await?;
    scroll_kept(rig, ui, r, info, tag).await?;
    kernel_click(rig, ui, r, info, tag).await
}

/// The webkit run (#926): the same page in a WebKitGTK window at the run's viewport, driven by
/// the same driver (its reads, the window's own clicks): the columns and their controls (1-5), the
/// skins (6) and the kernel row (10). A machine with no WebKitGTK window notes why.
async fn webkit(rig: &mut Rig, cfg: &Config, r: &mut Checks, info: &mut Map<String, Value>, run: Run) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    if let Some(why) = webdriver::no_window() {
        info.insert(format!("{tag} run"), json!(format!("not run: {why}")));
        return Ok(());
    }
    let (w, h) = cfg.viewport(run);
    let mut wk = WebKitGtk::start(&rig.url, w, h, &rig.art).await?;
    let res: Result<()> = async {
        let ui = &Ui::webkit(&wk);
        info.insert(format!("{tag} ua"), json!(wk.ua));
        // the page's width, as the window gave it
        let width = wk.js("innerWidth").await?.as_f64().unwrap_or(f64::NAN);
        info.insert(format!("{tag} viewport"), wk.js("[innerWidth, innerHeight]").await?);
        columns(rig, ui, r, info, tag, width).await?;
        kernel_click(rig, ui, r, info, tag).await
    }
    .await;
    wk.close().await;
    let log = wk.logs();
    info.insert(format!("{tag} webkitgtk_log"), json!(&log[log.len().saturating_sub(6)..]));
    res?;
    info.insert(format!("{tag} not here"), json!("check 9 (the list's scroll under a wheel) is the wide run's: a wheel is Chrome's input; 7 is the narrow run's; 8 is not judged: WebDriver reads no page console"));
    Ok(())
}

/// Checks 1-6: the columns, their controls and the skins, on the page under `ui`.
async fn columns(rig: &Rig, ui: &Ui<'_>, r: &mut Checks, info: &mut Map<String, Value>, tag: &str, width: f64) -> Result<()> {
    ui.until(30.0, || async { ui.canvas().present().await }).await?;
    // 1: both lists draw, kernels then agents, left of the canvas
    r.set(&format!("{tag}: 1 the page draws kernels and agents, both lists drawn"), ui.until(30.0, || async { drawn(ui).await }).await?);
    let (k0, a0, c0) = boxes(ui).await?;
    info.insert(format!("{tag} boxes_open"), json!({"kernels": k0, "agents": a0, "canvas": c0}));
    // 2: side by side, filling the page
    r.set(
        &format!("{tag}: 2 kernels | agents | canvas side by side, no gap"),
        n(&k0, "x") == 0.0
            && (n(&k0, "r") - n(&a0, "x")).abs() <= 1.0
            && (n(&a0, "r") - n(&c0, "x")).abs() <= 1.0
            && (n(&c0, "r") - width).abs() <= 1.0
            && n(&k0, "w") > 28.0
            && n(&a0, "w") > 28.0,
    );
    // 3: kernels alone
    let mut ok = toggle(ui, "kernels", "false").await? && open_of(ui, "agents").await? == "true";
    let (k1, a1, c1) = boxes(ui).await?;
    ok &= n(&k1, "w") == 0.0 && n(&a1, "x") == 0.0 && (n(&a1, "w") - n(&a0, "w")).abs() <= 1.0;
    ok &= (n(&c1, "w") - (n(&c0, "w") + n(&k0, "w") + LINE)).abs() <= 1.0 && (n(&c1, "r") - width).abs() <= 1.0;
    ok &= beside(ui, "kernels").await?;
    ok &= toggle(ui, "kernels", "true").await?;
    let (k2, _, c2) = boxes(ui).await?;
    ok &= (n(&k2, "w") - n(&k0, "w")).abs() <= 1.0 && (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set(&format!("{tag}: 3 kernels hides and shows alone; the canvas takes its whole width, its control stands at the left of the agents' title row"), ok);
    // 4: agents alone
    let mut ok = toggle(ui, "agents", "false").await? && open_of(ui, "kernels").await? == "true";
    let (k1, a1, c1) = boxes(ui).await?;
    ok &= n(&a1, "w") == 0.0 && (n(&k1, "w") - n(&k0, "w")).abs() <= 1.0;
    ok &= (n(&c1, "w") - (n(&c0, "w") + n(&a0, "w") + LINE)).abs() <= 1.0 && (n(&c1, "r") - width).abs() <= 1.0;
    ok &= beside(ui, "agents").await?;
    ok &= toggle(ui, "agents", "true").await?;
    let (_, a2, c2) = boxes(ui).await?;
    ok &= (n(&a2, "w") - n(&a0, "w")).abs() <= 1.0 && (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set(&format!("{tag}: 4 agents hides and shows alone; the canvas takes its whole width, its control stands at the left of the kernels' title row"), ok);
    // 5: both hidden, then both shown
    let mut ok = toggle(ui, "kernels", "false").await? && toggle(ui, "agents", "false").await?;
    let ((k1, a1, c1), (ks, as_)) = (boxes(ui).await?, controls(ui).await?);
    info.insert(format!("{tag} boxes_hidden"), json!({"kernels": k1, "agents": a1, "canvas": c1, "controls": [ks, as_]}));
    ok &= n(&k1, "w") == 0.0 && n(&a1, "w") == 0.0;
    ok &= [&ks, &as_].iter().all(|b| n(b, "x") == 0.0 && n(b, "w") == STRIP) && n(&as_, "y") >= n(&ks, "y") + n(&ks, "h");
    ok &= (n(&c1, "w") - (width - STRIP - LINE)).abs() <= 1.0;
    ok &= toggle(ui, "kernels", "true").await? && toggle(ui, "agents", "true").await?;
    let (_, _, c2) = boxes(ui).await?;
    ok &= (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set(&format!("{tag}: 5 both hidden: the canvas is the page less one narrow strip that holds both controls; shown again: as first"), ok);
    // 6: the light and the dark skin
    let light = skin_ok(ui, rig, "day", true).await?;
    let dark = skin_ok(ui, rig, "dark", false).await?;
    info.insert(format!("{tag} skins"), json!({"day": light, "dark": dark}));
    r.set(&format!("{tag}: 6 both skins draw the lists with readable controls"), light && dark);
    Ok(())
}

/// 10 (#923): a kernel that dials in (as a `ws_bridge` leg does) is a row of the kernels list; a
/// click on its row says `select_kernel` with its guid on the page bus, heard as the canvas's
/// other tabs hear it. Nothing on the page acts on it yet (a switch waits for the peer lines, #763).
async fn kernel_click(rig: &Rig, ui: &Ui<'_>, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let list = ui.kernels_list();
    let peer = PeerKernel::hello(rig.port, PEER, "e276_leg").await?;
    let res: Result<()> = async {
        let listed = ui.until(20.0, || async { Ok(list.rows().await?.iter().any(|k| k == PEER)) }).await?;
        info.insert(format!("{tag} kernel_rows"), json!(list.rows().await?));
        r.set(&format!("{tag}: 10a a kernel that dials in is a row of the kernels list"), listed);
        ui.hear(CANVAS, "sidebar").await?;
        if listed {
            list.click(PEER).await?;
        }
        let said = listed
            && ui
                .until(10.0, || async { Ok(ui.heard("sidebar").await?.iter().any(|m| m["data"]["type"] == "select_kernel" && m["data"]["guid"] == PEER)) })
                .await?;
        info.insert(format!("{tag} bus_sidebar"), json!(ui.heard("sidebar").await?));
        r.set(&format!("{tag}: 10b a click on its row says select_kernel with its guid on the page bus"), said);
        Ok(())
    }
    .await;
    peer.close().await;
    res
}

/// How many chats the list holds before the page opens: enough that it scrolls.
const CHATS: usize = 30;

/// The chats (each with a provider that is never asked, seeded as records at the group's launch): each id and its cell.
pub fn chats() -> Vec<(String, [i64; 4])> {
    (0..CHATS).map(|i| (format!("c{i:02}"), [40 + 20 * i as i64, 40, 300, 200])).collect()
}

/// A chat the page makes while it is open (the canvas's `create`, exactly the record): a row of
/// the list. The page's leg gives it no line, so it is a row and a cell only.
fn chat_named(id: &str) -> Value {
    json!({"type": "create", "record": {"id": id, "handler_module": "ai_chat.tools", "model": "none", "memory_store_id": "memory"},
        "meta": {"x": 40, "y": 40, "w": 300, "h": 200}})
}

/// 9: the agents list keeps its scroll position and the row in view when the tree changes.
async fn scroll_kept(rig: &Rig, ui: &Ui<'_>, r: &mut Checks, info: &mut Map<String, Value>, tag: &str) -> Result<()> {
    let list = ui.agents_list();
    let long = ui.until(30.0, || async { list.scrolls_over(120.0).await }).await?;
    r.set(&format!("{tag}: 9a the agents list is longer than its box"), long);
    list.wheel(600.0).await?;
    let scrolled = ui.until(10.0, || async { Ok(list.scroll_top().await?.is_some_and(|t| t > 300.0)) }).await?;
    let before = list.view().await?;
    r.set(&format!("{tag}: 9b a wheel over the list scrolls it down"), scrolled && n(&before, "top") > 300.0 && before["id"].is_string());
    // a new agent changes the tree: the list repaints
    // an agent above the first row in view is deleted (its rows leave the list above the reader's row); one is made below the list
    let above = rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": "c01"})).await?;
    let below = rig.page_call(CANVAS, CANVAS, chat_named("c99")).await?;
    r.set(&format!("{tag}: 9c an agent above the view is deleted and one is made below it"), above.get("error").is_none() && below.get("error").is_none());
    let row = ui
        .until(20.0, || async {
            let rows = list.rows().await?;
            Ok(!rows.iter().any(|i| i == "c01") && rows.iter().any(|i| i == "c99"))
        })
        .await?;
    r.set(&format!("{tag}: 9d the list repaints: the deleted row is gone, the new row is there"), row);
    let after = list.view().await?;
    info.insert(format!("{tag} scroll"), json!({"before": before, "after": after}));
    r.set(
        &format!("{tag}: 9e the scroll position and the row in view stay"),
        after["id"] == before["id"] && (n(&after, "off") - n(&before, "off")).abs() <= 1.0,
    );
    Ok(())
}

/// The narrow run: under the 768px breakpoint the page draws the column view edge to edge and no
/// sidebar (`sideHidden`, `canvas_state.js`), so there is no column, control or kernel row to press.
/// The edge is the tab's own width, as the page reads it (its state's viewport): the registry asks
/// for `asked`, and a browser window may not go that narrow.
async fn narrow(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>, run: Run, asked: f64) -> Result<()> {
    let tag = &format!("{ID}: {}", run.name());
    let ui = Ui::new(pg);
    ui.until(30.0, || async { ui.canvas().present().await }).await?;
    ui.hooked(30.0).await?;
    // the phone-wide column draws the canvas edge to edge: the sidebar takes none of its width
    let no_side = ui.until(30.0, || async { Ok(!ui.sidebar().toggle("kernels").shown().await?) }).await?;
    let vp = ui.state().await?.viewport;
    let c = ui.canvas().pane().rect().await?;
    info.insert(format!("{tag} canvas"), json!(rounded(c)));
    info.insert(format!("{tag} viewport"), json!({"asked": asked, "tab": vp.width, "class": vp.class}));
    r.set(
        &format!("{tag}: 7 a tab narrower than 768px draws the canvas edge to edge, no sidebar"),
        no_side && vp.class == "column" && c.is_some_and(|c| c.x.round() == 0.0 && (c.w - vp.width).abs() <= 1.0),
    );
    // 7b (#1288): its lists stay reachable: the `lists` button (a real click) opens the sidebar OVER the
    // column, its kernels and agents lists drawn, the canvas still edge to edge; a second click closes it
    let button = ui.at(&[Q::part("side-open")]);
    let offered = ui.until(30.0, || async { button.shown().await }).await?;
    let mut opened = false;
    let mut closed = false;
    if offered {
        button.click().await?;
        opened = ui
            .until(10.0, || async {
                Ok(ui.sidebar().toggle("kernels").shown().await?
                    && ui.sidebar().toggle("agents").shown().await?
                    && !ui.agents_list().rows().await?.is_empty())
            })
            .await?;
        let over = ui.canvas().pane().rect().await?;
        info.insert(format!("{tag} canvas with the lists open"), json!(rounded(over)));
        opened = opened && over.is_some_and(|c| c.x.round() == 0.0 && (c.w - vp.width).abs() <= 1.0);
        button.click().await?;
        closed = ui.until(10.0, || async { Ok(!ui.sidebar().toggle("kernels").shown().await?) }).await?;
    }
    r.set(
        &format!("{tag}: 7b its lists button opens the kernels and agents lists over the column (the canvas still edge to edge) and closes them"),
        offered && opened && closed,
    );
    // 7c (#1288): a guest (an agent that is no cell of this canvas: the chat `GUEST`, made on the
    // garage sub-canvas) picked in the lists opened over the column (a real click) opens AS the
    // column, under the switch's strip, and the lists close. The guest is an agent the page draws:
    // its view is waited for, so what the page says while it mounts is in check 8's log. (A row
    // the page's leg holds no line on, `files`, draws its name and the refusal, and logs it.)
    let mut guest = false;
    if offered {
        button.click().await?;
        let row = ui.agents_list().row(GUEST);
        if ui.until(10.0, || async { row.shown().await }).await? {
            row.click().await?;
            let frame = ui.cell(GUEST).frame();
            let drawn = ui
                .until(10.0, || async { Ok(frame.shown().await? && !ui.sidebar().toggle("kernels").shown().await?) })
                .await?;
            let at = frame.rect().await?;
            info.insert(format!("{tag} guest column"), json!(rounded(at)));
            let view = ui.until(20.0, || async { ui.chat_of(GUEST).drawn().await }).await?;
            info.insert(format!("{tag} guest view drawn"), json!(view));
            guest = drawn && view && at.is_some_and(|f| f.x.round() == 0.0 && (f.w - vp.width).abs() <= 1.0);
        }
    }
    r.set(
        &format!("{tag}: 7c a guest picked in the lists opened over the column opens as the column, and the lists close"),
        offered && guest,
    );
    info.insert(
        format!("{tag} not here"),
        json!("checks 1-6, 9 and 10 are the wide run's: under 768px the page draws no sidebar beside the canvas (sideHidden, canvas_state.js), so no kernels or agents column to collapse and no kernel row to press; 7b opens it over the column"),
    );
    Ok(())
}

/// THE CASE (#925): each run its group's registry entry lists, on the group's host. Its chats (enough that the
/// agents list scrolls) were seeded as records at the group's launch.
pub async fn case(w: &mut World) -> Result<()> {
    let World { rig, r, info, test, made, .. } = w;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    // the narrow run's guest: the group's reset deletes it (`made`)
    let guest = rig.page_call(CANVAS, GARAGE, chat_named(GUEST)).await?;
    if let Some(e) = guest.get("error") {
        return Err(format!("{GARAGE} create {GUEST}: {e}").into());
    }
    made.push((GARAGE.to_string(), GARAGE.to_string(), GUEST.to_string()));
    for run in ui_registry::runs_of(&cfg, &all, test)? {
        if cfg.driver(run) == Driver::Webkitgtk {
            webkit(rig, &cfg, r, info, run).await?;
            continue;
        }
        let width = f64::from(cfg.viewport(run).0);
        let rp = rig.run_page(&cfg, run, &[]).await?;
        let res = if run == Run::Narrow { narrow(&rp, r, info, run, width).await } else { body(rig, &rp, r, info, run, width).await };
        let errs = page_errors(&rp.logs());
        info.insert(format!("{ID}: {} page_errors", run.name()), json!(errs));
        rig.close_page(rp).await?;
        res?;
        r.set(&format!("{ID}: {}: 8 no page error", run.name()), errs.is_empty());
    }
    Ok(())
}
