//! E285 state_capture — #927: the canvas page taken through its named states, a picture and a
//! semantic manifest kept per state, each held against its spec.
//!
//! Why whole product: layout (clipping, overlap, a blank pane) shows only on a real page.
//!
//! ONE LAUNCH (#925): the host of the Capture group (`cases: [E285]`), whose cases are its named
//! page states ([`capture::plan`]), each a [`group::Case`] named by the state. The probe builds
//! `fantastic-tui` debug (the page hook `window.__fantastic` is in debug builds only, #922) and
//! starts the host once. The cases run in the walk's order: grouped by how many chats the page
//! holds (empty, one, many: chats are only added); inside a group each run's plain states, then
//! each run's extras (an extra leaves a cell or the focus behind, so the extras come last, as in
//! the plan). A case's reset deletes what the page made during the last case (the canvas's
//! children before and after it: the preview's cell), makes the chats `c<i>` its state needs by
//! the page's `create`, each with its idle vLLM provider beneath it by the kernel's
//! `create_agent` (no restart), and opens its run's page when its group needs another one (the last
//! page closed, the origin's localStorage cleared); its play sets the state through the hook and
//! keeps it by [`capture::shoot`].
//! The runs are the registry's for this test (#926, `ui_registry::runs_of`): each run's states
//! are taken on its own page, at the viewport and through the driver the registry gives the run
//! (Chrome for wide and narrow; a WebKitGTK window for webkit, `crate::webdriver`, its WebDriver
//! screenshot endpoint). Where the machine cannot host a WebKitGTK window (no WebKitWebDriver,
//! no display), the webkit states are NOT CAPTURED with that reason in `run.json`. Check names
//! carry the run. The artifacts dir keeps `capture/`: every `<state>.png` and `<state>.json`,
//! `run.json` and `sheet.html`, the contact sheet to look at; the test's line in the run's
//! `SUMMARY.txt` links it. A case that fails is the test's failure: its note is in the line.

use fantastic_e2e::browser::builds;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::rig::{idle_plug, Rig, RigPage};
use fantastic_e2e::capture::{self, report, Extra, Fut, State, Step, Surface};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::group::{self, Case};
use fantastic_e2e::oslayer;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::ui_registry::{self, Config, Driver, Run};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::webdriver::{self, WebKitGtk};
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

