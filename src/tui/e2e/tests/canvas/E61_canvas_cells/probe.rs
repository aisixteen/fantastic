//! E61 canvas_cells — the canvas with nothing floating (owner 2026-10-08):
//!
//! Why whole product: real double-clicks in a real browser open the tile menu, and a fake `claude` first on the real PATH is found by the programs finder.
//!
//! a) a fresh canvas is its background alone — no top bar, no floating bar, no cell (the sidebar
//!    is the page's left column beside the canvas, #904: the double-clicks land on the canvas);
//! b) the double-click's `host · coding agents` group lists a coding agent found on
//!    the login PATH (the `programs` finder), by its name — a FAKE `claude` this probe puts
//!    first on PATH, the host's HOME holding no profile that would put another first (no real agent runs);
//! c) its tile starts EXACTLY that program in a terminal cell, interactive (it
//!    echoes what is typed);
//! d) `file tree` is a cell placed from the double-click (the canvas-list cell is
//!    gone from the menu for now, owner 2026-10-09); every agent is a folder in it,
//!    revealed by clicking the folders open;
//! e) `new_canvas` (the canvas's `web_call`) makes a canvas of its own, opened by its
//!    URL (`?canvas=canvas_second`): its own record and state, empty;
//! f) a py_agent bundle with a renderer runs an instance made on that canvas;
//! g) `--headless canvas` is refused (`canvas` is headless already) and leaves the
//!    directory untouched — no `.fantastic`.

use fantastic_e2e::browser::dev_surface::shlex_join;
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "canvas_cells", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FAKE: &str = "claude";
const MARK: &str = "FAKE-CODER-READY";
const PEER: &str = "canvas_second";
/// The page draws no frame of its canvas, read as its semantic state (#922: the
/// debug page hook, so the rig builds a debug CLI); `canvas`: the canvas the page shows.
async fn empty(pg: &Page, canvas: &str) -> Result<bool> {
    page_hook::hooked(pg, 20.0).await?;
    let s = page_hook::page_state(pg).await?;
    Ok(s.canvas == canvas && s.frames.is_empty())
}

