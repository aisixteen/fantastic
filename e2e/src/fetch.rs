//! THE RUNNER'S FETCH STEP (#1170) — a test that reads a third-party checkout under
//! `tmp/repos/` finds it there, or the runner clones it first, at a PINNED commit.
//!
//! The pins live here and nowhere else. A source counts as present when its `marker`
//! path exists under the destination; absent, [`ensure`] makes a shallow fetch of
//! exactly the pinned commit (`git init`, `git fetch --depth 1 <sha>`, `git checkout`;
//! no submodules). When the fetch cannot happen (no `git`, no network) the error is the
//! text of a SKIP that names the step.

use std::path::{Path, PathBuf};
use std::process::Command;

/// One third-party checkout a test reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    /// The step's name, as a skip message says it.
    pub name: &'static str,
    /// The upstream repository.
    pub url: &'static str,
    /// The exact commit fetched.
    pub sha: &'static str,
    /// Where it lands, relative to the repo root.
    pub dest: &'static str,
    /// A path inside the checkout whose presence means it is there (relative to `dest`).
    pub marker: &'static str,
}

/// The coder's repo-map subject (`coding.repo_map`).
pub const AIDER: Pin = Pin {
    name: "fetch aider",
    url: "https://github.com/Aider-AI/aider.git",
    sha: "a4be6ccd87ebaa59b361f3f028d116ce1761b626",
    dest: "tmp/repos/coding/aider",
    marker: "aider/coders",
};

/// The Exercism exercises (`agentic_advanced.self_managed_groups`, the gym).
pub const POLYGLOT: Pin = Pin {
    name: "fetch polyglot-benchmark",
    url: "https://github.com/Aider-AI/polyglot-benchmark.git",
    sha: "7e0611e77b54e2dea774cdc0aa00cf9f7ed6144f",
    dest: "tmp/repos/polyglot-benchmark",
    marker: "python/exercises/practice",
};

/// Every pin, the one table.
pub const PINS: [Pin; 2] = [AIDER, POLYGLOT];

/// Whether `pin`'s checkout is already under `root`.
#[must_use]
pub fn present(root: &Path, pin: &Pin) -> bool {
    root.join(pin.dest).join(pin.marker).exists()
}

/// The git argument lists that fetch `pin` into `dir`, in order.
#[must_use]
pub fn git_steps(pin: &Pin, dir: &Path) -> Vec<Vec<String>> {
    let d = dir.to_string_lossy().to_string();
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
    let at = |v: &[&str]| {
        let mut a = vec!["-C".to_string(), d.clone()];
        a.extend(s(v));
        a
    };
    vec![
        vec!["init".into(), "-q".into(), d.clone()],
        at(&[
            "fetch",
            "-q",
            "--depth",
            "1",
            "--no-recurse-submodules",
            pin.url,
            pin.sha,
        ]),
        at(&["checkout", "-q", "--detach", "FETCH_HEAD"]),
    ]
}

/// Make sure `pin`'s checkout exists under `root`, fetching it when missing.
///
/// # Errors
/// The text of a SKIP naming the step: `git` missing, or the fetch failed (no network).
pub fn ensure(root: &Path, pin: &Pin) -> Result<(), String> {
    if present(root, pin) {
        return Ok(());
    }
    let dest: PathBuf = root.join(pin.dest);
    let skip = |why: String| format!("{} ({} at {}): {why}", pin.name, pin.url, &pin.sha[..12]);
    if crate::oslayer::which("git").is_none() {
        return Err(skip("git is not on PATH".into()));
    }
    // a failed fetch removes its own half checkout, so anything already here is the user's: leave it
    if std::fs::read_dir(&dest).is_ok_and(|mut it| it.next().is_some()) {
        return Err(skip(format!(
            "{} exists without {}; left untouched",
            pin.dest, pin.marker
        )));
    }
    std::fs::create_dir_all(&dest).map_err(|e| skip(e.to_string()))?;
    for args in git_steps(pin, &dest) {
        let out = Command::new("git")
            .args(&args)
            .output()
            .map_err(|e| skip(e.to_string()))?;
        if !out.status.success() {
            let _ = std::fs::remove_dir_all(&dest);
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(skip(format!(
                "`git {}` failed: {}",
                args.iter()
                    .find(|a| !a.starts_with('-'))
                    .map_or("", String::as_str),
                err.lines().next().unwrap_or("")
            )));
        }
    }
    if present(root, pin) {
        Ok(())
    } else {
        let _ = std::fs::remove_dir_all(&dest);
        Err(skip(format!("the fetched commit has no {}", pin.marker)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_full_shas_with_distinct_dests() {
        for p in PINS {
            assert_eq!(p.sha.len(), 40, "{}", p.name);
            assert!(p.sha.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(p.url.starts_with("https://"));
            assert!(p.dest.starts_with("tmp/repos/"));
        }
        assert_ne!(PINS[0].dest, PINS[1].dest);
        assert_ne!(PINS[0].name, PINS[1].name);
    }

    #[test]
    fn present_follows_the_marker() {
        let root = std::env::temp_dir().join(format!("fetch_present_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(!present(&root, &AIDER));
        std::fs::create_dir_all(root.join(AIDER.dest).join(AIDER.marker)).unwrap();
        assert!(present(&root, &AIDER));
        assert!(ensure(&root, &AIDER).is_ok());
        assert!(!present(&root, &POLYGLOT));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn steps_fetch_exactly_the_pinned_commit_shallow() {
        let steps = git_steps(&AIDER, Path::new("/x"));
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0][0], "init");
        let f = steps[1].join(" ");
        assert!(f.contains("--depth 1") && f.ends_with(AIDER.sha) && f.contains(AIDER.url));
        assert!(steps[2].join(" ").contains("checkout"));
    }

    #[test]
    fn fetch_clones_into_a_temp_dir_from_a_local_remote() {
        if crate::oslayer::which("git").is_none() {
            return;
        }
        let base = std::env::temp_dir().join(format!("fetch_local_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let up = base.join("up");
        std::fs::create_dir_all(up.join("m")).unwrap();
        std::fs::write(up.join("m/f.txt"), "x").unwrap();
        let git = |a: &[&str]| {
            let o = Command::new("git")
                .arg("-C")
                .arg(&up)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "uploadpack.allowAnySHA1InWant=true",
                ])
                .args(a)
                .output()
                .unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "c"]);
        let sha = git(&["rev-parse", "HEAD"]);
        git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let url: &'static str = Box::leak(format!("file://{}", up.display()).into_boxed_str());
        let sha: &'static str = Box::leak(sha.into_boxed_str());
        let pin = Pin {
            name: "fetch t",
            url,
            sha,
            dest: "tmp/repos/t",
            marker: "m/f.txt",
        };
        ensure(&base, &pin).unwrap();
        assert!(present(&base, &pin));
        let bad = Pin {
            url: "file:///nonexistent/none",
            dest: "tmp/repos/u",
            ..pin
        };
        let e = ensure(&base, &bad).unwrap_err();
        assert!(e.contains("fetch t"), "{e}");
        assert!(!base.join("tmp/repos/u").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
