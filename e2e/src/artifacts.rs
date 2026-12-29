//! Build + PACKAGE each kernel exactly the way the release does, then run the
//! packaged thing.
//!
//! The recipe is NOT duplicated here: the kernel is built by
//! `scripts/build/<runtime>.sh --profile <E2E_PROFILE>` (debug unless set), the
//! SAME script the release uses, with the scenario-probe switch on
//! (`FANTASTIC_BUILD_FEATURES=scenario-probes`, deliberately not in a release).
//!
//! Artifacts land under `e2e/dist/<runtime>/`, restaged only when a watched source
//! is newer than the stamp — a no-op run costs a stat walk. The stamp (`.staged`,
//! first line the tarball it came from) names the staged tarball: a debug staging is never
//! taken for a release run, nor a local build for a prebuilt one.
//!
//! BUILD OR USE BUILT — `E2E_ARTIFACTS=<dir>`: nothing is built; the tarball
//! `fantastic-<runtime>-<profile>.tar.gz` there is staged as it is. A product's kernel is the file
//! there with the name of its own binary: its build command is not run.

use crate::oslayer;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

/// Where staged artifacts live (repo-relative). Wipe-and-rebuild safe.
pub const DIST: &str = "e2e/dist";

/// The debug CLI in a prebuilt artifacts' directory: `fantastic-tui` with its default features,
/// whatever profile the rest has. Its page carries the debug page hook, which a release build
/// has not (#922).
pub const DEBUG_CLI: &str = "fantastic-debug";

/// The release CLI there, the same features: what E282 holds against the debug one. The
/// `fantastic` beside it has the profile the rest was built with, which a run cannot tell.
pub const RELEASE_CLI: &str = "fantastic-release";

/// How a run stages the kernel under test ([`crate::Harness::kernel`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kernel {
    /// Base's: `scripts/build/<runtime>.sh` → its tarball → `e2e/dist/<runtime>/fantastic_kernel`
    /// ([`stage`]), `E2E_ARTIFACTS` honoured.
    Packaged,
    /// A product's binary: `build` (argv, run in the repo) ONCE PER RUN by the launcher
    /// ([`build_product`]), then `bin` (repo-relative or absolute; `.exe` added on
    /// Windows) is the kernel every probe spawns. With `E2E_ARTIFACTS` nothing is built: the
    /// kernel is the file of `bin`'s name in that folder, and a run without it there is refused.
    Product {
        /// The build command, e.g. `["cargo", "build", "--bin", "<product>"]`.
        build: Vec<String>,
        /// The binary it leaves, e.g. `target/debug/<product>`.
        bin: PathBuf,
    },
}

/// The kernel binary for runtime `name` under `kernel`: base's staged artifact, or the
/// product binary the launcher built (or took from `E2E_ARTIFACTS`).
///
/// # Errors
/// A failed staging, or a product binary not built yet or not among the prebuilt ones.
pub fn kernel_bin(kernel: &Kernel, repo: &Path, name: &str) -> crate::Result<PathBuf> {
    match kernel {
        Kernel::Packaged => stage(repo, name),
        Kernel::Product { bin, .. } => product_kernel(repo, bin, prebuilt_dir().as_deref()),
    }
}

/// The product kernel of a run: the prebuilt one in `prebuilt`, else `bin` in `repo`.
///
/// # Errors
/// As [`prebuilt_bin`] and [`product_bin`].
pub(crate) fn product_kernel(
    repo: &Path,
    bin: &Path,
    prebuilt: Option<&Path>,
) -> crate::Result<PathBuf> {
    match prebuilt {
        Some(dir) => prebuilt_bin(dir, bin),
        None => product_bin(repo, bin),
    }
}

/// The prebuilt binary in the artifacts' directory `dir` that has the file name of `bin`.
///
/// # Errors
/// No such file: the run is refused, nothing is built in its place.
pub(crate) fn prebuilt_bin(dir: &Path, bin: &Path) -> crate::Result<PathBuf> {
    let p = oslayer::exe(&dir.join(bin.file_name().unwrap_or_default()));
    if p.is_file() {
        Ok(p)
    } else {
        Err(format!(
            "REFUSING TO RUN — E2E_ARTIFACTS has no {} ({})",
            p.display(),
            dir.display()
        )
        .into())
    }
}

/// The product binary `bin` in `repo`, as built.
///
/// # Errors
/// No binary there: the launcher builds it once per run, before any probe.
pub fn product_bin(repo: &Path, bin: &Path) -> crate::Result<PathBuf> {
    let p = oslayer::exe(&repo.join(bin));
    if p.is_file() {
        Ok(p)
    } else {
        Err(format!(
            "no kernel binary at {} (the launcher builds it once per run)",
            p.display()
        )
        .into())
    }
}

/// THE ONE BUILD OF A PRODUCT KERNEL PER RUN: `build` in `repo`, then the binary.
///
/// # Errors
/// An empty command, a failed build (its output's tail), or no binary after it.
pub fn build_product(repo: &Path, build: &[String], bin: &Path) -> crate::Result<PathBuf> {
    let (prog, args) = build
        .split_first()
        .ok_or("the product kernel's build command is empty")?;
    run(
        Command::new(prog).args(args).current_dir(repo),
        &build.join(" "),
    )?;
    product_bin(repo, bin)
}

/// The build profile of the kernels under test.
#[must_use]
pub fn profile() -> String {
    std::env::var("E2E_PROFILE").unwrap_or_else(|_| "debug".to_string())
}

