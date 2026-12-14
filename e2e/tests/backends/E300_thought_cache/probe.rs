//! backends/thought_cache — a thought folds and the provider's cache still holds the prefix
//! (#532). LLM-driven, Rust lane, the anthropic plug only (`only_backend: anthropic`).
//!
//! Why whole product: the cache hit is the provider's own count, read off a real Messages
//! API after real thinking; no mock can say what the provider's cache served.
//!
//! One AI chat with adaptive thinking shown (`thinking_display: summarized` on its
//! provider) and the plug's caching (`provider_cache`, the default). Three short messages,
//! each driven to the end of its chain; the first asks for a worked answer, so the model
//! thinks. Once a pass is answered its thought folds to its marker in the next request
//! (E151 T is the free twin: the marker, never the text, and `recall` by id).
//!
//! Scored from the store: each assistant row's `attributes.window` (`{prompt, cache_read,
//! cache_write}`, the provider's usage for the request that row answered), in row order:
//!   * at least three requests, each reporting `cache_read` and `cache_write`;
//!   * an assistant row before the last request holds a thought (the fold has something
//!     to fold);
//!   * every later request reads from the cache at least what the request before it read
//!     and wrote (`cache_read[i] >= cache_read[i-1] + cache_write[i-1]`): the bytes up to
//!     the earlier mark are unchanged, so none of that prefix is written again;
//!   * `cache_read` grows from the first request to the last.

use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::ai::connect::{connect, human, human_line, ConnectOpts, HumanOpts};
use fantastic_e2e::ai::drive::{drive, DriveOpts};
use fantastic_e2e::ai::memstore;
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::host::{ensure_runtime, runtime, Faces, HostKernel};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::{lines, oslayer, Result};
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe { id: "thought_cache", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MESSAGES: [&str; 3] = [
    "A train leaves at 09:47 and arrives at 13:18. Work it out step by step, then answer with the trip's length in minutes, the number only.",
    "What is 17 times 23? Answer with the number only.",
    "Add your two answers so far. Answer with the number only.",
];

/// One request as its answer row keeps it: `(row id, cache_read, cache_write, thought)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Req {
    id: i64,
    read: Option<i64>,
    write: Option<i64>,
    thought: bool,
}

fn reqs(rows: &[Value]) -> Vec<Req> {
    rows.iter()
        .filter(|r| r["role"] == "assistant" && r["attributes"]["window"].is_object())
        .map(|r| {
            let w = &r["attributes"]["window"];
            Req {
                id: r["id"].as_i64().unwrap_or(-1),
                read: w["cache_read"].as_i64(),
                write: w["cache_write"].as_i64(),
                thought: r["thinking"].as_str().is_some_and(|t| !t.is_empty()),
            }
        })
        .collect()
}

/// The checks over the requests, in row order.
fn score(rs: &[Req]) -> Vec<(String, bool)> {
    let shown: Vec<String> = rs.iter().map(|r| format!("#{} read={:?} write={:?}{}", r.id, r.read, r.write, if r.thought { " thought" } else { "" })).collect();
    println!("     requests: {}", shown.join(" | "));
    let reported = rs.iter().all(|r| r.read.is_some() && r.write.is_some());
    let thought_before_last = rs.split_last().is_some_and(|(_, before)| before.iter().any(|r| r.thought));
    let held: Vec<String> = rs
        .windows(2)
        .filter(|p| p[1].read.unwrap_or(0) < p[0].read.unwrap_or(0) + p[0].write.unwrap_or(0))
        .map(|p| format!("#{} read {} < {} + {}", p[1].id, p[1].read.unwrap_or(0), p[0].read.unwrap_or(0), p[0].write.unwrap_or(0)))
        .collect();
    let grows = matches!((rs.first(), rs.last()), (Some(a), Some(b)) if rs.len() >= 2 && b.read.unwrap_or(0) > a.read.unwrap_or(0));
    vec![
        (format!("at least three requests answered: {}", rs.len()), rs.len() >= 3),
        ("every request reports cache_read and cache_write".into(), reported),
        ("an answer before the last request holds a thought".into(), thought_before_last),
        (format!("each later request reads what the one before read and wrote: {held:?}"), rs.len() >= 2 && held.is_empty()),
        ("cache_read grows from the first request to the last".into(), grows),
    ]
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let blockers = bk.blockers();
    if !blockers.is_empty() {
        return Ok(Outcome::Fail(blockers.join("; ")));
    }
    let rt = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &rt)?;
    let work = oslayer::mkdtemp(&format!("{rt}_thought_cache_"))?;
    let faces = Faces { reach: vec!["ai".into(), "user".into()], ..Faces::default() };
    let mut k = HostKernel::boot_with(&spec, &work, faces).await?;
    let out = steps(&k, &bk).await;
    k.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out
}