pub const PROBE: Probe = Probe { id: "state_capture", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
/// The file the preview state opens.
const NOTE: &str = "notes.md";
/// The member id every check name starts with (#925).
const ID: &str = "E285";
/// The one launch state: the debug build, the page's own default view (fit).
const LAUNCH: &str = "debug build, fit";
/// Each case's budget: E285's limit before the group (#925).
const CASE_SECS: f64 = 2400.0;

/// The check `name` of this member.
fn named(name: &str) -> String {
    format!("{ID}: {name}")
}

/// The debug CLI, the run's prebuilt one or built here into the e2e target, copied into the test's dir.
async fn debug_binary(rig: &Rig) -> Result<PathBuf> {
    let _lock = builds::build_lock(&builds::e2e_target()).await?;
    let src = match builds::prebuilt_debug() {
        Some(p) => p,
        None => {
            builds::cargo(&["build", "-p", "fantastic-tui"]).await?;
            builds::bin()
        }
    };
    let dst = oslayer::exe(&rig.art.join("fantastic-debug"));
    builds::private_copy(&src, &dst)?;
    Ok(dst)
}

/// Chats `c<from>`..`c<to>`, cells of the canvas made by the page's `create`, two to a row, each
/// naming its provider `c<i>_provider`, made beneath it at once by the kernel's `create_agent`
/// as the page asks it: [`idle_plug`]'s fields (a provider that is never asked) and no lines
/// (the page's leg holds none on the store to hand out).
async fn chats(rig: &Rig, from: usize, to: usize) -> Result<()> {
    for i in from..to {
        let id = format!("c{i}");
        let provider = format!("{id}_provider");
        let x = 40 + 560 * (i64::try_from(i % 2)?);
        let y = 40 + 400 * (i64::try_from(i / 2)?);
        let made = rig
            .page_call(CANVAS, CANVAS, json!({"type": "create", "record": {"id": id, "handler_module": "ai_chat.tools", "model": "none", "memory_store_id": "memory", "provider_id": provider}, "meta": {"x": x, "y": y, "w": 520, "h": 360}}))
            .await?;
        if let Some(e) = made.get("error") {
            return Err(format!("create {id}: {e}").into());
        }
        let mut p = idle_plug();
        for (k, v) in [("type", json!("create_agent")), ("parent_id", json!(id)), ("id", json!(provider)), ("memory_store_id", json!("memory"))] {
            p[k] = v;
        }
        let made = rig.page_call(CANVAS, "kernel", p).await?;
        if let Some(e) = made.get("error") {
            return Err(format!("create_agent {provider} under {id}: {e}").into());
        }
    }
    Ok(())
}

/// The canvas page of a Chrome run, open on the main canvas at the viewport the registry gives
/// the run (#926).
async fn open_canvas(rig: &mut Rig, cfg: &Config, run: Run) -> Result<RigPage> {
    let rp = rig.run_page(cfg, run, &[]).await?;
    rp.open(&rig.url_of(CANVAS)).await?;
    Ok(rp)
}

/// The debug page draws the canvas and the agents list, and has the page hook.
async fn up(pg: &Page) -> Result<bool> {
    let ui = Ui::new(pg);
    Ok(ui.until(30.0, || async { ui.canvas().present().await }).await?
        && ui.until(30.0, || async { ui.agents_list().present().await }).await?
        && page_hook::ready(pg, 30.0).await?)
}

/// The popup state's step: a double-click on empty canvas (spatial, right of the chats).
fn popup(pg: &Page) -> Fut<'_> {
    Box::pin(async move { Ui::new(pg).popup().open_at(1200.0, 820.0).await })
}

/// The preview state's step: the Files switch on, then [`NOTE`]'s row opened on the canvas.
fn preview(pg: &Page) -> Fut<'_> {
    Box::pin(async move {
        let ui = Ui::new(pg);
        let list = ui.agents_list();
        list.set_files(true).await?;
        let files = ui.files();
        let ok = ui.until(20.0, || async { Ok(files.rows().await?.iter().any(|r| r.ends_with(NOTE))) }).await?;
        let row = files.rows().await?.into_iter().find(|r| r.ends_with(NOTE)).ok_or_else(|| format!("no {NOTE} row in the files ({ok})"))?;
        let had: Vec<String> = page_hook::page_state(pg).await?.cells.into_iter().map(|c| c.id).collect();
        files.open(&row).await?;
        // the open makes a cell on the canvas; fit draws the agent the list selects, so the
        // new cell is picked in the list as a person would
        let new_cell = || async { Ok::<_, Box<dyn std::error::Error + Send + Sync>>(page_hook::page_state(pg).await?.cells.into_iter().map(|c| c.id).find(|id| !had.contains(id))) };
        let nc = &new_cell;
        ui.until(20.0, move || async move { Ok(nc().await?.is_some()) }).await?;
        let made = new_cell().await?;
        let id = made.ok_or_else(|| format!("opening {row} made no cell in 20 s"))?;
        // a file view is no chat and has none beneath it: the compact list leaves it out (#1119),
        // a search by its name, the file's, finds it
        list.set_filter(NOTE).await?;
        // the list draws the new agent's row once it has read the tree again: the click waits for it
        ui.expect(&format!("agents_list.row({id})"), 20.0, || async { list.row(&id).present().await }).await?;
        list.click(&id).await?;
        list.set_filter("").await?;
        if !ui.until(20.0, || async { Ok(ui.frames().await?.contains(&id)) }).await? {
            return Err(format!("{id} (opened from {row}) is not drawn once picked").into());
        }
        Ok(())
    })
}

