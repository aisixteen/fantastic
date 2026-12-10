//! E78 fit — a panel sizes its frame to what it draws (`ctx.fit()`, open point O5's default).
//!
//! Why whole product: the page measures a panel's body in a real browser and sends the canvas `move` with the new size.
//!
//! The spec has no `fit` verb. Each panel here is a py_agent whose own verb `fit` emits
//! `{type: fit, max_width?}`; its renderer hears it (`ctx.agent.on`), calls the page's
//! `ctx.fit({max_width?})` (the page measures the body and sends the canvas `move` with
//! the new w/h) and reports what it got back through `ctx.agent.call({type: fitted, …})`,
//! which the agent keeps for its `fitted` verb. The probe asks through the page: the
//! program's web verbs `fit` and `last` (the same handlers) by the canvas's `web_call`.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "fit", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const BOX: &str = "<div style='width:640px;height:360px;background:#246'>box</div>";
// the frame's size on the page, and whether what its renderer drew still overflows the frame body
const FRAME: &str = "(id)=>{const f=document.querySelector('.agent-frame[data-id='+JSON.stringify(id)+']'); return f?[f.offsetWidth,f.offsetHeight]:null}";
const OVER: &str = "(id)=>{const d=document.querySelector('.agent-frame[data-id='+JSON.stringify(id)+'] .frame-body'); return d&&d.shadowRoot?[d.scrollWidth>d.clientWidth+1, d.scrollHeight>d.clientHeight+1]:null}";

const VERBS: &str = "fit: {doc: \"Asks the renderer to size the frame to its content. Returns {asked}.\", schema: {type: object, properties: {max_width: {type: integer}}, additionalProperties: false}}\n\
fitted: {doc: \"What the last fit measured: {width, height, overflowed}, or {} before one.\", schema: {type: object, properties: {}, additionalProperties: false}}\n";
const PROGRAM: &str = "import fantastic_agent as fa\n\
last = {}\n\
def fit(p):\n    global last\n    last = {}\n    fa.emit({\"type\": \"fit\", **({\"max_width\": p[\"max_width\"]} if \"max_width\" in p else {})})\n    return {\"asked\": True}\n\
def fitted(p):\n    return last\n\
def got(p):\n    global last\n    last = {k: p.get(k) for k in (\"width\", \"height\", \"overflowed\")}\n    return {\"ok\": True}\n\
fa.serve({\"fit\": fit, \"fitted\": fitted}, web={\"fit\": fit, \"last\": fitted, \"fitted\": got})\n";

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

/// What the page sends: the panel's own web verbs (`fit`, `last`) through the canvas's `web_call`.
async fn send(rig: &Rig, target: &str, payload: Value) -> Value {
    rig.cell_call(target, payload).await.unwrap_or_else(|e| json!({"error": e.to_string()}))
}

/// Ask the panel to fit, then its report once the renderer sent it (`{}` when it never did):
/// asked again at each change of the page, 10 s the guard.
async fn fit(rig: &Rig, pg: &Page, cid: &str, payload: Value) -> Value {
    let asked = send(rig, cid, payload).await;
    if asked.get("asked").is_none() {
        return asked;
    }
    let report = std::sync::Mutex::new(json!({}));
    let _ = pg
        .until_fn(10.0, || async {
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

async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1800, 1100, &[]).await?;
    pg.until("[...document.querySelectorAll('.agent-frame .frame-body')].filter(b=>b.shadowRoot?.querySelector('.view')?.children.length).length === 3", 20.0).await?;
    for cid in ["sb", "tb"] {
        let rep = fit(rig, &pg, cid, json!({"type": "fit"})).await;
        info.insert(format!("{cid}_reply"), rep.clone());
        pg.settled().await?;
        let fr = pg.js(&format!("({FRAME})({})", json!(cid))).await?;
        let fr = if fr.is_null() { json!([0, 0]) } else { fr };
        info.insert(format!("{cid}_frame"), fr.clone());
        let (w, h) = (num(&rep, "width", 0.0), num(&rep, "height", 0.0));
        // the box plus the panel body's 8px margins
        r.push((format!("{cid}: fitted to the 640×360 box"), near(w, 656.0) && near(h, 376.0) && rep.get("overflowed") == Some(&json!(false))));
        let (fw, fh) = (fr[0].as_f64().unwrap_or(0.0), fr[1].as_f64().unwrap_or(0.0));
        r.push((format!("{cid}: the frame on the page is that size"), near(fw, num(&rep, "width", -99.0)) && near(fh, num(&rep, "height", -99.0))));
    }
    info.insert("tb_overflow".into(), pg.js(&format!("({OVER})('tb')")).await?);
    r.push(("tb: its document no longer overflows".into(), info["tb_overflow"] == json!([false, false])));
    let rep = fit(rig, &pg, "tx", json!({"type": "fit", "max_width": 400})).await;
    info.insert("tx_reply".into(), rep.clone());
    pg.settled().await?;
    info.insert("tx_overflow".into(), pg.js(&format!("({OVER})('tx')")).await?);
    r.push((
        "tx: the paragraph wraps at the max width, its height fitted".into(),
        rep.get("width").and_then(Value::as_f64) == Some(400.0) && num(&rep, "height", 0.0) > 120.0 && rep.get("overflowed") == Some(&json!(false)),
    ));
    r.push(("tx: nothing overflows at that size".into(), info["tx_overflow"] == json!([false, false])));
    // a fit's resize is the canvas's `move` (what `ctx.fit` sends): of no cell, refused
    let nope = rig.web_call("canvas_root", "canvas_root", json!({"type": "move", "id": "nope", "x": 0, "y": 0, "w": 100, "h": 100})).await?;
    info.insert("nope_reply".into(), nope.clone());
    r.push(("fit refuses what is not its cell".into(), nope.get("reason") == Some(&json!("not_found"))));
    // the canvas state holds it (a reload keeps it)
    let rects_now = std::sync::Mutex::new(Map::new());
    pg.until_fn(10.0, || async {
        let now = places(rig).await?;
        let ok = held(&now, info);
        *rects_now.lock().expect("lock") = now;
        Ok(ok)
    })
    .await?;
    let rects = rects_now.into_inner().expect("lock");
    info.insert("rects".into(), Value::Object(["sb", "tb", "tx"].iter().map(|k| ((*k).to_string(), rects.get(*k).cloned().unwrap_or(Value::Null))).collect()));
    r.push(("the layout holds the fitted rects".into(), held(&rects, info)));
    rig.close_page(pg).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        rig.panel("sb", "e78_sb", [100, 100, 200, 120], &renderer(BOX), VERBS, PROGRAM, &json!({})).await?;
        rig.panel("tb", "e78_tb", [100, 600, 200, 120], &renderer(BOX), VERBS, PROGRAM, &json!({})).await?;
        rig.panel("tx", "e78_tx", [900, 100, 200, 120], &renderer(&text()), VERBS, PROGRAM, &json!({})).await?;
        run(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info.clone()));
    println!("{}", serde_json::to_string_pretty(&info)?.chars().take(2000).collect::<String>());
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| k.as_str()).collect();
    let note = format!("{}/{} pass{}", r.len() - failed.len(), r.len(), if failed.is_empty() { String::new() } else { format!(" — failed: {}", failed.join("; ")) });
    Ok(rig.finish(failed.is_empty(), &note))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(PROGRAM.contains("web={\"fit\": fit, \"last\": fitted, \"fitted\": got}"));
        assert!(VERBS.contains("fit:") && VERBS.contains("fitted:"));
    }
}
