//! E158 sidebar_render — the sidebar view as drawn in the canvas's tree cell (#608, #698, #714).
//!
//! The tree cell is the sidebar agent placed under the canvas; its renderer draws in the frame
//! body's shadow root. The view's own expressions run with `document` bound to that root (a
//! small shim: its queries, its `body` = the renderer's `.view`, its `documentElement` = the
//! frame body, the shadow host), so every check reads what it read in the old view's frame.
//!
//! Part 8 (#714) drives two AI chats over a scripted model (the parity OpenAI chat stub, no GPU)
//! through the design's agent states on their real paths, and checks each chat row's badge in
//! the tree; each state's tree cell and row are screenshot next to the mock's "Agent state".

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::mocks::{newest_message, Mock, Plan, DONE};
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mcp::session::result_of;
use fantastic_e2e::probe::{knob, Ctx, Probe};
use fantastic_e2e::value::{b64_decode, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "sidebar_render", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

// the tree cell: the cell whose renderer draws the tree (the only cell on a fresh canvas)
const TREE: &str = "(()=>{const f=[...document.querySelectorAll('.agent-frame')].find(f=>f.querySelector('.frame-body')?.shadowRoot?.getElementById('tree')); return f ? f.dataset.id : null;})()";
// the frame body (the shadow host) of the tree cell, once its renderer has drawn
const TREE_BODY: &str = "[...document.querySelectorAll('.agent-frame .frame-body')].find(b=>b.shadowRoot&&b.shadowRoot.getElementById('tree'))";
// what the view's expressions see as `document`: the tree cell's shadow root R, its host B
const SHIM: &str = "{getElementById:i=>R.getElementById(i), querySelector:q=>R.querySelector(q), querySelectorAll:q=>R.querySelectorAll(q), createElement:t=>window.document.createElement(t), body:R.querySelector('.view')||R, documentElement:B, get activeElement(){return R.activeElement}}";

const ASK: &str = "<call name=\"send\"><routing><target_id>user</target_id></routing><payload><type>inquiry</type>\
<text>Which colour?</text><kind>single</kind><options><item>red</item><item>blue</item></options></payload></call>";
/// The two chats: A drives the states, B is the work A waits on.
const A: &str = "c714a";
const B: &str = "c714b";
/// A hands B a slow message and ends its answer (#795: `done`, B's answer wakes it), B thinking
fn handoff() -> String {
    format!("<call name=\"send\"><routing><target_id>{B}</target_id></routing><payload><type>send</type><text>S_SLOWB</text></payload></call><call name=\"done\"></call>")
}

/// The scripted model: the newest message's marker picks the answer.
fn responder(req: &Value) -> (String, Plan) {
    let last = newest_message(req);
    if last.starts_with("[reply to") {
        return (format!("noted {DONE}"), Plan::default());
    }
    if last.contains("S_SLOWB") {
        return (format!("slow b {DONE}"), Plan::stalled(8.0));
    }
    if last.contains("S_SLOW") {
        return (format!("slow {DONE}"), Plan::stalled(6.0));
    }
    if last.contains("S_WRITE") {
        return (format!("line one\nthe rest {DONE}"), Plan::stalled_mid(6.0));
    }
    // the link retry re-sends the same request: it dies again
    if last.contains("S_RETRY") {
        return ("a stream that dies".to_string(), Plan::cut());
    }
    // an empty answer is re-asked inside its pass (#795): it stays empty
    if last.contains("S_DEAD") || last.starts_with("[no call was dispatched]") {
        return ("".to_string(), Plan::default());
    }
    if last.contains("S_HANDOFF") {
        return (handoff().to_string(), Plan::default());
    }
    if last.contains("S_ASK") {
        return (ASK.to_string(), Plan::default());
    }
    (format!("ok {DONE}"), Plan::default())
}

/// A vllm chat on the stub. `transport_retries` 1: a dropped stream is retried once
/// (Working, retrying), then the call fails (Failed), so the badge stays to be looked at.
fn chat_record(cid: &str, stub_url: &str, can: &Value) -> Value {
    json!({"id": cid, "handler_module": "vllm_backend.tools", "endpoint": stub_url, "model": "stub",
           "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict",
           "transport_retries": 1, "can": can})
}

// every state a chat row has drawn, in order (a MutationObserver on the view's tree; kept on
// the frame body's dataset, not in the evaluation, which is new every time)
const WATCH_ROWS: &str = r##"(()=>{const t=document.getElementById('tree'); if(!t) return false; if(document.documentElement.dataset.seen!==undefined) return true;
document.documentElement.dataset.seen='[]';
const note=()=>{const seen=JSON.parse(document.documentElement.dataset.seen);
 for(const id of %s){const r=t.querySelector('[data-id="'+id+'"]'); if(!r) continue; const b=r.querySelector('.badge'), s=r.querySelector('.sub');
  const now=id+':'+(b?b.className.replace('badge','').trim():'none')+':'+(s?s.textContent:'');
  const last=seen.filter(x=>x.startsWith(id+':')).pop(); if(last!==now) seen.push(now);
  if(b&&b.classList.contains('stalled')&&document.documentElement.dataset.stall===undefined){const g=r.querySelector('.gl'), o=getComputedStyle(g,'::before'), p=document.createElement('i'); p.style.color='color-mix(in srgb,var(--fc-color-status-warn) 40%%,var(--fc-color-status-error))'; document.body.appendChild(p);
   document.documentElement.dataset.stall=JSON.stringify({gl:g.className, ol_img:o.backgroundImage, bg:getComputedStyle(b).backgroundColor, sub:s?getComputedStyle(s).color:null, stall:getComputedStyle(p).color}); p.remove();}}
 document.documentElement.dataset.seen=JSON.stringify(seen);};
new MutationObserver(note).observe(t,{childList:true,subtree:true,characterData:true,attributes:true}); note(); return true;})()"##;

