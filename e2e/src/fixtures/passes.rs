//! ONE PASS OF AN AI AGENT, from the wire (#795).
//!
//! A `send` to an AI agent is acked once its message is stored (`{accepted, re}`); the
//! answer is the agent's own row, written when its pass ends. [`run_pass`] sends, follows
//! the agent's `status` events over the ws face until the pass ends (`done` or
//! `failed`), and reads what the pass left: `response` (the answer row's text) or
//! `error` (the `failed` status's reason).

use crate::host::HostKernel;
use crate::ws::{Next, WsWatcher};
use crate::Result;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

/// One agent's events over the ws face, collected in a task. LIVE before [`Watch::start`]
/// returns: the watch is acked by an echoed marker, never by a sleep.
pub struct Watch {
    seen: Arc<Mutex<Vec<Value>>>,
    /// Woken on every filed event (and when the socket closes): waits move on the
    /// moment their event lands, never on a poll.
    arrived: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Watch {
    /// Watch `aid` on the kernel at `port`.
    ///
    /// # Errors
    /// A refused upgrade, or a watch that never came live.
    pub async fn start(port: u16, aid: &str) -> Result<Self> {
        Self::start_tapped(port, aid, |_| {}).await
    }

    /// [`Watch::start`], and `tap` sees each event as it arrives (before it is filed):
    /// what a follower of an agent's passes feeds on.
    ///
    /// # Errors
    /// As [`Watch::start`].
    pub async fn start_tapped(
        port: u16,
        aid: &str,
        tap: impl Fn(&Value) + Send + 'static,
    ) -> Result<Self> {
        let mut w = WsWatcher::connect(port, aid, true).await?;
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let arrived = Arc::new(Notify::new());
        let (s2, a2) = (seen.clone(), arrived.clone());
        let task = tokio::spawn(async move {
            loop {
                match w.next_event(Duration::from_secs(1)).await {
                    Next::Event(ev) => {
                        tap(&ev);
                        s2.lock().expect("watch").push(ev);
                        a2.notify_waiters();
                    }
                    Next::Quiet => {}
                    Next::Closed => {
                        a2.notify_waiters();
                        break;
                    }
                }
            }
        });
        Ok(Self {
            seen,
            arrived,
            task,
        })
    }

    /// Every event so far.
    #[must_use]
    pub fn snapshot(&self) -> Vec<Value> {
        self.seen.lock().expect("watch").clone()
    }

    /// The events of one kind, so far.
    #[must_use]
    pub fn of(&self, kind: &str) -> Vec<Value> {
        self.snapshot()
            .into_iter()
            .filter(|e| e["type"] == kind)
            .collect()
    }

    /// Wait (bounded) until some event satisfies `pred`.
    pub async fn wait(&self, pred: impl Fn(&Value) -> bool, timeout: f64) -> bool {
        self.wait_all(|seen| seen.iter().any(&pred), timeout).await
    }

    /// Wait (bounded) until the events so far satisfy `pred`: re-read on each event
    /// as it lands. `timeout` is the failure guard, never the normal path.
    pub async fn wait_all(&self, pred: impl Fn(&[Value]) -> bool, timeout: f64) -> bool {
        let end = tokio::time::Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
        loop {
            // ARMED BEFORE THE READ: an event filed between the read and the wait
            // still wakes it
            let arrived = self.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            if pred(&self.seen.lock().expect("watch")) {
                return true;
            }
            if tokio::time::timeout_at(end, arrived).await.is_err() {
                return false;
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What a pass left.
#[derive(Debug, Clone)]
pub struct PassOut {
    /// The send's settled answer.
    pub ack: Value,
    /// The answer row's text, when the pass wrote one.
    pub response: Option<String>,
    /// Why the pass failed (or never ended), when it did.
    pub error: Option<String>,
    /// The agent's events up to the end of the pass.
    pub events: Vec<Value>,
}

impl PassOut {
    /// `str(out)` as a note quotes it, cut to `n` characters.
    #[must_use]
    pub fn note(&self, n: usize) -> String {
        let v = json!({"ack": self.ack, "response": self.response, "error": self.error, "events": self.events.len()});
        crate::value::cut(&v.to_string(), n)
    }

    /// The whole outcome as JSON text (what a `"500" in json.dumps(out)` check reads).
    #[must_use]
    pub fn dump(&self) -> String {
        json!({"ack": self.ack, "response": self.response, "error": self.error, "events": self.events}).to_string()
    }

    /// Did the pass fail (an error is set)?
    #[must_use]
    pub fn failed(&self) -> bool {
        self.error.as_deref().is_some_and(|e| !e.is_empty())
    }
}

/// The `done` / `failed` status that ends a pass.
#[must_use]
pub fn ended(events: &[Value]) -> Option<usize> {
    events
        .iter()
        .position(|e| e["type"] == "status" && (e["phase"] == "done" || e["phase"] == "failed"))
}

/// [`ended`], of a pass started at or after `t0` (unix seconds): the `done` of a pass
/// that was already running when the watch came live is not this send's end.
#[must_use]
pub fn ended_since(events: &[Value], t0: f64) -> Option<usize> {
    events.iter().position(|e| {
        e["type"] == "status"
            && (e["phase"] == "done" || e["phase"] == "failed")
            && e["detail"]["started_at"].as_f64().is_none_or(|t| t >= t0)
    })
}

/// `payload` sent to `aid`; its pass followed to its end, bounded by `bound` seconds.
///
/// # Errors
/// A transport failure of the send or the history read.
pub async fn run_pass(hk: &HostKernel, aid: &str, payload: Value, bound: f64) -> Result<PassOut> {
    // live before the send: a pass that fails at once emits its `failed` right away
    let log = Watch::start(hk.port, aid).await?;
    let t0 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let ack = hk.send(aid, payload).await?;
    if ack["accepted"] == true {
        log.wait_all(|seen| ended_since(seen, t0).is_some(), bound)
            .await;
    }
    let seen = log.snapshot();
    drop(log);
    let at = ended_since(&seen, t0);
    let upto = at.map_or(seen.len(), |i| i + 1);
    let mut out = PassOut {
        ack: ack.data.clone(),
        response: None,
        error: None,
        events: seen[..upto].to_vec(),
    };
    if ack["accepted"] != true {
        out.error = Some(ack.data.to_string());
        return Ok(out);
    }
    match at {
        None => out.error = Some(format!("the pass did not end in {bound}s")),
        Some(i) if seen[i]["phase"] == "failed" => {
            let d = &seen[i]["detail"];
            out.error = Some(if crate::value::truthy(d) {
                d.to_string()
            } else {
                seen[i].to_string()
            });
        }
        Some(_) => {}
    }
    if at.is_some() {
        // the pass's answer row lands a beat after its end: wait on the flusher's marker
        // (every row minted before it is in the store), never on a beat; 5 s the guard
        hk.flushed(Duration::from_secs(5)).await?;
    }
    let re = ack["re"].as_i64().unwrap_or(0);
    let h = hk
        .send(aid, json!({"type": "history", "limit": 500}))
        .await?;
    let answer = h["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .rfind(|r| r["role"] == "assistant" && r["id"].as_i64().unwrap_or(0) > re);
    if let Some(r) = answer {
        let pick = |k: &str| r[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        out.response = Some(pick("content").or_else(|| pick("head")).unwrap_or_default());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_ends_at_done_or_failed() {
        let ev = vec![
            json!({"type": "status", "phase": "thinking"}),
            json!({"type": "part"}),
            json!({"type": "status", "phase": "failed", "detail": {"error": "x"}}),
            json!({"type": "status", "phase": "done"}),
        ];
        assert_eq!(ended(&ev), Some(2));
        assert_eq!(ended(&ev[..2]), None);
        let late = vec![
            json!({"type": "status", "phase": "done", "detail": {"started_at": 9.0}}),
            json!({"type": "status", "phase": "failed", "detail": {"started_at": 11.0}}),
        ];
        assert_eq!(ended_since(&late, 10.0), Some(1));
        let out = PassOut {
            ack: json!({}),
            response: None,
            error: Some("e".into()),
            events: vec![],
        };
        assert!(out.failed());
    }
}
