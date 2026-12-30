//! THE DRIVE LOOP — send the task and run until the chain ends, stalls, or trips.
//!
//! THE HARNESS DOES NOT ANSWER QUESTIONS. The human is an AGENT (`user_probe`) with an
//! id, a record, a gate and ledger rows — the model calls it, the answer comes back
//! later under its pid, and a fixture chooses what the human says by writing that
//! agent's `answer` field.
//!
//! EVERYTHING IS ASYNC (#795): the task's send answers its ACK once the task is stored;
//! the work is the AI's passes, followed off its own events and read off its rows.
//! Every wait is bounded: the loop ends on the chain's end, `idle`, a cap or a trip.

use super::connect::Connected;
use super::passes::{at_work, live_tasks, ps_rows, ChainEnd, SEND_CEILING, TICK};
use super::proxy::distinct_calls;
use super::wire;
use crate::host::HostKernel;
use crate::Result;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The guard on a pass end's flush wait: the flusher writes the pass's row a moment
/// after the end ([`HostKernel::flushed`] ends on its marker row, not on this bound).
const FLUSH_GUARD: Duration = Duration::from_secs(5);

/// What [`drive`] takes beyond the task.
#[derive(Debug, Clone)]
pub struct DriveOpts<'a> {
    /// The client the conversation is for (default `probe`).
    pub client_id: &'a str,
    /// The HUMAN agent that gives the model its work: the task is then a gated
    /// `user -> ai` send with its own ledger row — the wiring production uses. Without
    /// it the task is an OPERATOR injection (`sender=None`, ungated), which no real
    /// deployment has.
    pub via: Option<&'a str>,
}

impl Default for DriveOpts<'_> {
    fn default() -> Self {
        Self {
            client_id: "probe",
            via: None,
        }
    }
}

/// The opening send: the task to the AI, or through the human.
#[must_use]
pub fn opening(aid: &str, task: &str, opts: &DriveOpts<'_>) -> (String, Value) {
    let send = json!({"type": "send", "text": task, "client_id": opts.client_id});
    match opts.via {
        Some(via) => (
            via.to_string(),
            json!({"type": "send", "target": aid, "payload": send}),
        ),
        None => (aid.to_string(), send),
    }
}

/// The opening's answer: through the human, its send succeeds as its own call and the
/// AI's answer — a refusal included — rides inside as `{sent, result}`.
#[must_use]
pub fn first_answer(first: Value, via: bool) -> Value {
    if via && first.is_object() && first["result"].is_object() {
        return first["result"].clone();
    }
    first
}

/// Why the run is cut, or `""` while it is not: a trip first, then no progress, then
/// the pass cap. (The chain's end is `ChainEnd`'s.)
#[must_use]
pub fn cap_reason(
    trips: &[String],
    stale: u64,
    passes: usize,
    no_progress: u64,
    max_passes: u64,
) -> String {
    if let Some(last) = trips.last() {
        return format!("RUNAWAY PASS — {last}");
    }
    if no_progress > 0 && stale >= no_progress {
        return format!("NO_PROGRESS={no_progress} passes with no new call");
    }
    if max_passes > 0 && passes as u64 >= max_passes {
        return format!("MAX_PASSES={max_passes}");
    }
    String::new()
}

/// Send the task and run until the chain ends, stalls, or trips. Returns `""` on a
/// clean end, or the reason the run was cut.
///
/// # Errors
/// A transport failure.
pub async fn drive(
    k: &HostKernel,
    conn: &mut Connected,
    task: &str,
    opts: DriveOpts<'_>,
) -> Result<String> {
    let first = opening(&conn.id, task, &opts);
    drive_from(k, conn, first, opts).await
}

