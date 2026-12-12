//! E285 state_capture — #927: the canvas page taken through its named states, a picture and a
//! semantic manifest kept per state, each held against its spec.
//!
//! Why whole product: layout (clipping, overlap, a blank pane) shows only on a real page.
//!
//! The probe builds `fantastic-tui` debug (the page hook `window.__fantastic` is in debug builds
//! only, #922), opens the canvas once and walks [`capture::plan`]: the agents grow by calls
//! (`create` on the canvas), never by a relaunch; each state is set through the hook and kept by
//! [`capture::shoot`]. The webkit states are NOT CAPTURED here (a WebKitGTK window, no screenshot
//! yet), with that reason in `run.json`. The artifacts dir keeps `capture/`: every `<state>.png`
//! and `<state>.json`, `run.json` and `sheet.html`, the contact sheet to look at.

use fantastic_e2e::browser::builds;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::capture::{self, report, Extra, Fut, Step};
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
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

/// Chat `c<i>`, a cell of the canvas, made by the canvas's `create` (no relaunch).
async fn chat(rig: &Rig, i: usize) -> Result<()> {
    let x = 40 + 560 * (i64::try_from(i % 2)?);
    let y = 40 + 400 * (i64::try_from(i / 2)?);
    let made = rig
        .web_call(
            CANVAS,
            CANVAS,
            json!({"type": "create", "record": {"id": format!("c{i}"), "handler_module": "vllm_backend.tools", "endpoint": "http://127.0.0.1:9", "model": "none",
                "context_window": 32768, "max_tokens": 4096, "kv_slots": 4, "kv_overflow": "evict"}, "meta": {"x": x, "y": y, "w": 520, "h": 360}}),
        )
        .await?;
    if made.get("error").is_some() {
        return Err(format!("could not make c{i}: {made}").into());
    }
    Ok(())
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
        let before = ui.canvas().cells().await?.len();
        files.open(&row).await?;
        if !ui.until(20.0, || async { Ok(ui.canvas().cells().await?.len() > before) }).await? {
            return Err(format!("opening {row} drew no new cell").into());
        }
        Ok(())
    })
}

async fn walk(rig: &Rig, pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let ui = Ui::new(pg);
    let up = ui.until(30.0, || async { ui.canvas().present().await }).await? && page_hook::ready(pg, 30.0).await?;
    r.set("1 the debug page draws the canvas and has the page hook", up);
    if !up {
        return Ok(());
    }
    let dir = rig.art.join("capture");
    std::fs::create_dir_all(&dir)?;
    let (mut have, mut records) = (0, Vec::new());
    for s in capture::plan() {
        let want = s.agents.count();
        while have < want {
            chat(rig, have).await?;
            have += 1;
        }
        let list = ui.agents_list();
        ui.until(30.0, || async { Ok(list.chats().await?.len() >= want) }).await?;
        let open: Option<Step> = match s.extra {
            Extra::None => None,
            Extra::Preview => Some(preview),
            Extra::Popup => Some(popup),
        };
        records.push(capture::shoot(pg, &s, open, &dir).await);
    }
    report::write(&dir, &records)?;
    let (ok, note) = report::verdict(&records);
    info.insert("capture".into(), json!(note.lines().collect::<Vec<_>>()));
    info.insert("sheet".into(), json!(dir.join("sheet.html").display().to_string()));
    r.set("2 every reachable state is kept, its manifest true to its spec, no picture blank", ok);
    let webkit_reported = records.iter().filter(|x| x.state().starts_with("webkit-")).all(|x| matches!(x, report::Record::NotCaptured { .. }));
    r.set("3 every webkit state is in run.json as NOT CAPTURED, with its reason", webkit_reported);
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    rig.binary = debug_binary(rig).await?;
    std::fs::write(rig.proj.join(NOTE), "# notes\n\nA file for the preview state.\n")?;
    rig.make_home(None, "plug")?;
    rig.init(&[], &[], false).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    rp.open(&rig.url_of(CANVAS)).await?;
    let res = walk(rig, &rp, r, info).await;
    let errs = page_errors(&rp.logs());
    info.insert("page_errors".into(), json!(errs));
    rig.close_page(rp).await?;
    res?;
    r.set("4 no page error", errs.is_empty());
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    // the page's own default (no remembered choice): fit
    rig.view = None;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
