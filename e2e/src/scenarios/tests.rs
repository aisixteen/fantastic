use super::run::{answer_problem, verdict};
use super::*;
use serde_json::json;

fn s01() -> Scenario {
    load(&root_dir().join("S01-fit-start-click")).expect("S01 loads")
}

#[test]
fn a_folder_name_is_s_two_digits_or_more_then_a_slug() {
    assert_eq!(
        split_name("S01-fit-start"),
        Some(("S01".into(), "fit-start".into()))
    );
    assert_eq!(split_name("S123-a1"), Some(("S123".into(), "a1".into())));
    for bad in [
        "S1-x", "s01-x", "S01", "S01-", "S01-Fit", "S01-a--b", "T01-x", "S0a-x",
    ] {
        assert_eq!(split_name(bad), None, "{bad}");
    }
}

#[test]
fn a_readme_needs_its_four_sections_in_order_each_saying_something_and_the_issue_named() {
    let ok = sections(
        "# S\n\n## Problem\np\n\n## Issue\n#905\n\n## Tested\nt\n\n## Negative control\nn\n",
    );
    assert!(
        readme_problems(&ok, 905).is_empty(),
        "{:?}",
        readme_problems(&ok, 905)
    );
    assert_eq!(
        readme_problems(&ok, 90),
        vec!["its README's `## Issue` does not name #90 (data.yaml's issue)"]
    );
    let missing = sections("## Problem\np\n## Issue\n#905\n## Tested\nt\n");
    assert!(readme_problems(&missing, 905)[0]
        .contains("not [\"Problem\", \"Issue\", \"Tested\", \"Negative control\"]"));
    let swapped = sections("## Issue\n#905\n## Problem\np\n## Tested\nt\n## Negative control\nn\n");
    assert_eq!(readme_problems(&swapped, 905).len(), 1);
    let empty = sections("## Problem\np\n## Issue\n#905\n## Tested\n\n## Negative control\nn\n");
    assert_eq!(
        readme_problems(&empty, 905),
        vec!["its README's `## Tested` says nothing"]
    );
}

#[test]
fn subset_names_the_first_path_that_differs() {
    let got = json!({"a": {"b": [1, 2], "c": "x"}, "d": null});
    assert_eq!(subset(&json!({"a": {"c": "x"}}), &got), Ok(()));
    assert_eq!(subset(&json!({}), &got), Ok(()));
    assert_eq!(
        subset(&json!({"a": {"b": [1]}}), &got),
        Err("$.a.b: want [1], got [1,2]".into()),
        "arrays are equal, not subsets"
    );
    assert_eq!(
        subset(&json!({"a": {"e": 1}}), &got),
        Err("$.a.e: want 1, it is missing".into())
    );
    assert_eq!(
        subset(&json!({"d": 0}), &got),
        Err("$.d: want 0, got null".into())
    );
}

#[test]
fn a_call_with_no_expect_fails_on_a_refusal_and_one_with_expect_on_a_difference() {
    assert_eq!(
        answer_problem("S9", "call 1 (x y)", None, &json!({"ok": true})),
        None
    );
    assert_eq!(
        answer_problem("S9", "call 1 (x y)", None, &json!({"error": "no"})).as_deref(),
        Some("S9 kernel: call 1 (x y): refused: \"no\"")
    );
    assert_eq!(
        answer_problem("S9", "c", Some(&json!({"id": "a"})), &json!({"id": "b"})).as_deref(),
        Some("S9 kernel: c: $.id: want \"a\", got \"b\"")
    );
}

#[test]
fn a_kernel_pass_with_a_ui_failure_names_the_broken_input_path() {
    assert!(verdict("S1", vec![], vec![]).is_empty());
    let v = verdict("S1", vec![], vec!["S1 UI: x".into()]);
    assert_eq!(
        v.last().map(String::as_str),
        Some("S1: the kernel part passed and the UI part failed: the page's input path is broken")
    );
    assert_eq!(
        verdict("S1", vec!["S1 kernel: k".into()], vec!["S1 UI: x".into()]),
        vec!["S1 kernel: k", "S1 UI: x"]
    );
}

