//! Static tests of the CI files and the files the OS image ships.
//!
//! The workflows and unit files are read as text: what the CI jobs and `dpkg` do with
//! them is the jobs'; here: what the files say.

use crate::repo_root;
use regex::Regex;
use std::collections::HashMap;
use std::path::PathBuf;

fn read(rel: &str) -> String {
    let p = repo_root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

/// The text of one top-level job, up to the next job (or a comment at job level).
fn job(text: &str, name: &str) -> String {
    let head = format!("  {name}:\n");
    let start = text
        .find(&format!("\n{head}"))
        .map(|i| i + 1)
        .or_else(|| text.starts_with(&head).then_some(0))
        .unwrap_or_else(|| panic!("job {name} missing"));
    let job_line = re(r"^  [A-Za-z0-9_-]+:$");
    let mut body = String::new();
    for line in text[start + head.len()..].split_inclusive('\n') {
        let l = line.trim_end_matches('\n');
        if job_line.is_match(l) || l.starts_with("  #") {
            break;
        }
        body.push_str(line);
    }
    body
}

/// The text of one top-level job of a workflow, the lines `(    .*|blank|  #.*)` after its head.
fn ci_job(text: &str, name: &str) -> Option<String> {
    let head = format!("  {name}:\n");
    let start = if text.starts_with(&head) {
        0
    } else {
        text.find(&format!("\n{head}"))? + 1
    };
    let mut body = String::new();
    for line in text[start + head.len()..].split_inclusive('\n') {
        let l = line.trim_end_matches('\n');
        if l.starts_with("    ") || l.trim().is_empty() || l.starts_with("  #") {
            body.push_str(line);
        } else {
            break;
        }
    }
    Some(body)
}

fn uncommented(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The words of `words` that `text` holds. The text is the body of a job or file the test names;
/// an empty body fails here, so an absence is never proved over nothing (#928).
fn named<'a>(text: &str, words: &[&'a str]) -> Vec<&'a str> {
    assert!(
        !text.trim().is_empty(),
        "the scan reads an empty text: an absence over nothing proves nothing"
    );
    words.iter().copied().filter(|w| text.contains(w)).collect()
}

/// THE NEGATIVE CONTROL of every absence test of this file (#928): `named` finds each planted
/// word by name, finds none in a clean text, and refuses an empty one.
#[test]
fn a_planted_forbidden_word_is_named() {
    let planted = "steps:\n  - run: cargo test -- --ignored\n  - run: pip install x\n  - uses: actions/download-artifact@v4\n";
    assert_eq!(
        named(
            planted,
            &[
                "--ignored",
                "pip install",
                "download-artifact",
                "upload-artifact"
            ]
        ),
        ["--ignored", "pip install", "download-artifact"]
    );
    assert!(named(
        "steps:\n  - run: cargo test\n",
        &["--ignored", "pip install"]
    )
    .is_empty());
}

#[test]
#[should_panic(expected = "an absence over nothing proves nothing")]
fn an_empty_text_fails_the_absence_scan() {
    named("  \n", &["x"]);
}

// ── .github/workflows/kiosk.yml ──────────────────────────────────────────────

#[test]
fn both_kiosk_jobs_work_in_the_kiosk_folder() {
    let w = read(".github/workflows/kiosk.yml");
    for name in ["units", "system-agents"] {
        assert!(job(&w, name).contains("working-directory: kiosk"), "{name}");
    }
}

#[test]
fn the_fake_bus_holds_ignored() {
    let j = job(&read(".github/workflows/kiosk.yml"), "system-agents");
    assert!(j.contains("-- --ignored"));
    assert!(j.contains("runs-on: ubuntu-latest"));
}

#[test]
fn the_kiosk_units_do_not_run_the_ignored() {
    let j = job(&read(".github/workflows/kiosk.yml"), "units");
    assert_eq!(named(&j, &["--ignored"]), Vec::<&str>::new());
}

/// The kiosk's Cargo.lock is committed: every cargo call that resolves crates keeps to it.
#[test]
fn the_kiosk_workflow_builds_with_the_committed_locks() {
    let w = uncommented(&read(".github/workflows/kiosk.yml"));
    let calls: Vec<&str> = w
        .lines()
        .filter(|l| re(r"\bcargo (build|test|run) ").is_match(l))
        .collect();
    assert!(!calls.is_empty());
    for l in calls {
        assert!(l.contains("--locked"), "{l}");
    }
}

#[test]
fn the_kiosk_workflow_is_run_by_hand_only() {
    // CI is manual-only: the kiosk's workflow has no trigger but `workflow_dispatch`
    let w = read(".github/workflows/kiosk.yml");
    let on = w.split("\njobs:\n").next().unwrap();
    assert!(on.contains("\non:\n  workflow_dispatch:\n"), "{on}");
    let triggers: Vec<String> = ["push:", "pull_request:", "schedule:", "workflow_call:"]
        .iter()
        .map(|t| format!("  {t}"))
        .collect();
    let words: Vec<&str> = triggers.iter().map(String::as_str).collect();
    assert_eq!(named(on, &words), Vec::<&str>::new());
}

