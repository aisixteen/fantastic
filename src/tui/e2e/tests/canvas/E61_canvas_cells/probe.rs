//! E61 canvas_cells — the canvas with nothing floating (owner 2026-10-08):
//!
//! a) a fresh canvas is its background alone — no top bar, no sidebar, no cell;
//! b) the double-click's `host · coding agents` group lists a coding agent found on
//!    PATH (`user path`), with its full path — a FAKE `claude` this probe puts
//!    first on PATH (no real agent runs);
//! c) its tile starts EXACTLY that program in a terminal cell, interactive (it
//!    echoes what is typed);
//! d) `file tree` is a cell placed from the double-click (the canvas-list cell is
//!    gone from the menu for now, owner 2026-10-09); every agent is a folder in it;
//! e) `new_canvas` on the canvas node makes a PEER canvas, opened by its URL: its
//!    own page records and guid, empty, and its file tree marks the first canvas's
//!    agents as on another canvas (`.elsewhere`);
//! f) a page bundle in that canvas's own folder runs its instance, and an edit of
//!    its bundle.yaml re-renders it live;
//! g) `--headless canvas` is refused (`canvas` is headless already) and leaves the
//!    directory untouched — no `.fantastic`.
//!
//! The Rust twin of `probe.py` (#779 wave 5a). `test.yaml` still runs the Python probe
//! until the canvas phase validates this one; run it by hand with
//! `fantastic-e2e probe src/tui/e2e/tests/canvas/E61_canvas_cells`.

use fantastic_e2e::browser::canvas::host_call;
use fantastic_e2e::browser::dev_surface::{frame_eval, shlex_join};
use fantastic_e2e::browser::rig::{open_tree, Rig};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "canvas_cells", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FAKE: &str = "claude";
const MARK: &str = "FAKE-CODER-READY";
const PEER: &str = "canvas_second";
const FRAMES: &str = "[...document.querySelectorAll('.agent-frame')]";
/// A frame's terminal text, from its buffer.
const READ_TERM: &str = "(f=>{const t=f.querySelector('.frame-body')?.xterm; if(!t) return ''; const b=t.buffer.active; let s=''; for(let i=0;i<b.length;i++){const l=b.getLine(i); if(l) s+=l.translateToString(true)+'\\n';} return s;})(f)";

/// The JS that finds `agent`'s row in a file tree. The selector goes in a JSON string: its own quotes would end a JS string literal.
fn agent_row(agent: &str) -> String {
    format!("document.querySelector({})", serde_json::to_string(&format!(".files-view .ft-row.agent[data-agent=\"{agent}\"]")).expect("json"))
}

/// `pat` with its escape pairs (`\x`) removed holds none of the regex specials.
fn is_literal(pat: &str) -> bool {
    let mut it = pat.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            it.next();
        } else if ".^$*+?{}[]|()".contains(c) {
            return false;
        }
    }
    true
}

