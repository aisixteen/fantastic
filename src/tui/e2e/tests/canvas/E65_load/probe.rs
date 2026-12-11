//! E65 load — a canvas under load, MEASURED (owner 2026-10-09: input and visual lag
//! minimal, the PTY fit right, disk use minimal).
//!
//! Why whole product: ten to a thousand real login shells stream into terminal cells in a real browser, and input latency, frame rate and disk use are measured.
//!
//!
//! N terminal cells (LOAD_N, default 10; step 10 → 100 → 1000), each a login shell on its
//! own exec_bridge, every one streaming a line every 200 ms (output) while keystrokes are
//! typed into a sample of them (input), over an animated shader background. Over
//! LOAD_SECONDS (default 20) of load it measures: input → echo p50 / p95 / max; the page's
//! frame rate; the disk (the AI store's growth, and that NO kernel execution row reaches
//! it); the host's call stream. THE DISK GUARD: the load stops the moment the store passes
//! LOAD_DISK_MB (default 200). Each terminal's PTY fit is checked too.
//!
//! `system_sample` reads macOS's own tools and is `None` elsewhere, as before; the row
//! statistics come from `mcp::disk::row_stats` (rusqlite).

use fantastic_e2e::browser::rig::{py_typed, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{now_ts, truthy};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "load", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The canvas the terminals are placed on.
const CANVAS: &str = "canvas_root";
/// At most this many operator calls at once: N connections at once overran the host's listen backlog.
const AT_ONCE: usize = 16;
// a heavy background: a full-screen raymarch-ish fragment shader plus moving meshes
const BG: &str = r#"
const m = new THREE.ShaderMaterial({uniforms:{u:{value:0}}, depthTest:false, depthWrite:false,
  vertexShader:'void main(){gl_Position=vec4(position.xy,0.,1.);}',
  fragmentShader:'uniform float u; void main(){vec2 p=gl_FragCoord.xy/900.; float c=0.;'+
    'for(int i=0;i<48;i++){float f=float(i); vec2 q=p+vec2(sin(u*0.3+f),cos(u*0.2+f*1.3))*0.4; c+=0.004/abs(length(q-0.5)-0.2-0.1*sin(f+u));}'+
    'gl_FragColor=vec4(c*0.2,c*0.4,c,1.);}'});
const q = new THREE.Mesh(new THREE.PlaneGeometry(2,2), m); q.frustumCulled=false; q.renderOrder=-1; scene.add(q);
const g = new THREE.Group(); scene.add(g);
for (let i=0;i<200;i++){ const b=new THREE.Mesh(new THREE.IcosahedronGeometry(1.2,1), new THREE.MeshBasicMaterial({color:0x3355ff, wireframe:true}));
  b.position.set((Math.random()-.5)*300,(Math.random()-.5)*160,(Math.random()-.5)*80); g.add(b); }
onFrame(t => { m.uniforms.u.value = t; g.rotation.y = t*0.1; g.children.forEach((b,i)=>{ b.rotation.x = t+i; }); });
cleanup(() => { q.geometry.dispose(); m.dispose(); });
"#;

// a terminal's ON-SCREEN text, from xterm's own buffer (the WebGL renderer draws to a
// canvas: there is no text in the DOM)
const TEXT: &str = r#"((f)=>{const t=f&&f.querySelector('.frame-body')?.xterm; if(!t) return ''; const b=t.buffer.active; let s='';
  for(let i=0;i<t.rows;i++){const l=b.getLine(b.viewportY+i); if(l) s+=l.translateToString(true)+'\n';} return s;})"#;