#[test]
fn the_session_package_and_the_image_are_jobs_of_the_kiosk() {
    let w = read(".github/workflows/kiosk.yml");
    let sp = job(&w, "session-package");
    assert!(
        sp.contains("cargo test --manifest-path e2e/Cargo.toml --locked --lib ci::"),
        "the OS checks' unit tests"
    );
    assert!(sp.contains("shellcheck"));
    let image = job(&w, "image");
    for step in [
        "kiosk/os/build/debs.sh",
        "kiosk/os/build/os.sh",
        "-- boot-check",
        "-- e2e-system",
    ] {
        assert!(image.contains(step), "{step}");
    }
}

#[test]
fn the_image_builds_the_base_deb_from_its_own_commit() {
    // not from the base's Release or a base workflow's artifacts (kiosk.yml, #502)
    let image = job(&read(".github/workflows/kiosk.yml"), "image");
    assert!(image.contains("sh scripts/build/deb.sh --target ${{ matrix.target }}"));
    assert_eq!(named(&image, &["download-artifact"]), Vec::<&str>::new());
}

// ── .github/workflows/build.yml: the units split ─────────────────────────────

#[test]
fn two_jobs_under_units() {
    let b = read(".github/workflows/build.yml");
    for name in ["cli", "desktop-app"] {
        assert!(job(&b, name).contains("if: inputs.units\n"), "{name}");
    }
}

/// #847: every Rust workspace of the repo stays formatted; the job of the units checks it.
#[test]
fn every_workspace_is_checked_for_its_format() {
    let j = job(&read(".github/workflows/build.yml"), "rust");
    let line = j
        .lines()
        .find(|l| l.contains("cargo fmt --all --check"))
        .expect("no step checks the format");
    for w in ["src/lib/rust", "src", "src/app", "e2e", "kiosk"] {
        assert!(line.split([' ', ';']).any(|p| p == w), "{w}: {line}");
    }
}

#[test]
fn the_desktop_app_holds_the_app_tests() {
    let j = job(&read(".github/workflows/build.yml"), "desktop-app");
    assert!(j.contains("working-directory: src/app"));
    assert!(j.contains("cargo test --locked --no-fail-fast"));
}

#[test]
fn the_cli_job_holds_neither() {
    let j = job(&read(".github/workflows/build.yml"), "cli");
    assert_eq!(named(&j, &["--ignored", "src/app"]), Vec::<&str>::new());
}

#[test]
fn no_job_runs_a_fake_bus() {
    let b = read(".github/workflows/build.yml");
    assert_eq!(named(&b, &["--ignored"]), Vec::<&str>::new());
}

#[test]
fn every_rust_cache_saves_on_main() {
    let b = read(".github/workflows/build.yml");
    let saves: Vec<&str> = b
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("save-if: "))
        .collect();
    assert!(!saves.is_empty());
    for s in saves {
        assert!(s.contains("refs/heads/main"), "{s}");
    }
}

#[test]
fn rust_cache_keys_differ_per_job() {
    let b = read(".github/workflows/build.yml");
    let key = |n: &str| {
        let j = job(&b, n);
        let c = re(r"key: (.*)")
            .captures(&j)
            .unwrap_or_else(|| panic!("{n} has a cache key"))[1]
            .to_string();
        c
    };
    assert_ne!(key("cli"), key("desktop-app"));
}

/// The one step of the job text `job` that holds `what`: from its `      - ` line to the next.
fn step(job: &str, what: &str) -> String {
    let mut steps: Vec<String> = Vec::new();
    for line in uncommented(job).lines() {
        if line.starts_with("      - ") {
            steps.push(String::new());
        }
        if let Some(s) = steps.last_mut() {
            s.push_str(line);
            s.push('\n');
        }
    }
    let mut with: Vec<String> = steps.into_iter().filter(|s| s.contains(what)).collect();
    assert_eq!(with.len(), 1, "one step with {what:?}");
    with.remove(0)
}

const ON_LINUX: &str = "runner.os == 'Linux'";
const NOT_ON_LINUX: &str = "runner.os != 'Linux'";

#[test]
fn the_e2e_job_installs_pytest_for_the_exercises() {
    // the coding exercises' suites run `python3 -m pytest`: the system's on Linux, whose
    // container sees /usr and no tool cache, pip's on macOS and Windows
    let e2e = job(&read(".github/workflows/build.yml"), "e2e");
    for what in ["actions/setup-python", "pip install --quiet pytest"] {
        let s = step(&e2e, what);
        assert!(s.contains(&format!("        if: {NOT_ON_LINUX}\n")), "{s}");
    }
    let apt = step(&e2e, "ffmpeg webkit2gtk-driver");
    let linux = apt
        .lines()
        .find(|l| l.trim_start().starts_with("Linux)"))
        .expect("the Linux packages");
    for package in ["python3-pytest", "podman"] {
        assert!(linux.contains(&format!(" {package} ")), "{linux}");
    }
    assert!(!apt.contains("        if:"), "on every OS: {apt}");
}

