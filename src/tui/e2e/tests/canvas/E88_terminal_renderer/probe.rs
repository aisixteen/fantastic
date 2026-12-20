//! E88 terminal_renderer — the terminals' renderer per webview (phase 7, #52): see README.
//!
//! Why whole product: four streaming terminals run in real Chrome and real WebKitGTK webviews, and each renderer's keystroke latency and its choice by user agent are measured.
//!
//! Four streaming terminals (E65's `seeds(4)` and ticker). It runs once in each run its
//! registry tag lists (#926, `ui_registry::runs_of`), at the viewport and through the driver
//! the registry gives the run. The wide run (Chrome) checks that auto is WebGL, that the
//! view's `terminal_renderer` switches the terminals live and persists, that the shell's flag
//! picks DOM, and measures keystroke -> render latency per renderer. The narrow run (Chrome,
//! under the breakpoint) draws col: the terminals are the column dock's leaves, so it checks the
//! same renderer wiring on the leaves and notes that the latency is not measured there. The
//! webkit run (Linux only, and required there) opens the same canvas in a real WebKitGTK
//! webview, where auto is DOM by the user agent, and measures it again. Check names carry
//! the run.
//!
//! The webkit run goes through WebKitWebDriver (`fantastic_e2e::webdriver`); the README says
//! what that changes.

