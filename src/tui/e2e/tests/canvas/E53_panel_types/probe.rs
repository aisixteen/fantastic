//! E53 panel_types — html, GL, terminal, stream, set-up: render + survive reloads.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E53_panel_types`.

use fantastic_e2e::browser::rig::{html_cell_default, spot, Rig};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "panel_types", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

// every terminal's buffer, as text
const TERM_TEXT: &str = "((()=>[...document.querySelectorAll('.agent-frame .frame-body')].map(f=>{const t=f.xterm; if(!t) return ''; const b=t.buffer.active; let s=''; for(let i=0;i<b.length;i++){const l=b.getLine(i); if(l) s+=l.translateToString(true)+' ';} return s;}).join(' '))())";

const IDS: &str = "[...document.querySelectorAll('.agent-frame')].map(f=>f.dataset.id).sort()";

async fn drive(rig: &mut Rig) -> Result<(Value, Vec<Value>, Vec<String>, Value)> {
    let seconds = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let url = rig.url.clone();
    let rp = rig.page(1800, 1000, &[]).await?;
    spot(&rp, 700.0, 450.0, "terminal").await?;
    rp.until("!!document.querySelector('.agent-frame .xterm')", 20.0).await?;
    // keys register only once the shell has loaded (owner 2026-10-13): its
    // prompt drawn, not a guessed wait
    rp.until(&format!("{TERM_TEXT}.trim().length > 0"), 30.0).await?;
    rp.js("document.querySelector('.agent-frame .xterm textarea')?.focus()").await?;
    rp.cdp("Input.insertText", json!({"text": "echo MARK-53"})).await?;
    rp.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13})).await?;
    // the shell echoed it (a reload before that has nothing to replay)
    let echoed = rp.until(&format!("{TERM_TEXT}.includes('MARK-53')"), 20.0).await?;
    // what the terminal showed before the reloads (a failure's evidence)
    let term_before = rp.js(TERM_TEXT).await?;
    let diag = json!({
        "echoed": echoed,
        "term_before": term_before.as_str().unwrap_or("").trim().chars().take(600).collect::<String>(),
        "overlay_before": rp.js("[...document.querySelectorAll('.term-stopped')].filter(o=>!o.hidden).map(o=>o.textContent.trim()).join(' | ')").await?,
    });
    spot(&rp, 1250.0, 450.0, "stream").await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    tokio::time::sleep(Duration::from_secs(2)).await; // the loader's flush lands before any reload
    let before = rp.js(IDS).await?;
    let n_before = before.as_array().map_or(0, Vec::len);
    let mut seen = Vec::new();
    for _ in 0..2 {
        rp.open(&url).await?;
        rp.until(&format!("document.querySelectorAll('.agent-frame').length >= {n_before}"), seconds).await?;
        tokio::time::sleep(Duration::from_secs(3)).await;
        let term_text = rp.js(TERM_TEXT).await?;
        seen.push(json!({
            "ids": rp.js(IDS).await?,
            "term": rp.js(&format!("{TERM_TEXT}.includes('MARK-53')")).await?,
            "html": rp.js("[...document.querySelectorAll('.agent-frame iframe')].some(f=>{try{return f.contentDocument.body.innerText.includes('html-53')}catch(e){return false}})").await?,
            "stream": rp.js("!!document.querySelector('.stream-view')").await?,
            "term_text": term_text.as_str().unwrap_or("").trim().chars().take(300).collect::<String>(),
            "overlay": rp.js("[...document.querySelectorAll('.term-stopped')].filter(o=>!o.hidden).map(o=>o.textContent.trim()).join(' | ')").await?,
        }));
    }
    let errors: Vec<String> = rp.logs().into_iter().filter(|e| !e.contains("WebGL") && e.contains("EXC")).collect();
    rig.close_page(rp).await?;
    Ok((before, seen, errors, diag))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let cells = [
        html_cell_default("h1", "Panel", 700, 60, "<p id='x'>html-53</p>"),
        json!({"id": "g1", "handler_module": "gl_agent.ts", "display_name": "Scene", "x": 1100, "y": 60, "width": 280,
               "height": 200, "gl_source": "scene.add(new THREE.Mesh(new THREE.PlaneGeometry(1,1)));"}),
    ];
    rig.init(&cells, &[], false).await?;
    let res = drive(&mut rig).await;
    rig.stop().await;
    let (before, seen, errors, diag) = res?;
    rig.summary.insert("before".into(), before.clone());
    rig.summary.insert("after".into(), json!(seen));
    rig.summary.insert("errors".into(), json!(errors));
    rig.summary.insert("terminal".into(), diag);
    let n = before.as_array().map_or(0, Vec::len);
    println!("frames {before} · after reloads {} · errors {:?}", Value::Array(seen.clone()), &errors[..errors.len().min(3)]);
    let ok = seen.iter().all(|s| s["ids"] == before && fantastic_e2e::value::truthy(&s["term"]) && fantastic_e2e::value::truthy(&s["html"]) && fantastic_e2e::value::truthy(&s["stream"])) && errors.is_empty();
    Ok(rig.finish(ok, &format!("{n} kinds of cell, same after 2 reloads, terminal replay + html + stream intact: {}", if ok { "True" } else { "False" })))
}