/// `\x` -> `x` (the escape pairs undone).
fn unescape(pat: &str) -> String {
    let mut out = String::new();
    let mut it = pat.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(n) = it.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

async fn tile(pg: &Page, x: f64, y: f64, label: &str) -> Result<bool> {
    for c in [1, 2] {
        pg.mouse("mousePressed", x, y, c, 0).await?;
        pg.mouse("mouseReleased", x, y, c, 0).await?;
    }
    pg.until("!!document.querySelector('.action-popup .tile')", 10.0).await?;
    tokio::time::sleep(Duration::from_secs(1)).await; // the coding agents come with the presets
    pg.js_true(&format!("(()=>{{const t=[...document.querySelectorAll('.action-popup .tile')].find(e=>(e.querySelector('.lb')||{{}}).textContent==='{label}'); if(!t) return false; t.dispatchEvent(new MouseEvent('mousedown',{{bubbles:true}})); return true}})()")).await
}

/// Show agent `agent`'s folder in the tree cell `cell`, through the cell's own verb
/// (`<guid>|<cell>`). The agent folders are read from disk by a handful of bridge `list`
/// calls after the tree mounts, so a first `not_found` is asked again for at most `secs`
/// (10 s: a slower walk is a failure); any other refusal ends it.
async fn reveal(port: u16, log: &mut Vec<Value>, guid: &str, cell: &str, agent: &str, secs: f64) -> Result<bool> {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        let a = host_call(port, &format!("{guid}|{cell}"), json!({"type": "reveal", "agent": agent})).await?;
        log.push(json!({"agent": agent, "reply": a})); // every answer, for the run's summary
        if a.get("revealed").is_some() {
            return Ok(true);
        }
        if a["reason"] != "not_found" {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

fn guid_of(f: &Path) -> Value {
    if !f.exists() {
        return Value::Null;
    }
    fantastic_e2e::browser::canvas::yaml_or_empty(f)["guid"].clone()
}

async fn first(rig: &mut Rig, fake: &Path, r: &mut Map<String, Value>, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let (port, url) = (rig.port, rig.url.clone());
    let rp = rig.page(1600, 1000, &[]).await?;
    let pg: &Page = &rp;
    tokio::time::sleep(Duration::from_secs(2)).await;
    // a) nothing floats
    r.insert("bare".into(), pg.js(&format!("!document.getElementById('toolbar') && !document.getElementById('chats') && {FRAMES}.length === 0")).await?);
    // b) the coding agents group, the fake first on PATH
    for c in [1, 2] {
        pg.mouse("mousePressed", 300.0, 300.0, c, 0).await?;
        pg.mouse("mouseReleased", 300.0, 300.0, c, 0).await?;
    }
    pg.until("!!document.querySelector('.action-popup .tile')", 10.0).await?;
    pg.until(&format!("[...document.querySelectorAll('.action-popup .tile')].some(e=>(e.querySelector('.lb')||{{}}).textContent==='{FAKE}')"), 10.0).await?;
    let hint = pg.js(&format!("(()=>{{const t=[...document.querySelectorAll('.action-popup .tile[data-section=coding]')].find(e=>(e.querySelector('.lb')||{{}}).textContent==='{FAKE}'); return t ? t.title : null}})()")).await?;
    // listed by its name alone — no path under or on the tile (owner 2026-10-09)
    r.insert("coding_listed".into(), json!(hint == FAKE));
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    // c) its tile starts exactly that program, interactive
    r.insert("coding_clicked".into(), json!(tile(pg, 300.0, 300.0, FAKE).await?));
    r.insert("coding_runs".into(), json!(pg.until(&format!("{FRAMES}.some(f=>{READ_TERM}.includes('{MARK}'))"), secs).await?));
    pg.js("document.querySelector('.agent-frame .xterm-helper-textarea')?.focus()").await?;
    pg.cdp("Input.insertText", json!({"text": "ping-61"})).await?;
    pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": "\r"})).await?;
    r.insert("coding_echoes".into(), json!(pg.until(&format!("{FRAMES}.some(f=>{READ_TERM}.split('ping-61').length > 2)"), 10.0).await?));
    let cell = pg.js(&format!("{FRAMES}.find(f=>{READ_TERM}.includes('{MARK}'))?.dataset.id")).await?;
    let rec = rig.cells().into_iter().find(|c| c.get("id") == Some(&cell)).unwrap_or_else(|| json!({}));
    r.insert("coding_cell".into(), json!(rec["command"] == json!([fake.to_string_lossy()])));
    let backend = rec["backend_id"].as_str().unwrap_or("").to_string();
    // the exact line: ONE pattern, the shell-joined argv (a Windows path is
    // quoted) with every character literal — unescaped, it is that line
    // (the escaper is rust's, which leaves `-` bare where python's does not)
    let line = shlex_join(&[fake.to_string_lossy().into_owned()]);
    let pats: Vec<String> = rig.host_record(&backend).map(|h| h["allowed"].as_array().cloned().unwrap_or_default()).unwrap_or_default().iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
    let literal = pats.len() == 1 && is_literal(&pats[0]);
    r.insert("coding_exact".into(), json!(literal && unescape(&pats[0]) == line));
    // d) a file tree cell from the double-click: the backend is a folder in it
    let tree = open_tree(pg, 1250.0, 80.0).await?;
    r.insert("tree_cell".into(), json!(tree.is_some()));
    let guid1 = rig.page_guid();
    let listed = match &tree {
        Some(t) if !t.is_empty() => reveal(port, reveal_log, &guid1, t, &backend, 10.0).await? && pg.until(&format!("!!{}", agent_row(&backend)), 10.0).await?,
        _ => false,
    };
    r.insert("tree_lists_backend".into(), json!(listed));
    info.insert("main_backend".into(), json!(backend));
    // e) a peer canvas — the canvas node's `new_canvas`, opened by its URL
    let made = host_call(port, "canvas_root", json!({"type": "new_canvas", "name": "second"})).await?;
    info.insert("new_canvas".into(), made.clone());
    pg.open(&format!("{url}?canvas={}", made["id"].as_str().unwrap_or(""))).await?;
    r.insert("peer_opened".into(), json!(pg.until(&format!("location.search.includes('canvas={PEER}')"), secs).await?));
    pg.until("!!document.getElementById('canvas')", 20.0).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    r.insert("peer_empty".into(), pg.js(&format!("{FRAMES}.length === 0")).await?);
    let tree2 = open_tree(pg, 300.0, 200.0).await?;
    let peer_yaml = rig.proj.join(format!(".fantastic/web/{PEER}/agents/canvas/agent.yaml"));
    let guid2 = guid_of(&peer_yaml);
    // the whole project shows (a superset); the first canvas's agents are on another canvas
    let shown = match (&tree2, guid2.as_str()) {
        (Some(t), Some(g)) if !t.is_empty() && !g.is_empty() => reveal(port, reveal_log, g, t, &backend, 10.0).await? && reveal(port, reveal_log, g, t, PEER, 10.0).await?,
        _ => false,
    };
    let row = agent_row(&backend);
    // marked as another canvas's, and not a live row: no ↗ to open it
    let elsewhere = shown && pg.until(&format!("!!{row}?.classList.contains('elsewhere') && !{row}.querySelector('.go')"), 10.0).await?;
    info.insert(
        "peer_tree".into(),
        pg.js("[...document.querySelectorAll('.files-view .ft-row.agent')].map(e=>e.dataset.agent+(e.classList.contains('elsewhere')?' (elsewhere)':''))").await?,
    );
    r.insert("peer_marks_elsewhere".into(), json!(elsewhere));
    rig.close_page(rp).await?;
    Ok(())
}

async fn body_has(pg: &Page, secs: f64, text: &str) -> Result<bool> {
    for _ in 0..((secs * 2.0) as u64) {
        if frame_eval(pg, "document.body ? document.body.innerText : ''", None).await?.iter().any(|v| v.as_str().is_some_and(|s| s.contains(text))) {
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

async fn second(rig: &mut Rig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let url = rig.url.clone();
    let rp = rig.page(1600, 1000, &[]).await?;
    rp.open(&format!("{url}?canvas={PEER}")).await?;
    let mounted = rp.until("!!document.getElementById('canvas')", 20.0).await?;
    r.insert("peer_mounted".into(), json!(mounted));
    if !mounted {
        // the peer page never drew: record what it logged and showed, instead of two bundle misses
        let logs = rp.logs();
        info.insert("peer_page_logs".into(), json!(&logs[logs.len().saturating_sub(20)..]));
        info.insert("peer_page_state".into(), rp.js("document.readyState + ' ' + location.href + ' ' + (document.body ? document.body.innerHTML.slice(0, 600) : 'no body')").await?);
        r.insert("bundle_runs".into(), json!(false));
        rig.close_page(rp).await?;
        return Ok(());
    }
    r.insert("bundle_runs".into(), json!(body_has(&rp, secs, "card-one").await?));
    rig.close_page(rp).await?;
    Ok(())
}

async fn drive(rig: &mut Rig, fake: &Path, r: &mut Map<String, Value>, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    first(rig, fake, r, info, reveal_log).await?;
    let g1 = guid_of(&rig.proj.join(".fantastic/web/agents/canvas/agent.yaml"));
    let g2 = guid_of(&rig.proj.join(format!(".fantastic/web/{PEER}/agents/canvas/agent.yaml")));
    r.insert("peer_own_records".into(), json!(truthy(&g1) && truthy(&g2) && g1 != g2));
    // f) a page bundle in the peer's own folder, an instance seeded
    rig.stop().await;
    let folder = rig.proj.join(format!(".fantastic/web/{PEER}/bundles/card"));
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("bundle.yaml"), "base: html_agent\nsentence: A card.\nhtml: |\n  <p id=v>card-one</p>\n")?;
    let inst = rig.proj.join(format!(".fantastic/web/{PEER}/agents/canvas/agents/view_root/agents/card_1"));
    std::fs::create_dir_all(&inst)?;
    std::fs::write(inst.join("agent.yaml"), serde_yaml::to_string(&json!({"id": "card_1", "parent_id": "view_root", "handler_module": "card"}))?)?;
    rig.start().await?;
    second(rig, r, info).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.build(&[], None).await?;
    rig.make_home(None, "plug")?;
    // the fake coding agent, FIRST on the host's PATH
    let fake_dir = rig.proj.parent().expect("art dir").join("fakebin");
    std::fs::create_dir_all(&fake_dir)?;
    let fake = fantastic_e2e::oslayer::fake_command(&fake_dir, FAKE, MARK)?;
    let old = std::ffi::OsString::from(fantastic_e2e::probe::knob("PATH").unwrap_or_default());
    let mut paths = vec![fake_dir.clone()];
    paths.extend(std::env::split_paths(&old));
    std::env::set_var("PATH", std::env::join_paths(paths)?);
    // g) both flags together: refused before anything is written
    let bare = rig.proj.parent().expect("art dir").join("refuse");
    std::fs::create_dir_all(&bare)?;
    let both = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new(&rig.binary).args(["--headless", "canvas"]).kill_on_drop(true).current_dir(&bare).envs(rig.env()).output(),
    )
    .await
    .map_err(|_| "--headless canvas did not return in 30 s")??;
    let refused = !both.status.success() && !bare.join(".fantastic").exists();
    rig.init(&[], &[], false).await?;

    let mut r = Map::new();
    r.insert("headless_canvas_refused".into(), json!(refused));
    let mut info = Map::new();
    let said = String::from_utf8_lossy(if both.stderr.is_empty() { &both.stdout } else { &both.stderr }).trim().to_string();
    let cs: Vec<char> = said.chars().collect();
    info.insert("headless_canvas".into(), json!(cs[cs.len().saturating_sub(200)..].iter().collect::<String>()));
    let mut reveal_log = Vec::new();
    let res = drive(&mut rig, &fake, &mut r, &mut info, &mut reveal_log).await;
    rig.stop().await;
    res?;
    info.insert("reveal_log".into(), json!(reveal_log));
    let ok = r.values().all(truthy);
    let failed: Vec<&str> = r.iter().filter(|(_, v)| !truthy(v)).map(|(k, _)| k.as_str()).collect();
    let note = if ok { "all checks pass".to_string() } else { format!("failed: {}", failed.join(", ")) };
    rig.summary.insert("checks".into(), Value::Object(r.clone()));
    rig.summary.insert("info".into(), Value::Object(info));
    Ok(rig.finish(ok, &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_literal_pattern_is_unescaped_to_its_line() {
        assert!(is_literal("/a/b\\.c\\-d"));
        assert!(!is_literal("/a/b.c"));
        assert_eq!(unescape("/a/b\\.c\\-d"), "/a/b.c-d");
    }

    #[test]
    fn the_agent_row_selector_is_one_json_string() {
        assert_eq!(agent_row("x"), "document.querySelector(\".files-view .ft-row.agent[data-agent=\\\"x\\\"]\")");
    }
}
