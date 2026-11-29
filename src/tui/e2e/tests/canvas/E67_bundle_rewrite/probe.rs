//! E67 bundle_rewrite — the owner's tip-3 run, scripted (2026-10-09: a coding
//! agent made a python agent, rewrote it, bundled it — and its panel stayed the
//! starter's, calling verbs that were gone; the bundle was not placeable):
//!
//! a) double-click → `python agent` places `py_<hex>_1` with the starter's panel;
//! b) ONE save rewrites agent.py, bundle.yaml (its verbs: `scan` only) and
//!    panel.html (a button calling `scan`) — as an agent rewriting a bundle does;
//! c) the placed panel re-renders to the NEW body, its cell is granted `scan`, and a
//!    click on the panel's button reaches `scan` on the host;
//! d) the folder copied to a new name (`dash_release`) is a tile in the popup's
//!    `host · bundles` group;
//! e) that tile places `dash_release_1`, its panel the new one, its button working;
//! f) panel.html ALONE rewritten (code and verbs unchanged): the placed panel
//!    re-renders to that body — a view whose record is unchanged still redraws.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E67_bundle_rewrite`.

use fantastic_e2e::browser::dev_surface::py;
use fantastic_e2e::oslayer::read_lossy;
use fantastic_e2e::browser::rig::{spot, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "bundle_rewrite", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const RELEASE: &str = "dash_release";
const AGENT_PY: &str = "import fantastic_agent as fa


def scan(p):
    return {\"files\": 2, \"lines\": 46}


fa.serve({\"scan\": scan})
";
const BUNDLE_YAML: &str = "base: py_agent
sentence: A project dashboard (E67) — one verb, scan.
command: [__PY__, agent.py]
verbs:
  scan: {doc: \"Count the project's files and lines. Returns {files, lines}.\", schema: {type: object}}
record:
  inherit_env: [PATH]
  view: {kind: html, bytes_file: panel.html, calls: [scan, watch]}
";
// the button fills the panel's top-left: a click at a known spot
const PANEL: &str = "<style>body{margin:0} #go{position:fixed;left:0;top:0;width:220px;height:60px}</style>
<button id=go>SCAN-E67</button><pre id=out></pre>
<script>
const AGENT = \"{{agent}}\";
document.getElementById(\"go\").onclick = async () => { const r = await fantastic.send(AGENT, {type: \"scan\"}); document.getElementById(\"out\").textContent = JSON.stringify(r); };
</script>
";

fn calls_to(rig: &Rig, agent: &str, verb: &str) -> usize {
    let re = Regex::new(&format!(r"^\[\d+\] {} call {}\b", regex::escape(agent), verb)).expect("a valid pattern");
    read_lossy(&rig.log).lines().filter(|l| re.is_match(l)).count()
}

fn q(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

/// Click the panel's button; false when the cell's iframe is not on the page.
async fn click_panel(pg: &Page, cell: &str) -> Result<bool> {
    let Some(r) = pg.rect(&format!(".agent-frame[data-id={}] iframe", q(cell))).await? else { return Ok(false) };
    let (x, y) = (r.x + 40.0, r.y + 25.0);
    // point at the cell first (its chrome shows on hover), then click the button
    pg.cdp("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y})).await?;
    pg.mouse("mousePressed", x, y, 1, 0).await?;
    pg.mouse("mouseReleased", x, y, 1, 0).await?;
    Ok(true)
}

/// A click on the panel's button reaches `verb` on `agent` — clicked again while it has
/// not (a freshly drawn panel's script attaches a moment after its body shows; a loaded
/// runner makes that moment long).
async fn click_reaches(pg: &Page, rig: &Rig, cell: &str, agent: &str, verb: &str) -> Result<bool> {
    let before = calls_to(rig, agent, verb);
    for _ in 0..6 {
        click_panel(pg, cell).await?;
        for _ in 0..20 {
            if calls_to(rig, agent, verb) > before {
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    Ok(false)
}

fn srcdoc_has(cell: &str, text: &str) -> String {
    format!("(document.querySelector('.agent-frame[data-id={}] iframe')?.srcdoc||'').includes({})", q(cell), q(text))
}

/// `shutil.fantastic_e2e::oslayer::copy_tree(src, dst, ignore=ignore_patterns("__pycache__"))`.
async fn run(rig: &mut Rig, r: &mut Vec<(String, bool)>, info: &mut Map<String, Value>) -> Result<()> {
    let pg = rig.page(1500, 950, &[]).await?;
    let bundles = rig.proj.join(".fantastic").join("bundles");
    // a) the starter, placed
    spot(&pg, 300.0, 260.0, "python agent").await?;
    let ok = pg.until("[...document.querySelectorAll('.agent-frame iframe')].some(f=>(f.srcdoc||'').includes('python agent'))", 30.0).await?;
    let folder = std::fs::read_dir(&bundles).ok().and_then(|rd| {
        let mut v: Vec<_> = rd.flatten().filter(|d| d.file_name().to_string_lossy().starts_with("py_")).map(|d| d.path()).collect();
        v.sort();
        v.into_iter().next()
    });
    r.push(("starter_placed".into(), ok && folder.is_some()));
    let Some(folder) = folder else { return rig.close_page(pg).await };
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let inst = format!("{name}_1");
    let cell = pg
        .js("[...document.querySelectorAll('.agent-frame')].find(f=>(f.querySelector('iframe')?.srcdoc||'').includes('python agent'))?.dataset.id")
        .await?
        .as_str()
        .unwrap_or("")
        .to_string();
    info.insert("bundle".into(), json!(name));
    info.insert("instance".into(), json!(inst));
    info.insert("cell".into(), json!(cell));
    // b) ONE save: code, verbs and panel together
    std::fs::write(folder.join("agent.py"), AGENT_PY)?;
    std::fs::write(folder.join("bundle.yaml"), BUNDLE_YAML.replace("__PY__", &q(&py())))?;
    std::fs::write(folder.join("panel.html"), PANEL)?;
    // c) the placed panel is the new one, granted `scan`, and its click reaches it
    r.push(("panel_rerendered".into(), pg.until(&srcdoc_has(&cell, "SCAN-E67"), 20.0).await?));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let grant = rig.cells().into_iter().find(|c| c["id"] == cell.as_str()).map_or(Value::Null, |c| c["can_call"][&inst].clone());
    info.insert("cell_grant".into(), if fantastic_e2e::value::truthy(&grant) { grant.clone() } else { json!([]) });
    let has = |w: &str| match &grant {
        Value::Array(a) => a.iter().any(|x| x == w),
        Value::String(s) => s.contains(w),
        _ => false,
    };
    r.push(("panel_granted_new_verb".into(), has("scan") && !has("hello")));
    r.push(("panel_click_reaches_new_verb".into(), click_reaches(&pg, rig, &cell, &inst, "scan").await?));
    // f) the panel alone: only the file's content changes
    std::fs::write(folder.join("panel.html"), PANEL.replace("SCAN-E67", "SCAN-E67-PANEL-ONLY"))?;
    r.push(("panel_only_edit_rerendered".into(), pg.until(&srcdoc_has(&cell, "SCAN-E67-PANEL-ONLY"), 20.0).await?));
    std::fs::write(folder.join("panel.html"), PANEL)?;
    pg.until(&format!("!{}", srcdoc_has(&cell, "SCAN-E67-PANEL-ONLY")), 20.0).await?;
    // d) bundled under a new name → a popup tile
    fantastic_e2e::oslayer::copy_tree(&folder, &bundles.join(RELEASE))?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    for c in [1, 2] {
        pg.mouse("mousePressed", 900.0, 200.0, c, 0).await?;
        pg.mouse("mouseReleased", 900.0, 200.0, c, 0).await?;
    }
    pg.until("!!document.querySelector('.action-popup .tile')", 10.0).await?;
    let tiles = pg.js("[...document.querySelectorAll('.action-popup .tile[data-section=bundles] .lb')].map(e=>e.textContent)").await?;
    info.insert("bundle_tiles".into(), tiles.clone());
    r.push(("release_is_a_tile".into(), tiles.as_array().is_some_and(|a| a.iter().any(|t| t == RELEASE))));
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    // e) placed from the popup, working
    spot(&pg, 900.0, 200.0, RELEASE).await?;
    let rel = format!("{RELEASE}_1");
    let placed = pg
        .until("!!document.querySelector('.agent-frame iframe') && [...document.querySelectorAll('.agent-frame iframe')].filter(f=>(f.srcdoc||'').includes('SCAN-E67')).length >= 2", 30.0)
        .await?;
    let rcell = pg
        .js(&format!("[...document.querySelectorAll('.agent-frame')].map(f=>f.dataset.id).find(id=>id!=={} && (document.querySelector('.agent-frame[data-id='+JSON.stringify(id)+'] iframe')?.srcdoc||'').includes('SCAN-E67'))", q(&cell)))
        .await?
        .as_str()
        .unwrap_or("")
        .to_string();
    info.insert("release_cell".into(), json!(rcell));
    r.push(("release_placed".into(), placed && !rcell.is_empty()));
    if !rcell.is_empty() {
        tokio::time::sleep(Duration::from_secs(1)).await; // its panel's script attached, as in (c)
        r.push(("release_click_works".into(), click_reaches(&pg, rig, &rcell, &rel, "scan").await?));
    }
    info.insert("page_errors".into(), json!(pg.logs().into_iter().take(5).collect::<Vec<_>>()));
    rig.close_page(pg).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    let mut r: Vec<(String, bool)> = Vec::new();
    let mut info: Map<String, Value> = Map::new();
    let res: Result<()> = async {
        rig.init(&[], &[], false).await?;
        run(&mut rig, &mut r, &mut info).await
    }
    .await;
    rig.stop().await;
    res?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    let ok = !r.is_empty() && r.iter().all(|(_, v)| *v);
    rig.summary.insert("checks".into(), Value::Object(r.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
    rig.summary.insert("info".into(), Value::Object(info));
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !*v).map(|(k, _)| k.as_str()).collect();
    Ok(rig.finish(ok, &if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_bundle_leaves_pycache_behind() {
        let d = fantastic_e2e::oslayer::mkdtemp("e2e-unit-e67-").unwrap();
        std::fs::create_dir_all(d.join("a/__pycache__")).unwrap();
        std::fs::create_dir_all(d.join("a/sub")).unwrap();
        std::fs::write(d.join("a/agent.py"), "x").unwrap();
        std::fs::write(d.join("a/sub/f"), "y").unwrap();
        std::fs::write(d.join("a/__pycache__/c.pyc"), "z").unwrap();
        fantastic_e2e::oslayer::copy_tree(&d.join("a"), &d.join("b")).unwrap();
        assert!(d.join("b/agent.py").is_file() && d.join("b/sub/f").is_file() && !d.join("b/__pycache__").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_panel_and_the_bundle_keep_their_markers() {
        assert!(PANEL.contains("SCAN-E67") && PANEL.contains("{{agent}}"));
        assert!(BUNDLE_YAML.replace("__PY__", "\"/usr/bin/python3\"").contains("command: [\"/usr/bin/python3\", agent.py]"));
        assert!(srcdoc_has("c1", "t").contains("data-id=\"c1\""));
    }
}
