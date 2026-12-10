//! E71 full return — an agent viewed full, then Esc back to its canvas (owner
//! 2026-10-11: "agent → canvas: for a moment the agents show over the old
//! background"). The order must be: 1) the full agent goes, 2) the background
//! draws, 3) the cells show. Measured in the page, every animation frame: the
//! WebGL draw calls on the background canvas, and whether the world (the cells) is
//! visible — no frame may show a cell before the background's first draw.
//!
//! Why whole product: every animation frame of a real browser is read for the order of the background draw and the cells' visibility on Esc back to the canvas.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "full_return", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const BG: &str = "
const m = new THREE.ShaderMaterial({uniforms:{u:{value:0}}, depthTest:false, depthWrite:false,
  vertexShader:'void main(){gl_Position=vec4(position.xy,0.,1.);}',
  fragmentShader:'uniform float u; void main(){gl_FragColor=vec4(0.6,0.1,0.5+0.3*sin(u),1.);}'});
const q = new THREE.Mesh(new THREE.PlaneGeometry(2,2), m); q.frustumCulled=false; scene.add(q);
onFrame(t => { m.uniforms.u.value = t; });
cleanup.push(() => { q.geometry.dispose(); m.dispose(); });
";
/// The canvas the cells are on.
const CANVAS: &str = "canvas_root";
/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// A white panel showing `t`.
fn white(t: &str) -> String {
    format!("export function mount(ctx) {{\n  ctx.body.innerHTML = \"<div style='background:#fff;height:100%'>{t}</div>\";\n}}\n")
}

// every draw call on the background's canvas, counted
const COUNT_DRAWS: &str = "(()=>{window.__draws=0; for (const C of [window.WebGLRenderingContext, window.WebGL2RenderingContext]) { if (!C) continue;
  for (const f of ['drawArrays','drawElements']) { const o=C.prototype[f]; C.prototype[f]=function(...a){ if (this.canvas && this.canvas.id==='bg') window.__draws++; return o.apply(this,a); }; } }})()";
// from now: one sample per animation frame — the draws so far, and the cells on screen
const WATCH: &str = "(()=>{window.__s=[]; const w=document.querySelector('.canvas-world'); const tick=()=>{
  const shown=[...document.querySelectorAll('.agent-frame')].filter(f=>getComputedStyle(f).visibility==='visible').length;
  window.__s.push([window.__draws, getComputedStyle(w).visibility==='visible' ? shown : 0, document.getElementById('canvas').classList.contains('full-view')]);
  if (window.__s.length<120) requestAnimationFrame(tick); }; requestAnimationFrame(tick); return window.__draws;})()";

/// One round's samples `[draws, cells shown, full view]` read into the round's facts.
fn round_facts(full_draws: &Value, d0: i64, s: &[Value]) -> Value {
    let at = |x: &Value, i: usize| x.get(i).cloned().unwrap_or(Value::Null);
    let shown = |x: &Value| at(x, 1).as_i64().unwrap_or(0);
    let draws = |x: &Value| at(x, 0).as_i64().unwrap_or(0);
    let full = |x: &Value| at(x, 2).as_bool().unwrap_or(false);
    // samples still FULL are before the Esc landed (the full agent itself shows)
    let early = s.iter().filter(|x| shown(x) > 0 && draws(x) == d0 && !full(x)).count();
    let first_cells = s.iter().position(|x| shown(x) > 0 && !full(x));
    let first_draw = s.iter().position(|x| draws(x) > d0);
    let last = s.last().cloned().unwrap_or(Value::Null);
    json!({"full_view_bg_draws_per_300ms": full_draws, "first_bg_draw_frame": first_draw,
           "first_cells_frame": first_cells, "cells_before_bg_frames": early,
           "cells_at_end": at(&last, 1), "full_at_end": at(&last, 2)})
}