// what a chat row draws now: its badge (class, glyph, colours), its word, the face's filter
const ROW_STATE: &str = r##"(()=>{const r=document.querySelector('#tree [data-id="%s"]'); if(!r) return null;
const b=r.querySelector('.gl .badge'), s=r.querySelector('.sub'), f=r.querySelector('.gl .face'), root=getComputedStyle(document.documentElement);
const cs=b?getComputedStyle(b):null; const col=e=>{const p=document.createElement('i'); p.style.color=e; document.body.appendChild(p); const c=getComputedStyle(p).color; p.remove(); return c;}; const tok=n=>col('var('+n+')');
const g=r.querySelector('.gl'), o=getComputedStyle(g,'::before');
return {kind: b?b.className.replace('badge','').trim():null, glyph: b?b.textContent:null, shown: !!cs && cs.display!=='none',
 bg: cs?cs.backgroundColor:null, fg: cs?cs.color:null, ring: cs?cs.boxShadow:null, border: cs?cs.borderTopColor+'|'+cs.borderRightColor:null, anim: cs?cs.animationName:null,
 sub: s?s.textContent:null, sub_fg: s?getComputedStyle(s).color:null, face: f?getComputedStyle(f).filter:null,
 gl: g.className, ol_bg: o.backgroundColor, ol_img: o.backgroundImage, ol_anim: o.animationName, ol_content: o.content, ol_inset: o.top + ' ' + o.left, ol_pad: o.paddingTop,
 tok: {warn: tok('--fc-color-status-warn'), warn_on: tok('--fc-color-status-warn-on'), error: tok('--fc-color-status-error'), ok: tok('--fc-color-status-ok'), ok_on: tok('--fc-color-status-ok-on'),
       subtle: tok('--fc-color-text-subtle'), accent: tok('--fc-color-accent-base'), accent_on: tok('--fc-color-accent-on'), raised: tok('--fc-color-surface-raised'),
       stall: col('color-mix(in srgb,var(--fc-color-status-warn) 40%%,var(--fc-color-status-error))')}};})()"##;

/// Python's `template % arg` for a template with one `%s` and `%%` for a literal percent.
fn fill(template: &str, arg: &str) -> String {
    template.replacen("%s", arg, 1).replace("%%", "%")
}

fn watch_rows() -> String {
    fill(WATCH_ROWS, &json!([A, B]).to_string())
}

fn row_state(id: &str) -> String {
    fill(ROW_STATE, id)
}

/// `expr` (JS; `document` is the view's: [`SHIM`] over the tree cell's shadow root) evaluated in
/// the page; null while the view has not drawn.
fn side_js(expr: &str) -> String {
    format!("(()=>{{const B={TREE_BODY}; if(!B) return null; const R=B.shadowRoot; return ((document)=>({{v:({expr})}}))({SHIM});}})()")
}

async fn side(pg: &Page, expr: &str) -> Result<Value> {
    let hit = pg.js(&side_js(expr)).await?;
    Ok(if hit.is_object() { hit["v"].clone() } else { Value::Null })
}

async fn side_true(pg: &Page, expr: &str) -> Result<bool> {
    Ok(truthy(&side(pg, expr).await?))
}