/// #837: on Linux the free suite runs in the container, on a program built before it; macOS and
/// Windows run the launcher itself. The same tests, the same variables.
#[test]
fn the_linux_e2e_runs_in_the_container() {
    let e2e = job(&read(".github/workflows/build.yml"), "e2e");
    let args = "--no-model --lanes ${{ matrix.lanes }} --shard ${{ matrix.shard }}/3\n";
    let inside = step(&e2e, "e2e/in-container.sh");
    let outside = step(&e2e, "cargo run --manifest-path e2e/Cargo.toml");
    assert!(inside.contains(ON_LINUX), "{inside}");
    assert!(outside.contains(NOT_ON_LINUX), "{outside}");
    assert!(
        inside.contains(&format!("e2e/in-container.sh {args}")),
        "{inside}"
    );
    assert!(outside.contains(&format!("-- {args}")), "{outside}");
    let built = inside
        .find("cargo build --manifest-path e2e/Cargo.toml --locked")
        .expect("the program is built");
    assert!(built < inside.find("e2e/in-container.sh").unwrap());

    // each variable of the step reaches the program: the script passes it on, by its name
    let script = uncommented(&read("e2e/in-container.sh"));
    let env = |s: &str| -> Vec<String> {
        re(r"(?m)^          ([A-Z][A-Z0-9_]*): ")
            .captures_iter(s)
            .map(|m| m[1].to_string())
            .collect()
    };
    let vars = env(&inside);
    assert!(vars.contains(&"E2E_ARTIFACTS".to_string()), "{vars:?}");
    assert_eq!(vars, env(&outside));
    for v in &vars {
        let passed = re(&format!(r"(?m)^(for v in |    ).*\b{v}\b"));
        assert!(passed.is_match(&script), "{v} is not passed on");
    }
}

/// A run in the container writes in `e2e/runs/container-<stamp>/`: a failed one's logs are
/// printed and kept from there, without the browser tests' project dirs and profiles.
#[test]
fn a_failed_container_runs_logs_are_found() {
    let e2e = job(&read(".github/workflows/build.yml"), "e2e");
    let script = read("e2e/in-container.sh");
    assert!(script.contains("\nrun=$E2E/runs/container-$stamp\n"));
    assert!(script.contains("--volume \"$run/e2e:$REPO/e2e/runs\""));
    let print = step(&e2e, "SUMMARY.txt");
    for summary in [
        "e2e/runs/*/SUMMARY.txt",
        "e2e/runs/container-*/e2e/*/SUMMARY.txt",
    ] {
        assert!(print.contains(summary), "{print}");
    }
    let keep = step(&e2e, "name: keep the run logs");
    // in this order: what comes later adds to, or takes from, what came before
    let mut at = 0;
    for path in [
        "            e2e/runs/\n",
        "            !e2e/runs/container-*/canvas/**\n",
        "            e2e/runs/container-*/canvas/**/*.log\n",
        "            src/tui/e2e/runs/**/*.log\n",
    ] {
        at += keep[at..]
            .find(path)
            .unwrap_or_else(|| panic!("{path:?} after the paths before it: {keep}"));
    }
}

// ── .github/workflows/ci.yml and publish-container.yml ───────────────────────

#[test]
fn publish_pushes_the_tested_digest() {
    let text = read(".github/workflows/publish-container.yml");
    // the publish job must not rebuild the image: no `container.sh --arch all`
    assert_eq!(
        named(&text, &["container.sh --arch all"]),
        Vec::<&str>::new(),
        "publish rebuilds the image"
    );
    // it takes the per-arch images the CI run's container job saved, and loads them
    assert!(text.contains("pattern: container-image-*"));
    assert!(text.contains("run-id: ${{ needs.guard.outputs.ci_run }}"));
    assert!(text.contains("docker load -i"));
    // the manifest is made from the pushed per-arch images, not built again
    assert!(text.contains("docker buildx imagetools create"));
}

#[test]
fn the_ci_container_job_saves_the_image_it_smoke_tested() {
    let ci = read(".github/workflows/ci.yml");
    assert!(ci.contains("name: container-image-${{ matrix.arch }}"));
    assert!(ci.contains("docker save"));
    let j = job(&ci, "container");
    assert!(
        j.contains("-- container-check --engine docker")
            && j.contains("-- container-check --engine podman")
    );
}

#[test]
fn the_containerfile_base_digest_matches_build_yml() {
    let build = read(".github/workflows/build.yml");
    let containerfile = read("container/server/Containerfile");
    let trixie = re(r"(?m)^\s*TRIXIE_SLIM:\s*(\S+)")
        .captures(&build)
        .expect("build.yml names TRIXIE_SLIM")[1]
        .to_string();
    let base = re(r"(?m)^FROM\s+(\S+)")
        .captures(&containerfile)
        .expect("Containerfile has a FROM")[1]
        .to_string();
    assert_eq!(base, trixie);
}