async fn run(rig: &mut Rig, info: &mut Map<String, Value>, throttle: f64) -> Result<()> {
    let pg = rig.page(1000, 700, &[]).await?;
    pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": COUNT_DRAWS})).await?;
    pg.until("document.querySelectorAll('.agent-frame').length === 2", 20.0).await?;
    // the canvas's own background (its state), set through its `web_call` as the page does
    let bg = rig.web_call(CANVAS, CANVAS, json!({"type": "bg", "source": BG})).await?;
    info.insert("bg_set".into(), json!(bg.get("bg").is_some() && bg.get("error").is_none()));
    // the old document is marked, so the new one (its mark gone) is told from it
    pg.js("window.__stale = true; location.reload()").await?;
    pg.until("!window.__stale && document.querySelectorAll('.agent-frame').length === 2 && window.__draws > 0", 20.0).await?;
    // a slow machine: the CPU throttled (the order must hold however long each step takes)
    pg.cdp("Emulation.setCPUThrottlingRate", json!({"rate": throttle})).await?;
    for round in 0..3 {
        pg.js("location.hash='#view=a'").await?;
        pg.until("document.getElementById('canvas').classList.contains('full-view')", 10.0).await?;
        pg.settled().await?;
        // MEASUREMENT WINDOW: the draws counted over 300 ms are the quantity (`full_view_bg_draws_per_300ms`)
        let full_draws = pg.js("(()=>{const d=window.__draws; return new Promise(res=>setTimeout(()=>res(window.__draws-d), 300))})()").await?;
        let d0 = pg.js(WATCH).await?.as_i64().unwrap_or(0);
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
        pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
        pg.until("window.__s.length >= 120", 40.0).await?;
        let s = pg.js("window.__s").await?;
        info.insert(format!("round{round}"), round_facts(&full_draws, d0, s.as_array().map_or(&[][..], Vec::as_slice)));
        pg.settled().await?;
    }
    rig.close_page(pg).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let throttle = fantastic_e2e::probe::knob("E71_THROTTLE").and_then(|v| v.parse().ok()).unwrap_or(8.0);
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        rig.panel("a", "e71_a", [100, 100, 300, 200], &white("A"), "", STILL_PY, &json!({"display_name": "A"})).await?;
        rig.panel("b", "e71_b", [500, 300, 300, 200], &white("B"), "", STILL_PY, &json!({"display_name": "B"})).await?;
        run(&mut rig, &mut info, throttle).await
    }
    .await;
    rig.stop().await;
    res?;
    let rounds: Vec<Value> = (0..3).map(|i| info.get(&format!("round{i}")).cloned().unwrap_or_else(|| json!({}))).collect();
    let r: Vec<(&str, bool)> = vec![
        ("bg_set", info.get("bg_set").and_then(Value::as_bool).unwrap_or(false)),
        ("cells_back", rounds.iter().all(|x| x["cells_at_end"] == 2 && x["full_at_end"] == false)),
        (
            "no_cell_before_bg",
            rounds.iter().all(|x| x.get("cells_before_bg_frames").map_or(1, |v| v.as_i64().unwrap_or(1)) == 0 && !x["first_bg_draw_frame"].is_null()),
        ),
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
    fn a_cell_before_the_first_draw_is_counted_and_the_first_frames_are_found() {
        // [draws, cells shown, full view]
        let s = [json!([5, 0, true]), json!([5, 2, false]), json!([6, 2, false])];
        let f = round_facts(&json!(4), 5, &s);
        assert_eq!(f["cells_before_bg_frames"], 1);
        assert_eq!(f["first_bg_draw_frame"], 2);
        assert_eq!(f["first_cells_frame"], 1);
        assert_eq!((f["cells_at_end"].clone(), f["full_at_end"].clone()), (json!(2), json!(false)));
        let ok = round_facts(&json!(0), 5, &[json!([6, 2, false])]);
        assert_eq!(ok["cells_before_bg_frames"], 0);
        assert!(round_facts(&json!(0), 5, &[])["first_bg_draw_frame"].is_null());
        assert!(white("A").contains("<div style='background:#fff;height:100%'>A</div>"));
    }
}
