//! THE SUITE: every test is a FOLDER — `test.yaml` beside its `probe.rs`.
//!
//! Discovery is `<root>/<group>/<id>/test.yaml` under the roots; every test declares
//! `runner: probe.rs` (anything else is refused). `runtimes:` crosses a test with each runtime it names:
//! `<id>:<rt>` with `RUNTIME=<rt>`.

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The runner a ported test declares.
pub const RUST_RUNNER: &str = "probe.rs";
/// The think budget every test runs with — the suite's ONE constant: `ai::backends`
/// builds its records from this, never from a copy. An explicit `MAX_TOKENS` in the
/// environment wins.
/// How long a test may write nothing new to its log before the launcher stops it
/// (`no_progress_seconds` in its `test.yaml` sets its own).
pub const NO_PROGRESS_SECS: u64 = 120;

/// How much longer than its own `limits.idle_seconds` a test may stay silent.
pub const IDLE_MARGIN_SECS: u64 = 60;
pub const THINK_BUDGET: u64 = 65_536;
/// Groups whose tests drive a headless Chrome.
pub const CHROME_GROUPS: [&str; 3] = ["canvas", "home", "canvas_user"];
/// A test's declared limits → the env its probe reads.
pub const LIMIT_ENV: [(&str, &str); 3] = [
    ("idle_seconds", "IDLE"),
    ("max_passes", "MAX_PASSES"),
    ("no_progress_passes", "NO_PROGRESS"),
];

/// One runnable cell of the suite.
#[derive(Debug, Clone)]
pub struct TestCase {
    /// `<id>` or `<id>:<rt>`.
    pub id: String,
    /// The yaml's `group`.
    pub group: String,
    /// The yaml's title (` [<rt>]` appended per runtime).
    pub title: String,
    /// The test dir.
    pub dir: PathBuf,
    /// The test dir, repo-relative with `/` — the probe registry's key.
    pub rel: String,
    /// `free`, `passes`, `live`.
    pub costs: String,
    /// The runtime of this cell.
    pub runtime: Option<String>,
    /// The yaml's `env:`, plus `RUNTIME` for a runtime cell.
    pub env: BTreeMap<String, String>,
    /// The whole yaml.
    pub doc: Map<String, Value>,
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        other => other.to_string(),
    }
}

impl TestCase {
    /// `<group>.<id>` — the name a result line, a log and `SUMMARY.txt` carry.
    #[must_use]
    pub fn name(&self) -> String {
        format!("{}.{}", self.group, self.id)
    }

    fn flag(&self, k: &str) -> bool {
        self.doc.get(k).is_some_and(crate::value::truthy)
    }

    /// `long: true` — it takes one of the long slots first.
    #[must_use]
    pub fn long(&self) -> bool {
        self.flag("long")
    }

    /// `exclusive: true` — it runs after the pool, alone.
    #[must_use]
    pub fn exclusive(&self) -> bool {
        self.flag("exclusive")
    }

    /// `costs: free` — it reaches no model and takes no lane.
    #[must_use]
    pub fn free(&self) -> bool {
        self.costs == "free"
    }

    /// The `cases:` a group test lists (#925): the ids of the scenarios its one launch loops over.
    #[must_use]
    pub fn cases(&self) -> Vec<String> {
        self.doc
            .get("cases")
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The cases of [`TestCase::cases`] that `ids` names, in the group's order.
    #[must_use]
    pub fn cases_named(&self, ids: &[String]) -> Vec<String> {
        self.cases()
            .into_iter()
            .filter(|c| ids.contains(c))
            .collect()
    }

    /// The `muted:` value, when there is one (any type: the form check judges it).
    #[must_use]
    pub fn muted(&self) -> Option<&Value> {
        self.doc.get("muted")
    }

    /// `muted <value>` for a muted test.
    #[must_use]
    pub fn mute_note(&self) -> Option<String> {
        self.muted().map(|m| format!("muted {}", scalar(m)))
    }

    /// The no-progress window: `no_progress_seconds`, else [`NO_PROGRESS_SECS`], and never
    /// shorter than the quiet the test itself waits for (`limits.idle_seconds` plus
    /// [`IDLE_MARGIN_SECS`]): a probe that waits silently for its agent to go idle is not
    /// stalled. A test whose log gets nothing new for this long is stopped.
    #[must_use]
    pub fn no_progress_secs(&self) -> u64 {
        let set = self
            .doc
            .get("no_progress_seconds")
            .and_then(Value::as_u64)
            .filter(|s| *s > 0)
            .unwrap_or(NO_PROGRESS_SECS);
        let idle = self
            .limits()
            .get("idle_seconds")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0);
        // a fractional idle rounds up; the cast is of a small positive whole number
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let waits = idle.map_or(0, |s| s.ceil() as u64 + IDLE_MARGIN_SECS);
        set.max(waits)
    }

