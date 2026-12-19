//! `fantastic-e2e` — THE LAUNCHER, and every Rust probe compiled in.
//!
//!     cargo run --manifest-path e2e/Cargo.toml --locked -- --no-model --group kernel --lanes 999
//!
//! `fantastic-e2e probe <test dir>` (in [`fantastic_e2e::runner::entry`]) runs ONE probe in this process (what the
//! launcher spawns per test, in its own process group, its output the test's log).
//! `fantastic-e2e build --out <dir> [--profile p] [--target t]` writes the prebuilt artifacts a run takes from `E2E_ARTIFACTS=<dir>`.
//! `fantastic-e2e gym …` is the Exercism benchmark (`gym --help` for the flags).
//! `fantastic-e2e app-e2e --app <fantastic-app>` and `app-smoke --root <dir> -- <cmd>` are the desktop app's CI drivers.
//! `fantastic-e2e container-check`, `boot-check`, `e2e-system` drive a built image (container, QEMU) from outside;
//! `gen-head` prints the container's head page (see `ci/mod.rs`).

mod registry {
    include!(concat!(env!("OUT_DIR"), "/probes.rs"));
}

fn main() {
    // THIS binary runs base's own tree: its repo, its three test roots, the packaged kernel
    // (nothing is read until a subcommand reads it).
    fantastic_e2e::init(fantastic_e2e::Harness::base()).expect("the harness, set first");
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("build") => std::process::exit(fantastic_e2e::build_out::main(&argv[1..])),
        Some("gym") => std::process::exit(fantastic_e2e::gym::main(&argv[1..])),
        Some("app-e2e") => std::process::exit(fantastic_e2e::app::e2e::main(&argv[1..])),
        Some("app-smoke") => std::process::exit(fantastic_e2e::app::smoke::main(&argv[1..])),
        Some("container-check") => {
            std::process::exit(fantastic_e2e::ci::container::main(&argv[1..]))
        }
        Some("flatpak-sources") => std::process::exit(fantastic_e2e::ci::flatpak::main(&argv[1..])),
        Some("gen-head") => std::process::exit(fantastic_e2e::ci::head::main(&argv[1..])),
        #[cfg(unix)]
        Some("boot-check") => std::process::exit(fantastic_e2e::ci::boot::main(&argv[1..])),
        #[cfg(unix)]
        Some("e2e-system") => std::process::exit(fantastic_e2e::ci::system::main(&argv[1..])),
        _ => {}
    }
    std::process::exit(fantastic_e2e::runner::entry(&argv, registry::PROBES));
}

#[cfg(test)]
mod tests {
    use super::registry::PROBES;
    use fantastic_e2e::probe::Probe;
    use fantastic_e2e::runner::{check_registry, check_rosters};
    use fantastic_e2e::suite::{check_muted, load, TestCase};

    /// The fewest test cells and compiled-in probes the registry guard reads (161 probes and as
    /// many test dirs on 2026-12-11): a wrong root or a symlink that reads none fails here (#928).
    const MIN_TESTS: usize = 150;
    const MIN_PROBES: usize = 150;
    /// The fewest tests whose `kernel.yaml` the roster check compares with a probe (5 on
    /// 2026-12-14): a check that finds no `kernel.yaml` passes every roster (#928).
    const MIN_ROSTERED: usize = 4;

    /// Why the roster check compared too few `kernel.yaml` files of `all`, or `None`.
    fn roster_floor(all: &[TestCase]) -> Option<String> {
        let n = all
            .iter()
            .filter(|t| {
                t.dir.join("kernel.yaml").is_file() && PROBES.iter().any(|(rel, _)| *rel == t.rel)
            })
            .count();
        (n < MIN_ROSTERED).then(|| format!("the roster check compared {n} kernel.yaml files, fewer than {MIN_ROSTERED}: a scan that reads nothing proves nothing"))
    }

    /// THE EMPTY-SCAN CONTROL of the roster floor (#928): no test cells, and the cells with no
    /// `kernel.yaml`, fail it.
    #[test]
    fn an_empty_roster_scan_fails_the_floor() {
        assert!(roster_floor(&[]).is_some_and(|m| m.contains("compared 0 kernel.yaml files")));
        let mut bare = suite()[0].clone();
        bare.dir = std::env::temp_dir();
        assert!(roster_floor(&vec![bare; 10]).is_some());
    }

