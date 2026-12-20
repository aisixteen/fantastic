//! E285 state_capture — #927: the canvas page taken through its named states, a picture and a
//! semantic manifest kept per state, each held against its spec.
//!
//! Why whole product: layout (clipping, overlap, a blank pane) shows only on a real page.
//!
//! The probe builds `fantastic-tui` debug (the page hook `window.__fantastic` is in debug builds
//! only, #922) and walks [`capture::plan`]: the agents are chats seeded as records, so where
//! the plan's count grows the pages are closed, the new chats seeded (the host restarted) and the
//! canvas opened again; each state is set through the hook and kept by [`capture::shoot`].
//! The runs are the registry's for this test (#926, `ui_registry::runs_of`): each run's states
//! are taken on its own page, at the viewport and through the driver the registry gives the run
//! (Chrome for wide and narrow; a WebKitGTK window for webkit, `crate::webdriver`, its WebDriver
//! screenshot endpoint). Where the machine cannot host a WebKitGTK window (no WebKitWebDriver,
//! no display), the webkit states are NOT CAPTURED with that reason in `run.json`. Check names
//! carry the run. The artifacts dir keeps `capture/`: every `<state>.png` and `<state>.json`,
//! `run.json` and `sheet.html`, the contact sheet to look at; the test's line in the run's
//! `SUMMARY.txt` links it.

use fantastic_e2e::browser::builds;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::{chat_cells, idle_plug, Rig, RigPage};
use fantastic_e2e::capture::{self, report, Extra, Fut, State, Step, Surface};
use fantastic_e2e::cdp::Page;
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

