//! SHARED FIXTURE PIECES of the kernel-group probes (#779 wave 2a): bounded polling,
//! the way a probe reads a mock's recorded passes, and an agent's record. One probe's
//! own helpers live in its `probe.rs`; a piece two probes need lives here.

pub mod dialects;
pub mod pyexec;
pub mod relay;
pub mod sqlite_kill;

use crate::host::HostKernel;
use crate::lines::is_unknown;
use crate::mocks::{Mock, Request};
use crate::Result;
use serde_json::{json, Value};
use std::future::Future;
use std::time::Duration;

/// Run `f` until it yields `Some`, every `step`, bounded by `bound`; `None` on the
/// deadline. `f` is awaited at least once.
///
/// # Errors
/// Whatever `f` returns.
pub async fn poll<T, F, Fut>(bound: Duration, step: Duration, mut f: F) -> Result<Option<T>>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<T>>>,
{
    let end = tokio::time::Instant::now() + bound;
    loop {
        if let Some(v) = f().await? {
            return Ok(Some(v));
        }
        if tokio::time::Instant::now() >= end {
            return Ok(None);
        }
        // NO EVENT: `f` reads the kernel (a call, ps, a dump) or the disk; a closure carries no event. A probe with an event (a mock's arrivals, a ws watch) waits on it
        tokio::time::sleep(step).await;
    }
}

/// `f()` until it holds, every 50 ms, bounded by `bound`.
///
/// # Errors
/// Whatever `f` returns.
pub async fn until<F, Fut>(bound: Duration, mut f: F) -> Result<bool>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool>>,
{
    let end = tokio::time::Instant::now() + bound;
    loop {
        if f().await? {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= end {
            return Ok(false);
        }
        // NO EVENT: as `poll`: `f` reads state with no push to the run
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Wait until `m` has recorded at least `n` passes (60 s bound is the usual `bound`);
/// returns whatever it has when the bound ends. EVENT-DRIVEN: re-read on each request
/// the mock records ([`Mock::until`]); `bound` is the failure guard.
pub async fn passes_at_least(m: &Mock, n: usize, bound: Duration) -> Vec<Request> {
    m.until(|m| m.pass_count() >= n, bound).await;
    m.passes()
}

/// Wait until each of `ids` is quiet (no task in `ps`, no pass in flight), bounded. A chat
/// that still boots stores a message and runs nothing, which looks quiet: a chat answers
/// `inquiries` at the end of its boot, the pass over what came meanwhile started.
///
/// # Errors
/// A transport failure.
pub async fn idle(hk: &HostKernel, ids: &[&str], bound: Duration) -> Result<bool> {
    for id in ids {
        // an agent that is no chat has no such verb and refuses it at once
        hk.send(id, json!({"type": "inquiries"})).await?;
    }
    until(bound, || async { hk.quiet(ids).await }).await
}

/// `aid`'s record (reflect); `{}` on the unknown answer (a missing id).
///
/// # Errors
/// A transport failure.
pub async fn record(hk: &HostKernel, aid: &str) -> Result<Value> {
    let r = hk.send(aid, json!({"type": "reflect"})).await?;
    Ok(if !r.is_object() || is_unknown(&r, aid) {
        json!({})
    } else {
        r.data
    })
}

/// The text of a message `content` (a string, or JSON text of anything else).
#[must_use]
pub fn content_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The messages of a pass body (chat completions).
#[must_use]
pub fn messages(pass: &Request) -> Vec<Value> {
    pass.body
        .as_ref()
        .and_then(|b| b["messages"].as_array().cloned())
        .unwrap_or_default()
}

/// The last user message of a pass, as text (`""` when none).
#[must_use]
pub fn last_user(pass: &Request) -> String {
    messages(pass)
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .map(|m| content_text(&m["content"]))
        .unwrap_or_default()
}
