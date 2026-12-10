//! E277 canvas_view — #905: the view switch `fit | col | spatial`, fit by default.
//!
//! Why whole product: real mouse clicks at the control boxes switch fit, col and spatial in a real browser, with fit the page's own default.
//!
//! Two chat agents (`a`, `b`) are cells of the canvas. The page starts with no remembered
//! choice, so it draws the page's own default: fit (the first agent fills the pane). Every click
//! is a real mouse click at the control's box; every wait is a state of the page (a DOM fact),
//! never a beat.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "canvas_view", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
const KEY: &str = "fantastic:canvas:canvas_root:view";
const WIDTH: u32 = 1400;
/// The strip the switch sits in, above a fit agent.
const STRIP: f64 = 28.0;
/// The first agent of the canvas (a chat is made with its provider, which comes first).
const FIRST: &str = "a_provider";
/// Every cell the canvas draws, sorted, joined.
const ALL: &str = "a,a_provider,b,b_provider";

const SIDE: &str = "document.getElementById('side')?.shadowRoot";

fn part(id: &str) -> String {
    format!("{SIDE}?.querySelector('.part[data-part=\"{id}\"]')")
}

fn agents_list() -> String {
    format!("{}?.querySelector('.slot')?.shadowRoot", part("agents"))
}

fn box_of(el: &str) -> String {
    format!("(()=>{{const e={el}; if(!e) return null; const r=e.getBoundingClientRect(); return {{x:r.left, y:r.top, r:r.right, b:r.bottom, w:r.width, h:r.height}}}})()")
}

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.0
}

fn frame(id: &str) -> String {
    format!("document.querySelector('.agent-frame[data-id=\"{id}\"]')")
}

/// JS: the ids of the frames drawn, sorted, joined.
const FRAMES: &str = "[...document.querySelectorAll('.agent-frame')].map(f=>f.dataset.id).sort().join(',')";

/// JS: the pane (the canvas element).
const PANE: &str = "document.getElementById('canvas')";

fn view_is(mode: &str) -> String {
    format!("{PANE}?.dataset.view === '{mode}' && document.querySelector('.view-switch button[data-mode=\"{mode}\"]')?.getAttribute('aria-pressed') === 'true'")
}

/// A real click on the switch's button, then the wait for the page to draw that mode.
async fn choose(pg: &Page, mode: &str) -> Result<bool> {
    let b = pg.js(&box_of(&format!("document.querySelector('.view-switch button[data-mode=\"{mode}\"]')"))).await?;
    pg.click_at(n(&b, "x") + n(&b, "w") / 2.0, n(&b, "y") + n(&b, "h") / 2.0).await?;
    pg.until(&view_is(mode), 10.0).await
}

/// The wait for fit to fill the pane with frame `id` alone (less the switch's strip).
async fn fit_fills(pg: &Page, id: &str) -> Result<bool> {
    let f = frame(id);
    let js = format!(
        "(()=>{{const p={PANE}, f={f}; if(!p||!f||{FRAMES}!=='{id}') return false; const a=p.getBoundingClientRect(), b=f.getBoundingClientRect(); return Math.abs(b.left-a.left)<1 && Math.abs(b.width-a.width)<1 && Math.abs(b.top-a.top-{STRIP})<1 && Math.abs(b.bottom-a.bottom)<1}})()"
    );
    pg.until(&js, 10.0).await
}

async fn toggle(pg: &Page, id: &str, to: &str) -> Result<bool> {
    let b = pg.js(&box_of(&format!("{}?.querySelector('.tog')", part(id)))).await?;
    pg.click_at(n(&b, "x") + n(&b, "w") / 2.0, n(&b, "y") + n(&b, "h") / 2.0).await?;
    pg.until(&format!("{}?.getAttribute('data-open') === '{to}'", part(id)), 10.0).await
}

