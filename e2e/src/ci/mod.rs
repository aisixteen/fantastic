//! THE CI CHECKS that talk to a built fantastic from outside (#822):
//!
//!     fantastic-e2e container-check --engine docker|podman --image TAG --arch amd64|arm64 --out DIR [--step 90] [--stop 30]
//!     fantastic-e2e gen-head                                  (the container head page, on stdout)
//!     fantastic-e2e boot-check --image IMG --arch x86-64|arm64 --out DIR [--timeout 600] [--step 90]
//!     fantastic-e2e e2e-system --image IMG --arch x86-64|arm64 --out DIR [--timeout 600] [--step 90] [--only a,b]
//!
//! * [`kclient`] — the kernel's sockets as a browser at a port map reaches them (`Host`, `Origin`);
//! * [`container`] — the server image under docker or podman;
//! * [`flatpak`] — the Flatpak's vendored crate sources, from a `Cargo.lock`;
//! * [`head`] — the container's head page;
//! * [`qemu`] — QEMU, its QMP and guest-agent channels;
//! * [`boot`] — the kiosk's boot check; [`system`] — the system agents' e2e.
//!
//! Every check prints timestamped lines (also appended to a log file), ends with `PASS`, or
//! fails with ONE line naming the step. A call goes on the page's socket and its
//! answer is the `settle` after the ack, as everywhere in the harness (#795).

/// A [`Fail`] from a format string.
macro_rules! fail {
    ($($a:tt)*) => { $crate::ci::Fail(format!($($a)*)) };
}

#[cfg(unix)]
pub mod boot;
pub mod container;
pub mod flatpak;
pub mod head;
pub mod kclient;
#[cfg(unix)]
pub mod qemu;
#[cfg(unix)]
pub mod system;

#[cfg(test)]
mod closed_issues;
#[cfg(test)]
mod targets;
#[cfg(test)]
mod workflows;

/// Tests that set or read the global step (`at`/`step`) run one at a time.
#[cfg(test)]
pub(crate) async fn test_serial() -> tokio::sync::MutexGuard<'static, ()> {
    static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    SERIAL.lock().await
}

use std::future::Future;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The first failure ends the run, with one line naming the step.
#[derive(Debug, Clone, PartialEq)]
pub struct Fail(pub String);

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<E: std::error::Error> From<E> for Fail {
    fn from(e: E) -> Self {
        Fail(e.to_string())
    }
}

/// A check's result.
pub type Res<T> = Result<T, Fail>;

struct LogState {
    t0: Instant,
    file: Option<PathBuf>,
}

fn state() -> &'static Mutex<LogState> {
    static S: OnceLock<Mutex<LogState>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(LogState {
            t0: Instant::now(),
            file: None,
        })
    })
}

/// Every [`log`] line is also appended to `path`.
pub fn set_log_file(path: PathBuf) {
    state().lock().expect("log").file = Some(path);
}

/// One timestamped line, on stdout and in the log file.
pub fn log(text: &str) {
    let (t, file) = {
        let s = state().lock().expect("log");
        (s.t0.elapsed().as_secs_f64(), s.file.clone())
    };
    let line = format!("[{t:7.1}s] {text}");
    println!("{line}");
    if let Some(f) = file {
        if let Ok(mut h) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(f)
        {
            let _ = writeln!(h, "{line}");
        }
    }
}

static STEP: Mutex<String> = Mutex::new(String::new());

/// The step now running; the entry point puts it in the one failure line.
pub fn at(step: &str) {
    *STEP.lock().expect("step") = step.to_string();
}

/// The step set by the last [`at`] (`0` before any).
#[must_use]
pub fn step() -> String {
    let s = STEP.lock().expect("step").clone();
    if s.is_empty() {
        "0".into()
    } else {
        s
    }
}

/// Log a retried error once per distinct text (the wait's failure names the step).
pub fn retrying(what: &str, e: &str) {
    static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let text = format!("{what}: {e}");
    if SEEN
        .get_or_init(Mutex::default)
        .lock()
        .expect("seen")
        .insert(text.clone())
    {
        log(&format!("(retrying) {text}"));
    }
}

/// Something to watch while waiting: a fail-fast on its exit.
pub trait Watch {
    /// Fails once the watched run has gone.
    ///
    /// # Errors
    /// The run has exited.
    fn alive(&self) -> Res<()>;
}

