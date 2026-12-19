//! Static tests that the fixes of closed issues stay on main (#351 step 3).
//!
//! The files are read as text from the checkout: lockfiles, workflows, Cargo config and
//! docs. Each test names its issue; what the CI jobs do with the files is the jobs'.

use crate::repo_root;
use regex::Regex;
use std::path::Path;

fn read(rel: &str) -> String {
    let p = repo_root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn uncommented(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every file git tracks in the checkout, as a path relative to the root with `/`
/// separators (`git ls-files`): what a dev checkout holds and the repo does not (build
/// output, e2e run folders of many GB) is never read.
fn files() -> Vec<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo_root())
        .args(["ls-files", "-z"])
        .output()
        .expect("git ls-files");
    assert!(
        out.status.success(),
        "git ls-files: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut files: Vec<String> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .collect();
    files.sort();
    files
}

/// The `version`s a `Cargo.lock` pins for package `name`.
fn locked(lock: &str, name: &str) -> Vec<String> {
    let head = format!("name = \"{name}\"");
    let mut out = Vec::new();
    let mut lines = lock.lines();
    while let Some(l) = lines.next() {
        if l == head {
            let v = lines.next().unwrap_or_default();
            out.push(
                v.trim_start_matches("version = \"")
                    .trim_end_matches('"')
                    .to_string(),
            );
        }
    }
    out
}

fn version(v: &str) -> Vec<u64> {
    v.split('.')
        .map(|p| p.parse().unwrap_or_else(|_| panic!("version {v}")))
        .collect()
}

/// The floors of the scans below, each under today's count (1971 tracked files, 152 `.md`, 53
/// `src/tui/src/*.rs`, 4 lockfiles on 2026-12-14): a wrong root or a walk that reads nothing
/// fails at the floor instead of passing every absence (#928).
const MIN_FILES: usize = 1500;
const MIN_DOCS: usize = 120;
const MIN_TUI_SOURCES: usize = 40;
const MIN_LOCKFILES: usize = 4;

fn lockfiles() -> Vec<String> {
    let l: Vec<String> = files()
        .into_iter()
        .filter(|f| f == "Cargo.lock" || f.ends_with("/Cargo.lock"))
        .collect();
    assert!(
        l.iter().any(|f| f == "src/lib/rust/Cargo.lock"),
        "the kernel workspace lockfile is found: {l:?}"
    );
    let bad = below_floor(&[("lockfiles", l.len(), MIN_LOCKFILES)]);
    assert!(bad.is_empty(), "{bad:?}");
    l
}

/// Each `(what, count, floor)` of `counts` whose count is under its floor, as a sentence.
fn below_floor(counts: &[(&str, usize, usize)]) -> Vec<String> {
    counts
        .iter()
        .filter(|(_, n, min)| n < min)
        .map(|(what, n, min)| {
            format!("{n} {what}, fewer than {min}: a scan that reads nothing proves nothing")
        })
        .collect()
}

/// The floors of the scans over `all`, `(path, text)`: files, docs, tui sources.
fn text_floors(all: &[(String, String)]) -> Vec<String> {
    let docs = all.iter().filter(|(f, _)| f.ends_with(".md")).count();
    below_floor(&[
        ("files", all.len(), MIN_FILES),
        ("docs", docs, MIN_DOCS),
        ("tui sources", tui_sources(all).count(), MIN_TUI_SOURCES),
    ])
}

/// THE EMPTY-SCAN CONTROL of the floors above (#928): no files, no lockfiles, and one file under
/// each floor fail by name; a set at each floor passes.
#[test]
fn an_empty_scan_fails_the_floors() {
    assert_eq!(text_floors(&[]).len(), 3);
    assert!(text_floors(&[])[0].starts_with("0 files, fewer than 1500"));
    assert_eq!(below_floor(&[("lockfiles", 0, MIN_LOCKFILES)]).len(), 1);
    assert_eq!(
        below_floor(&[("lockfiles", MIN_LOCKFILES - 1, MIN_LOCKFILES)]).len(),
        1
    );
    assert!(below_floor(&[("lockfiles", MIN_LOCKFILES, MIN_LOCKFILES)]).is_empty());
    let mut full: Vec<(String, String)> = (0..MIN_FILES)
        .map(|i| (format!("f{i}.txt"), String::new()))
        .collect();
    full.extend((0..MIN_DOCS).map(|i| (format!("d{i}.md"), String::new())));
    full.extend((0..MIN_TUI_SOURCES).map(|i| (format!("src/tui/src/m{i}.rs"), String::new())));
    assert!(text_floors(&full).is_empty());
    full.truncate(MIN_FILES + MIN_DOCS);
    assert_eq!(
        text_floors(&full).len(),
        1,
        "one file kind under its floor is named alone"
    );
}

/// Every file of the checkout the scans read: `(path, text)`.
fn texts() -> Vec<(String, String)> {
    // a file that is not UTF-8 is kept, its text read lossy: the path scans still see it
    let all: Vec<(String, String)> = files()
        .into_iter()
        .map(|f| {
            let t = std::fs::read(repo_root().join(&f))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            (f, t)
        })
        .collect();
    let bad = text_floors(&all);
    assert!(bad.is_empty(), "{bad:?}");
    all
}

/// A planted file for the negative controls: `(path, text)`.
fn plant(path: &str, text: &str) -> (String, String) {
    (path.to_string(), text.to_string())
}

// ── #51: installers are built and verified unsigned, by hand ─────────────────

#[test]
fn installers_run_by_hand_and_read_only() {
    let w = read(".github/workflows/installers.yml");
    let on = &w[w.find("\non:\n").expect("on:")..w.find("\npermissions:\n").expect("permissions:")];
    assert!(on.contains("workflow_dispatch:"), "{on}");
    for t in [
        "push:",
        "pull_request",
        "schedule:",
        "release:",
        "workflow_call:",
    ] {
        assert!(
            !on.contains(t),
            "installers.yml starts only by hand, not on {t}"
        );
    }
    assert!(
        w.contains("\npermissions:\n  contents: read\n"),
        "the workflow reads the repo, never writes it"
    );
}

#[test]
fn installers_hold_no_signing_secret_and_write_no_release() {
    let w = uncommented(&read(".github/workflows/installers.yml"));
    assert!(
        !w.contains("secrets."),
        "no secret is read: signing is done by hand"
    );
    assert!(
        !re(r"(?m)^\s+environment:").is_match(&w),
        "no signing environment"
    );
    assert!(
        !re(r"gh release (upload|create|edit|delete)").is_match(&w),
        "the workflow never writes a Release"
    );
    assert!(
        !w.to_lowercase().contains("appimage"),
        "Linux ships a .deb, no AppImage"
    );
    assert!(
        w.contains("--no-sign"),
        "the bundler makes unsigned installers"
    );
}

#[test]
fn installers_check_mode_verifies_each_signature() {
    let w = read(".github/workflows/installers.yml");
    assert!(
        w.contains("Notarized Developer ID"),
        "macOS: notarized, by a Developer ID"
    );
    assert!(w.contains("codesign --verify"), "macOS: codesign verifies");
    assert!(
        w.contains("Get-AuthenticodeSignature"),
        "Windows: Authenticode"
    );
    assert!(
        w.contains("gpg --batch --status-fd 1 --verify"),
        "Linux: GPG signature"
    );
}

// ── #66: no lockfile pins the yanked yoke-derive 0.8.3 ───────────────────────

/// The lockfiles of `locks` (`(path, text)`) that pin yoke-derive 0.8.3.
fn yanked_yoke(locks: &[(String, String)]) -> Vec<String> {
    locks
        .iter()
        .filter(|(_, t)| locked(t, "yoke-derive").iter().any(|v| v == "0.8.3"))
        .map(|(f, _)| f.clone())
        .collect()
}

#[test]
fn no_lockfile_pins_the_yanked_yoke_derive() {
    let locks: Vec<(String, String)> = lockfiles()
        .into_iter()
        .map(|f| (read(&f), f))
        .map(|(t, f)| (f, t))
        .collect();
    assert!(
        yanked_yoke(&locks).is_empty(),
        "{:?} pin yoke-derive 0.8.3 (yanked)",
        yanked_yoke(&locks)
    );
    let seen: usize = locks
        .iter()
        .map(|(_, t)| locked(t, "yoke-derive").len())
        .sum();
    let bad = below_floor(&[("yoke-derive pins", seen, 1)]);
    assert!(bad.is_empty(), "{bad:?}");
}

/// THE NEGATIVE CONTROL of `no_lockfile_pins_the_yanked_yoke_derive` (#928): a planted lockfile
/// that pins 0.8.3 is named, one that pins 0.8.4 is not.
#[test]
fn a_planted_yanked_yoke_derive_is_named() {
    let bad = plant(
        "Cargo.lock",
        "[[package]]\nname = \"yoke-derive\"\nversion = \"0.8.3\"\n",
    );
    let good = plant(
        "other/Cargo.lock",
        "[[package]]\nname = \"yoke-derive\"\nversion = \"0.8.4\"\n",
    );
    assert_eq!(yanked_yoke(&[bad, good]), ["Cargo.lock"]);
}

// ── #280: webpki-roots without the emSign root, and the CI check ─────────────

/// Each `path: version` of a webpki-roots in `locks` older than 1.0.10.
fn old_webpki(locks: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (f, t) in locks {
        for v in locked(t, "webpki-roots") {
            if version(&v) < version("1.0.10") {
                out.push(format!("{f}: {v}"));
            }
        }
    }
    out
}

#[test]
fn every_lockfile_pins_webpki_roots_at_least_1_0_10() {
    let locks: Vec<(String, String)> = lockfiles()
        .into_iter()
        .map(|f| (f.clone(), read(&f)))
        .collect();
    let seen: usize = locks
        .iter()
        .map(|(_, t)| locked(t, "webpki-roots").len())
        .sum();
    let bad = below_floor(&[("webpki-roots pins", seen, MIN_LOCKFILES)]);
    assert!(bad.is_empty(), "{bad:?}");
    let old = old_webpki(&locks);
    assert!(
        old.is_empty(),
        "webpki-roots trusts the emSign ECC Root CA - G3: {old:?}"
    );
}

/// THE NEGATIVE CONTROL of `every_lockfile_pins_webpki_roots_at_least_1_0_10` (#928).
#[test]
fn a_planted_old_webpki_roots_is_named() {
    let bad = plant(
        "Cargo.lock",
        "[[package]]\nname = \"webpki-roots\"\nversion = \"1.0.9\"\n",
    );
    let good = plant(
        "b/Cargo.lock",
        "[[package]]\nname = \"webpki-roots\"\nversion = \"1.0.10\"\n",
    );
    assert_eq!(old_webpki(&[bad, good]), ["Cargo.lock: 1.0.9"]);
}

#[test]
fn the_rust_kernel_job_runs_the_trust_roots_check() {
    let w = uncommented(&read(".github/workflows/build.yml"));
    assert!(w.contains("run: sh scripts/check-trust-roots.sh"));
    let s = read("scripts/check-trust-roots.sh");
    assert!(s.contains("check \"$f\" webpki-roots 1.0.10"), "{s}");
    assert!(s.contains("check \"$f\" certifi 2026.10.19"), "{s}");
}

// ── #402: cleanup steps are optional and off by default ──────────────────────

/// The `cleanup:` input block of a workflow: the lines after its head, up to the next key at
/// the same indent.
fn cleanup_input(w: &str) -> String {
    let at = w.find("\n      cleanup:\n").expect("a cleanup input");
    w[at + 1..]
        .lines()
        .skip(1)
        .take_while(|l| l.starts_with("        "))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_cleanup_input_is_a_boolean_off_by_default() {
    for f in [
        "ci.yml",
        "build.yml",
        "installers.yml",
        "release.yml",
        "publish-container.yml",
    ] {
        let b = cleanup_input(&read(&format!(".github/workflows/{f}")));
        assert!(b.contains("type: boolean"), "{f}: {b}");
        assert!(b.contains("default: false"), "{f}: {b}");
    }
}

#[test]
fn ci_passes_cleanup_to_every_build_call() {
    let w = uncommented(&read(".github/workflows/ci.yml"));
    let calls = re(r"uses: \./\.github/workflows/build\.yml")
        .find_iter(&w)
        .count();
    let passes = w.matches("cleanup: ${{ inputs.cleanup }}").count();
    assert!(calls > 0, "ci.yml calls build.yml");
    assert_eq!(calls, passes, "every build.yml call gets ci.yml's cleanup");
}

#[test]
fn rust_cache_saves_only_on_cleanup_or_main() {
    for f in ["ci.yml", "build.yml", "installers.yml"] {
        let w = uncommented(&read(&format!(".github/workflows/{f}")));
        let uses = w.matches("uses: Swatinem/rust-cache@").count();
        let gated = w
            .matches("save-if: ${{ inputs.cleanup || github.ref == 'refs/heads/main' }}")
            .count();
        assert!(uses > 0, "{f} uses rust-cache");
        assert_eq!(
            uses, gated,
            "{f}: each rust-cache step saves only with cleanup, or on main"
        );
        assert!(!w.contains("prune-cache: true"), "{f}");
    }
}

#[test]
fn the_image_removal_runs_only_on_cleanup() {
    let w = uncommented(&read(".github/workflows/publish-container.yml"));
    assert!(w.contains("CLEANUP: ${{ inputs.cleanup }}"));
    for l in w.lines().filter(|l| l.contains("docker rmi")) {
        assert!(l.contains(r#"[ "$CLEANUP" != true ] ||"#), "{l}");
    }
}

// ── #471: the roles and task registries left fantastic ───────────────────────

/// The files of `all` that name a registry moved to the team repo, by path or by text. The
/// history (CHANGELOG.md) and the coverage map (docs/coverage.md) name them on purpose.
fn moved_registry_hits(all: &[(String, String)]) -> Vec<String> {
    let names = re(r"(?i)agentic[-_]resources|task[-_]registry");
    all.iter()
        .filter(|(f, _)| f != "CHANGELOG.md" && f != "docs/coverage.md")
        .filter(|(f, t)| names.is_match(f) || names.is_match(t))
        .map(|(f, _)| f.clone())
        .collect()
}

#[test]
fn the_moved_registries_are_named_nowhere() {
    let hits = moved_registry_hits(&texts());
    assert!(
        hits.is_empty(),
        "files still name a registry moved to the team repo: {hits:?}"
    );
}

/// THE NEGATIVE CONTROL of `the_moved_registries_are_named_nowhere` (#928): a planted file whose
/// text names one, and one whose path does, are named; the two files that may are not.
#[test]
fn a_planted_moved_registry_is_named() {
    let mut all = texts();
    // the names are built in two pieces so that this file does not name them itself
    let (task, res) = (
        concat!("task", "_registry"),
        concat!("docs/agentic", "-resources.txt"),
    );
    all.extend([
        plant("src/x.rs", &format!("// the {task}\n")),
        plant(res, ""),
        plant("CHANGELOG.md", task),
    ]);
    assert_eq!(moved_registry_hits(&all), ["src/x.rs", res]);
}

// ── #661: dependency versions wait 14 days ───────────────────────────────────

#[test]
fn cargo_waits_14_days_for_a_new_dependency_version() {
    let c = read("src/.cargo/config.toml");
    let reg = &c[c.find("[registry]").expect("[registry]")..];
    assert!(
        re(r#"(?m)^global-min-publish-age = "14 days"$"#).is_match(reg),
        "{c}"
    );
}

// ── #834, #835: no doc describes a Python runtime ────────────────────────────

/// Each `path:line: text` of a doc in `all` that describes a Python runtime. The history
/// (CHANGELOG.md) and the coverage map (docs/coverage.md) quote old titles.
fn python_doc_hits(all: &[(String, String)]) -> Vec<String> {
    let python = re(
        r"(?i)uv sync|uv run|pyproject|setup-uv|python (reference )?kernel|python runtime|python parity|python and rust|both runtimes|(four|4) runtimes",
    );
    let mut hits = Vec::new();
    for (f, text) in all
        .iter()
        .filter(|(f, _)| f.ends_with(".md") && f != "CHANGELOG.md" && f != "docs/coverage.md")
    {
        for (i, l) in text.lines().enumerate() {
            if python.is_match(l) {
                hits.push(format!("{f}:{}: {l}", i + 1));
            }
        }
    }
    hits
}

#[test]
fn no_doc_describes_a_python_kernel_or_its_setup() {
    let hits = python_doc_hits(&texts());
    assert!(hits.is_empty(), "{hits:#?}");
}

/// THE NEGATIVE CONTROL of `no_doc_describes_a_python_kernel_or_its_setup` (#928).
#[test]
fn a_planted_python_doc_line_is_named() {
    let mut all = texts();
    all.extend([
        plant("docs/x.md", "fine\nrun `uv sync` first\n"),
        plant("docs/x.txt", "uv sync\n"),
        plant("CHANGELOG.md", "uv sync\n"),
    ]);
    assert_eq!(python_doc_hits(&all), ["docs/x.md:2: run `uv sync` first"]);
}

#[test]
fn the_readme_names_the_rust_host_as_the_one_kernel() {
    let r = read("README.md");
    let at = r.find("\n## Runtime\n").expect("README ## Runtime");
    let section = &r[at..][..r[at + 1..]
        .find("\n## ")
        .map(|i| i + 1)
        .unwrap_or(r.len() - at)];
    assert!(section.contains("is the one kernel"), "{section}");
}

// ── #919: the removed leftovers stay gone ────────────────────────────────────

const REMOVED_LEFTOVERS: [&str; 8] = [
    "src/tui/src/kern/setup_agent.rs",
    "src/tui/src/kern/setup_agent",
    "contract/requirements.yaml",
    "docs/io_bridge_blueprint.md",
    "docs/io_core_spec.md",
    "docs/io_bridge_spec.md",
    "docs/canvas_spec.md",
    "src/lib/rust/crates/fantastic-bundle/src/pyset.rs",
];

/// The paths of `rels` that exist under `root`.
fn back(root: &Path, rels: &[&str]) -> Vec<String> {
    rels.iter()
        .filter(|r| root.join(r).exists())
        .map(|r| r.to_string())
        .collect()
}

#[test]
fn the_removed_leftover_files_stay_gone() {
    assert!(
        repo_root().join("src/tui/src").is_dir(),
        "the root is the checkout: the neighbours of the removed files are there"
    );
    assert_eq!(back(&repo_root(), &REMOVED_LEFTOVERS), Vec::<String>::new());
}

/// THE NEGATIVE CONTROL of `the_removed_leftover_files_stay_gone` (#928): a root that holds two
/// of the removed paths is named for them, a file and a folder alike.
#[test]
fn a_planted_leftover_is_named() {
    let root = std::env::temp_dir().join(format!("leftover-{}", std::process::id()));
    std::fs::create_dir_all(root.join("src/tui/src/kern/setup_agent")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/canvas_spec.md"), "x").unwrap();
    assert_eq!(
        back(&root, &REMOVED_LEFTOVERS),
        ["src/tui/src/kern/setup_agent", "docs/canvas_spec.md"]
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The files of `all` that name the removed Python emulation, or the two-sided gate in a doc or
/// page. `py_repr_value` is the quoting function's name now; a bare `py_repr` is the old one.
fn removed_emulation_hits(all: &[(String, String)]) -> Vec<String> {
    let gone = re(r"\bpy_set_order\b|\bpy_isdigit\b|\bpy_isdecimal\b|\bpy_repr\b|design/sync\.py");
    let gate = re(r"\bcan_call\b|\bcallable_by\b");
    let mut hits = Vec::new();
    for (f, text) in all.iter().filter(|(f, _)| {
        f != "CHANGELOG.md" && f != "docs/coverage.md" && f != "e2e/src/ci/closed_issues.rs"
    }) {
        if gone.is_match(text) {
            hits.push(f.clone());
        }
        // The two-sided gate is gone from docs and pages; Rust tests still feed old records.
        let page = [".md", ".js", ".ts", ".yaml"]
            .iter()
            .any(|x| f.ends_with(x));
        if page && gate.is_match(text) {
            hits.push(f.clone());
        }
    }
    hits
}

#[test]
fn the_removed_python_emulation_and_gate_are_named_nowhere() {
    let hits = removed_emulation_hits(&texts());
    assert!(hits.is_empty(), "{hits:?}");
}

/// THE NEGATIVE CONTROL of `the_removed_python_emulation_and_gate_are_named_nowhere` (#928): each
/// kind of plant is named; the gate in a `.rs` file, and `py_repr_value`, are not.
#[test]
fn a_planted_emulation_or_gate_is_named() {
    let mut all = texts();
    all.extend([
        plant("src/a.rs", "fn py_repr(x: &str) {}\n"),
        plant("docs/b.md", "the can_call line\n"),
        plant("src/c.rs", "let can_call = 1;\n"),
        plant("src/d.rs", "fn py_repr_value() {}\n"),
    ]);
    assert_eq!(removed_emulation_hits(&all), ["src/a.rs", "docs/b.md"]);
}

#[test]
fn the_cli_has_no_embedded_feature() {
    let c = read("src/lib/rust/crates/fantastic-cli/Cargo.toml");
    let feats = &c[c.find("\n[features]\n").expect("[features]")..];
    assert!(!re(r"(?m)^embedded\s*=").is_match(feats), "{feats}");
}

/// The `src/tui/src` sources of `all` that allow dead code wholesale.
fn dead_code_hits(all: &[(String, String)]) -> Vec<String> {
    tui_sources(all)
        .filter(|(_, t)| t.contains("#![allow(dead_code)]"))
        .map(|(f, _)| f.clone())
        .collect()
}

fn tui_sources(all: &[(String, String)]) -> impl Iterator<Item = &(String, String)> {
    all.iter()
        .filter(|(f, _)| f.starts_with("src/tui/src/") && f.ends_with(".rs"))
}

#[test]
fn no_tui_module_allows_dead_code_wholesale() {
    let hits = dead_code_hits(&texts());
    assert!(hits.is_empty(), "{hits:?}");
}

/// THE NEGATIVE CONTROL of `no_tui_module_allows_dead_code_wholesale` (#928): a planted module
/// is named; the same line outside `src/tui/src` is not.
#[test]
fn a_planted_wholesale_dead_code_allow_is_named() {
    let mut all = texts();
    all.extend([
        plant("src/tui/src/planted.rs", "#![allow(dead_code)]\n"),
        plant("src/other/planted.rs", "#![allow(dead_code)]\n"),
    ]);
    assert_eq!(dead_code_hits(&all), ["src/tui/src/planted.rs"]);
}

#[test]
fn the_kernel_test_support_is_behind_test_or_its_feature() {
    let lib = read("src/lib/rust/crates/fantastic-kernel/src/lib.rs");
    let at = lib.find("pub mod test_support;").expect("test_support");
    let above: Vec<&str> = lib[..at].lines().rev().take(3).collect();
    assert!(
        above.contains(&r#"#[cfg(any(test, feature = "test-support"))]"#),
        "{above:?}"
    );
}