// timed IN THE PAGE: the first RENDER (xterm's onRender) after which the marker is on screen
const ARM_HEAD: &str = r#"(()=>{const cid=%s, mk=%s; window.__lat=window.__lat||{};
  const f=document.querySelector(`.agent-frame[data-id="${cid}"]`); const t=f&&f.querySelector('.frame-body')?.xterm; if(!t) return;
  const t0=performance.now(); const d=t.onRender(()=>{ if(("#;
const ARM_TAIL: &str = r#")(f).includes(mk)){ window.__lat[mk]=performance.now()-t0; d.dispose(); } });})()"#;
const VIS: &str = "[...document.querySelectorAll('.agent-frame')].filter(f=>{const b=f.getBoundingClientRect(); return f.querySelector('.frame-body')?.xterm && b.right>0 && b.bottom>0 && b.left<innerWidth && b.top<innerHeight})";
// the terminal draws in its frame body's shadow root
const FIT: &str = r#"[...document.querySelectorAll('.agent-frame')].filter(f=>f.querySelector('.frame-body')?.shadowRoot?.querySelector('.xterm-screen')).map(f=>{
            const b=f.querySelector('.frame-body'), r=b.shadowRoot, x=r.querySelector('.xterm'), s=r.querySelector('.xterm-screen'), cs=getComputedStyle(x);
            return s.offsetWidth <= b.clientWidth-parseFloat(cs.paddingLeft)-parseFloat(cs.paddingRight)+0.5 && s.offsetHeight <= b.clientHeight-parseFloat(cs.paddingTop)-parseFloat(cs.paddingBottom)+0.5})"#;
const FPS_JS: &str = "new Promise(res=>{let n=0;const t=performance.now();const f=()=>{n++; if(performance.now()-t<1000) requestAnimationFrame(f); else res(n)}; requestAnimationFrame(f)})";
const GL: &str = "({u: (globalThis.__fantasticWebgl||{}).uploads||0, px: (globalThis.__fantasticWebgl||{}).uploadPx||0, r: (globalThis.__fantasticWebgl||{}).renders||0})";
const TICKER: &str = "import sys, threading, time\n\
threading.Thread(target=lambda: [None for _ in sys.stdin], daemon=True).start()\n\
while True:\n    print(f'{time.time():.6f}', flush=True)\n    time.sleep(0.2)\n";

struct Cfg {
    n: usize,
    seconds: f64,
    disk_mb: f64,
    samples: usize,
    with_bg: bool,
}

fn cfg() -> Cfg {
    let n: usize = fantastic_e2e::probe::knob("LOAD_N").and_then(|v| v.parse().ok()).unwrap_or(10);
    Cfg {
        n,
        seconds: fantastic_e2e::probe::knob("LOAD_SECONDS").and_then(|v| v.parse().ok()).unwrap_or(20.0),
        disk_mb: fantastic_e2e::probe::knob("LOAD_DISK_MB").and_then(|v| v.parse().ok()).unwrap_or(200.0),
        samples: n.min(5),
        with_bg: fantastic_e2e::probe::knob("LOAD_BG").as_deref() != Some("0"),
    }
}

fn env_is(k: &str, v: &str) -> bool {
    fantastic_e2e::probe::knob(k).as_deref() == Some(v)
}

/// `x` rounded half to even, as an integer.
fn rnd(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// `x` rounded half to even to one decimal.
fn rnd1(x: f64) -> f64 {
    (x * 10.0).round_ties_even() / 10.0
}

/// The `n` terminals: exec agents placed on the canvas in a square grid, each its login
/// shell's terminal (started by [`start_shells`]).
fn seeds(n: usize) -> Vec<Value> {
    let cols = ((n as f64).sqrt() + 0.999) as usize;
    let cols = cols.max(1);
    (0..n)
        .map(|i| {
            json!({"id": format!("exec_bridge_load{i:04}"), "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login",
                   "x": 20 + (i % cols) * 250, "y": 20 + (i / cols) * 170, "w": 240, "h": 160})
        })
        .collect()
}

/// Start each terminal's login shell on a PTY (operator `start`, no command: the
/// record's shell line); the page attaches to the live job. True when every start was acked.
async fn start_shells(rig: &Rig, ids: &[String]) -> Result<bool> {
    let gate = tokio::sync::Semaphore::new(AT_ONCE);
    let futs = ids.iter().map(|id| {
        let gate = &gate;
        async move {
            let _p = gate.acquire().await.map_err(|e| e.to_string())?;
            Result::Ok(rig.cell_call(id, json!({"type": "start", "pty": {"cols": 80, "rows": 24}})).await.map_err(|e| e.to_string())?.get("error").is_none())
        }
    });
    Ok(futures_util::future::join_all(futs).await.into_iter().collect::<Result<Vec<_>>>()?.into_iter().all(|x| x))
}

fn store_bytes(proj: &Path) -> u64 {
    let f = proj.join(".fantastic");
    ["memory.db", "memory.db-wal", "memory.db-shm"].iter().filter_map(|n| std::fs::metadata(f.join(n)).ok()).map(|m| m.len()).sum()
}

/// The AI store's rows between two timestamps (rusqlite, read-only: `mcp::disk::row_stats`).
async fn row_stats(proj: &Path, after_ts: f64, before_ts: f64) -> Result<Value> {
    let store = proj.join(".fantastic");
    tokio::task::spawn_blocking(move || fantastic_e2e::mcp::disk::row_stats(&store, after_ts, before_ts)).await?
}

fn arm(cid: &str, mk: &str) -> String {
    let q = |s: &str| serde_json::to_string(s).expect("a string is JSON");
    format!("{ARM_HEAD}{TEXT}{ARM_TAIL}").replacen("%s", &q(cid), 1).replacen("%s", &q(mk), 1)
}

fn py_float(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{x:.1}")
    } else {
        x.to_string()
    }
}

/// One sample of the machine: load average, and %CPU by who — Chrome (by its process
/// type), the shells, everything else. Read with macOS's own tools (sysctl, ps, ioreg):
/// elsewhere `None`, not measured.
async fn system_sample(host_pid: u32) -> Option<Value> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    async fn run(p: &str, a: &[&str]) -> String {
        let c = tokio::process::Command::new(p).args(a).kill_on_drop(true).output();
        match tokio::time::timeout(Duration::from_secs(10), c).await {
            Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).into_owned(),
            _ => String::new(),
        }
    }
    let la = run("sysctl", &["-n", "vm.loadavg"]).await;
    let la: Vec<f64> = la.trim_matches(|c: char| "{} \n".contains(c)).split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
    let mut by: Vec<(String, [f64; 3])> = Vec::new();
    let listing = run("ps", &["-A", "-o", "pid=,ppid=,pcpu=,rss=,comm=,args="]).await;
    for line in listing.lines() {
        let mut rest = line.trim_start();
        let mut parts: Vec<&str> = Vec::new();
        for _ in 0..5 {
            let Some(i) = rest.find(char::is_whitespace) else { parts.push(rest); rest = ""; break };
            parts.push(&rest[..i]);
            rest = rest[i..].trim_start();
        }
        if parts.len() < 5 || parts[4].is_empty() {
            continue;
        }
        let (Ok(pid), Ok(cpu), Ok(rss)) = (parts[0].parse::<u32>(), parts[2].parse::<f64>(), parts[3].parse::<f64>()) else { continue };
        let (comm, args) = (parts[4], rest);
        let k = if pid == host_pid {
            "host (fantastic)"
        } else if comm.contains("Google Chrome") || args.contains("Google Chrome") {
            if args.contains("--type=gpu-process") {
                "chrome gpu"
            } else if args.contains("--type=renderer") {
                "chrome renderer"
            } else {
                "chrome other"
            }
        } else if comm.ends_with("zsh") || comm.ends_with("bash") || comm.ends_with("/sh") {
            "shells"
        } else {
            "other"
        };
        let i = by.iter().position(|(n, _)| n == k).unwrap_or_else(|| {
            by.push((k.to_string(), [0.0; 3]));
            by.len() - 1
        });
        by[i].1[0] += cpu;
        by[i].1[1] += rss / 1024.0;
        by[i].1[2] += 1.0;
    }
    let io = run("ioreg", &["-r", "-d", "1", "-c", "IOAccelerator"]).await;
    let gpu = regex::Regex::new(r#""Device Utilization %"=(\d+)"#).ok()?.captures(&io).and_then(|c| c[1].parse::<i64>().ok());
    let total: f64 = by.iter().map(|(_, v)| v[0]).sum();
    by.sort_by(|a, b| b.1[0].partial_cmp(&a.1[0]).unwrap_or(std::cmp::Ordering::Equal));
    let by_json: Map<String, Value> = by.iter().map(|(k, v)| (k.clone(), json!({"cpu": rnd(v[0]), "mb": rnd(v[1]), "n": v[2] as i64}))).collect();
    Some(json!({"load": la, "cpu_total_pct": rnd(total), "gpu_pct": gpu, "by": by_json}))
}

async fn type_into(pg: &Page, cid: &str, text: &str) -> Result<()> {
    pg.js(&format!("document.querySelector('.agent-frame[data-id=\"{cid}\"] .frame-body')?.shadowRoot?.querySelector('.xterm-helper-textarea')?.focus()")).await?;
    pg.cdp("Input.insertText", json!({"text": text})).await?;
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": "\r"})).await?;
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13})).await?;
    Ok(())
}

