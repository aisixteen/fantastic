//! E276 canvas_layout — #904: the canvas page is `kernels | agents | canvas`.
//!
//! Why whole product: real mouse clicks in a real browser hide and show the kernels and agents columns, and the canvas box takes the freed width.
//!
//! The sidebar agent's renderer is mounted beside the canvas (a shadow root on `#side`); it mounts
//! the `kernels` and `agents` renderers as two columns, each with its own show/hide control. A
//! click on a control (a real mouse click at its box) hides or shows that column alone; the
//! canvas's box takes the freed width. Both skins (`day`, `dark`) draw the lists.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "canvas_layout", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const WIDTH: f64 = 1400.0;

/// JS: the shadow root of the sidebar column.
const SIDE: &str = "document.getElementById('side')?.shadowRoot";

/// JS: the part `id` of the sidebar.
fn part(id: &str) -> String {
    format!("{SIDE}?.querySelector('.part[data-part=\"{id}\"]')")
}

/// JS: a list's own shadow root, drawn in the part's slot.
fn list(id: &str) -> String {
    format!("{}?.querySelector('.slot')?.shadowRoot", part(id))
}

/// JS: the box (`{x, w}`) of an element expression, rounded.
fn box_of(el: &str) -> String {
    format!("(()=>{{const e={el}; if(!e) return null; const r=e.getBoundingClientRect(); return {{x:Math.round(r.left), y:Math.round(r.top), r:Math.round(r.right), w:Math.round(r.width), h:Math.round(r.height)}}}})()")
}

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// The three boxes now: `{k, a, c}` (kernels, agents, canvas) and the open flags.
async fn boxes(pg: &Page) -> Result<(Value, Value, Value)> {
    Ok((
        pg.js(&box_of(&part("kernels"))).await?,
        pg.js(&box_of(&part("agents"))).await?,
        pg.js(&box_of("document.getElementById('canvas')")).await?,
    ))
}

async fn open_of(pg: &Page, id: &str) -> Result<String> {
    Ok(pg.js(&format!("{}?.getAttribute('data-open')", part(id))).await?.as_str().unwrap_or("").to_string())
}

/// A real click on a column's show/hide control, then the wait for the column's new state.
async fn toggle(pg: &Page, id: &str, to: &str) -> Result<bool> {
    let b = pg.js(&box_of(&format!("{}?.querySelector('.tog')", part(id)))).await?;
    pg.click_at(n(&b, "x") + n(&b, "w") / 2.0, n(&b, "y") + n(&b, "h") / 2.0).await?;
    pg.until(&format!("{}?.getAttribute('data-open') === '{to}'", part(id)), 10.0).await?;
    // the canvas's box settles on the page's width
    pg.until("(()=>{const c=document.getElementById('canvas'), s=document.getElementById('side'); return !!c && !!s && Math.abs(c.getBoundingClientRect().left - s.getBoundingClientRect().right) < 1})()", 10.0).await
}

/// JS: the lists drawn: a kernel row, an agent row.
fn drawn() -> String {
    format!("!!({kl}?.querySelector('#strip .k') && {al}?.querySelector('.r'))", kl = list("kernels"), al = list("agents"))
}

/// JS: luminance (0..1) of a computed css colour string `c` (rgb or rgba).
const LUM: &str = "(c=>{const m=c.match(/[\\d.]+/g).map(Number); return (0.2126*m[0]+0.7152*m[1]+0.0722*m[2])/255})";

async fn skin_ok(pg: &Page, rig: &Rig, name: &str, light: bool) -> Result<bool> {
    let set = rig.web_call(CANVAS, CANVAS, json!({"type": "skin", "name": name})).await?;
    if set.get("error").is_some() {
        return Ok(false);
    }
    pg.until(&format!("document.documentElement.dataset.skin === '{name}'"), 10.0).await?;
    pg.until(&drawn(), 20.0).await?;
    // the control's text against the page behind it
    let text_vs_page = format!(
        "(()=>{{const lum={LUM}; const t=lum(getComputedStyle({tog}).color); const p=lum(getComputedStyle(document.body).backgroundColor); return {cmp}}})()",
        tog = format!("{}?.querySelector('.tog')", part("agents")),
        cmp = if light { "t < p - 0.3" } else { "t > p + 0.3" },
    );
    pg.js_true(&text_vs_page).await
}

