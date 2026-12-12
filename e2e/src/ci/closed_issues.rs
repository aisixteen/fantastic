//! Static tests that the fixes of closed issues stay on main (#351 step 3).
//!
//! The files are read as text from the checkout: lockfiles, workflows, Cargo config and
//! docs. Each test names its issue; what the CI jobs do with the files is the jobs'.

use crate::repo_root;
use regex::Regex;
use std::path::{Path, PathBuf};

fn read(rel: &str) -> String {
    let p = repo_root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn uncommented(text: &str) -> String {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n")
}

/// Every file under the checkout, as a path relative to the root with `/` separators.
/// Skips `.git`, hidden folders other than `.github`, and build output (`target`, `dist`,
/// `node_modules`), which a dev checkout holds and the repo does not.
fn files() -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if (name.starts_with('.') && name != ".github") || ["target", "dist", "node_modules"].contains(&name.as_str()) {
                    continue;
                }
                walk(root, &path, out);
            } else if ft.is_file() {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.push(rel);
            }
        }
    }
    let root = repo_root();
    let mut out = Vec::new();
    walk(&root, &root, &mut out);
    out.sort();
    out
}

/// The `version`s a `Cargo.lock` pins for package `name`.
fn locked(lock: &str, name: &str) -> Vec<String> {
    let head = format!("name = \"{name}\"");
    let mut out = Vec::new();
    let mut lines = lock.lines();
    while let Some(l) = lines.next() {
        if l == head {
            let v = lines.next().unwrap_or_default();
            out.push(v.trim_start_matches("version = \"").trim_end_matches('"').to_string());
        }
    }
    out
}

fn version(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or_else(|_| panic!("version {v}"))).collect()
}

fn lockfiles() -> Vec<String> {
    let l: Vec<String> = files().into_iter().filter(|f| f == "Cargo.lock" || f.ends_with("/Cargo.lock")).collect();
    assert!(l.iter().any(|f| f == "src/lib/rust/Cargo.lock"), "the kernel workspace lockfile is found: {l:?}");
    l
}

// ── #51: installers are built and verified unsigned, by hand ─────────────────

#[test]
fn installers_run_by_hand_and_read_only() {
    let w = read(".github/workflows/installers.yml");
    let on = &w[w.find("\non:\n").expect("on:")..w.find("\npermissions:\n").expect("permissions:")];
    assert!(on.contains("workflow_dispatch:"), "{on}");
    for t in ["push:", "pull_request", "schedule:", "release:", "workflow_call:"] {
        assert!(!on.contains(t), "installers.yml starts only by hand, not on {t}");
    }
    assert!(w.contains("\npermissions:\n  contents: read\n"), "the workflow reads the repo, never writes it");
}

#[test]
fn installers_hold_no_signing_secret_and_write_no_release() {
    let w = uncommented(&read(".github/workflows/installers.yml"));
    assert!(!w.contains("secrets."), "no secret is read: signing is done by hand");
    assert!(!re(r"(?m)^\s+environment:").is_match(&w), "no signing environment");
    assert!(!re(r"gh release (upload|create|edit|delete)").is_match(&w), "the workflow never writes a Release");
    assert!(!w.to_lowercase().contains("appimage"), "Linux ships a .deb, no AppImage");
    assert!(w.contains("--no-sign"), "the bundler makes unsigned installers");
}

#[test]
fn installers_check_mode_verifies_each_signature() {
    let w = read(".github/workflows/installers.yml");
    assert!(w.contains("Notarized Developer ID"), "macOS: notarized, by a Developer ID");
    assert!(w.contains("codesign --verify"), "macOS: codesign verifies");
    assert!(w.contains("Get-AuthenticodeSignature"), "Windows: Authenticode");
    assert!(w.contains("gpg --batch --status-fd 1 --verify"), "Linux: GPG signature");
}

// ── #66: no lockfile pins the yanked yoke-derive 0.8.3 ───────────────────────

#[test]
fn no_lockfile_pins_the_yanked_yoke_derive() {
    for f in lockfiles() {
        let v = locked(&read(&f), "yoke-derive");
        assert!(!v.iter().any(|v| v == "0.8.3"), "{f} pins yoke-derive 0.8.3 (yanked)");
    }
}