/// The top functions of a CDP profile by SELF time, as `{pct:5.1}% name url:line`.
fn profile_top(prof: &Value) -> Vec<String> {
    let nodes: std::collections::HashMap<i64, &Value> = prof["nodes"].as_array().into_iter().flatten().filter_map(|n| n["id"].as_i64().map(|i| (i, n))).collect();
    let mut dt: std::collections::HashMap<i64, f64> = nodes.keys().map(|k| (*k, 0.0)).collect();
    let deltas = prof["timeDeltas"].as_array().cloned().unwrap_or_default();
    for (nid, d) in prof["samples"].as_array().into_iter().flatten().zip(deltas.iter()) {
        if let (Some(n), Some(d)) = (nid.as_i64(), d.as_f64()) {
            *dt.entry(n).or_insert(0.0) += d / 1000.0;
        }
    }
    // insertion order of the nodes (a dict), then a stable sort by -ms
    let mut by: Vec<(String, f64)> = Vec::new();
    for n in prof["nodes"].as_array().into_iter().flatten() {
        let Some(id) = n["id"].as_i64() else { continue };
        let cf = &n["callFrame"];
        let name = cf["functionName"].as_str().filter(|s| !s.is_empty()).unwrap_or("(anon)");
        let url = cf["url"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("");
        let key = format!("{name} {url}:{}", cf["lineNumber"]);
        let ms = dt.get(&id).copied().unwrap_or(0.0);
        match by.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 += ms,
            None => by.push((key, ms)),
        }
    }
    let total = by.iter().map(|(_, m)| m).sum::<f64>();
    let total = if total == 0.0 { 1.0 } else { total };
    by.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    by.iter().take(15).map(|(k, ms)| format!("{:5.1}% {k}", ms / total * 100.0)).collect()
}

