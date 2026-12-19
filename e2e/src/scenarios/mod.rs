//! SCENARIO FOLDERS (#924): every bug starts as a scenario.
//!
//! `e2e/scenarios/SNN-<slug>/` holds:
//! - `README.md`: `## Problem`, `## Issue` (the issue it came from, `#N`), `## Tested`, and
//!   `## Negative control` (which wrong value or broken line makes it fail, and the proof that
//!   it did);
//! - `data.yaml` ([`Data`]): the records, the calls in order with the answers they must settle with (`expect.settles`),
//!   the canvas state they must leave, the agents list's rows and the page state the page must show;
//! - its kernel-level part is [`run::kernel`] driven by `data.yaml` (no browser);
//! - its UI step, only where the page is the input path, is a function in [`steps`] keyed by
//!   the scenario id: it uses the driver ([`crate::ui::Ui`]) and only data and ids.
//!
//! The test bodies are shared functions of a scenario id ([`run::scenario`]): a pass at kernel
//! level with a failure in the UI part means the page's input path is broken, and the failure
//! says so. Every failure starts with the scenario id. `e2e/scenarios/README.md` is the
//! generated index ([`index`]): one line per scenario.

pub mod run;
pub mod steps;

use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The README's sections, in order; each must be present and say something.
pub const SECTIONS: [&str; 4] = ["Problem", "Issue", "Tested", "Negative control"];

/// One call of a scenario: a call the way the canvas page makes one.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    /// the canvas whose socket carries it (`canvas_root` when left out)
    #[serde(default = "root")]
    pub canvas: String,
    /// the agent it goes to
    pub target: String,
    /// what it sends
    pub payload: Value,
}

/// What a scenario leaves, and what the page must show.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// the answer each call settles with, in the calls' order (each a subset, [`subset`]; `~`:
    /// any answer that is no error); empty: every call is held to "no error"
    #[serde(default)]
    pub settles: Vec<Option<Value>>,
    /// canvas id → what its `state` must hold (a subset)
    #[serde(default)]
    pub state: Map<String, Value>,
    /// the agent ids the page's agents list shows after the UI step, in its order
    #[serde(default)]
    pub rows: Option<Vec<String>>,
    /// what the page's semantic state (`window.__fantastic.state()`) must hold, after the UI step
    #[serde(default)]
    pub page: Option<Value>,
}

/// A scenario's `data.yaml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// the issue it came from
    pub issue: u32,
    /// the canvas the page opens (`canvas_root` when left out)
    #[serde(default = "root")]
    pub page: String,
    /// the page's size `[width, height]`
    #[serde(default = "wide")]
    pub viewport: [u32; 2],
    /// the calls, in order
    #[serde(default)]
    pub calls: Vec<Call>,
    /// what they leave and what the page shows
    #[serde(default)]
    pub expect: Expect,
}

fn root() -> String {
    "canvas_root".to_string()
}

fn wide() -> [u32; 2] {
    [1400, 900]
}

/// A scenario, read from its folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Scenario {
    /// `SNN`
    pub id: String,
    /// the folder's name after `SNN-`
    pub slug: String,
    /// its folder
    pub dir: PathBuf,
    /// the README's sections, by name ([`SECTIONS`])
    pub readme: Vec<(String, String)>,
    pub data: Data,
}

impl Scenario {
    /// A README section's text.
    #[must_use]
    pub fn section(&self, name: &str) -> &str {
        self.readme
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, t)| t.as_str())
    }
}

/// The scenarios' folder: `e2e/scenarios`.
#[must_use]
pub fn root_dir() -> PathBuf {
    crate::repo_root().join("e2e").join("scenarios")
}

/// `SNN-<slug>` → (`SNN`, slug): two or more digits after `S`, a slug of lower-case words.
#[must_use]
pub fn split_name(name: &str) -> Option<(String, String)> {
    let (id, slug) = name.split_once('-')?;
    let digits = id.strip_prefix('S')?;
    let ok_id = digits.len() >= 2 && digits.bytes().all(|b| b.is_ascii_digit());
    let ok_slug = !slug.is_empty()
        && slug.split('-').all(|w| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        });
    (ok_id && ok_slug).then(|| (id.to_string(), slug.to_string()))
}

/// The README's `## ` sections, by name, with their text trimmed.
#[must_use]
pub fn sections(md: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in md.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            out.push((h.trim().to_string(), String::new()));
        } else if let Some((_, t)) = out.last_mut() {
            t.push_str(line);
            t.push('\n');
        }
    }
    for (_, t) in &mut out {
        *t = t.trim().to_string();
    }
    out
}

