//! E88 terminal_renderer — the terminals' renderer per webview (phase 7, #52): see README.
//!
//! Why whole product: four streaming terminals run in real Chrome and real WebKitGTK webviews, and each renderer's keystroke latency and its choice by user agent are measured.
//!
//! Four streaming terminals (E65's `seeds(4)` and ticker). The Chrome lane (every OS)
//! checks that auto is WebGL, that the view's `terminal_renderer` switches the terminals
//! live and persists, that the shell's flag picks DOM, and measures keystroke -> render
//! latency per renderer. The WebKitGTK lane (Linux only, and required there) opens the
//! same canvas in a real WebKitGTK webview, where auto is DOM by the user agent, and
//! measures it again.
//!
//! lane runs through WebKitWebDriver (`fantastic_e2e::webdriver`); the README says what
//! that changes.

use fantastic_e2e::browser::rig::{py_typed, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{knob, Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "terminal_renderer", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const N: usize = 4;
const ROUNDS: usize = 8;
const GAP_S: f64 = 0.15;
const UNANSWERED_MS: f64 = 5000.0;
const CANVAS: &str = "canvas_root";
const SHELL: &str = r#"window.__FANTASTIC_SHELL__ = Object.freeze({name: "probe", os: "linux", webview: "webkitgtk", backdrop: "web"});"#;
// E65's stream: a timestamp every 200 ms (~5 lines/s), in any shell — and it READS its
// input: a Windows console echoes typed keys only to a program reading them (a unix tty
// echoes them regardless)
const TICKER: &str = "import sys, threading, time\n\
threading.Thread(target=lambda: [None for _ in sys.stdin], daemon=True).start()\n\
while True:\n    print(f'{time.time():.6f}', flush=True)\n    time.sleep(0.2)\n";

/// E65's `seeds`: n terminals, each its own exec agent (the frame's id), placed under the
/// canvas at `[x, y, w, h]`.
fn seeds(n: usize) -> Vec<(Value, [i64; 4])> {
    let cols = (((n as f64).sqrt() + 0.999) as usize).max(1);
    (0..n)
        .map(|i| {
            let rec = json!({"id": format!("cell_load{i:04}"), "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login"});
            (rec, [20 + (i % cols) as i64 * 250, 20 + (i / cols) as i64 * 170, 240, 160])
        })
        .collect()
}

const FRAMES: &str = "[...document.querySelectorAll('.agent-frame')].filter(f=>f.querySelector('.frame-body')?.xterm)";
// a terminal's ON-SCREEN text, from xterm's own buffer (either renderer)
const TEXT: &str = r#"((f)=>{const t=f&&f.querySelector('.frame-body')?.xterm; if(!t) return ''; const b=t.buffer.active; let s='';
  for(let i=0;i<t.rows;i++){const l=b.getLine(b.viewportY+i); if(l) s+=l.translateToString(true)+'\n';} return s;})"#;
const RENDERERS_TAIL: &str = ".map(f=>f.querySelector('.frame-body').dataset.renderer ?? null)";
const WEBGL_RENDERS: &str = "((globalThis.__fantasticWebgl||{}).renders||0)";
// the measurement, installed by one evaluation and polled: per marker, the first render
// that shows its echo (`__ren[mk]`) and that render presented, two animation frames later
// (`__lat[mk]`)
const MEASURE: &str = r#"(()=>{
window.__lat = window.__lat || {};
window.__ren = window.__ren || {};
window.__measure = (cid, mk) => {
  const f = document.querySelector(`.agent-frame[data-id="${cid}"]`), t = f?.querySelector('.frame-body')?.xterm;
  if (!t) return false;
  const shows = () => { const b = t.buffer.active; for (let i = 0; i < t.rows; i++) { const l = b.getLine(b.viewportY + i); if (l && l.translateToString(true).includes(mk)) return true; } return false; };
  const t0 = performance.now();
  const d = t.onRender(() => { if (!shows()) return; d.dispose(); window.__ren[mk] = performance.now() - t0;
    requestAnimationFrame(() => requestAnimationFrame(() => { window.__lat[mk] = performance.now() - t0; })); });
  t.input(': ' + mk + '\r', true);   // the keystrokes, as typed (xterm's onData), in both browsers alike
  return true;
};
return true;
})()"#;
const FPS: &str = "new Promise(res=>{let n=0;const t=performance.now();const f=()=>{n++; if(performance.now()-t<1000) requestAnimationFrame(f); else res(n)}; requestAnimationFrame(f)})";

