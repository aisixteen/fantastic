//! Read the page's inline read-only views (store, scheduler): their rows as text
//!
//!
//! Each view is its agent's renderer, drawn in the shadow root of its frame's body as
//! `.ro-view.<name> .body`, one `div` per row; the header carries the `⟳ refresh` button.

use crate::cdp::Page;
use serde_json::Value;
use std::time::Duration;

/// JS: every element matching `sel` in the renderers' shadow roots, in page order.
fn in_roots(sel: &str) -> String {
    format!(
        "[...document.querySelectorAll('.agent-frame .frame-body')].flatMap(b=>b.shadowRoot?[...b.shadowRoot.querySelectorAll({})]:[])",
        serde_json::to_string(sel).unwrap_or_default()
    )
}

/// The text of every row of the `name` view (`store`, `scheduler`), whitespace trimmed.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn lines(pg: &Page, name: &str) -> crate::Result<Vec<String>> {
    let got = pg
        .js(&format!(
            "{}.map(d => d.textContent.trim())",
            in_roots(&format!(".ro-view.{name} .body > div"))
        ))
        .await?;
    Ok(got
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| v.as_str().unwrap_or("").to_string())
        .collect())
}

/// Whether some row of the view satisfies `want` (a function of the row's text) within `secs`.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn until_line(
    pg: &Page,
    name: &str,
    want: impl Fn(&str) -> bool,
    secs: f64,
) -> crate::Result<bool> {
    for _ in 0..((secs * 5.0) as u64) {
        if lines(pg, name).await?.iter().any(|t| want(t)) {
            return Ok(true);
        }
        // NO EVENT: CDP has no event for a row of a view; it is read on this grain
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(false)
}

/// Press the view's `⟳ refresh`.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn refresh(pg: &Page, name: &str) -> crate::Result<bool> {
    pg.js_true(&format!(
        "(() => {{ const b = {}[0]; if (!b) return false; b.click(); return true; }})()",
        in_roots(&format!(".ro-view.{name} button.refresh"))
    ))
    .await
}

/// Press the first element matching `sel` in the `name` view's rows (a row's control).
///
/// # Errors
/// As [`Page::cdp`].
pub async fn press(pg: &Page, name: &str, sel: &str) -> crate::Result<bool> {
    pg.js_true(&format!(
        "(() => {{ const b = {}[0]; if (!b) return false; b.click(); return true; }})()",
        in_roots(&format!(".ro-view.{name} .body {sel}"))
    ))
    .await
}

/// Keep what the view showed in the summary (its first 20 rows).
pub fn shown(info: &mut serde_json::Map<String, Value>, name: &str, rows: &[String]) {
    info.insert(
        name.to_string(),
        Value::Array(
            rows.iter()
                .take(20)
                .map(|r| Value::String(r.clone()))
                .collect(),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_read_in_the_shadow_roots() {
        let js = in_roots(".ro-view.store .body > div");
        assert!(
            js.contains("b.shadowRoot.querySelectorAll(\".ro-view.store .body > div\")"),
            "{js}"
        );
    }

    #[test]
    fn shown_keeps_twenty_rows() {
        let mut info = serde_json::Map::new();
        let rows: Vec<String> = (0..30).map(|i| i.to_string()).collect();
        shown(&mut info, "store", &rows);
        assert_eq!(info["store"].as_array().unwrap().len(), 20);
    }
}
