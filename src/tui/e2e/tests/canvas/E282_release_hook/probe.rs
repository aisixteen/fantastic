//! E282 release_hook — #922: the debug page hook `window.__fantastic` is in debug builds only.
//!
//! Why whole product: the release guard is about the page a real release binary serves, in a real browser.
//!
//! The probe takes `fantastic-tui` in release and in debug, each the run's prebuilt one of that
//! profile or built here (never `FANTASTIC_BIN`, whose profile is unknown), runs the release binary over the project, then the debug one over the same project.
//! On each page it waits for the canvas and for the page to settle, then reads the guard
//! ([`page_hook::release_guard`]): the release page passes it; the debug page fails it (the
//! guard's negative control) and its hook answers `state()` and `set()`.

use fantastic_e2e::browser::builds;
use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::page_hook;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::oslayer;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::ui::Ui;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

pub const PROBE: Probe = Probe { id: "release_hook", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const CANVAS: &str = "canvas_root";
/// The keys of the hook's `state()` (page_hook.js `pageState`).
const KEYS: [&str; 8] = ["canvas", "selected", "view_mode", "cells", "frames", "open_files", "skin", "viewport"];

/// `fantastic-tui` in `profile` (`debug` | `release`), the run's prebuilt one or built here into the e2e target, copied into the test's dir.
async fn binary(rig: &Rig, profile: &str) -> Result<PathBuf> {
    let _lock = builds::build_lock(&builds::e2e_target()).await?;
    let release = profile == "release";
    let prebuilt = if release { builds::prebuilt_release() } else { builds::prebuilt_debug() };
    let src = match prebuilt {
        Some(p) => p,
        None => {
            let mut args = vec!["build", "-p", "fantastic-tui"];
            if release {
                args.push("--release");
            }
            builds::cargo(&args).await?;
            oslayer::exe(&builds::e2e_target().join(profile).join("fantastic"))
        }
    };
    let dst = oslayer::exe(&rig.art.join(format!("fantastic-{profile}")));
    builds::private_copy(&src, &dst)?;
    Ok(dst)
}

/// The canvas is up and the page has settled: the hook, when there is one, is installed by then.
async fn mounted(pg: &Page) -> Result<bool> {
    let ui = Ui::new(pg);
    let canvas = ui.canvas();
    let up = ui.until(30.0, || canvas.present()).await?;
    pg.settled().await?;
    Ok(up)
}

async fn release(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    r.set("1 the release page draws the canvas", mounted(pg).await?);
    let guard = page_hook::release_guard(pg).await?;
    info.insert("release_guard".into(), json!(format!("{guard:?}")));
    r.set("2 the release page has no window.__fantastic", guard.is_ok());
    let errs = page_errors(&pg.logs());
    info.insert("release_page_errors".into(), json!(errs));
    r.set("9a no page error on the release page", errs.is_empty());
    Ok(())
}

async fn debug(pg: &Page, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let up = mounted(pg).await?;
    // the hook's module can run after the page settles (native modules load on their own, #1100):
    // the negative control reads the guard once the hook is there
    let hooked = page_hook::ready(pg, 10.0).await?;
    let guard = page_hook::release_guard(pg).await?;
    info.insert("debug_guard".into(), json!(format!("{guard:?}")));
    r.set("3 the guard fails on the debug page, naming window.__fantastic", up && hooked && guard.as_ref().is_err_and(|e| e.contains("window.__fantastic")));
    if !hooked {
        return Ok(());
    }
    let s = page_hook::state(pg).await?;
    info.insert("state".into(), s.clone());
    let shape = s.as_object().is_some_and(|o| {
        let mut keys: Vec<&str> = o.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut want = KEYS;
        want.sort_unstable();
        keys == want
    });
    r.set("4 state() answers the canvas, every key of its shape", shape && s["canvas"] == CANVAS);
    let canvas = Ui::new(pg).canvas();
    let s = page_hook::set(pg, &json!({"view_mode": "spatial"})).await?;
    let drawn = canvas.shown_mode().await?.unwrap_or_default();
    r.set("5 set view_mode spatial in place", s["view_mode"] == json!({"chosen": "spatial", "shown": "spatial"}) && drawn == "spatial");
    let col = page_hook::set(pg, &json!({"viewport": "column"})).await?;
    let drawn = canvas.shown_mode().await?.unwrap_or_default();
    let back = page_hook::set(pg, &json!({"viewport": null})).await?;
    info.insert("viewport".into(), json!([col["viewport"].clone(), back["viewport"].clone()]));
    r.set(
        "6 set viewport column forces col; null gives the window's width back",
        col["viewport"]["class"] == "column" && col["view_mode"]["shown"] == "col" && drawn == "col" && back["viewport"]["forced"] == false && back["view_mode"]["shown"] == "spatial",
    );
    let s = page_hook::set(pg, &json!({"skin": "day"})).await?;
    let shown = Ui::new(pg).skin().await?;
    r.set("7 set skin day installs it", s["skin"] == "day" && shown.as_deref() == Some("day"));
    let refused = page_hook::set(pg, &json!({"zoom": 2})).await;
    info.insert("refused".into(), json!(refused.as_ref().err().map(ToString::to_string)));
    r.set("8 set refuses an unknown key, naming it", refused.is_err_and(|e| e.to_string().contains("unknown key \"zoom\"")));
    let errs = page_errors(&pg.logs());
    info.insert("debug_page_errors".into(), json!(errs));
    r.set("9b no page error on the debug page", errs.is_empty());
    Ok(())
}

async fn run(rig: &mut Rig, r: &mut Checks, info: &mut Map<String, Value>) -> Result<()> {
    let release_bin = binary(rig, "release").await?;
    let debug_bin = binary(rig, "debug").await?;
    rig.make_home()?;
    rig.binary = release_bin;
    rig.init(&[], &[], false).await?;
    let rp = rig.page(1400, 900, &[]).await?;
    let res = release(&rp, r, info).await;
    rig.close_page(rp).await?;
    res?;
    rig.stop().await;
    rig.binary = debug_bin;
    rig.start().await?;
    let rp = rig.page(1400, 900, &[]).await?;
    let res = debug(&rp, r, info).await;
    rig.close_page(rp).await?;
    res
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let mut rig = Rig::new(&ctx.dir, false)?;
    let (mut r, mut info) = (Checks::default(), Map::new());
    let res = run(&mut rig, &mut r, &mut info).await;
    rig.stop().await;
    res?;
    Ok(r.finish(&mut rig, info, 3000))
}
