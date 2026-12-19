//! THE DEBUG PAGE HOOK from a probe (#922): `window.__fantastic` on the canvas page of a DEBUG
//! build (`src/tui/web/canvas/src/bundles/canvas/page_hook.js`). [`state`] reads the page's
//! semantic state (selected agent, view mode, cells and their agents, frames, open files, skin,
//! viewport class); [`set`] switches skin, view mode or viewport in place and answers the state
//! once the page has drawn two frames. A release build's page has no hook: [`release_guard`].

use crate::cdp::Page;
use serde::Deserialize;
use serde_json::Value;

/// JS: whether the page has the hook.
pub const PRESENT: &str = "typeof window.__fantastic === 'object' && window.__fantastic !== null";

/// Wait, at most `secs` s, for the hook: the canvas installs it at the end of its mount.
///
/// # Errors
/// The page could not be read.
pub async fn ready(pg: &Page, secs: f64) -> crate::Result<bool> {
    pg.until(PRESENT, secs).await
}

/// Wait, at most `secs` s, for the hook, and fail loudly when it never comes.
///
/// # Errors
/// The hook never came (the error says why it may be missing), or the page could not be read.
pub async fn hooked(pg: &Page, secs: f64) -> crate::Result<()> {
    if ready(pg, secs).await? {
        return Ok(());
    }
    Err(no_hook(secs).into())
}

/// The error when the hook never came: a probe that reads the page state sets `Rig::page_hook`,
/// so its CLI is a debug build even over a prebuilt release one.
fn no_hook(secs: f64) -> String {
    format!("ui step `the page hook` failed: no window.__fantastic after {secs} s (a release build has none: set rig.page_hook before rig.build)")
}

/// `window.__fantastic.state()`.
///
/// # Errors
/// The page could not be read, or it has no hook (a release build).
pub async fn state(pg: &Page) -> crate::Result<Value> {
    let v = pg
        .js("window.__fantastic ? window.__fantastic.state() : null")
        .await?;
    if v.is_null() {
        return Err(
            "the page has no debug page hook (window.__fantastic): a release build has none".into(),
        );
    }
    Ok(v)
}

/// A cell of the canvas as the hook reports it (`page_hook.js`, `pageState`'s cells).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookCell {
    pub id: String,
    pub handler_module: String,
    pub display_name: String,
    pub hidden: bool,
    pub min: bool,
    pub max: bool,
    /// the page has a frame for it now
    pub drawn: bool,
}

/// The mode chosen and the mode drawn.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewMode {
    pub chosen: String,
    pub shown: String,
}

/// A previewer's file (`preview_view.js`, what it reports through `showing`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenFile {
    pub cell: String,
    pub path: Option<String>,
    pub follow: bool,
}

/// The layout the tab's width draws.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub class: String,
    pub width: f64,
    pub forced: bool,
}

/// THE PAGE'S SEMANTIC STATE (`page_hook.js` `pageState`), read whole: a key the page adds or
/// drops fails the read, so the two cannot drift apart silently.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageState {
    pub canvas: String,
    /// the agent the canvas selects (`None`: none)
    pub selected: Option<String>,
    pub view_mode: ViewMode,
    /// the canvas's cells, in its order
    pub cells: Vec<HookCell>,
    /// the frames drawn now, guests included, sorted
    pub frames: Vec<String>,
    pub open_files: Vec<OpenFile>,
    pub skin: String,
    pub viewport: Viewport,
}

impl PageState {
    /// The state from the hook's answer.
    ///
    /// # Errors
    /// The answer is not a `PageState` (the error names what differs).
    pub fn parse(v: &Value) -> crate::Result<Self> {
        Self::deserialize(v)
            .map_err(|e| format!("window.__fantastic.state() is no PageState: {e}").into())
    }

    /// The cell `id`, when the canvas has it.
    #[must_use]
    pub fn cell(&self, id: &str) -> Option<&HookCell> {
        self.cells.iter().find(|c| c.id == id)
    }

    /// The ids of the cells shown (not hidden), in the canvas's order.
    #[must_use]
    pub fn shown(&self) -> Vec<&str> {
        self.cells
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| c.id.as_str())
            .collect()
    }
}

/// [`state`], typed.
///
/// # Errors
/// As [`state`] and [`PageState::parse`].
pub async fn page_state(pg: &Page) -> crate::Result<PageState> {
    PageState::parse(&state(pg).await?)
}

/// JS: `window.__fantastic.set(req)`, answering `{state}` or `{error}` (a promise, so a page
/// driven through CDP or WebDriver awaits it).
#[must_use]
pub fn set_js(req: &Value) -> String {
    format!(
        "window.__fantastic ? window.__fantastic.set({req}).then((s) => ({{state: s}}), (e) => ({{error: String(e && e.message || e)}})) : ({{error: 'the page has no debug page hook (window.__fantastic)'}})"
    )
}

/// The state out of what [`set_js`] answered.
///
/// # Errors
/// The hook refused `req` (its reason), or the page has no hook.
pub fn set_answer(req: &Value, v: &Value) -> crate::Result<Value> {
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        return Err(format!("window.__fantastic.set({req}): {e}").into());
    }
    Ok(v.get("state").cloned().unwrap_or(Value::Null))
}

/// `window.__fantastic.set(req)`: the state once the page has settled.
///
/// # Errors
/// The page could not be read, it has no hook, or the hook refused `req` (its reason).
pub async fn set(pg: &Page, req: &Value) -> crate::Result<Value> {
    let v = pg.js(&set_js(req)).await?;
    set_answer(req, &v)
}

