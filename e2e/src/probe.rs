//! WHAT A PROBE DECLARES, and the process it runs in.
//!
//! A test dir holds `test.yaml` (what to measure, how long to allow) and `probe.rs`,
//! which exports one `pub const PROBE: Probe`. Everything the launcher checks before
//! a run is DECLARED there — the `test.yaml` id it plays, the endpoint variables it
//! reads, the roster it builds — never parsed out of the source:
//!
//! * `id` must equal its `test.yaml` id (the registry key is the directory);
//! * `endpoints` are the only variables [`Ctx::endpoint`] hands out, and each must be
//!   set before the probe starts — a guessed default is unwritable;
//! * `roster` is compared with the dir's `kernel.yaml`, when it has one.
//!
//! The probe process prints its [`Outcome`] as the verdict line; a probe that ends
//! in an error prints none and is reported `no verdict`.

use crate::verdict::Outcome;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

/// A probe's run, boxed.
pub type ProbeFuture = Pin<Box<dyn Future<Output = crate::Result<Outcome>> + Send>>;

/// One agent a probe builds, as `kernel.yaml` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RosterAgent {
    /// Its id.
    pub id: &'static str,
    /// Its bundle.
    pub handler_module: &'static str,
    /// Its parent.
    pub parent_id: &'static str,
}

/// What a probe declares.
pub struct Probe {
    /// Its `test.yaml` id.
    pub id: &'static str,
    /// The endpoint variables it reads (each required, none defaulted).
    pub endpoints: &'static [&'static str],
    /// The agents it builds (checked against `kernel.yaml`).
    pub roster: &'static [RosterAgent],
    /// The run.
    pub run: fn(Ctx) -> ProbeFuture,
}

/// What a probe is handed.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// The repo root.
    pub repo: PathBuf,
    /// Its test dir.
    pub dir: PathBuf,
    /// `RUNTIME` — the host runtime of this cell (empty when the test names none).
    pub runtime: String,
    endpoints: Vec<(String, String)>,
}

impl Ctx {
    /// The ctx for `probe` in `dir`, from this process's env.
    ///
    /// # Errors
    /// A declared endpoint that is not set: the probe would reach a guessed host.
    pub fn from_env(probe: &Probe, dir: PathBuf) -> crate::Result<Self> {
        let mut endpoints = Vec::new();
        let mut missing = Vec::new();
        for var in probe.endpoints {
            match std::env::var(var) {
                Ok(v) if !v.is_empty() => endpoints.push(((*var).to_string(), v)),
                _ => missing.push(*var),
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "{}: declared endpoints unset: {}",
                probe.id,
                missing.join(", ")
            )
            .into());
        }
        Ok(Self {
            repo: crate::repo_root(),
            dir,
            runtime: std::env::var("RUNTIME").unwrap_or_default(),
            endpoints,
        })
    }

    /// A declared endpoint's value.
    ///
    /// # Errors
    /// A variable the probe did not declare.
    pub fn endpoint(&self, var: &str) -> crate::Result<&str> {
        self.endpoints
            .iter()
            .find(|(k, _)| k == var)
            .map(|(_, v)| v.as_str())
            .ok_or_else(|| format!("{var} is not a declared endpoint of this probe").into())
    }
}

/// A variable the operator names (a key, a name): the value, or an error naming the
/// variable when it is unset or empty. THE ONLY way a probe reads the environment — no
/// default is possible, so no host or key can be guessed (`clippy.toml` bans `env::var`
/// in the probe crate). A URL is read through [`Ctx::endpoint`] instead.
///
/// # Errors
/// The variable is unset or empty.
pub fn require_env(var: &str) -> crate::Result<String> {
    match std::env::var(var) {
        Ok(v) if !v.is_empty() => Ok(v),
        _ => Err(format!("{var} is unset: the operator names it, nothing is guessed").into()),
    }
}

/// An OPTIONAL tuning knob (a count, a duration, a switch), never a host or a key: the value
/// when it is set and non-empty. The probe picks what an unset knob means; a URL or a key is
/// read through [`Ctx::endpoint`] / [`require_env`] instead.
#[must_use]
pub fn knob(var: &str) -> Option<String> {
    std::env::var(var).ok().filter(|v| !v.is_empty())
}

/// The probe PROCESS: run `probe` on a fresh runtime, print its verdict, and
/// return the exit code. Asked to stop (the launcher's no-progress stop), it stops every
/// kernel it booted and exits 143.
#[must_use]
pub fn main(probe: &Probe, dir: PathBuf) -> i32 {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("probe {}: no runtime: {e}", probe.id);
            return 1;
        }
    };
    rt.block_on(async {
        tokio::spawn(async {
            crate::oslayer::stop_requested().await;
            crate::host::stop_all().await;
            std::process::exit(143);
        });
        let ctx = match Ctx::from_env(probe, dir) {
            Ok(c) => c,
            Err(e) => {
                println!("probe error: {e}");
                return 1;
            }
        };
        match (probe.run)(ctx).await {
            Ok(outcome) => {
                println!("{}", outcome.line());
                outcome.code()
            }
            Err(e) => {
                println!("probe error: {e}");
                1
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(_: Ctx) -> ProbeFuture {
        Box::pin(async { Ok(Outcome::Pass(String::new())) })
    }

    #[test]
    fn endpoints_are_declared_and_set() {
        let p = Probe {
            id: "x",
            endpoints: &["E2E_UNIT_NEVER_SET_ENDPOINT"],
            roster: &[],
            run: nothing,
        };
        let e = Ctx::from_env(&p, PathBuf::new()).unwrap_err().to_string();
        assert!(e.contains("E2E_UNIT_NEVER_SET_ENDPOINT"), "{e}");
        let p = Probe {
            id: "x",
            endpoints: &[],
            roster: &[],
            run: nothing,
        };
        let c = Ctx::from_env(&p, PathBuf::new()).unwrap();
        assert!(c.endpoint("VLLM_ENDPOINT").is_err());
    }
}