// ── packaging/flatpak and the manual flatpak job ─────────────────────────────

fn flatpak_dir() -> PathBuf {
    repo_root().join("packaging/flatpak")
}

fn app_id() -> String {
    let v: serde_json::Value = serde_json::from_str(&read("src/app/tauri.conf.json")).unwrap();
    v["identifier"].as_str().unwrap().to_string()
}

fn manifest_text() -> String {
    read(&format!("packaging/flatpak/{}.yml", app_id()))
}

fn scalar(text: &str, key: &str) -> Option<String> {
    let r = re(&format!(
        r#"(?m)^{}:\s*'?"?([^'"\n#]+?)'?"?\s*(#.*)?$"#,
        regex::escape(key)
    ));
    r.captures(text).map(|m| m[1].trim().to_string())
}

#[test]
fn the_app_id_matches_the_tauri_identifier() {
    let text = manifest_text();
    assert_eq!(scalar(&text, "app-id").as_deref(), Some(app_id().as_str()));
    let n = std::fs::read_dir(flatpak_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "yml"))
        .count();
    assert_eq!(n, 1, "one manifest");
}

#[test]
fn the_runtime_is_pinned_gnome() {
    let text = manifest_text();
    assert_eq!(
        scalar(&text, "runtime").as_deref(),
        Some("org.gnome.Platform")
    );
    assert_eq!(scalar(&text, "sdk").as_deref(), Some("org.gnome.Sdk"));
    let version = scalar(&text, "runtime-version").unwrap_or_default();
    assert!(
        re(r"^\d+$").is_match(&version),
        "a pinned runtime, never master or latest"
    );
    // the manifest quotes it: unquoted, YAML reads 48 as a number and flatpak-builder wants a string
    assert!(re(r#"(?m)^runtime-version:\s*['"]\d+['"]"#).is_match(&text));
}

#[test]
fn the_runtime_is_gnome_49_or_newer() {
    // tauri needs rustc >= 1.90; GNOME 48 (freedesktop 24.08) has rust-stable 1.89 (CI run 41219159229)
    let version: u32 = scalar(&manifest_text(), "runtime-version")
        .unwrap()
        .parse()
        .unwrap();
    assert!(version >= 49, "{version}");
}

#[test]
fn the_sandbox_is_marked_placeholder_and_wide() {
    let text = manifest_text();
    let (head, tail) = text
        .split_once("finish-args:")
        .expect("finish-args present");
    let tail_head = &head[head.len().saturating_sub(1200)..];
    assert!(
        re(r"(?i)placeholder").is_match(tail_head),
        "the comment above finish-args says it is a placeholder"
    );
    let args_block = tail.split("\nmodules:").next().unwrap();
    let args: Vec<String> = re(r"(?m)^\s+- (--\S+)")
        .captures_iter(args_block)
        .map(|m| m[1].to_string())
        .collect();
    for a in [
        "--share=network",
        "--filesystem=home",
        "--talk-name=org.freedesktop.Flatpak",
    ] {
        assert!(args.iter().any(|x| x == a), "{a}");
    }
}

fn sources(name: &str) -> Vec<String> {
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(flatpak_dir().join(name)).unwrap()).unwrap();
    v.as_array()
        .unwrap_or_else(|| panic!("{name} is a list"))
        .iter()
        .map(|s| s["dest"].as_str().unwrap_or("").to_string())
        .collect()
}

#[test]
fn the_build_is_offline() {
    let text = manifest_text();
    let code = uncommented(&text);
    // no module has the network: no --share=network in build-args
    assert_eq!(
        named(&code, &["build-args"]),
        Vec::<&str>::new(),
        "no module has build-args"
    );
    let cargo_build = re(r"\bcargo\b.*\bbuild\b");
    let cargo_lines: Vec<&str> = code.lines().filter(|l| cargo_build.is_match(l)).collect();
    assert!(
        !cargo_lines.is_empty(),
        "the CLI sidecar is built with cargo"
    );
    let app_lines = cargo_lines
        .iter()
        .filter(|l| l.contains("tauri/custom-protocol"))
        .count();
    assert_eq!(
        app_lines, 1,
        "the app is a plain cargo build with tauri/custom-protocol"
    );
    let offline_locked = re(r"--offline.*--locked|--locked.*--offline");
    for l in &cargo_lines {
        assert!(offline_locked.is_match(l), "{l}");
    }
    assert!(code.contains("CARGO_NET_OFFLINE"));
    for name in ["cargo-sources.json", "cargo-sources-cli.json"] {
        assert!(code.contains(&format!("- {name}")), "{name} is a source");
        assert!(!sources(name).is_empty());
    }
    // the vendored sources are the lockfiles' crates, both lockfiles
    let (cli, app) = (
        sources("cargo-sources-cli.json"),
        sources("cargo-sources.json"),
    );
    assert!(app.iter().any(|d| d.contains("tauri-2.12.1")));
    assert!(!cli.iter().any(|d| d.contains("tauri-2.12.1")));
}

#[test]
fn it_installs_both_binaries_desktop_icon_metainfo() {
    let code = uncommented(&manifest_text());
    let aid = app_id();
    let code_nl = format!("{code}\n");
    for want in [
        "/app/bin/fantastic-app".to_string(),
        "/app/bin/fantastic\n".to_string(),
        format!("{aid}.desktop"),
        format!("{aid}.png"),
        format!("{aid}.metainfo.xml"),
    ] {
        assert!(code_nl.contains(&want), "{want:?}");
    }
    for want in [
        "hicolor/128x128/apps",
        "share/applications",
        "share/metainfo",
        "command: fantastic-app",
    ] {
        assert!(code.contains(want), "{want}");
    }
    let desktop = read(&format!("packaging/flatpak/{aid}.desktop"));
    assert!(desktop.contains("Exec=fantastic-app"));
    assert!(desktop.contains(&format!("Icon={aid}")));
    let meta = read(&format!("packaging/flatpak/{aid}.metainfo.xml"));
    assert!(meta.contains(&format!("<id>{aid}</id>")));
    assert!(meta.contains(&format!(
        "<launchable type=\"desktop-id\">{aid}.desktop</launchable>"
    )));
    assert!(meta.contains("AGPL-3.0-or-later"));
    assert!(meta.contains("A live canvas for every folder"));
    assert!(repo_root().join("src/app/icons/128x128.png").is_file());
}

#[test]
fn the_flatpak_input_is_boolean_default_false() {
    let ci = read(".github/workflows/ci.yml");
    let m = re(r"(?m)^      flatpak:\n((?:        .*\n)+)")
        .captures(&ci)
        .expect("workflow_dispatch input flatpak");
    assert!(m[1].contains("type: boolean"));
    assert!(m[1].contains("default: false"));
    assert!(
        ci.find("      flatpak:\n").unwrap() < ci.find("\njobs:\n").unwrap(),
        "an input, not a job"
    );
}

#[test]
fn the_flatpak_job_is_gated_by_the_input() {
    let ci = read(".github/workflows/ci.yml");
    let j = ci_job(&ci, "flatpak").expect("a flatpak job");
    assert!(re(
        r"(?m)^    if: inputs\.flatpak && \(inputs\.os != 'macos' && inputs\.os != 'windows'\)\s*$"
    )
    .is_match(&j));
    assert!(re(r"(?m)^    runs-on: ubuntu-").is_match(&j));
    assert!(!re(r"(?m)^    needs:").is_match(&j));
    let manifest = format!("packaging/flatpak/{}.yml", app_id());
    assert!(re(&format!(r"flatpak-builder .*{}", regex::escape(&manifest))).is_match(&j));
    assert!(repo_root().join(&manifest).is_file());
    assert!(j.contains("--disable-rofiles-fuse"));
}

#[test]
fn the_flatpak_job_uploads_and_publishes_nothing() {
    let j = uncommented(&ci_job(&read(".github/workflows/ci.yml"), "flatpak").unwrap_or_default());
    assert_eq!(
        named(
            &j,
            &[
                "upload-artifact",
                "build-bundle",
                "build-export",
                "gh release",
                "ostree",
                "secrets.",
                "permissions",
                "flatpak-builder-lint",
                "--repo="
            ]
        ),
        Vec::<&str>::new()
    );
}

#[test]
fn other_jobs_are_unchanged_by_flatpak() {
    let ci = read(".github/workflows/ci.yml");
    let jobs_text = ci.split("\njobs:\n").nth(1).unwrap();
    let names: Vec<String> = re(r"(?m)^  ([a-z][a-z0-9_-]*):\n")
        .captures_iter(jobs_text)
        .map(|m| m[1].to_string())
        .collect();
    for name in names.iter().filter(|n| *n != "flatpak") {
        let j = ci_job(&ci, name).unwrap();
        assert!(!j.contains("inputs.flatpak"), "{name}");
        assert!(!re(r"(?m)^    needs:.*flatpak").is_match(&j), "{name}");
    }
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        ["binaries", "container", "debs", "e2e", "flatpak", "units"]
    );
    let units = ci_job(&ci, "units").unwrap();
    assert!(!re(r"(?m)^    if:").is_match(&units));
    assert!(units.contains("os: ${{ inputs.os }}"));
    assert_eq!(
        ci.matches("inputs.flatpak").count(),
        1,
        "only the flatpak job reads the input"
    );
}

