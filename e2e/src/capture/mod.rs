//! STATE CAPTURE (#927): take the canvas page through named states with the debug page hook
//! (`window.__fantastic.set`) and keep, per state, a PNG and a semantic manifest to look at.
//!
//! * [`plan`] names the states: fit, col and spatial; each stock skin; wide, narrow and webkit;
//!   no agent, one and many; the action popup open; the file preview.
//! * [`shoot`] takes the page into one state and keeps `<state>.png` and `<state>.json` (its
//!   [`manifest::Manifest`]); a state it cannot reach is NOT CAPTURED, with the reason.
//! * [`spec::check`] holds each manifest against the state's [`spec_for`] (required parts there,
//!   inside the viewport, frames of different agents apart, non-zero size), and [`spec::picture`]
//!   fails a blank picture.
//! * [`report::write`] writes `run.json` (each state captured or NOT CAPTURED) and `sheet.html`,
//!   the contact sheet of every state for a person or a review agent to look at.
//!
//! A UI change counts as done only after someone looked at the sheet: the tool keeps the
//! pictures; it does not judge them beyond the spec.

pub mod manifest;
pub mod png;
pub mod report;
pub mod spec;

use crate::browser::page_hook;
use crate::cdp::Page;
use crate::webdriver::WebKitGtk;
use manifest::Manifest;
use serde_json::{json, Value};
use spec::Spec;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;

/// The view modes.
pub const MODES: [&str; 3] = ["fit", "col", "spatial"];
/// The stock skins (the skin agent's, the page's `skin/stock/*.js`).
pub const SKINS: [&str; 4] = ["day", "dark", "glass", "ember"];
/// The runs (#926): Chrome wide, Chrome narrow (col drawn by the width), WebKitGTK.
pub const RUNS: [&str; 3] = ["wide", "narrow", "webkit"];

/// How many agents the page holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Agents {
    /// None.
    Empty,
    /// One.
    One,
    /// Several ([`MANY`]).
    Many,
}

/// The agents [`Agents::Many`] means.
pub const MANY: usize = 4;

impl Agents {
    /// Its name in a state's name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::One => "one",
            Self::Many => "many",
        }
    }

    /// How many agents.
    #[must_use]
    pub fn count(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::One => 1,
            Self::Many => MANY,
        }
    }
}

/// What a state opens beyond the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extra {
    /// Nothing.
    None,
    /// The file preview of a file in the project.
    Preview,
    /// The action popup.
    Popup,
}

/// One named state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// `wide`, `narrow` or `webkit`.
    pub run: &'static str,
    /// The view mode.
    pub mode: &'static str,
    /// The skin.
    pub skin: &'static str,
    /// The agents on the page.
    pub agents: Agents,
    /// What it opens beyond the view.
    pub extra: Extra,
}

impl State {
    /// `<run>-<mode>-<skin>-<agents>[-popup|-preview]`: the file names its picture and manifest take.
    #[must_use]
    pub fn name(&self) -> String {
        let extra = match self.extra {
            Extra::None => "",
            Extra::Preview => "-preview",
            Extra::Popup => "-popup",
        };
        format!(
            "{}-{}-{}-{}{extra}",
            self.run,
            self.mode,
            self.skin,
            self.agents.name()
        )
    }

    /// The `__fantastic.set` request that puts the page in this state's view.
    #[must_use]
    pub fn set_request(&self) -> Value {
        // the run's real page size draws the layout (`Surface::size`); nothing is forced
        json!({"skin": self.skin, "view_mode": self.mode, "viewport": Value::Null})
    }
}

/// Every state, grouped by how many agents the page holds (empty, one, many) so a capture adds
/// agents by calls and never relaunches; inside a group, the extras last (the preview before the
/// popup, which takes the focus).
#[must_use]
pub fn plan() -> Vec<State> {
    let mut out = Vec::new();
    let st = |run, mode, skin, agents, extra| State {
        run,
        mode,
        skin,
        agents,
        extra,
    };
    out.push(st("wide", "fit", "dark", Agents::Empty, Extra::None));
    for run in RUNS {
        for mode in MODES {
            for skin in SKINS {
                out.push(st(run, mode, skin, Agents::One, Extra::None));
            }
        }
    }
    out.push(st("wide", "fit", "dark", Agents::One, Extra::Preview));
    out.push(st("wide", "spatial", "dark", Agents::One, Extra::Popup));
    out.push(st("wide", "fit", "dark", Agents::Many, Extra::None));
    out.push(st("wide", "col", "dark", Agents::Many, Extra::None));
    out.push(st("narrow", "col", "dark", Agents::Many, Extra::None));
    out
}

/// What state `s` must draw. In fit the frames lie inside the viewport and apart; col (and the
/// narrow run, which forces it) is one dock (#1099): each cell a leaf, side by side, so there the
/// leaves' bodies are only apart; spatial lets the frames sit anywhere. The agents list is drawn in the wide run (the narrow run may
/// fold it away). A frame is drawn once the page holds an agent; the popup, when open.
#[must_use]
pub fn spec_for(s: &State) -> Spec {
    let mut out = Spec::default();
    if s.run == "wide" {
        out.required.push("agents-list".into());
        out.inside.push("agents-list".into());
    }
    if s.agents != Agents::Empty {
        // the narrow run is forced to col: its cells are the dock's leaves, not frames
        let docked = s.mode == "col" || s.run == "narrow";
        let body = if docked { "leaf-body" } else { "frame-body" };
        out.required.push(body.into());
        if s.mode == "fit" && !docked {
            out.inside.push("frame-head".into());
        }
        if s.mode != "spatial" || docked {
            out.apart.push(body.into());
        }
    }
    if s.extra == Extra::Popup {
        out.required.push("action-popup".into());
        out.inside.push("action-popup".into());
    }
    out
}

