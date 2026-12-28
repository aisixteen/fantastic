//! E53 panel_types — html, GL, terminal, stream: render + survive reloads.
//!
//! Why whole product: html, GL, terminal and stream panels render in a real browser and survive reloads.
//!
//! It runs once in each Chrome run its registry tag lists (#926), each check named by its run:
//! wide draws frames (the free canvas, then fit); narrow (under 768 px) forces col, which draws
//! every cell as a leaf of the dock: the same cells after the reloads, read as leaves, the
//! terminal's replay in its leaf. Col leaves no free canvas to double-click, so the terminal the
//! narrow run reads is the one the wide run made.
//!
//! Its two passes are the first two cases of its own group (#925, [`case`]): `E53` the free
//! canvas, `E53_fit` the page's own default view (fit).

use super::World;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::group::Case;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::ui_registry::{self, Driver, Run};
use fantastic_e2e::Result;
use serde_json::{json, Value};

/// A program with no verbs and no web handlers: the panel only draws.
const STILL_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";
/// The guard of each wait: E53's old `limits.seconds` (the case's budget covers the whole case).
const WAIT_SECS: f64 = 30.0;

/// The html panel: its renderer draws one marked paragraph.
const HTML_JS: &str = "export function mount(ctx) {\n  ctx.body.innerHTML = \"<p id='x'>html-53</p>\";\n}\n";

/// The GL cell: a panel whose renderer draws a plane in the page's GL host.
const GL_JS: &str = "export function mount(ctx) {
  return ctx.page.gl(ctx, (THREE, scene) => { scene.add(new THREE.Mesh(new THREE.PlaneGeometry(1,1))); });
}
";

/// The cells the page draws, sorted: its frames, or the dock's leaves in col (`col`).
async fn sorted_ids(ui: &Ui<'_>, col: bool) -> Result<Vec<String>> {
    let mut v = if col { ui.leaves().await? } else { ui.frames().await? };
    v.sort();
    Ok(v)
}

/// What every terminal the page draws shows: in frames, or in the dock's leaves in col (`col`).
async fn terms_text(ui: &Ui<'_>, col: bool) -> Result<String> {
    if !col {
        return ui.terminals_text().await;
    }
    let mut all = String::new();
    for id in ui.leaves().await? {
        if let Some(t) = ui.column_terminal(&id).text(None).await? {
            all.push_str(&t);
        }
    }
    Ok(all)
}