// ── #280: webpki-roots without the emSign root, and the CI check ─────────────

#[test]
fn every_lockfile_pins_webpki_roots_at_least_1_0_10() {
    let mut seen = 0;
    for f in lockfiles() {
        for v in locked(&read(&f), "webpki-roots") {
            seen += 1;
            assert!(version(&v) >= version("1.0.10"), "{f}: webpki-roots {v} trusts the emSign ECC Root CA - G3");
        }
    }
    assert!(seen > 0, "some lockfile pins webpki-roots");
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
    w[at + 1..].lines().skip(1).take_while(|l| l.starts_with("        ")).collect::<Vec<_>>().join("\n")
}

#[test]
fn every_cleanup_input_is_a_boolean_off_by_default() {
    for f in ["ci.yml", "build.yml", "installers.yml", "release.yml", "publish-container.yml"] {
        let b = cleanup_input(&read(&format!(".github/workflows/{f}")));
        assert!(b.contains("type: boolean"), "{f}: {b}");
        assert!(b.contains("default: false"), "{f}: {b}");
    }
}

#[test]
fn ci_passes_cleanup_to_every_build_call() {
    let w = uncommented(&read(".github/workflows/ci.yml"));
    let calls = re(r"uses: \./\.github/workflows/build\.yml").find_iter(&w).count();
    let passes = w.matches("cleanup: ${{ inputs.cleanup }}").count();
    assert!(calls > 0, "ci.yml calls build.yml");
    assert_eq!(calls, passes, "every build.yml call gets ci.yml's cleanup");
}

