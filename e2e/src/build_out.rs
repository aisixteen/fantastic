//! `fantastic-e2e build --out <dir> [--profile debug|release] [--target <triple>]`:
//! build the artifacts for a run elsewhere (`E2E_ARTIFACTS=<dir>`), exactly what the
//! launcher takes from there:
//!
//! * `fantastic-rust-<profile>.tar.gz` — the packaged kernel with its probe switch
//!   ([`artifacts::build_kernel`], the recipe a local run stages with);
//! * `fantastic` — the CLI product, the binary a release ships (`scripts/build/cli.sh`);
//! * `fantastic-debug`, `fantastic-release` — the CLI in both profiles, whatever `--profile` says:
//!   the browser tests that read the debug page hook run the one ([`artifacts::DEBUG_CLI`]), the
//!   test that a release build has no hook runs both ([`artifacts::RELEASE_CLI`]);
//! * `screenshot` — the CLI's PTY rig, the shell's e2e driver (never shipped);
//! * `embedder` — the CLI crate's test-only embedder example (E153);
//! * `fantastic-tui-<features|none>` — the shell built with exactly the cargo features
//!   a tui scenario names (`tests/scenario/*/scenario.yaml`).
//!
//! No second recipe: each piece is the script or cargo line a local run and the release
//! already use, pointed at `<dir>`.

use crate::{artifacts, oslayer, tui};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The parsed command line.
#[derive(Debug, PartialEq, Eq)]
pub struct Opts {
    /// `--out`.
    pub out: PathBuf,
    /// `--profile` (default release).
    pub profile: String,
    /// `--target` (default: the host's).
    pub target: Option<String>,
}

/// Parse `--out <dir> [--profile debug|release] [--target <triple>]`.
///
/// # Errors
/// A missing `--out`, an unknown flag or profile.
pub fn parse(args: &[String]) -> Result<Opts, String> {
    let (mut out, mut profile, mut target) = (None, "release".to_string(), None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
        match a.as_str() {
            "--out" => out = Some(PathBuf::from(val("--out")?)),
            "--profile" => profile = val("--profile")?,
            "--target" => target = Some(val("--target")?),
            other => return Err(format!("unknown flag {other:?}")),
        }
    }
    if !matches!(profile.as_str(), "debug" | "release") {
        return Err(format!("--profile is debug or release, not {profile:?}"));
    }
    Ok(Opts {
        out: out.ok_or("--out <dir> is required")?,
        profile,
        target,
    })
}

/// Every cargo feature set a tui scenario names.
pub(crate) fn tui_feature_sets(repo: &Path) -> BTreeSet<Vec<String>> {
    let mut sets = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(repo.join("e2e/tests/scenario")) else {
        return sets;
    };
    // an unreadable or unparsable scenario.yaml is skipped, not an error
    for e in rd.flatten() {
        let Ok(text) = std::fs::read_to_string(e.path().join("scenario.yaml")) else {
            continue;
        };
        let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
            continue;
        };
        let names = |k: &str| -> Vec<String> {
            doc.get(k)
                .and_then(serde_yaml::Value::as_sequence)
                .map(|s| {
                    s.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        if names("runtimes").iter().any(|r| r == "tui") {
            let mut f = names("features");
            f.sort();
            sets.insert(f);
        }
    }
    sets
}

fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    println!("=== {what}");
    match cmd.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what} failed: {s}")),
        Err(e) => Err(format!("{what} failed: {e}")),
    }
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(oslayer::exe(from), oslayer::exe(to))
        .map(|_| ())
        .map_err(|e| format!("copy {}: {e}", from.display()))
}

fn host_target() -> Result<String, String> {
    let out = Command::new("rustc")
        .arg("-vV")
        .output()
        .map_err(|e| format!("rustc -vV: {e}"))?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        .ok_or_else(|| "rustc -vV names no host".to_string())
}

fn cargo_build(repo: &Path, target: &str, profile: &str, what: &[&str]) -> Result<(), String> {
    let mut c = Command::new("cargo");
    c.current_dir(repo.join("src"))
        .args(["build", "--locked"])
        .args(what)
        .args(["--target", target]);
    if profile == "release" {
        c.arg("--release");
    }
    run(&mut c, &format!("cargo build {}", what.join(" ")))
}