/// The WebKitGTK window on the canvas page at the viewport the registry gives `run`, or why this
/// machine has none.
async fn webkit_window(rig: &Rig, cfg: &Config, run: Run) -> std::result::Result<WebKitGtk, String> {
    if let Some(why) = webdriver::missing() {
        return Err(why);
    }
    let (w, h) = cfg.viewport(run);
    WebKitGtk::start(&rig.url_of(CANVAS), w, h, &rig.art).await.map_err(|e| e.to_string())
}

/// The WebKitGTK page has the page hook and holds `want` chats (the hook's state: a window has
/// no CDP page for the driver's reads).
async fn webkit_up(wk: &mut WebKitGtk, want: usize) -> Result<bool> {
    Ok(wk.until(page_hook::PRESENT, 30.0).await? && wk.until(&format!("window.__fantastic.state().cells.length >= {want}"), 30.0).await?)
}

/// The step that opens state `s`'s extra.
fn step_of(s: &State) -> Option<Step> {
    match s.extra {
        Extra::None => None,
        Extra::Preview => Some(preview),
        Extra::Popup => Some(popup),
    }
}

/// What the walk keeps across its pages: each plan state's record (by plan index), the runs
/// whose first page was checked, the runs whose page or window opened, and each run's page errors.
#[derive(Default)]
struct Walk {
    records: Vec<Option<report::Record>>,
    checked: BTreeSet<&'static str>,
    opened: BTreeSet<&'static str>,
    errs: BTreeMap<&'static str, Vec<String>>,
}

/// The cases of `runs`: each plan state of a run of this test, in the walk's order (by how many
/// chats the page holds; inside, the plain states, then the extras, each run in turn), named by
/// the state.
fn cases(runs: &[Run]) -> Vec<Case> {
    let plan = capture::plan();
    let mut counts: Vec<usize> = plan.iter().map(|s| s.agents.count()).collect();
    counts.dedup();
    let mut out = Vec::new();
    for want in counts {
        for extras in [false, true] {
            for run in runs {
                for s in plan.iter().filter(|s| s.agents.count() == want && s.run == run.name() && (s.extra != Extra::None) == extras) {
                    out.push(Case::new(&s.name(), LAUNCH, CASE_SECS));
                }
            }
        }
    }
    out
}

/// What [`main`] hands the launch: the test's dir, the registry's config and the test's runs.
#[derive(Clone)]
struct Host {
    dir: PathBuf,
    cfg: Config,
    runs: Vec<Run>,
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);
/// The world once its cases are done (the host stopped), for [`main`] to judge.
static DONE: Mutex<Option<World>> = Mutex::new(None);