/// What is wrong with a scenario's README for its `data.yaml`: a section missing, out of order
/// or empty; an `## Issue` that does not name the data's issue.
#[must_use]
pub fn readme_problems(readme: &[(String, String)], issue: u32) -> Vec<String> {
    let mut out = Vec::new();
    let names: Vec<&str> = readme
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| SECTIONS.contains(n))
        .collect();
    if names != SECTIONS {
        out.push(format!(
            "its README's sections are {names:?}, not {SECTIONS:?} in that order"
        ));
    }
    for (n, t) in readme
        .iter()
        .filter(|(n, _)| SECTIONS.contains(&n.as_str()))
    {
        if t.is_empty() {
            out.push(format!("its README's `## {n}` says nothing"));
        }
    }
    let tag = format!("#{issue}");
    let named = readme
        .iter()
        .find(|(n, _)| n == "Issue")
        .is_some_and(|(_, t)| {
            t.split(|c: char| !(c == '#' || c.is_ascii_digit()))
                .any(|w| w == tag)
        });
    if !named {
        out.push(format!(
            "its README's `## Issue` does not name {tag} (data.yaml's issue)"
        ));
    }
    out
}

/// Read the scenario in `dir`.
///
/// # Errors
/// The folder's name, its README or its `data.yaml` is wrong (the error names the folder and what).
pub fn load(dir: &Path) -> crate::Result<Scenario> {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (id, slug) = split_name(&name)
        .ok_or_else(|| format!("scenario folder {name}: its name is not SNN-<slug>"))?;
    let md = std::fs::read_to_string(dir.join("README.md"))
        .map_err(|e| format!("{id}: no README.md ({e})"))?;
    let raw = std::fs::read_to_string(dir.join("data.yaml"))
        .map_err(|e| format!("{id}: no data.yaml ({e})"))?;
    let data: Data = serde_yaml::from_str(&raw).map_err(|e| format!("{id}: data.yaml: {e}"))?;
    let n = data.expect.settles.len();
    if n != 0 && n != data.calls.len() {
        return Err(format!(
            "{id}: data.yaml: expect.settles has {n} entries for {} calls (none, or one per call)",
            data.calls.len()
        )
        .into());
    }
    let readme = sections(&md);
    let problems = readme_problems(&readme, data.issue);
    if !problems.is_empty() {
        return Err(format!("{id}: {}", problems.join("; ")).into());
    }
    Ok(Scenario {
        id,
        slug,
        dir: dir.to_path_buf(),
        readme,
        data,
    })
}

/// Every scenario under `root`, by id; two folders with one id are refused.
///
/// # Errors
/// As [`load`], or a duplicate id.
pub fn load_all(root: &Path) -> crate::Result<Vec<Scenario>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            out.push(load(&e.path())?);
        }
    }
    out.sort_by(|a: &Scenario, b| a.id.cmp(&b.id));
    if let Some(w) = out.windows(2).find(|w| w[0].id == w[1].id) {
        return Err(format!("{}: two scenario folders have this id", w[0].id).into());
    }
    Ok(out)
}

/// The generated index (`e2e/scenarios/README.md`): the rule, then one line per scenario.
#[must_use]
pub fn index(all: &[Scenario]) -> String {
    let mut s = String::from(
        "# Scenarios\n\n\
         <!-- GENERATED by `UPDATE_SCENARIO_INDEX=1 cargo test --lib scenarios` in e2e/ (scenarios::index): do not edit. -->\n\n\
         Every bug starts as a scenario: a folder `SNN-<slug>/` with its README (the problem, the issue, \
         what is tested, the negative control and its proof) and its `data.yaml`. The fix lands with the \
         scenario green and its negative control recorded. See `e2e/src/scenarios/mod.rs`.\n\n",
    );
    for sc in all {
        let first = sc.section("Problem").lines().next().unwrap_or("").trim();
        let ui = if steps::step(&sc.id).is_some() {
            ", UI step"
        } else {
            ""
        };
        s.push_str(&format!(
            "- [{} {}]({}-{}/): {first} (#{}{ui})\n",
            sc.id, sc.slug, sc.id, sc.slug, sc.data.issue
        ));
    }
    s
}

/// Whether `got` holds `want`: every key of a `want` object is in `got` and holds its value
/// (recursively); arrays and scalars are equal. `Err` names the first path that differs.
///
/// # Errors
/// The path that differs, with what was wanted and what was there.
pub fn subset(want: &Value, got: &Value) -> Result<(), String> {
    fn walk(path: &str, want: &Value, got: &Value) -> Result<(), String> {
        match (want, got) {
            (Value::Object(w), Value::Object(g)) => {
                for (k, wv) in w {
                    let p = format!("{path}.{k}");
                    match g.get(k) {
                        Some(gv) => walk(&p, wv, gv)?,
                        None => return Err(format!("{p}: want {wv}, it is missing")),
                    }
                }
                Ok(())
            }
            _ if want == got => Ok(()),
            _ => Err(format!("{path}: want {want}, got {got}")),
        }
    }
    walk("$", want, got)
}

#[cfg(test)]
mod tests;
