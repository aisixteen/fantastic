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
fn real() -> (Config, Map<String, Value>, BTreeSet<String>) {
    let h = crate::Harness::base();
    let suite = crate::suite::load(&h.repo, &h.test_roots).unwrap();
    let mut ui = ui_tests(&suite);
    ui.extend(scenarios(&h.repo));
    let text = std::fs::read_to_string(path(&h.repo)).unwrap();
    (config(&text).unwrap(), parse(&text).unwrap(), ui)
}

/// The fewest UI tests the guard reads (55 canvas tests on 2026-12-12): a wrong root that reads
/// none fails here.
const MIN_UI: usize = 50;

/// THE GUARD: every UI test and scenario is in the registry, every entry names one, every
/// entry is in form, and no run is empty.
#[test]
fn the_checked_in_registry_names_every_ui_test() {
    let (cfg, tests, ui) = real();
    assert!(
        ui.len() >= MIN_UI,
        "the guard read {} UI tests, fewer than {MIN_UI}",
        ui.len()
    );
    assert_eq!(check(&cfg, &tests, &ui), Vec::<String>::new());
    let (_, all) = load(&crate::Harness::base().repo).unwrap();
    assert_eq!(all.len(), tests.len());
}

/// THE NEGATIVE CONTROL of the guard: the real registry with one planted fault of each kind
/// fails, and each refusal names its plant.
#[test]
fn planted_registry_faults_fail_the_guard_by_name() {
    let (cfg, mut tests, mut ui) = real();
    let dropped = "E278_canvas_fit_start";
    tests.shift_remove(dropped).unwrap();
    tests.insert(
        "E999_gone".into(),
        json!({"tag": "layout", "reason": "r", "guards": "#1"}),
    );
    tests.insert(
        "E998_bad_tag".into(),
        json!({"tag": "wide", "reason": "r", "guards": "#1"}),
    );
    tests.insert(
        "E997_no_reason".into(),
        json!({"tag": "layout", "reason": " ", "guards": "#1"}),
    );
    tests.insert(
        "E996_bad_guard".into(),
        json!({"tag": "layout", "reason": "r", "guards": "913"}),
    );
    ui.extend(set(&["E998_bad_tag", "E997_no_reason", "E996_bad_guard"]));
    let mut got = check(&cfg, &tests, &ui);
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

/// The layout tests among `all` with no webkit run and no reason, or with both a reason and a run.
/// `opens`: those whose own code opens a WebKitGTK window.
fn webkit_faults(all: &[Entry], opens: &BTreeSet<String>) -> Vec<String> {
    all.iter()
        .filter(|e| e.tag == Tag::Layout)
        .filter_map(|e| match (opens.contains(&e.name), &e.chrome_only) {
            (false, None) => Some(format!(
                "{}: a layout test with no webkit run and no `chrome_only` reason",
                e.name
            )),
            (true, Some(_)) => Some(format!(
                "{}: it opens a WebKitGTK window, and `chrome_only` says it has no webkit run",
                e.name
            )),
            _ => None,
        })
        .collect()
}

/// The test folders of the suite whose own code opens a WebKitGTK window, by name.
fn webkit_openers() -> BTreeSet<String> {
    let h = crate::Harness::base();
    let dirs = |d: &Path| -> Vec<PathBuf> {
        let rd = std::fs::read_dir(d).into_iter().flatten().flatten();
        rd.map(|e| e.path()).filter(|p| p.is_dir()).collect()
    };
    h.test_roots
        .iter()
        .flat_map(|root| dirs(&h.repo.join(root)))
        .flat_map(|group| dirs(&group))
        .filter(|test| {
            ["probe.rs", "case.rs"].iter().any(|f| {
                std::fs::read_to_string(test.join(f))
                    .is_ok_and(|text| text.contains("WebKitGtk::start("))
            })
        })
        .filter_map(|test| test.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

/// THE GUARD: a layout test opens a WebKitGTK window for its webkit run, or its entry says why it
/// has none. Its control is in the same test: a reason taken away, and one given to a test that
/// has the run, each fail by name.
#[test]
fn every_layout_test_has_a_webkit_run_or_says_why() {
    let (_, mut all) = load(&crate::Harness::base().repo).unwrap();
    let opens = webkit_openers();
    assert_eq!(webkit_faults(&all, &opens), Vec::<String>::new());
    for e in &mut all {
        match e.name.as_str() {
            "E90_tree_drag" => e.chrome_only = None,
            "E88_terminal_renderer" => e.chrome_only = Some("r".into()),
            _ => {}
        }
    }
    let mut got = webkit_faults(&all, &opens);
    got.sort();
    assert_eq!(
        got,
        [
            "E88_terminal_renderer: it opens a WebKitGTK window, and `chrome_only` says it has no webkit run",
            "E90_tree_drag: a layout test with no webkit run and no `chrome_only` reason",
        ]
    );
}

#[test]
fn a_chrome_only_test_is_not_in_the_webkit_run_and_says_why() {
    let tests = map(json!({
        "E1_a": {"tag": "layout", "reason": "r", "guards": "#1", "chrome_only": "it drags"},
        "E2_b": {"tag": "layout", "reason": "r", "guards": "#1"},
    }));
    let (all, bad) = entries(&tests);
    assert!(bad.is_empty(), "{bad:?}");
    let c = cfg();
    assert_eq!(runs_of(&c, &all, "E1_a").unwrap(), [Run::Wide, Run::Narrow]);
    assert_eq!(in_run(&all, &c, Run::Narrow), ["E1_a", "E2_b"]);
    assert_eq!(in_run(&all, &c, Run::Webkit), ["E2_b"]);
    assert_eq!(
        no_webkit(&all, "E1_a").as_deref(),
        Some("not here: it drags")
    );
    assert_eq!(no_webkit(&all, "E2_b"), None);
    // out of form: no words, or on a test whose tag has no webkit run
    let (_, bad) = entries(&map(json!({
        "E3_c": {"tag": "layout", "reason": "r", "guards": "#1", "chrome_only": " "},
        "E4_d": {"tag": "independent", "reason": "r", "guards": "#1", "chrome_only": "r"},
    })));
    assert_eq!(
        bad,
        [
            "E3_c: chrome_only gives no reason",
            "E4_d: chrome_only is for a layout test, an independent one has no webkit run",
        ]
    );
}

fn cfg() -> Config {
    config(include_str!("../../ui_registry.yaml")).unwrap()
}

#[test]
fn a_run_with_no_test_fails_the_guard() {
    let tests = map(json!({"E1_a": {"tag": "independent", "reason": "r", "guards": "none: old"}}));
    assert_eq!(
        check(&cfg(), &tests, &set(&["E1_a"])),
        [
            "the narrow run would contain no test",
            "the webkit run would contain no test"
        ]
    );
    let tests = map(json!({}));
    assert_eq!(check(&cfg(), &tests, &set(&[])).len(), 3);
}

#[test]
fn the_registry_config_gives_the_runs_of_each_tag() {
    let tests = map(json!({
        "E1_a": {"tag": "layout", "reason": "r", "guards": "#913"},
        "E2_b": {"tag": "independent", "reason": "r", "guards": "none: from the first suite"},
    }));
    let (all, bad) = entries(&tests);
    assert!(bad.is_empty(), "{bad:?}");
    let c = cfg();
    assert_eq!(in_run(&all, &c, Run::Wide), ["E1_a", "E2_b"]);
    assert_eq!(in_run(&all, &c, Run::Narrow), ["E1_a"]);
    assert_eq!(in_run(&all, &c, Run::Webkit), ["E1_a"]);
}

#[test]
fn each_run_takes_its_viewport_and_driver_from_the_config() {
    let c = cfg();
    assert_eq!(c.viewport(Run::Wide), (1400, 900));
    assert_eq!(c.viewport(Run::Narrow), (390, 844));
    assert!(
        c.viewport(Run::Narrow).0 < 768,
        "narrow forces col: under the 768 px breakpoint"
    );
    assert_eq!(c.driver(Run::Wide), Driver::Chrome);
    assert_eq!(c.driver(Run::Webkit), Driver::Webkitgtk);
}

#[test]
fn a_config_out_of_form_is_refused_by_name() {
    let good = serde_yaml::from_str::<Value>(include_str!("../../ui_registry.yaml")).unwrap();
    let with = |path: &[&str], v: Value| {
        let mut d = good.clone();
        let mut at = &mut d;
        for k in path {
            at = at.get_mut(*k).unwrap();
        }
        *at = v;
        Config::parse(&d).unwrap_err().to_string()
    };
    assert_eq!(
        with(&["runs", "narrow", "viewport"], json!([0, 844])),
        "runs.narrow: viewport is not [width, height]"
    );
    assert_eq!(
        with(&["runs", "webkit", "driver"], json!("firefox")),
        "runs.webkit: driver Some(\"firefox\") is neither chrome nor webkitgtk"
    );
    assert_eq!(
        with(&["tags", "layout"], json!(["wide", "tall"])),
        "tags.layout: \"tall\" is not a run"
    );
    let mut d = good.clone();
    d.as_object_mut()
        .unwrap()
        .get_mut("runs")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("tall".into(), json!({}));
    assert_eq!(
        Config::parse(&d).unwrap_err().to_string(),
        "runs: \"tall\" is not a run (wide, narrow, webkit)"
    );
}

#[test]
fn a_journey_step_carries_its_registry_name() {
    let (all, _) = entries(&map(
        json!({"E278_canvas_fit_start": {"tag": "layout", "reason": "r", "guards": "#905"}}),
    ));
    assert_eq!(
        step(&all, "E278_canvas_fit_start", "the first agent is shown").unwrap(),
        "E278_canvas_fit_start: the first agent is shown"
    );
    assert!(step(&all, "E1_nothing", "x")
        .unwrap_err()
        .to_string()
        .contains("does not have"));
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

#[test]
fn a_test_is_in_the_runs_its_tag_lists() {
    let (cfg, all) = load(&crate::Harness::base().repo).unwrap();
    assert_eq!(
        runs_of(&cfg, &all, "E281_chat_long_text_badge_gone").unwrap(),
        [Run::Wide, Run::Narrow, Run::Webkit]
    );
    assert_eq!(
        runs_of(&cfg, &all, "E283_scenario_kernel").unwrap(),
        [Run::Wide]
    );
    assert!(runs_of(&cfg, &all, "E1_nothing")
        .unwrap_err()
        .to_string()
        .contains("not in"));
}