/// Build every artifact into `o.out`.
///
/// # Errors
/// The first failed build or copy.
pub fn build(repo: &Path, o: &Opts) -> Result<(), String> {
    std::fs::create_dir_all(&o.out).map_err(|e| e.to_string())?;
    let out = o.out.canonicalize().map_err(|e| e.to_string())?;
    let target = match &o.target {
        Some(t) => t.clone(),
        None => host_target()?,
    };
    let p = o.profile.as_str();
    println!("=== kernel rust ({p})");
    artifacts::build_kernel(
        repo,
        "rust",
        p,
        &out.join(format!("fantastic-rust-{p}.tar.gz")),
    )
    .map_err(|e| e.to_string())?;
    let built = repo.join("src/target").join(&target).join(p);

    run(
        Command::new("sh")
            .arg(repo.join("scripts/build/cli.sh"))
            .args(["--profile", p, "--target", &target])
            .current_dir(repo),
        &format!("the CLI product ({target}, {p})"),
    )?;
    copy(&built.join("fantastic"), &out.join("fantastic"))?;
    // the CLI product links the default features, so the one of its own profile is there already
    for (profile, name) in [
        ("debug", artifacts::DEBUG_CLI),
        ("release", artifacts::RELEASE_CLI),
    ] {
        if p != profile {
            cargo_build(repo, &target, profile, &["-p", "fantastic-tui"])?;
        }
        let dir = repo.join("src/target").join(&target).join(profile);
        copy(&dir.join("fantastic"), &out.join(name))?;
    }

    cargo_build(
        repo,
        &target,
        p,
        &["-p", "fantastic-tui", "--example", "screenshot"],
    )?;
    copy(&built.join("examples/screenshot"), &out.join("screenshot"))?;
    cargo_build(
        repo,
        &target,
        p,
        &["-p", "fantastic-tui", "--example", "embedder"],
    )?;
    copy(&built.join("examples/embedder"), &out.join("embedder"))?;

    for features in tui_feature_sets(repo) {
        let name = tui::variant_name(&features);
        let joined = features.join(",");
        // --no-default-features: the default build links all four backends (#278); a
        // variant is EXACTLY its features.
        let mut what = vec!["-p", "fantastic-tui", "--no-default-features"];
        if !features.is_empty() {
            what.extend(["--features", &joined]);
        }
        cargo_build(repo, &target, p, &what)?;
        copy(&built.join("fantastic"), &out.join(&name))?;
    }
    let mut names: Vec<String> = std::fs::read_dir(&out)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    println!(
        "=== e2e artifacts in {}: {}",
        out.display(),
        names.join(" ")
    );
    Ok(())
}

/// `fantastic-e2e build …`.
#[must_use]
pub fn main(args: &[String]) -> i32 {
    match parse(args).and_then(|o| build(&crate::repo_root(), &o)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("build: {e}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn the_flags_parse() {
        let o = parse(&a(&["--out", "/x", "--profile", "debug", "--target", "t"])).unwrap();
        assert_eq!(
            o,
            Opts {
                out: "/x".into(),
                profile: "debug".into(),
                target: Some("t".into())
            }
        );
        assert_eq!(parse(&a(&["--out", "/x"])).unwrap().profile, "release");
    }

    #[test]
    fn bad_flags_are_refused() {
        assert!(parse(&a(&[])).is_err());
        assert!(parse(&a(&["--out", "/x", "--profile", "fast"])).is_err());
        assert!(parse(&a(&["--out"])).is_err());
        assert!(parse(&a(&["--out", "/x", "--nope"])).is_err());
    }

    #[test]
    fn tui_scenarios_name_their_feature_sets() {
        let sets = tui_feature_sets(&crate::repo_root());
        assert!(!sets.is_empty());
        assert!(sets.iter().all(|s| s.windows(2).all(|w| w[0] <= w[1])));
    }
}