    fn suite() -> Vec<TestCase> {
        let h = fantastic_e2e::Harness::base();
        load(&h.repo, &h.test_roots).unwrap()
    }

    /// The tree as checked in: every `runner: probe.rs` test has its probe, each
    /// probe plays its own `test.yaml` id.
    #[test]
    fn the_checked_in_registry_matches_the_suite() {
        let all = suite();
        assert!(all.len() >= MIN_TESTS, "the guard read {} test cells, fewer than {MIN_TESTS}: a scan that reads nothing proves nothing", all.len());
        assert!(
            PROBES.len() >= MIN_PROBES,
            "{} probes are compiled in, fewer than {MIN_PROBES}",
            PROBES.len()
        );
        assert_eq!(roster_floor(&all), None);
        assert_eq!(check_registry(&all, PROBES), Vec::<String>::new());
        assert!(check_muted(&all).is_empty());
        assert!(check_rosters(&all, PROBES).is_empty());
    }

    /// THE NEGATIVE CONTROL of `the_checked_in_registry_matches_the_suite` (#928): the real suite
    /// and registry, each with one planted violation of each kind, fail the guard, and each
    /// refusal names its plant. The suite and registry plants are in memory; the roster plant is a
    /// copy of a real `kernel.yaml` in a temp dir, removed at the end. Nothing in the tree changes.
    #[test]
    fn planted_registry_violations_fail_the_guard_by_name() {
        let all = suite();
        let base = all[0].clone();

        // a test dir that declares `runner: probe.rs` with no probe compiled in
        let mut no_probe = base.clone();
        no_probe.rel = "e2e/tests/planted/P1_no_probe".into();
        // a probe that plays another id than its dir's `test.yaml`
        let mut wrong_id = base.clone();
        wrong_id.id = "planted_id".into();
        let mut cells = all.clone();
        cells.extend([no_probe, wrong_id]);
        // a probe compiled in for a dir that declares no `runner: probe.rs`
        let mut reg: Vec<(&'static str, &'static Probe)> = PROBES.to_vec();
        reg.push(("e2e/tests/planted/P2_orphan", PROBES[0].1));
        assert_eq!(
            check_registry(&cells, &reg),
            vec![
                format!("{}: probe.rs plays id {:?}, test.yaml declares \"planted_id\"", base.rel, base.id.split(':').next().unwrap()),
                "e2e/tests/planted/P1_no_probe: test.yaml declares runner: probe.rs, but no probe.rs is compiled in".to_string(),
                "e2e/tests/planted/P2_orphan: probe.rs, but its test.yaml does not declare runner: probe.rs".to_string(),
            ]
        );

        // a `muted:` that names no issue
        let mut mute = base.clone();
        mute.doc.insert(
            "muted".into(),
            serde_json::json!("waits for nothing in particular"),
        );
        assert_eq!(
            check_muted(&[mute.clone()]),
            vec![format!("{}/{}: muted: \"waits for nothing in particular\" is not '#<issue>: <one-line reason>'", mute.group, mute.id)]
        );

        // a `kernel.yaml` that lost the last agent its probe declares
        let rostered = all
            .iter()
            .find(|t| {
                t.dir.join("kernel.yaml").is_file()
                    && PROBES
                        .iter()
                        .any(|(rel, p)| *rel == t.rel && !p.roster.is_empty())
            })
            .expect("a real test with a kernel.yaml and a probe roster");
        let n = PROBES
            .iter()
            .find(|(rel, _)| *rel == rostered.rel)
            .unwrap()
            .1
            .roster
            .len();
        let text = std::fs::read_to_string(rostered.dir.join("kernel.yaml")).unwrap();
        let mut doc: serde_json::Value = serde_yaml::from_str(&text).unwrap();
        doc["roster"].as_array_mut().expect("a roster list").pop();
        let tmp = fantastic_e2e::oslayer::mkdtemp("e2e-unit-planted-roster-").unwrap();
        std::fs::write(
            tmp.join("kernel.yaml"),
            serde_yaml::to_string(&doc).unwrap(),
        )
        .unwrap();
        let mut planted = rostered.clone();
        planted.dir = tmp.clone();
        let got = check_rosters(&[planted], PROBES);
        std::fs::remove_dir_all(&tmp).unwrap();
        assert_eq!(
            got,
            vec![format!(
                "{}/{}: kernel.yaml declares {} agents, probe.rs declares {n}",
                rostered.group,
                rostered.id,
                n - 1
            )]
        );
    }
}