pub const PROBE: Probe = Probe { id: "state_capture", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
/// The file the preview state opens.
const NOTE: &str = "notes.md";

/// Build `fantastic-tui` debug into the e2e target, and copy it into the test's dir.
async fn debug_binary(rig: &Rig) -> Result<PathBuf> {
    let _lock = builds::build_lock(&builds::e2e_target()).await?;
    builds::cargo(&["build", "-p", "fantastic-tui"]).await?;
    let src = oslayer::exe(&builds::e2e_target().join("debug").join("fantastic"));
    let dst = oslayer::exe(&rig.art.join("fantastic-debug"));
    builds::private_copy(&src, &dst)?;
    Ok(dst)
}

/// Chats `c<from>`..`c<to>`, cells of the canvas seeded as records (a provider that is never
/// asked), with no page open: the host stopped, the records written, the host started.
async fn chats(rig: &mut Rig, from: usize, to: usize) -> Result<()> {
    let ids: Vec<String> = (from..to).map(|i| format!("c{i}")).collect();
    let mut at = Vec::new();
    for (i, id) in (from..to).zip(&ids) {
        let x = 40 + 560 * (i64::try_from(i % 2)?);
        let y = 40 + 400 * (i64::try_from(i / 2)?);
        at.push((id.as_str(), [x, y, 520, 360]));
    }
    let (cells, agents) = chat_cells(&idle_plug(), &at);
    rig.stop().await;
    rig.init(&cells, &agents, false).await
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
        // the list draws the new agent's row once it has read the tree again: the click waits for it
        ui.expect(&format!("agents_list.row({id})"), 20.0, || async { list.row(&id).present().await }).await?;
        list.click(&id).await?;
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

/// The walk (#926: each of the test's runs at its own viewport, through its own driver), grouped
/// by how many chats the page holds (empty, one, many: chats are only added); inside a group,
/// each run opens its page and takes its plain states, then each run with extras opens its page
/// again for them (an extra leaves a cell or the focus behind, so the extras come last, as in
/// the plan). `false`: a run's first page did not come up, and the walk stopped there.
async fn walk(rig: &mut Rig, cfg: &Config, runs: &[Run], r: &mut Checks, info: &mut Map<String, Value>, w: &mut Walk) -> Result<bool> {
    let dir = rig.art.join("capture");
    std::fs::create_dir_all(&dir)?;
    let plan = capture::plan();
    w.records = vec![None; plan.len()];
    for (i, s) in plan.iter().enumerate() {
        if !runs.iter().any(|run| run.name() == s.run) {
            w.records[i] = Some(report::Record::not_captured(&s.name(), &format!("the registry puts this test in no {} run", s.run)));
        }
    }
    let mut counts: Vec<usize> = plan.iter().map(|s| s.agents.count()).collect();
    counts.dedup();
    let mut have = 0;
    for want in counts {
        if have < want {
            chats(rig, have, want).await?;
            have = want;
        }
        for extras in [false, true] {
            for &run in runs {
                let tag = run.name();
                let idx: Vec<usize> = (0..plan.len()).filter(|&i| plan[i].agents.count() == want && plan[i].run == tag && (plan[i].extra != Extra::None) == extras).collect();
                if idx.is_empty() {
                    continue;
                }
                let first = w.checked.insert(tag);
                match cfg.driver(run) {
                    Driver::Chrome => {
                        let rp = open_canvas(rig, cfg, run).await?;
                        let ok = up(&rp).await?;
                        if first {
                            r.set(&format!("{tag}: 1 the debug page draws the canvas and has the page hook"), ok);
                        }
                        if !ok {
                            w.errs.entry(tag).or_default().extend(page_errors(&rp.logs()));
                            rig.close_page(rp).await?;
                            if first {
                                return Ok(false);
                            }
                            return Err(format!("the {tag} page did not come back with {want} chats").into());
                        }
                        w.opened.insert(tag);
                        let pg: &Page = &rp;
                        let ui = Ui::new(pg);
                        let list = ui.agents_list();
                        ui.until(30.0, || async { Ok(list.chats().await?.len() >= want) }).await?;
                        for i in idx {
                            w.records[i] = Some(capture::shoot(&Surface::Chrome(pg), &plan[i], step_of(&plan[i]), &dir).await);
                        }
                        w.errs.entry(tag).or_default().extend(page_errors(&rp.logs()));
                        rig.close_page(rp).await?;
                    }
                    Driver::Webkitgtk => match webkit_window(rig, cfg, run).await {
                        Ok(mut wk) => {
                            w.opened.insert(tag);
                            let ok = webkit_up(&mut wk, want).await;
                            if first {
                                r.set(&format!("{tag}: 1 the debug page draws the canvas and has the page hook"), matches!(ok, Ok(true)));
                            }
                            for i in idx {
                                w.records[i] = Some(capture::shoot(&Surface::WebKit(&wk), &plan[i], step_of(&plan[i]), &dir).await);
                            }
                            wk.close().await;
                            info.insert(format!("{tag} {want} webkitgtk_misses"), json!(wk.misses));
                            ok?;
                        }
                        Err(why) => {
                            for i in idx {
                                w.records[i] = Some(report::Record::not_captured(&plan[i].name(), &why));
                            }
                            info.insert(format!("{tag} run"), json!(format!("no WebKitGTK window: {why}")));
                        }
                    },
                }
            }
        }
    }
    let records: Vec<report::Record> = w.records.iter().flatten().cloned().collect();
    report::write(&dir, &records)?;
    let (_, note) = report::verdict(&records);
    info.insert("capture".into(), json!(note.lines().collect::<Vec<_>>()));
    info.insert("sheet".into(), json!(dir.join("sheet.html").display().to_string()));
    for &run in runs {
        let tag = run.name();
        let check = format!("{tag}: 2 every reachable state is kept, its manifest true to its spec, no picture blank");
        if w.opened.contains(tag) {
            let mine: Vec<report::Record> = records.iter().filter(|x| x.state().starts_with(&format!("{tag}-"))).cloned().collect();
            r.set(&check, report::verdict(&mine).0);
        } else {
            info.insert(check, json!("not judged: no page or window of this run opened (each state is NOT CAPTURED with why)"));
        }
    }
    let webkit: Vec<&report::Record> = records.iter().filter(|x| x.state().starts_with("webkit-")).collect();
    let webkit_reported = webkit.len() == 12 && webkit.iter().all(|x| !matches!(x, report::Record::NotCaptured { reason, .. } if reason.is_empty()));
    r.set("webkit: 3 every webkit state is in run.json, captured or NOT CAPTURED with its reason", webkit_reported);
    Ok(true)
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>, sheet: &mut Option<PathBuf>, test: &str) -> Result<()> {
    rig.binary = debug_binary(rig).await?;
    std::fs::write(rig.proj.join(NOTE), "# notes\n\nA file for the preview state.\n")?;
    rig.make_home()?;
    rig.init(&[], &[], false).await?;
    let (cfg, all) = ui_registry::load(&fantastic_e2e::repo_root())?;
    let runs = ui_registry::runs_of(&cfg, &all, test)?;
    let mut w = Walk::default();
    let res = walk(rig, &cfg, &runs, r, info, &mut w).await;
    info.insert("page_errors".into(), json!(w.errs));
    if res? {
        *sheet = Some(rig.art.join("capture"));
    }
    for &run in &runs {
        let tag = run.name();
        let check = format!("{tag}: 4 no page error");
        match (cfg.driver(run), w.errs.get(tag)) {
            (Driver::Chrome, Some(errs)) => r.set(&check, errs.is_empty()),
            (Driver::Chrome, None) => {
                info.insert(check, json!("not judged: no page of this run opened"));
            }
            (Driver::Webkitgtk, _) => {
                info.insert(check, json!("not judged: WebDriver reads no page console"));
            }
        }
    }
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    // the page's own default (no remembered choice): fit
    rig.view = None;
    let (mut r, mut info, mut sheet) = (Checks::default(), Map::new(), None);
    let test = ctx.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let res = run(&mut rig, &mut r, &mut info, &mut sheet, &test).await;
    rig.stop().await;
    res?;
    r.record(&mut rig, info, 3000);
    // the run report (SUMMARY.txt) carries the contact sheet's link
    let note = match &sheet {
        Some(dir) => report::run_line(&r.note_count(), dir),
        None => r.note_count(),
    };
    Ok(rig.finish(r.all(), &note))
}