/// The page's main thread for `secs`: the top functions by SELF time (CDP Profiler).
async fn profile(pg: &Page, secs: f64) -> Result<Vec<String>> {
    pg.cdp("Profiler.enable", json!({})).await?;
    pg.cdp("Profiler.setSamplingInterval", json!({"interval": 500})).await?;
    pg.cdp("Profiler.start", json!({})).await?;
    // NO EVENT: the profile's sampling window is the subject (a fixed span of the page's work)
    tokio::time::sleep(Duration::from_secs_f64(secs)).await;
    let prof = pg.cdp("Profiler.stop", json!({})).await?;
    Ok(profile_top(&prof["profile"]))
}

/// Per thread, the busy share and its top events by total duration (complete `X` events).
fn trace_top(events: &[Value], secs: f64) -> Map<String, Value> {
    let key = |e: &Value| (e["pid"].to_string(), e["tid"].to_string());
    let names: std::collections::HashMap<(String, String), String> = events
        .iter()
        .filter(|e| e["ph"] == "M" && e["name"] == "thread_name")
        .filter_map(|e| e["args"]["name"].as_str().map(|n| (key(e), n.to_string())))
        .collect();
    let mut by: Vec<(String, Vec<(String, f64)>)> = Vec::new();
    for e in events {
        if e["ph"] != "X" || e.get("dur").is_none() {
            continue;
        }
        let th = names.get(&key(e)).cloned().unwrap_or_else(|| if e["tid"].is_null() { "None".into() } else { e["tid"].to_string() });
        let i = by.iter().position(|(t, _)| *t == th).unwrap_or_else(|| {
            by.push((th.clone(), Vec::new()));
            by.len() - 1
        });
        let name = e["name"].as_str().unwrap_or("").to_string();
        let ms = e["dur"].as_f64().unwrap_or(0.0) / 1000.0;
        match by[i].1.iter_mut().find(|(n, _)| *n == name) {
            Some(x) => x.1 += ms,
            None => by[i].1.push((name, ms)),
        }
    }
    let mut out = Map::new();
    for (th, mut d) in by {
        d.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        d.truncate(6);
        if d.first().is_some_and(|t| t.1 > secs * 1000.0 * 0.05) {
            out.insert(th, json!(d.iter().map(|(n, ms)| format!("{n}: {ms:.0} ms")).collect::<Vec<_>>()));
        }
    }
    out
}

/// A Chrome trace for `secs`.
async fn trace(pg: &Page, secs: f64) -> Result<Map<String, Value>> {
    pg.keep_trace();
    pg.cdp("Tracing.start", json!({"categories": "devtools.timeline,disabled-by-default-devtools.timeline,toplevel,viz,cc,gpu", "transferMode": "ReportEvents"})).await?;
    // NO EVENT: the trace window is the subject (a fixed span of the page's work)
    tokio::time::sleep(Duration::from_secs_f64(secs)).await;
    pg.cdp("Tracing.end", json!({})).await?;
    for _ in 0..200 {
        if pg.trace().1 {
            break;
        }
        // the trace's last chunk arrives as a Chrome message: the next page frame pumps it in
        pg.frames(1).await?;
    }
    Ok(trace_top(&pg.trace().0, secs))
}

/// The median of a sorted list.
fn median(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

/// `lat[int(len(lat) * 0.95) - 1]` (a negative index counts from the end).
fn p95(sorted: &[f64]) -> f64 {
    let i = (sorted.len() as f64 * 0.95) as i64 - 1;
    sorted[if i < 0 { (i + sorted.len() as i64) as usize } else { i as usize }]
}

fn token_hex3() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) as u64;
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{:06x}", (nanos ^ n.wrapping_mul(0x9e37_79b1)) & 0xff_ffff)
}

