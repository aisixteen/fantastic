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
//! e) `new_canvas` (the canvas's own verb) makes a canvas of its own, opened by its
//!    URL (`?canvas=canvas_second`): its own record and state, empty;
//! f) a py_agent bundle with a renderer runs an instance made on that canvas;
//! g) `--headless canvas` is refused (`canvas` is headless already) and leaves the
//!    directory untouched — no `.fantastic`.
//!
//! a) to f) run once in each Chrome run its registry tag lists (#926), and their check names carry
//! the run; g) is no page and runs once. `wide` (1400 x 900) draws each cell as a frame on the free
//! canvas. `narrow` (390 x 844) forces col: the sidebar is not drawn and each cell is a column of
//! one dock, so a cell is read as its column (a terminal, a tree, a panel's text) and a bare canvas
//! has no column either. Its first double-click is on the bare canvas in the page's middle; once a
//! column fills the pane, its second is on the strip above the columns (the canvas's own, where
//! the view switch sits in a wide tab and none is drawn under 768 px). Each run makes its own peer
//! canvas and card, and the cells a run made on the main canvas are deleted after it (its peer
//! canvas among them: a peer is a child of the main canvas), so the next run starts on a bare canvas again.
//!
//! Runs as a case of E68's group (#925, `../E68_html_bundle/probe.rs` hosts it): [`prepare`] is
//! its part of the group's one launch (the fake first on PATH, the HOME with no profile), [`case`]
//! its body; it runs LAST, its card seed on the peer restarting the host (owner decision 4).

use super::World;
use fantastic_e2e::browser::dev_surface::shlex_join;
use fantastic_e2e::browser::ordered_checks::Checks;
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::ui::{Terminal, Ui, Q};
use fantastic_e2e::ui_registry::{self, Run};
use fantastic_e2e::value::truthy;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The case id: the first word of every check and note it makes.
const ID: &str = "E61";
/// Its own registry entry (#926): its runs are those of its tag, not the host's.
const ENTRY: &str = "E61_canvas_cells";
/// Each page wait's bound: the `limits.seconds` of E61's own test.yaml before the group (the
/// host's limits are the group's).
const SECS: f64 = 20.0;
const FAKE: &str = "claude";
const MARK: &str = "FAKE-CODER-READY";
const ROOT: &str = "canvas_root";

/// Where a run's two double-clicks land: on the bare canvas, then (a column or a frame there) on
/// empty canvas still; a phone's second one is under its last cell (`Popup::end_of_phone`).
fn spots(run: Run) -> [(f64, f64); 2] {
    if run == Run::Narrow {
        [(195.0, 400.0), (195.0, 400.0)]
    } else {
        [(800.0, 300.0), (1250.0, 80.0)]
    }
}

/// The name of a run's peer canvas (`new_canvas`): `second` in wide, `second_<run>` in the others.
fn peer_name(run: Run) -> String {
    if run == Run::Wide {
        "second".to_string()
    } else {
        format!("second_{}", run.name())
    }
}

/// The cells the page draws: its frames (wide), its columns (narrow).
async fn drawn(ui: &Ui<'_>, run: Run) -> Result<Vec<String>> {
    if run == Run::Narrow {
        ui.leaves().await
    } else {
        ui.frames().await
    }
}

/// The page draws nothing of canvas `canvas` (the page's semantic state, #922: the debug page
/// hook, so the rig builds a debug CLI): no frame, and in narrow no column either.
async fn empty(pg: &Page, canvas: &str, run: Run) -> Result<bool> {
    page_hook::hooked(pg, 20.0).await?;
    let s = page_hook::page_state(pg).await?;
    let no_column = run != Run::Narrow || Ui::new(pg).leaves().await?.is_empty();
    Ok(s.canvas == canvas && s.frames.is_empty() && no_column)
}

/// Whether cell `c` draws a tree that lists anything.
async fn lists_anything(ui: &Ui<'_>, c: &str, run: Run) -> Result<bool> {
    if run == Run::Narrow {
        ui.at(&[Q::of(c, "leaf"), Q::keyed("tree-row")]).present().await
    } else {
        ui.tree(c).lists_anything().await
    }
}