fn up() -> String {
    format!("{FRAMES}.length === {N} && {FRAMES}.every(f=>({TEXT})(f).trim().length>0)")
}

fn renderers() -> String {
    format!("{FRAMES}{RENDERERS_TAIL}")
}

fn on(mode: &str) -> String {
    format!("{FRAMES}.length === {N} && {FRAMES}.every(f=>f.querySelector('.frame-body').dataset.renderer === {})", json!(mode))
}

// DOM, completely: no live addon, and xterm's own rows hold the text
fn dom_complete() -> String {
    format!(
        "{} && {FRAMES}.every(f=>{{const b=f.querySelector('.frame-body'); return b.webgl === undefined && (b.shadowRoot?.querySelector('.xterm-rows')?.textContent ?? '').trim().length > 0}})",
        on("dom")
    )
}

// per frame, what DOM_COMPLETE looks at (a failure's evidence)
fn dom_detail() -> String {
    format!(
        "{FRAMES}.map(f=>{{const b=f.querySelector('.frame-body'); return {{renderer: b.dataset.renderer ?? null, webgl: b.webgl !== undefined, rows: (b.shadowRoot?.querySelector('.xterm-rows')?.textContent ?? '').trim().length, canvases: b.shadowRoot?.querySelectorAll('.xterm-screen canvas').length ?? 0}}}})"
    )
}

/// The page the measurement runs on: the CDP page of the Chrome lane, or the WebKitGTK
/// window of the other. One enum, so one measurement serves both.
enum Lane<'a> {
    Chrome(&'a Page),
    Gtk(&'a mut WebKitGtk),
}

impl Lane<'_> {
    async fn js(&self, expr: &str) -> Result<Value> {
        match self {
            Lane::Chrome(p) => p.js(expr).await,
            Lane::Gtk(w) => w.js(expr).await,
        }
    }

    async fn until(&mut self, expr: &str, timeout: f64) -> Result<bool> {
        match self {
            Lane::Chrome(p) => p.until(expr, timeout).await,
            Lane::Gtk(w) => w.until(expr, timeout).await,
        }
    }
}

fn step(t0: Instant, what: &str) {
    eprintln!("E88 +{:.0}s {what}", t0.elapsed().as_secs_f64());
}

/// A float rounded to an int, ties to even.
fn rnd(x: f64) -> i64 {
    x.round_ties_even() as i64
}

