//! THE RELEASE TARGETS are in one file, `scripts/build/targets.json` (#1206): the scripts and
//! the workflows read it, and what a person reads names exactly those targets.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn targets() -> Vec<Value> {
    let list: Value = serde_json::from_str(&read("scripts/build/targets.json")).unwrap();
    list["targets"].as_array().unwrap().clone()
}

fn field(name: &str) -> BTreeSet<String> {
    let of = |t: &Value| t[name].as_str().map(String::from);
    targets().iter().filter_map(of).collect()
}

/// Every rust target triple a text names.
fn triples(text: &str) -> BTreeSet<String> {
    regex::Regex::new(r"\b(?:x86_64|aarch64|i686|riscv64)-(?:apple-darwin|pc-windows-(?:msvc|gnu)|unknown-linux-(?:gnu|musl))\b")
        .unwrap()
        .find_iter(text)
        .map(|m| m.as_str().to_string())
        .collect()
}

#[test]
fn no_script_or_workflow_that_builds_or_publishes_has_a_list_of_its_own() {
    for f in [
        ".github/workflows/build.yml",
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
        "scripts/build/container.sh",
        "container/build.sh",
    ] {
        assert_eq!(triples(&read(f)), BTreeSet::new(), "{f}");
        assert!(read(f).contains("targets.json"), "{f} reads the list");
    }
}

#[test]
fn the_installers_take_only_targets_and_apps_of_the_list() {
    let known: BTreeSet<String> = field("target").union(&field("app")).cloned().collect();
    let named = triples(&read(".github/workflows/installers.yml"));
    assert!(!named.is_empty());
    assert!(named.is_subset(&known), "{named:?}");
}

#[test]
fn the_readme_and_the_release_steps_name_exactly_the_archives_of_the_list() {
    let archive =
        regex::Regex::new(r"\bfantastic-([a-z0-9_]+-[a-z0-9_-]+)\.(tar\.gz|zip)\b").unwrap();
    let want: BTreeSet<(String, String)> = field("target")
        .into_iter()
        .map(|t| {
            let ext = if t.contains("windows") {
                "zip"
            } else {
                "tar.gz"
            };
            (t, ext.to_string())
        })
        .collect();
    for f in ["README.md", "src/lib/rust/RELEASING.md"] {
        let text = read(f);
        let named: BTreeSet<(String, String)> = archive
            .captures_iter(&text)
            .map(|c| (c[1].to_string(), c[2].to_string()))
            .collect();
        assert_eq!(named, want, "{f}");
    }
}

/// The step that plans the build's jobs, run as a runner runs it.
#[cfg(unix)]
#[test]
fn the_plan_builds_every_target_once_and_only_the_chosen_system() {
    let yml: serde_yaml::Value =
        serde_yaml::from_str(&read(".github/workflows/build.yml")).unwrap();
    let step = yml["jobs"]["plan"]["steps"]
        .as_sequence()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "plan")
        .unwrap();
    let script = step["run"].as_str().unwrap();
    let dir = crate::oslayer::mkdtemp("e2e-unit-plan-").unwrap();
    let plan = |os: &str| -> std::collections::HashMap<String, Vec<Value>> {
        let out = dir.join(format!("out-{os}"));
        let run = std::process::Command::new("bash")
            .args(["-e", "-c", script])
            .current_dir(repo())
            .env("OS", os)
            .env("GITHUB_OUTPUT", &out)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        std::fs::read_to_string(&out)
            .unwrap()
            .lines()
            .map(|l| {
                let (k, v) = l.split_once('=').unwrap();
                (k.to_string(), serde_json::from_str(v).unwrap())
            })
            .collect()
    };
    let named = |jobs: &[Value]| -> Vec<String> {
        let mut v: Vec<String> = jobs
            .iter()
            .map(|j| j["target"].as_str().unwrap().into())
            .collect();
        v.sort();
        v
    };
    let all = plan("all");
    let mut built = named(&all["binaries"]);
    built.extend(named(&all["cross"]));
    built.sort();
    let want: Vec<String> = field("target").into_iter().collect();
    assert_eq!(built, want, "each target is built by one job");
    assert_eq!(named(&all["app"]), want, "each has its desktop app");
    for (job, entries) in &all {
        for e in entries {
            assert!(e["os"].is_string() && e["kind"].is_string(), "{job}: {e}");
        }
    }
    let arches: BTreeSet<&str> = all["debs"]
        .iter()
        .map(|j| j["arch"].as_str().unwrap())
        .collect();
    assert_eq!(arches, BTreeSet::from(["amd64", "arm64"]));
    let mac = plan("macos");
    assert_eq!(named(&mac["binaries"]), ["aarch64-apple-darwin"]);
    assert!(mac["debs"].is_empty() && mac["cross"].is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}