/// The fewest scenario folders the guards read (1 on 2026-12-14): a wrong root that reads none
/// fails here (#928).
const MIN_SCENARIOS: usize = 1;

/// Why `n` scenario folders is too few, or `None`.
fn scenario_floor(n: usize) -> Option<String> {
    (n < MIN_SCENARIOS).then(|| format!("{n} scenario folders, fewer than {MIN_SCENARIOS}: a scan that reads nothing proves nothing"))
}

/// THE EMPTY-SCAN CONTROL of the scenario floor (#928).
#[test]
fn an_empty_scenario_scan_fails_the_floor() {
    assert!(scenario_floor(0).is_some_and(|m| m.starts_with("0 scenario folders")));
    assert_eq!(scenario_floor(MIN_SCENARIOS), None);
}

#[test]
fn every_scenario_folder_loads_and_names_its_ui_step_only_when_one_exists() {
    let all = load_all(&root_dir()).expect("the scenarios load");
    assert_eq!(scenario_floor(all.len()), None);
    for (id, _) in steps::STEPS {
        assert!(
            all.iter().any(|s| s.id == *id),
            "a UI step for {id}, which is no scenario"
        );
    }
}

#[test]
fn a_scenario_folder_with_a_wrong_readme_or_data_is_refused_naming_it() {
    let dir = std::env::temp_dir()
        .join(format!("scenario_bad_{}", std::process::id()))
        .join("S99-bad");
    std::fs::create_dir_all(&dir).expect("a temp dir");
    std::fs::write(
        dir.join("README.md"),
        "## Problem\np\n## Issue\n#1\n## Tested\nt\n## Negative control\nn\n",
    )
    .expect("write");
    std::fs::write(dir.join("data.yaml"), "issue: 1\nextra: 2\n").expect("write");
    let e = load(&dir).expect_err("an unknown key").to_string();
    assert!(
        e.starts_with("S99: data.yaml:") && e.contains("extra"),
        "{e}"
    );
    std::fs::write(dir.join("data.yaml"), "issue: 2\n").expect("write");
    assert!(load(&dir)
        .expect_err("the issue differs")
        .to_string()
        .contains("does not name #2"));
    let _ = std::fs::remove_dir_all(dir.parent().expect("parent"));
}

#[test]
fn s01_fails_on_its_negative_controls() {
    let s = s01();
    // the states S01 must produce: the page after the click, and canvas_second before any page
    let page = json!({"canvas": "canvas_second", "selected": "b", "view_mode": {"chosen": "fit", "shown": "fit"}, "cells": [], "frames": ["b"],
        "open_files": [], "skin": "dark", "viewport": {"class": "free", "width": 1400, "forced": false}});
    let state = json!({"canvas": "canvas_second", "cells": [], "order": []});
    assert_eq!(
        subset(
            s.data.expect.page.as_ref().expect("S01 expects a page"),
            &page
        ),
        Ok(())
    );
    assert_eq!(
        subset(&s.data.expect.state["canvas_second"], &state),
        Ok(())
    );
    // the wrong values its README names
    let mut page_want = s.data.expect.page.clone().expect("page");
    page_want["frames"] = json!(["a"]);
    let ui = vec![format!(
        "{} UI: the page state: {}",
        s.id,
        subset(&page_want, &page).expect_err("frames [a] fails")
    )];
    assert_eq!(
        ui[0],
        "S01 UI: the page state: $.frames: want [\"a\"], got [\"b\"]"
    );
    assert!(verdict(&s.id, vec![], ui)
        .iter()
        .any(|l| l.contains("input path is broken")));
    let mut state_want = s.data.expect.state["canvas_second"].clone();
    state_want["cells"] = json!(["a"]);
    assert_eq!(
        subset(&state_want, &state),
        Err("$.cells: want [\"a\"], got []".into())
    );
    // the README records them
    let nc = s.section("Negative control");
    assert!(
        nc.contains("$.frames: want [\"a\"], got [\"b\"]")
            && nc.contains("$.cells: want [\"a\"], got []"),
        "{nc}"
    );
}

