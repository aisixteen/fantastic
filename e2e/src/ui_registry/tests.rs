//! Units of the UI registry (#926), and THE GUARD on the checked-in tree.

use super::*;
use serde_json::json;

fn map(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| (*s).to_string()).collect()
}

/// The registry as checked in, against the suite and the scenario folders as checked in.
fn real() -> (Map<String, Value>, BTreeSet<String>) {
    let h = crate::Harness::base();
    let suite = crate::suite::load(&h.repo, &h.test_roots).unwrap();
    let mut ui = ui_tests(&suite);
    ui.extend(scenarios(&h.repo));
    (parse(&std::fs::read_to_string(path(&h.repo)).unwrap()).unwrap(), ui)
}

/// The fewest UI tests the guard reads (55 canvas tests on 2026-12-12): a wrong root that reads
/// none fails here.
const MIN_UI: usize = 50;

/// THE GUARD: every UI test and scenario is in the registry, every entry names one, every
/// entry is in form, and no run is empty.
#[test]
fn the_checked_in_registry_names_every_ui_test() {
    let (tests, ui) = real();
    assert!(ui.len() >= MIN_UI, "the guard read {} UI tests, fewer than {MIN_UI}", ui.len());
    assert_eq!(check(&tests, &ui), Vec::<String>::new());
    let all = load(&crate::Harness::base().repo).unwrap();
    assert_eq!(all.len(), tests.len());
}

/// THE NEGATIVE CONTROL of the guard: the real registry with one planted fault of each kind
/// fails, and each refusal names its plant.
#[test]
fn planted_registry_faults_fail_the_guard_by_name() {
    let (mut tests, mut ui) = real();
    let dropped = "E278_canvas_fit_start";
    tests.shift_remove(dropped).unwrap();
    tests.insert("E999_gone".into(), json!({"tag": "layout", "reason": "r", "guards": "#1"}));
    tests.insert("E998_bad_tag".into(), json!({"tag": "wide", "reason": "r", "guards": "#1"}));
    tests.insert("E997_no_reason".into(), json!({"tag": "layout", "reason": " ", "guards": "#1"}));
    tests.insert("E996_bad_guard".into(), json!({"tag": "layout", "reason": "r", "guards": "913"}));
    ui.extend(set(&["E998_bad_tag", "E997_no_reason", "E996_bad_guard"]));
    let mut got = check(&tests, &ui);
    got.sort();
    assert_eq!(
        got,
        [
            "E278_canvas_fit_start: a UI test or scenario missing from e2e/ui_registry.yaml",
            "E996_bad_guard: guards \"913\" is neither #<issue> nor 'none: <why>'",
            "E997_no_reason: no reason",
            "E998_bad_tag: tag \"wide\" is neither layout nor independent",
            "E999_gone: the registry names no UI test or scenario",
        ]
    );
}

#[test]
fn a_run_with_no_test_fails_the_guard() {
    let tests = map(json!({"E1_a": {"tag": "independent", "reason": "r", "guards": "none: old"}}));
    assert_eq!(check(&tests, &set(&["E1_a"])), ["the narrow run would contain no test", "the webkit run would contain no test"]);
    let tests = map(json!({}));
    assert_eq!(check(&tests, &set(&[])).len(), 3);
}

#[test]
fn a_layout_test_runs_in_all_three_and_an_independent_one_in_the_wide_run() {
    let tests = map(json!({
        "E1_a": {"tag": "layout", "reason": "r", "guards": "#913"},
        "E2_b": {"tag": "independent", "reason": "r", "guards": "none: from the first suite"},
    }));
    let (all, bad) = entries(&tests);
    assert!(bad.is_empty(), "{bad:?}");
    assert_eq!(in_run(&all, Run::Wide), ["E1_a", "E2_b"]);
    assert_eq!(in_run(&all, Run::Narrow), ["E1_a"]);
    assert_eq!(in_run(&all, Run::Webkit), ["E1_a"]);
}

#[test]
fn each_run_sets_its_viewport_and_a_bad_run_name_is_refused() {
    assert_eq!(Run::Wide.viewport(), (1400, 900));
    assert_eq!(Run::Narrow.viewport(), (390, 844));
    assert!(Run::Narrow.viewport().0 < 768, "narrow forces col: under the 768 px breakpoint");
    assert_eq!(Run::of(None).unwrap(), None);
    assert_eq!(Run::of(Some(" ")).unwrap(), None);
    assert_eq!(Run::of(Some("narrow")).unwrap(), Some(Run::Narrow));
    assert_eq!(Run::of(Some("tall")).unwrap_err().to_string(), "E2E_UI_RUN=\"tall\" names no run (wide, narrow, webkit)");
}

#[test]
fn a_journey_step_carries_its_registry_name() {
    let (all, _) = entries(&map(json!({"E278_canvas_fit_start": {"tag": "layout", "reason": "r", "guards": "#905"}})));
    assert_eq!(step(&all, "E278_canvas_fit_start", "the first agent is shown").unwrap(), "E278_canvas_fit_start: the first agent is shown");
    assert!(step(&all, "E1_nothing", "x").unwrap_err().to_string().contains("does not have"));
}

#[test]
fn scenario_folders_are_read_when_there_are_some() {
    let repo = crate::oslayer::mkdtemp("e2e-unit-ui-registry-").unwrap();
    assert!(scenarios(&repo).is_empty());
    for d in ["S01-fit-start-click", "S02-col", "notes"] {
        std::fs::create_dir_all(repo.join(SCENARIOS).join(d)).unwrap();
    }
    std::fs::write(repo.join(SCENARIOS).join("README.md"), "").unwrap();
    assert_eq!(scenarios(&repo), set(&["S01-fit-start-click", "S02-col"]));
    std::fs::remove_dir_all(&repo).unwrap();
}
