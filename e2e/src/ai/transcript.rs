//! WHAT THE MODEL SAID — read from the agent's own durable history.
//!
//! Over a wire there is nothing to wrap: the kernel is another program on the other
//! side of a socket, so the transcript is the agent's ROWS in the memory store (the
//! same rows the kernel walks), read from the store's `dump`. They are not the same
//! facts as a wrapped provider's, and pretending otherwise would be the bug:
//!
//! * OVER A WIRE: completion only — what the agent EMITTED, never what the model was
//!   GIVEN (the system block is assembled inside the kernel). [`Transcript::sees_prompt`]
//!   says so rather than letting an empty box read as an empty block;
//! * `n` counts ASSISTANT passes; kernel-authored messages (a routed reply's header)
//!   are user-role and never counted as passes.
//!
//! Scoring never reads the prompt: every probe counts tool-call envelopes in the
//! ASSISTANT text.

use super::memstore;
use super::proxy::boxed;
use crate::host::HostKernel;
use crate::Result;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The unforced read's cadence. A pass's END EVENT forces the read of its row (the
/// drive loop); this catches rows tied to no pass end of the followed agent (a peer's
/// or the user's). A store dump more often than this only burns requests.
pub const POLL_EVERY: Duration = Duration::from_secs(1);
/// A poll is a status check, not the work: past this it counts as no new pass.
pub const POLL_BOUND: Duration = Duration::from_secs(30);

/// The agent's transcript.
#[derive(Debug)]
pub struct Transcript {
    /// The agent whose rows are read.
    pub aid: String,
    /// The client the driven conversation is for (the drive loop sets it).
    pub client_id: String,
    /// Passes that have LANDED (assistant rows), not passes started.
    pub n: usize,
    /// One entry per landed pass: the assistant text of that pass. Append-only: history
    /// is never trimmed, so what is recorded cannot change under a reader.
    pub transcript: Vec<String>,
    seen_user: usize,
    /// Rows the agent held before this watch began (a PLANTED past, a kept store): not
    /// the model's passes, so never counted, scored or printed as such.
    base_id: i64,
    past_pass: bool,
    last_poll: Option<Instant>,
    /// The `· request` line of each landed pass ([`super::halt`]).
    requests: super::halt::Requests,
    /// Appended by whatever notices a runaway; non-empty aborts the run. Shared with
    /// the connection's own tripwires (a failed pass, a context too small).
    pub trips: Arc<Mutex<Vec<String>>>,
}

impl Transcript {
    /// A transcript of `aid`, empty.
    #[must_use]
    pub fn new(aid: &str) -> Self {
        Self {
            aid: aid.to_string(),
            client_id: "probe".to_string(),
            n: 0,
            transcript: Vec::new(),
            seen_user: 0,
            base_id: 0,
            past_pass: false,
            last_poll: None,
            requests: super::halt::Requests::new(aid),
            trips: Arc::default(),
        }
    }

    /// Read the rows again (at most once a second unless `force`) and take what
    /// landed since: print both sides, count one.
    ///
    /// # Errors
    /// None: a failed poll is no new pass.
    pub async fn refresh(&mut self, k: &HostKernel, force: bool) -> Result<()> {
        if !force && self.last_poll.is_some_and(|t| t.elapsed() < POLL_EVERY) {
            return Ok(());
        }
        self.last_poll = Some(Instant::now());
        // BOUNDED: a poll that fails or stalls is no new pass — the loop keeps counting
        // rather than inherit the driver's 300 s default.
        match tokio::time::timeout(POLL_BOUND, memstore::rows_of(k, &self.aid, false)).await {
            Ok(Ok(rows)) => {
                self.take(&rows);
                for line in self.requests.take(&rows) {
                    println!("{line}");
                }
            }
            Ok(Err(e)) => println!("  ** transcript poll failed (no new pass): {e} **"),
            Err(_) => println!(
                "  ** transcript poll took over {}s (no new pass) **",
                POLL_BOUND.as_secs()
            ),
        }
        Ok(())
    }

    /// Take `rows` as the agent's past: what it holds when the watch begins. Passes and
    /// messages among them are not the model's work of this run — a planted history's
    /// assistant rows must not count toward `MAX_PASSES` or the no-progress cap.
    pub fn baseline(&mut self, rows: &[Value]) {
        let msgs = rows.iter().filter(|m| {
            !m["kind"]
                .as_str()
                .is_some_and(|k| memstore::BOOKKEEPING.contains(&k))
        });
        self.base_id = msgs
            .clone()
            .filter_map(|m| m["id"].as_i64())
            .max()
            .unwrap_or(0);
        self.past_pass = msgs.into_iter().any(|m| m["role"] == "assistant");
    }

    /// Did the agent hold a past of its own passes when the watch began? Over a planted
    /// past the work begins with the agent's boot (a context rebuild), before any pass of
    /// this run has landed: the chain is already live.
    #[must_use]
    pub fn has_past(&self) -> bool {
        self.past_pass
    }

    /// Fold `rows` (the agent's rows, oldest first) into the transcript.
    pub fn take(&mut self, rows: &[Value]) {
        // the past is skipped by the highest row id it held, not by count: a row of the
        // past that is folded away later cannot shift what counts as this run's
        let msgs: Vec<&Value> = rows
            .iter()
            .filter(|m| {
                !m["kind"]
                    .as_str()
                    .is_some_and(|k| memstore::BOOKKEEPING.contains(&k))
            })
            .filter(|m| m["id"].as_i64().is_none_or(|i| i > self.base_id))
            .collect();
        // PRINT BOTH SIDES, count ONE: a routed reply arrives as a USER message, and
        // without showing it there is no way to tell "the model got its answer and chose
        // to stop" from "the answer never came back".
        let incoming: Vec<String> = msgs
            .iter()
            .filter(|m| m["role"] == "user")
            .map(|m| text_of(&m["content"]))
            .collect();
        if incoming.len() > self.seen_user {
            for t in &incoming[self.seen_user..] {
                boxed("-- USER ->", t, "<");
            }
            self.seen_user = incoming.len();
        }
        let passes: Vec<String> = msgs
            .iter()
            .filter(|m| m["role"] == "assistant")
            .map(|m| text_of(&m["content"]))
            .collect();
        if passes.len() > self.transcript.len() {
            let first = self.transcript.len();
            for (i, t) in passes[first..].iter().enumerate() {
                self.transcript.push(t.clone());
                self.n = self.transcript.len();
                // PRINT THE PASS: without this a wire run's log carries a verdict and
                // nothing to explain it.
                boxed(&format!("-- pass {} - ASSISTANT <-", first + i + 1), t, ">");
            }
        }
    }

    /// Every pass joined — what the probes' scoring regexes read.
    #[must_use]
    pub fn text(&self) -> String {
        self.transcript.concat()
    }

    /// False: the system block is assembled INSIDE the kernel and never crosses this
    /// face, so it cannot be inspected here. Reported honestly rather than guessed at.
    #[must_use]
    pub fn sees_prompt(&self) -> bool {
        false
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(passes: &[&str]) -> Vec<Value> {
        let mut out = vec![
            json!({"id": 1, "role": "user", "content": "task"}),
            json!({"id": 2, "kind": "view", "ids": []}),
        ];
        for (i, p) in passes.iter().enumerate() {
            out.push(json!({"id": 10 + 2 * i, "role": "assistant", "content": p}));
            out.push(
                json!({"id": 11 + 2 * i, "role": "user", "content": format!("[reply to {i}]")}),
            );
        }
        out
    }

    #[test]
    fn a_planted_past_is_not_the_models_passes() {
        let mut t = Transcript::new("ai");
        // a planted past: four assistant rows and their replies, before the watch begins
        t.baseline(&rows(&["p1", "p2", "p3", "p4"]));
        t.take(&rows(&["p1", "p2", "p3", "p4"]));
        assert_eq!(
            (t.n, t.text()),
            (0, String::new()),
            "the past is no pass of this run"
        );
        // the model's own pass lands after it
        t.take(&rows(&["p1", "p2", "p3", "p4", "mine"]));
        assert_eq!((t.n, t.text()), (1, "mine".to_string()));
    }

    #[test]
    fn passes_are_counted_by_assistant_rows_and_never_rebound() {
        let mut t = Transcript::new("ai");
        t.take(&rows(&[]));
        assert_eq!((t.n, t.text()), (0, String::new()));
        t.take(&rows(&["one"]));
        assert_eq!((t.n, t.transcript.clone()), (1, vec!["one".to_string()]));
        t.take(&rows(&["one", "two"]));
        t.take(&rows(&["one", "two"]));
        assert_eq!((t.n, t.text()), (2, "onetwo".to_string()));
        assert!(!t.sees_prompt());
    }
}