/// The prebuilt artifacts' directory (`E2E_ARTIFACTS`), or `None`: build here.
#[must_use]
pub fn prebuilt_dir() -> Option<PathBuf> {
    std::env::var_os("E2E_ARTIFACTS").map(|d| {
        let d = PathBuf::from(d);
        d.canonicalize().unwrap_or(d)
    })
}

/// Source trees whose mtime decides whether a restage is needed.
const WATCH_RUST: [&str; 2] = ["src/lib/rust/crates", "src/lib/rust/Cargo.toml"];

/// The scenario-probe switch per runtime.
const PROBE_FEATURES: &str = "scenario-probes";

const SKIP_DIRS: [&str; 9] = [
    ".venv",
    "__pycache__",
    ".pytest_cache",
    ".ruff_cache",
    "target",
    ".build",
    "node_modules",
    ".git",
    "dist",
];

fn mtime(p: &Path) -> Option<SystemTime> {
    p.metadata().and_then(|m| m.modified()).ok()
}

/// The newest mtime under the watched sources.
#[must_use]
pub fn newest_source(repo: &Path, watch: &[&str]) -> SystemTime {
    let mut newest = SystemTime::UNIX_EPOCH;
    let mut todo: Vec<PathBuf> = watch.iter().map(|r| repo.join(r)).collect();
    while let Some(p) = todo.pop() {
        if p.is_file() {
            if !p.extension().is_some_and(|e| e == "pyc" || e == "o") {
                newest = newest.max(mtime(&p).unwrap_or(SystemTime::UNIX_EPOCH));
            }
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&p) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name();
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            if is_dir && SKIP_DIRS.iter().any(|s| name == *s) {
                continue;
            }
            todo.push(e.path());
        }
    }
    newest
}

fn run(cmd: &mut Command, what: &str) -> crate::Result<()> {
    let out = cmd.output()?;
    if out.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&out.stderr).to_string();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&out.stdout).to_string();
    }
    let tail: String = text
        .chars()
        .rev()
        .take(1200)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Err(format!("{what} failed:\n{tail}").into())
}

/// `scripts/build/<name>.sh --profile <profile> --out <out>` with the probe switch
/// on — the ONE recipe for a kernel under test.
///
/// # Errors
/// The build script's failure, with its output's tail.
pub fn build_kernel(repo: &Path, name: &str, profile: &str, out: &Path) -> crate::Result<()> {
    let script = repo.join("scripts/build").join(format!("{name}.sh"));
    run(
        Command::new("sh")
            .arg(&script)
            .args(["--profile", profile, "--out"])
            .arg(out)
            .current_dir(repo)
            .env("FANTASTIC_BUILD_FEATURES", PROBE_FEATURES),
        &format!("scripts/build/{name}.sh --profile {profile}"),
    )
}

/// Build (or take the prebuilt) → package → extract, and return the kernel binary.
/// Idempotent: a stamp newer than the source (or the prebuilt tarball) runs nothing.
/// Held under one lock, so two lanes never stage at once.
///
/// # Errors
/// A runtime this harness cannot stage, a missing prebuilt tarball, or a failed
/// build or extract.
pub fn stage(repo: &Path, name: &str) -> crate::Result<PathBuf> {
    if name != "rust" {
        return Err(format!("no staging for runtime {name:?} in the Rust harness").into());
    }
    let dist_root = repo.join(DIST);
    std::fs::create_dir_all(&dist_root)?;
    let _lock = oslayer::exclusive_lock(&dist_root.join(".stage.lock"))?;
    let dist = dist_root.join(name);
    let stamp = dist.join(".staged");
    let profile = profile();
    let (tarball, newest) = match prebuilt_dir() {
        Some(pre) => {
            let t = pre.join(format!("fantastic-{name}-{profile}.tar.gz"));
            if !t.is_file() {
                return Err(
                    format!("E2E_ARTIFACTS: no {} in {}", t.display(), pre.display()).into(),
                );
            }
            let m = mtime(&t).unwrap_or(SystemTime::UNIX_EPOCH);
            (t, m)
        }
        None => (
            dist_root.join(format!("{name}-{profile}.tar.gz")),
            newest_source(repo, &WATCH_RUST),
        ),
    };
    let binary = oslayer::exe(&dist.join("fantastic_kernel"));
    let fresh = std::fs::read_to_string(&stamp)
        .ok()
        .is_some_and(|s| s.lines().next() == Some(&tarball.display().to_string()))
        && mtime(&stamp).is_some_and(|m| m >= newest);
    if fresh {
        return Ok(binary);
    }
    if prebuilt_dir().is_none() {
        build_kernel(repo, name, &profile, &tarball)?;
    }
    if dist.exists() {
        std::fs::remove_dir_all(&dist)?;
    }
    std::fs::create_dir_all(&dist)?;
    run(
        Command::new("tar")
            .arg("-xzf")
            .arg(&tarball)
            .arg("-C")
            .arg(&dist),
        "extract the kernel tarball",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))?;
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    std::fs::write(&stamp, format!("{}\n{now}\n", tarball.display()))?;
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_source_skips_build_dirs() {
        let d = oslayer::mkdtemp("e2e-unit-art-").unwrap();
        std::fs::create_dir_all(d.join("src/target")).unwrap();
        std::fs::write(d.join("src/a.rs"), "x").unwrap();
        // NO EVENT: two writes need distinct mtimes; the beat is the file system's clock grain
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join("src/target/b"), "x").unwrap();
        let newest = newest_source(&d, &["src"]);
        assert_eq!(newest, mtime(&d.join("src/a.rs")).unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_rust_is_staged_here() {
        assert!(stage(Path::new("/nonexistent"), "python").is_err());
    }
}
