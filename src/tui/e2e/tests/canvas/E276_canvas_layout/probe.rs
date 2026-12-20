//! E276 canvas_layout — #904: the canvas page is `kernels | agents | canvas`.
//!
//! Why whole product: real mouse clicks in a real browser hide and show the kernels and agents columns, and the canvas box takes the freed width.
//!
//! The sidebar agent's renderer is mounted beside the canvas (a shadow root on `#side`); it mounts
//! the `kernels` and `agents` renderers as two columns, each with its own show/hide control. A
//! click on a control (a real mouse click at its box) hides or shows that column alone; the
//! canvas's box takes the freed width. Both skins (`day`, `dark`) draw the lists.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::{chat_cells, idle_plug, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "canvas_layout", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const WIDTH: f64 = 1400.0;

/// The 1px line the sidebar draws after each column (`border-right`, `sidebar_renderer.js`): the controls' boxes this probe reads do not include it.
const LINE: f64 = 1.0;

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// A box as `{x, y, r, w, h}`, rounded; null when the element is absent.
fn rounded(r: Option<fantastic_e2e::cdp::Rect>) -> Value {
    r.map_or(Value::Null, |b| json!({"x": b.x.round(), "y": b.y.round(), "r": (b.x + b.w).round(), "w": b.w.round(), "h": b.h.round()}))
}

/// The three boxes now: kernels column, agents column, canvas.
async fn boxes(ui: &Ui<'_>) -> Result<(Value, Value, Value)> {
    let sb = ui.sidebar();
    Ok((rounded(sb.toggle("kernels").rect().await?), rounded(sb.toggle("agents").rect().await?), rounded(ui.canvas().pane().rect().await?)))
}

async fn open_of(ui: &Ui<'_>, id: &str) -> Result<String> {
    Ok(ui.sidebar().shown(id).await?.map_or(String::new(), |b| b.to_string()))
}

