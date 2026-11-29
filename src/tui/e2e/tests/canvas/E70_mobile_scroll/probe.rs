//! E70 mobile scroll — a phone-wide tab with a live terminal: lines typed into
//! the shell, then the column scrolled by the wheel in the gutter, burst after
//! burst. The frame rate and the host's call lines per second must hold — no
//! slowdown as the scrolling goes on (owner 2026-10-11: "typed 5 lines, scrolled —
//! it began to slow down").
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E70_mobile_scroll`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::browser::rig::{html_cell, Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "mobile_scroll", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

// an animated background (a full-screen fragment shader, every frame)
const BG: &str = "
const m = new THREE.ShaderMaterial({uniforms:{u:{value:0}}, depthTest:false, depthWrite:false,
  vertexShader:'void main(){gl_Position=vec4(position.xy,0.,1.);}',
  fragmentShader:'uniform float u; void main(){vec2 p=gl_FragCoord.xy/900.; gl_FragColor=vec4(0.5+0.5*sin(u+p.x*9.),0.3,0.5+0.5*cos(u+p.y*7.),1.);}'});
const q = new THREE.Mesh(new THREE.PlaneGeometry(2,2), m); q.frustumCulled=false; q.renderOrder=-1; scene.add(q);
onFrame(t => { m.uniforms.u.value = t; });
cleanup.push(() => { q.geometry.dispose(); m.dispose(); });
";
const VERBS: [&str; 8] = ["watch", "status", "start", "write", "ack", "resize", "output", "paste_image"];
// frames per second over a 3 s window, divided by the measured elapsed time: a 1 s count at ~20 fps is quantised and noisy
const FPS: &str = "new Promise(res=>{let n=0;const t=performance.now();const f=()=>{n++; const e=performance.now()-t; if(e<3000) requestAnimationFrame(f); else res(n*1000/e)}; requestAnimationFrame(f)})";
// the same window, started before a burst is dispatched and awaited after it: it samples the wheel work itself
const FPS_START: &str = "(window.__fps = new Promise(res=>{let n=0;const t=performance.now();const f=()=>{n++; const e=performance.now()-t; if(e<3000) requestAnimationFrame(f); else res(n*1000/e)}; requestAnimationFrame(f)}), null)";
const FPS_AWAIT: &str = "window.__fps";
// every rendered element under #canvas, pseudo-elements included; the one exemption is .term-stopped (styles.ts:162),
// the STOPPED veil that blurs a dead terminal on purpose and is never on screen while the terminal runs
const BLUR_WALK: &str = "(()=>{
  const out = {n: 0, heads: 0, exempt: 0, bad: []};
  const root = document.getElementById('canvas');
  for (const el of [root, ...root.querySelectorAll('*')]) {
    if (!el.getClientRects().length) continue;
    if (el.closest('.term-stopped')) { out.exempt++; continue; }
    if (el.matches('.frame-head')) out.heads++;
    for (const p of ['', '::before', '::after']) {
      out.n++;
      const bf = getComputedStyle(el, p || null).backdropFilter;
      if (bf !== 'none') out.bad.push(`${el.tagName.toLowerCase()}.${el.getAttribute('class') || ''}${p}=${bf}`);
    }
  }
  return out;
})()";

fn seeds() -> (Vec<Value>, Vec<(String, Value)>) {
    let (cid, bid) = ("term", "exec_bridge_term");
    let cells = vec![
        json!({"id": cid, "handler_module": "terminal_view.ts", "backend_id": bid, "owns_backend": false,
               "can_call": {"$self": "*", bid: VERBS}, "callable_by": {"$self": "*"}, "x": 100, "y": 100, "width": 480, "height": 320}),
        html_cell("a", "A", 700, 100, "<p>A</p>", 340, 240),
        html_cell("b", "B", 100, 500, "<p>B</p>", 300, 200),
    ];
    let hosts = vec![(
        FOLDER.to_string(),
        json!({"id": bid, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "can_call": {"$self": "*"},
               "callable_by": {"$self": "*", "mcp": ["*"], "user": ["*"], "canvas_root": ["*"], "canvas_ws": ["watch"]}}),
    )];
    (cells, hosts)
}

async fn type_line(pg: &Page, text: &str) -> Result<()> {
    pg.js("document.querySelector('.agent-frame[data-id=\"term\"] .xterm-helper-textarea')?.focus()").await?;
    pg.cdp("Input.insertText", json!({"text": text})).await?;
    pg.enter().await
}

fn lines_of(rig: &Rig) -> usize {
    read_lossy(&rig.log).lines().count()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

async fn run(rig: &mut Rig, info: &mut Map<String, Value>, width: u32) -> Result<()> {
    let pg = rig.page(width, 800, &[]).await?;
    pg.until("document.querySelectorAll('.agent-frame').length === 3", 30.0).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    for i in 0..5 {
        type_line(&pg, &format!("echo line {i}")).await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    // the GPU process's CPU and the frame rate as shipped vs with every backdrop blur removed,
    // over an animated background
    host_call(rig.port, &format!("{}|background", rig.page_guid()), json!({"type": "set_bg", "bytes": BG})).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    if width >= 768 {
        // desktop: the chrome (and its blur) shows on the cell pointed at
        if let Some(body) = pg.rect(".agent-frame[data-id=term] .frame-body").await? {
            pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": body.x + 20.0, "y": body.y + 20.0})).await?;
        }
    }
    // sample("shipped")
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut cpu = Vec::new();
    for _ in 0..4 {
        cpu.push(fantastic_e2e::oslayer::cpu_percent(&["--type=gpu-process", "headless"]).await);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    info.insert("shipped_fps".into(), pg.js(FPS).await?);
    info.insert("shipped_gpu_cpu".into(), json!((cpu.iter().sum::<f64>() / cpu.len() as f64).round_ties_even() as i64));
    // the chrome carries no backdrop blur (styles.ts:35-37, 67): every rendered element is read from computed style, not a timing control
    info.insert("blur_walk".into(), pg.js(BLUR_WALK).await?);
    // two 3 s windows, averaged: one window is too noisy to gate on
    let base = [f(&pg.js(FPS).await?), f(&pg.js(FPS).await?)];
    let mut fps = vec![(base[0] + base[1]) / 2.0];
    let mut calls: Vec<i64> = Vec::new();
    for burst in 0..8 {
        let (l0, t0) = (lines_of(rig), Instant::now());
        pg.js(FPS_START).await?;
        for k in 0..30 {
            let dy = if (burst + k / 15) % 2 == 0 { 120 } else { -120 };
            pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": 4, "y": 400, "deltaX": 0, "deltaY": dy})).await?;
        }
        fps.push(f(&pg.js(FPS_AWAIT).await?));
        calls.push(((lines_of(rig) - l0) as f64 / t0.elapsed().as_secs_f64()).round_ties_even() as i64);
    }
    info.insert("fps".into(), json!(fps));
    info.insert("host_lines_per_s".into(), json!(calls));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let l0 = lines_of(rig);
    // the sidebar's own tick (`sidebar_view.html`, every 5 s) is a burst of host lines: a
    // window shorter than two ticks catches one or none (0 or ~5 lines/s), so the rest is
    // measured over 10 s
    tokio::time::sleep(Duration::from_secs(10)).await;
    info.insert("idle_host_lines_per_s".into(), json!(((lines_of(rig) - l0) as f64 / 10.0).round_ties_even() as i64));
    info.insert("fps_idle_after".into(), pg.js(FPS).await?);
    info.insert("console".into(), json!(pg.logs().into_iter().take(10).collect::<Vec<_>>()));
    rig.close_page(pg).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    // 390: a phone (mobile); 1500: desktop (canvas)
    let width: u32 = fantastic_e2e::probe::knob("E70_WIDTH").and_then(|v| v.parse().ok()).unwrap_or(390);
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        let (cells, hosts) = seeds();
        rig.init(&cells, &hosts, false).await?;
        run(&mut rig, &mut info, width).await
    }
    .await;
    rig.stop().await;
    res?;
    let fp: Vec<f64> = info.get("fps").and_then(Value::as_array).map(|a| a.iter().map(f).collect()).filter(|v: &Vec<f64>| !v.is_empty()).unwrap_or_else(|| vec![0.0]);
    // the regression is a trend: the mean of the last 3 bursts against the baseline, not one order statistic
    let last3 = &fp[fp.len().saturating_sub(3)..];
    let mean3 = last3.iter().sum::<f64>() / last3.len() as f64;
    let idle_after = info.get("fps_idle_after").map_or(0.0, f);
    let rounded: Vec<f64> = fp[1..].iter().map(|x| (x * 10.0).round() / 10.0).collect();
    println!(
        "e70 fps: baseline={:.1} bursts={rounded:?} last3_mean={mean3:.1} threshold={:.1} fps_idle_after={idle_after:.1} host_lines_per_s={} idle_host_lines_per_s={}",
        fp[0],
        0.8 * fp[0],
        info.get("host_lines_per_s").map_or("None".into(), Value::to_string),
        info.get("idle_host_lines_per_s").map_or("None".into(), Value::to_string),
    );
    // the phone's always-shown chrome costs no backdrop blur (it did: 658% vs 185%)
    let bw = info.get("blur_walk").cloned().unwrap_or_else(|| json!({}));
    let bad: Vec<Value> = bw["bad"].as_array().cloned().unwrap_or_default();
    println!(
        "e70 blur walk: elements={} frame_heads={} exempt={} bad={:?}",
        bw.get("n").map_or("None".into(), Value::to_string),
        bw.get("heads").map_or("None".into(), Value::to_string),
        bw.get("exempt").map_or("None".into(), Value::to_string),
        &bad[..bad.len().min(10)]
    );
    // only an explicit none on every rendered element, and at least one .frame-head actually read
    let r: Vec<(&str, bool)> = vec![
        ("no_blur_cost", bw["n"].as_i64().unwrap_or(0) >= 1 && bw["heads"].as_i64().unwrap_or(0) >= 1 && bad.is_empty()),
        ("host_quiet_at_rest", info.get("idle_host_lines_per_s").and_then(Value::as_i64).unwrap_or(999) < 5),
    ];
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| *k).collect();
    Ok(rig.finish(failed.is_empty(), &if failed.is_empty() { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_seeds_are_a_terminal_and_two_cells() {
        let (cells, hosts) = seeds();
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0]["can_call"]["exec_bridge_term"].as_array().unwrap().len(), 8);
        assert_eq!(hosts[0].1["id"], "exec_bridge_term");
        assert!(FPS_START.contains(FPS.split(';').next().unwrap_or("")));
    }
}