/// The page group a state is taken in: its run, the chats the page holds, extras or not.
type Key = (&'static str, usize, bool);

/// The window states are taken in now.
enum Surf {
    /// A Chrome page (`wide`, `narrow`).
    Chrome(RigPage),
    /// A WebKitGTK window (`webkit`).
    WebKit(WebKitGtk),
    /// The machine hosts no WebKitGTK window: why.
    Missing(String),
}

/// The page group's window, open.
struct Open {
    key: Key,
    surf: Surf,
}

/// THE GROUP'S WORLD (#925): one host for every state.
struct World {
    rig: Rig,
    cfg: Config,
    runs: Vec<Run>,
    plan: Vec<State>,
    /// `capture/` in the artifacts dir.
    dir: PathBuf,
    /// The chats made so far (`c0`..).
    have: usize,
    open: Option<Open>,
    /// The canvas's children when the last case's play began.
    before: Option<BTreeSet<String>>,
    /// A page group whose page did not come back, and why: its other states fail at once.
    lost: Option<(Key, String)>,
    /// Why the walk stopped (a run's first page did not come up): every later case is not taken.
    stopped: Option<String>,
    /// What each reset deleted that the page had made, by case.
    deleted: Map<String, Value>,
    w: Walk,
    r: Checks,
    info: Map<String, Value>,
}

impl World {
    /// The plan index of case `id`.
    fn index(&self, id: &str) -> Result<usize> {
        self.plan.iter().position(|s| s.name() == id).ok_or_else(|| format!("{id}: no such state in the plan").into())
    }

    /// Close the page group's window: a page's errors are kept for its run, a window's misses.
    /// A page's origin's localStorage is cleared as it closes, so the next page starts fresh (no
    /// view choice, files switch or dock left behind).
    async fn close(&mut self) -> Result<()> {
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        let (tag, want, _) = open.key;
        match open.surf {
            Surf::Chrome(rp) => {
                self.w.errs.entry(tag).or_default().extend(page_errors(&rp.logs()));
                reset::clear_page(&mut self.rig, rp).await?;
            }
            Surf::WebKit(mut wk) => {
                wk.close().await;
                self.info.insert(format!("{tag} {want} webkitgtk_misses"), json!(wk.misses));
            }
            Surf::Missing(_) => {}
        }
        Ok(())
    }

    /// Open the window of page group `key`: the run's page (or window) with the chats drawn.
    /// The first page of each run is checked (check 1); a run's first page that does not come up
    /// stops the walk.
    async fn open_page(&mut self, key: Key) -> Result<()> {
        let (tag, want, _) = key;
        let run = self.runs.iter().copied().find(|r| r.name() == tag).ok_or_else(|| format!("{tag} is no run of this test"))?;
        let first = self.w.checked.insert(tag);
        match self.cfg.driver(run) {
            Driver::Chrome => {
                let rp = open_canvas(&mut self.rig, &self.cfg, run).await?;
                let ok = up(&rp).await?;
                if first {
                    self.r.set(&named(&format!("{tag}: 1 the debug page draws the canvas and has the page hook")), ok);
                }
                if !ok {
                    self.w.errs.entry(tag).or_default().extend(page_errors(&rp.logs()));
                    self.rig.close_page(rp).await?;
                    if first {
                        let why = format!("the first {tag} page did not come up");
                        self.stopped = Some(why.clone());
                        return Err(why.into());
                    }
                    let why = format!("the {tag} page did not come back with {want} chats");
                    self.lost = Some((key, why.clone()));
                    return Err(why.into());
                }
                self.w.opened.insert(tag);
                self.open = Some(Open { key, surf: Surf::Chrome(rp) });
                if let Some(Open { surf: Surf::Chrome(rp), .. }) = &self.open {
                    let pg: &Page = rp;
                    let ui = Ui::new(pg);
                    let list = ui.agents_list();
                    ui.until(30.0, || async { Ok(list.chats().await?.len() >= want) }).await?;
                }
            }
            Driver::Webkitgtk => match webkit_window(&self.rig, &self.cfg, run).await {
                Ok(mut wk) => {
                    self.w.opened.insert(tag);
                    let ok = webkit_up(&mut wk, want).await;
                    if first {
                        self.r.set(&named(&format!("{tag}: 1 the debug page draws the canvas and has the page hook")), matches!(ok, Ok(true)));
                    }
                    self.open = Some(Open { key, surf: Surf::WebKit(wk) });
                    ok?;
                }
                Err(why) => {
                    self.info.insert(format!("{tag} run"), json!(format!("no WebKitGTK window: {why}")));
                    self.open = Some(Open { key, surf: Surf::Missing(why) });
                }
            },
        }
        Ok(())
    }
}

/// The host once, as the probe started it before the group: the debug build, [`NOTE`] in the
/// project, the home, the canvas with no cell.
async fn boot(rig: &mut Rig) -> Result<()> {
    rig.binary = debug_binary(rig).await?;
    std::fs::write(rig.proj.join(NOTE), "# notes\n\nA file for the preview state.\n")?;
    rig.make_home()?;
    // its cases draw the lists beside the canvas, the view switch and fit
    rig.lists = true;
    rig.init(&[], &[], false).await?;
    std::fs::create_dir_all(rig.art.join("capture"))?;
    Ok(())
}

fn launch(_: &str) -> group::Fut<'_, World> {
    Box::pin(async move {
        let host = HOST.lock().map_err(|_| "a poisoned lock")?.clone().ok_or("the host's test dir is not set")?;
        let mut rig = Rig::new(&host.dir, false)?;
        // the page's own default (no remembered choice): fit
        rig.view = None;
        if let Err(e) = boot(&mut rig).await {
            rig.stop().await;
            return Err(e);
        }
        let plan = capture::plan();
        let w = Walk {
            records: plan
                .iter()
                .map(|s| (!host.runs.iter().any(|run| run.name() == s.run)).then(|| report::Record::not_captured(&s.name(), &format!("the registry puts this test in no {} run", s.run))))
                .collect(),
            ..Walk::default()
        };
        Ok(World {
            dir: rig.art.join("capture"),
            rig,
            cfg: host.cfg,
            runs: host.runs,
            plan,
            have: 0,
            open: None,
            before: None,
            lost: None,
            stopped: None,
            deleted: Map::new(),
            w,
            r: Checks::default(),
            info: Map::new(),
        })
    })
}