// ── the session package (kiosk/os/session) ───────────────────────────────────

const FOLDER: &str = "/home/fantastic/system";

fn session(rel: &str) -> String {
    read(&format!("kiosk/os/session/{rel}"))
}

/// A systemd unit or an INI: `[Section]` / `key=value`, keys may repeat (the last wins),
/// nothing is interpolated; continuation lines join with a newline.
fn ini(text: &str) -> HashMap<String, HashMap<String, String>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    let (mut section, mut last) = (String::new(), String::new());
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if line.starts_with(char::is_whitespace) && !last.is_empty() {
            let v = out
                .get_mut(&section)
                .and_then(|s| s.get_mut(&last))
                .unwrap();
            v.push('\n');
            v.push_str(t);
            continue;
        }
        if let Some(s) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s.to_string();
            out.entry(section.clone()).or_default();
            last.clear();
        } else if let Some((k, v)) = t.split_once('=') {
            last = k.trim().to_string();
            out.entry(section.clone())
                .or_default()
                .insert(last.clone(), v.trim().to_string());
        }
    }
    out
}

/// Shell-style split: whitespace-separated words, with single and double quotes and backslash escapes.
fn shlex(s: &str) -> Vec<String> {
    let (mut words, mut cur, mut have) = (Vec::new(), String::new(), false);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                have = true;
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    cur.push(q);
                }
            }
            '"' => {
                have = true;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                            cur.push(chars.next().unwrap())
                        }
                        _ => cur.push(q),
                    }
                }
            }
            '\\' => {
                have = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if have {
                    words.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            c => {
                have = true;
                cur.push(c);
            }
        }
    }
    if have {
        words.push(cur);
    }
    words
}

