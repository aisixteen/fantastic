//! THE UI TEST REGISTRY (#926): `e2e/ui_registry.yaml` names every UI test (each test of a
//! browser group, [`crate::suite::CHROME_GROUPS`]) and every scenario folder (`e2e/scenarios/`,
//! #924) with a tag, a reason and the issue it guards.
//!
//! * [`Tag::Layout`]: it depends on the page's size or geometry; [`Tag::Independent`]: it does
//!   not. The registry's `tags:` map lists the [`Run`]s of each tag, and its `runs:` map gives
//!   each run its viewport and driver ([`Config`]): no variable or flag picks a run. A layout
//!   test with no WebKitGTK run says why in its entry (`chrome_only:`), and is not in that run.
//! * [`check`] is the guard: a test or scenario missing from the registry, an entry naming
//!   nothing, a tag or guard out of form, an empty reason, or a run with no test.
//! * [`step`] names a journey step by its registry entry, so a failure names the old test the
//!   step stands for.

use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The registry, repo-relative.
pub const FILE: &str = "e2e/ui_registry.yaml";
/// The scenario folders (#924), repo-relative: each `S<nn>-<slug>/` is a scenario.
pub const SCENARIOS: &str = "e2e/scenarios";

/// What a test depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// The page's size or geometry.
    Layout,
    /// Neither.
    Independent,
}

impl Tag {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "layout" => Some(Self::Layout),
            "independent" => Some(Self::Independent),
            _ => None,
        }
    }

    /// Its name in the registry's `tags:` map.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Layout => "layout",
            Self::Independent => "independent",
        }
    }
}

/// One run of the UI suite, named in the registry's `runs:` map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    /// The free canvas, fit by default.
    Wide,
    /// Portrait, under the 768 px breakpoint, so col is forced.
    Narrow,
    /// WebKitGTK (Linux), the app's webview.
    Webkit,
}

impl Run {
    /// Every run.
    pub const ALL: [Run; 3] = [Run::Wide, Run::Narrow, Run::Webkit];

    /// Its name in the registry.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Wide => "wide",
            Self::Narrow => "narrow",
            Self::Webkit => "webkit",
        }
    }
}

/// What drives a run's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    /// Chrome over CDP.
    Chrome,
    /// WebKitGTK over WebDriver (`crate::webdriver`).
    Webkitgtk,
}

/// The registry's config: each run's viewport and driver, and the runs each tag is in. The
/// runs are not picked by a variable or a flag: a test is in the runs its tag lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    runs: [(Run, (u32, u32), Driver); 3],
    layout: Vec<Run>,
    independent: Vec<Run>,
}

impl Config {
    /// The config of the registry document `doc` (its `runs:` and `tags:` maps).
    ///
    /// # Errors
    /// A run, viewport, driver or tag missing or out of form.
    pub fn parse(doc: &Value) -> crate::Result<Self> {
        let runs_map = doc
            .get("runs")
            .and_then(Value::as_object)
            .ok_or("the UI registry has no `runs:` map")?;
        let tags_map = doc
            .get("tags")
            .and_then(Value::as_object)
            .ok_or("the UI registry has no `tags:` map")?;
        if let Some(k) = runs_map
            .keys()
            .find(|k| !Run::ALL.iter().any(|r| r.name() == k.as_str()))
        {
            return Err(format!("runs: {k:?} is not a run (wide, narrow, webkit)").into());
        }
        let mut runs = Vec::new();
        for run in Run::ALL {
            let r = runs_map
                .get(run.name())
                .ok_or_else(|| format!("runs: no {} run", run.name()))?;
            let dim = |i: usize| {
                r.get("viewport")
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 2)
                    .and_then(|a| a[i].as_u64())
                    .filter(|n| *n > 0)
                    .and_then(|n| u32::try_from(n).ok())
            };
            let (Some(w), Some(h)) = (dim(0), dim(1)) else {
                return Err(format!("runs.{}: viewport is not [width, height]", run.name()).into());
            };
            let driver = match r.get("driver").and_then(Value::as_str) {
                Some("chrome") => Driver::Chrome,
                Some("webkitgtk") => Driver::Webkitgtk,
                d => {
                    return Err(format!(
                        "runs.{}: driver {d:?} is neither chrome nor webkitgtk",
                        run.name()
                    )
                    .into())
                }
            };
            runs.push((run, (w, h), driver));
        }
        if let Some(k) = tags_map.keys().find(|k| Tag::parse(k).is_none()) {
            return Err(format!("tags: {k:?} is neither layout nor independent").into());
        }
        let tag_runs = |tag: Tag| -> crate::Result<Vec<Run>> {
            let list = tags_map
                .get(tag.name())
                .and_then(Value::as_array)
                .ok_or_else(|| format!("tags: no {} list", tag.name()))?;
            list.iter()
                .map(|v| {
                    let n = v.as_str().unwrap_or("");
                    Run::ALL
                        .into_iter()
                        .find(|r| r.name() == n)
                        .ok_or_else(|| format!("tags.{}: {n:?} is not a run", tag.name()).into())
                })
                .collect()
        };
        Ok(Self {
            runs: [runs[0], runs[1], runs[2]],
            layout: tag_runs(Tag::Layout)?,
            independent: tag_runs(Tag::Independent)?,
        })
    }

    /// The page size `run` sets, width x height.
    #[must_use]
    pub fn viewport(&self, run: Run) -> (u32, u32) {
        self.runs
            .iter()
            .find(|r| r.0 == run)
            .map_or((0, 0), |r| r.1)
    }

    /// What drives `run`'s page.
    #[must_use]
    pub fn driver(&self, run: Run) -> Driver {
        self.runs
            .iter()
            .find(|r| r.0 == run)
            .map_or(Driver::Chrome, |r| r.2)
    }

    /// The runs a test of `tag` is in.
    #[must_use]
    pub fn runs(&self, tag: Tag) -> &[Run] {
        match tag {
            Tag::Layout => &self.layout,
            Tag::Independent => &self.independent,
        }
    }
}