async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    pg.until("!!document.getElementById('canvas')", 30.0).await?;
    // 1: both lists draw, kernels then agents, left of the canvas
    r.set("1 the page draws kernels and agents, both lists drawn", pg.until(&drawn(), 30.0).await?);
    let (k0, a0, c0) = boxes(pg).await?;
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
    let mut ok = toggle(pg, "kernels", "false").await? && open_of(pg, "agents").await? == "true";
    let (k1, a1, c1) = boxes(pg).await?;
    ok &= n(&k1, "w") <= 30.0 && (n(&a1, "w") - n(&a0, "w")).abs() <= 1.0;
    ok &= (n(&c1, "w") - (n(&c0, "w") + n(&k0, "w") - n(&k1, "w"))).abs() <= 1.0 && (n(&c1, "r") - WIDTH).abs() <= 1.0;
    ok &= toggle(pg, "kernels", "true").await?;
    let (k2, _, c2) = boxes(pg).await?;
    ok &= (n(&k2, "w") - n(&k0, "w")).abs() <= 1.0 && (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set("3 kernels hides and shows alone; the canvas takes its width", ok);
    // 4: agents alone
    let mut ok = toggle(pg, "agents", "false").await? && open_of(pg, "kernels").await? == "true";
    let (_, a1, c1) = boxes(pg).await?;
    ok &= n(&a1, "w") <= 30.0 && (n(&c1, "w") - (n(&c0, "w") + n(&a0, "w") - n(&a1, "w"))).abs() <= 1.0 && (n(&c1, "r") - WIDTH).abs() <= 1.0;
    ok &= toggle(pg, "agents", "true").await?;
    let (_, a2, c2) = boxes(pg).await?;
    ok &= (n(&a2, "w") - n(&a0, "w")).abs() <= 1.0 && (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set("4 agents hides and shows alone; the canvas takes its width", ok);
    // 5: both hidden, then both shown
    let mut ok = toggle(pg, "kernels", "false").await? && toggle(pg, "agents", "false").await?;
    let (k1, a1, c1) = boxes(pg).await?;
    info.insert("boxes_hidden".into(), json!({"kernels": k1, "agents": a1, "canvas": c1}));
    ok &= (n(&c1, "w") - (WIDTH - n(&k1, "w") - n(&a1, "w"))).abs() <= 1.0;
    ok &= toggle(pg, "kernels", "true").await? && toggle(pg, "agents", "true").await?;
    let (_, _, c2) = boxes(pg).await?;
    ok &= (n(&c2, "w") - n(&c0, "w")).abs() <= 1.0;
    r.set("5 both hidden: the canvas is the page less two strips; shown again: as first", ok);
    // 6: the light and the dark skin
    let light = skin_ok(pg, rig, "day", true).await?;
    let dark = skin_ok(pg, rig, "dark", false).await?;
    info.insert("skins".into(), json!({"day": light, "dark": dark}));
    r.set("6 both skins draw the lists with readable controls", light && dark);
    scroll_kept(rig, pg, r, info).await?;
    Ok(())
}

/// A chat record the canvas makes for every AI: a provider that is never asked.
fn chat(i: usize) -> Value {
    chat_at(&format!("c{i:02}"), i)
}

fn chat_named(id: &str) -> Value {
    chat_at(id, 0)
}

fn chat_at(id: &str, i: usize) -> Value {
    json!({"type": "create", "record": {"id": id, "handler_module": "vllm_backend.tools", "endpoint": "http://127.0.0.1:9", "model": "none",
        "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}, "meta": {"x": 40 + 20 * i as i64, "y": 40, "w": 300, "h": 200}})
}

/// JS: the agents list's scrolling box.
fn scroller() -> String {
    format!("{}?.querySelector('.scroll')", list("agents"))
}

/// JS: `{top, id, off}`: the box's scrollTop, and the first row wholly in view with its offset from the box's top.
fn view_of() -> String {
    let sc = scroller();
    format!(
        "(()=>{{const s={sc}; if(!s) return null; const t=s.getBoundingClientRect().top; const r=[...s.querySelectorAll('.r[data-id]')].find(e=>e.getBoundingClientRect().top>=t); return {{ids:[...s.querySelectorAll('.r[data-id]')].map(e=>e.dataset.id).slice(0,14), top:s.scrollTop, max:s.scrollHeight-s.clientHeight, id:r?r.dataset.id:null, off:r?Math.round(r.getBoundingClientRect().top-t):null}}}})()"
    )
}

/// 9: the agents list keeps its scroll position and the row in view when the tree changes.
async fn scroll_kept(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let long = pg.until(&format!("(()=>{{const s={}; return !!s && s.scrollHeight - s.clientHeight > 120}})()", scroller()), 30.0).await?;
    r.set("9a the agents list is longer than its box", long);
    let b = pg.js(&box_of(&scroller())).await?;
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": n(&b, "x") + n(&b, "w") / 2.0, "y": n(&b, "y") + n(&b, "h") / 2.0, "deltaX": 0, "deltaY": 600})).await?;
    let scrolled = pg.until(&format!("{}?.scrollTop > 300", scroller()), 10.0).await?;
    let before = pg.js(&view_of()).await?;
    r.set("9b a wheel over the list scrolls it down", scrolled && n(&before, "top") > 300.0 && before["id"].is_string());
    // a new agent changes the tree: the list repaints
    // one agent is made under canvas_garage, a row above the first one in view; one under the canvas, below the list
    let above = rig.web_call(CANVAS, "canvas_garage", chat_named("c00a")).await?;
    let below = rig.web_call(CANVAS, CANVAS, chat_named("c99")).await?;
    info.insert("made".into(), json!([above.clone(), below.clone()]));
    r.set("9c two agents are made while the list is scrolled", above.get("error").is_none() && below.get("error").is_none());
    let row = pg.until(&format!("!!{0}?.querySelector(\"[data-id=c00a]\") && !!{0}?.querySelector(\"[data-id=c99]\")", scroller()), 20.0).await?;
    r.set("9d the list repaints with the new rows", row);
    let after = pg.js(&view_of()).await?;
    info.insert("scroll".into(), json!({"before": before, "after": after}));
    r.set(
        "9e the scroll position and the row in view stay",
        after["id"] == before["id"] && (n(&after, "off") - n(&before, "off")).abs() <= 1.0,
    );
    Ok(())
}

async fn narrow(rig: &mut Rig, r: &mut Checks, mut errs: Vec<String>) -> Result<()> {
    let pg = rig.page(700, 800, &[]).await?;
    let res: Result<bool> = async {
        pg.until("!!document.getElementById('canvas')", 30.0).await?;
        // the phone-wide column draws the canvas edge to edge: the sidebar takes none of its width
        pg.until("(()=>{const s=document.getElementById('side'); return !s || s.hidden})()", 30.0).await?;
        pg.js_true("(()=>{const r=document.getElementById('canvas').getBoundingClientRect(); return Math.round(r.left) === 0 && Math.round(r.width) === innerWidth})()").await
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
    // enough chats that the agents list scrolls
    for i in 0..30 {
        let made = rig.web_call(CANVAS, CANVAS, chat(i)).await?;
        if made.get("error").is_some() {
            return Err(format!("could not make chat {i}: {made}").into());
        }
        println!("  made chat {i}");
    }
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
    fn a_list_is_read_in_the_slot_of_its_part_in_the_sidebar_shadow_root() {
        let js = list("agents");
        assert!(js.contains("document.getElementById('side')?.shadowRoot"), "{js}");
        assert!(js.contains(".part[data-part=\"agents\"]"), "{js}");
        assert!(js.ends_with(".slot')?.shadowRoot"), "{js}");
    }
}
