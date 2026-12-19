//! THE E2E HARNESS — the helpers every probe and the launcher share (#779).
//!
//! * [`verdict`] — the ONE machine verdict line, and [`verdict::Checks`];
//! * [`probe`] — what a probe declares ([`probe::Probe`]) and what it is handed;
//! * [`Harness`] — what a binary runs: its repo, test roots and kernel ([`init`]);
//! * [`probe_registry`] — the `build.rs` generator of a binary's probe registry;
//! * [`suite`] — `test.yaml` discovery, selection, order, mutes, the limit env;
//! * [`runner`] — the launcher: lanes, no-progress stops, run dirs, `SUMMARY.txt`;
//! * [`host`] — a spawned kernel ([`host::HostKernel`]): seed, boot, REST, settles;
//! * [`http`] / [`ws`] — the REST and ws clients the driver speaks;
//! * [`artifacts`] — build + package the kernel the way the release does;
//! * [`oslayer`] — the OS boundary: process groups, locks, temp dirs;
//! * [`mcp`] / [`tui`] — the product binary's two scripted faces: a stdio MCP client
//!   and a keyboard in a PTY (the shell's own rig);
//! * [`lines`] / [`stores`] — `can` lines and the seeded store records;
//! * [`mocks`] — the scripted provider servers (`httpd` is their transport);
//! * [`fixtures`] — the free memory, backend and connector fixtures;
//! * [`value`] — equality and truthiness over JSON values;
//! * [`ai`] — the model side: the plug, the AI connector, the drive loop, scoring.
//! * [`ci`] — the CI checks that drive a built image or OS from outside (container, QEMU);
//! * [`agentic`] — the shared code of the `agentic` and `agentic_advanced` groups.
//! * [`ui`] — the semantic UI driver: the only code that knows the page's markup (#921).

// The lib is the one place the environment is read (limits, the staged binaries, the
// operator's variables behind `Ctx::endpoint` / `probe::require_env`); `clippy.toml` bans
// it in the probes, which live in the bin crate.
#![allow(clippy::disallowed_methods)]

pub mod agentic;
pub mod ai;
pub mod app;
pub mod artifacts;
pub mod browser;
pub mod build_out;
pub mod capture;
pub mod cdp;
pub mod ci;
pub mod coding;
pub mod fetch;
pub mod fixtures;
pub mod fswatch;
pub mod group;
pub mod gym;
pub mod host;
pub mod http;
pub mod kernel_fx;
pub mod lines;
pub mod mcp;
pub mod mocks;
pub mod oslayer;
pub mod probe;
pub mod probe_registry;
pub mod pyexec;
pub mod rerun;
pub mod runner;
pub mod scenarios;
pub mod stores;
pub mod suite;
pub mod system_blocks;
pub mod tui;
pub mod ui;
pub mod ui_registry;
pub mod value;
pub mod verdict;
pub mod webdriver;
pub mod ws;

/// One error type for the harness: a probe or the launcher that cannot go on
/// says why, and the probe then prints no verdict (`no verdict`, never a fail).
pub type Error = Box<dyn std::error::Error + Send + Sync>;
/// [`Error`]'s result.
pub type Result<T> = std::result::Result<T, Error>;

use std::path::PathBuf;
use std::sync::OnceLock;

/// WHAT ONE HARNESS BINARY RUNS — set once by the binary ([`init`]) before anything
/// reads it. Base's binary sets [`Harness::base`]; another repo's binary (a product
/// over base's kernel) sets its own repo, test roots and kernel build, and runs the
/// same launcher and probes with nothing copied.
#[derive(Debug, Clone)]
pub struct Harness {
    /// The repo the test dirs are relative to: a probe's [`probe::Ctx::repo`], the
    /// registry's keys, the kernel build's cwd.
    pub repo: PathBuf,
    /// The harness dir: `runs/<stamp>/` (the logs) goes under it, probes run in it.
    pub e2e: PathBuf,
    /// The test roots, repo-relative (`<root>/<group>/<id>/test.yaml`).
    pub test_roots: Vec<String>,
    /// The plug configs dir (`sampling.default.json`, the local `sampling.json`).
    pub backends: PathBuf,
    /// How the kernel under test is staged.
    pub kernel: artifacts::Kernel,
}

impl Harness {
    /// Base's own: the `e2e/` dir this crate was built from, base's three test roots,
    /// the packaged kernel. Nothing is read here: a subcommand run away from its build
    /// tree (`app-smoke` in a bare container) never touches it; [`harness`] checks the
    /// tree's `.e2e-root` marker at the first read.
    #[must_use]
    pub fn base() -> Self {
        let e2e = crate_root();
        let repo = e2e
            .parent()
            .map_or_else(|| e2e.clone(), std::path::Path::to_path_buf);
        Self {
            repo,
            backends: e2e.join("backends"),
            e2e,
            test_roots: probe_registry::BASE_ROOTS
                .iter()
                .map(|r| (*r).to_string())
                .collect(),
            kernel: artifacts::Kernel::Packaged,
        }
    }

    /// Another repo's harness: its repo, its harness dir, its test roots and its
    /// kernel build; the plug configs are base's own ([`crate_root`]`/backends`), so
    /// nothing is copied (set `backends` to override).
    #[must_use]
    pub fn product(
        repo: PathBuf,
        e2e: PathBuf,
        test_roots: Vec<String>,
        kernel: artifacts::Kernel,
    ) -> Self {
        Self {
            repo,
            e2e,
            test_roots,
            backends: crate_root().join("backends"),
            kernel,
        }
    }
}

static HARNESS: OnceLock<Harness> = OnceLock::new();

/// Set this process's harness — the binary's first act.
///
/// # Errors
/// When it is already set (by an earlier [`init`], or read before one).
pub fn init(h: Harness) -> Result<()> {
    HARNESS
        .set(h)
        .map_err(|_| "the harness is already set: init it once, before anything reads it".into())
}

/// This process's harness: the one [`init`] set (a lib unit test, which has no binary
/// to set it, gets base's).
///
/// # Panics
/// Read before [`init`] (outside the lib's own unit tests): a binary that forgot it
/// would otherwise run against base's tree. Base's harness read from a moved build tree
/// (its `.e2e-root` marker gone): nothing could run correctly.
#[must_use]
pub fn harness() -> &'static Harness {
    #[cfg(test)]
    let h = HARNESS.get_or_init(Harness::base);
    #[cfg(not(test))]
    let h = HARNESS
        .get()
        .expect("no harness: the binary calls fantastic_e2e::init first");
    if h.e2e == crate_root() {
        assert!(
            h.e2e.join(".e2e-root").is_file(),
            "no .e2e-root in {}",
            h.e2e.display()
        );
    }
    h
}

/// The dir this crate was built from — its own data (`backends/`) ships there.
#[must_use]
pub fn crate_root() -> PathBuf {
    oslayer::absolute(&PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// The harness dir ([`Harness::e2e`]).
#[must_use]
pub fn e2e_root() -> PathBuf {
    harness().e2e.clone()
}

/// The repo root ([`Harness::repo`]).
#[must_use]
pub fn repo_root() -> PathBuf {
    harness().repo.clone()
}