use fantastic_e2e::browser::rig::{py_typed, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::fixtures::token_hex;
use fantastic_e2e::probe::{knob, Ctx, Probe};
use fantastic_e2e::ui::{term, Ui};
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "terminal_renderer", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const N: usize = 4;
const ROUNDS: usize = 8;
const GAP_FRAMES: u32 = 9;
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

/// The renderer each terminal of the column view draws with (its leaf body's `data-renderer`,
/// as `term::renderers_expr` reads a frame body's), in `cids` order.
async fn column_renderers(ui: &Ui<'_>, cids: &[String]) -> Result<Vec<Option<String>>> {
    let mut out = Vec::new();
    for id in cids {
        out.push(ui.leaf(id).part("leaf-body").attr("data-renderer").await?);
    }
    Ok(out)
}

/// Every terminal of the column view draws with `mode`.
async fn columns_on(ui: &Ui<'_>, cids: &[String], mode: &str) -> Result<bool> {
    Ok(column_renderers(ui, cids).await?.iter().all(|r| r.as_deref() == Some(mode)))
}

/// The column view holds the `cids` terminals: each a leaf of its dock, its terminal mounted.
/// (A column off screen holds its output, so its screen is not read.)
async fn columns_up(ui: &Ui<'_>, cids: &[String]) -> Result<bool> {
    let mut leaves = ui.leaves().await?;
    leaves.sort();
    let mut want = cids.to_vec();
    want.sort();
    if leaves != want {
        return Ok(false);
    }
    for id in cids {
        if !ui.column_terminal(id).present().await? {
            return Ok(false);
        }
    }
    Ok(true)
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

/// ROUNDS x the terminals, GAP_FRAMES frames apart: each sample's keystroke -> the first render that
/// shows its echo (`render`), and -> that render presented, two frames later
/// (p50/p95/max). One unanswered after UNANSWERED_MS counts as that. And one 1 s
/// frame-rate sample.
async fn measure(page: &mut Lane<'_>, cids: &[String]) -> Result<Value> {
    page.js(&term::measure_install_expr()).await?;
    let mut sent: Vec<(String, Instant)> = Vec::new();
    for _ in 0..ROUNDS {
        for cid in cids {
            let mk = format!("MK{}", token_hex(3));
            if !truthy(&page.js(&term::measure_expr(cid, &mk)).await?) {
                return Err(format!("no terminal {cid} to measure").into());
            }
            sent.push((mk, Instant::now()));
            // the samples are paced by the page's own frames (about GAP_FRAMES frames apart)
            page.js(&term::frames_wait_expr(GAP_FRAMES)).await?;
        }
    }
    let mut got: Map<String, Value> = Map::new();
    while got.len() < sent.len() {
        let seen = page.js(&term::measure_seen_expr()).await?;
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
        // an unanswered marker is a CLOCK (UNANSWERED_MS) by definition; the page's frames pace the read of the two maps it fills
        page.js(&term::frames_wait_expr(3)).await?;
    }
    let presented: Vec<f64> = sent.iter().map(|(mk, _)| num(&got[mk][1])).collect();
    let rendered: Vec<f64> = sent.iter().map(|(mk, _)| num(&got[mk][0])).collect();
    let fps = page.js(&term::fps_expr()).await?;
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
    /// the four streams are started: once, host-side, by the first Chrome run (every run shares the jobs)
    streaming: bool,
}

impl Scene<'_> {
    /// The canvas's `terminal_renderer`: set it (`terminal_renderer {value}`) when
    /// `set` names one, then the canvas state's choice, the set reply's fields over it. What
    /// draws (`in_use`) is the page's: each caller reads it off the frames' `dataset.renderer`.
    async fn view(&self, set: Option<&str>) -> Result<Value> {
        let reply = match set {
            Some(v) => self.rig.page_call(CANVAS, CANVAS, json!({"type": "terminal_renderer", "value": v})).await?,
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

    /// Start the four streams (each terminal types the ticker), once: the first Chrome run does,
    /// with its check named by that run.
    async fn streams(&mut self, tag: &str) -> Result<()> {
        if self.streaming {
            return Ok(());
        }
        self.streaming = true;
        let mut started = Vec::new();
        for i in 0..N {
            started.push(self.stream(i).await?);
        }
        self.info.insert("streams_started".into(), json!(format!("{}/{N}", started.iter().filter(|s| **s).count())));
        self.set(&format!("{tag}: 4 terminals streaming 5 lines/s"), started.iter().all(|s| *s));
        Ok(())
    }

    // ── a Chrome run with frames (wide) ─────────────────────────────
    async fn chrome(&mut self, pg: &Page, tag: &str) -> Result<()> {
        let mut lane = Lane::Chrome(pg);
        let cids = self.cids.clone();
        step(self.t0, &format!("{tag}: chrome: waiting for 4 terminals"));
        let up_ok = lane.until(&term::up_expr(N), 60.0).await?;
        self.set(&format!("{tag}: chrome: 4 terminals up"), up_ok);
        self.streams(tag).await?;
        // every terminal has drawn a ticker line (the stream's first output on screen)
        lane.until(&term::ticking_expr(), 30.0).await?;
        // 1: auto is webgl
        let mut a = self.view(None).await?;
        lane.until(&term::on_expr(N, "webgl"), 10.0).await?;
        let rs = lane.js(&term::renderers_expr()).await?;
        a["in_use"] = rs[0].clone();
        self.info.insert(format!("{tag} 1_auto"), a.clone());
        self.info.insert(format!("{tag} 1_renderers"), rs.clone());
        let ok = a["terminal_renderer"] == "auto" && a["in_use"] == "webgl" && rs == json!(vec!["webgl"; N]);
        self.set(&format!("{tag}: auto is webgl in Chrome"), ok);
        // 2: webgl
        step(self.t0, &format!("{tag}: chrome: measuring webgl"));
        let mut chrome = Map::new();
        chrome.insert("webgl".into(), measure(&mut lane, &cids).await?);
        // 3: the switch to dom, live
        lane.js("window.__rProbe = 1").await?;
        let mut set3 = self.view(Some("dom")).await?;
        let t = Instant::now();
        let complete = lane.until(&term::dom_complete_expr(N), 5.0).await?;
        set3["in_use"] = lane.js(&term::renderers_expr()).await?[0].clone();
        self.info.insert(format!("{tag} 3_set"), set3.clone());
        self.info.insert(format!("{tag} 3_seconds"), json!((t.elapsed().as_secs_f64() * 100.0).round_ties_even() / 100.0));
        let detail = lane.js(&term::dom_detail_expr()).await?;
        self.info.insert(format!("{tag} 3_detail"), detail);
        let g0 = num(&lane.js(&term::webgl_renders_expr()).await?);
        // the count of webgl renders over about 1 s of the page's frames is the subject (none may happen after the switch)
        lane.js(&term::frames_wait_expr(60)).await?;
        let g1 = num(&lane.js(&term::webgl_renders_expr()).await?);
        self.info.insert(format!("{tag} 3_webgl_renders_over_1s"), json!(g1 - g0));
        let no_reload = lane.js("window.__rProbe === 1").await? == json!(true);
        self.set(&format!("{tag}: the switch to dom is live and complete"), complete && g1 == g0 && no_reload && set3["in_use"] == "dom");
        let disk3 = self.disk_until("dom").await?;
        self.info.insert(format!("{tag} 3_disk"), disk3.clone());
        // 4: dom
        step(self.t0, &format!("{tag}: chrome: measuring dom"));
        chrome.insert("dom".into(), measure(&mut lane, &cids).await?);
        // 5: auto comes back
        let mut set5 = self.view(Some("auto")).await?;
        let drawn5 = lane.until(&term::on_expr(N, "webgl"), 5.0).await?;
        set5["in_use"] = lane.js(&term::renderers_expr()).await?[0].clone();
        self.info.insert(format!("{tag} 5_set"), set5.clone());
        let back = drawn5 && set5["in_use"] == "webgl";
        self.set(&format!("{tag}: auto comes back"), back);
        let disk5 = self.disk_until("auto").await?;
        self.info.insert(format!("{tag} 5_disk"), disk5.clone());
        self.set(&format!("{tag}: the setting persists on the view"), disk3 == "dom" && disk5 == "auto");
        chrome.insert("auto".into(), chrome["webgl"].clone());
        let answered = ["webgl", "dom"].iter().all(|k| chrome[*k]["unanswered"] == 0);
        self.table.insert(tag.to_string(), Value::Object(chrome));
        self.set(&format!("{tag}: every Chrome-lane sample answered"), answered);
        step(self.t0, &format!("{tag}: chrome: the flag path"));
        // 6: the flag path
        pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": SHELL})).await?;
        pg.open(&self.rig.url).await?;
        lane.until(&term::canvas_up_expr(), 30.0).await?;
        lane.until(&term::up_expr(N), 60.0).await?;
        let mut f = self.view(None).await?;
        let drawn = lane.until(&term::on_expr(N, "dom"), 10.0).await?;
        let rs6 = lane.js(&term::renderers_expr()).await?;
        f["in_use"] = rs6[0].clone();
        self.info.insert(format!("{tag} 6_flag"), f.clone());
        self.info.insert(format!("{tag} 6_renderers"), rs6);
        self.set(&format!("{tag}: the shell's flag picks dom"), drawn && f["in_use"] == "dom");
        let console: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect();
        self.info.insert(format!("{tag} chrome_console"), json!(console));
        Ok(())
    }

    // ── a Chrome run under the breakpoint (narrow): col forced ───────
    /// Col draws the terminals as the column dock's leaves, not frames: the renderer wiring is
    /// read on the leaves; the latency is not measured (the measurement types into and reads the
    /// terminals' frames, and a column off screen holds its output).
    async fn narrow(&mut self, pg: &Page, tag: &str) -> Result<()> {
        let ui = Ui::new(pg);
        let cids = self.cids.clone();
        let col = ui.until(30.0, || async { Ok(ui.canvas().shown_mode().await?.as_deref() == Some("col")) }).await?;
        self.set(&format!("{tag}: the page draws col, forced by its width"), col);
        step(self.t0, &format!("{tag}: chrome: waiting for 4 terminals"));
        let up_ok = ui.until(60.0, || async { columns_up(&ui, &cids).await }).await?;
        self.set(&format!("{tag}: chrome: 4 terminals up (the column's leaves)"), up_ok);
        self.streams(tag).await?;
        // 1: auto is webgl
        let mut a = self.view(None).await?;
        let on = ui.until(10.0, || async { columns_on(&ui, &cids, "webgl").await }).await?;
        let rs = column_renderers(&ui, &cids).await?;
        a["in_use"] = json!(rs[0]);
        self.info.insert(format!("{tag} 1_auto"), a.clone());
        self.info.insert(format!("{tag} 1_renderers"), json!(rs));
        self.set(&format!("{tag}: auto is webgl in Chrome"), on && a["terminal_renderer"] == "auto");
        self.info.insert(format!("{tag} latency"), json!("not measured: the measurement (ui::term) types into and reads the terminals' frames; col draws them as the dock's leaves, and a column off screen holds its output"));
        // 3: the switch to dom, live
        pg.js("window.__rProbe = 1").await?;
        let mut set3 = self.view(Some("dom")).await?;
        let live = ui.until(5.0, || async { columns_on(&ui, &cids, "dom").await }).await?;
        set3["in_use"] = json!(column_renderers(&ui, &cids).await?[0]);
        self.info.insert(format!("{tag} 3_set"), set3.clone());
        let g0 = num(&pg.js(&term::webgl_renders_expr()).await?);
        // the count of webgl renders over about 1 s of the page's frames is the subject (none may happen after the switch)
        pg.js(&term::frames_wait_expr(60)).await?;
        let g1 = num(&pg.js(&term::webgl_renders_expr()).await?);
        self.info.insert(format!("{tag} 3_webgl_renders_over_1s"), json!(g1 - g0));
        let no_reload = pg.js("window.__rProbe === 1").await? == json!(true);
        self.set(&format!("{tag}: the switch to dom is live (the column's leaves)"), live && g1 == g0 && no_reload && set3["in_use"] == "dom");
        self.info.insert(format!("{tag}: the switch to dom is live and complete"), json!("its xterm rows read (ui::term::dom_complete_expr) is a frame's only; the leaves' renderer is checked instead"));
        let disk3 = self.disk_until("dom").await?;
        self.info.insert(format!("{tag} 3_disk"), disk3.clone());
        // 5: auto comes back
        let mut set5 = self.view(Some("auto")).await?;
        let back = ui.until(5.0, || async { columns_on(&ui, &cids, "webgl").await }).await?;
        set5["in_use"] = json!(column_renderers(&ui, &cids).await?[0]);
        self.info.insert(format!("{tag} 5_set"), set5.clone());
        self.set(&format!("{tag}: auto comes back"), back && set5["in_use"] == "webgl");
        let disk5 = self.disk_until("auto").await?;
        self.info.insert(format!("{tag} 5_disk"), disk5.clone());
        self.set(&format!("{tag}: the setting persists on the view"), disk3 == "dom" && disk5 == "auto");
        step(self.t0, &format!("{tag}: chrome: the flag path"));
        // 6: the flag path
        pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": SHELL})).await?;
        pg.open(&self.rig.url).await?;
        let up6 = ui.until(60.0, || async { columns_up(&ui, &cids).await }).await?;
        let mut f = self.view(None).await?;
        let drawn = ui.until(10.0, || async { columns_on(&ui, &cids, "dom").await }).await?;
        let rs6 = column_renderers(&ui, &cids).await?;
        f["in_use"] = json!(rs6[0]);
        self.info.insert(format!("{tag} 6_flag"), f.clone());
        self.info.insert(format!("{tag} 6_renderers"), json!(rs6));
        self.set(&format!("{tag}: the shell's flag picks dom"), up6 && drawn && f["in_use"] == "dom");
        let console: Vec<String> = pg.logs().into_iter().filter(|x| !x.contains("WebGL")).take(6).collect();
        self.info.insert(format!("{tag} chrome_console"), json!(console));
        Ok(())
    }

    // ── a WebKitGTK run (webkit, Linux only) ────────────────────────
    async fn webkitgtk(&mut self, tag: &str, (width, height): (u32, u32)) -> Result<()> {
        let cids = self.cids.clone();
        step(self.t0, &format!("{tag}: webkitgtk: starting"));
        let mut wk = WebKitGtk::start(&self.rig.url, width, height, &self.rig.art).await?;
        let res = self.webkitgtk_steps(&mut wk, &cids, tag).await;
        step(self.t0, &format!("{tag}: webkitgtk: closing"));
        wk.close().await;
        let log: Vec<String> = wk.logs();
        let tailed: Vec<&String> = log.iter().skip(log.len().saturating_sub(6)).collect();
        self.info.insert("webkitgtk_log".into(), json!(tailed));
        res
    }

    async fn webkitgtk_steps(&mut self, wk: &mut WebKitGtk, cids: &[String], tag: &str) -> Result<()> {
        self.info.insert("webkitgtk_ua".into(), json!(wk.ua));
        let mut lane = Lane::Gtk(wk);
        // the page's viewport, as the window gave it
        let size = lane.js("[innerWidth, innerHeight]").await?;
        self.info.insert("webkitgtk_viewport".into(), size);
        lane.until(&term::canvas_up_expr(), 30.0).await?;
        // the canvas opens in fit (one agent) at this landscape size: the four terminals are
        // drawn side by side in spatial, chosen as a user would, before the page loads again
        lane.js("(window.__before_reload = true, localStorage.setItem('fantastic:canvas:canvas_root:view', 'spatial'), location.reload(), true)").await?;
        lane.until(&format!("!window.__before_reload && {}", term::canvas_up_expr()), 30.0).await?;
        step(self.t0, &format!("{tag}: webkitgtk: waiting for 4 terminals"));
        let up_ok = lane.until(&term::up_expr(N), 60.0).await?;
        self.set(&format!("{tag}: webkitgtk: 4 terminals up"), up_ok);
        // 7: auto is dom by the user agent
        let mut a = self.view(None).await?;
        let drawn = lane.until(&term::on_expr(N, "dom"), 10.0).await?;
        let rs7 = lane.js(&term::renderers_expr()).await?;
        a["in_use"] = rs7[0].clone();
        self.info.insert("7_auto".into(), a.clone());
        self.info.insert("7_renderers".into(), rs7);
        self.set(&format!("{tag}: auto is dom in WebKitGTK by its user agent"), drawn && a["in_use"] == "dom");
        // 8: dom (auto)
        step(self.t0, &format!("{tag}: webkitgtk: measuring dom"));
        let mut gtk = Map::new();
        gtk.insert("dom".into(), measure(&mut lane, cids).await?);
        gtk.insert("auto".into(), gtk["dom"].clone());
        // 9: webgl, information only
        let set9 = self.view(Some("webgl")).await?;
        self.info.insert("9_set".into(), set9);
        lane.until(&term::on_expr(N, "webgl"), 10.0).await?;
        let rs9 = lane.js(&term::renderers_expr()).await?;
        self.info.insert("9_renderers".into(), rs9);
        step(self.t0, &format!("{tag}: webkitgtk: measuring webgl"));
        gtk.insert("webgl".into(), measure(&mut lane, cids).await?);
        self.table.insert(tag.to_string(), Value::Object(gtk));
        let back = self.view(Some("auto")).await?;
        self.info.insert("9_back".into(), back);
        lane.until(&term::on_expr(N, "dom"), 10.0).await?;
        if let Lane::Gtk(w) = &lane {
            let n = w.misses.len();
            self.info.insert("webkitgtk_misses".into(), json!(&w.misses[n.saturating_sub(6)..]));
        }
        Ok(())
    }
}

/// The latency table of the verdict line: render and presented p50/p95 per run and renderer.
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
    let test = ctx.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home()?;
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
        // each run of the registry's tag (#926), at its viewport, through its driver
        let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
        let mut streaming = false;
        for run in ui_registry::runs_of(&cfg, &all, &test)? {
            let tag = run.name();
            match cfg.driver(run) {
                Driver::Chrome => {
                    let pg = rig.run_page(&cfg, run, &[]).await?;
                    let res = {
                        let mut sc = Scene { rig: &rig, r: &mut r, info: &mut info, table: &mut table, t0, cids: cids.clone(), streaming };
                        let res = if run == Run::Narrow { sc.narrow(&pg.pg, tag).await } else { sc.chrome(&pg.pg, tag).await };
                        streaming = sc.streaming;
                        res
                    };
                    // the page is closed before the next run opens its own
                    let closed = rig.close_page(pg).await;
                    res?;
                    closed?;
                }
                Driver::Webkitgtk => {
                    let mut sc = Scene { rig: &rig, r: &mut r, info: &mut info, table: &mut table, t0, cids: cids.clone(), streaming };
                    if !linux {
                        sc.info.insert(format!("{tag} run"), json!(format!("not run: WebKitGTK is Linux only (this is {})", std::env::consts::OS)));
                        continue;
                    }
                    if let Some(why) = webdriver::missing() {
                        sc.r.insert(format!("{tag}: WebKitGTK: {}", webdriver::INSTALL), json!(false));
                        sc.info.insert(format!("{tag} run"), json!(why));
                        continue;
                    }
                    sc.webkitgtk(tag, cfg.viewport(run)).await?;
                }
            }
        }
        Ok(())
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
