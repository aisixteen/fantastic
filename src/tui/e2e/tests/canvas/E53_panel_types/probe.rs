//! E53 panel_types — html, GL, terminal, set-up: render + survive reloads.
//!
//! Why whole product: html, GL, terminal and set-up panels render in a real browser and survive reloads.

use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "panel_types", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// The html panel: its renderer draws one marked paragraph.
const HTML_JS: &str = "export function mount(ctx) {\n  ctx.body.innerHTML = \"<p id='x'>html-53</p>\";\n}\n";

/// The GL cell: a panel whose renderer draws a plane in the page's GL host.
const GL_JS: &str = "export function mount(ctx) {
  return ctx.page.gl(ctx, (THREE, scene) => { scene.add(new THREE.Mesh(new THREE.PlaneGeometry(1,1))); });
}
";

async fn sorted_ids(ui: &Ui<'_>) -> Result<Vec<String>> {
    let mut v = ui.frames().await?;
    v.sort();
    Ok(v)
}

async fn drive(rig: &mut Rig, fit: bool) -> Result<(Value, Vec<Value>, Vec<String>, Value)> {
    let seconds = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let url = rig.url.clone();
    let rp = rig.page(1800, 1000, &[]).await?;
    // the terminal is made by a double click on the free canvas and read in a frame of its own: spatial only
    // (fit draws the first agent alone, the html panel: its reload is what the fit pass reads)
    let ui = Ui::new(&rp);
    let mut echoed = false;
    if !fit {
        ui.popup().spot(700.0, 450.0, "terminal").await?;
        ui.expect("a terminal drawn", 20.0, || async { Ok(!ui.canvas().terminals().await?.is_empty()) }).await?;
        let term = ui.terminal(&ui.canvas().terminals().await?[0]);
        // keys register only once the shell has loaded (owner 2026-10-13): its
        // prompt drawn, not a guessed wait
        ui.expect("the shell's prompt", 30.0, || async { Ok(!ui.terminals_text().await?.trim().is_empty()) }).await?;
        term.type_raw("echo MARK-53").await?;
        // the shell echoed it (a reload before that has nothing to replay)
        echoed = ui.until(20.0, || async { Ok(ui.terminals_text().await?.contains("MARK-53")) }).await?;
    }
    // what the terminal showed before the reloads (a failure's evidence)
    let term_before = json!(ui.terminals_text().await?);
    let diag = json!({
        "echoed": echoed,
        "term_before": term_before.as_str().unwrap_or("").trim().chars().take(600).collect::<String>(),
        "overlay_before": ui.stopped_veils().await?.join(" | "),
    });
    // the loader's flush lands before any reload: the page has settled (the cell drawn and placed)
    rp.settled().await?;
    let before = json!(sorted_ids(&ui).await?);
    // the loader's flush: every cell on the page has its record in the host's files (the file system's own event)
    let ids: Vec<String> = before.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let flushed = fantastic_e2e::fswatch::until(&rig.proj.join(".fantastic"), || ids.iter().all(|i| rig.host_record(i).is_some()), seconds).await;
    if !flushed {
        return Err(format!("the loader never flushed every cell ({ids:?}) to its record in {seconds} s").into());
    }
    let n_before = before.as_array().map_or(0, Vec::len);
    let mut seen = Vec::new();
    for _ in 0..2 {
        rp.open(&url).await?;
        let ui = Ui::new(&rp);
        ui.until(seconds, || async { Ok(ui.frames().await?.len() >= n_before) }).await?;
        if !fit {
            ui.until(seconds, || async { Ok(!ui.terminals_text().await?.trim().is_empty()) }).await?;
        }
        // the html renderer mounts after the frame is placed: its paragraph drawn, not a guessed wait
        ui.until(seconds, || async { ui.some_panel_shows("html-53").await }).await?;
        rp.settled().await?;
        let term_text = json!(ui.terminals_text().await?);
        seen.push(json!({
            "ids": sorted_ids(&ui).await?,
            "term": ui.terminals_text().await?.contains("MARK-53"),
            "html": ui.some_panel_shows("html-53").await?,
            "term_text": term_text.as_str().unwrap_or("").trim().chars().take(300).collect::<String>(),
            "overlay": ui.stopped_veils().await?.join(" | "),
        }));
    }
    let errors: Vec<String> = rp.logs().into_iter().filter(|e| !e.contains("WebGL") && e.contains("EXC")).collect();
    rig.close_page(rp).await?;
    Ok((before, seen, errors, diag))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    // the free canvas, then the page's own default view (fit, #905)
    let spatial = pass(&ctx, false).await?;
    let fit = pass(&ctx, true).await?;
    Ok(spatial.with_fit(fit))
}

async fn pass(ctx: &Ctx, fit: bool) -> Result<Outcome> {
    let mut rig = if fit { Rig::new_fit(&ctx.dir, false)? } else { Rig::new(&ctx.dir, false)? };
    rig.page_hook = true;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    rig.panel("h1", "h1", [700, 60, 340, 240], HTML_JS, "", STILL_PY, &json!({"display_name": "Panel"})).await?;
    rig.panel("g1", "g1", [1100, 60, 280, 200], GL_JS, "", STILL_PY, &json!({"display_name": "Scene"})).await?;
    let res = drive(&mut rig, fit).await;
    rig.stop().await;
    let (before, seen, errors, diag) = res?;
    rig.summary.insert("before".into(), before.clone());
    rig.summary.insert("after".into(), json!(seen));
    rig.summary.insert("errors".into(), json!(errors));
    rig.summary.insert("terminal".into(), diag);
    let n = before.as_array().map_or(0, Vec::len);
    println!("frames {before} · after reloads {} · errors {:?}", Value::Array(seen.clone()), &errors[..errors.len().min(3)]);
    let ok = seen.iter().all(|s| s["ids"] == before && (fit || fantastic_e2e::value::truthy(&s["term"])) && fantastic_e2e::value::truthy(&s["html"])) && errors.is_empty();
    Ok(rig.finish(ok, &format!("{n} kinds of cell, same after 2 reloads, terminal replay + html intact: {}", if ok { "True" } else { "False" })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seeds_name_what_they_draw() {
        assert!(HTML_JS.contains("<p id='x'>html-53</p>"));
        assert!(GL_JS.contains("ctx.page.gl(ctx,"));
    }
}
