//! THE CAPTURE REPORT (#927): `run.json`, each state captured (its picture, its manifest, the
//! spec's problems) or NOT CAPTURED (the reason), and `sheet.html`, the contact sheet: every
//! state as a tile, for a person or a review agent to look at.

use serde_json::{json, Value};
use std::path::Path;

/// One state's record.
#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    /// Kept: `<state>.png` and `<state>.json`, and what the spec found wrong.
    Captured {
        /// The state.
        state: String,
        /// The spec's and the picture's problems, each starting with the state.
        problems: Vec<String>,
    },
    /// Not reached.
    NotCaptured {
        /// The state.
        state: String,
        /// Why.
        reason: String,
    },
}

impl Record {
    /// A kept state.
    #[must_use]
    pub fn captured(state: &str, problems: Vec<String>) -> Self {
        Self::Captured {
            state: state.to_string(),
            problems,
        }
    }

    /// A state not reached, and why.
    #[must_use]
    pub fn not_captured(state: &str, reason: &str) -> Self {
        Self::NotCaptured {
            state: state.to_string(),
            reason: reason.to_string(),
        }
    }

    /// The state's name.
    #[must_use]
    pub fn state(&self) -> &str {
        match self {
            Self::Captured { state, .. } | Self::NotCaptured { state, .. } => state,
        }
    }

    /// Why it was not captured; `None` for a kept state.
    #[must_use]
    pub fn missed(&self) -> Option<&str> {
        match self {
            Self::Captured { .. } => None,
            Self::NotCaptured { reason, .. } => Some(reason),
        }
    }

    /// Its `run.json` entry.
    #[must_use]
    pub fn json(&self) -> Value {
        match self {
            Self::Captured { state, problems } => {
                json!({"state": state, "captured": true, "png": format!("{state}.png"), "manifest": format!("{state}.json"), "problems": problems})
            }
            Self::NotCaptured { state, reason } => {
                json!({"state": state, "captured": false, "reason": format!("NOT CAPTURED: {reason}")})
            }
        }
    }
}

/// The run's one verdict: `(ok, note)`. It fails on any spec problem and when nothing was
/// captured; a state NOT CAPTURED is reported here and judged by its case. The note counts and
/// lists.
#[must_use]
pub fn verdict(records: &[Record]) -> (bool, String) {
    let kept = records
        .iter()
        .filter(|r| matches!(r, Record::Captured { .. }))
        .count();
    let problems: Vec<&String> = records
        .iter()
        .flat_map(|r| {
            if let Record::Captured { problems, .. } = r {
                problems.iter().collect()
            } else {
                Vec::new()
            }
        })
        .collect();
    let mut note = format!(
        "{kept} of {} states captured, {} spec problems",
        records.len(),
        problems.len()
    );
    for p in &problems {
        note.push_str(&format!("\n{p}"));
    }
    for r in records {
        if let Record::NotCaptured { state, reason } = r {
            note.push_str(&format!("\n{state}: NOT CAPTURED: {reason}"));
        }
    }
    (kept > 0 && problems.is_empty(), note)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The contact sheet: one tile per state in `records` order, its picture (or the reason it
/// has none) and its problems under it.
#[must_use]
pub fn sheet(records: &[Record]) -> String {
    let mut tiles = String::new();
    for r in records {
        let (body, notes, class) = match r {
            Record::Captured { state, problems } => (
                format!("<img src=\"{}.png\" alt=\"{}\">", esc(state), esc(state)),
                problems
                    .iter()
                    .map(|p| format!("<li>{}</li>", esc(p)))
                    .collect::<String>(),
                if problems.is_empty() { "ok" } else { "bad" },
            ),
            Record::NotCaptured { reason, .. } => (
                format!("<div class=\"none\">NOT CAPTURED: {}</div>", esc(reason)),
                String::new(),
                "none",
            ),
        };
        tiles.push_str(&format!("<figure class=\"{class}\">{body}<figcaption>{}</figcaption><ul>{notes}</ul></figure>\n", esc(r.state())));
    }
    format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n<title>capture contact sheet</title>\n<style>\n\
body{{font:13px system-ui,sans-serif;margin:16px}}\n\
.grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(320px,1fr));gap:12px}}\n\
figure{{margin:0;border:2px solid #8a8;padding:6px}} figure.bad{{border-color:#c44}} figure.none{{border-color:#aaa}}\n\
img{{width:100%;display:block}} .none{{padding:40px 8px;color:#666}} ul{{margin:4px 0;padding-left:18px;color:#c44}}\n\
</style>\n<h1>capture contact sheet</h1>\n<div class=\"grid\">\n{tiles}</div>\n"
    )
}

/// The run report's line for the probe (the test's note in the run's `SUMMARY.txt`): `note`,
/// then where the contact sheet in `dir` is.
#[must_use]
pub fn run_line(note: &str, dir: &Path) -> String {
    format!(
        "{note} — contact sheet: {}",
        dir.join("sheet.html").display()
    )
}

/// Write `run.json` and `sheet.html` into `dir`.
///
/// # Errors
/// A file cannot be written.
pub fn write(dir: &Path, records: &[Record]) -> crate::Result<()> {
    let (ok, _) = verdict(records);
    let run = json!({"passed": ok, "states": records.iter().map(Record::json).collect::<Vec<_>>()});
    std::fs::write(dir.join("run.json"), serde_json::to_string_pretty(&run)?)?;
    std::fs::write(dir.join("sheet.html"), sheet(records))?;
    Ok(())
}
