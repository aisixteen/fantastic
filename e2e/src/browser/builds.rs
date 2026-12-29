//! ONE BUILD AT A TIME into the shared e2e target dir (`src/target/e2e`)
//! , and the build steps the canvas rig and
//! the canvas rig run.
//!
//! Tests build `fantastic` with DIFFERENT features into one target dir: a run that
//! builds, then copies the binary, can copy another run's build if that one landed in
//! between. The build AND the copy happen under this lock — an exclusive lock on a file
//! in the target dir, released when the guard is dropped.

use crate::oslayer;
use std::fs::File;
use std::path::{Path, PathBuf};

/// e2e builds go to their OWN target dir: the dev binary keeps the features its owner built it with.
#[must_use]
pub fn e2e_target() -> PathBuf {
    crate::repo_root().join("src").join("target").join("e2e")
}

/// The e2e build of `fantastic`.
#[must_use]
pub fn bin() -> PathBuf {
    oslayer::exe(&e2e_target().join("debug").join("fantastic"))
}

/// How often the wait on the build lock says it is still waiting. The runner stops a test
/// whose log is silent for 120 s; a queue behind another test's build is a wait, not a
/// stall: the holder's own probe is under the same rule, and its end releases the lock.
const BUILD_BEAT: std::time::Duration = std::time::Duration::from_secs(30);

/// The exclusive build lock on `target`, held while the guard lives.
///
/// # Errors
/// The lock file cannot be made or locked.
pub async fn build_lock(target: &Path) -> crate::Result<File> {
    std::fs::create_dir_all(target)?;
    let path = target.join(".e2e-build.lock");
    let began = std::time::Instant::now();
    let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + BUILD_BEAT, BUILD_BEAT);
    let fut = tokio::task::spawn_blocking(move || oslayer::exclusive_lock(&path));
    tokio::pin!(fut);
    let held = loop {
        tokio::select! {
            out = &mut fut => break out?,
            _ = beat.tick() => println!("the e2e build lock (another test is building): still waiting, {} s", began.elapsed().as_secs()),
        }
    };
    Ok(held?)
}

/// `cargo <args>` in `src/` into the e2e target. Cargo's stderr (its `Compiling ...` lines)
/// goes to the log as it is written; the failure carries its tail.
///
/// # Errors
/// Cargo could not start or failed.
pub async fn cargo(args: &[&str]) -> crate::Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut child = tokio::process::Command::new("cargo")
        .args(args)
        .current_dir(crate::repo_root().join("src"))
        .env("CARGO_TARGET_DIR", e2e_target())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(child.stderr.take().ok_or("cargo: no stderr pipe")?).lines();
    let mut tail = String::new();
    while let Some(line) = lines.next_line().await? {
        println!("{line}");
        tail.push_str(&line);
        tail.push('\n');
        if tail.len() > 4000 {
            let cut = tail.char_indices().rev().nth(2000).map_or(0, |(i, _)| i);
            tail.drain(..cut);
        }
    }
    if !child.wait().await?.success() {
        let tail: String = tail
            .chars()
            .rev()
            .take(2000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!("cargo {} failed:\n{tail}", args.join(" ")).into());
    }
    Ok(())
}

/// The program `src` at `dst`, which another build cannot swap. Never written over a signed
/// binary (macOS kills it): `dst` is removed first.
///
/// ONE COPY FOR ALL TESTS OF A `runs` FOLDER: the program is some 300 MB, and a copy for each test
/// was 8 GB written as a run starts; a store's sync in a test then waited seconds behind it. The
/// first test makes the copy, every test gets a hard link to it. Outside a `runs` folder, or where a
/// link is refused, `dst` is a copy of its own.
///
/// # Errors
/// The copy failed.
pub fn private_copy(src: &Path, dst: &Path) -> crate::Result<()> {
    let _ = std::fs::remove_file(dst);
    #[cfg(unix)]
    if let Some(runs) = dst.ancestors().find(|a| a.ends_with("runs")) {
        if shared_copy(src, runs).is_ok_and(|one| std::fs::hard_link(one, dst).is_ok()) {
            return Ok(());
        }
    }
    std::fs::copy(src, dst)?;
    Ok(())
}

/// The one copy of `src` in `runs`, made when it is not there; a build's own by its path, size and
/// time. The copies of older builds no test links any more are removed then.
#[cfg(unix)]
fn shared_copy(src: &Path, runs: &Path) -> std::io::Result<PathBuf> {
    use sha2::Digest;
    use std::os::unix::fs::MetadataExt;
    const MARK: &str = ".program-";
    let m = std::fs::metadata(src)?;
    let of = format!(
        "{}|{}|{}|{}",
        src.display(),
        m.len(),
        m.mtime(),
        m.mtime_nsec()
    );
    let one = runs.join(format!("{MARK}{:x}", sha2::Sha256::digest(of)));
    if one.is_file() {
        return Ok(one);
    }
    for e in std::fs::read_dir(runs)?.flatten() {
        let old = e.file_name().to_string_lossy().starts_with(MARK);
        if old && e.metadata().is_ok_and(|m| m.nlink() == 1) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    // whole under its name at once: another test never links half a copy
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = runs.join(format!(".part-{}-{n}", std::process::id()));
    let made = std::fs::copy(src, &part).and_then(|_| std::fs::rename(&part, &one));
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made.map(|()| one)
}

/// `FANTASTIC_BIN` (a prebuilt shell), resolved, when set.
#[must_use]
pub fn prebuilt(var: &str) -> Option<PathBuf> {
    let v = std::env::var(var).ok().filter(|s| !s.is_empty())?;
    let p = if let Some(rest) = v.strip_prefix("~/") {
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest)
    } else {
        PathBuf::from(v)
    };
    Some(p.canonicalize().unwrap_or(p))
}