/// Whether the tree of cell `tree` lists agent `agent`.
async fn lists_agent(ui: &Ui<'_>, tree: &str, agent: &str, run: Run) -> Result<bool> {
    if run == Run::Narrow {
        ui.at(&[Q::of(tree, "leaf"), Q::agent(agent)]).present().await
    } else {
        ui.tree(tree).agent_row(agent).present().await
    }
}

/// The tree cell drawn since `before` (a cell not in it that lists something).
async fn new_tree(ui: &Ui<'_>, before: &[String], run: Run) -> Result<Option<String>> {
    for c in drawn(ui, run).await? {
        if !before.contains(&c) && lists_anything(ui, &c, run).await? {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// Cell `id`'s terminal: in its frame (wide), in its column (narrow).
fn term_of<'p>(ui: &Ui<'p>, id: &str, run: Run) -> Terminal<'p> {
    if run == Run::Narrow {
        ui.column_terminal(id)
    } else {
        ui.terminal(id)
    }
}

/// The terminal cell whose screen holds `text`, if one does.
async fn term_with(ui: &Ui<'_>, text: &str, run: Run) -> Result<Option<String>> {
    let ids = if run == Run::Narrow { ui.leaves().await? } else { ui.canvas().terminals().await? };
    for id in ids {
        if term_of(ui, &id, run).text(None).await?.is_some_and(|t| t.contains(text)) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Whether a panel shows `text`: any frame's (wide), the column of `card` (narrow).
async fn shows(ui: &Ui<'_>, card: &str, text: &str, run: Run) -> Result<bool> {
    if run == Run::Narrow {
        Ok(ui.leaf(card).text().await?.is_some_and(|t| t.contains(text)))
    } else {
        ui.some_panel_shows(text).await
    }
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

/// What a run made on the main canvas: its coding terminal, its tree and its peer canvas (a
/// child of the main canvas, so a cell of it), and the card on that peer.
struct Made {
    backend: String,
    tree: Option<String>,
    peer: String,
    card: String,
}

async fn first(rig: &mut Rig, fake: &Path, r: &mut Checks, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>, cfg: &ui_registry::Config, run: Run) -> Result<Made> {
    let tag = run.name();
    let [(cx, cy), (mut tx, mut ty)] = spots(run);
    let secs = SECS;
    let rp = rig.run_page(cfg, run, &[]).await?;
    let pg: &Page = &rp;
    let ui = Ui::new(pg);
    pg.frames(6).await?; // the page has had its turns
    // a) nothing floats: the page draws no frame (and in narrow no column) of the root canvas
    r.set(&format!("{ID}: {tag}: bare"), empty(pg, ROOT, run).await?);
    // b) the coding agents group, the fake first on PATH
    let popup = ui.popup();
    popup.open_at(cx, cy).await?;
    r.set(&format!("{ID}: {tag}: coding_seen"), ui.until(10.0, || async { Ok(popup.labels().await?.iter().any(|l| l == FAKE)) }).await?);
    let hint = popup.title_of(FAKE).await?;
    // listed by its name alone — no path under or on the tile (owner 2026-10-09)
    r.set(&format!("{ID}: {tag}: coding_listed"), hint.as_deref() == Some(FAKE));
    popup.close().await?;
    // c) its tile starts exactly that program, interactive
    r.set(&format!("{ID}: {tag}: coding_clicked"), popup.pick(cx, cy, FAKE).await.is_ok());
    r.set(&format!("{ID}: {tag}: coding_runs"), ui.until(secs, || async { Ok(term_with(&ui, MARK, run).await?.is_some()) }).await?);
    let cell = term_with(&ui, MARK, run).await?;
    let term = term_of(&ui, cell.as_deref().unwrap_or(""), run);
    term.type_line("ping-61").await?;
    r.set(&format!("{ID}: {tag}: coding_echoes"), ui.until(10.0, || async { Ok(term.text(None).await?.is_some_and(|t| t.split("ping-61").count() > 2)) }).await?);
    // the terminal's frame IS its exec agent: what it runs is that agent's job
    let backend = cell.clone().unwrap_or_default();
    // the summary is short: each job's command is asked by its id
    let summary = rig.cell_call(&backend, json!({"type": "status"})).await?;
    let mut lines = Vec::new();
    for row in summary["jobs"].as_array().cloned().unwrap_or_default() {
        lines.extend(job_lines(&rig.cell_call(&backend, json!({"type": "status", "job_id": row["job_id"]})).await?));
    }
    info.insert(format!("{ID}: {tag} coding_jobs"), json!(lines));
    r.set(&format!("{ID}: {tag}: coding_cell"), lines.contains(&json!([fake.to_string_lossy()])));
    // the exact line: ONE pattern, the shell-joined argv (a Windows path is
    // quoted) with every character literal — unescaped, it is that line
    // (the escaper leaves `-` bare)
    let line = shlex_join(&[fake.to_string_lossy().into_owned()]);
    let allowed = || -> Vec<String> { rig.host_record(&backend).and_then(|h| h["allowed"].as_array().cloned()).unwrap_or_default().iter().map(|v| v.as_str().unwrap_or("").to_string()).collect() };
    // the terminal runs before the disk holds its record
    fantastic_e2e::fswatch::until(&rig.state(), || !allowed().is_empty(), 30.0).await;
    let pats = allowed();
    info.insert(format!("{ID}: {tag} coding_allowed"), json!(pats));
    let literal = pats.len() == 1 && is_literal(&pats[0]);
    r.set(&format!("{ID}: {tag}: coding_exact"), literal && unescape(&pats[0]) == line);
    // d) a file tree cell from the double-click: the backend is a folder in it
    let before = drawn(&ui, run).await?;
    if run == Run::Narrow {
        // under the terminal: the page scrolls there
        (tx, ty) = popup.end_of_phone().await?;
    }
    popup.spot(tx, ty, "file tree").await?;
    ui.until(15.0, || async { Ok(new_tree(&ui, &before, run).await?.is_some()) }).await?;
    let tree = new_tree(&ui, &before, run).await?;
    r.set(&format!("{ID}: {tag}: tree_cell"), tree.is_some());
    let listed = match &tree {
        Some(t) => ui.until(10.0, || async { lists_agent(&ui, t, &backend, run).await }).await?,
        None => false,
    };
    reveal_log.push(json!({"run": tag, "agent": backend, "revealed": listed}));
    r.set(&format!("{ID}: {tag}: tree_lists_backend"), listed);
    info.insert(format!("{ID}: {tag} main_backend"), json!(backend));
    // e) a peer canvas — the canvas node's `new_canvas`, opened by its URL
    let made = rig.page_call(ROOT, ROOT, json!({"type": "new_canvas", "name": peer_name(run)})).await?;
    info.insert(format!("{ID}: {tag} new_canvas"), made.clone());
    let peer = made["id"].as_str().unwrap_or("").to_string();
    pg.open(&rig.url_of(&peer)).await?;
    r.set(&format!("{ID}: {tag}: peer_opened"), ui.until(secs, || async { Ok(ui.state().await.is_ok_and(|s| s.canvas == peer)) }).await?);
    ui.canvas().present().await?;
    // no event says "nothing more will be drawn": the peer has had its turns when it has drawn six frames
    pg.frames(6).await?;
    r.set(&format!("{ID}: {tag}: peer_empty"), empty(pg, &peer, run).await?);
    rig.close_page(rp).await?;
    Ok(Made { backend, tree, peer, card: String::new() })
}

async fn second(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, cfg: &ui_registry::Config, run: Run, peer: &str, card: &str) -> Result<()> {
    let tag = run.name();
    let secs = SECS;
    let rp = rig.run_page(cfg, run, &[]).await?;
    rp.open(&rig.url_of(peer)).await?;
    let ui = Ui::new(&rp);
    let mounted = ui.until(20.0, || async { ui.canvas().present().await }).await?;
    r.set(&format!("{ID}: {tag}: peer_mounted"), mounted);
    if !mounted {
        // the peer page never drew: record what it logged and showed, instead of two bundle misses
        let logs = rp.logs();
        info.insert(format!("{ID}: {tag} peer_page_logs"), json!(&logs[logs.len().saturating_sub(20)..]));
        r.set(&format!("{ID}: {tag}: bundle_runs"), false);
        rig.close_page(rp).await?;
        return Ok(());
    }
    r.set(&format!("{ID}: {tag}: bundle_runs"), ui.until(secs, || async { shows(&ui, card, "card-one", run).await }).await?);
    rig.close_page(rp).await?;
    Ok(())
}

/// The card bundle's renderer: its one line of text.
const CARD_JS: &str = "export function mount(ctx) {\n  ctx.body.innerHTML = \"<p id=v>card-one</p>\";\n}\n";
/// The card bundle's program: no verbs, no web handlers.
const CARD_PY: &str = "import fantastic_agent as fa\n\nfa.serve({})\n";

/// One run: a) to f) on its own pages, peer and card.
async fn drive(rig: &mut Rig, fake: &Path, r: &mut Checks, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>, cfg: &ui_registry::Config, run: Run) -> Result<Made> {
    let tag = run.name();
    let mut made = first(rig, fake, r, info, reveal_log, cfg, run).await?;
    let peer = made.peer.clone();
    // the page says the peer is made before the disk holds its record
    fantastic_e2e::fswatch::until(&rig.state(), || rig.host_record(&peer).is_some(), 30.0).await;
    // the peer is a canvas of its own: its own record, its own state
    let g1 = rig.canvas_state(ROOT).await?["canvas"].clone();
    let g2 = rig.canvas_state(&peer).await?["canvas"].clone();
    r.set(&format!("{ID}: {tag}: peer_own_records"), rig.host_record(&peer).is_some() && truthy(&g1) && truthy(&g2) && g1 != g2);
    // f) a py_agent agent with a renderer, made on the peer (no `meta`: the canvas places
    // it in free space); its settings are on its own record
    let card = format!("card_{tag}");
    let rec = rig.panel_record(&card, "card", CARD_JS, "", CARD_PY, &json!({}))?;
    let seeded = rig.seed(&peer, &rec).await.unwrap_or_else(|e| json!({"error": e.to_string()}));
    info.insert(format!("{ID}: {tag} card"), seeded);
    second(rig, r, info, cfg, run, &peer, &card).await?;
    made.card = card;
    Ok(made)
}

async fn runs(rig: &mut Rig, fake: &Path, r: &mut Checks, info: &mut Map<String, Value>, reveal_log: &mut Vec<Value>) -> Result<()> {
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    if let Some(why) = ui_registry::no_webkit(&all, ENTRY) {
        info.insert(format!("{ID}: webkit run"), json!(why));
    }
    for run in ui_registry::runs_of(&cfg, &all, ENTRY)? {
        let made = drive(rig, fake, r, info, reveal_log, &cfg, run).await?;
        // the next run starts on a bare main canvas: the cells this one made there are deleted
        // (its peer canvas is one: a child of the main canvas), the card on the peer first
        let mut steps = vec![(made.peer.clone(), made.card)];
        steps.extend([Some(made.backend), made.tree, Some(made.peer)].into_iter().flatten().map(|id| (ROOT.to_string(), id)));
        for (canvas, id) in steps.into_iter().filter(|(c, id)| !c.is_empty() && !id.is_empty()) {
            let said = rig.page_call(&canvas, &canvas, json!({"type": "delete", "id": id})).await?;
            if said.get("error").is_some() {
                return Err(format!("{canvas} delete {id}: {said}").into());
            }
        }
    }
    Ok(())
}

/// E61's part of the group's one launch, before the host starts (the host inherits this
/// process's environment): the fake coding agent FIRST on PATH, and a HOME with no profile. Its
/// path, for the case.
///
/// # Errors
/// A folder or the fake cannot be written, or the PATH cannot be joined.
pub fn prepare(rig: &Rig) -> Result<PathBuf> {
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
    Ok(fake)
}

/// The case on the group's host: g) once, then a) to f) in each Chrome run of its entry, every
/// check named `E61: <its name>`.
///
/// # Errors
/// A page, a call or the refusal's process failed.
pub async fn case(w: &mut World) -> Result<()> {
    let World { rig, r, info, fake, .. } = w;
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
    r.set(&format!("{ID}: headless_canvas_refused"), refused);
    let said = String::from_utf8_lossy(if both.stderr.is_empty() { &both.stdout } else { &both.stderr }).trim().to_string();
    let cs: Vec<char> = said.chars().collect();
    info.insert(format!("{ID}: headless_canvas"), json!(cs[cs.len().saturating_sub(200)..].iter().collect::<String>()));
    let mut reveal_log = Vec::new();
    runs(rig, fake, r, info, &mut reveal_log).await?;
    info.insert(format!("{ID}: reveal_log"), json!(reveal_log));
    Ok(())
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