async fn steps(k: &HostKernel, bk: &fantastic_e2e::ai::backends::Backend) -> Result<Outcome> {
    human(k, HumanOpts { ai: Vec::new(), ..HumanOpts::default() }).await?;
    let mut can = Map::new();
    can.insert("user".into(), lines::all());
    let mut record = Map::new();
    // the provider's thinking mode: adaptive, its text shown, so the row keeps the thought
    record.insert("thinking_display".into(), json!("summarized"));
    let mut conn = connect(k, bk, ConnectOpts { can, limits: Some(Limits::from_env()?), record, ..ConnectOpts::default() }).await?;
    human_line(k, &conn.id, None).await?;
    for (n, t) in MESSAGES.iter().enumerate() {
        let cut = drive(k, &mut conn, t, DriveOpts { client_id: "thought_cache", via: Some("user") }).await?;
        println!("  message {}: {}", n + 1, if cut.is_empty() { "ended".to_string() } else { format!("cut: {cut}") });
    }
    let trips = conn.trips();
    conn.close();
    let rows = memstore::rows_of(k, &conn.id, false).await?;
    let mut checks = score(&reqs(&rows));
    checks.push((format!("no pass failed: {trips:?}"), trips.is_empty()));
    for (name, ok) in &checks {
        println!("  [{}] {name}", if *ok { "ok" } else { "XX" });
    }
    let allok = checks.iter().all(|(_, ok)| *ok);
    Ok(Outcome::of(allok, if allok { "the cached prefix held across a folded thought" } else { "a cache check failed" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, read: i64, write: i64, thinking: &str) -> Value {
        json!({"id": id, "role": "assistant", "thinking": thinking, "attributes": {"window": {"prompt": 10, "cache_read": read, "cache_write": write}}})
    }

    fn passed(rows: &[Value]) -> Vec<bool> {
        score(&reqs(rows)).into_iter().map(|(_, ok)| ok).collect()
    }

    #[test]
    fn a_prefix_read_whole_after_a_thought_passes() {
        let rows = vec![
            json!({"id": 1, "role": "user", "content": "q"}),
            row(2, 0, 5000, "worked it out"),
            json!({"id": 3, "role": "user", "content": "q2"}),
            row(4, 5000, 120, ""),
            row(6, 5120, 80, ""),
        ];
        assert_eq!(passed(&rows), [true; 5]);
    }

    #[test]
    fn a_prefix_written_again_fails() {
        // the third request wrote the second's prefix again: it read less than 5000 + 120
        let rows = vec![row(2, 0, 5000, "t"), row(4, 5000, 120, ""), row(6, 5000, 200, "")];
        assert_eq!(passed(&rows), [true, true, true, false, true]);
    }

    #[test]
    fn no_thought_or_no_cache_counts_fail() {
        let rows = vec![row(2, 0, 5000, ""), row(4, 5000, 120, ""), row(6, 5120, 80, "")];
        assert!(!passed(&rows)[2]);
        let bare = vec![json!({"id": 2, "role": "assistant", "thinking": "t", "attributes": {"window": {"prompt": 10}}})];
        assert_eq!(passed(&bare), [false, false, false, false, false]);
    }
}