    fn limits(&self) -> Map<String, Value> {
        self.doc
            .get("limits")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    /// The env this test's process gets beyond the launcher's own: the yaml `env:`,
    /// the limits table. No `MAX_TOKENS`: a plug names max_tokens only when the env does.
    #[must_use]
    pub fn limit_env(&self) -> BTreeMap<String, String> {
        let mut out = self.env.clone();
        let lim = self.limits();
        for (src, var) in LIMIT_ENV {
            if let Some(v) = lim.get(src) {
                out.insert(var.to_string(), scalar(v));
            }
        }
        out
    }

    /// Does it drive a headless Chrome?
    #[must_use]
    pub fn uses_chrome(&self) -> bool {
        uses_chrome(&self.group, self.runtime.as_deref())
    }

    fn num(&self, v: Option<&Value>) -> Option<f64> {
        v.and_then(Value::as_f64).filter(|f| *f != 0.0)
    }

    /// The `duration:` hint (seconds), 0 when none.
    #[must_use]
    pub fn duration(&self) -> f64 {
        self.num(self.doc.get("duration")).unwrap_or(0.0)
    }

    /// The size `--order short` sorts by: long last, then a hint (`duration`,
    /// `limits.max_passes`, `limits.seconds`), unsized after sized.
    #[must_use]
    pub fn size(&self) -> (bool, bool, f64) {
        let lim = self.limits();
        let guess = self
            .num(self.doc.get("duration"))
            .or(self.num(lim.get("max_passes")))
            .or(self.num(lim.get("seconds")));
        (self.long(), guess.is_none(), guess.unwrap_or(0.0))
    }
}

/// A browser test: a Chrome group, or a cell on one of those runtimes.
#[must_use]
pub fn uses_chrome(group: &str, runtime: Option<&str>) -> bool {
    CHROME_GROUPS.contains(&group) || runtime.is_some_and(|r| CHROME_GROUPS.contains(&r))
}

/// A test's log file: its name with `:` spelled `@` (NTFS streams, artifact stores).
#[must_use]
pub fn log_name(name: &str) -> String {
    format!("{}.log", name.replace(':', "@"))
}

/// `#<issue>: <one-line reason>` — the only mute form.
#[must_use]
pub fn mute_form_ok(m: &Value) -> bool {
    let Some(s) = m.as_str() else { return false };
    let Some(rest) = s.strip_prefix('#') else {
        return false;
    };
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let tail = &rest[digits..];
    digits > 0
        && tail.starts_with(": ")
        && tail[2..].chars().next().is_some_and(|c| !c.is_whitespace())
        && !s.contains('\n')
}

/// Every malformed `muted:` among `tests`, as a refusal line.
#[must_use]
pub fn check_muted(tests: &[TestCase]) -> Vec<String> {
    tests
        .iter()
        .filter_map(|t| {
            let m = t.muted()?;
            (!mute_form_ok(m)).then(|| {
                format!(
                    "{}/{}: muted: {m} is not '#<issue>: <one-line reason>'",
                    t.group, t.id
                )
            })
        })
        .collect()
}

/// Every test dir under `roots` (repo-relative: a harness's
/// [`crate::Harness::test_roots`]) that declares `runner: probe.rs`, crossed with its
/// runtimes.
///
/// # Errors
/// A `test.yaml` that is not YAML, or one with no `id` or `group`.
pub fn load<S: AsRef<str>>(repo: &Path, roots: &[S]) -> crate::Result<Vec<TestCase>> {
    let mut files = Vec::new();
    for root in roots {
        for group in sorted_dirs(&repo.join(root.as_ref())) {
            for test in sorted_dirs(&group) {
                if test.join("test.yaml").is_file() {
                    files.push(test.join("test.yaml"));
                }
            }
        }
    }
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let doc: Value = serde_yaml::from_str(&std::fs::read_to_string(&f)?)
            .map_err(|e| format!("{}: {e}", f.display()))?;
        let doc = doc.as_object().cloned().unwrap_or_default();
        if doc.get("runner").and_then(Value::as_str) != Some(RUST_RUNNER) {
            return Err(format!(
                "{}: every test declares `runner: {RUST_RUNNER}`",
                f.display()
            )
            .into());
        }
        let dir = f
            .parent()
            .expect("a test.yaml sits in its dir")
            .to_path_buf();
        let field = |k: &str| -> crate::Result<String> {
            doc.get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("{}: no {k}", f.display()).into())
        };
        let (id, group) = (field("id")?, field("group")?);
        if doc.contains_key("selftest") {
            // this launcher has no selftest cell, so a declared one would silently never run.
            return Err(format!("{}: a `runner: probe.rs` test declares `selftest`, which the Rust launcher does not run", f.display()).into());
        }
        let title = doc.get("title").map(scalar).unwrap_or_default();
        let costs = doc
            .get("costs")
            .map_or_else(|| "passes".to_string(), scalar);
        let env: BTreeMap<String, String> = doc
            .get("env")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), scalar(v))).collect())
            .unwrap_or_default();
        let rel = dir
            .strip_prefix(repo)
            .unwrap_or(&dir)
            .to_string_lossy()
            .replace('\\', "/");
        let base = TestCase {
            id: id.clone(),
            group,
            title: title.clone(),
            dir,
            rel,
            costs,
            runtime: None,
            env,
            doc: doc.clone(),
        };
        match doc
            .get("runtimes")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
        {
            Some(rts) => {
                for rt in rts.iter().map(scalar) {
                    let mut t = base.clone();
                    t.id = format!("{id}:{rt}");
                    t.title = format!("{title} [{rt}]");
                    t.env.insert("RUNTIME".into(), rt.clone());
                    t.runtime = Some(rt);
                    out.push(t);
                }
            }
            None => out.push(base),
        }
    }
    Ok(out)
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// How a run narrows the suite.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    /// `--group`.
    pub groups: Vec<String>,
    /// `--id`: the full id (`<id>:<rt>`), the stem (`<id>`), or the bare name.
    pub ids: Vec<String>,
    /// `--runtime`.
    pub runtimes: Vec<String>,
    /// `--exclude-runtime`.
    pub excluded: Vec<String>,
    /// Include free tests.
    pub include_free: bool,
    /// The backend's name (`only_backend` tests need it).
    pub backend: String,
}