/// One registry entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The test dir's name (`E278_canvas_fit_start`) or the scenario folder's (`S01-fit-start-click`).
    pub name: String,
    /// Its tag.
    pub tag: Tag,
    /// Why that tag.
    pub reason: String,
    /// `#N`, or `none: <why>`.
    pub guards: String,
    /// Why a layout test has no run WebKitGTK drives; `None`: it has every run of its tag.
    pub chrome_only: Option<String>,
}

impl Entry {
    /// The runs it is in: its tag's, without the one WebKitGTK drives when it is `chrome_only`.
    #[must_use]
    pub fn runs(&self, cfg: &Config) -> Vec<Run> {
        cfg.runs(self.tag)
            .iter()
            .copied()
            .filter(|r| self.chrome_only.is_none() || cfg.driver(*r) == Driver::Chrome)
            .collect()
    }
}

/// The registry file under `repo`.
#[must_use]
pub fn path(repo: &Path) -> PathBuf {
    repo.join(FILE)
}

/// The registry's `tests:` map from `text`.
///
/// # Errors
/// Not YAML, or no `tests:` map.
pub fn parse(text: &str) -> crate::Result<Map<String, Value>> {
    let doc: Value = serde_yaml::from_str(text)?;
    doc.get("tests")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| "the UI registry has no `tests:` map".into())
}

/// The registry's [`Config`] from `text`.
///
/// # Errors
/// Not YAML, or as [`Config::parse`].
pub fn config(text: &str) -> crate::Result<Config> {
    Config::parse(&serde_yaml::from_str::<Value>(text)?)
}

fn guard_ok(g: &str) -> bool {
    g.strip_prefix('#')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || g.strip_prefix("none:")
            .is_some_and(|why| !why.trim().is_empty())
}

/// The entries of `tests`, every one in form; an entry out of form is a problem.
#[must_use]
pub fn entries(tests: &Map<String, Value>) -> (Vec<Entry>, Vec<String>) {
    let (mut out, mut bad) = (Vec::new(), Vec::new());
    for (name, v) in tests {
        let s = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let (tag, reason, guards) = (s("tag"), s("reason"), s("guards"));
        let mut ok = true;
        let parsed = Tag::parse(&tag);
        if parsed.is_none() {
            bad.push(format!(
                "{name}: tag {tag:?} is neither layout nor independent"
            ));
            ok = false;
        }
        if reason.is_empty() {
            bad.push(format!("{name}: no reason"));
            ok = false;
        }
        if !guard_ok(&guards) {
            bad.push(format!(
                "{name}: guards {guards:?} is neither #<issue> nor 'none: <why>'"
            ));
            ok = false;
        }
        let chrome_only = v.get("chrome_only").map(|_| s("chrome_only"));
        if chrome_only.as_deref() == Some("") {
            bad.push(format!("{name}: chrome_only gives no reason"));
            ok = false;
        }
        if chrome_only.is_some() && parsed == Some(Tag::Independent) {
            bad.push(format!(
                "{name}: chrome_only is for a layout test, an independent one has no webkit run"
            ));
            ok = false;
        }
        if let (true, Some(tag)) = (ok, parsed) {
            out.push(Entry {
                name: name.clone(),
                tag,
                reason,
                guards,
                chrome_only,
            });
        }
    }
    (out, bad)
}