/// Whether some renderer the page draws shows `text`: in a frame, or in a leaf of the dock in col (`col`).
async fn shows(ui: &Ui<'_>, col: bool, text: &str) -> Result<bool> {
    if !col {
        return ui.some_panel_shows(text).await;
    }
    for id in ui.leaves().await? {
        if ui.leaf(&id).part("leaf-body").text().await?.is_some_and(|t| t.contains(text)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One run's page, driven: `seconds` ([`WAIT_SECS`], the member's old `limits.seconds`) guards each wait.
async fn drive(rig: &Rig, rp: &Page, fit: bool, col: bool, seconds: f64) -> Result<(Value, Vec<Value>, Vec<String>, Value)> {
    let url = rig.url.clone();
    // the terminal is made by a double click on the free canvas and read in a frame of its own: spatial only
    // (fit draws the first agent alone, the html panel: its reload is what the fit pass reads; col
    // leaves no free canvas: the narrow run reads the terminal the wide run made, in its leaf)
    let ui = Ui::new(rp);
    let mut echoed = false;
    if !fit && !col {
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
    let term_before = json!(terms_text(&ui, col).await?);
    let diag = json!({
        "echoed": echoed,
        "term_before": term_before.as_str().unwrap_or("").trim().chars().take(600).collect::<String>(),
        "overlay_before": ui.stopped_veils().await?.join(" | "),
    });
    // the loader's flush lands before any reload: the page has settled (the cell drawn and placed)
    rp.settled().await?;
    if col {
        // the hook comes at the end of the page's mount
        fantastic_e2e::browser::page_hook::hooked(rp, seconds).await?;
        // the dock is up before its leaves are: every cell the page shows has its leaf (the page's own state says which)
        ui.until(seconds, || async {
            let mut want: Vec<String> = ui.state().await?.shown().into_iter().map(String::from).collect();
            want.sort();
            Ok(!want.is_empty() && sorted_ids(&ui, true).await? == want)
        })
        .await?;
    }
    let before = json!(sorted_ids(&ui, col).await?);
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
        let ui = Ui::new(rp);
        ui.until(seconds, || async { Ok(sorted_ids(&ui, col).await?.len() >= n_before) }).await?;
        if !fit {
            ui.until(seconds, || async { Ok(!terms_text(&ui, col).await?.trim().is_empty()) }).await?;
        }
        // the html renderer mounts after the frame is placed: its paragraph drawn, not a guessed wait
        ui.until(seconds, || async { shows(&ui, col, "html-53").await }).await?;
        rp.settled().await?;
        let term_text = json!(terms_text(&ui, col).await?);
        seen.push(json!({
            "ids": sorted_ids(&ui, col).await?,
            "term": terms_text(&ui, col).await?.contains("MARK-53"),
            "html": shows(&ui, col, "html-53").await?,
            "term_text": term_text.as_str().unwrap_or("").trim().chars().take(300).collect::<String>(),
            "overlay": ui.stopped_veils().await?.join(" | "),
        }));
    }
    let errors: Vec<String> = rp.logs().into_iter().filter(|e| !e.contains("WebGL") && e.contains("EXC")).collect();
    Ok((before, seen, errors, diag))
}

/// One run's verdict: the same cells after each reload, the terminal's replay (but in the fit
/// pass, which makes none) and the html panel intact, and no page exception.
fn verdict(before: &Value, seen: &[Value], errors: &[String], fit: bool) -> bool {
    before.as_array().is_some_and(|a| !a.is_empty()) && seen.iter().all(|s| s["ids"] == *before && (fit || fantastic_e2e::value::truthy(&s["term"])) && fantastic_e2e::value::truthy(&s["html"])) && errors.is_empty()
}

/// Each run its registry tag lists (#926): a Chrome run opens the page at the run's viewport and
/// drives it; a run WebKitGTK drives is not a page of this probe, its note says so. Col is forced
/// under 768 px whatever is chosen, so the fit pass's narrow page is the spatial pass's narrow page.
/// Each check and note is set on the group's world, named by case `c`; the number of checks made.
async fn runs(w: &mut World, c: &Case, fit: bool, test: &str) -> Result<usize> {
    let seconds = WAIT_SECS;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let mut made = 0;
    for run in ui_registry::runs_of(&cfg, &all, test)? {
        let tag = run.name();
        if cfg.driver(run) != Driver::Chrome {
            w.note(c, &format!("{tag} run"), json!("not here: WebKitGTK is driven by its own probe (E88)"));
            continue;
        }
        if fit && run == Run::Narrow {
            w.note(c, &format!("{tag} run"), json!("not here: col is forced under 768 px whatever is chosen (view_mode.js effectiveMode): the spatial pass's narrow run draws this page"));
            continue;
        }
        let rp = w.rig.run_page(&cfg, run, &[]).await?;
        let res = drive(&w.rig, &rp, fit, run == Run::Narrow, seconds).await;
        // closed with its origin's storage cleared: no page after it starts with this one's view (#925)
        reset::clear_page(&mut w.rig, rp).await?;
        let (before, seen, errors, diag) = res?;
        let n = before.as_array().map_or(0, Vec::len);
        println!("{}: {tag}: cells {before} · after reloads {} · errors {:?}", c.id, Value::Array(seen.clone()), &errors[..errors.len().min(3)]);
        let ok = verdict(&before, &seen, &errors, fit);
        w.check(c, &format!("{tag}: {n} kinds of cell, same after 2 reloads, terminal replay + html intact"), ok);
        made += 1;
        w.note(c, &format!("{tag} before"), before);
        w.note(c, &format!("{tag} after"), json!(seen));
        w.note(c, &format!("{tag} errors"), json!(errors));
        w.note(c, &format!("{tag} terminal"), diag);
    }
    Ok(made)
}

/// One pass as a case of the group (#925): the html and GL panels made live by the page's own
/// `create` (no restart), then each Chrome run. `fit`: the page's own default view (#905), whose
/// first agent is the html panel: the reset left no other cell, so it is made first.
///
/// # Errors
/// A panel was refused, a page failed, or no Chrome run made a check (a pass that drew nothing
/// proved nothing).
pub async fn case(w: &mut World, c: &Case, fit: bool) -> Result<()> {
    // the free canvas, or no choice for the page's own default (every page before closed with its storage cleared)
    w.rig.view = (!fit).then(|| "spatial".to_string());
    w.panel("h1", "h1", [700, 60, 340, 240], HTML_JS, STILL_PY, &json!({"display_name": "Panel"})).await?;
    w.panel("g1", "g1", [1100, 60, 280, 200], GL_JS, STILL_PY, &json!({"display_name": "Scene"})).await?;
    let test = w.rig.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if runs(w, c, fit, &test).await? == 0 {
        return Err("no Chrome run of its registry tag drew the page: no check made".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seeds_name_what_they_draw() {
        assert!(HTML_JS.contains("<p id='x'>html-53</p>"));
        assert!(GL_JS.contains("ctx.page.gl(ctx,"));
    }

    #[test]
    fn a_run_holds_the_same_cells_its_replay_and_its_html() {
        let before = json!(["g1", "h1", "t1"]);
        let seen = vec![json!({"ids": ["g1", "h1", "t1"], "term": true, "html": true}); 2];
        assert!(verdict(&before, &seen, &[], false));
        assert!(!verdict(&before, &seen, &["EXC".to_string()], false));
        let no_term = vec![json!({"ids": ["g1", "h1", "t1"], "term": false, "html": true})];
        assert!(!verdict(&before, &no_term, &[], false) && verdict(&before, &no_term, &[], true));
        assert!(!verdict(&json!([]), &[], &[], true));
    }
}