fn median(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

/// `{p50, p95, max}` of the samples: `v[int(len * 0.95) - 1]`, the last when that is -1.
fn stats(v: &[f64]) -> Value {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let idx = ((s.len() as f64 * 0.95) as isize - 1).rem_euclid(s.len() as isize) as usize;
    json!({"p50": rnd(median(&s)), "p95": rnd(s[idx]), "max": rnd(s[s.len() - 1])})
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

/// ROUNDS x the terminals, GAP_S apart: each sample's keystroke -> the first render that
/// shows its echo (`render`), and -> that render presented, two frames later
/// (p50/p95/max). One unanswered after UNANSWERED_MS counts as that. And one 1 s
/// frame-rate sample.
async fn measure(page: &mut Lane<'_>, cids: &[String]) -> Result<Value> {
    page.js(MEASURE).await?;
    let mut sent: Vec<(String, Instant)> = Vec::new();
    for _ in 0..ROUNDS {
        for cid in cids {
            let mk = format!("MK{}", token_hex(3));
            if !truthy(&page.js(&format!("window.__measure({}, {})", json!(cid), json!(mk))).await?) {
                return Err(format!("no terminal {cid} to measure").into());
            }
            sent.push((mk, Instant::now()));
            // NO EVENT: GAP_S is the pacing of the samples (the subject: latency under a steady keystroke rate)
            tokio::time::sleep(Duration::from_secs_f64(GAP_S)).await;
        }
    }
    let mut got: Map<String, Value> = Map::new();
    while got.len() < sent.len() {
        let seen = page.js("[window.__ren, window.__lat]").await?;
        let (ren, lat) = (&seen[0], &seen[1]);
        for (mk, at) in &sent {
            if got.contains_key(mk) {
                continue;
            }
            if lat.get(mk).is_some_and(|v| !v.is_null()) {
                got.insert(mk.clone(), json!([num(&ren[mk.as_str()]), num(&lat[mk.as_str()])]));
            } else if at.elapsed().as_secs_f64() > UNANSWERED_MS / 1000.0 {
                got.insert(mk.clone(), json!([UNANSWERED_MS, UNANSWERED_MS]));
            }
        }
        // NO EVENT: an unanswered marker is a CLOCK (UNANSWERED_MS) by definition; the poll reads two maps the page fills
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let presented: Vec<f64> = sent.iter().map(|(mk, _)| num(&got[mk][1])).collect();
    let rendered: Vec<f64> = sent.iter().map(|(mk, _)| num(&got[mk][0])).collect();
    let fps = page.js(FPS).await?;
    let mut out = stats(&presented);
    out["render"] = stats(&rendered);
    out["n"] = json!(presented.len());
    out["unanswered"] = json!(presented.iter().filter(|x| **x >= UNANSWERED_MS).count());
    out["fps"] = fps;
    Ok(out)
}

struct Scene<'a> {
    rig: &'a Rig,
    r: &'a mut Map<String, Value>,
    info: &'a mut Map<String, Value>,
    table: &'a mut Map<String, Value>,
    t0: Instant,
    cids: Vec<String>,
}

impl Scene<'_> {
    /// The canvas's `terminal_renderer`: set it (`web_call terminal_renderer {value}`) when
    /// `set` names one, then the canvas state's choice, the set reply's fields over it. What
    /// draws (`in_use`) is the page's: each caller reads it off the frames' `dataset.renderer`.
    async fn view(&self, set: Option<&str>) -> Result<Value> {
        let reply = match set {
            Some(v) => self.rig.web_call(CANVAS, CANVAS, json!({"type": "terminal_renderer", "value": v})).await?,
            None => json!({}),
        };
        let st = self.rig.canvas_state(CANVAS).await?;
        let mut out = json!({"terminal_renderer": st["terminal_renderer"].clone()});
        for (k, v) in reply.as_object().into_iter().flatten() {
            out[k] = v.clone();
        }
        Ok(out)
    }

    /// The canvas state's terminal_renderer once it is `want` (the save landed), or the last one read.
    async fn disk_until(&self, want: &str) -> Result<Value> {
        // the canvas's state is saved in its folder: the file events wake each read (10 s is the guard)
        let watch = fantastic_e2e::fswatch::Watch::tree(&self.rig.state());
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut got = self.rig.canvas_state(CANVAS).await?["terminal_renderer"].clone();
        while got != json!(want) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, watch.event()).await.is_err() {
                break;
            }
            got = self.rig.canvas_state(CANVAS).await?["terminal_renderer"].clone();
        }
        Ok(got)
    }

    /// Through each exec agent (its live PTY job's `write`), as E65 does: operator calls.
    async fn stream(&self, i: usize) -> Result<bool> {
        let bid = format!("cell_load{i:04}");
        let st = self.rig.cell_call(&bid, json!({"type": "status"})).await?;
        let job = st["jobs"].as_array().and_then(|js| js.iter().find(|j| truthy(&j["pty"]) && j["status"] == "running")).map(|j| j["job_id"].clone());
        let Some(job) = job.filter(|j| !j.is_null()) else { return Ok(false) };
        let w = self.rig.cell_call(&bid, json!({"type": "write", "job_id": job, "data": format!("{}\r", py_typed(&["ticker.py"]))})).await?;
        Ok(w.get("error").is_none())
    }

    fn set(&mut self, k: &str, v: bool) {
        self.r.insert(k.to_string(), json!(v));
    }

    // ── the Chrome lane ─────────────────────────────────────────────
    async fn chrome(&mut self, pg: &Page) -> Result<()> {
        let mut lane = Lane::Chrome(pg);
        let cids = self.cids.clone();
        step(self.t0, "chrome: waiting for 4 terminals");
        let up_ok = lane.until(&up(), 60.0).await?;
        self.set("chrome: 4 terminals up", up_ok);
        let mut started = Vec::new();
        for i in 0..N {
            started.push(self.stream(i).await?);
        }
        self.info.insert("streams_started".into(), json!(format!("{}/{N}", started.iter().filter(|s| **s).count())));
        self.set("4 terminals streaming 5 lines/s", started.iter().all(|s| *s));
        // every terminal has drawn a ticker line (the stream's first output on screen)
        lane.until(&format!("{FRAMES}.every(f=>/\\d+\\.\\d{{6}}/.test(({TEXT})(f)))"), 30.0).await?;
        // 1: auto is webgl
        let mut a = self.view(None).await?;
        lane.until(&on("webgl"), 10.0).await?;
        let rs = lane.js(&renderers()).await?;
        a["in_use"] = rs[0].clone();
        self.info.insert("1_auto".into(), a.clone());
        self.info.insert("1_renderers".into(), rs.clone());
        let ok = a["terminal_renderer"] == "auto" && a["in_use"] == "webgl" && rs == json!(vec!["webgl"; N]);
        self.set("auto is webgl in Chrome", ok);
        // 2: webgl
        step(self.t0, "chrome: measuring webgl");
        let mut chrome = Map::new();
        chrome.insert("webgl".into(), measure(&mut lane, &cids).await?);
        // 3: the switch to dom, live
        lane.js("window.__rProbe = 1").await?;
        let mut set3 = self.view(Some("dom")).await?;
        let t = Instant::now();
        let complete = lane.until(&dom_complete(), 5.0).await?;
        set3["in_use"] = lane.js(&renderers()).await?[0].clone();
        self.info.insert("3_set".into(), set3.clone());
        self.info.insert("3_seconds".into(), json!((t.elapsed().as_secs_f64() * 100.0).round_ties_even() / 100.0));
        let detail = lane.js(&dom_detail()).await?;
        self.info.insert("3_detail".into(), detail);
        let g0 = num(&lane.js(WEBGL_RENDERS).await?);
        // NO EVENT: the count of webgl renders over a fixed 1 s window is the subject (none may happen after the switch)
        tokio::time::sleep(Duration::from_secs(1)).await;
        let g1 = num(&lane.js(WEBGL_RENDERS).await?);
        self.info.insert("3_webgl_renders_over_1s".into(), json!(g1 - g0));
        let no_reload = lane.js("window.__rProbe === 1").await? == json!(true);
        self.set("the switch to dom is live and complete", complete && g1 == g0 && no_reload && set3["in_use"] == "dom");
        let disk3 = self.disk_until("dom").await?;
        self.info.insert("3_disk".into(), disk3.clone());
        // 4: dom
        step(self.t0, "chrome: measuring dom");
        chrome.insert("dom".into(), measure(&mut lane, &cids).await?);
        // 5: auto comes back
        let mut set5 = self.view(Some("auto")).await?;
        let drawn5 = lane.until(&on("webgl"), 5.0).await?;
        set5["in_use"] = lane.js(&renderers()).await?[0].clone();
        self.info.insert("5_set".into(), set5.clone());
        let back = drawn5 && set5["in_use"] == "webgl";
        self.set("auto comes back", back);
        let disk5 = self.disk_until("auto").await?;
        self.info.insert("5_disk".into(), disk5.clone());
        self.set("the setting persists on the view", disk3 == "dom" && disk5 == "auto");
        chrome.insert("auto".into(), chrome["webgl"].clone());
        let answered = ["webgl", "dom"].iter().all(|k| chrome[*k]["unanswered"] == 0);
        self.table.insert("chrome".into(), Value::Object(chrome));
        self.set("every Chrome-lane sample answered", answered);
        step(self.t0, "chrome: the flag path");
        // 6: the flag path
        pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": SHELL})).await?;
        pg.open(&self.rig.url).await?;
        lane.until("!!document.getElementById('canvas')", 30.0).await?;
        lane.until(&up(), 60.0).await?;
        let mut f = self.view(None).await?;
        let drawn = lane.until(&on("dom"), 10.0).await?;
        let rs6 = lane.js(&renderers()).await?;
        f["in_use"] = rs6[0].clone();
        self.info.insert("6_flag".into(), f.clone());
        self.info.insert("6_renderers".into(), rs6);
        self.set("the shell's flag picks dom", drawn && f["in_use"] == "dom");
        let console: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect();
        self.info.insert("chrome_console".into(), json!(console));
        Ok(())
    }

    // ── the WebKitGTK lane (Linux only) ─────────────────────────────
    async fn webkitgtk(&mut self) -> Result<()> {
        let cids = self.cids.clone();
        step(self.t0, "webkitgtk: starting");
        let mut wk = WebKitGtk::start(&self.rig.url, 1400, 900, &self.rig.art).await?;
        let res = self.webkitgtk_steps(&mut wk, &cids).await;
        step(self.t0, "webkitgtk: closing");
        wk.close().await;
        let log: Vec<String> = wk.logs();
        let tailed: Vec<&String> = log.iter().skip(log.len().saturating_sub(6)).collect();
        self.info.insert("webkitgtk_log".into(), json!(tailed));
        res
    }

    async fn webkitgtk_steps(&mut self, wk: &mut WebKitGtk, cids: &[String]) -> Result<()> {
        self.info.insert("webkitgtk_ua".into(), json!(wk.ua));
        let mut lane = Lane::Gtk(wk);
        // the page's viewport, as the window gave it
        let size = lane.js("[innerWidth, innerHeight]").await?;
        self.info.insert("webkitgtk_viewport".into(), size);
        lane.until("!!document.getElementById('canvas')", 30.0).await?;
        // the canvas opens in fit (one agent) at this landscape size: the four terminals are
        // drawn side by side in spatial, chosen as a user would, before the page loads again
        lane.js("(window.__before_reload = true, localStorage.setItem('fantastic:canvas:canvas_root:view', 'spatial'), location.reload(), true)").await?;
        lane.until("!window.__before_reload && !!document.getElementById('canvas')", 30.0).await?;
        step(self.t0, "webkitgtk: waiting for 4 terminals");
        let up_ok = lane.until(&up(), 60.0).await?;
        self.set("webkitgtk: 4 terminals up", up_ok);
        // 7: auto is dom by the user agent
        let mut a = self.view(None).await?;
        let drawn = lane.until(&on("dom"), 10.0).await?;
        let rs7 = lane.js(&renderers()).await?;
        a["in_use"] = rs7[0].clone();
        self.info.insert("7_auto".into(), a.clone());
        self.info.insert("7_renderers".into(), rs7);
        self.set("auto is dom in WebKitGTK by its user agent", drawn && a["in_use"] == "dom");
        // 8: dom (auto)
        step(self.t0, "webkitgtk: measuring dom");
        let mut gtk = Map::new();
        gtk.insert("dom".into(), measure(&mut lane, cids).await?);
        gtk.insert("auto".into(), gtk["dom"].clone());
        // 9: webgl, information only
        let set9 = self.view(Some("webgl")).await?;
        self.info.insert("9_set".into(), set9);
        lane.until(&on("webgl"), 10.0).await?;
        let rs9 = lane.js(&renderers()).await?;
        self.info.insert("9_renderers".into(), rs9);
        step(self.t0, "webkitgtk: measuring webgl");
        gtk.insert("webgl".into(), measure(&mut lane, cids).await?);
        self.table.insert("webkitgtk".into(), Value::Object(gtk));
        let back = self.view(Some("auto")).await?;
        self.info.insert("9_back".into(), back);
        lane.until(&on("dom"), 10.0).await?;
        if let Lane::Gtk(w) = &lane {
            let n = w.misses.len();
            self.info.insert("webkitgtk_misses".into(), json!(&w.misses[n.saturating_sub(6)..]));
        }
        Ok(())
    }
}