/// [`drive`] from an opening send of the caller's own, `(target, payload)` — e.g. the
/// person's answer to a question the chat holds, a `send` carrying its `re` through the
/// person's leg (`opts.via`).
///
/// # Errors
/// As [`drive`].
pub async fn drive_from(
    k: &HostKernel,
    conn: &mut Connected,
    (target, payload): (String, Value),
    opts: DriveOpts<'_>,
) -> Result<String> {
    let (aid, limits) = (conn.id.clone(), conn.limits.clone());
    // THE TRANSCRIPT FOLLOWS THE DRIVEN CLIENT: a probe driving any other client than
    // the default would otherwise get no transcript checks that match.
    conn.transcript.client_id = opts.client_id.to_string();
    // SURFACE A FAILED SEND — the kernel returns errors, it does not raise.
    let first = first_answer(wire::send(k, &target, payload).await?, opts.via.is_some());
    if let Some(e) = first["error"].as_str().filter(|e| !e.is_empty()) {
        println!("\n  ** FIRST SEND FAILED: {e} **\n");
    }

    let (mut idle, mut last, mut stale, mut seen_calls) = (0.0f64, 0usize, 0u64, None::<usize>);
    let mut capped = String::new();
    let mut held_at: Option<Instant> = None;
    let mut held_since: Option<Instant> = None;
    let mut ender = ChainEnd::new(&aid, Some(conn.pass_watch.clone()));
    // EVENT-DRIVEN: the loop wakes on the AI's next pass phase (its `status` events);
    // TICK is only the grain of the idle clock, whose rules count seconds with NO event.
    let mut phases = conn.pass_watch.subscribe();
    phases.borrow_and_update();
    let mut ends_read = conn.pass_watch.ends();
    let mut woke = Instant::now();
    // THE APP'S OWN COUNT, once a minute and at the end: the provider's `usage` verb
    let mut counted = Instant::now();
    // the first pass's count alone: its prompt is the system block and the task
    let mut first_counted = false;
    while idle < limits.idle {
        if !first_counted && conn.transcript.n >= 1 {
            first_counted = true;
            usage_line(k, &conn.provider_id).await;
        }
        if counted.elapsed() >= USAGE_EVERY {
            counted = Instant::now();
            usage_line(k, &conn.provider_id).await;
        }
        let _ = tokio::time::timeout(Duration::from_secs_f64(TICK), phases.changed()).await;
        // seen BEFORE the read: a phase landing during the read below wakes the next wait
        phases.borrow_and_update();
        let slept = woke.elapsed().as_secs_f64();
        woke = Instant::now();
        // A PASS ENDED: its row lands a beat after the end. Wait on the flusher's marker
        // (every row minted before it is in the store), then read the store ONCE.
        let ends = conn.pass_watch.ends();
        let force = ends > ends_read;
        if force {
            ends_read = ends;
            k.flushed(FLUSH_GUARD).await?;
        }
        conn.transcript.refresh(k, force).await?;
        let calls = distinct_calls(&conn.transcript.transcript);
        let n = conn.transcript.n;
        if Some(calls) != seen_calls {
            seen_calls = Some(calls);
            stale = 0;
        } else if n != last {
            stale += 1;
        }

        // CHAIN DEATH. The per-pass tripwires only fire when a pass LANDS, so a model
        // that simply stops producing passes evades all of them and the run sits out the
        // full idle window before scoring. See `ChainEnd`.
        if n == last && (last > 0 || conn.transcript.has_past()) {
            let (cap, busy) = ender.check(k, &conn.transcript.transcript, idle).await?;
            if !cap.is_empty() {
                capped = cap;
            } else if busy && idle >= 30.0 {
                // A generation IS in flight — that is activity, not idleness. Without
                // this hold, a single long pass (a big write after a big read) could
                // outlive `idle` and the loop would exit SILENTLY mid-generation. Held
                // at 28 so the in-flight check re-runs; a truly hung task still ends via
                // the provider/kernel timeout, after which the cap above fires normally.
                idle = 28.0;
                held_since.get_or_insert_with(Instant::now);
                if held_at.is_none_or(|t: Instant| t.elapsed().as_secs_f64() >= 30.0) {
                    held_at = Some(Instant::now());
                    let rows = live_tasks(k, &aid).await.unwrap_or_default();
                    let rows: Vec<String> = rows
                        .iter()
                        .map(|t| format!("({}, {})", t["agent"], t["verb"]))
                        .collect();
                    println!(
                        "  … held open (not idle): {} · own ps rows=[{}]",
                        conn.pass_watch.describe(),
                        rows.join(", ")
                    );
                }
            }
        }

        // THE HOLD IS BOUNDED: a pass or task that stays live with no new pass for a whole
        // per-send ceiling is a wedged call, not work (the kernel's own ceiling is the
        // same bound); the run is cut and says so, never held to the no-progress stop.
        if let Some(t) = held_since.filter(|t| t.elapsed().as_secs_f64() >= SEND_CEILING) {
            capped = format!(
                "HELD OPEN {:.0}s: a pass or task stayed live and no new pass landed",
                t.elapsed().as_secs_f64()
            );
        }
        let trips = conn.trips();
        let trips = &trips[conn.past_trips.min(trips.len())..];
        let why = cap_reason(trips, stale, n, limits.no_progress, limits.max_passes);
        if !why.is_empty() {
            capped = why;
        }

        if !capped.is_empty() {
            // Cancel through the TASK TABLE — the same ps/cancel an operator would use,
            // addressed to the ROOT because they are kernel verbs.
            let mut tasks = live_tasks(k, &aid).await?;
            // and what the AI started elsewhere (a job): the rows its calls own
            let _ = conn.pass_watch.refresh_calls(k, &aid).await;
            let all = ps_rows(k).await?;
            let own: Vec<Value> = all
                .into_iter()
                .filter(|t| conn.pass_watch.owns(std::slice::from_ref(t)))
                .collect();
            let fresh: Vec<Value> = own
                .into_iter()
                .filter(|t| !tasks.iter().any(|u| u["id"] == t["id"]))
                .collect();
            tasks.extend(fresh);
            for t in tasks {
                let c = k
                    .send("kernel", json!({"type": "cancel", "task_id": t["id"]}))
                    .await?;
                if let Some(e) = c["error"].as_str().filter(|e| !e.is_empty()) {
                    println!("  ** CANCEL REFUSED: {e} **");
                }
            }
            break;
        }

        if n != last {
            last = n;
            idle = 0.0;
            held_since = None;
        } else {
            idle += slept;
        }
        if idle >= limits.idle && capped.is_empty() {
            // AN IN-FLIGHT GENERATION IS NOT IDLE: a long first pass (a cold model, a
            // big write) can outlive the window with no pass landed yet, and walking away
            // mid-generation would score FAIL while the model is still working. A wedged
            // pass is still bounded by the per-send ceiling (`Passes::live` ends at it)
            // and by the kernel's own timeout.
            if conn.pass_watch.live() || at_work(k, &aid).await? {
                println!("  … idle {idle:.0}s but a pass is STILL GENERATING — waiting on");
                idle = 0.0;
                held_since.get_or_insert_with(Instant::now);
            }
        }
    }
    // the passes that landed in the last tick are part of the count the cap names
    conn.transcript.refresh(k, true).await?;
    // a task the model gave up (its `stop` call) is over: the next one starts without its trip
    conn.past_trips = conn.trips().len();
    if !capped.is_empty() {
        println!("\n  ** CAPPED: {capped} · {} passes **", conn.transcript.n);
    }
    usage_line(k, &conn.provider_id).await;
    Ok(capped)
}