/// THE GUARD: every problem of the registry `tests` against the UI tests and scenarios that
/// exist (`ui`, by name). Empty: the registry is whole.
#[must_use]
pub fn check(cfg: &Config, tests: &Map<String, Value>, ui: &BTreeSet<String>) -> Vec<String> {
    let (all, mut bad) = entries(tests);
    for name in ui.iter().filter(|n| !tests.contains_key(*n)) {
        bad.push(format!("{name}: a UI test or scenario missing from {FILE}"));
    }
    for name in tests.keys().filter(|n| !ui.contains(*n)) {
        bad.push(format!("{name}: the registry names no UI test or scenario"));
    }
    for run in Run::ALL {
        if in_run(&all, cfg, run).is_empty() {
            bad.push(format!("the {} run would contain no test", run.name()));
        }
    }
    bad
}

/// The names of the entries in `run`, in registry order.
#[must_use]
pub fn in_run(all: &[Entry], cfg: &Config, run: Run) -> Vec<String> {
    all.iter()
        .filter(|e| e.runs(cfg).contains(&run))
        .map(|e| e.name.clone())
        .collect()
}

/// The UI tests that exist: the dir name of every test of a browser group in `suite`, and of
/// every member folder of a group test there (#925: a case keeps its folder and its entry).
#[must_use]
pub fn ui_tests(suite: &[crate::suite::TestCase]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for t in suite
        .iter()
        .filter(|t| crate::suite::CHROME_GROUPS.contains(&t.group.as_str()))
    {
        out.extend(t.dir.file_name().map(|n| n.to_string_lossy().into_owned()));
        out.extend(members(t));
    }
    out
}

/// The member folders of group test `t` (#925): its siblings named `<case>_…` that hold the
/// case's `case.rs`, for each case of its `cases:`.
#[must_use]
pub fn members(t: &crate::suite::TestCase) -> Vec<String> {
    let cases = t.cases();
    let Some(rd) = t.dir.parent().and_then(|p| std::fs::read_dir(p).ok()) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.path().join("case.rs").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| cases.iter().any(|c| n.starts_with(&format!("{c}_"))))
        .collect()
}

/// The scenario folders under `repo` (none while `e2e/scenarios/` is not there).
#[must_use]
pub fn scenarios(repo: &Path) -> BTreeSet<String> {
    let Ok(rd) = std::fs::read_dir(repo.join(SCENARIOS)) else {
        return BTreeSet::new();
    };
    rd.flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('S') && n.contains('-'))
        .collect()
}

/// A journey step named by the registry entry it stands for: `<entry>: <step>`.
///
/// # Errors
/// `entry` is not in the registry.
pub fn step(all: &[Entry], entry: &str, what: &str) -> crate::Result<String> {
    if !all.iter().any(|e| e.name == entry) {
        return Err(format!("a journey step names {entry:?}, which {FILE} does not have").into());
    }
    Ok(format!("{entry}: {what}"))
}

/// The runs the test or scenario `name` is in ([`Entry::runs`]).
///
/// # Errors
/// `name` is not in the registry.
pub fn runs_of(cfg: &Config, all: &[Entry], name: &str) -> crate::Result<Vec<Run>> {
    let e = all
        .iter()
        .find(|e| e.name == name)
        .ok_or_else(|| format!("{name:?} is not in {FILE}"))?;
    Ok(e.runs(cfg))
}

/// What the probe of `name` notes of the webkit run it has not (`not here: <why>`), in the words
/// of its registry entry; `None` when it has one, or is not a layout test.
#[must_use]
pub fn no_webkit(all: &[Entry], name: &str) -> Option<String> {
    let e = all.iter().find(|e| e.name == name)?;
    e.chrome_only.as_ref().map(|why| format!("not here: {why}"))
}

/// The registry under `repo`, read and checked whole.
///
/// # Errors
/// It cannot be read, the config is out of form, or [`entries`] finds an entry out of form.
pub fn load(repo: &Path) -> crate::Result<(Config, Vec<Entry>)> {
    let text = std::fs::read_to_string(path(repo)).map_err(|e| format!("{FILE}: {e}"))?;
    let cfg = config(&text)?;
    let (all, bad) = entries(&parse(&text)?);
    if !bad.is_empty() {
        return Err(format!("{FILE}:\n  {}", bad.join("\n  ")).into());
    }
    Ok((cfg, all))
}

#[cfg(test)]
mod tests;