/// A real click on a column's show/hide control, then the wait for the column's new state.
async fn toggle(ui: &Ui<'_>, id: &str, to: &str) -> Result<bool> {
    ui.sidebar().set_shown(id, to == "true").await?;
    // the canvas's box settles on the page's width: its left edge meets the last column's right edge
    ui.until(10.0, || async {
        let (_, a, c) = boxes(ui).await?;
        Ok(a.is_object() && c.is_object() && (n(&c, "x") - n(&a, "r")).abs() <= 1.0)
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

async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = &Ui::new(pg);
    ui.until(30.0, || async { ui.canvas().present().await }).await?;
    // 1: both lists draw, kernels then agents, left of the canvas
    r.set("1 the page draws kernels and agents, both lists drawn", ui.until(30.0, || async { drawn(ui).await }).await?);
    let (k0, a0, c0) = boxes(ui).await?;
    info.insert("boxes_open".into(), json!({"kernels": k0, "agents": a0, "canvas": c0}));
    // 2: side by side, filling the page
    r.set(
        "2 kernels | agents | canvas side by side, no gap",
        n(&k0, "x") == 0.0
            && (n(&k0, "r") - n(&a0, "x")).abs() <= 1.0
            && (n(&a0, "r") - n(&c0, "x")).abs() <= 1.0
            && (n(&c0, "r") - WIDTH).abs() <= 1.0
            && n(&k0, "w") > 28.0
            && n(&a0, "w") > 28.0,
    );
    // 3: kernels alone
    let mut ok = toggle(ui, "kernels", "false").await? && open_of(ui, "agents").await? == "true";
    let (k1, a1, c1) = boxes(ui).await?;
    ok &= n(&k1, "w") <= 30.0 && (n(&a1, "w") - n(&a0, "w")).abs() <= 1.0;
    ok &= (n(&c1, "w") - (n(&c0, "w") + n(&k0, "w") - n(&k1, "w"))).abs() <= 1.0 && (n(&c1, "r") - WIDTH).abs() <= 1.0;
    ok &= toggle(ui, "kernels", "true").await?;
    let (k2, _, c2) = boxes(ui).await?;
    ok &= (n(&k2, "w") - n(&k0, "w")).abs() <= 1.0 && (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set("3 kernels hides and shows alone; the canvas takes its width", ok);
    // 4: agents alone
    let mut ok = toggle(ui, "agents", "false").await? && open_of(ui, "kernels").await? == "true";
    let (_, a1, c1) = boxes(ui).await?;
    ok &= n(&a1, "w") <= 30.0 && (n(&c1, "w") - (n(&c0, "w") + n(&a0, "w") - n(&a1, "w"))).abs() <= 1.0 && (n(&c1, "r") - WIDTH).abs() <= 1.0;
    ok &= toggle(ui, "agents", "true").await?;
    let (_, a2, c2) = boxes(ui).await?;
    ok &= (n(&a2, "w") - n(&a0, "w")).abs() <= 1.0 && (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set("4 agents hides and shows alone; the canvas takes its width", ok);
    // 5: both hidden, then both shown
    let mut ok = toggle(ui, "kernels", "false").await? && toggle(ui, "agents", "false").await?;
    let (k1, a1, c1) = boxes(ui).await?;
    info.insert("boxes_hidden".into(), json!({"kernels": k1, "agents": a1, "canvas": c1}));
    ok &= (n(&c1, "w") - (WIDTH - n(&k1, "w") - n(&a1, "w") - 2.0 * LINE)).abs() <= 1.0;
    ok &= toggle(ui, "kernels", "true").await? && toggle(ui, "agents", "true").await?;
    let (_, _, c2) = boxes(ui).await?;
    ok &= (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set("5 both hidden: the canvas is the page less two strips; shown again: as first", ok);
    // 6: the light and the dark skin
    let light = skin_ok(ui, rig, "day", true).await?;
    let dark = skin_ok(ui, rig, "dark", false).await?;
    info.insert("skins".into(), json!({"day": light, "dark": dark}));
    r.set("6 both skins draw the lists with readable controls", light && dark);
    scroll_kept(rig, ui, r, info).await?;
    Ok(())
}

/// How many chats the list holds before the page opens: enough that it scrolls.
const CHATS: usize = 30;

/// The chats, as records (each with a provider that is never asked), and their cells.
fn chats() -> (Vec<Value>, Vec<(String, Value)>) {
    let ids: Vec<String> = (0..CHATS).map(|i| format!("c{i:02}")).collect();
    let at: Vec<(&str, [i64; 4])> = ids.iter().enumerate().map(|(i, id)| (id.as_str(), [40 + 20 * i as i64, 40, 300, 200])).collect();
    chat_cells(&idle_plug(), &at)
}

/// A chat the page makes while it is open (the canvas's `create`, exactly the record): a row of
/// the list. The page's leg gives it no line, so it is a row and a cell only.
fn chat_named(id: &str) -> Value {
    json!({"type": "create", "record": {"id": id, "handler_module": "ai_chat.tools", "model": "none", "memory_store_id": "memory"},
        "meta": {"x": 40, "y": 40, "w": 300, "h": 200}})
}

/// 9: the agents list keeps its scroll position and the row in view when the tree changes.
async fn scroll_kept(rig: &Rig, ui: &Ui<'_>, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let list = ui.agents_list();
    let long = ui.until(30.0, || async { list.scrolls_over(120.0).await }).await?;
    r.set("9a the agents list is longer than its box", long);
    list.wheel(600.0).await?;
    let scrolled = ui.until(10.0, || async { Ok(list.scroll_top().await?.is_some_and(|t| t > 300.0)) }).await?;
    let before = list.view().await?;
    r.set("9b a wheel over the list scrolls it down", scrolled && n(&before, "top") > 300.0 && before["id"].is_string());
    // a new agent changes the tree: the list repaints
    // an agent above the first row in view is deleted (its rows leave the list above the reader's row); one is made below the list
    let above = rig.page_call(CANVAS, CANVAS, json!({"type": "delete", "id": "c01"})).await?;
    let below = rig.page_call(CANVAS, CANVAS, chat_named("c99")).await?;
    r.set("9c an agent above the view is deleted and one is made below it", above.get("error").is_none() && below.get("error").is_none());
    let row = ui
        .until(20.0, || async {
            let rows = list.rows().await?;
            Ok(!rows.iter().any(|i| i == "c01") && rows.iter().any(|i| i == "c99"))
        })
        .await?;
    r.set("9d the list repaints: the deleted row is gone, the new row is there", row);
    let after = list.view().await?;
    info.insert("scroll".into(), json!({"before": before, "after": after}));
    r.set(
        "9e the scroll position and the row in view stay",
        after["id"] == before["id"] && (n(&after, "off") - n(&before, "off")).abs() <= 1.0,
    );
    Ok(())
}

async fn narrow(rig: &mut Rig, r: &mut Checks, mut errs: Vec<String>) -> Result<()> {
    let pg = rig.page(700, 800, &[]).await?;
    let ui = Ui::new(&pg);
    let res: Result<bool> = async {
        ui.until(30.0, || async { ui.canvas().present().await }).await?;
        // the phone-wide column draws the canvas edge to edge: the sidebar takes none of its width
        ui.until(30.0, || async { Ok(!ui.sidebar().toggle("kernels").shown().await?) }).await?;
        let c = ui.canvas().pane().rect().await?;
        Ok(c.is_some_and(|c| c.x.round() == 0.0 && c.w.round() == 700.0))
    }
    .await;
    let logs = pg.logs();
    rig.close_page(pg).await?;
    let ok = res?;
    r.set("7 a tab narrower than 768px draws the canvas edge to edge, no sidebar", ok);
    errs.extend(page_errors(&logs));
    r.set("8 no page error", errs.is_empty());
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    // enough chats that the agents list scrolls, seeded as records
    let (cells, agents) = chats();
    rig.init(&cells, &agents, false).await?;
    let rp = rig.page(WIDTH as u32, 900, &[]).await?;
    let res = body(rig, &rp, r, info).await;
    let errs = page_errors(&rp.logs());
    info.insert("page_errors".into(), json!(errs));
    rig.close_page(rp).await?;
    res?;
    narrow(rig, r, errs).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    // the page's own default view (fit), as a person gets it
    rig.view = None;
    rig.build(&[], None).await?;
    rig.make_home()?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