async fn skin_ok(pg: &Page, rig: &Rig, name: &str, light: bool) -> Result<bool> {
    let set = rig.web_call(CANVAS, CANVAS, json!({"type": "skin", "name": name})).await?;
    if set.get("error").is_some() {
        return Ok(false);
    }
    pg.until(&format!("document.documentElement.dataset.skin === '{name}'"), 10.0).await?;
    let drawn = pg.until(&format!("(()=>{{const f={}; return !!f && (f.querySelector('.frame-body')?.shadowRoot?.childElementCount ?? 0) > 0}})()", frame("b")), 20.0).await?;
    let lum = "(c=>{const m=c.match(/[\\d.]+/g).map(Number); return (0.2126*m[0]+0.7152*m[1]+0.0722*m[2])/255})";
    let readable = pg
        .js_true(&format!(
            "(()=>{{const lum={lum}; const t=lum(getComputedStyle(document.querySelector('.view-switch button[data-mode=\"col\"]')).color); const p=lum(getComputedStyle(document.body).backgroundColor); return {}}})()",
            if light { "t < p - 0.3" } else { "t > p + 0.3" }
        ))
        .await?;
    Ok(drawn && readable)
}

async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    pg.until("!!document.getElementById('canvas') && !!document.querySelector('.view-switch')", 30.0).await?;
    // 1: fit at the start; the switch moves between the three
    // the page is laid out (the sidebar drawn beside the canvas) before a control is pointed at
    pg.until(&format!("!document.getElementById('side')?.hidden && !!{}?.querySelector('.r')", agents_list()), 30.0).await?;
    let mut ok = pg.until(&view_is("fit"), 30.0).await?;
    let names = pg.js("[...document.querySelectorAll('.view-switch button')].map(b=>b.textContent).join('|')").await?;
    ok &= names.as_str() == Some("fit|col|spatial");
    ok &= choose(pg, "col").await? && choose(pg, "spatial").await? && choose(pg, "fit").await?;
    r.set("1 fit at the start; the switch moves fit, col, spatial", ok);
    // 2: the browser keeps the choice
    let mut ok = choose(pg, "spatial").await?;
    pg.open(&rig.url).await?;
    ok &= pg.until(&view_is("spatial"), 30.0).await?;
    ok &= pg.js(&format!("localStorage.getItem('{KEY}')")).await?.as_str() == Some("spatial");
    ok &= choose(pg, "col").await?;
    pg.open(&rig.url).await?;
    ok &= pg.until(&view_is("col"), 30.0).await?;
    r.set("2 a reload keeps the choice", ok);
    // 3: fit: the first agent alone fills the pane, no chrome
    let mut ok = choose(pg, "fit").await? && fit_fills(pg, FIRST).await?;
    let chrome = pg
        .js(&format!(
            "(()=>{{const f={}; const hd=getComputedStyle(f.querySelector(':scope > .frame-head')).display, rs=getComputedStyle(f.querySelector(':scope > .resize-handle')).display, hint=document.querySelector('.full-hint'); return hd==='none' && rs==='none' && (!hint || hint.hidden)}})()",
            frame(FIRST)
        ))
        .await?;
    ok &= chrome.as_bool() == Some(true);
    r.set("3 fit: the first agent fills the pane, no head, no back", ok);
    // the list shows the whole kernel (its Full switch): the agent fit shows, and the sidebar's own row, are rows then
    let full = format!("{}?.querySelector('#full')", agents_list());
    pg.until(&format!("!!{full}"), 20.0).await?;
    let fb = pg.js(&box_of(&full)).await?;
    pg.click_at(n(&fb, "x") + n(&fb, "w") / 2.0, n(&fb, "y") + n(&fb, "h") / 2.0).await?;
    pg.until(&format!("{full}?.getAttribute('aria-checked') === 'true'"), 10.0).await?;
    // 10: the list highlights the agent fit shows at start (it was not clicked)
    let hl = pg.until(&format!("{}?.querySelector('.r.a.sel')?.dataset.id === '{FIRST}'", agents_list()), 20.0).await?;
    r.set("10 fit: the first agent is highlighted in the list at start", hl);
    // 4: the agents list selects
    let found = pg.until(&format!("!!{}?.querySelector('.r.a[data-id=\"b\"] .main')", agents_list()), 30.0).await?;
    info.insert("agent_rows".into(), pg.js(&format!("[...({}?.querySelectorAll('.r') ?? [])].map(r=>r.className+':'+(r.dataset.id||r.dataset.path||''))", agents_list())).await?);
    if !found {
        return Ok(());
    }
    let row = pg.js(&box_of(&format!("{}?.querySelector('.r.a[data-id=\"b\"] .main')", agents_list()))).await?;
    pg.click_at(n(&row, "x") + n(&row, "w") / 2.0, n(&row, "y") + n(&row, "h") / 2.0).await?;
    let mut ok = fit_fills(pg, "b").await?;
    r.set("4 fit: a click on b in the agents list shows b", ok);
    // 11: the sidebar's own row is no agent to show: the side column stays
    let sb_row = format!("{}?.querySelector('.r.a[data-id=\"sidebar\"] .main')", agents_list());
    let mut ok = pg.until(&format!("!!{sb_row}"), 20.0).await?;
    if ok {
        let sb = pg.js(&box_of(&sb_row)).await?;
        pg.click_at(n(&sb, "x") + n(&sb, "w") / 2.0, n(&sb, "y") + n(&sb, "h") / 2.0).await?;
        ok &= pg.until(&format!("{}?.querySelector('.r.a.sel')?.dataset.id === 'sidebar'", agents_list()), 10.0).await?;
        pg.settled().await?;
        ok &= pg.js_true(&format!("!document.getElementById('side')?.hidden && !!{}?.querySelector('.r')", agents_list())).await?;
        ok &= pg.js(FRAMES).await?.as_str() == Some("b");
    }
    r.set("11 fit: a click on the sidebar's own row keeps the side column", ok);
    // 5: a collapsed column refits the agent
    let pane0 = pg.js(&box_of(PANE)).await?;
    ok = toggle(pg, "kernels", "false").await?;
    ok &= fit_fills(pg, "b").await?;
    let pane1 = pg.js(&box_of(PANE)).await?;
    ok &= n(&pane1, "w") > n(&pane0, "w") + 10.0;
    ok &= toggle(pg, "agents", "false").await? && fit_fills(pg, "b").await?;
    let pane2 = pg.js(&box_of(PANE)).await?;
    ok &= n(&pane2, "w") > n(&pane1, "w") + 10.0;
    ok &= toggle(pg, "kernels", "true").await? && toggle(pg, "agents", "true").await? && fit_fills(pg, "b").await?;
    ok &= near(n(&pg.js(&box_of(PANE)).await?, "w"), n(&pane0, "w"));
    info.insert("pane_widths".into(), json!([n(&pane0, "w"), n(&pane1, "w"), n(&pane2, "w")]));
    r.set("5 fit: hiding a column refits the agent to the wider pane; showing it gives it back", ok);
    // 6: spatial and col draw as before
    let places = rig.rects(CANVAS).await?;
    let mut ok = choose(pg, "spatial").await? && pg.until(&format!("{FRAMES} === '{ALL}'"), 10.0).await?;
    let boxes = pg
        .js("Object.fromEntries([...document.querySelectorAll('.agent-frame')].map(f=>[f.dataset.id,[parseFloat(f.style.left),parseFloat(f.style.top),parseFloat(f.style.width),parseFloat(f.style.height)]]))")
        .await?;
    info.insert("spatial".into(), boxes.clone());
    let mut compared = 0;
    for (id, p) in places.iter().filter(|(id, _)| boxes.get(id.as_str()).is_some()) {
        compared += 1;
        let want = [n(p, "x"), n(p, "y"), n(p, "w"), n(p, "h")];
        let got: Vec<f64> = (0..4).map(|i| boxes[id].get(i).and_then(Value::as_f64).unwrap_or(f64::NAN)).collect();
        ok &= want.iter().zip(&got).all(|(a, b)| near(*a, *b));
    }
    ok &= compared == 4;
    ok &= choose(pg, "col").await? && pg.until(&format!("{FRAMES} === '{ALL}' && parseFloat({}.style.width) === 400", frame("a")), 10.0).await?;
    let col = pg.js("[...document.querySelectorAll('.agent-frame')].map(f=>[parseFloat(f.style.left),parseFloat(f.style.width),parseFloat(f.style.top)])").await?;
    info.insert("col".into(), col.clone());
    let rows: Vec<(f64, f64, f64)> = col.as_array().into_iter().flatten().map(|v| (v[0].as_f64().unwrap_or(f64::NAN), v[1].as_f64().unwrap_or(f64::NAN), v[2].as_f64().unwrap_or(f64::NAN))).collect();
    ok &= rows.len() == 4 && rows.iter().all(|r| r.0 == 0.0 && r.1 == 400.0);
    let mut tops: Vec<f64> = rows.iter().map(|r| r.2).collect();
    tops.sort_by(f64::total_cmp);
    ok &= tops.windows(2).all(|w| w[1] > w[0]);
    r.set("6 spatial and col draw as before", ok);
    // 12: on a wide pane col keeps the column at its 400px, centred
    let (fb, pb) = (pg.js(&box_of(&frame("a"))).await?, pg.js(&box_of(PANE)).await?);
    r.set("12 col on a wide pane: the column is 400px wide and centred", near(n(&fb, "w"), 400.0) && near(n(&fb, "x") - n(&pb, "x"), (n(&pb, "w") - 400.0) / 2.0));
    // 7 needs the choice kept as something other than col: spatial
    choose(pg, "spatial").await?;
    // 13: leaving col gives spatial the camera it held before
    let cam = pg.until("document.querySelector('.canvas-world')?.style.transform === 'translate(0px, 0px) scale(1)'", 10.0).await?;
    r.set("13 leaving col gives spatial its camera back", cam);
    // 9 comes with the skins on this page
    let light = skin_ok_in_fit(pg, rig, "day", true).await?;
    let dark = skin_ok_in_fit(pg, rig, "dark", false).await?;
    info.insert("skins".into(), json!({"day": light, "dark": dark}));
    r.set("8 both skins draw the fit agent with a readable switch", light && dark);
    Ok(())
}