/// The tree cell drawn since `before` (a cell not in it that lists something).
async fn new_tree(ui: &Ui<'_>, before: &[String]) -> Result<Option<String>> {
    for c in ui.canvas().cells().await? {
        if !before.contains(&c) && ui.tree(&c).lists_anything().await? {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// The terminal cell whose screen holds `text`, if one does.
async fn term_with(ui: &Ui<'_>, text: &str) -> Result<Option<String>> {
    for id in ui.canvas().terminals().await? {
        if ui.terminal(&id).text(None).await?.is_some_and(|t| t.contains(text)) {
            return Ok(Some(id));
        }
    }
    Ok(None)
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

/// Every job agent `id` (an exec agent) runs: its `[command, ...args]`.
fn job_lines(status: &Value) -> Vec<Value> {
    status["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|j| {
            let mut argv = vec![j["command"].clone()];
            argv.extend(j["args"].as_array().cloned().unwrap_or_default());
            Value::Array(argv)
        })
        .collect()
}

async fn first(rig: &mut Rig, fake: &Path, r: &mut Map<String, Value>, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let rp = rig.page(1600, 1000, &[]).await?;
    let pg: &Page = &rp;
    let ui = Ui::new(pg);
    pg.frames(6).await?; // the page has had its turns
    // a) nothing floats: the page draws no frame of the root canvas
    r.insert("bare".into(), json!(empty(pg, "canvas_root").await?));
    // b) the coding agents group, the fake first on PATH
    let popup = ui.popup();
    popup.open_at(800.0, 300.0).await?;
    r.insert("coding_seen".into(), json!(ui.until(10.0, || async { Ok(popup.labels().await?.iter().any(|l| l == FAKE)) }).await?));
    let hint = popup.title_of(FAKE).await?;
    // listed by its name alone — no path under or on the tile (owner 2026-10-09)
    r.insert("coding_listed".into(), json!(hint.as_deref() == Some(FAKE)));
    popup.close().await?;
    // c) its tile starts exactly that program, interactive
    r.insert("coding_clicked".into(), json!(popup.pick(800.0, 300.0, FAKE).await.is_ok()));
    r.insert("coding_runs".into(), json!(ui.until(secs, || async { Ok(term_with(&ui, MARK).await?.is_some()) }).await?));
    let cell = term_with(&ui, MARK).await?;
    let term = ui.terminal(cell.as_deref().unwrap_or(""));
    term.type_line("ping-61").await?;
    r.insert("coding_echoes".into(), json!(ui.until(10.0, || async { Ok(term.text(None).await?.is_some_and(|t| t.split("ping-61").count() > 2)) }).await?));
    // the terminal's frame IS its exec agent: what it runs is that agent's job
    let backend = cell.clone().unwrap_or_default();
    // the summary is short: each job's command is asked by its id
    let summary = rig.cell_call(&backend, json!({"type": "status"})).await?;
    let mut lines = Vec::new();
    for row in summary["jobs"].as_array().cloned().unwrap_or_default() {
        lines.extend(job_lines(&rig.cell_call(&backend, json!({"type": "status", "job_id": row["job_id"]})).await?));
    }
    info.insert("coding_jobs".into(), json!(lines));
    r.insert("coding_cell".into(), json!(lines.contains(&json!([fake.to_string_lossy()]))));
    // the exact line: ONE pattern, the shell-joined argv (a Windows path is
    // quoted) with every character literal — unescaped, it is that line
    // (the escaper leaves `-` bare)
    let line = shlex_join(&[fake.to_string_lossy().into_owned()]);
    let pats: Vec<String> = rig.host_record(&backend).map(|h| h["allowed"].as_array().cloned().unwrap_or_default()).unwrap_or_default().iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
    let literal = pats.len() == 1 && is_literal(&pats[0]);
    r.insert("coding_exact".into(), json!(literal && unescape(&pats[0]) == line));
    // d) a file tree cell from the double-click: the backend is a folder in it
    let before = ui.canvas().cells().await?;
    popup.spot(1250.0, 80.0, "file tree").await?;
    ui.until(15.0, || async { Ok(new_tree(&ui, &before).await?.is_some()) }).await?;
    let tree = new_tree(&ui, &before).await?;
    r.insert("tree_cell".into(), json!(tree.is_some()));
    let listed = match &tree {
        Some(t) => ui.until(10.0, || async { ui.tree(t).agent_row(&backend).present().await }).await?,
        None => false,
    };
    reveal_log.push(json!({"agent": backend, "revealed": listed}));
    r.insert("tree_lists_backend".into(), json!(listed));
    info.insert("main_backend".into(), json!(backend));
    // e) a peer canvas — the canvas node's `new_canvas`, opened by its URL
    let made = rig.web_call("canvas_root", "canvas_root", json!({"type": "new_canvas", "name": "second"})).await?;
    info.insert("new_canvas".into(), made.clone());
    pg.open(&rig.url_of(made["id"].as_str().unwrap_or(""))).await?;
    r.insert("peer_opened".into(), json!(ui.until(secs, || async { Ok(ui.state().await.is_ok_and(|s| s.canvas == PEER)) }).await?));
    ui.canvas().present().await?;
    // no event says "nothing more will be drawn": the peer has had its turns when it has drawn six frames
    pg.frames(6).await?;
    r.insert("peer_empty".into(), json!(empty(pg, PEER).await?));
    rig.close_page(rp).await?;
    Ok(())
}

async fn second(rig: &mut Rig, r: &mut Map<String, Value>, info: &mut Map<String, Value>) -> Result<()> {
    let secs = rig.limits["seconds"].as_f64().unwrap_or(0.0);
    let rp = rig.page(1600, 1000, &[]).await?;
    rp.open(&rig.url_of(PEER)).await?;
    let ui = Ui::new(&rp);
    let mounted = ui.until(20.0, || async { ui.canvas().present().await }).await?;
    r.insert("peer_mounted".into(), json!(mounted));
    if !mounted {
        // the peer page never drew: record what it logged and showed, instead of two bundle misses
        let logs = rp.logs();
        info.insert("peer_page_logs".into(), json!(&logs[logs.len().saturating_sub(20)..]));
        r.insert("bundle_runs".into(), json!(false));
        rig.close_page(rp).await?;
        return Ok(());
    }
    r.insert("bundle_runs".into(), json!(ui.until(secs, || async { ui.some_panel_shows("card-one").await }).await?));
    rig.close_page(rp).await?;
    Ok(())
}

/// The card bundle's renderer: its one line of text.
const CARD_JS: &str = "export function mount(ctx) {\n  ctx.body.innerHTML = \"<p id=v>card-one</p>\";\n}\n";
/// The card bundle's program: no verbs, no web handlers.
const CARD_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

async fn drive(rig: &mut Rig, fake: &Path, r: &mut Map<String, Value>, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    first(rig, fake, r, info, reveal_log).await?;
    // the peer is a canvas of its own: its own record, its own state
    let g1 = rig.canvas_state("canvas_root").await?["canvas"].clone();
    let g2 = rig.canvas_state(PEER).await?["canvas"].clone();
    r.insert("peer_own_records".into(), json!(rig.host_record(PEER).is_some() && truthy(&g1) && truthy(&g2) && g1 != g2));
    // f) a py_agent agent with a renderer, made on the peer (no `meta`: the canvas places
    // it in free space); its settings are on its own record
    let rec = rig.panel_record("card_1", "card", CARD_JS, "", CARD_PY, &json!({}))?;
    let made = rig.seed(PEER, &rec).await.unwrap_or_else(|e| json!({"error": e.to_string()}));
    info.insert("card".into(), made);
    second(rig, r, info).await
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    rig.page_hook = true;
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
    // the finder asks the person's LOGIN shell, which puts the profile's own directories (a real
    // `claude` in ~/.local/bin) before this PATH: the host's HOME holds no profile
    let login_home = rig.proj.parent().expect("art dir").join("login_home");
    std::fs::create_dir_all(&login_home)?;
    std::env::set_var("HOME", &login_home);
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
    fn a_job_line_is_its_command_and_args() {
        let st = json!({"jobs": [{"command": "/p/claude", "args": []}, {"command": "sh", "args": ["-c", "x"]}]});
        assert_eq!(job_lines(&st), vec![json!(["/p/claude"]), json!(["sh", "-c", "x"])]);
        assert!(CARD_JS.contains("card-one"));
    }
}
