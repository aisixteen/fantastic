//! THE UI TEST REGISTRY (#926): `e2e/ui_registry.yaml` names every UI test (each test of a
//! browser group, [`crate::suite::CHROME_GROUPS`]) and every scenario folder (`e2e/scenarios/`,
//! #924) with a tag, a reason and the issue it guards.
//!
//! * [`Tag::Layout`]: it depends on the page's size or geometry, so it runs in every [`Run`];
//!   [`Tag::Independent`]: it does not, so it runs in [`Run::Wide`] only.
//! * The runs are RUNS of one suite, picked by [`RUN_ENV`] (`wide`, `narrow`, `webkit`): the
//!   launcher keeps the UI tests of that run ([`in_run`]) and each run sets its viewport
//!   explicitly ([`Run::viewport`]), never the browser's default.
//! * [`check`] is the guard: a test or scenario missing from the registry, an entry naming
//!   nothing, a tag or guard out of form, an empty reason, or a run with no test.
//! * [`step`] names a journey step by its registry entry, so a failure names the old test the
//!   step stands for.

use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The variable that picks a run: `wide`, `narrow` or `webkit`.
pub const RUN_ENV: &str = "E2E_UI_RUN";
/// The registry, repo-relative.
pub const FILE: &str = "e2e/ui_registry.yaml";
/// The scenario folders (#924), repo-relative: each `S<nn>-<slug>/` is a scenario.
pub const SCENARIOS: &str = "e2e/scenarios";

/// What a test depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// The page's size or geometry: every run.
    Layout,
    /// Neither: the wide run only.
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

    /// The runs a test of this tag is in.
    #[must_use]
    pub fn runs(self) -> &'static [Run] {
        match self {
            Self::Layout => &Run::ALL,
            Self::Independent => &[Run::Wide],
        }
    }
}

/// One run of the UI suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    /// Chrome at 1400 x 900: the free canvas, fit by default.
    Wide,
    /// Chrome in portrait at 390 x 844: under the 768 px breakpoint, so col is forced.
    Narrow,
    /// WebKitGTK (Linux), the app's webview, at 1400 x 900.
    Webkit,
}

impl Run {
    /// Every run.
    pub const ALL: [Run; 3] = [Run::Wide, Run::Narrow, Run::Webkit];

    /// Its name, as [`RUN_ENV`] spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Wide => "wide",
            Self::Narrow => "narrow",
            Self::Webkit => "webkit",
        }
    }

    /// The run `s` names.
    ///
    /// # Errors
    /// No run has that name (the names are listed).
    pub fn parse(s: &str) -> crate::Result<Self> {
        Self::ALL.into_iter().find(|r| r.name() == s).ok_or_else(|| format!("{RUN_ENV}={s:?} names no run (wide, narrow, webkit)").into())
    }

    /// The run [`RUN_ENV`] picks in `raw` (`None`: unset or empty, no run).
    ///
    /// # Errors
    /// As [`Run::parse`].
    pub fn of(raw: Option<&str>) -> crate::Result<Option<Self>> {
        raw.map(str::trim).filter(|s| !s.is_empty()).map(Self::parse).transpose()
    }

    /// The run this process is in.
    ///
    /// # Errors
    /// As [`Run::parse`].
    pub fn current() -> crate::Result<Option<Self>> {
        Self::of(std::env::var(RUN_ENV).ok().as_deref())
    }

    /// The page size the run sets, width x height.
    #[must_use]
    pub fn viewport(self) -> (u32, u32) {
        match self {
            Self::Wide | Self::Webkit => (1400, 900),
            Self::Narrow => (390, 844),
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
    doc.get("tests").and_then(Value::as_object).cloned().ok_or_else(|| "the UI registry has no `tests:` map".into())
}

fn guard_ok(g: &str) -> bool {
    g.strip_prefix('#').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || g.strip_prefix("none:").is_some_and(|why| !why.trim().is_empty())
}

/// The entries of `tests`, every one in form; an entry out of form is a problem.
#[must_use]
pub fn entries(tests: &Map<String, Value>) -> (Vec<Entry>, Vec<String>) {
    let (mut out, mut bad) = (Vec::new(), Vec::new());
    for (name, v) in tests {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let (tag, reason, guards) = (s("tag"), s("reason"), s("guards"));
        let mut ok = true;
        let parsed = Tag::parse(&tag);
        if parsed.is_none() {
            bad.push(format!("{name}: tag {tag:?} is neither layout nor independent"));
            ok = false;
        }
        if reason.is_empty() {
            bad.push(format!("{name}: no reason"));
            ok = false;
        }
        if !guard_ok(&guards) {
            bad.push(format!("{name}: guards {guards:?} is neither #<issue> nor 'none: <why>'"));
            ok = false;
        }
        if let (true, Some(tag)) = (ok, parsed) {
            out.push(Entry { name: name.clone(), tag, reason, guards });
        }
    }
    (out, bad)
}

/// THE GUARD: every problem of the registry `tests` against the UI tests and scenarios that
/// exist (`ui`, by name). Empty: the registry is whole.
#[must_use]
pub fn check(tests: &Map<String, Value>, ui: &BTreeSet<String>) -> Vec<String> {
    let (all, mut bad) = entries(tests);
    for name in ui.iter().filter(|n| !tests.contains_key(*n)) {
        bad.push(format!("{name}: a UI test or scenario missing from {FILE}"));
    }
    for name in tests.keys().filter(|n| !ui.contains(*n)) {
        bad.push(format!("{name}: the registry names no UI test or scenario"));
    }
    for run in Run::ALL {
        if in_run(&all, run).is_empty() {
            bad.push(format!("the {} run would contain no test", run.name()));
        }
    }
    bad
}

/// The names of the entries in `run`, in registry order.
#[must_use]
pub fn in_run(all: &[Entry], run: Run) -> Vec<String> {
    all.iter().filter(|e| e.tag.runs().contains(&run)).map(|e| e.name.clone()).collect()
}

/// The UI tests that exist: the dir name of every test of a browser group in `suite`.
#[must_use]
pub fn ui_tests(suite: &[crate::suite::TestCase]) -> BTreeSet<String> {
    suite.iter().filter(|t| crate::suite::CHROME_GROUPS.contains(&t.group.as_str())).filter_map(|t| t.dir.file_name().map(|n| n.to_string_lossy().into_owned())).collect()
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

/// The registry under `repo`, read and checked whole.
///
/// # Errors
/// It cannot be read, or [`entries`] finds an entry out of form.
pub fn load(repo: &Path) -> crate::Result<Vec<Entry>> {
    let text = std::fs::read_to_string(path(repo)).map_err(|e| format!("{FILE}: {e}"))?;
    let (all, bad) = entries(&parse(&text)?);
    if !bad.is_empty() {
        return Err(format!("{FILE}:\n  {}", bad.join("\n  ")).into());
    }
    Ok(all)
}

#[cfg(test)]
mod tests;
