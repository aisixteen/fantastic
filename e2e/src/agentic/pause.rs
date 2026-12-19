//! agentic_advanced/pause_resume — a paused agent holds its messages across a restart.
//!
//! NO MODEL (a scripted vllm mock that answers `done` and records every pass request).
//! Pass 0 is answered; then `pause`, three messages sent while paused (each held, none
//! reaches the model), a kernel RESTART (the pause and the queue live in the memory
//! store), a fourth message, `resume`. Scored: the replies of each verb, the model seeing
//! no held text while paused or at boot, the first request after the resume carrying the
//! four messages in order and then the resumed row, and the store holding the pause, the
//! four messages (each once, stored as it arrived) and the resume.
//!
//! THE RESTART. The provider is a mock server that outlives the kernel, and the kernel's memory store is made
//! DURABLE (`sqlite_store`, as in the restart probes E159 / E169: the `memory` record is
//! rewritten while the kernel is stopped) so the pause rows are on disk when the next boot
//! reads them to say `paused`.

use super::common::{Env, Rig};
use crate::ai::backends::Backend;
use crate::ai::connect::make_chat;
use crate::ai::memstore;
use crate::ai::wire::{self, HOME};
use crate::host::{Faces, HostKernel};
use crate::kernel_fx::content_text;
use crate::kernel_fx::sqlite_kill::make_memory_durable;
use crate::mocks::{Mock, Request};
use crate::verdict::Outcome;
use crate::Result;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// The four messages held across the restart.
pub const MSGS: [&str; 4] = ["m1-probe", "m2-probe", "m3-probe", "m4-probe"];
/// The model name of the scripted provider.
pub const MODEL: &str = "mock-scripted";

/// What a probe of this module may shorten.
#[derive(Debug, Clone)]
pub struct Opts {
    /// How long the held messages are watched for a leak.
    pub watch: Duration,
    /// The bound of each wait for a quiet chain.
    pub quiet_bound: Duration,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            watch: Duration::from_millis(500),
            quiet_bound: Duration::from_secs(20),
        }
    }
}

async fn call(k: &HostKernel, payload: Value) -> Result<Value> {
    wire::send(k, "ai", payload).await
}

/// The chain went quiet: six polls in a row with no task of `ai`'s in `ps` and no pass in
/// flight. A chain that never does is an error (no verdict).
async fn quiet(k: &HostKernel, bound: Duration) -> Result<()> {
    let end = tokio::time::Instant::now() + bound;
    let mut still = 0;
    while tokio::time::Instant::now() < end {
        // NO EVENT: QUIET is the absence of work held over six reads of `ps` in a row
        tokio::time::sleep(Duration::from_millis(50)).await;
        still = if k.quiet(&["ai"]).await? {
            still + 1
        } else {
            0
        };
        if still >= 6 {
            return Ok(());
        }
    }
    Err("the chain never went quiet".into())
}

/// The text of every message of a pass request.
fn contents(r: &Request) -> Vec<String> {
    r.body
        .as_ref()
        .and_then(|b| b["messages"].as_array())
        .into_iter()
        .flatten()
        .map(|m| content_text(&m["content"]))
        .collect()
}

/// The whole request as one string (the JSON text of `messages`).
fn whole(r: &Request) -> String {
    r.body
        .as_ref()
        .map_or_else(String::new, |b| b["messages"].to_string())
}

fn mentions(s: &str) -> bool {
    MSGS.iter().any(|t| s.contains(t))
}

/// Stop the kernel, make its memory store durable, boot the same tree.
async fn restart(env: &Env, rig: &mut Rig) -> Result<()> {
    rig.k.stop().await?;
    make_memory_durable(&rig.work)?;
    rig.k = HostKernel::boot_with(&env.spec, &rig.work, Faces::default()).await?;
    Ok(())
}

/// The whole probe.
///
/// # Errors
/// A setup step that is refused, a chain that never goes quiet, or a transport failure.
pub async fn play(env: &Env, opts: &Opts) -> Result<Outcome> {
    let m = Mock::vllm(MODEL).await?;
    let mut rig = env.rig("agentic_pause_", Faces::default()).await?;
    let out = body(env, &mut rig, &m, opts).await;
    rig.close().await;
    m.stop();
    out
}