/// How often the drive loop prints the app's own usage count.
const USAGE_EVERY: Duration = Duration::from_secs(60);

/// One `  · usage …` line: the provider's own count (requests, tokens, cache read and
/// write, hit rate, cost when the record prices the model) — what the app itself saw
/// the endpoint report, no meter between; the launcher's table is read off these lines
/// ([`super::usage`]). A refused or failed read is printed, never fatal.
async fn usage_line(k: &HostKernel, provider: &str) {
    match wire::send(k, provider, serde_json::json!({"type": "usage"})).await {
        Ok(v) if v.get("error").is_none() => println!("{}", super::usage::line(provider, &v)),
        Ok(v) => println!("  · usage {provider}: refused {v}"),
        Err(e) => println!("  · usage {provider}: failed {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_goes_to_the_ai_or_through_the_human() {
        let o = DriveOpts::default();
        assert_eq!(
            opening("ai", "do it", &o),
            (
                "ai".to_string(),
                json!({"type": "send", "text": "do it", "client_id": "probe"})
            )
        );
        let via = DriveOpts {
            client_id: "unfold",
            via: Some("user"),
        };
        let (t, p) = opening("ai", "do it", &via);
        assert_eq!(t, "user");
        assert_eq!(
            p,
            json!({"type": "send", "target": "ai", "payload": {"type": "send", "text": "do it", "client_id": "unfold"}})
        );
    }

    #[test]
    fn through_the_human_the_ais_answer_rides_inside() {
        let inner = json!({"error": "refused"});
        assert_eq!(
            first_answer(json!({"sent": "ai", "result": inner}), true),
            inner
        );
        let plain = json!({"accepted": true});
        assert_eq!(first_answer(plain.clone(), true), plain);
        assert_eq!(
            first_answer(json!({"result": {"a": 1}}), false),
            json!({"result": {"a": 1}})
        );
    }

    #[test]
    fn the_caps_name_themselves_in_order() {
        let t = |s: &str| vec![s.to_string()];
        assert_eq!(
            cap_reason(&t("pass 2: 9 chars"), 99, 99, 8, 40),
            "RUNAWAY PASS — pass 2: 9 chars"
        );
        assert_eq!(
            cap_reason(&[], 8, 3, 8, 40),
            "NO_PROGRESS=8 passes with no new call"
        );
        assert_eq!(cap_reason(&[], 1, 12, 8, 12), "MAX_PASSES=12");
        assert_eq!(cap_reason(&[], 7, 11, 8, 12), "");
        // zero is "unbounded"
        assert_eq!(cap_reason(&[], 500, 500, 0, 0), "");
    }
}
