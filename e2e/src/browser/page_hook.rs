//! THE DEBUG PAGE HOOK from a probe (#922): `window.__fantastic` on the canvas page of a DEBUG
//! build (`src/tui/web/canvas/src/bundles/canvas/page_hook.ts`). [`state`] reads the page's
//! semantic state (selected agent, view mode, cells and their agents, frames, open files, skin,
//! viewport class); [`set`] switches skin, view mode or viewport in place and answers the state
//! once the page has drawn two frames. A release build's page has no hook: [`release_guard`].

use crate::cdp::Page;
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

/// `window.__fantastic.state()`.
///
/// # Errors
/// The page could not be read, or it has no hook (a release build).
pub async fn state(pg: &Page) -> crate::Result<Value> {
    let v = pg.js("window.__fantastic ? window.__fantastic.state() : null").await?;
    if v.is_null() {
        return Err("the page has no debug page hook (window.__fantastic): a release build has none".into());
    }
    Ok(v)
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
        other => Err(format!("window.__fantastic is defined on the page ({})", other.unwrap_or("?"))),
    })
}