#[test]
fn the_index_is_generated_and_current() {
    let all = load_all(&root_dir()).expect("the scenarios load");
    let want = index(&all);
    let path = root_dir().join("README.md");
    if std::env::var_os("UPDATE_SCENARIO_INDEX").is_some() {
        std::fs::write(&path, &want).expect("write the index");
    }
    let got = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(got, want, "e2e/scenarios/README.md is not the generated index: run `UPDATE_SCENARIO_INDEX=1 cargo test --lib scenarios` in e2e/");
    assert_eq!(
        want.lines().filter(|l| l.starts_with("- [S")).count(),
        all.len(),
        "one line per scenario"
    );
}

#[test]
fn settles_and_rows_are_data_and_settles_match_the_calls() {
    let d: Data = serde_yaml::from_str("issue: 1\ncalls:\n  - {target: t, payload: {type: x}}\n  - {target: t, payload: {type: y}}\nexpect:\n  settles: [{id: a}, ~]\n  rows: [a, b]\n").expect("parses");
    assert_eq!(d.expect.settles, vec![Some(json!({"id": "a"})), None]);
    assert_eq!(d.expect.rows, Some(vec!["a".to_string(), "b".to_string()]));
    assert_eq!(s01().data.expect.settles.len(), s01().data.calls.len());
    let dir = std::env::temp_dir()
        .join(format!("scenario_settles_{}", std::process::id()))
        .join("S98-settles");
    std::fs::create_dir_all(&dir).expect("a temp dir");
    std::fs::write(
        dir.join("README.md"),
        "## Problem\np\n## Issue\n#1\n## Tested\nt\n## Negative control\nn\n",
    )
    .expect("write");
    std::fs::write(
        dir.join("data.yaml"),
        "issue: 1\ncalls:\n  - {target: t, payload: {type: x}}\nexpect:\n  settles: [~, ~]\n",
    )
    .expect("write");
    let e = load(&dir)
        .expect_err("two settles for one call")
        .to_string();
    assert!(
        e.contains("expect.settles has 2 entries for 1 calls"),
        "{e}"
    );
    let _ = std::fs::remove_dir_all(dir.parent().expect("parent"));
}

#[test]
fn the_scenario_tests_list_every_scenario_folder_as_a_case() {
    let h = crate::Harness::base();
    let all = load_all(&root_dir()).expect("the scenarios load");
    assert_eq!(scenario_floor(all.len()), None);
    let ids: Vec<String> = all.iter().map(|s| s.id.clone()).collect();
    let suite = crate::suite::load(&h.repo, &h.test_roots).expect("the suite loads");
    for t in ["scenario_kernel", "scenario_ui"] {
        let t = suite
            .iter()
            .find(|x| x.id == t)
            .unwrap_or_else(|| panic!("no test {t}"));
        assert_eq!(
            t.cases(),
            ids,
            "{}: `cases:` must list every scenario folder",
            t.id
        );
    }
}

#[test]
fn a_scenario_made_things_are_the_agents_its_creates_and_the_canvases_its_new_canvas_calls_name() {
    let d: Data = serde_yaml::from_str("issue: 1\ncalls:\n  - {target: canvas_root, payload: {type: create, record: {id: a}}}\n  - {target: canvas_root, payload: {type: new_canvas, name: n}}\n  - {canvas: c2, target: c2, payload: {type: create, record: {id: b}}}\n").expect("parses");
    let s = Scenario {
        id: "S99".into(),
        slug: "x".into(),
        dir: PathBuf::new(),
        readme: Vec::new(),
        data: d,
    };
    assert_eq!(
        super::run::made_by(&s),
        [
            ("canvas_root".into(), "canvas_root".into(), "a".into()),
            (
                "canvas_root".into(),
                "canvas_root".into(),
                "canvas_n".into()
            ),
            ("c2".into(), "c2".into(), "b".into())
        ]
    );
}