async fn until(pg: &Page, expr: &str, secs: f64) -> Result<bool> {
    for _ in 0..((secs * 5.0) as u64) {
        if side_true(pg, expr).await? {
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(false)
}

/// A real mouse click at the middle of `sel` (an element of the view). The view is in the page
/// (a shadow root, no frame of its own): its boxes are the page's, at the canvas's zoom already.
async fn click(pg: &Page, _tree: &str, sel: &str) -> Result<bool> {
    let sel_js = serde_json::to_string(sel)?;
    let bx = side(pg, &format!("(()=>{{const e=document.querySelector({sel_js}); if(!e) return null; const r=e.getBoundingClientRect(); return [r.x+r.width/2, r.y+r.height/2];}})()")).await?;
    if !truthy(&bx) {
        return Ok(false);
    }
    let (x, y) = (bx[0].as_f64().unwrap_or(0.0), bx[1].as_f64().unwrap_or(0.0));
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    pg.mouse("mousePressed", x, y, 1, 0).await?;
    pg.mouse("mouseReleased", x, y, 1, 0).await?;
    Ok(true)
}

/// What the screenshots need: where to write, the light skin, the mock.
struct Shots {
    dir: Option<PathBuf>,
    light: PathBuf,
    mock: PathBuf,
}

impl Shots {
    fn from_env(dir: &Path) -> Self {
        // the repo's src/tui is four levels above the test dir (src/tui/e2e/tests/canvas/<id>)
        let tui = dir.ancestors().nth(4).map(Path::to_path_buf).unwrap_or_default();
        Self {
            dir: knob("E158_SHOTS").map(PathBuf::from),
            light: tui.join("web").join("page").join("view_skins").join("light.css"),
            mock: PathBuf::from(knob("TEAM_MOCK").unwrap_or_else(|| "/Volumes/Warehouse/tmp/wf/s714/team/design/mock/states.html".to_string())),
        }
    }

    /// The tree cell, and the chat rows at 3x, as png files in E158_SHOTS (when set). `light`:
    /// the rows once more in the light view skin over the light page colour, for the mock's light
    /// cells (a picture only: the canvas mounts its views dark; the skin goes back after).
    async fn shot(&self, pg: &Page, tree: &str, name: &str, info: &mut Map<String, Value>, light: bool) -> Result<()> {
        let Some(dir) = &self.dir else { return Ok(()) };
        self.one(dir, pg, tree, name, info, true).await?;
        // the light view skin was a page file the thin client deleted: no light shots without it
        if light && self.light.is_file() {
            let css = std::fs::read_to_string(&self.light)?;
            side(pg, &"(()=>{const s=document.getElementById('fantastic-skin'); document.documentElement.dataset.dark=s.textContent; s.textContent=%s; document.body.style.background='var(--fc-color-page-bg)'; return true;})()".replacen("%s", &serde_json::to_string(&css)?, 1)).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            self.one(dir, pg, tree, &format!("{name}-light"), info, false).await?;
            side(pg, "(()=>{const s=document.getElementById('fantastic-skin'); s.textContent=document.documentElement.dataset.dark; document.body.style.background=''; return true;})()").await?;
        }
        Ok(())
    }

    async fn one(&self, dir: &Path, pg: &Page, tree: &str, name: &str, info: &mut Map<String, Value>, cell: bool) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        side(pg, &format!("(()=>{{document.querySelector('#tree [data-id=\"{A}\"]')?.scrollIntoView({{block:'center'}}); return true;}})()")).await?;
        tokio::time::sleep(Duration::from_millis(150)).await;
        let rows = side(
            pg,
            &format!(
                "(()=>{{const a=document.querySelector('#tree [data-id=\"{A}\"]'), b=document.querySelector('#tree [data-id=\"{B}\"]'); if(!a) return null; const ra=a.getBoundingClientRect(), rb=(b||a).getBoundingClientRect(); return [Math.min(ra.x,rb.x), Math.min(ra.y,rb.y), Math.max(ra.right,rb.right), Math.max(ra.bottom,rb.bottom)];}})()"
            ),
        )
        .await?;
        let mut out: Vec<String> = Vec::new();
        let bx = if cell { pg.rect(&format!(".agent-frame[data-id={tree}]")).await? } else { None };
        if let Some(b) = bx {
            let png = pg.cdp("Page.captureScreenshot", json!({"format": "png", "clip": {"x": b.x, "y": b.y, "width": b.w, "height": b.h, "scale": 1}})).await?;
            let p = dir.join(format!("tree-{name}.png"));
            std::fs::write(&p, b64_decode(png["data"].as_str().unwrap_or("")).unwrap_or_default())?;
            out.push(p.to_string_lossy().into_owned());
        }
        if truthy(&rows) {
            // the rows' boxes are the page's (the view is in the page's shadow root)
            let n = |i: usize| rows[i].as_f64().unwrap_or(0.0);
            let png = pg.cdp("Page.captureScreenshot", json!({"format": "png", "clip": {"x": n(0), "y": n(1), "width": n(2) - n(0), "height": n(3) - n(1), "scale": 3}})).await?;
            let p = dir.join(format!("rows-{name}.png"));
            std::fs::write(&p, b64_decode(png["data"].as_str().unwrap_or("")).unwrap_or_default())?;
            out.push(p.to_string_lossy().into_owned());
        }
        let shots = info.entry("shots").or_insert_with(|| json!([]));
        if let Some(a) = shots.as_array_mut() {
            a.extend(out.into_iter().map(Value::String));
        }
        Ok(())
    }

    /// The mock's "Agent state" section, light and dark, at 2x (when E158_SHOTS is set).
    async fn mock_shots(&self, pg: &Page, info: &mut Map<String, Value>) -> Result<()> {
        let Some(dir) = self.dir.as_ref().filter(|_| self.mock.exists()) else {
            info.insert("mock_shots".into(), json!(format!("skipped: no E158_SHOTS or no mock at {}", self.mock.display())));
            return Ok(());
        };
        let uri = format!("file://{}", std::fs::canonicalize(&self.mock)?.display());
        pg.cdp("Page.navigate", json!({"url": uri})).await?;
        pg.until("document.readyState==='complete' && [...document.images].every(i=>i.complete)", 15.0).await?;
        for (i, theme) in ["light", "dark"].iter().enumerate() {
            let bx = pg.js(&format!("(()=>{{const g=[...document.querySelector('section').querySelectorAll(':scope > div[data-theme]')][{i}]; const r=g.getBoundingClientRect(); return {{x:r.x+scrollX,y:r.y+scrollY,w:r.width,h:r.height}};}})()")).await?;
            if !truthy(&bx) {
                continue;
            }
            let png = pg
                .cdp("Page.captureScreenshot", json!({"format": "png", "captureBeyondViewport": true, "clip": {"x": bx["x"], "y": bx["y"], "width": bx["w"], "height": bx["h"], "scale": 2}}))
                .await?;
            let p = dir.join(format!("mock-agent-state-{theme}.png"));
            std::fs::write(&p, b64_decode(png["data"].as_str().unwrap_or("")).unwrap_or_default())?;
            let shots = info.entry("shots").or_insert_with(|| json!([]));
            if let Some(a) = shots.as_array_mut() {
                a.push(json!(p.to_string_lossy()));
            }
        }
        Ok(())
    }
}

fn starts(v: &Value, p: &str) -> bool {
    v.as_str().is_some_and(|s| s.starts_with(p))
}

fn words(v: &Value) -> Vec<&str> {
    v.as_str().unwrap_or("").split_whitespace().collect()
}

/// The outline round the tile: a plain 1.5px ring 3px outside it, in the state's colour.
fn ringed(x: &Value, colour: &str) -> bool {
    truthy(x) && {
        let gl = words(&x["gl"]);
        gl.contains(&"ol")
            && !gl.contains(&"ray")
            && !gl.contains(&"dash")
            && x["ol_bg"] == x["tok"][colour]
            && x["ol_img"] == "none"
            && x["ol_inset"] == "-3px -3px"
            && x["ol_pad"] == "1.5px"
    }
}

fn look(x: &Value, kind: &str, glyph: &str, bg: &str, fg: &str, sub: &str) -> bool {
    truthy(x)
        && x["kind"] == kind
        && x["glyph"] == glyph
        && truthy(&x["shown"])
        && x["bg"] == x["tok"][bg]
        && x["fg"] == x["tok"][fg]
        && x["sub"] == sub
        && x["ring"].as_str().is_some_and(|r| x["tok"]["raised"].as_str().is_some_and(|t| r.starts_with(t)))
        && x["face"] == "none"
        && ringed(x, bg)
}

/// The spawned call's answer, or the error that ended it.
async fn joined(h: tokio::task::JoinHandle<Result<Value>>) -> Value {
    match h.await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => json!({"error": e.to_string()}),
        Err(e) => json!({"error": e.to_string()}),
    }
}