fn q(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

#[allow(clippy::too_many_lines)]
async fn run(rig: &mut Rig, c: &Cfg, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let n = c.n;
    let extra = vec!["--use-angle=swiftshader".to_string(), "--enable-unsafe-swiftshader".to_string()];
    let rp = rig.page(1600, 1000, &extra).await?;
    let pg: &Page = &rp;
    let ids: Vec<String> = seeds(n).iter().map(|c| c["id"].as_str().unwrap_or("").to_string()).collect();
    if env_is("LOAD_PROFILE", "1") {
        info.insert("profile_boot".into(), json!(profile(pg, 4.0).await?));
    }
    // every terminal up (its shell's prompt drawn)
    let t0 = Instant::now();
    // xterm renders only what is ON SCREEN (an off-screen terminal is paused), so "up"
    // counts the terminals in the viewport. The cells mount first (an empty set is not
    // "all up"), then every one on screen draws its prompt; the boot, as a timeline:
    // cells mounted every 5 s until all are (or it stalls)
    let mut tl: Vec<String> = Vec::new();
    let t0b = Instant::now();
    while t0b.elapsed().as_secs_f64() < 60.0 + n as f64 * 0.3 {
        let cells = pg.js("document.querySelectorAll('.agent-frame').length").await?.as_i64().unwrap_or(0);
        let smp = system_sample(rig.host_pid().unwrap_or(0)).await;
        let extra = smp.as_ref().map_or(String::new(), |s| {
            format!(", load {}, cpu {}%, gpu {}", py_float(s["load"][0].as_f64().unwrap_or(0.0)), s["cpu_total_pct"], if s["gpu_pct"].is_null() { "None".into() } else { s["gpu_pct"].to_string() })
        });
        tl.push(format!("{:.0}s:{cells} cells{extra}", t0b.elapsed().as_secs_f64()));
        if cells >= n as i64 {
            break;
        }
        // NO EVENT: the boot timeline is a sample of the cell count on a 5 s period (the subject)
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    info.insert("boot_timeline".into(), json!(tl));
    info.insert("console_errors".into(), json!(pg.logs().iter().take(10).collect::<Vec<_>>()));
    pg.until(&format!("{VIS}.length > 0 && {VIS}.every(f=>({TEXT})(f).trim().length>0)"), 60.0 + n as f64 * 0.6).await?;
    let vis = pg.js(&format!("{VIS}.length")).await?.as_i64().unwrap_or(0);
    let up = pg.js(&format!("{VIS}.filter(f=>({TEXT})(f).trim().length>0).length")).await?.as_i64().unwrap_or(0);
    info.insert("renderer".into(), pg.js("(()=>{const c=[...document.querySelectorAll('.agent-frame .frame-body')].map(b=>b.shadowRoot && b.shadowRoot.querySelector('.xterm-screen canvas')).find(Boolean); return c ? 'canvas' : 'dom'})()").await?);
    info.insert("terminals_up".into(), json!(format!("{up}/{vis} on screen ({n} total) in {:.1}s", t0.elapsed().as_secs_f64())));
    r.insert("all_up".into(), json!(up == vis && vis > 0));
    if env_is("LOAD_NOBLUR", "1") {
        pg.js("(()=>{const s=document.createElement('style'); s.textContent='.agent-frame,.frame-head{backdrop-filter:none!important;-webkit-backdrop-filter:none!important}'; document.head.appendChild(s)})()").await?;
    }
    // the PTY fit: each grid inside its visible area
    let fit = pg.js(FIT).await?;
    let fits: Vec<&Value> = fit.as_array().into_iter().flatten().collect();
    r.insert("pty_fit".into(), json!(!fits.is_empty() && fits.iter().all(|x| truthy(x))));
    info.insert("pty_fit".into(), json!(format!("{}/{}", fits.iter().filter(|x| truthy(x)).count(), fits.len())));
    // the background
    if c.with_bg {
        // the canvas's own background (its state), set through its `web_call` as the page does
        let bg = rig.web_call(CANVAS, CANVAS, json!({"type": "bg", "source": BG})).await?;
        r.insert("bg_set".into(), json!(bg.get("bg").is_some() && bg.get("error").is_none()));
    }
    // the OUTPUT load: every terminal streams a line every 200 ms
    let stream_on = fantastic_e2e::probe::knob("LOAD_STREAM").as_deref() != Some("0");
    info.insert("stream".into(), json!(stream_on));
    // the stream starts THROUGH EACH TERMINAL'S EXEC AGENT (its live PTY job's `write`,
    // operator calls), not by typing into N xterms — every terminal streams, deterministically
    let ops: &Rig = rig;
    let stream = |i: usize| async move {
        let bid = format!("exec_bridge_load{i:04}");
        let st = ops.cell_call(&bid, json!({"type": "status"})).await?;
        let job = st["jobs"].as_array().into_iter().flatten().find(|j| truthy(&j["pty"]) && j["status"] == "running").map(|j| j["job_id"].clone());
        let Some(job) = job.filter(|j| !j.is_null()) else { return Result::Ok(false) };
        let w = ops.cell_call(&bid, json!({"type": "write", "job_id": job, "data": format!("{}\r", py_typed(&["ticker.py"]))})).await?;
        Ok(w.get("error").is_none())
    };
    // at most AT_ONCE at a time: N connections at once overran the host's listen backlog
    let gate = tokio::sync::Semaphore::new(AT_ONCE);
    let started: Vec<bool> = if stream_on {
        let futs = (0..n).map(|i| {
            let (gate, stream) = (&gate, &stream);
            async move {
                let _p = gate.acquire().await.map_err(|e| e.to_string())?;
                stream(i).await
            }
        });
        futures_util::future::join_all(futs).await.into_iter().collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    info.insert("streams_started".into(), json!(if stream_on { format!("{}/{n}", started.iter().filter(|x| **x).count()) } else { "off".to_string() }));
    r.insert("streams_started".into(), json!(!stream_on || started.iter().all(|x| *x)));
    pg.settled().await?; // the streams' first lines are drawn and the frames' transitions ended
    if env_is("LOAD_PROFILE", "1") {
        info.insert("profile_load".into(), json!(profile(pg, 4.0).await?));
    }
    if env_is("LOAD_TRACE", "1") {
        info.insert("trace".into(), Value::Object(trace(pg, 2.0).await?));
    }
    let exp = fantastic_e2e::probe::knob("LOAD_EXPERIMENTS").unwrap_or_default();
    if exp == "1" || exp == "webgl" {
        // one CSS suspect at a time, cumulative: the frame rate after each
        let css = |c: &str| format!("(()=>{{const s=document.createElement('style'); s.textContent={}; document.head.appendChild(s)}})()", q(c));
        if exp == "webgl" {
            let mut res = Vec::new();
            for (name, js) in [
                ("baseline", String::new()),
                ("no scrollbars", css(".xterm .scrollbar,.xterm .slider,.xterm-decoration-overview-ruler{display:none!important}")),
                ("no frame chrome", css(".frame-head,.resize-handle{display:none!important}")),
                ("no link layer", css(".xterm-screen canvas:not(:first-child){display:none!important}")),
            ] {
                if !js.is_empty() {
                    pg.js(&js).await?;
                }
                pg.settled().await?; // the style change is drawn; the fps read after it is the measurement
                res.push(format!("{name}: {} fps", pg.js(FPS_JS).await?));
            }
            info.insert("experiments".into(), json!(res));
        }
        let exps: Vec<(&str, &str)> = if exp == "webgl" {
            Vec::new()
        } else {
            vec![
                ("baseline", ""),
                ("frame own layer", ".agent-frame{will-change:transform}"),
                ("rows own layer", ".xterm-rows{will-change:transform}"),
                ("opaque terminal bg", ".xterm .xterm-viewport,.xterm .xterm-screen,.xterm-rows{background:#0b0b10!important}"),
                ("no rounded clip", ".agent-frame{border-radius:0!important;overflow:visible!important}.frame-body{overflow:visible!important}"),
                ("no cursor blink", ".xterm-cursor-blink,.xterm .xterm-cursor{animation:none!important}"),
                ("no backdrop blur", ".agent-frame,.frame-head{backdrop-filter:none!important;-webkit-backdrop-filter:none!important}"),
                ("no shadows/transitions", ".agent-frame{box-shadow:none!important;transition:none!important}"),
                ("no world will-change", ".canvas-world{will-change:auto!important}"),
                ("frames contained", ".agent-frame{contain:strict}"),
            ]
        };
        let mut res = Vec::new();
        for (name, c) in &exps {
            if !c.is_empty() {
                pg.js(&css(c)).await?;
            }
            pg.settled().await?; // the style change is drawn; the fps read after it is the measurement
            res.push(format!("{name}: {} fps", pg.js(FPS_JS).await?));
        }
        if !exps.is_empty() {
            info.insert("experiments".into(), json!(res));
        }
    }
    // the page's WebSocket traffic: frames and bytes per second, each way
    pg.count_ws_frames();
    pg.cdp("Network.enable", json!({})).await?;
    // NO EVENT: the traffic rate is counted over a fixed 3 s window (the subject)
    tokio::time::sleep(Duration::from_secs(3)).await;
    pg.cdp("Network.disable", json!({})).await?;
    let wf = pg.ws_frames();
    let way = |v: (u64, u64)| json!({"frames": rnd(v.0 as f64 / 3.0), "kb": rnd1(v.1 as f64 / 3.0 / 1024.0)});
    info.insert("ws_per_s".into(), json!({"in": way(wf[0]), "out": way(wf[1])}));
    // a stream that is not flowing measures nothing: ~5 lines/s per terminal must reach the
    // page (the off-screen ones are held, not dropped — they still arrive)
    r.insert("stream_flowing".into(), json!(!stream_on || rnd(wf[0].0 as f64 / 3.0) >= n as i64 * 3));
    // THE WINDOW
    let b0 = store_bytes(&rig.proj);
    let w0 = now_ts();
    let w0i = Instant::now();
    let lines = |p: &Path| std::fs::read(p).map_or(0, |b| String::from_utf8_lossy(&b).lines().count());
    let l0 = lines(&rig.log);
    let (mut lat, mut fps, mut guard, mut sys_samples): (Vec<f64>, Vec<i64>, Option<String>, Vec<Value>) = (Vec::new(), Vec::new(), None, Vec::new());
    // sample terminals ON SCREEN (an off-screen one is not drawn)
    let onscreen: Vec<String> = pg.js(&format!("{VIS}.map(f=>f.dataset.id)")).await?.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).filter(|v: &Vec<String>| !v.is_empty()).unwrap_or(ids.clone());
    let step = (onscreen.len() / c.samples.max(1)).max(1);
    let sample: Vec<&String> = onscreen.iter().step_by(step).take(c.samples).collect();
    let ro0 = pg.js("window.__ro ?? null").await?;
    let gl0 = pg.js(GL).await?;
    while w0i.elapsed().as_secs_f64() < c.seconds {
        if (store_bytes(&rig.proj) as f64 - b0 as f64) / 1e6 > c.disk_mb {
            guard = Some(format!("the store grew past {} MB — load stopped", py_float(c.disk_mb).trim_end_matches(".0")));
            break;
        }
        fps.push(pg.js(FPS_JS).await?.as_i64().unwrap_or(0));
        if let Some(s) = system_sample(rig.host_pid().unwrap_or(0)).await {
            sys_samples.push(s);
        }
        for cid in &sample {
            // timed IN THE PAGE: stamps the moment the marker is drawn (no polling resolution)
            let mk = format!("MK{}", token_hex3());
            pg.js(&arm(cid, &mk)).await?;
            type_into(pg, cid, &format!(": {mk}")).await?;
            // the page's own change events end the wait (the guard bounds a marker that never draws)
            pg.until(&format!("window.__lat && window.__lat[{}] != null", q(&mk)), 5.0).await?;
            let ms = pg.js(&format!("window.__lat && window.__lat[{}]", q(&mk))).await?;
            lat.push(ms.as_f64().unwrap_or(5000.0));
        }
    }
    let w1 = now_ts();
    let w1i = w0i.elapsed().as_secs_f64();
    let ro1 = pg.js("window.__ro ?? null").await?;
    let gl1 = pg.js(GL).await?;
    let dt = w0i.elapsed().as_secs_f64();
    let d = |k: &str| gl1[k].as_f64().unwrap_or(0.0) - gl0[k].as_f64().unwrap_or(0.0);
    info.insert("webgl_per_s".into(), json!({"renders": rnd(d("r") / dt), "uploads": rnd1(d("u") / dt), "upload_mpx": rnd1(d("px") / dt / 1e6)}));
    if !ro0.is_null() {
        info.insert("resize_observer_per_s".into(), json!(rnd((ro1.as_f64().unwrap_or(0.0) - ro0.as_f64().unwrap_or(0.0)) / w1i)));
    }
    let b1 = store_bytes(&rig.proj);
    let l1 = lines(&rig.log);
    let secs = w1i;
    let rows = row_stats(&rig.proj, w0, w1).await?;
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let nrows = rows["rows"].as_f64().unwrap_or(0.0);
    let by_kind: Map<String, Value> = rows["by_kind"].as_array().into_iter().flatten().map(|kv| (kv[0].as_str().unwrap_or("null").to_string(), json!(rnd1(kv[1].as_f64().unwrap_or(0.0) / secs)))).collect();
    let peak = |f: &dyn Fn(&Value) -> f64| sys_samples.iter().map(f).fold(f64::MIN, f64::max);
    info.insert(
        "load".into(),
        json!({
            "n": n, "seconds": rnd1(secs), "disk_guard": guard,
            "echo_ms": if lat.is_empty() { Value::Null } else { json!({"p50": rnd(median(&lat)), "p95": rnd(p95(&lat)), "max": rnd(lat[lat.len() - 1]), "n": lat.len()}) },
            "fps": if fps.is_empty() { Value::Null } else { json!({"min": fps.iter().min(), "avg": rnd(fps.iter().sum::<i64>() as f64 / fps.len() as f64)}) },
            "store_mb_per_s": (((b1 as f64 - b0 as f64) / 1e6 / secs) * 1000.0).round_ties_even() / 1000.0,
            "store_mb_total": rnd1(b1 as f64 / 1e6),
            "rows_per_s": rnd(nrows / secs),
            "rows_by_kind_per_s": by_kind,
            "top_calls": rows["top_calls"], "top_settled": rows["top_settled"],
            "host_lines_per_s": rnd(l1.saturating_sub(l0) as f64 / secs),
            "system": sys_samples.get(sys_samples.len() / 2),
            "system_peak": if sys_samples.is_empty() { Value::Null } else { json!({
                "load": peak(&|x| x["load"][0].as_f64().unwrap_or(0.0)),
                "cpu_total_pct": peak(&|x| x["cpu_total_pct"].as_f64().unwrap_or(0.0)) as i64,
                "gpu_pct": peak(&|x| x["gpu_pct"].as_f64().unwrap_or(0.0)) as i64}) },
        }),
    );
    r.insert("no_disk_guard".into(), json!(guard.is_none()));
    // the kernel's execution rows are RAM-only (`kernel_memory`, owner 2026-10-09): none
    // of the load's calls may reach memory.db
    r.insert("no_kernel_rows_on_disk".into(), json!(nrows == 0.0));
    r.insert("echoes_seen".into(), json!(!lat.is_empty() && lat[lat.len() - 1] < 5000.0));
    rig.close_page(rp).await?;
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let c = cfg();
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let cells = seeds(c.n);
    let ids: Vec<String> = cells.iter().map(|c| c["id"].as_str().unwrap_or("").to_string()).collect();
    // the stream each terminal runs: a timestamp every 200 ms (~5 lines/s), in any shell —
    // and it READS its input: a Windows console echoes typed keys only to a program reading
    // them, and the echo is what the latency check waits for
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::write(rig.proj.join("ticker.py"), TICKER)?;
    let mut r = Map::new();
    let mut info = Map::new();
    info.insert("n".into(), json!(c.n));
    info.insert("bg".into(), json!(c.with_bg));
    let res = async {
        rig.init(&cells, &[], false).await?;
        info.insert("shells_started".into(), json!(start_shells(&rig, &ids).await?));
        run(&mut rig, &c, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    println!("{}", serde_json::to_string_pretty(&Value::Object(info.clone()))?);
    let ok = r.values().all(truthy);
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info));
    Ok(rig.finish(ok, &if ok { "measured".to_string() } else { format!("failed: {}", failed.join(", ")) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_half_to_even_and_median_is_the_middle() {
        assert_eq!(rnd(2.5), 2);
        assert_eq!(rnd(3.5), 4);
        assert_eq!(rnd1(0.25), 0.2);
        assert_eq!(median(&[1.0, 2.0, 4.0, 10.0]), 3.0);
        assert_eq!(median(&[5.0]), 5.0);
        let v: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(p95(&v), 19.0);
        assert_eq!(p95(&[7.0]), 7.0); // int(0.95) - 1 = -1: the last
        assert_eq!(py_float(2.0), "2.0");
        assert_eq!(py_float(1.5), "1.5");
    }

    #[test]
    fn the_cells_tile_in_a_square_grid() {
        let cells = seeds(10);
        assert_eq!(cells.len(), 10);
        // cols = int(10 ** 0.5 + 0.999) = 4
        assert_eq!((cells[4]["x"].as_i64(), cells[4]["y"].as_i64()), (Some(20), Some(190)));
        assert_eq!((cells[4]["w"].as_i64(), cells[4]["h"].as_i64()), (Some(240), Some(160)));
        assert_eq!(cells[0]["id"], "exec_bridge_load0000");
        assert_eq!((cells[3]["handler_module"].as_str(), cells[3]["shell"].as_str()), (Some("exec_bridge.tools"), Some("login")));
        assert_eq!(seeds(1)[0]["x"], 20);
    }

    #[test]
    fn the_arm_script_names_the_cell_and_the_marker_once_each() {
        let a = arm("cell_load0001", "MKabc123");
        assert!(a.starts_with("(()=>{const cid=\"cell_load0001\", mk=\"MKabc123\";"));
        assert!(!a.contains("%s") && a.contains(TEXT) && a.ends_with("d.dispose(); } });})()"));
        assert!(TEXT.contains("+'\\n';}"));
    }

    #[test]
    fn a_profile_ranks_self_time() {
        let p = json!({"nodes": [{"id": 1, "callFrame": {"functionName": "", "url": "http://h/a.js", "lineNumber": 3}},
                                 {"id": 2, "callFrame": {"functionName": "f", "url": "x/y.js", "lineNumber": 9}}],
                       "samples": [1, 2, 2, 2], "timeDeltas": [1000, 1000, 1000, 1000]});
        assert_eq!(profile_top(&p), vec!["f y.js:9: 75.0%".replace("f y.js:9: 75.0%", " 75.0% f y.js:9"), " 25.0% (anon) a.js:3".to_string()]);
    }

    #[test]
    fn a_trace_keeps_the_busy_threads_top_events() {
        let ev = vec![
            json!({"ph": "M", "name": "thread_name", "pid": 1, "tid": 2, "args": {"name": "Main"}}),
            json!({"ph": "X", "pid": 1, "tid": 2, "name": "Layout", "dur": 400_000}),
            json!({"ph": "X", "pid": 1, "tid": 2, "name": "Layout", "dur": 100_000}),
            json!({"ph": "X", "pid": 1, "tid": 2, "name": "Paint", "dur": 50_000}),
            json!({"ph": "X", "pid": 1, "tid": 3, "name": "Idle", "dur": 1000}),
        ];
        let t = trace_top(&ev, 2.0);
        assert_eq!(t["Main"], json!(["Layout: 500 ms", "Paint: 50 ms"]));
        assert!(t.get("3").is_none(), "{t:?}");
    }

    #[test]
    fn the_store_is_the_db_its_wal_and_shm() {
        let d = fantastic_e2e::oslayer::mkdtemp("e2e-unit-load-").unwrap();
        std::fs::create_dir_all(d.join(".fantastic")).unwrap();
        std::fs::write(d.join(".fantastic/memory.db"), [0u8; 10]).unwrap();
        std::fs::write(d.join(".fantastic/memory.db-wal"), [0u8; 5]).unwrap();
        assert_eq!(store_bytes(&d), 15);
        let _ = std::fs::remove_dir_all(d);
    }
}