/// Narrow `tests` along any axis, in any combination.
#[must_use]
pub fn select(tests: &[TestCase], s: &Selection) -> Vec<TestCase> {
    tests
        .iter()
        .filter(|t| s.groups.is_empty() || s.groups.contains(&t.group))
        .filter(|t| {
            s.runtimes.is_empty() || t.runtime.as_ref().is_some_and(|r| s.runtimes.contains(r))
        })
        .filter(|t| !t.runtime.as_ref().is_some_and(|r| s.excluded.contains(r)))
        .filter(|t| {
            if s.ids.is_empty() {
                return true;
            }
            let stem = t.id.split(':').next().unwrap_or("");
            let bare = stem.split_once('_').map_or(stem, |(_, b)| b);
            s.ids.iter().any(|i| i == &t.id || i == stem || i == bare)
                || !t.cases_named(&s.ids).is_empty()
        })
        .filter(|t| {
            t.doc
                .get("only_backend")
                .and_then(Value::as_str)
                .is_none_or(|b| b == s.backend)
        })
        .filter(|t| s.include_free || !t.free())
        .cloned()
        .collect()
}

/// Every `i`-th of `n` slices (1-based): every n-th test from the i-th.
///
/// # Errors
/// A shard that is not `i/n` with `1 <= i <= n`.
pub fn shard(tests: Vec<TestCase>, spec: &str) -> crate::Result<Vec<TestCase>> {
    let bad = || format!("--shard {spec:?} is not i/n with 1 <= i <= n");
    let (i, n) = spec.split_once('/').ok_or_else(bad)?;
    let (i, n): (usize, usize) = (i.parse().map_err(|_| bad())?, n.parse().map_err(|_| bad())?);
    if !(1..=n).contains(&i) {
        return Err(bad().into());
    }
    Ok(tests.into_iter().skip(i - 1).step_by(n).collect())
}