#[allow(clippy::too_many_lines)]
async fn body(env: &Env, rig: &mut Rig, m: &Mock, opts: &Opts) -> Result<Outcome> {
    // the memory store is durable BEFORE the chat exists: stop, rewrite, boot
    restart(env, rig).await?;
    let mut chat = Map::new();
    chat.insert("id".into(), json!("ai"));
    chat.insert("parent_id".into(), json!(HOME));
    chat.insert("context_window".into(), json!(32000));
    chat.extend(memstore::ai_memory_meta(&Map::new()));
    make_chat(
        &rig.k,
        &Backend::scripted(&m.url(), MODEL),
        &chat,
        None,
        None,
    )
    .await?;

    call(
        &rig.k,
        json!({"type": "send", "client_id": "cli", "text": "m0-probe"}),
    )
    .await?;
    quiet(&rig.k, opts.quiet_bound).await?;
    let n0 = m.pass_count();
    let paused = call(&rig.k, json!({"type": "pause"})).await?;
    let mut sends = Vec::new();
    for t in &MSGS[..3] {
        sends.push(
            call(
                &rig.k,
                json!({"type": "send", "client_id": "cli", "text": t}),
            )
            .await?,
        );
    }
    // an ABSENCE window: no event says a paused agent ran nothing, so the watch is the check
    tokio::time::sleep(opts.watch).await;
    let leaked: Vec<Request> = m
        .passes()
        .into_iter()
        .skip(n0)
        .filter(|r| mentions(&whole(r)))
        .collect();
    let n1 = m.pass_count();

    restart(env, rig).await?;
    let k = &rig.k;
    // an ABSENCE window: nothing of the held messages runs at boot; no event says so
    tokio::time::sleep(opts.watch).await;
    let boot_leak: Vec<Request> = m
        .passes()
        .into_iter()
        .skip(n1)
        .filter(|r| mentions(&whole(r)))
        .collect();
    let again = call(k, json!({"type": "pause"})).await?;
    let fourth = call(
        k,
        json!({"type": "send", "client_id": "cli", "text": MSGS[3]}),
    )
    .await?;
    // an ABSENCE window: the re-paused agent takes no pass; no event says so
    tokio::time::sleep(Duration::from_millis(300)).await;
    let held_still = m.pass_count() == n1;
    let resumed = call(k, json!({"type": "resume"})).await?;
    quiet(k, opts.quiet_bound).await?;
    let noop = call(k, json!({"type": "resume"})).await?;

    let first: Vec<String> = m
        .passes()
        .iter()
        .map(contents)
        .find(|c| c.iter().any(|s| s.contains(MSGS[3])))
        .unwrap_or_default();
    let at = |needle: &str| {
        first
            .iter()
            .position(|c| c.contains(needle))
            .map_or(-1, |i| i as i64)
    };
    let mut pos = vec![at("resumed after a pause")];
    pos.extend(MSGS.iter().map(|t| at(t)));

    let rows = memstore::rows_of(k, "ai", false).await?;
    // THE STORE'S SEQUENCE, in row order: the pause row, each message as the user row it was
    // stored as, the resumed row. The Rust kernel stores a message held by a pause AS IT
    // ARRIVES (a plain user row, #795) and writes the resumed row after them; there is no
    // `held` row kind.
    let users: Vec<&Value> = rows
        .iter()
        .filter(|r| r["role"] == "user" && (r["kind"].is_null() || r["kind"] == "message"))
        .collect();
    let mut seq: Vec<String> = Vec::new();
    for r in &rows {
        match r["kind"].as_str() {
            Some(k @ ("pause" | "resume")) => seq.push(k.to_string()),
            None | Some("message") if r["role"] == "user" => {
                if let Some(t) = MSGS
                    .iter()
                    .find(|t| content_text(&r["content"]).contains(**t))
                {
                    seq.push((*t).to_string());
                }
            }
            _ => {}
        }
    }
    let held_rows = rows.iter().filter(|r| r["kind"] == "held").count();
    let user_ids: Vec<Vec<i64>> = MSGS
        .iter()
        .map(|t| {
            users
                .iter()
                .filter(|r| content_text(&r["content"]).contains(t))
                .filter_map(|r| r["id"].as_i64())
                .collect()
        })
        .collect();
    let resume_id = rows
        .iter()
        .find(|r| r["kind"] == "resume")
        .and_then(|r| r["id"].as_i64());
    let kinds = seq;
    println!("     paused={paused} sends={} again={again} fourth={fourth} resumed={resumed} noop={noop} pos={pos:?} seq={kinds:?}", sends.iter().map(Value::to_string).collect::<Vec<_>>().join(","));
    println!(
        "     rows={}",
        rows.iter()
            .map(|r| format!(
                "{}:{}:{}",
                r["id"],
                r["kind"].as_str().unwrap_or("-"),
                r["role"].as_str().unwrap_or("-")
            ))
            .collect::<Vec<_>>()
            .join(" ")
    );

    let held_pairs: Vec<(Value, Value)> = sends
        .iter()
        .map(|s| (s["held"].clone(), s["paused"].clone()))
        .collect();
    let checks: Vec<(&str, bool)> = vec![
        (
            "pause answers paused with nothing held",
            paused == json!({"paused": true, "held": 0}),
        ),
        (
            "each message sent while paused is held in order",
            held_pairs
                == [
                    (json!(1), json!(true)),
                    (json!(2), json!(true)),
                    (json!(3), json!(true)),
                ],
        ),
        (
            "no held message reached the model while paused",
            leaked.is_empty(),
        ),
        (
            "no held message reached the model at the restart",
            boot_leak.is_empty(),
        ),
        (
            "after the restart the pause and 3 held survive",
            again == json!({"paused": true, "held": 3}),
        ),
        (
            "a new message is held as the 4th",
            fourth["held"] == 4 && fourth["paused"] == true && held_still,
        ),
        (
            "resume releases all four",
            resumed == json!({"resumed": true, "released": 4}),
        ),
        (
            "the first request after the resume carries m1..m4 in order, then the resumed row",
            pos.iter().all(|p| *p >= 0)
                && pos[1..].windows(2).all(|w| w[0] < w[1])
                && pos[4] < pos[0],
        ),
        (
            "the store holds pause, m1..m4, resume in order",
            kinds
                == [
                    "pause", "m1-probe", "m2-probe", "m3-probe", "m4-probe", "resume",
                ]
                && held_rows == 0,
        ),
        (
            "each message is a user row exactly once, stored as it arrived, before the resumed row",
            user_ids
                .iter()
                .all(|v| v.len() == 1 && resume_id.is_some_and(|r| v[0] < r)),
        ),
        (
            "resume when not paused is a no-op",
            noop == json!({"resumed": false, "released": 0}),
        ),
    ];
    for (name, ok) in &checks {
        println!("  [{}] {name}", if *ok { "ok" } else { "XX" });
    }
    let all = checks.iter().all(|(_, ok)| *ok);
    Ok(Outcome::of(
        all,
        if all {
            "pause held four messages across a restart; resume released them in order"
        } else {
            "a pause_resume check failed"
        },
    ))
}
