//! E66 render_fidelity — the shared-WebGL terminal renderer, CHECKED FRAME BY
//! FRAME (owner 2026-10-09: "catch atlas + what rendered to confirm each frame").
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E66_render_fidelity`.
//!
//! K terminals (FIDELITY_K, default 12) on the patched addon (one WebGL context for the
//! page, one shared glyph atlas). Each round every terminal runs a SEEDED glyph/colour
//! sweep (`glyphs.py`, task data run by the shells and left a Python file: copied into the
//! project as it is). Checked: no placeholder-red pixel in any frame; after every round,
//! every terminal equals its fresh redraw (sibling clear, own clear); a lost context
//! recovers every terminal. It reports the atlas.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::rig::{py_typed, Rig, FOLDER};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "render_fidelity", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// Pixels a terminal may change on a redraw: a glyph that overhangs its cell can land a
/// texel column apart (the GPU's own rounding); a STALE glyph is a whole cell wrong.
const TOL: i64 = 64;
const VERBS: [&str; 8] = ["watch", "status", "start", "write", "ack", "resize", "output", "paste_image"];

fn env_or<T: std::str::FromStr>(k: &str, d: T) -> T {
    fantastic_e2e::probe::knob(k).and_then(|v| v.parse().ok()).unwrap_or(d)
}

fn seeds(k: usize) -> (Vec<Value>, Vec<(String, Value)>) {
    let (mut cells, mut hosts) = (Vec::new(), Vec::new());
    for i in 0..k {
        let (cid, bid) = (format!("cell_fid{i:03}"), format!("exec_bridge_fid{i:03}"));
        cells.push(json!({"id": cid, "handler_module": "terminal_view.ts", "backend_id": bid, "owns_backend": false,
                          "can_call": {"$self": "*", bid.clone(): VERBS}, "callable_by": {"$self": "*"},
                          "x": 10 + (i % 4) * 390, "y": 10 + (i / 4) * 300, "width": 380, "height": 290}));
        hosts.push((FOLDER.to_string(), json!({"id": bid, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "can_call": {"$self": "*"},
                                               "callable_by": {"$self": "*", "mcp": ["*"], "user": ["*"], "canvas_root": ["*"], "canvas_ws": ["watch"]}})));
    }
    (cells, hosts)
}

// page-side helpers: a terminal's pixels (its canvas drawn into a 2D canvas), their hash,
// and a per-frame watch for placeholder red over every terminal
const PAGE: &str = r#"
window.__fid = (() => {
  const frames = () => [...document.querySelectorAll('.agent-frame')].filter(f => f.querySelector('.frame-body')?.xterm);
  const canvasOf = f => f.querySelector('.xterm-screen canvas:not(.xterm-link-layer)');
  const scratch = document.createElement('canvas'); const sx = scratch.getContext('2d', { willReadFrequently: true });
  const pixels = f => { const c = canvasOf(f); if (!c || !c.width) return null;
    scratch.width = c.width; scratch.height = c.height; sx.clearRect(0, 0, c.width, c.height); sx.drawImage(c, 0, 0);
    return sx.getImageData(0, 0, c.width, c.height).data; };
  const hash = d => { let h = 2166136261 >>> 0; for (let i = 0; i < d.length; i += 4) { h ^= d[i] | (d[i+1] << 8) | (d[i+2] << 16) | (d[i+3] << 24); h = Math.imul(h, 16777619) >>> 0; } return h; };
  const reds = d => { let n = 0; for (let i = 0; i < d.length; i += 4) if (d[i] > 235 && d[i+1] < 25 && d[i+2] < 25 && d[i+3] > 235) n++; return n; };
  const lit = d => { let n = 0; for (let i = 3; i < d.length; i += 4) if (d[i] > 0) n++; return n; };
  const state = { frames: 0, redFrames: 0, redMax: 0, redWhere: [] , watching: false };
  const watch = () => { if (!state.watching) return; state.frames++;
    for (const f of frames()) { const d = pixels(f); if (!d) continue; const r = reds(d);
      if (r > 0) { state.redFrames++; state.redMax = Math.max(state.redMax, r); if (state.redWhere.length < 20) state.redWhere.push(`${f.dataset.id}:${r}`); } }
    requestAnimationFrame(watch); };
  return {
    ids: () => frames().map(f => f.dataset.id),
    snap: () => Object.fromEntries(frames().map(f => { const d = pixels(f); return [f.dataset.id, d ? { h: hash(d), lit: lit(d), red: reds(d) } : null]; })),
    text: id => { const f = frames().find(x => x.dataset.id === id); const t = f?.querySelector('.frame-body').xterm; if (!t) return '';
      const b = t.buffer.active; let s = ''; for (let i = 0; i < t.rows; i++) { const l = b.getLine(b.viewportY + i); if (l) s += l.translateToString(true) + '\n'; } return s; },
    quiet: () => { for (const f of frames()) { const t = f.querySelector('.frame-body').xterm; t.options.cursorBlink = false; t.options.cursorInactiveStyle = 'none'; t.blur?.(); } },
    clearAtlas: id => { const f = frames().find(x => x.dataset.id === id); f?.querySelector('.frame-body').webgl?.clearTextureAtlas(); },
    watchStart: () => { state.watching = true; requestAnimationFrame(watch); },
    watchStop: () => { state.watching = false; return state; },
    gl: () => ({ ...(globalThis.__fantasticWebgl || {}) }),
    // the pixels of every terminal kept, then how many changed since (any channel)
    keep: () => { window.__kept = Object.fromEntries(frames().map(f => [f.dataset.id, pixels(f)?.slice() ?? null])); return true; },
    changed: () => Object.fromEntries(frames().map(f => { const a = (window.__kept || {})[f.dataset.id], b = pixels(f);
      if (!a || !b || a.length !== b.length) return [f.dataset.id, -1];
      let n = 0; for (let i = 0; i < a.length; i += 4) if (a[i] !== b[i] || a[i+1] !== b[i+1] || a[i+2] !== b[i+2] || a[i+3] !== b[i+3]) n++; return [f.dataset.id, n]; })),
  };
})();
"#;

/// Snapshot until two in a row agree (every terminal drawn and still).
async fn settle(pg: &Page, rounds: usize) -> Result<Value> {
    let mut last = Value::Null;
    for _ in 0..rounds {
        tokio::time::sleep(Duration::from_millis(350)).await;
        let s = pg.js("window.__fid.snap()").await?;
        if s == last {
            return Ok(s);
        }
        last = s;
    }
    Ok(if fantastic_e2e::value::truthy(&last) { last } else { json!({}) })
}

fn q(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

/// `changed()` counts per terminal id (-1 = unreadable).
fn px(ch: &Value, c: &str) -> i64 {
    ch.get(c).and_then(Value::as_i64).unwrap_or(-1)
}

async fn run(rig: &mut Rig, k: usize, rounds: usize, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let rp = rig.page(1600, 1000, &[]).await?;
    let pg: &Page = &rp;
    pg.js(PAGE).await?;
    let ids: Vec<String> = seeds(k).0.iter().map(|c| c["id"].as_str().unwrap_or("").to_string()).collect();
    pg.until(&format!("window.__fid.ids().length >= {k} && window.__fid.ids().every(id => window.__fid.text(id).trim().length > 0)"), 60.0).await?;
    pg.js("window.__fid.quiet()").await?;
    info.insert("renderer".into(), pg.js("(()=>document.querySelector('.agent-frame .xterm-screen canvas:not(.xterm-link-layer)') ? 'canvas' : 'dom')()").await?);
    let mut jobs: Vec<Value> = Vec::new();
    for i in 0..k {
        let bid = format!("exec_bridge_fid{i:03}");
        // its login shell: running a moment after its cell drew its first text
        let mut found = None;
        let mut st = Value::Null;
        for _ in 0..150 {
            st = host_call(rig.port, &bid, json!({"type": "status"})).await?;
            found = st["jobs"].as_array().into_iter().flatten().find(|j| fantastic_e2e::value::truthy(&j["pty"]) && j["status"] == "running").map(|j| j["job_id"].clone());
            if found.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        match found {
            Some(j) => jobs.push(j),
            None => return Err(format!("{bid}: no running shell in 30 s ({st})").into()),
        }
    }
    pg.js("window.__fid.watchStart()").await?;
    let mut mismatches: Vec<String> = Vec::new();
    let mut worst: i64 = 0;
    let mut blank: Vec<String> = Vec::new();
    for rnd in 0..rounds {
        let mk = format!("DONE{rnd:02}");
        // the sweep, then a marker line the probe waits for
        let calls = (0..k).map(|i| {
            let line = format!("{}\r", py_typed(&["glyphs.py", &i.to_string(), &rnd.to_string(), &mk]));
            let (port, bid, job) = (rig.port, format!("exec_bridge_fid{i:03}"), jobs[i].clone());
            async move { host_call(port, &bid, json!({"type": "write", "job_id": job, "data": line})).await }
        });
        for res in futures_util::future::join_all(calls).await {
            res?;
        }
        pg.until(&ids.iter().map(|c| format!("window.__fid.text({}).includes({})", q(c), q(&mk))).collect::<Vec<_>>().join(" && "), 30.0).await?;
        pg.js("window.__fid.quiet()").await?;
        let before = settle(pg, 12).await?;
        for (c, v) in before.as_object().into_iter().flatten() {
            if !fantastic_e2e::value::truthy(v) || v["lit"] == 0 {
                blank.push(format!("r{rnd}:{c}"));
            }
        }
        // ONE terminal clears the SHARED atlas: every sibling must redraw right
        let victim = &ids[rnd % k];
        pg.js("window.__fid.keep()").await?;
        pg.js(&format!("window.__fid.clearAtlas({})", q(victim))).await?;
        settle(pg, 12).await?;
        let ch = pg.js("window.__fid.changed()").await?;
        worst = ch.as_object().into_iter().flat_map(|m| m.values()).filter_map(Value::as_i64).filter(|n| *n >= 0).fold(worst, i64::max);
        for c in &ids {
            if px(&ch, c) < 0 || px(&ch, c) > TOL {
                mismatches.push(format!("r{rnd} sibling-clear by {victim}: {c} ({} px)", ch.get(c).map_or("None".to_string(), Value::to_string)));
            }
        }
        // each terminal against its own fresh redraw
        for c in ids.iter().skip(rnd % 3).step_by(3) {
            pg.js("window.__fid.keep()").await?;
            pg.js(&format!("window.__fid.clearAtlas({})", q(c))).await?;
            settle(pg, 12).await?;
            let n = px(&pg.js("window.__fid.changed()").await?, c);
            worst = worst.max(n);
            if !(0..=TOL).contains(&n) {
                mismatches.push(format!("r{rnd} fresh redraw: {c} ({n} px)"));
            }
        }
    }
    // a LOST context: every terminal back, as it was
    settle(pg, 12).await?;
    pg.js("window.__fid.keep()").await?;
    pg.js("window.__fantasticWebgl.loseContext()").await?;
    tokio::time::sleep(Duration::from_millis(4500)).await; // the addon waits 3 s for a restore, then rebuilds
    let post = settle(pg, 20).await?;
    let ch = pg.js("window.__fid.changed()").await?;
    info.insert("context_loss_changed_px".into(), ch.clone());
    let lost: Vec<&String> = ids.iter().filter(|c| px(&ch, c) < 0 || px(&ch, c) > TOL || !fantastic_e2e::value::truthy(&post[c.as_str()]) || post[c.as_str()]["lit"] == 0).collect();
    let watch = pg.js("window.__fid.watchStop()").await?;
    let gl = pg.js("window.__fid.gl()").await?;
    info.insert("frames_checked".into(), watch["frames"].clone());
    info.insert("red".into(), json!({"frames": watch["redFrames"], "max_px": watch["redMax"], "where": watch["redWhere"]}));
    info.insert("mismatches".into(), json!(mismatches.iter().take(30).collect::<Vec<_>>()));
    info.insert("redraw_worst_px".into(), json!(worst));
    info.insert("blank".into(), json!(blank.iter().take(20).collect::<Vec<_>>()));
    info.insert("after_context_loss_differs".into(), json!(lost));
    let atlas: Map<String, Value> = ["pages", "released", "uploads", "contexts", "renders"].iter().map(|k| ((*k).to_string(), gl.get(*k).cloned().unwrap_or(Value::Null))).collect();
    info.insert("atlas".into(), Value::Object(atlas));
    let upload_px = gl["uploadPx"].as_f64().unwrap_or(0.0);
    info.insert("upload_mb".into(), json!((upload_px * 4.0 / 1e6 * 10.0).round_ties_even() / 10.0));
    r.insert("renderer_webgl".into(), json!(info["renderer"] == "canvas"));
    r.insert("no_red_in_any_frame".into(), json!(watch["frames"].as_i64().unwrap_or(0) > 0 && watch["redFrames"] == 0));
    r.insert("every_terminal_equals_its_fresh_redraw".into(), json!(mismatches.is_empty()));
    r.insert("none_blank".into(), json!(blank.is_empty()));
    r.insert("context_loss_recovers".into(), json!(lost.is_empty() && gl["contexts"].as_i64().unwrap_or(0) >= 2));
    rig.close_page(rp).await?;
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let k: usize = env_or("FIDELITY_K", 12);
    let rounds: usize = env_or("FIDELITY_ROUNDS", 6);
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    std::fs::create_dir_all(&rig.proj)?;
    std::fs::copy(ctx.dir.join("glyphs.py"), rig.proj.join("glyphs.py"))?;
    let (cells, hosts) = seeds(k);
    let mut r = Map::new();
    let mut info = Map::new();
    info.insert("k".into(), json!(k));
    info.insert("rounds".into(), json!(rounds));
    let res = async {
        rig.init(&cells, &hosts, false).await?;
        run(&mut rig, k, rounds, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    println!("{}", serde_json::to_string_pretty(&Value::Object(info.clone()))?);
    let ok = r.values().all(fantastic_e2e::value::truthy);
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !fantastic_e2e::value::truthy(v)).map(|(k, _)| k.as_str()).collect();
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info));
    Ok(rig.finish(ok, &if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) }))
}
