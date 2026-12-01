//! THE E2E HARNESS — the helpers every probe and the launcher share (#779).
//!
//! * [`verdict`] — the ONE machine verdict line, and [`verdict::Checks`];
//! * [`probe`] — what a probe declares ([`probe::Probe`]) and what it is handed;
//! * [`suite`] — `test.yaml` discovery, selection, order, mutes, the limit env;
//! * [`runner`] — the launcher: lanes, hard stops, run dirs, `SUMMARY.txt`;
//! * [`host`] — a spawned kernel ([`host::HostKernel`]): seed, boot, REST, settles;
//! * [`http`] / [`ws`] — the REST and ws clients the driver speaks;
//! * [`artifacts`] — build + package the kernel the way the release does;
//! * [`oslayer`] — the OS boundary: process groups, locks, temp dirs;
//! * [`mcp`] / [`tui`] — the product binary's two scripted faces: a stdio MCP client
//!   and a keyboard in a PTY (the shell's own rig);
//! * [`lines`] / [`stores`] — `can` lines and the seeded store records;
//! * [`mocks`] — the scripted provider servers (`httpd` is their transport);
//! * [`fixtures`] / [`meter`] — the free memory, backend and connector fixtures; the usage meter;
//! * [`value`] — python-equality and truthiness over JSON values;
//! * [`ai`] — the model side: the plug, the AI connector, the drive loop, scoring.
//! * [`ci`] — the CI checks that drive a built image or OS from outside (container, QEMU);
//! * [`agentic`] — the shared code of the `agentic` and `agentic_advanced` groups.

// The lib is the one place the environment is read (limits, the staged binaries, the
// operator's variables behind `Ctx::endpoint` / `probe::require_env`); `clippy.toml` bans
// it in the probes, which live in the bin crate.
#![allow(clippy::disallowed_methods)]

pub mod agentic;
pub mod ai;
pub mod app;
pub mod artifacts;
pub mod coding;
pub mod fixtures;
pub mod gym;
pub mod browser;
pub mod build_out;
pub mod ci;
pub mod cdp;
pub mod host;
pub mod http;
pub mod kernel_fx;
pub mod lines;
pub mod mcp;
pub mod meter;
pub mod mocks;
pub mod oslayer;
pub mod probe;
pub mod pyexec;
pub mod runner;
pub mod stores;
pub mod suite;
pub mod tui;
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

/// The `e2e/` dir this binary was built from, checked by its `.e2e-root` marker. A
/// probe is compiled in, so the tree it runs against is the tree it was built from.
///
/// # Panics
/// When the marker is gone (the build tree moved): nothing could run correctly.
#[must_use]
pub fn e2e_root() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let d = oslayer::absolute(&d);
    assert!(d.join(".e2e-root").is_file(), "no .e2e-root in {}", d.display());
    d
}

/// The repo root (`e2e/..`).
#[must_use]
pub fn repo_root() -> PathBuf {
    e2e_root().parent().expect("e2e/ sits in the repo").to_path_buf()
}