/// A state's reset: what the page made during the last case is deleted, the page group's chats
/// are made, and its window is opened when the last case's was another group's.
fn reset<'a>(w: &'a mut World, c: &'a Case) -> group::Fut<'a, ()> {
    Box::pin(async move {
        if let Some(why) = &w.stopped {
            return Err(format!("not taken: the walk stopped ({why})").into());
        }
        let i = w.index(&c.id)?;
        if let Some(before) = w.before.take() {
            let gone = reset::delete_new(&w.rig, CANVAS, CANVAS, &before).await?;
            if !gone.is_empty() {
                w.deleted.insert(c.id.clone(), json!(gone));
            }
        }
        let s = &w.plan[i];
        let key: Key = (s.run, s.agents.count(), s.extra != Extra::None);
        if w.open.as_ref().is_some_and(|o| o.key != key) {
            w.close().await?;
        }
        if let Some((lost, why)) = &w.lost {
            if *lost == key {
                return Err(why.clone().into());
            }
        }
        if w.have < key.1 {
            chats(&w.rig, w.have, key.1).await?;
            w.have = key.1;
        }
        if w.open.is_none() {
            w.open_page(key).await?;
        }
        w.before = Some(reset::children(&w.rig, CANVAS).await?);
        Ok(())
    })
}

/// A state's play: set through the hook and kept. A state NOT CAPTURED fails its case, unless
/// this machine hosts no window for its run.
fn play<'a>(w: &'a mut World, c: &'a Case) -> group::Fut<'a, ()> {
    Box::pin(async move {
        let i = w.index(&c.id)?;
        let s = &w.plan[i];
        let rec = match w.open.as_ref().map(|o| &o.surf) {
            Some(Surf::Chrome(rp)) => {
                let pg: &Page = rp;
                capture::shoot(&Surface::Chrome(pg), s, step_of(s), &w.dir).await
            }
            Some(Surf::WebKit(wk)) => capture::shoot(&Surface::WebKit(wk), s, step_of(s), &w.dir).await,
            Some(Surf::Missing(why)) => report::Record::not_captured(&s.name(), why),
            None => return Err(format!("{}: no page is open", c.id).into()),
        };
        let hosted = !matches!(w.open.as_ref().map(|o| &o.surf), Some(Surf::Missing(_)));
        let missed = rec.missed().filter(|_| hosted).map(str::to_string);
        w.w.records[i] = Some(rec);
        missed.map_or(Ok(()), |why| Err(format!("{}: NOT CAPTURED: {why}", c.id).into()))
    })
}

fn end(mut w: World) -> group::Fut<'static, ()> {
    Box::pin(async move {
        let closed = w.close().await;
        w.rig.stop().await;
        *DONE.lock().map_err(|_| "a poisoned lock")? = Some(w);
        closed
    })
}

