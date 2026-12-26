//! The process machinery of the io family — what the exec bridge and `py_agent`
//! share, kept apart from both bundles.
//!
//! - [`spawn`] starts a command with a control socket on an inherited fd; the OS half
//!   (sessions, Job Objects, PTYs, the socket pair) is [`sys`];
//! - [`jobs`] is the job table (kept on the kernel) and the pump that reads a job's
//!   output and reaps it;
//! - [`pty`] is a terminal job: the ring a re-attaching viewer replays, flow control,
//!   `write` / `resize` / `ack` / `output` / `paste_image`;
//! - [`tail`] reads a job's output so far; [`monitor`] tells an agent when a running
//!   job prints something it watches for;
//! - [`mail`] holds the verbs a running program declared for its agent;
//! - [`relay`] serves the child's control socket.
//!
//! A bundle decides WHAT may run and who is told; this crate runs it.

use fantastic_kernel::refusal::{refusal, with, NOT_FOUND};
use fantastic_kernel::TaskId;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Map, Value};

pub mod jobs;
pub mod last_cmd;
pub mod mail;
pub mod monitor;
pub mod pty;
pub mod relay;
pub mod spawn;
pub mod sys;
pub mod tail;

#[cfg(test)]
mod tests;

/// Which stream of a job's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
    /// Both (a PTY job has one stream).
    Both,
}

impl Stream {
    /// The stream's name as a job row spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Stream::Stdout => "stdout",
            Stream::Stderr => "stderr",
            Stream::Both => "both",
        }
    }
}

/// The image formats a pasted image may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
pub enum Mime {
    /// PNG.
    #[serde(rename = "image/png")]
    Png,
    /// JPEG.
    #[serde(rename = "image/jpeg")]
    Jpeg,
    /// GIF.
    #[serde(rename = "image/gif")]
    Gif,
    /// WebP.
    #[serde(rename = "image/webp")]
    Webp,
}

impl Mime {
    /// The file extension its scratch file carries.
    #[must_use]
    pub fn ext(self) -> &'static str {
        match self {
            Mime::Png => "png",
            Mime::Jpeg => "jpg",
            Mime::Gif => "gif",
            Mime::Webp => "webp",
        }
    }
}

/// A job named by a caller: the kernel task id it names.
pub struct JobRef {
    /// The kernel task id it names.
    pub id: TaskId,
}

impl JobRef {
    /// The job a call named by its task id.
    pub fn of(id: i64) -> Self {
        Self { id: TaskId(id) }
    }

    /// This agent's row for the named job, when there is one. A job of ANOTHER
    /// agent is not found, exactly like a job that never existed.
    pub fn find<'a>(
        &self,
        g: &'a indexmap::IndexMap<jobs::JobKey, jobs::Job>,
        owner: &fantastic_kernel::AgentId,
    ) -> Option<&'a jobs::Job> {
        g.get(&(owner.clone(), self.id))
    }
}

/// The `not_found` refusal naming `jid` as it was sent.
pub fn no_such_job(jid: &JobRef) -> Value {
    let mut v = refusal(
        NOT_FOUND,
        REFUSALS.render("no_job", &[("job", &jid.id.0.to_string())]),
    );
    with(&mut v, "job_id", json!(jid.id.0));
    v
}

/// 4 bytes of OS CSPRNG as 8 hex characters. It names a pasted image's scratch
/// file; a JOB's id is its kernel task id, never this. A failure is FATAL — there is
/// no second source.
pub fn rand_hex8() -> String {
    let mut buf = [0u8; 4];
    fantastic_kernel::lifecycle::fill_random(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// The child's WHOLE environment, from a record: the kernel env vars named in
/// `inherit_env` (nothing by default; `["*"]` = every one — the operator's
/// wildcard), then the record's `env` extras. Nothing else leaks in — the kernel's
/// `.env` keys reach a child only when the operator names them.
pub fn child_env(meta: &Map<String, Value>) -> Map<String, Value> {
    let names: Vec<String> = meta
        .get("inherit_env")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut env = Map::new();
    if names.iter().any(|n| n == "*") {
        for (k, v) in std::env::vars() {
            env.insert(k, json!(v));
        }
    } else {
        for n in &names {
            if let Ok(v) = std::env::var(n) {
                env.insert(n.clone(), json!(v));
            }
        }
    }
    // What the OS itself needs in every process (`sys::OS_ENV`: nothing on unix,
    // `SYSTEMROOT` on Windows) comes down from the kernel's env even when
    // `inherit_env` leaves it out; the record's `env` still has the last word.
    for n in sys::OS_ENV {
        if !env.contains_key(*n) {
            if let Ok(v) = std::env::var(n) {
                env.insert((*n).to_string(), json!(v));
            }
        }
    }
    if let Some(extra) = meta.get("env").and_then(Value::as_object) {
        for (k, v) in extra {
            env.insert(k.clone(), v.clone());
        }
    }
    env
}

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
