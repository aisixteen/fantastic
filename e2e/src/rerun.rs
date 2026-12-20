//! `--rerun-changed` (#928): run only what the last run failed, plus the tests that are new or
//! changed since it, and write the coverage report that says WHAT a run covers.
//!
//! The last run is the newest `runs/<stamp>/` that holds a `SUMMARY.txt`; every run also records
//! the git head it ran at in `HEAD`. A test is
//!
//! * FAILED when the last run scored it `fail` or `no verdict`;
//! * NEW when the last run has no line for it;
//! * CHANGED when a file under its test dir (`test.yaml`, `probe.rs`, `kernel.yaml`, …) differs
//!   between the recorded head and the working tree, an untracked file included.
//!
//! A test that is none of the three keeps its last result, shown as `carried` in `COVERAGE.txt`.

use crate::suite::TestCase;
use crate::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Why a test is rerun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The last run scored it `fail` or `no verdict`.
    Failed,
    /// The last run has no line for it.
    New,
    /// Its test dir changed since the recorded head.
    Changed,
}

impl Why {
    /// The word the report prints.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Why::Failed => "failed",
            Why::New => "new",
            Why::Changed => "changed",
        }
    }
}

/// The last run: its dir, the head it ran at, and its `state\tname\tnote` lines by test name.
#[derive(Debug, Clone)]
pub struct Last {
    /// The run dir.
    pub dir: PathBuf,
    /// The recorded git head.
    pub head: String,
    /// Test name → (state, note).
    pub states: BTreeMap<String, (String, String)>,
}

/// `SUMMARY.txt` → test name → (state, note).
#[must_use]
pub fn parse_summary(text: &str) -> BTreeMap<String, (String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            let (state, name) = (p.next()?, p.next()?);
            Some((
                name.to_string(),
                (state.to_string(), p.next().unwrap_or("").to_string()),
            ))
        })
        .collect()
}