/// Longest first (`duration:` hint), ties in suite order.
#[must_use]
pub fn longest_first(mut v: Vec<TestCase>) -> Vec<TestCase> {
    v.sort_by(|a, b| b.duration().total_cmp(&a.duration()));
    v
}

/// Smallest first: a broken basic shows up in the first minutes of a model run.
#[must_use]
pub fn shortest_first(mut v: Vec<TestCase>) -> Vec<TestCase> {
    v.sort_by(|a, b| {
        let (x, y) = (a.size(), b.size());
        x.0.cmp(&y.0).then(x.1.cmp(&y.1)).then(x.2.total_cmp(&y.2))
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn case(id: &str, doc: Value) -> TestCase {
        TestCase {
            id: id.into(),
            group: "g".into(),
            title: "T".into(),
            dir: PathBuf::new(),
            rel: String::new(),
            costs: doc["costs"].as_str().unwrap_or("passes").into(),
            runtime: id.split_once(':').map(|(_, r)| r.to_string()),
            env: BTreeMap::new(),
            doc: doc.as_object().cloned().unwrap(),
        }
    }

    /// A probe that waits `limits.idle_seconds` of quiet is not cut as stalled before that
    /// wait ends; a longer `no_progress_seconds` still wins.
    #[test]
    fn the_no_progress_window_outlasts_the_tests_own_idle_wait() {
        assert_eq!(case("a", json!({})).no_progress_secs(), NO_PROGRESS_SECS);
        assert_eq!(
            case("b", json!({"limits": {"idle_seconds": 240}})).no_progress_secs(),
            240 + IDLE_MARGIN_SECS
        );
        assert_eq!(
            case("c", json!({"limits": {"idle_seconds": 40}})).no_progress_secs(),
            NO_PROGRESS_SECS
        );
        assert_eq!(
            case(
                "d",
                json!({"no_progress_seconds": 600, "limits": {"idle_seconds": 240}})
            )
            .no_progress_secs(),
            600
        );
    }

    #[test]
    fn a_ported_test_with_a_selftest_is_refused() {
        let repo = crate::oslayer::mkdtemp("e2e-unit-suite-").unwrap();
        let d = repo.join("e2e/tests/kernel/E1_x");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("test.yaml"),
            "id: x\ngroup: kernel\nrunner: probe.rs\ncosts: free\nruntimes: [rust]\n",
        )
        .unwrap();
        let t = load(&repo, &crate::probe_registry::BASE_ROOTS).unwrap();
        assert_eq!(
            (t.len(), t[0].id.as_str(), t[0].rel.as_str()),
            (1, "x:rust", "e2e/tests/kernel/E1_x")
        );
        std::fs::write(
            d.join("test.yaml"),
            "id: x\ngroup: kernel\nrunner: probe.rs\nselftest: {runner: selftest.py}\n",
        )
        .unwrap();
        assert!(load(&repo, &crate::probe_registry::BASE_ROOTS)
            .unwrap_err()
            .to_string()
            .contains("declares `selftest`"));
        std::fs::write(
            d.join("test.yaml"),
            "id: x\ngroup: kernel\nrunner: probe.py\n",
        )
        .unwrap();
        assert!(load(&repo, &crate::probe_registry::BASE_ROOTS)
            .unwrap_err()
            .to_string()
            .contains("every test declares"));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    /// `--id <case>` (#925): the group test that lists the case under `cases:` is picked, whole
    /// (no env var carries the ids); a test picked by its own id is picked too, and a case no
    /// test lists picks nothing.
    #[test]
    fn an_id_naming_a_case_picks_its_group() {
        let group = case(
            "E284_scenario_ui",
            json!({"costs": "free", "cases": ["S01", "S02", "S03"]}),
        );
        let other = case("E61_empty", json!({"costs": "free"}));
        let all = [group, other];
        let by = |ids: &[&str]| {
            let s = Selection {
                ids: ids.iter().map(|s| (*s).to_string()).collect(),
                include_free: true,
                ..Selection::default()
            };
            select(&all, &s)
                .into_iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(by(&["S03", "S01"]), ["E284_scenario_ui"]);
        assert_eq!(by(&["E284_scenario_ui", "S01"]), ["E284_scenario_ui"]);
        assert_eq!(by(&["S01", "empty"]), ["E284_scenario_ui", "E61_empty"]);
        assert!(by(&["S99"]).is_empty());
        assert_eq!(all[0].cases_named(&["S02".into()]), ["S02"]);
        assert!(all[1].cases().is_empty());
    }

    #[test]
    fn the_mute_form() {
        let t = case("t:rust", json!({"muted": "#616: waits for the redesign"}));
        assert_eq!(
            t.mute_note().as_deref(),
            Some("muted #616: waits for the redesign")
        );
        assert!(case("u", json!({})).mute_note().is_none());
        assert!(check_muted(std::slice::from_ref(&t)).is_empty());
        for form in [
            json!(""),
            json!("no issue"),
            json!("#: no number"),
            json!("#12"),
            json!("#12:"),
            json!("#12:   "),
            json!(12),
            json!(["#1: x"]),
        ] {
            assert_eq!(
                check_muted(&[case("t", json!({"muted": form}))]).len(),
                1,
                "{form}"
            );
        }
    }

    /// Every `test.yaml` / `scenario.yaml` under the suite's roots (any runner), parsed.
    fn declarations(repo: &Path) -> Vec<(String, Map<String, Value>)> {
        let mut out = Vec::new();
        for root in &crate::harness().test_roots {
            for group in sorted_dirs(&repo.join(root)) {
                for test in sorted_dirs(&group) {
                    for name in ["test.yaml", "scenario.yaml"] {
                        let f = test.join(name);
                        if f.is_file() {
                            let doc: Value =
                                serde_yaml::from_str(&std::fs::read_to_string(&f).unwrap())
                                    .unwrap_or_else(|e| panic!("{}: {e}", f.display()));
                            let rel = f
                                .strip_prefix(repo)
                                .unwrap_or(&f)
                                .to_string_lossy()
                                .replace('\\', "/");
                            out.push((rel, doc.as_object().cloned().unwrap_or_default()));
                        }
                    }
                }
            }
        }
        out
    }

    /// The fewest declaration files the mute scan reads (173 on 2026-12-11): a wrong root or a
    /// symlink that reads none fails here (#928).
    const MIN_DECLARATIONS: usize = 160;

    /// Every malformed `muted:` among `decls`, as `rel: muted: <value>`.
    fn malformed_mutes(decls: &[(String, Map<String, Value>)]) -> Vec<String> {
        decls
            .iter()
            .filter_map(|(rel, doc)| {
                doc.get("muted")
                    .filter(|m| !mute_form_ok(m))
                    .map(|m| format!("{rel}: muted: {m}"))
            })
            .collect()
    }

    /// The real suite: the declaration files are read, every `muted:` in them is well formed.
    #[test]
    fn every_muted_in_the_suite_is_well_formed() {
        let decls = declarations(&crate::harness().repo);
        assert!(
            decls.len() >= MIN_DECLARATIONS,
            "the scan read {} declaration files, fewer than {MIN_DECLARATIONS}: a scan that reads nothing proves nothing",
            decls.len()
        );
        let bad = malformed_mutes(&decls);
        assert!(
            bad.is_empty(),
            "every `muted:` in the suite is well formed: {bad:?}"
        );
    }

    /// THE NEGATIVE CONTROL of `every_muted_in_the_suite_is_well_formed` (#928): the real
    /// declarations with one of them given a `muted:` that names no issue fail the scan, and the
    /// failure names that file and the value. The plant is in memory, so nothing on disk needs
    /// restoring.
    #[test]
    fn a_planted_malformed_mute_fails_the_scan_by_name() {
        let mut decls = declarations(&crate::harness().repo);
        assert!(
            malformed_mutes(&decls).is_empty(),
            "every mute is well formed before the plant"
        );
        let (rel, doc) = decls
            .iter_mut()
            .find(|(_, d)| !d.contains_key("muted"))
            .expect("an unmuted declaration");
        doc.insert("muted".into(), json!("waits for nothing in particular"));
        let want = format!("{rel}: muted: \"waits for nothing in particular\"");
        assert_eq!(malformed_mutes(&decls), vec![want]);
    }

    #[test]
    fn browser_tests_are_told_apart() {
        assert!(uses_chrome("canvas", None) && uses_chrome("home", None));
        assert!(uses_chrome("scenario", Some("canvas")));
        assert!(!uses_chrome("kernel", Some("rust")) && !uses_chrome("scenario", Some("tui")));
    }

    #[test]
    fn limits_become_env() {
        let t = case(
            "t",
            json!({"limits": {"idle_seconds": 60, "max_passes": 7, "other": 1}, "env": {}}),
        );
        let e = t.limit_env();
        assert_eq!(e["IDLE"], "60");
        assert_eq!(e["MAX_PASSES"], "7");
        assert!(!e.contains_key("MAX_TOKENS"));
        assert!(!e.contains_key("NO_PROGRESS"));
        assert_eq!(t.no_progress_secs(), 120);
        assert_eq!(
            case("t", json!({"no_progress_seconds": 300})).no_progress_secs(),
            300
        );
    }

    #[test]
    fn selection_by_any_name() {
        // the ids a test.yaml declares (`scheduler_restart`, `call_gate`, `build`),
        // crossed with their runtimes
        let tests = vec![
            case("scheduler_restart:rust", json!({"costs": "free"})),
            case("call_gate:rust", json!({"costs": "free"})),
            case(
                "build:rust",
                json!({"costs": "passes", "only_backend": "vllm"}),
            ),
        ];
        let pick = |ids: &[&str], free: bool, backend: &str| -> Vec<String> {
            let s = Selection {
                ids: ids.iter().map(|s| (*s).to_string()).collect(),
                include_free: free,
                backend: backend.into(),
                ..Selection::default()
            };
            select(&tests, &s).into_iter().map(|t| t.id).collect()
        };
        assert_eq!(pick(&["call_gate"], true, ""), ["call_gate:rust"]);
        assert_eq!(pick(&["call_gate:rust"], true, ""), ["call_gate:rust"]);
        assert_eq!(
            pick(&["scheduler_restart", "build"], true, "vllm"),
            ["scheduler_restart:rust", "build:rust"]
        );
        assert!(
            pick(&["E114"], true, "").is_empty(),
            "no E-code selection: a test.yaml id carries none"
        );
        assert!(pick(&["call_gate:python"], true, "").is_empty());
        assert_eq!(pick(&[], false, "vllm"), ["build:rust"]);
        assert!(pick(&[], false, "anthropic").is_empty());
        let s = Selection {
            include_free: true,
            excluded: vec!["rust".into()],
            ..Selection::default()
        };
        assert!(select(&tests, &s).is_empty());
    }

    #[test]
    fn shards_and_orders() {
        let tests: Vec<_> = (0..5)
            .map(|i| case(&format!("t{i}"), json!({"duration": i})))
            .collect();
        let ids = |v: Vec<TestCase>| v.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(shard(tests.clone(), "2/2").unwrap()), ["t1", "t3"]);
        assert!(shard(tests.clone(), "3/2").is_err() && shard(tests.clone(), "x").is_err());
        assert_eq!(ids(longest_first(tests.clone()))[0], "t4");
        let mut v = tests;
        v.push(case("long", json!({"long": true, "duration": 1})));
        v.push(case("unsized", json!({})));
        let o = ids(shortest_first(v));
        assert_eq!(o.first().map(String::as_str), Some("t1"));
        assert_eq!(&o[o.len() - 3..], ["t0", "unsized", "long"]);
    }

    #[test]
    fn log_names() {
        assert_eq!(
            log_name("kernel.call_gate:rust"),
            "kernel.call_gate@rust.log"
        );
    }

    /// What the container's copy of the yaml `f` holds (`in-container.sh`).
    #[cfg(unix)]
    fn containers_copy(f: &Path) -> String {
        let out = std::process::Command::new("awk")
            .arg("-f")
            .arg(crate::crate_root().join("in-container.awk"))
            .args([f, f])
            .output()
            .expect("awk");
        assert!(
            out.status.success(),
            "{}: {}",
            f.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// THE CONTAINER'S COPY OF A TEST'S YAML (#1286): no comment line and no title that says
    /// what is checked; a `#` line of a block text stays.
    #[cfg(unix)]
    #[test]
    fn the_containers_copy_of_a_yaml_says_nothing_of_the_check() {
        let d = crate::oslayer::mkdtemp("e2e-unit-copy-").unwrap();
        let f = d.join("scenario.yaml");
        let text = r#"# what this test is about
title: "it finds the # peer,
  and nothing else"
id: peer  # the short name
  # a comment with a depth
steps:
  - run: |
      # a line of the script
      type a

        # a deeper one
      key enter
    # a comment after the script
    wait: 5  # behind a value
  - >-
    # folded
    text
# the check
expect: [a]
note: |2
    # deep first
  # then less
last: 1
"#;
        std::fs::write(&f, text).unwrap();
        let got = containers_copy(&f);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(
            got,
            r#"title: peer
id: peer  # the short name
steps:
  - run: |
      # a line of the script
      type a

        # a deeper one
      key enter
    wait: 5  # behind a value
  - >-
    # folded
    text
expect: [a]
note: |2
    # deep first
  # then less
last: 1
"#
        );
    }

    /// The same over the whole suite: every yaml's copy is the same document, the title apart,
    /// which is the id.
    #[cfg(unix)]
    #[test]
    fn the_containers_copies_are_the_same_documents() {
        let mut read = 0;
        for root in crate::probe_registry::BASE_ROOTS {
            for group in sorted_dirs(&crate::repo_root().join(root)) {
                // a test's folder, and the folders in it: E190 keeps two scenarios of its own there
                for dir in sorted_dirs(&group)
                    .into_iter()
                    .flat_map(|test| [vec![test.clone()], sorted_dirs(&test)].concat())
                {
                    for name in ["test.yaml", "kernel.yaml", "scenario.yaml"] {
                        let f = dir.join(name);
                        let Ok(text) = std::fs::read_to_string(&f) else {
                            continue;
                        };
                        let mut want: Value = serde_yaml::from_str(&text).unwrap();
                        if want.get("title").is_some() {
                            want["title"] = want["id"].clone();
                        }
                        let copy = containers_copy(&f);
                        let got: Value = serde_yaml::from_str(&copy)
                            .unwrap_or_else(|e| panic!("{}: {e}", f.display()));
                        assert_eq!(got, want, "{}", f.display());
                        read += 1;
                    }
                }
            }
        }
        assert!(
            read >= 150,
            "{read} yamls read: a scan that reads nothing proves nothing"
        );
    }

    /// Every `.rs` and `.yaml` file under `dir`.
    fn sources(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(sources(&p));
            } else if p.extension().is_some_and(|x| x == "rs" || x == "yaml") {
                out.push(p);
            }
        }
        out.sort();
        out
    }

    /// Does `text` give an agent the kernel's whole environment (`inherit_env` with the star)?
    fn inherits_all(text: &str) -> bool {
        let bare: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        regex::Regex::new(r#"inherit_env[^\[\]]{0,20}\[\\?"\*"#)
            .unwrap()
            .is_match(&bare)
    }

    /// The braced text that starts at `open` (a `{` of `s`), its nested braces included.
    fn braced(s: &str, open: usize) -> &str {
        let mut depth = 0;
        for (i, c) in s[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return &s[open..=open + i];
            }
        }
        &s[open..]
    }

    /// Does the code of `text` (its unit tests apart) write a `create` line that leaves open what
    /// environment the new agent gets: one over every bundle, or one over a bundle that has an
    /// environment (`exec_bridge`) with every field and no forced `inherit_env`?
    fn opens_create(text: &str) -> bool {
        let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
        let bare: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let every_bundle = regex::Regex::new(
            r#"create_any\(|create\(&\[[^\]]*\],json!\("\*"|"what":(json!\()?"\*"|"what":\{"\*":|what\.insert\("\*""#,
        )
        .unwrap();
        let with_env =
            regex::Regex::new(r#"(exec_bridge\.tools"|EXEC_MODULE)(\.into\(\))?[:,](json!\()?\{"#)
                .unwrap();
        every_bundle.is_match(&bare)
            || with_env.find_iter(&bare).any(|m| {
                let fields = braced(&bare, m.end() - 1);
                fields.contains(r#""inherit_env":"*""#)
                    || (fields.contains(r#""*":"*""#) && !fields.contains(r#""inherit_env":"#))
            })
    }

    /// THE CONTROL of [`opens_create`]: every form a line is written in, open and closed.
    #[test]
    fn an_open_create_line_is_found_in_a_source() {
        for open in [
            r#"own.insert(aid, lines::create_any());"#,
            r#"lines::create(&["g*"], json!("*"))"#,
            r#"json!({"create": {"who": ["*"], "what": "*"}})"#,
            r#"json!({"create": {"who": ["*"], "what": {"*": {"cwd": "*"}}}})"#,
            r#"json!({"exec_bridge.tools": {"*": "*"}})"#,
            r#"json!({"exec_bridge.tools": {"can": {"files": {"call": ["read"]}}, "*": "*"}})"#,
            r#"what.insert(EXEC_MODULE.into(), json!({"cwd": "*", "inherit_env": "*"}));"#,
        ] {
            assert!(opens_create(open), "{open}");
        }
        for closed in [
            r#"json!({"exec_bridge.tools": {"*": "*", "inherit_env": ["PATH", "HOME"]}})"#,
            r#"what.insert(EXEC_MODULE.into(), json!({"*": "*", "inherit_env": ["PATH"]}));"#,
            r#"json!({"exec_bridge.tools": {"cwd": "*", "allowed": "*"}})"#,
            r#"json!({"py_agent.tools": {"*": "*"}})"#,
            r#"json!({"file_bridge.tools": {"*": "*"}, "ai_chat.tools": {"*": "*"}})"#,
            r#"json!({"handler_module": "exec_bridge.tools", "can": {"files": {"call": ["*"]}}})"#,
            "fn f() {}\n\n#[cfg(test)]\nmod tests {\n    lines::create_any();\n}\n",
        ] {
            assert!(!opens_create(closed), "{closed}");
        }
    }

    /// THE MODEL KEY (#1286): it is in the kernel's environment, so an agent that inherits all of
    /// it hands the key to a model that drives it. A test's seeds are made by its code, not
    /// declared, so its source is read: no test that reaches a model writes the star, nor uses the
    /// shared terminal cell that has it, and no other shared code has it. Nor does one let its
    /// model choose: a `create` line names its bundles and forces the field.
    #[test]
    fn no_test_with_a_model_seeds_the_whole_environment() {
        for planted in [
            r#""cwd": ".", "inherit_env": ["STAR"]"#,
            r#"("inherit_env".into(), json!(["STAR"]))"#,
            "{cwd: \".\", inherit_env:\n  [\"STAR\"]}",
        ] {
            assert!(!inherits_all(planted));
            assert!(inherits_all(&planted.replace("STAR", "*")), "{planted}");
        }
        let repo = crate::repo_root();
        let mut read = 0;
        let (mut bad, mut open) = (Vec::new(), Vec::new());
        for t in load(&repo, &crate::probe_registry::BASE_ROOTS).unwrap() {
            if t.free() {
                continue;
            }
            // its own folder, and those of the cases its one launch loops over
            let mut dirs = vec![t.dir.clone()];
            let cases: Vec<String> = t.cases().iter().map(|c| format!("{c}_")).collect();
            dirs.extend(
                sorted_dirs(t.dir.parent().unwrap())
                    .into_iter()
                    .filter(|d| {
                        let name = d.file_name().unwrap().to_string_lossy();
                        cases.iter().any(|c| name.starts_with(c.as_str()))
                    }),
            );
            for f in dirs.iter().flat_map(|d| sources(d)) {
                let text = std::fs::read_to_string(&f).unwrap();
                if opens_create(&text) {
                    open.push(f.clone());
                }
                if inherits_all(&text) || text.contains("term_probe") {
                    bad.push(f);
                }
                read += 1;
            }
        }
        assert!(
            read >= 50,
            "{read} files read: a scan that reads nothing proves nothing"
        );
        assert_eq!(bad, Vec::<PathBuf>::new());
        assert_eq!(open, Vec::<PathBuf>::new(), "an open `create` line");
        let src = crate::crate_root().join("src");
        let shared = |found: fn(&str) -> bool| -> Vec<String> {
            sources(&src)
                .iter()
                .filter(|f| found(&std::fs::read_to_string(f).unwrap()))
                .map(|f| {
                    let rel = f.strip_prefix(&src).unwrap();
                    rel.to_string_lossy().replace('\\', "/")
                })
                .collect()
        };
        // the terminal cell of the free browser tests, and the check of the server image
        assert_eq!(
            shared(inherits_all),
            ["browser/term_probe.rs", "ci/container.rs"]
        );
        // the harness's own leg, which no model drives, and the line by its name
        assert_eq!(shared(opens_create), ["host.rs", "lines.rs"]);
    }
}
