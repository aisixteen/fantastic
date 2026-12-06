//! THE AGENTIC GROUPS' SHARED CODE (#779 wave 3b) — what `tests/agentic/` and
//! `tests/agentic_advanced/` put on a spawned kernel and score, one module per test (or per
//! pair of tests that share a fixture), the probe itself a thin `PROBE` over its module.
//!
//! Every module exposes a `play`-style function taking the kernel [`common::Env`] and the
//! plug ([`crate::ai::backends::Backend`]) so the SAME code runs a real model (the
//! probe) and a scripted one (the `harness/E26x_agentic_*` free tests, the replacement of
//! the Python `selftest.py` and of the model-less validation of a model test).

pub mod common;

pub mod build;
pub mod docs;
pub mod plan;

pub mod subai;

pub mod inquiry;
pub mod multisubai;
pub mod pause;
pub mod self_complete;

pub mod groups;
pub mod new_tool;
pub mod pricing;
pub mod self_managed;