/// The newest run under `runs` with a `SUMMARY.txt`.
///
/// # Errors
/// There is none, or it recorded no head (a run from before `--rerun-changed`).
pub fn last_run(runs: &Path) -> Result<Last> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(runs)
        .map(|rd| {
            rd.filter_map(std::result::Result::ok)
                .map(|e| e.path())
                .filter(|p| p.join("SUMMARY.txt").is_file())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    let dir = dirs.pop().ok_or_else(|| {
        format!(
            "--rerun-changed: no earlier run under {} (run once first)",
            runs.display()
        )
    })?;
    let head = std::fs::read_to_string(dir.join("HEAD"))
        .map_err(|_| {
            format!(
                "--rerun-changed: {} recorded no head (it ran before this flag existed)",
                dir.display()
            )
        })?
        .trim()
        .to_string();
    let states = parse_summary(&std::fs::read_to_string(dir.join("SUMMARY.txt"))?);
    Ok(Last { dir, head, states })
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The repo's current head, to record in a run dir.
///
/// # Errors
/// `git` fails.
pub fn head(repo: &Path) -> Result<String> {
    Ok(git(repo, &["rev-parse", "HEAD"])?.trim().to_string())
}

/// Every repo-relative path that differs between `since` and the working tree, untracked files included.
///
/// # Errors
/// `git` fails (an unknown head, not a repo).
pub fn changed_paths(repo: &Path, since: &str) -> Result<Vec<String>> {
    let mut v: Vec<String> = git(repo, &["diff", "--name-only", since])?
        .lines()
        .map(str::to_string)
        .collect();
    v.extend(
        git(repo, &["ls-files", "--others", "--exclude-standard"])?
            .lines()
            .map(str::to_string),
    );
    v.sort();
    v.dedup();
    Ok(v)
}

/// The launcher's and the probes' shared code. A change under it can change what any test does,
/// so it marks every test changed (#928).
const SHARED: &str = "e2e/src/";

/// The tests of `all` to rerun, each with its reason: failed in `last`, absent from it, or with a
/// path of `changed` under its dir, or any path of `changed` under [`SHARED`]. A test that is
/// several at once reports the first of that order.
#[must_use]
pub fn pick(
    all: &[TestCase],
    last: &BTreeMap<String, (String, String)>,
    changed: &[String],
) -> BTreeMap<String, Why> {
    let shared = changed.iter().any(|p| p.starts_with(SHARED));
    all.iter()
        .filter_map(|t| {
            let name = t.name();
            let why = match last.get(&name) {
                Some((s, _)) if s == "fail" || s == "no verdict" => Why::Failed,
                None => Why::New,
                Some(_) if shared || changed.iter().any(|p| touches(t, p)) => {
                    Why::Changed
                }
                Some(_) => return None,
            };
            Some((name, why))
        })
        .collect()
}

/// `p` is under `t`'s dir, or under the folder of one of its cases (#925: a group's member
/// folder `<the host's parent>/<case>_…/` holds that case's `case.rs`).
fn touches(t: &TestCase, p: &str) -> bool {
    if p.starts_with(&format!("{}/", t.rel)) {
        return true;
    }
    let Some((parent, _)) = t.rel.rsplit_once('/') else {
        return false;
    };
    let Some((dir, _)) = p
        .strip_prefix(&format!("{parent}/"))
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    t.cases().iter().any(|c| dir.starts_with(&format!("{c}_")))
}

/// The coverage report: for every test of the suite, what it covers (its title and the cases it
/// loops over), whether this run ran it and why, and its state, a carried one marked as such.
#[must_use]
pub fn coverage(
    all: &[TestCase],
    ran: &BTreeMap<String, (String, String)>,
    why: &BTreeMap<String, Why>,
    last: Option<&Last>,
    head: &str,
) -> String {
    let mut out = format!("# coverage at {head}\n");
    if let Some(l) = last {
        out += &format!(
            "# rerun of {} (recorded head {})\n",
            l.dir.display(),
            l.head
        );
    }
    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    let mut lines = String::new();
    for t in all {
        let name = t.name();
        let (state, how) = if let Some((s, _)) = ran.get(&name) {
            (
                s.clone(),
                why.get(&name).map_or("ran", |w| w.word()).to_string(),
            )
        } else if let Some((s, _)) = last.and_then(|l| l.states.get(&name)) {
            (s.clone(), "carried".to_string())
        } else {
            ("not run".to_string(), "-".to_string())
        };
        *tally.entry(format!("{state} ({how})")).or_default() += 1;
        let cases = t.cases();
        let cases = if cases.is_empty() {
            String::new()
        } else {
            format!(" · cases: {}", cases.join(","))
        };
        lines += &format!("{state}\t{how}\t{name}\t{}{cases}\n", t.title);
    }
    let t: Vec<String> = tally.iter().map(|(k, v)| format!("{k}={v}")).collect();
    out += &format!("# {} tests: {}\n", all.len(), t.join(" · "));
    out + &lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(group: &str, id: &str, cases: &[&str]) -> TestCase {
        let mut doc = serde_json::Map::new();
        doc.insert("cases".into(), serde_json::json!(cases));
        TestCase {
            id: id.into(),
            group: group.into(),
            title: format!("title of {id}"),
            dir: PathBuf::new(),
            rel: format!("e2e/tests/{group}/{id}"),
            costs: "free".into(),
            runtime: None,
            env: BTreeMap::new(),
            doc,
        }
    }

    fn last() -> BTreeMap<String, (String, String)> {
        parse_summary("pass\tg.A1_ok\t\nfail\tg.A2_bad\tboom\nno verdict\tg.A3_hung\texit=1\nskip\tg.A4_muted\tmuted #1\npass\tg.A5_edited\t\n")
    }

    fn all() -> Vec<TestCase> {
        [
            "A1_ok",
            "A2_bad",
            "A3_hung",
            "A4_muted",
            "A5_edited",
            "A6_fresh",
        ]
        .iter()
        .map(|i| case("g", i, &[]))
        .collect()
    }

    #[test]
    fn the_summary_lines_parse_by_name() {
        let l = last();
        assert_eq!(l.len(), 5);
        assert_eq!(l["g.A2_bad"], ("fail".to_string(), "boom".to_string()));
        assert_eq!(l["g.A1_ok"].1, "");
    }

    #[test]
    fn failed_new_and_changed_tests_are_picked_and_the_rest_are_not() {
        let changed = vec![
            "e2e/tests/g/A5_edited/probe.rs".to_string(),
            "e2e/tests/g/A1_ok_sibling/probe.rs".to_string(),
            "README.md".to_string(),
        ];
        let got = pick(&all(), &last(), &changed);
        let want: BTreeMap<String, Why> = [
            ("g.A2_bad", Why::Failed),
            ("g.A3_hung", Why::Failed),
            ("g.A5_edited", Why::Changed),
            ("g.A6_fresh", Why::New),
        ]
        .into_iter()
        .map(|(n, w)| (n.to_string(), w))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn a_failed_test_that_also_changed_is_reported_failed() {
        let got = pick(
            &all(),
            &last(),
            &["e2e/tests/g/A2_bad/test.yaml".to_string()],
        );
        assert_eq!(got["g.A2_bad"], Why::Failed);
    }

    #[test]
    fn a_change_under_the_shared_source_marks_every_test_changed() {
        let got = pick(&all(), &last(), &["e2e/src/runner.rs".to_string()]);
        let want: BTreeMap<String, Why> = [
            ("g.A1_ok", Why::Changed),
            ("g.A2_bad", Why::Failed),
            ("g.A3_hung", Why::Failed),
            ("g.A4_muted", Why::Changed),
            ("g.A5_edited", Why::Changed),
            ("g.A6_fresh", Why::New),
        ]
        .into_iter()
        .map(|(n, w)| (n.to_string(), w))
        .collect();
        assert_eq!(got, want);
        // a path that only starts like it is not shared source
        assert!(pick(&all(), &last(), &["e2e/srcs/x.rs".to_string()])
            .get("g.A1_ok")
            .is_none());
    }

    #[test]
    fn a_change_in_a_member_folder_marks_its_group_changed() {
        let host = case("g", "A7_host", &["A7", "A8"]);
        let all = vec![host, case("g", "A9_other", &[])];
        let mut last = BTreeMap::new();
        last.insert(all[0].name(), ("pass".to_string(), String::new()));
        last.insert(all[1].name(), ("pass".to_string(), String::new()));
        let got = pick(&all, &last, &["e2e/tests/g/A8_member/case.rs".to_string()]);
        assert_eq!(got.get(&all[0].name()), Some(&Why::Changed));
        assert!(!got.contains_key(&all[1].name()));
    }

    #[test]
    fn a_path_with_the_dir_name_as_a_prefix_is_not_a_change() {
        // `A1_ok_sibling/...` shares the prefix `A1_ok` and must not select `A1_ok`
        let got = pick(
            &all(),
            &last(),
            &["e2e/tests/g/A1_ok_sibling/probe.rs".to_string()],
        );
        assert!(!got.contains_key("g.A1_ok"));
    }

    #[test]
    fn the_coverage_report_names_what_ran_why_and_what_was_carried() {
        let all = vec![
            case("g", "A1_ok", &[]),
            case("g", "A2_bad", &["c1", "c2"]),
            case("g", "A6_fresh", &[]),
        ];
        let why = pick(&all, &last(), &[]);
        let ran: BTreeMap<String, (String, String)> = [
            ("g.A2_bad".to_string(), ("pass".to_string(), String::new())),
            (
                "g.A6_fresh".to_string(),
                ("fail".to_string(), "x".to_string()),
            ),
        ]
        .into();
        let l = Last {
            dir: PathBuf::from("runs/1"),
            head: "abc".into(),
            states: last(),
        };
        let r = coverage(&all, &ran, &why, Some(&l), "def");
        assert!(r.contains("# coverage at def"), "{r}");
        assert!(
            r.contains("pass\tcarried\tg.A1_ok\ttitle of A1_ok\n"),
            "{r}"
        );
        assert!(
            r.contains("pass\tfailed\tg.A2_bad\ttitle of A2_bad · cases: c1,c2\n"),
            "{r}"
        );
        assert!(r.contains("fail\tnew\tg.A6_fresh\t"), "{r}");
        assert!(
            r.contains("# 3 tests: fail (new)=1 · pass (carried)=1 · pass (failed)=1"),
            "{r}"
        );
    }

    #[test]
    fn a_test_neither_run_nor_in_the_last_run_reads_not_run() {
        let r = coverage(
            &[case("g", "A9", &[])],
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            "h",
        );
        assert!(r.contains("not run\t-\tg.A9\t"), "{r}");
    }

    #[test]
    fn the_last_run_is_the_newest_with_a_summary_and_a_head() {
        let tmp = crate::oslayer::mkdtemp("e2e-unit-rerun-").unwrap();
        for (d, summary) in [
            ("20260101-000000", "fail\tg.old\t\n"),
            ("20260102-000000", "pass\tg.new\t\n"),
        ] {
            std::fs::create_dir_all(tmp.join(d)).unwrap();
            std::fs::write(tmp.join(d).join("SUMMARY.txt"), summary).unwrap();
            std::fs::write(tmp.join(d).join("HEAD"), format!("head-{d}\n")).unwrap();
        }
        // a dir that never reached its summary (interrupted) is not the last run
        std::fs::create_dir_all(tmp.join("20260103-000000")).unwrap();
        let l = last_run(&tmp).unwrap();
        assert_eq!(l.head, "head-20260102-000000");
        assert!(l.states.contains_key("g.new"));
        // a last run with no recorded head is refused by name
        std::fs::remove_file(tmp.join("20260102-000000").join("HEAD")).unwrap();
        assert!(last_run(&tmp)
            .unwrap_err()
            .to_string()
            .contains("recorded no head"));
        // no run at all
        std::fs::remove_dir_all(&tmp).unwrap();
        assert!(last_run(&tmp)
            .unwrap_err()
            .to_string()
            .contains("no earlier run"));
    }

    #[test]
    fn changed_paths_reads_a_commit_a_dirty_file_and_an_untracked_file() {
        let tmp = crate::oslayer::mkdtemp("e2e-unit-rerun-git-").unwrap();
        let g = |args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(&tmp)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        g(&["init", "-q"]);
        std::fs::write(tmp.join("a"), "1").unwrap();
        std::fs::write(tmp.join("b"), "1").unwrap();
        g(&["add", "."]);
        g(&["commit", "-qm", "one"]);
        let first = head(&tmp).unwrap();
        std::fs::write(tmp.join("a"), "2").unwrap();
        g(&["commit", "-qam", "two"]);
        std::fs::write(tmp.join("b"), "2").unwrap();
        std::fs::write(tmp.join("c"), "new").unwrap();
        assert_eq!(changed_paths(&tmp, &first).unwrap(), vec!["a", "b", "c"]);
        assert_eq!(
            changed_paths(&tmp, &head(&tmp).unwrap()).unwrap(),
            vec!["b", "c"]
        );
        assert!(changed_paths(&tmp, "nope").is_err());
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
