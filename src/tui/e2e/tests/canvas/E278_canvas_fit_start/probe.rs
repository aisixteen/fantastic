//! E278 canvas_fit_start — #905: a page whose canvas has no cell starts fit on the agents list's first chat agent.
//!
//! Why whole product: the page opened in a real browser starts fit on the first chat agent in the agents list, read as DOM facts.
//!
//! A chat (`a`) is a cell of `canvas_root`; the page opened is the empty peer canvas, so fit has nothing to
//! show. The list (the kernel's agents) selects its first CHAT agent row (a non-chat group head such as
//! kernel_memory is skipped: the canvas cannot load it), with the existing `select` message.
//! Every wait is a state of the page (a DOM fact), never a beat.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "canvas_fit_start", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PEER: &str = "canvas_second";
const SIDE: &str = "document.getElementById('side')?.shadowRoot";
const FRAMES: &str = "[...document.querySelectorAll('.agent-frame')].map(f=>f.dataset.id).sort().join(',')";

fn agents_list() -> String {
    format!("{SIDE}?.querySelector('.part[data-part=\"agents\"]')?.querySelector('.slot')?.shadowRoot")
}

async fn body(rig: &mut Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    pg.until("!!document.getElementById('canvas')", 30.0).await?;
    let ok = pg.until("document.getElementById('canvas')?.dataset.view === 'fit'", 30.0).await?;
    // the canvas has no cell: the page draws no cell frame of its own beyond what fit shows
    let cells = rig.canvas_state(PEER).await?;
    r.set("1 the page starts in fit, on a canvas with no cell", ok && cells["cells"].as_array().is_some_and(Vec::is_empty));
    // 2: the first chat agent row of the list (`.r.a` without `.t`) is shown, alone
    let first = pg.until(&format!("!!{}?.querySelector('.r.a:not(.t)')", agents_list()), 30.0).await?;
    let id = pg.js(&format!("{}?.querySelector('.r.a:not(.t)')?.dataset.id ?? ''", agents_list())).await?;
    let id = id.as_str().unwrap_or("").to_string();
    info.insert("first_agent".into(), json!(id));
    let shown = first && !id.is_empty() && id != "root" && pg.until(&format!("{FRAMES} === '{id}'"), 30.0).await?;
    r.set("2 fit shows the list's first chat agent row, alone (not the root)", shown);
    // 3: highlighted, and it is that first row
    let hl = shown && pg.until(&format!("{}?.querySelector('.r.a.sel')?.dataset.id === '{id}'", agents_list()), 20.0).await?;
    r.set("3 the list highlights it", hl);
    // 4: a click on another chat agent shows that one
    let other = pg.js(&format!("[...({}?.querySelectorAll('.r.a:not(.t)') ?? [])].map(r=>r.dataset.id).find(i=>i!=='{id}') ?? ''", agents_list())).await?;
    let other = other.as_str().unwrap_or("").to_string();
    let mut ok = !other.is_empty();
    if ok {
        let sel = format!("{}?.querySelector('.r.a[data-id=\"{other}\"] .main')", agents_list());
        let b = pg.js(&format!("(()=>{{const e={sel}; if(!e) return null; const r=e.getBoundingClientRect(); return {{x:r.left+r.width/2,y:r.top+r.height/2}}}})()")).await?;
        pg.click_at(b["x"].as_f64().unwrap_or(0.0), b["y"].as_f64().unwrap_or(0.0)).await?;
        ok = pg.until(&format!("{FRAMES} === '{other}'"), 20.0).await?;
    }
    r.set("4 a click on another agent shows that one", ok);
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let made = rig
        .web_call(
            "canvas_root",
            "canvas_root",
            json!({"type": "create", "record": {"id": "a", "handler_module": "vllm_backend.tools", "endpoint": "http://127.0.0.1:9", "model": "none",
                "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}, "meta": {"x": 40, "y": 40, "w": 520, "h": 360}}),
        )
        .await?;
    if made.get("error").is_some() {
        return Err(format!("could not make a: {made}").into());
    }
    // a second chat: the click of check 4 needs another chat row (a non-chat row is no cell the canvas can load)
    let made_b = rig
        .web_call(
            "canvas_root",
            "canvas_root",
            json!({"type": "create", "record": {"id": "b", "handler_module": "vllm_backend.tools", "endpoint": "http://127.0.0.1:9", "model": "none",
                "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}, "meta": {"x": 600, "y": 40, "w": 520, "h": 360}}),
        )
        .await?;
    if made_b.get("error").is_some() {
        return Err(format!("could not make b: {made_b}").into());
    }
    let peer = rig.web_call("canvas_root", "canvas_root", json!({"type": "new_canvas", "name": "second"})).await?;
    if peer["id"].as_str() != Some(PEER) {
        return Err(format!("no peer canvas: {peer}").into());
    }
    let rp = rig.page(1400, 900, &[]).await?;
    rp.open(&rig.url_of(PEER)).await?;
    let res = body(rig, &rp, r, info).await;
    let errs = page_errors(&rp.logs());
    info.insert("page_errors".into(), json!(errs));
    rig.close_page(rp).await?;
    res?;
    r.set("5 no page error", errs.is_empty());
    Ok(())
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