/// A boxed future borrowing the page.
pub type Fut<'a> = Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>>;
/// A step that opens a state's extra on the page (the popup, the preview).
pub type Step = for<'a> fn(&'a Page) -> Fut<'a>;

/// The window a state is taken in: a Chrome page (CDP) or a WebKitGTK window (WebDriver).
pub enum Surface<'a> {
    /// The `wide` and `narrow` runs.
    Chrome(&'a Page),
    /// The `webkit` run.
    WebKit(&'a WebKitGtk),
}

impl Surface<'_> {
    /// The run `s` belongs to is this surface's.
    #[must_use]
    pub fn takes(&self, s: &State) -> bool {
        matches!(self, Self::WebKit(_)) == (s.run == "webkit")
    }

    /// A Chrome page takes the page size the registry gives `s`'s run (#926), so the layout,
    /// element sizes and media queries all see that width. The WebKitGTK window keeps its own.
    async fn size(&self, s: &State) -> crate::Result<()> {
        let Self::Chrome(pg) = self else {
            return Ok(());
        };
        let (cfg, _) = crate::ui_registry::load(&crate::Harness::base().repo)?;
        let run = crate::ui_registry::Run::ALL
            .into_iter()
            .find(|r| r.name() == s.run)
            .ok_or_else(|| format!("{} is no registry run", s.run))?;
        let (w, h) = crate::browser::rig::run_viewport(&cfg, run)?;
        pg.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": w, "height": h, "deviceScaleFactor": 1, "mobile": false}),
        )
        .await?;
        Ok(())
    }

    async fn set(&self, req: &Value) -> crate::Result<()> {
        match self {
            Self::Chrome(pg) => page_hook::set(pg, req).await.map(drop),
            Self::WebKit(wk) => {
                page_hook::set_answer(req, &wk.js(&page_hook::set_js(req)).await?).map(drop)
            }
        }
    }

    /// What [`manifest::READ`] answers on this surface (the parts drawn now, the viewport), for
    /// [`Manifest::of`].
    ///
    /// # Errors
    /// The page could not be read, or the read threw.
    pub async fn manifest(&self) -> crate::Result<Value> {
        let body = crate::ui::js::wrap(manifest::READ);
        let v = match self {
            Self::Chrome(pg) => pg.js(&body).await?,
            Self::WebKit(wk) => wk.js(&body).await?,
        };
        crate::ui::js::answer("capture.manifest", v)
    }

    async fn png(&self) -> crate::Result<Vec<u8>> {
        match self {
            Self::Chrome(pg) => {
                let shot = pg
                    .cdp("Page.captureScreenshot", json!({"format": "png"}))
                    .await?;
                png::base64(
                    shot["data"]
                        .as_str()
                        .ok_or("Page.captureScreenshot answered no data")?,
                )
            }
            Self::WebKit(wk) => wk.screenshot().await,
        }
    }
}

/// Take `sf` into state `s` (`open` opens its extra, if it has one) and keep its picture and
/// manifest in `dir`; the record says what was kept and what is wrong with it, or why the state
/// was not captured.
pub async fn shoot(sf: &Surface<'_>, s: &State, open: Option<Step>, dir: &Path) -> report::Record {
    let name = s.name();
    match keep(sf, s, open, dir).await {
        Ok(r) => r,
        Err(e) => report::Record::not_captured(&name, &e.to_string()),
    }
}

async fn keep(
    sf: &Surface<'_>,
    s: &State,
    open: Option<Step>,
    dir: &Path,
) -> crate::Result<report::Record> {
    let name = s.name();
    if !sf.takes(s) {
        return Err(format!("{name} is a {} state, taken in the other window", s.run).into());
    }
    sf.size(s).await?;
    sf.set(&s.set_request()).await?;
    match (s.extra, open, sf) {
        (Extra::None, _, _) => {}
        (_, Some(step), Surface::Chrome(pg)) => step(pg)
            .await
            .map_err(|e| format!("its step did not open: {e}"))?,
        (_, Some(_), Surface::WebKit(_)) => {
            return Err("its step drives a Chrome page; the webkit run has none".into())
        }
        (_, None, _) => return Err("no step opens it".into()),
    }
    let bytes = sf.png().await?;
    std::fs::write(dir.join(format!("{name}.png")), &bytes)?;
    let v = sf.manifest().await?;
    let m = Manifest::of(&name, &v)?;
    std::fs::write(
        dir.join(format!("{name}.json")),
        serde_json::to_string_pretty(&m)?,
    )?;
    let mut problems = spec::check(&m, &spec_for(s));
    match png::decode(&bytes) {
        Ok(img) => problems.extend(spec::picture(&name, &img)),
        Err(e) => problems.push(format!("{name}: the picture could not be read back: {e}")),
    }
    Ok(report::Record::captured(&name, problems))
}

#[cfg(test)]
mod tests;