/// The body of the first `if ...; then ... fi` whose first line contains `condition` and
/// whose body contains `holding`.
fn shell_branch(script: &str, condition: &str, holding: &str) -> String {
    let lines: Vec<&str> = script.lines().collect();
    for (start, first) in lines.iter().enumerate() {
        if !(first.starts_with("if ") && first.contains(condition)) {
            continue;
        }
        let (mut depth, mut body): (i32, Vec<&str>) = (0, Vec::new());
        for ln in &lines[start..] {
            let s = ln.trim();
            if s.starts_with("if ") {
                depth += 1;
            } else if s == "fi" {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            body.push(ln);
        }
        let joined = body.join("\n");
        if joined.contains(holding) {
            return joined;
        }
    }
    panic!("no `if` with {condition:?} holding {holding:?}");
}

#[test]
fn the_system_unit_is_type_notify_with_condition_user_and_execstart() {
    let u = ini(&session("usr/lib/systemd/user/fantastic-system.service"));
    assert_eq!(
        u["Service"]["Type"], "notify",
        "the kiosk's start waits for READY=1"
    );
    assert_eq!(
        u["Unit"]["ConditionUser"], "fantastic",
        "enabled for every manager, runs in the kiosk user's"
    );
    assert_eq!(u["Unit"]["StartLimitIntervalSec"], "0");
    assert_eq!(
        u["Service"]["ExecStart"],
        format!("/usr/bin/fantastic canvas --port {}", canvas_port())
    );
    assert_eq!(u["Service"]["WorkingDirectory"], FOLDER);
    assert_eq!(
        (
            u["Service"]["Restart"].as_str(),
            u["Service"]["RestartSec"].as_str()
        ),
        ("always", "2")
    );
    let env: HashMap<String, String> = shlex(&u["Service"]["Environment"])
        .iter()
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(
        env,
        HashMap::from([
            (
                "DBUS_SESSION_BUS_ADDRESS".to_string(),
                "unix:path=%t/bus".to_string()
            ),
            ("WAYLAND_DISPLAY".to_string(), "wayland-0".to_string())
        ])
    );
    assert_eq!(u["Install"]["WantedBy"], "default.target");
    // a user unit is not tied to a login session
    assert!(!u["Service"].contains_key("User"));
    assert!(!u["Service"].contains_key("PAMName"));
}

/// The words of the kiosk unit's `ExecStart`.
fn kiosk_argv() -> Vec<String> {
    let u = ini(&session("usr/lib/systemd/system/fantastic-kiosk.service"));
    shlex(&u["Service"]["ExecStart"])
}

/// The port of the canvas the kiosk opens: the one its system unit serves on.
fn canvas_port() -> String {
    let argv = kiosk_argv();
    let url = argv.last().expect("the url");
    re(r"^http://127\.0\.0\.1:(\d+)/canvas_page/file/index\.html\?canvas=canvas_root$")
        .captures(url)
        .unwrap_or_else(|| panic!("{url} is not the main canvas's page"))[1]
        .to_string()
}

/// The app opens its url once, so the canvas is served before it starts: the shell starts the
/// user unit, which is ready once it serves, then becomes the compositor.
#[test]
fn the_kiosk_unit_waits_for_the_system_canvas() {
    let argv = kiosk_argv();
    assert_eq!(argv[..2], ["/bin/sh", "-c"]);
    // `$$` is systemd's escape of one `$`
    assert_eq!(
        argv[2],
        r#"systemctl --user start fantastic-system.service && exec "$$@""#
    );
    // the word after the script is its `$0`
    assert_eq!(argv[3..5], ["sh", "/usr/bin/cage"]);
}

/// #54: the app refuses `--fullscreen` with nothing to open, so the unit that starts it names one
/// folder or url.
#[test]
fn the_kiosk_unit_gives_the_app_one_thing_to_open() {
    let argv = kiosk_argv();
    let app = argv
        .iter()
        .position(|a| a == "/usr/bin/fantastic-app")
        .expect("the app");
    let args = &argv[app + 1..];
    assert_eq!(args.first().map(String::as_str), Some("--fullscreen"));
    assert_eq!(args.len(), 2, "one folder or url: {args:?}");
    assert!(!args[1].starts_with('-'), "{args:?}");
}

#[test]
fn tmpfiles_has_the_system_folder_line_0700_fantastic() {
    let text = session("usr/lib/tmpfiles.d/fantastic-session.conf");
    let lines: Vec<Vec<&str>> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert!(lines.contains(&vec!["d", FOLDER, "0700", "fantastic", "fantastic", "-"]));
    // only directories are made, never removed (the age is `-`)
    assert!(
        lines
            .iter()
            .all(|l| l[0] == "d" && *l.last().unwrap() == "-"),
        "{lines:?}"
    );
}

#[test]
fn the_polkit_rule_grants_networkmanager_and_login1_power_actions_to_fantastic() {
    let rule = session("usr/share/polkit-1/rules.d/50-fantastic-session.rules");
    // only the kiosk user
    assert!(rule.contains(r#"if (subject.user !== "fantastic") return polkit.Result.NOT_HANDLED;"#));
    // every NetworkManager action
    assert!(rule.contains(r#"if (action.id.indexOf("org.freedesktop.NetworkManager.") === 0) return polkit.Result.YES;"#));
    // logind's power actions, whatever the session's state
    let mut cases: Vec<String> = re(r#"case "(org\.freedesktop\.login1\.[a-z-]+)":"#)
        .captures_iter(&rule)
        .map(|m| m[1].to_string())
        .collect();
    cases.sort();
    let mut want: Vec<String> = [
        "power-off",
        "reboot",
        "suspend",
        "hibernate",
        "power-off-multiple-sessions",
        "reboot-multiple-sessions",
    ]
    .iter()
    .map(|a| format!("org.freedesktop.login1.{a}"))
    .collect();
    want.sort();
    assert_eq!(cases, want);
    let yes = rule[rule.find("switch (action.id)").unwrap()..]
        .find("return polkit.Result.YES;")
        .unwrap()
        + rule.find("switch (action.id)").unwrap();
    assert!(
        cases
            .iter()
            .all(|c| rule.find(&format!("case \"{c}\"")).unwrap() < yes),
        "every case falls to the one YES"
    );
    // and nothing else: the rest is left to the other rules
    assert!(
        rule.trim_end()
            .ends_with("return polkit.Result.NOT_HANDLED;\n});"),
        "{}",
        &rule[rule.len().saturating_sub(120)..]
    );
}

#[test]
fn the_maintainer_scripts_are_valid_shell() {
    for script in ["DEBIAN/postinst", "DEBIAN/postrm"] {
        let p = repo_root().join(format!("kiosk/os/session/{script}"));
        let st = std::process::Command::new("sh")
            .arg("-n")
            .arg(&p)
            .status()
            .expect("sh");
        assert!(st.success(), "{script}");
    }
}

#[test]
fn postinst_enables_the_user_unit_and_calls_tmpfiles() {
    let text = session("DEBIAN/postinst");
    // in the branch that runs on configure and on the aborts, after the kiosk's own
    let branch = shell_branch(
        &text,
        r#"configure ] || [ "$1" = abort-upgrade"#,
        "systemd-tmpfiles",
    );
    for want in [
        "systemd-tmpfiles --create fantastic-session.conf",
        "deb-systemd-helper --quiet --user was-enabled fantastic-system.service",
        "deb-systemd-helper --user enable fantastic-system.service",
        "deb-systemd-helper --user update-state fantastic-system.service",
    ] {
        assert!(branch.contains(want), "{want}");
    }
    // a failure of any of them is not the install's (|| true)
    for ln in branch.lines() {
        if ln.contains("systemd-tmpfiles --create")
            || ln.contains("--user enable")
            || ln.contains("--user update-state")
        {
            assert!(ln.contains("|| true"), "{ln}");
        }
    }
    assert!(
        text.find("fantastic-kiosk.service").unwrap()
            < text.find("fantastic-system.service").unwrap()
    );
    assert!(text.trim_end().ends_with("exit 0"));
}

#[test]
fn postrm_purge_removes_the_user_unit_link_and_keeps_the_folder() {
    let text = session("DEBIAN/postrm");
    let purge = shell_branch(&text, r#""$1" = purge"#, "");
    assert!(purge.contains("deb-systemd-helper --user purge fantastic-system.service"));
    assert!(purge
        .lines()
        .find(|l| l.contains("--user purge"))
        .unwrap()
        .contains("|| true"));
    // the folder is the user's data: nothing in the script removes it
    assert_eq!(named(&text.replace("# the user unit's link; the folder /home/fantastic/system is the user's data and stays", ""), &[FOLDER, "userdel"]), Vec::<&str>::new());
    assert!(!re(r"\brm\b").is_match(&text));
    // and a plain remove does not touch the user unit's link either
    let remove = shell_branch(&text, r#""$1" = remove ]"#, "");
    assert_eq!(named(&remove, &["fantastic-system"]), Vec::<&str>::new());
}

// ── the CI image's Wi-Fi fixture (kiosk/os/mkosi/mkosi.profiles/ci) ──────────

fn mkosi(rel: &str) -> PathBuf {
    repo_root().join("kiosk/os/mkosi").join(rel)
}

fn keyvalues(path: &PathBuf) -> HashMap<String, String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn the_ci_profile_installs_hostapd_and_iw_and_the_base_image_wlr_randr() {
    let ci = std::fs::read_to_string(mkosi("mkosi.profiles/ci/mkosi.conf")).unwrap();
    let packages: Vec<&str> = ci
        .split("Packages=")
        .nth(1)
        .unwrap()
        .lines()
        .skip(1)
        .filter(|l| l.starts_with(' '))
        .map(str::trim)
        .collect();
    for p in ["hostapd", "iw", "socat", "qemu-guest-agent"] {
        assert!(packages.contains(&p), "{p}: {packages:?}");
    }
    let base = std::fs::read_to_string(mkosi("mkosi.conf")).unwrap();
    assert!(base.contains("\n        wlr-randr\n"));
    // the fixture is CI only: the shipped image has no hostapd
    assert_eq!(named(&base, &["hostapd"]), Vec::<&str>::new());
}

#[test]
fn hostapd_serves_the_wpa2_network_fantastic_ci_on_wlan1() {
    let c = keyvalues(&mkosi(
        "mkosi.profiles/ci/extra/etc/hostapd/fantastic-ci.conf",
    ));
    assert_eq!(c["interface"], "wlan1");
    assert_eq!(c["ssid"], "fantastic-ci");
    assert_eq!(
        (
            c["wpa"].as_str(),
            c["wpa_key_mgmt"].as_str(),
            c["rsn_pairwise"].as_str()
        ),
        ("2", "WPA-PSK", "CCMP")
    );
    assert_eq!(c["wpa_passphrase"], "fantastic-ci-psk");
    assert!((8..=63).contains(&c["wpa_passphrase"].len()));
}

#[test]
fn the_hwsim_unit_loads_two_radios_then_runs_hostapd_and_is_skipped_without_the_module() {
    let extra = mkosi("mkosi.profiles/ci/extra/etc");
    let unit = extra.join("systemd/system/fantastic-ci-hwsim.service");
    let cp = ini(&std::fs::read_to_string(&unit).unwrap());
    assert_eq!(
        cp["Service"]["ExecCondition"],
        "/sbin/modprobe mac80211_hwsim radios=2"
    );
    assert_eq!(
        cp["Service"]["ExecStart"],
        "/usr/sbin/hostapd /etc/hostapd/fantastic-ci.conf"
    );
    assert!(cp["Unit"]["Before"].contains("NetworkManager.service"));
    // enabled by a symlink in the profile's tree
    let link = extra.join("systemd/system/multi-user.target.wants/fantastic-ci-hwsim.service");
    assert!(std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        std::fs::canonicalize(&link).unwrap(),
        std::fs::canonicalize(&unit).unwrap()
    );
}

#[test]
fn networkmanager_leaves_the_access_point_radio_alone() {
    let cp = ini(&std::fs::read_to_string(mkosi(
        "mkosi.profiles/ci/extra/etc/NetworkManager/conf.d/90-ci-hwsim.conf",
    ))
    .unwrap());
    assert_eq!(cp["keyfile"]["unmanaged-devices"], "interface-name:wlan1");
}

// ── the helpers of this file ─────────────────────────────────────────────────

#[test]
fn shlex_splits_quotes_and_escapes() {
    assert_eq!(
        shlex(r#"A=1 B="x y" 'z w' q\ r"#),
        ["A=1", "B=x y", "z w", "q r"]
    );
    assert_eq!(shlex(""), Vec::<String>::new());
}

#[test]
fn a_job_ends_at_the_next_job_or_a_job_level_comment() {
    let t = "jobs:\n  a:\n    x: 1\n  # note\n  b:\n    y: 2\n";
    assert_eq!(job(t, "a"), "    x: 1\n");
    assert_eq!(job(t, "b"), "    y: 2\n");
    assert_eq!(ci_job(t, "a").unwrap(), "    x: 1\n  # note\n");
}