/// `check()` until it answers `Some` (its value); fails naming `what` after `timeout` s. `vm`
/// is a run to watch while waiting (a fail-fast on its exit), or `None`.
///
/// # Errors
/// The check's own failure, the watched run's exit, or the timeout.
pub async fn until<T, F, Fut>(
    vm: Option<&dyn Watch>,
    what: &str,
    mut check: F,
    timeout: f64,
    every: f64,
) -> Res<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Res<Option<T>>>,
{
    let end = Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        if let Some(v) = vm {
            v.alive()?;
        }
        if let Some(got) = check().await? {
            return Ok(got);
        }
        if Instant::now() > end {
            return Err(fail!("{what}: not within {timeout} s"));
        }
        // NO EVENT: `check` reads the guest over the guest agent, which pushes nothing
        tokio::time::sleep(Duration::from_secs_f64(every)).await;
    }
}

/// `--key value` arguments: what a check's command line is.
pub struct Args {
    cmd: &'static str,
    given: std::collections::HashMap<String, String>,
}

impl Args {
    /// Parse `argv` against the `known` flag names (each takes a value).
    ///
    /// # Errors
    /// An unknown flag or a flag without its value.
    pub fn parse(cmd: &'static str, argv: &[String], known: &[&str]) -> Result<Self, String> {
        let mut given = std::collections::HashMap::new();
        let mut it = argv.iter();
        while let Some(a) = it.next() {
            let Some(k) = a.strip_prefix("--").filter(|k| known.contains(k)) else {
                return Err(format!("{cmd}: unknown argument {a:?}"));
            };
            let v = it
                .next()
                .ok_or_else(|| format!("{cmd}: --{k} needs a value"))?;
            given.insert(k.to_string(), v.clone());
        }
        Ok(Self { cmd, given })
    }

    /// A required flag.
    ///
    /// # Errors
    /// The flag was not given.
    pub fn need(&self, k: &str) -> Result<String, String> {
        self.given
            .get(k)
            .cloned()
            .ok_or_else(|| format!("{}: --{k} is required", self.cmd))
    }

    /// A required flag, one of `choices`.
    ///
    /// # Errors
    /// Not given, or not a choice.
    pub fn choice(&self, k: &str, choices: &[&str]) -> Result<String, String> {
        let v = self.need(k)?;
        if choices.contains(&v.as_str()) {
            Ok(v)
        } else {
            Err(format!(
                "{}: --{k} must be one of {}, got {v:?}",
                self.cmd,
                choices.join("|")
            ))
        }
    }

    /// A number flag with a default.
    ///
    /// # Errors
    /// Given and not a number.
    pub fn num(&self, k: &str, default: f64) -> Result<f64, String> {
        match self.given.get(k) {
            None => Ok(default),
            Some(v) => v
                .parse()
                .map_err(|_| format!("{}: --{k} is not a number: {v:?}", self.cmd)),
        }
    }

    /// An optional flag.
    #[must_use]
    pub fn opt(&self, k: &str) -> Option<String> {
        self.given.get(k).cloned()
    }
}

/// A tokio runtime for a check's `main`.
///
/// # Panics
/// No runtime can be built.
pub fn run<F: Future<Output = i32>>(f: F) -> i32 {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime")
        .block_on(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn args_are_parsed_against_the_known_flags() {
        let a = Args::parse(
            "x",
            &argv(&["--out", "d", "--step", "5"]),
            &["out", "step", "engine"],
        )
        .unwrap();
        assert_eq!(a.need("out").unwrap(), "d");
        assert_eq!(a.num("step", 90.0).unwrap(), 5.0);
        assert_eq!(a.num("stop", 30.0).unwrap(), 30.0);
        assert!(a.need("engine").is_err());
        assert!(a.choice("out", &["a", "b"]).is_err());
        assert!(Args::parse("x", &argv(&["--bogus", "1"]), &["out"]).is_err());
        assert!(Args::parse("x", &argv(&["--out"]), &["out"]).is_err());
    }

    #[tokio::test]
    async fn until_returns_the_value() {
        let mut calls = 0;
        let got = until(
            None,
            "x",
            || {
                calls += 1;
                let n = calls;
                async move { Ok((n > 2).then_some("v")) }
            },
            5.0,
            0.01,
        )
        .await
        .unwrap();
        assert_eq!(got, "v");
    }

    #[tokio::test]
    async fn until_fails_naming_the_wait() {
        let e = until::<(), _, _>(None, "never", || async { Ok(None) }, 0.05, 0.01)
            .await
            .unwrap_err();
        assert!(e.0.contains("never: not within"), "{e}");
    }
}