/// THE RELEASE PAGE GUARD (#922) in the browser: `Ok(())` when the page has no
/// `window.__fantastic`, else `Err` naming it. Read it once the canvas has mounted and the page
/// has settled: the canvas installs the hook at the end of its mount.
///
/// # Errors
/// The page could not be read.
pub async fn release_guard(pg: &Page) -> crate::Result<Result<(), String>> {
    let kind = pg.js("typeof window.__fantastic").await?;
    Ok(match kind.as_str() {
        Some("undefined") => Ok(()),
        other => Err(format!(
            "window.__fantastic is defined on the page ({})",
            other.unwrap_or("?")
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn sample() -> Value {
        json!({
            "canvas": "canvas_root",
            "selected": "a",
            "view_mode": {"chosen": "fit", "shown": "col"},
            "cells": [
                {"id": "a", "handler_module": "chat.tools", "display_name": "A", "hidden": false, "min": false, "max": false, "drawn": true},
                {"id": "h", "handler_module": "x.tools", "display_name": "", "hidden": true, "min": false, "max": false, "drawn": false}
            ],
            "frames": ["a"],
            "open_files": [{"cell": "p", "path": null, "follow": true}],
            "skin": "night",
            "viewport": {"class": "column", "width": 390, "forced": true}
        })
    }

    #[test]
    fn a_page_with_no_hook_fails_the_step_and_says_how_a_probe_gets_one() {
        let e = no_hook(30.0);
        assert!(e.starts_with("ui step `the page hook` failed"), "{e}");
        assert!(
            e.contains("release build") && e.contains("rig.page_hook"),
            "{e}"
        );
    }

    #[test]
    fn the_hooks_state_reads_whole() {
        let s = PageState::parse(&sample()).expect("a PageState");
        assert_eq!(s.selected.as_deref(), Some("a"));
        assert_eq!(
            (s.view_mode.chosen.as_str(), s.view_mode.shown.as_str()),
            ("fit", "col")
        );
        assert!(s.cell("a").is_some_and(|c| c.drawn));
        assert_eq!(s.shown(), ["a"]);
        assert_eq!(s.open_files[0].path, None);
        assert!(s.viewport.forced && s.viewport.width == 390.0);
        let mut none = sample();
        none["selected"] = Value::Null;
        assert_eq!(PageState::parse(&none).expect("a PageState").selected, None);
    }

    #[test]
    fn a_key_the_page_adds_or_drops_fails_the_read_and_is_named() {
        let mut more = sample();
        more["zoom"] = json!(2);
        assert!(PageState::parse(&more)
            .unwrap_err()
            .to_string()
            .contains("zoom"));
        let mut less = sample();
        less.as_object_mut().expect("an object").remove("skin");
        assert!(PageState::parse(&less)
            .unwrap_err()
            .to_string()
            .contains("skin"));
        let mut cell = sample();
        cell["cells"][0]["color"] = json!("red");
        assert!(PageState::parse(&cell)
            .unwrap_err()
            .to_string()
            .contains("color"));
    }

    /// The keys of the object literal the page builds: found by `anchors` in turn in `src`, the
    /// last ending at the literal's `{`; its own keys only (a nested literal's are not), each a
    /// `key: value` or a shorthand `key`.
    fn literal_keys(src: &str, anchors: &[&str]) -> Vec<String> {
        let mut at = 0;
        for a in anchors {
            at += src[at..]
                .find(a)
                .unwrap_or_else(|| panic!("no {a:?} in the page source"))
                + a.len();
        }
        assert!(
            src[..at].ends_with('{'),
            "the last anchor ends at the literal's brace"
        );
        let mut keys = Vec::new();
        let mut depth = 1;
        let mut entry = true;
        let mut quote: Option<char> = None;
        let mut chars = src[at..].chars().peekable();
        while let Some(c) = chars.next() {
            if let Some(q) = quote {
                if c == '\\' {
                    chars.next();
                } else if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '"' | '\'' | '`' => quote = Some(c),
                '{' | '(' | '[' => depth += 1,
                '}' | ')' | ']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                ',' if depth == 1 => entry = true,
                c if depth == 1 && entry && (c.is_ascii_alphabetic() || c == '_') => {
                    let mut key = c.to_string();
                    while let Some(&n) = chars.peek() {
                        if !(n.is_ascii_alphanumeric() || n == '_') {
                            break;
                        }
                        key.push(n);
                        chars.next();
                    }
                    keys.push(key);
                    entry = false;
                }
                _ => {}
            }
        }
        keys
    }

    #[test]
    fn the_rust_state_has_the_keys_of_the_pages() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("e2e/ sits in the repo");
        let hook = std::fs::read_to_string(
            repo.join("src/tui/web/canvas/src/bundles/canvas/page_hook.js"),
        )
        .expect("page_hook.js");
        let preview = std::fs::read_to_string(
            repo.join("src/tui/web/canvas/src/bundles/preview/preview_view.js"),
        )
        .expect("preview_view.js");
        let state = sample();
        let keys = |v: &Value| {
            v.as_object()
                .expect("an object")
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        let page = literal_keys(&hook, &["export function pageState(", "return {"]);
        assert_eq!(page, keys(&state), "the page state");
        let cell = literal_keys(&hook, &["cells: ids.map((id) => {", "return {"]);
        assert_eq!(cell, keys(&state["cells"][0]), "a cell of the page state");
        let shown = literal_keys(&preview, &["showing(ctx.id, () => ({"]);
        assert_eq!(shown, keys(&state["open_files"][0]), "a previewer's file");
        // the sample is what the parser takes whole: its keys are the Rust structs' keys
        PageState::parse(&state).expect("the sample parses");
    }
}