/// The run's prebuilt debug CLI ([`crate::artifacts::DEBUG_CLI`] in `E2E_ARTIFACTS`), when it
/// has one.
#[must_use]
pub fn prebuilt_debug() -> Option<PathBuf> {
    crate::artifacts::prebuilt_dir().and_then(|d| cli_in(&d, crate::artifacts::DEBUG_CLI))
}

/// The run's prebuilt release CLI ([`crate::artifacts::RELEASE_CLI`] in `E2E_ARTIFACTS`), when
/// it has one.
#[must_use]
pub fn prebuilt_release() -> Option<PathBuf> {
    crate::artifacts::prebuilt_dir().and_then(|d| cli_in(&d, crate::artifacts::RELEASE_CLI))
}

/// The CLI `name` in the artifacts' directory `dir`, when it is there.
fn cli_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let p = oslayer::exe(&dir.join(name));
    p.is_file().then_some(p)
}

/// Build the product (`fantastic-tui`) and copy it to `into/fantastic`.
///
/// # Errors
/// The build or the copy failed.
pub async fn build_bin(into: &Path) -> crate::Result<PathBuf> {
    let _lock = build_lock(&e2e_target()).await?;
    let src = match prebuilt("FANTASTIC_BIN") {
        Some(p) => p,
        None => {
            cargo(&["build", "-p", "fantastic-tui"]).await?;
            bin()
        }
    };
    let b = oslayer::exe(&into.join("fantastic"));
    private_copy(&src, &b)?;
    Ok(b)
}

/// A throwaway `FANTASTIC_HOME` for every binary this process launches (the owner's real
/// home is never read or written): [`oslayer::throwaway_home`], exported.
///
/// # Errors
/// The dir cannot be made.
pub fn throwaway_home() -> crate::Result<PathBuf> {
    let home = oslayer::throwaway_home()?;
    std::env::set_var("FANTASTIC_HOME", &home);
    Ok(home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_lock_is_exclusive_while_held() {
        let d = oslayer::mkdtemp("e2e-unit-build-").unwrap();
        let held = build_lock(&d).await.unwrap();
        let again =
            tokio::time::timeout(std::time::Duration::from_millis(300), build_lock(&d)).await;
        assert!(again.is_err(), "a second build lock must wait");
        drop(held);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), build_lock(&d))
                .await
                .is_ok()
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_cli_of_a_named_profile_is_taken_only_where_it_is() {
        use crate::artifacts::{DEBUG_CLI, RELEASE_CLI};
        let d = oslayer::mkdtemp("e2e-unit-profile-cli-").unwrap();
        // the run's own `fantastic` is taken for neither: its profile is unknown
        std::fs::write(oslayer::exe(&d.join("fantastic")), "").unwrap();
        assert_eq!(cli_in(&d, DEBUG_CLI), None);
        assert_eq!(cli_in(&d, RELEASE_CLI), None);
        let debug = oslayer::exe(&d.join(DEBUG_CLI));
        std::fs::write(&debug, "").unwrap();
        assert_eq!(cli_in(&d, DEBUG_CLI), Some(debug));
        assert_eq!(cli_in(&d, RELEASE_CLI), None);
        let release = oslayer::exe(&d.join(RELEASE_CLI));
        std::fs::write(&release, "").unwrap();
        assert_eq!(cli_in(&d, RELEASE_CLI), Some(release));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_copy_replaces_the_target() {
        let d = oslayer::mkdtemp("e2e-unit-copy-").unwrap();
        std::fs::write(d.join("a"), "1").unwrap();
        std::fs::write(d.join("b"), "2").unwrap();
        private_copy(&d.join("a"), &d.join("b")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("b")).unwrap(), "1");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The tests of one `runs` folder share one copy of a build; a build made again under the same
    /// name leaves what a test holds as it was, and gets a copy of its own.
    #[cfg(unix)]
    #[test]
    fn the_tests_of_a_run_share_one_copy_and_a_new_build_changes_none() {
        use std::os::unix::fs::MetadataExt;
        let d = oslayer::mkdtemp("e2e-unit-shared-").unwrap();
        let runs = d.join("runs");
        for t in ["one", "two", "three"] {
            std::fs::create_dir_all(runs.join(t)).unwrap();
        }
        let (src, at) = (d.join("built"), |t: &str| runs.join(t).join("fantastic"));
        std::fs::write(&src, "first").unwrap();
        private_copy(&src, &at("one")).unwrap();
        private_copy(&src, &at("two")).unwrap();
        let ino = |p: &Path| std::fs::metadata(p).unwrap().ino();
        assert_eq!(ino(&at("one")), ino(&at("two")));
        assert_ne!(ino(&at("one")), ino(&src));
        std::fs::write(&src, "a second build").unwrap();
        private_copy(&src, &at("three")).unwrap();
        let read = |t: &str| std::fs::read_to_string(at(t)).unwrap();
        assert_eq!(
            (read("one"), read("three")),
            ("first".into(), "a second build".into())
        );
        let _ = std::fs::remove_dir_all(d);
    }
}