/// The skins are read in fit (the default view), on the agent the list selected (b): the choice goes to fit, then back to spatial.
async fn skin_ok_in_fit(pg: &Page, rig: &Rig, name: &str, light: bool) -> Result<bool> {
    let fit = choose(pg, "fit").await? && fit_fills(pg, "b").await?;
    let ok = skin_ok(pg, rig, name, light).await?;
    let back = choose(pg, "spatial").await?;
    Ok(fit && ok && back)
}

async fn narrow(rig: &mut Rig, r: &mut Checks, mut errs: Vec<String>) -> Result<()> {
    let pg = rig.page(700, 800, &[]).await?;
    let res: Result<bool> = async {
        pg.until("!!document.getElementById('canvas')", 30.0).await?;
        // the choice kept in this browser is spatial; the phone-wide tab draws the column all the same
        let kept = pg.js(&format!("localStorage.getItem('{KEY}')")).await?;
        let mut ok = kept.as_str() == Some("spatial");
        ok &= pg.until(&format!("{PANE}?.dataset.view === 'col' && {FRAMES} === '{ALL}' && parseFloat({}.style.width) === 400", frame("a")), 30.0).await?;
        ok &= pg.js_true("document.querySelector('.view-switch')?.hidden === true").await?;
        ok &= pg.js(&format!("localStorage.getItem('{KEY}')")).await?.as_str() == Some("spatial");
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
    fn the_checks_read_the_switch_and_the_pane() {
        assert!(view_is("fit").contains("dataset.view === 'fit'"));
        assert!(view_is("col").contains("button[data-mode=\"col\"]"));
        assert!(part("agents").contains(".part[data-part=\"agents\"]"));
        assert!(frame("a").contains("data-id=\"a\""));
    }
}