/// The latency table of the verdict line: render and presented p50/p95 per lane and renderer.
fn latency_note(table: &Map<String, Value>) -> String {
    let mut parts = Vec::new();
    for (lane, rows) in table {
        let Some(rows) = rows.as_object() else { continue };
        for (k, m) in rows {
            if k == "auto" {
                continue;
            }
            parts.push(format!(
                "{lane} {k} render p50/p95 {}/{}, presented p50/p95 {}/{} ms, {} fps",
                m["render"]["p50"], m["render"]["p95"], m["p50"], m["p95"], m["fps"]
            ));
        }
    }
    parts.join(" · ")
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let p95: f64 = knob("LATENCY_P95_MS").and_then(|v| v.parse().ok()).unwrap_or(250.0);
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let terms = seeds(N);
    let cids: Vec<String> = terms.iter().map(|(c, _)| c["id"].as_str().unwrap_or("").to_string()).collect();
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let mut r = Map::new();
    let mut info = Map::new();
    let mut table = Map::new();
    info.insert("latency_p95_ms".into(), json!(p95));
    let linux = cfg!(target_os = "linux");
    let t0 = Instant::now();
    let res: Result<()> = async {
        // all terminals seeded in one load, with their geometry
        let cells: Vec<Value> = terms
            .iter()
            .map(|(rec, [x, y, w, h])| {
                let mut c = rec.clone();
                c["x"] = json!(x);
                c["y"] = json!(y);
                c["w"] = json!(w);
                c["h"] = json!(h);
                c
            })
            .collect();
        rig.init(&cells, &[], false).await?;
        for (rec, _) in &terms {
            let id = rec["id"].as_str().unwrap_or("");
            // the login shell on a terminal: `stream` types the ticker into it
            let started = rig.cell_call(id, json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await?;
            info.insert(format!("start_{id}"), started);
        }
        let pg = rig.page(1400, 900, &[]).await?;
        let chrome = {
            let mut sc = Scene { rig: &rig, r: &mut r, info: &mut info, table: &mut table, t0, cids: cids.clone() };
            sc.chrome(&pg.pg).await
        };
        // the page is closed before the WebKitGTK window opens
        let closed = rig.close_page(pg).await;
        chrome?;
        closed?;
        let mut sc = Scene { rig: &rig, r: &mut r, info: &mut info, table: &mut table, t0, cids: cids.clone() };
        if !linux {
            sc.info.insert("webkitgtk".into(), json!(format!("not run: the WebKitGTK lane is Linux only (this is {})", std::env::consts::OS)));
            return Ok(());
        }
        if let Some(why) = webdriver::missing() {
            sc.r.insert(format!("WebKitGTK: {}", webdriver::INSTALL), json!(false));
            sc.info.insert("webkitgtk".into(), json!(why));
            return Ok(());
        }
        sc.webkitgtk().await
    }
    .await;
    rig.stop().await;
    res?;
    info.insert("table".into(), Value::Object(table.clone()));
    let shown = serde_json::to_string_pretty(&Value::Object(info.clone()))?;
    println!("{}", shown.chars().take(6000).collect::<String>());
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    let lat = latency_note(&table);
    let note = format!(
        "{}/{} pass{}{}",
        r.len() - failed.len(),
        r.len(),
        if failed.is_empty() { String::new() } else { format!(" — failed: {}", failed.join("; ")) },
        if lat.is_empty() { String::new() } else { format!(" — {lat}") }
    );
    let ok = !r.is_empty() && failed.is_empty();
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_terminals_tile_two_by_two_each_its_own_exec_agent() {
        let t = seeds(4);
        assert_eq!(t.len(), 4);
        // cols = int(4 ** 0.5 + 0.999) = 2
        assert_eq!(t[2].1, [20, 190, 240, 160]);
        assert_eq!(t[3].0["id"], "cell_load0003");
        assert_eq!(t[3].0["handler_module"], "exec_bridge.tools");
    }

    #[test]
    fn the_scripts_close_their_braces() {
        for s in [up(), dom_complete(), dom_detail(), on("dom"), renderers()] {
            assert_eq!(s.matches('{').count(), s.matches('}').count(), "{s}");
            assert_eq!(s.matches('(').count(), s.matches(')').count(), "{s}");
        }
        assert!(dom_complete().starts_with(&on("dom")));
        assert!(dom_complete().ends_with("trim().length > 0})"));
        assert!(dom_detail().ends_with("?? 0}})"));
        assert!(TEXT.contains("+'\\n';}") || TEXT.contains("+'\n';}"));
        assert!(MEASURE.contains("mk + '\\r', true"));
    }

    #[test]
    fn median_p95_and_rounding_are_exact() {
        // int(32 * 0.95) - 1 = 29: the 30th of 32
        let v: Vec<f64> = (1..=32).map(f64::from).collect();
        let s = stats(&v);
        assert_eq!((s["p50"].as_i64(), s["p95"].as_i64(), s["max"].as_i64()), (Some(16), Some(30), Some(32)));
        // int(1 * 0.95) - 1 = -1: the last
        assert_eq!(stats(&[7.0])["p95"], 7);
        assert_eq!(rnd(2.5), 2);
        assert_eq!(rnd(3.5), 4);
    }

    #[test]
    fn the_verdict_line_carries_each_lanes_numbers() {
        let m = json!({"p50": 40, "p95": 60, "max": 70, "render": {"p50": 20, "p95": 30, "max": 35}, "n": 32, "unanswered": 0, "fps": 59});
        let mut t = Map::new();
        t.insert("chrome".into(), json!({"webgl": m.clone(), "dom": m.clone(), "auto": m}));
        let s = latency_note(&t);
        assert_eq!(s.matches(" · ").count(), 1, "auto repeats webgl and is left out: {s}");
        assert!(s.starts_with("chrome webgl render p50/p95 20/30, presented p50/p95 40/60 ms, 59 fps"), "{s}");
    }
}