/// A `send` to A in the background, an operator call (`state`: the project's `.fantastic`).
fn spawn_send(state: &Path, text: &str) -> tokio::task::JoinHandle<Result<Value>> {
    let payload = json!({"type": "send", "text": text});
    let state = state.to_path_buf();
    tokio::spawn(async move { Ok(result_of(&state, A, payload, 60.0).await) })
}

/// Whether `got` holds `marks` in order (a subsequence).
fn in_order(got: &[String], marks: &[&str]) -> bool {
    let mut i = 0;
    for g in got {
        if i < marks.len() && g == marks[i] {
            i += 1;
        }
    }
    i == marks.len()
}

struct Part8<'a> {
    pg: &'a Page,
    tree: &'a str,
    shots: &'a Shots,
}

impl Part8<'_> {
    async fn seen(&self) -> Result<Vec<String>> {
        let v = side(self.pg, "document.documentElement.dataset.seen").await?;
        let list: Vec<String> = serde_json::from_str(v.as_str().filter(|s| !s.is_empty()).unwrap_or("[]")).unwrap_or_default();
        Ok(list)
    }

    /// Until A's drawn states, after the first `after`, hold `marks` in order (kind:word).
    async fn ends(&self, after: usize, marks: &[&str], secs: f64) -> Result<bool> {
        for _ in 0..((secs * 5.0) as u64) {
            let got: Vec<String> = self.seen().await?.iter().skip(after).filter(|x| x.starts_with(&format!("{A}:"))).map(|x| x.split_once(':').map_or(String::new(), |p| p.1.to_string())).collect();
            if in_order(&got, marks) {
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Ok(false)
    }

    async fn now(&self, key: &str, info: &mut Map<String, Value>) -> Result<Value> {
        let x = side(self.pg, &row_state(A)).await?;
        info.insert(key.to_string(), x.clone());
        Ok(x)
    }

    async fn state(&self, expr: &str, secs: f64) -> Result<bool> {
        let row = format!("#tree [data-id=\"{A}\"]");
        until(self.pg, &format!("(()=>{{const r=document.querySelector('{row}'); if(!r) return false; const b=r.querySelector('.gl .badge'), s=r.querySelector('.sub'); return {expr};}})()"), secs).await
    }

    async fn shot(&self, name: &str, info: &mut Map<String, Value>, light: bool) -> Result<()> {
        self.shots.shot(self.pg, self.tree, name, info, light).await
    }
}

/// Part 8 (#714): the design's agent states on two scripted chats, each drawn as its badge.
async fn states(rig: &mut Rig, pg: &Page, stub_url: &str, tree: &str, shots: &Shots, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let state = rig.state();
    let p8 = Part8 { pg, tree, shots };
    side(pg, "(()=>{const i=document.getElementById('filter'); i.value=''; i.dispatchEvent(new Event('input')); return true})()").await?;
    for sw in ["#full", "#sw"] {
        if side(pg, &format!("document.querySelector('{sw}')?.getAttribute('aria-checked')")).await? == "true" {
            click(pg, tree, sw).await?;
        }
    }
    // the chats, made as the canvas makes every AI (its `create`, the page's web_call); A may hand B work
    let asks = json!({"call": ["inquiry", "inquiries", "answer_inquiry"]});
    let made = vec![
        rig.web_call("canvas_root", "canvas_root", json!({"type": "create", "record": chat_record(B, stub_url, &json!({"user": asks}))})).await?,
        rig.web_call("canvas_root", "canvas_root", json!({"type": "create", "record": chat_record(A, stub_url, &json!({"user": asks, B: {"call": ["send"]}}))})).await?,
    ];
    info.insert("made".into(), json!(made));
    let row = format!("#tree [data-id=\"{A}\"]");
    r.set(
        "8a the two chats are rows of the tree, at rest: no badge, no word",
        until(
            pg,
            &format!("!!document.querySelector('{row}') && !!document.querySelector('#tree [data-id=\"{B}\"]') && getComputedStyle(document.querySelector('{row} .badge')).display==='none' && !document.querySelector('{row} .sub') && !document.querySelector('{row} .gl').classList.contains('ol') && getComputedStyle(document.querySelector('{row} .gl'),'::before').content==='none'"),
            30.0,
        )
        .await?,
    );
    side(pg, &watch_rows()).await?;
    p8.shot("0-idle", info, false).await?;

    // Working: thinking while the model has not answered; a second message meanwhile is stored
    // and read by the next pass
    let slow = spawn_send(&state, "S_SLOW");
    r.set("8b Working: the spinner, the word thinking", p8.state("!!b && b.classList.contains('active') && s && s.textContent==='thinking'", 20.0).await?);
    let x = p8.now("thinking", info).await?;
    r.set(
        "8b2 the spinner is the accent ring that spins (no glyph)",
        truthy(&x)
            && x["glyph"] == ""
            && x["anim"] == "spin"
            && x["border"].as_str().zip(x["tok"]["accent"].as_str()).is_some_and(|(b, a)| b.ends_with(a))
            && x["ring"].as_str().zip(x["tok"]["raised"].as_str()).is_some_and(|(b, a)| b.starts_with(a)),
    );
    let gl = words(&x["gl"]);
    r.set(
        "8b3 Working's outline: a ray running round the tile (accent over the faint line)",
        truthy(&x)
            && gl.len() >= 2
            && gl[gl.len() - 2..] == ["ol", "ray"]
            && x["ol_anim"] == "ray"
            && starts(&x["ol_img"], "conic-gradient")
            && x["ol_img"].as_str().zip(x["tok"]["accent"].as_str()).is_some_and(|(i, a)| i.contains(a)),
    );
    p8.shot("1-working-thinking", info, true).await?;
    let second = spawn_send(&state, "S_AGAIN");
    r.set("8c Working: a message sent while a pass runs leaves the tile Working (read by the next pass)", p8.state("!!b && b.classList.contains('active')", 20.0).await?);
    p8.shot("2-working-again", info, false).await?;
    info.insert("slow".into(), joined(slow).await);
    info.insert("again".into(), joined(second).await);

    // Done: a call that completed keeps the check until the next call
    r.set("8d Done: a call that completed, the check on ok", p8.ends(0, &["active:thinking", "done:done"], 30.0).await?);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let x = p8.now("done", info).await?;
    r.set("8d2 kept after the call: the check on ok, the word done", look(&x, "done", "\u{2713}", "ok", "ok_on", "done"));
    p8.shot("3-done", info, true).await?;

    // Working: writing while the answer streams
    let n = p8.seen().await?.len();
    let write = spawn_send(&state, "S_WRITE");
    r.set("8e Working: the spinner, the word writing (the answer streams)", p8.state("!!b && b.classList.contains('active') && s && s.textContent==='writing'", 20.0).await?);
    p8.shot("4-working-writing", info, false).await?;
    info.insert("write".into(), joined(write).await);
    p8.ends(n, &["active:writing", "done:done"], 30.0).await?;

    // Working: retrying after a stream that died; then Failed when the retry dies too
    let n = p8.seen().await?.len();
    let retry = spawn_send(&state, "S_RETRY");
    r.set("8f Working: the spinner, the word retrying (a dropped stream)", p8.state("!!b && b.classList.contains('active') && s && s.textContent==='retrying'", 20.0).await?);
    p8.shot("5-working-retrying", info, false).await?;
    // the link retry dies too: the call fails, and nothing re-runs it (#795)
    r.set("8g Failed: the retry died too, the cross on error", p8.ends(n, &["active:retrying", "failed:failed"], 45.0).await?);
    info.insert("retry".into(), joined(retry).await);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let x = p8.now("failed", info).await?;
    r.set("8g2 kept after the call: the cross on error, the word failed", look(&x, "failed", "\u{d7}", "error", "accent_on", "failed"));
    p8.shot("6-failed", info, true).await?;

    // An empty answer is no call: re-asked inside its pass (Working, retrying), then the
    // harness stops the pass (Failed, #795)
    let n = p8.seen().await?.len();
    let dead = spawn_send(&state, "S_DEAD");
    r.set(
        "8h an empty answer is re-asked (Working, retrying), then the pass is stopped (Failed)",
        p8.ends(n, &["active:thinking", "active:retrying", "failed:failed"], 30.0).await?,
    );
    info.insert("dead".into(), joined(dead).await);

    // A hands B a slow message and ends its answer with `done` (#795): B thinks meanwhile,
    // A's own call has ended (Done); B's answer wakes A: Working, then Done
    let n = p8.seen().await?.len();
    let wait = spawn_send(&state, "S_HANDOFF");
    r.set("8i the chat it handed work to is Working, thinking", until(pg, &format!("document.querySelector('#tree [data-id=\"{B}\"] .sub')?.textContent==='thinking'"), 20.0).await?);
    p8.shot("7-b-thinking", info, false).await?;
    info.insert("handoff".into(), joined(wait).await);
    r.set("8i2 A ended its answer (Done), then B's answer woke it: Working, then Done", p8.ends(n, &["done:done", "active:thinking", "done:done"], 30.0).await?);

    // Asks you: the chat's question to the person; the answer takes the badge away
    let n = p8.seen().await?.len();
    let ask = spawn_send(&state, "S_ASK");
    r.set("8j Asks you: the ? on warn, the word asks you", p8.state("!!b && b.classList.contains('ask')", 30.0).await?);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let x = p8.now("ask", info).await?;
    r.set("8j2 drawn as the design: ? on warn", look(&x, "ask", "?", "warn", "warn_on", "asks you"));
    p8.shot("8-asks-you", info, true).await?;
    let inq = rig.op("user", json!({"type": "inquiries"})).await["inquiries"].as_array().cloned().unwrap_or_default();
    info.insert("inquiries".into(), json!(inq));
    let mine: Vec<&Value> = inq.iter().filter(|q| q["asker"] == A).collect();
    if let Some(q) = mine.first() {
        info.insert("answered".into(), rig.op("user", json!({"type": "answer_inquiry", "re": q["re"], "answer": "red"})).await);
    }
    r.set("8j3 the answer takes the ? away", p8.state("!b || !b.classList.contains('ask')", 30.0).await?);
    info.insert("ask".into(), joined(ask).await);
    r.set("8j4 the answer wakes it: Done", p8.ends(n, &["ask:asks you", "done:done"], 30.0).await?);

    // Paused: the pause verb; the face greyed. Resume with nothing held: at rest, no badge
    info.insert("pause".into(), rig.op(A, json!({"type": "pause"})).await);
    r.set("8k Paused: II on muted", p8.state("!!b && b.classList.contains('paused')", 20.0).await?);
    let x = p8.now("paused", info).await?;
    let face = x["face"].as_str().unwrap_or("");
    r.set(
        "8k2 drawn as the design: II on muted, the face greyed",
        truthy(&x)
            && x["kind"] == "paused"
            && x["glyph"] == "II"
            && x["bg"] == x["tok"]["subtle"]
            && x["fg"] == x["tok"]["accent_on"]
            && x["sub"] == "paused"
            && face.contains("grayscale(1)")
            && face.contains("opacity(0.6)")
            && ringed(&x, "subtle"),
    );
    p8.shot("9-paused", info, true).await?;

    // Paused after a restart: the host stops and starts again; the sidebar boots before the
    // chats, so A's own `paused` at its boot (its store says paused) is drawn again
    pg.cdp("Page.navigate", json!({"url": "about:blank"})).await?;
    rig.stop().await;
    rig.start().await?;
    pg.open(&rig.url).await?;
    r.set("8k3 after a restart the view draws again", until(pg, &format!("!!document.querySelector('{row}')"), 40.0).await?);
    side(pg, &watch_rows()).await?;
    r.set("8k4 after a restart: still II on muted, the word paused", p8.state("!!b && b.classList.contains('paused') && s && s.textContent==='paused'", 20.0).await?);
    let x = p8.now("paused_after_restart", info).await?;
    r.set(
        "8k5 drawn as before the restart: II on muted, the face greyed",
        truthy(&x)
            && x["kind"] == "paused"
            && x["glyph"] == "II"
            && x["bg"] == x["tok"]["subtle"]
            && x["sub"] == "paused"
            && x["face"].as_str().unwrap_or("").contains("grayscale(1)")
            && ringed(&x, "subtle"),
    );
    p8.shot("11-paused-after-restart", info, false).await?;
    info.insert("resume".into(), rig.op(A, json!({"type": "resume"})).await);
    r.set(
        "8l resume with nothing held: at rest, no badge, no word, the face in colour",
        p8.state("(!b || getComputedStyle(b).display==='none') && !s && getComputedStyle(r.querySelector('.gl .face')).filter==='none' && !r.querySelector('.gl').classList.contains('ol')", 20.0).await?,
    );
    p8.shot("10-resumed-idle", info, false).await?;
    let seen = side(pg, "document.documentElement.dataset.seen").await?;
    let list: Value = serde_json::from_str(seen.as_str().filter(|s| !s.is_empty()).unwrap_or("[]")).unwrap_or_else(|_| json!([]));
    info.insert("seen".into(), list);
    Ok(())
}

async fn drive(rig: &mut Rig, pg: &Page, stub_url: &str, shots: &Shots, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let a = pg.until(&format!("!!({TREE_BODY})"), 30.0).await? && until(pg, "!!document.querySelector('.rail .k')", 40.0).await?;
    r.set("1a the tree cell is drawn on the fresh canvas and the view has drawn in it", a);
    let tree_cell = pg.js(TREE).await?;
    info.insert("tree_cell".into(), tree_cell.clone());
    let tree = tree_cell.as_str().unwrap_or("").to_string();
    let cell_ok = truthy(&tree_cell)
        && pg
            .js(&format!(
                "(()=>{{const f=document.querySelector('.agent-frame[data-id={tree}]'); const c=document.getElementById('canvas').getBoundingClientRect(); const r=f.getBoundingClientRect(); return !f.classList.contains('full') && r.left - c.left < 200 && r.width < c.width / 2;}})()"
            ))
            .await?
            == json!(true);
    r.set("1a2 it is a cell like any other: at the canvas's left, not full screen", cell_ok);
    let parts = side(
        pg,
        "({strip: !!document.querySelector('nav[aria-label=Kernels] .k.here'),head: !!document.querySelector('.head h1'),agents: !!document.querySelector('nav[aria-label=Agents] #tree[role=tree]'),filter: !!document.querySelector('input[aria-label=\"Filter agents and files\"]'),files_switch: document.querySelector('button[role=switch][aria-label=\"Show files in the tree\"]')?.getAttribute('aria-checked'),waiting_hidden: document.getElementById('wait').hidden === true})",
    )
    .await?;
    info.insert("parts".into(), parts.clone());
    r.set(
        "1b kernel strip, header, Agents nav, filter, Files switch (off)",
        truthy(&parts) && truthy(&parts["strip"]) && truthy(&parts["head"]) && truthy(&parts["agents"]) && truthy(&parts["filter"]) && parts["files_switch"] == "false",
    );
    r.set("1c the Waiting for you box is hidden while nothing asks", truthy(&parts) && truthy(&parts["waiting_hidden"]));

    // the tree opens compact (AI agents under the root, the rest in the tools group); Full shows the whole kernel tree
    r.set("1d the tree opens compact (the Full switch off)", side(pg, "document.querySelector('#full')?.getAttribute('aria-checked') === 'false'").await? == json!(true));
    let e = click(pg, &tree, "#full").await? && until(pg, "!!document.querySelector('#tree [data-id=files]') && !!document.querySelector('#tree [data-id=user]')", 20.0).await?;
    r.set("1e the Full switch on", e);
    let rows = side(pg, "[...document.querySelectorAll('#tree [role=treeitem]')].map(e => ({id: e.dataset.id || null, path: e.dataset.path || null, pad: e.style.paddingLeft}))").await?;
    info.insert("rows".into(), rows.clone());
    let list = rows.as_array().cloned().unwrap_or_default();
    let ids: Vec<&str> = list.iter().filter_map(|x| x["id"].as_str()).collect();
    r.set(
        "2a agent rows are drawn: the root first (depth 0), then user and files",
        !list.is_empty() && list[0]["pad"] == "0px" && ids.contains(&"user") && ids.contains(&"files"),
    );
    r.set("2b no file row while the switch is off", !list.is_empty() && !list.iter().any(|x| truthy(&x["path"])));

    r.set("3a the Files switch on", click(pg, &tree, "#sw").await?);
    r.set("3b the project's files are rows inside the tree", until(pg, "!!document.querySelector('#tree [data-path=\"docs\"]') && !!document.querySelector('#tree [data-path=\"notes.txt\"]')", 30.0).await?);
    let below = side(pg, "(()=>{const f=document.querySelector('#tree [data-id=files]'), d=document.querySelector('#tree [data-path=\"docs\"]'); return !!f && !!d && parseFloat(d.style.paddingLeft) === parseFloat(f.style.paddingLeft) + 14 && !!(f.compareDocumentPosition(d) & Node.DOCUMENT_POSITION_FOLLOWING)})()").await?;
    r.set("3c they sit one level under the files agent", truthy(&below));
    let d = click(pg, &tree, "#tree [data-path=\"docs\"] .tw").await? && until(pg, "!!document.querySelector('#tree [data-path=\"docs/a.md\"]')", 20.0).await?;
    r.set("3d a folder opens in place", d);

    let count = "document.querySelectorAll('.agent-frame').length";
    let before = pg.js(count).await?.as_i64().unwrap_or(0);
    r.set("4a a click on the user agent row", click(pg, &tree, "#tree [data-id=user] .main").await?);
    r.set("4b opens its view: a cell is drawn", pg.until(&format!("{count} > {before}"), 20.0).await?);
    r.set("4b2 as a cell, not full screen", pg.js("!document.querySelector('#canvas.full-view')").await? == json!(true));
    r.set("4c and the row is selected", until(pg, "document.querySelector('#tree [data-id=user]')?.classList.contains('sel')", 10.0).await?);

    pg.open(&rig.url).await?;
    r.set("5a after a reload the view draws again", until(pg, "!!document.querySelector('.rail .k')", 40.0).await?);
    r.set("5b2 and the Full switch still on", until(pg, "document.querySelector('#full')?.getAttribute('aria-checked') === 'true'", 20.0).await?);
    r.set("5b with the Files switch still on", until(pg, "document.querySelector('#sw')?.getAttribute('aria-checked') === 'true'", 20.0).await?);
    r.set("5c and the folder still open", until(pg, "!!document.querySelector('#tree [data-path=\"docs/a.md\"]')", 30.0).await?);

    let before = pg.js(count).await?.as_i64().unwrap_or(0);
    let drag = side(pg, "(()=>{const w=document.querySelector('#tree [data-path=\"docs/a.md\"]'); if(!w||!w.draggable) return false; w.dispatchEvent(new DragEvent('dragend',{bubbles:true,clientX:window.innerWidth+200,clientY:40})); return true})()").await?;
    r.set("5d a file row dragged out of the panel", drag == json!(true));
    r.set("5e opens it on the canvas: a cell is drawn", pg.until(&format!("{count} > {before}"), 20.0).await?);

    let f = side(pg, "(()=>{const i=document.getElementById('filter'); i.value='a.md'; i.dispatchEvent(new Event('input')); return true})()").await?;
    r.set("6a the filter narrows the tree", f == json!(true));
    r.set("6b to the match and the rows above it", until(pg, "(()=>{const t=[...document.querySelectorAll('#tree [role=treeitem]')]; return t.length >= 2 && t.length < 12 && !!document.querySelector('#tree [data-path=\"docs/a.md\"]') && !document.querySelector('#tree [data-path=\"notes.txt\"]')})()", 10.0).await?);

    states(rig, pg, stub_url, &tree, shots, r, info).await?;

    let errs = page_errors(&pg.logs());
    r.set("7 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    shots.mock_shots(pg, info).await?;
    Ok(())
}

async fn run(rig: &mut Rig, stub_url: &str, shots: &Shots, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    std::fs::create_dir(rig.proj.join("docs"))?;
    std::fs::write(rig.proj.join("docs").join("a.md"), "# a\n")?;
    std::fs::write(rig.proj.join("notes.txt"), "notes\n")?;
    rig.init(&[], &[], true).await?;
    // the sidebar sees only the canvas: the project's `files` agent is placed inside it
    rig.adopt(&["files"]).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    let res = drive(rig, &rp, stub_url, shots, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    let stub = Mock::vllm("stub").await?;
    stub.set_script(responder);
    let stub_url = stub.url();
    rig.make_home(None, "plug")?;
    let shots = Shots::from_env(&ctx.dir);
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &stub_url, &shots, &mut r, &mut info).await;
    rig.stop().await;
    stub.write_requests(&rig.art.join("stub").join("stub"))?;
    stub.stop();
    res?;
    Ok(r.finish(&mut rig, info, 12000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(text: &str) -> (String, Plan) {
        responder(&json!({"messages": [{"content": text}]}))
    }

    #[test]
    fn the_marker_picks_the_answer() {
        assert_eq!(pick("S_SLOW").1, Plan::stalled(6.0));
        assert_eq!(pick("S_SLOWB").1, Plan::stalled(8.0));
        assert_eq!(pick("S_WRITE").1, Plan::stalled_mid(6.0));
        assert!(pick("S_RETRY").1.cut);
        assert_eq!(pick("S_DEAD").0, "");
        assert_eq!(pick("[no call was dispatched]\nx").0, "");
        assert_eq!(pick("[reply to 1]").0, format!("noted {DONE}"));
        assert!(pick("S_HANDOFF").0.contains(B) && pick("S_HANDOFF").0.contains("S_SLOWB"));
        assert_eq!(pick("S_ASK").0, ASK);
        assert_eq!(pick("anything").0, format!("ok {DONE}"));
    }

    #[test]
    fn a_template_fills_one_slot_and_unescapes_percents() {
        assert_eq!(fill("a %s 40%% b", "x"), "a x 40% b");
        assert!(watch_rows().contains("[\"c714a\",\"c714b\"]") && !watch_rows().contains("%%") && watch_rows().contains("40%,var"));
        assert!(row_state(A).contains("data-id=\"c714a\"") && !row_state(A).contains("%s"));
    }

    #[test]
    fn the_view_reads_its_shadow_root_as_its_document() {
        let js = side_js("document.getElementById('tree')");
        assert!(js.contains("const R=B.shadowRoot;"));
        assert!(js.contains("((document)=>({v:(document.getElementById('tree'))}))({getElementById:i=>R.getElementById(i)"));
        assert!(TREE.contains("shadowRoot?.getElementById('tree')"));
    }

    #[test]
    fn states_are_a_subsequence() {
        let got: Vec<String> = ["active:thinking", "done:done", "active:thinking", "done:done"].iter().map(|s| (*s).to_string()).collect();
        assert!(in_order(&got, &["done:done", "active:thinking", "done:done"]));
        assert!(!in_order(&got, &["done:done", "failed:failed"]));
    }

    #[test]
    fn a_look_wants_every_part_of_the_design() {
        let x = json!({"kind": "done", "glyph": "\u{2713}", "shown": true, "bg": "rgb(1)", "fg": "rgb(2)", "sub": "done",
            "ring": "rgb(9) 0px 0px 0px 2px", "face": "none", "gl": "gl ol", "ol_bg": "rgb(1)", "ol_img": "none", "ol_inset": "-3px -3px", "ol_pad": "1.5px",
            "tok": {"ok": "rgb(1)", "ok_on": "rgb(2)", "raised": "rgb(9)"}});
        assert!(look(&x, "done", "\u{2713}", "ok", "ok_on", "done"));
        assert!(!look(&x, "failed", "\u{2713}", "ok", "ok_on", "done"));
        assert!(!ringed(&json!({"gl": "gl ol ray"}), "ok"));
    }
}