/// The walk's report (`run.json`, the sheet) and its checks 2 and 3. A state whose case failed
/// before its shot is NOT CAPTURED with the case's note (the case's failure fails the test).
fn judge(w: &mut World, outcomes: &[group::Outcome]) -> Result<()> {
    for (i, s) in w.plan.iter().enumerate() {
        if w.w.records[i].is_none() {
            let name = s.name();
            let why = outcomes.iter().find(|o| o.id == name).map_or_else(|| "its case did not run".to_string(), |o| o.note.clone());
            w.w.records[i] = Some(report::Record::not_captured(&name, &why));
        }
    }
    let records: Vec<report::Record> = w.w.records.iter().flatten().cloned().collect();
    report::write(&w.dir, &records)?;
    let (_, note) = report::verdict(&records);
    w.info.insert("capture".into(), json!(note.lines().collect::<Vec<_>>()));
    w.info.insert("sheet".into(), json!(w.dir.join("sheet.html").display().to_string()));
    for &run in &w.runs {
        let tag = run.name();
        let check = named(&format!("{tag}: 2 every reachable state is kept, its manifest true to its spec, no picture blank"));
        if w.w.opened.contains(tag) {
            let mine: Vec<report::Record> = records.iter().filter(|x| x.state().starts_with(&format!("{tag}-"))).cloned().collect();
            w.r.set(&check, report::verdict(&mine).0);
        } else {
            w.info.insert(check, json!("not judged: no page or window of this run opened (each state is NOT CAPTURED with why)"));
        }
    }
    let webkit: Vec<&report::Record> = records.iter().filter(|x| x.state().starts_with("webkit-")).collect();
    let webkit_reported = webkit.len() == 12 && webkit.iter().all(|x| !matches!(x, report::Record::NotCaptured { reason, .. } if reason.is_empty()));
    w.r.set(&named("webkit: 3 every webkit state is in run.json, captured or NOT CAPTURED with its reason"), webkit_reported);
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let test = ctx.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, &test)?;
    let cases = cases(&runs);
    *HOST.lock().map_err(|_| "a poisoned lock")? = Some(Host { dir: ctx.dir.clone(), cfg, runs });
    // one launch for every state: each reset by calls and the hook, each its own pass or fail
    let outcomes = group::run(&cases, launch, reset, play, end).await;
    let (cases_ok, cases_note) = group::verdict(&outcomes);
    let done = DONE.lock().map_err(|_| "a poisoned lock")?.take();
    // no world: the launch failed (the build, the host), as the probe failed before the group
    let Some(mut w) = done else {
        return Err(cases_note.into());
    };
    let mut sheet = None;
    if w.stopped.is_none() {
        judge(&mut w, &outcomes)?;
        sheet = Some(w.dir.clone());
    }
    let errs = json!(w.w.errs);
    w.info.insert("page_errors".into(), errs);
    for &run in &w.runs {
        let tag = run.name();
        let check = named(&format!("{tag}: 4 no page error"));
        match (w.cfg.driver(run), w.w.errs.get(tag)) {
            (Driver::Chrome, Some(errs)) => w.r.set(&check, errs.is_empty()),
            (Driver::Chrome, None) => {
                w.info.insert(check, json!("not judged: no page of this run opened"));
            }
            (Driver::Webkitgtk, _) => {
                w.info.insert(check, json!("not judged: WebDriver reads no page console"));
            }
        }
    }
    if !w.deleted.is_empty() {
        let deleted = std::mem::take(&mut w.deleted);
        w.info.insert("reset deleted".into(), Value::Object(deleted));
    }
    w.info.insert("cases".into(), json!(cases_note.lines().collect::<Vec<_>>()));
    let info = std::mem::take(&mut w.info);
    w.r.record(&mut w.rig, info, 3000);
    // a failed case fails the test: the line names the count and the failed states (their
    // notes are in the info's `cases`)
    let counted = if cases_ok {
        w.r.note_count()
    } else {
        let failed: Vec<&str> = outcomes.iter().filter(|o| !o.ok).map(|o| o.id.as_str()).collect();
        format!("{} — {}: {}", w.r.note_count(), cases_note.lines().next().unwrap_or_default(), failed.join(", "))
    };
    // the run report (SUMMARY.txt) carries the contact sheet's link
    let note = match &sheet {
        Some(dir) => report::run_line(&counted, dir),
        None => counted,
    };
    let ok = w.r.all() && cases_ok;
    Ok(w.rig.finish(ok, &note))
}