#[test]
fn rust_cache_saves_only_on_cleanup_or_main() {
    for f in ["ci.yml", "build.yml", "installers.yml"] {
        let w = uncommented(&read(&format!(".github/workflows/{f}")));
        let uses = w.matches("uses: Swatinem/rust-cache@").count();
        let gated = w.matches("save-if: ${{ inputs.cleanup || github.ref == 'refs/heads/main' }}").count();
        assert!(uses > 0, "{f} uses rust-cache");
        assert_eq!(uses, gated, "{f}: each rust-cache step saves only with cleanup, or on main");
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

#[test]
fn the_moved_registries_are_named_nowhere() {
    // The history (CHANGELOG.md) and the coverage map (docs/coverage.md) name them on purpose.
    let names = re(r"(?i)agentic[-_]resources|task[-_]registry");
    let mut hits = Vec::new();
    for f in files() {
        if f == "CHANGELOG.md" || f == "docs/coverage.md" {
            continue;
        }
        if names.is_match(&f) {
            hits.push(f.clone());
            continue;
        }
        let Ok(text) = std::fs::read_to_string(repo_root().join(&f)) else { continue };
        if names.is_match(&text) {
            hits.push(f);
        }
    }
    assert!(hits.is_empty(), "files still name a registry moved to the team repo: {hits:?}");
}

// ── #661: dependency versions wait 14 days ───────────────────────────────────

#[test]
fn cargo_waits_14_days_for_a_new_dependency_version() {
    let c = read("src/.cargo/config.toml");
    let reg = &c[c.find("[registry]").expect("[registry]")..];
    assert!(re(r#"(?m)^global-min-publish-age = "14 days"$"#).is_match(reg), "{c}");
}

// ── #834, #835: no doc describes a Python runtime ────────────────────────────

#[test]
fn no_doc_describes_a_python_kernel_or_its_setup() {
    // The history (CHANGELOG.md) and the coverage map (docs/coverage.md) quote old titles.
    let python = re(r"(?i)uv sync|uv run|pyproject|setup-uv|python (reference )?kernel|python runtime|python parity|python and rust|both runtimes|(four|4) runtimes");
    let mut hits = Vec::new();
    for f in files().into_iter().filter(|f| f.ends_with(".md")) {
        if f == "CHANGELOG.md" || f == "docs/coverage.md" {
            continue;
        }
        let text = read(&f);
        for (i, l) in text.lines().enumerate() {
            if python.is_match(l) {
                hits.push(format!("{f}:{}: {l}", i + 1));
            }
        }
    }
    assert!(hits.is_empty(), "{hits:#?}");
}

#[test]
fn the_readme_names_the_rust_host_as_the_one_kernel() {
    let r = read("README.md");
    let at = r.find("\n## Runtime\n").expect("README ## Runtime");
    let section = &r[at..][..r[at + 1..].find("\n## ").map(|i| i + 1).unwrap_or(r.len() - at)];
    assert!(section.contains("is the one kernel"), "{section}");
}

// ── #919: the removed leftovers stay gone ────────────────────────────────────

#[test]
fn the_removed_leftover_files_stay_gone() {
    for rel in [
        "src/tui/src/kern/setup_agent.rs",
        "src/tui/src/kern/setup_agent",
        "contract/requirements.yaml",
        "docs/io_bridge_blueprint.md",
        "docs/io_core_spec.md",
        "docs/io_bridge_spec.md",
        "docs/canvas_spec.md",
        "src/lib/rust/crates/fantastic-bundle/src/pyset.rs",
    ] {
        assert!(!repo_root().join(rel).exists(), "{rel} is back");
    }
}

/// A probe of an e2e test dir, under either test root (`e2e/tests`, `src/tui/e2e/tests`).
fn is_e2e_probe(f: &str) -> bool {
    (f.starts_with("e2e/tests/") || f.starts_with("src/tui/e2e/tests/")) && f.ends_with("/probe.rs")
}

#[test]
fn an_e2e_probe_is_a_probe_under_a_test_root() {
    assert!(is_e2e_probe("e2e/tests/kernel/E114_call_gate/probe.rs"));
    assert!(is_e2e_probe("src/tui/e2e/tests/canvas/E153_launcher_seed/probe.rs"));
    assert!(!is_e2e_probe("e2e/src/ci/closed_issues.rs"));
    assert!(!is_e2e_probe("src/lib/rust/crates/fantastic-kernel/src/probe.rs"));
}

#[test]
fn the_removed_python_emulation_and_gate_are_named_nowhere() {
    // `py_repr_value` is the quoting function's name now; a bare `py_repr` is the old one.
    let gone = re(r"\bpy_set_order\b|\bpy_isdigit\b|\bpy_isdecimal\b|\bpy_repr\b|design/sync\.py");
    let gate = re(r"\bcan_call\b|\bcallable_by\b");
    let mut hits = Vec::new();
    for f in files() {
        if f == "CHANGELOG.md" || f == "docs/coverage.md" || f == "e2e/src/ci/closed_issues.rs" {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(repo_root().join(&f)) else { continue };
        if gone.is_match(&text) {
            hits.push(f.clone());
        }
        // The two-sided gate is gone from docs and pages, and from every e2e probe (#759: the
        // e2e setups are on the `can` lines); the kernel's own Rust tests still feed old records.
        let page = [".md", ".js", ".ts", ".yaml"].iter().any(|x| f.ends_with(x));
        if (page || is_e2e_probe(&f)) && gate.is_match(&text) {
            hits.push(f);
        }
    }
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn the_cli_has_no_embedded_feature() {
    let c = read("src/lib/rust/crates/fantastic-cli/Cargo.toml");
    let feats = &c[c.find("\n[features]\n").expect("[features]")..];
    assert!(!re(r"(?m)^embedded\s*=").is_match(feats), "{feats}");
}

#[test]
fn no_tui_module_allows_dead_code_wholesale() {
    let dir: PathBuf = repo_root().join("src/tui/src");
    let mut hits = Vec::new();
    for f in files().into_iter().filter(|f| f.starts_with("src/tui/src/") && f.ends_with(".rs")) {
        if read(&f).contains("#![allow(dead_code)]") {
            hits.push(f);
        }
    }
    assert!(dir.is_dir());
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn the_kernel_test_support_is_behind_test_or_its_feature() {
    let lib = read("src/lib/rust/crates/fantastic-kernel/src/lib.rs");
    let at = lib.find("pub mod test_support;").expect("test_support");
    let above: Vec<&str> = lib[..at].lines().rev().take(3).collect();
    assert!(above.contains(&r#"#[cfg(any(test, feature = "test-support"))]"#), "{above:?}");
}
