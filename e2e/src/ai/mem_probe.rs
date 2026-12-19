//! Shared pieces of the model-driven memory probes — one fixture, one ask, one read.
//!
//! Every probe here runs ONE or TWO AI agents over the same file surface (`notes` →
//! `work_fb`), a human to speak for, and the kernel's shared memory store. The helpers
//! keep each probe to what it measures.

use super::connect::{connect, human, human_line, ConnectOpts, Connected, HumanOpts};
use super::ctx_score;
use super::passes::follow;
use super::proxy::Limits;
use super::wire::{self, HOME};
use crate::host::HostKernel;
use crate::lines;
use crate::Result;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// How a probe tells the model to end: by calling `done`.
pub const DONE: &str = "end your run by calling done — emit {\"name\":\"done\",\"arguments\":{}}";

/// The window the probes hand the agent so folds, strips and recalls fire inside a run
/// (`E2E_WINDOW`, default 32000). The model itself has 256k.
///
/// # Errors
/// An `E2E_WINDOW` that is not a number.
pub fn window() -> Result<u64> {
    match std::env::var("E2E_WINDOW") {
        Ok(v) if !v.is_empty() => v
            .trim()
            .parse()
            .map_err(|_| format!("E2E_WINDOW={v:?} is not a number").into()),
        _ => Ok(32_000),
    }
}

/// `work_fb` (the run dir, open) and `notes` (a second file agent over the same dir —
/// the one the model edits through), then the human. They keep no list of callers: each
/// AI reaches them by its own lines (`agent`), and the human gets its line on each AI
/// once that AI exists.
///
/// # Errors
/// A refused create.
pub async fn files(k: &HostKernel) -> Result<()> {
    for id in ["work_fb", "notes"] {
        let r = wire::send(
            k,
            &k.root_id,
            json!({"type": "create_agent", "parent_id": HOME, "id": id, "handler_module": "file_bridge.tools",
                   "allow": ["."], "root": "."}),
        )
        .await?;
        if crate::value::truthy(&r["error"]) {
            return Err(format!("create {id}: {r}").into());
        }
    }
    human(
        k,
        HumanOpts {
            ai: Vec::new(),
            ..HumanOpts::default()
        },
    )
    .await?;
    Ok(())
}

/// What [`agent`] takes beyond the id.
#[derive(Debug, Clone, Default)]
pub struct AgentOpts {
    /// The context strategy (default `fold`).
    pub strategy: Option<String>,
    /// The window (default [`window`]).
    pub window: Option<u64>,
    /// More lines beside `notes` and `user`.
    pub extra_can: Map<String, Value>,
    /// More record fields.
    pub record: Map<String, Value>,
}

/// One AI agent: lines on notes and the human (itself by position), the given strategy
/// and window; then the human's line on it.
///
/// # Errors
/// As [`connect`].
pub async fn agent(
    k: &HostKernel,
    bk: &super::backends::Backend,
    aid: &str,
    o: AgentOpts,
) -> Result<Connected> {
    let w = match o.window {
        Some(w) => w,
        None => window()?,
    };
    let mut can = Map::new();
    can.insert("notes".into(), lines::all());
    can.insert("user".into(), lines::all());
    can.extend(o.extra_can);
    let mut record = Map::new();
    record.insert("context_window".into(), json!(w));
    record.insert("num_ctx".into(), json!(w));
    record.insert(
        "context_strategy".into(),
        json!(o.strategy.unwrap_or_else(|| "fold".into())),
    );
    record.insert("context_async".into(), json!(true));
    record.insert("context_titles".into(), json!(true));
    record.extend(o.record);
    let conn = connect(
        k,
        bk,
        ConnectOpts {
            can,
            agent_id: Some(aid.into()),
            limits: Some(Limits::from_env()?),
            record,
        },
    )
    .await?;
    human_line(k, aid, None).await?;
    Ok(conn)
}

/// The human sends to an EXISTING agent and waits for its chain to go quiet: its passes
/// followed off its own `status` events, not `ps` — a pass runs as steps that hold no
/// task of the agent's (#795). A chain that is not quiet in `timeout` seconds is said,
/// not scored.
///
/// # Errors
/// A refused send.
pub async fn ask(k: &HostKernel, aid: &str, text: &str, timeout: f64) -> Result<()> {
    let passes = follow(k, aid, None).await?;
    let r = wire::send(
        k,
        "user",
        json!({"type": "send", "target": aid, "payload": {"type": "send", "text": text, "client_id": aid}}),
    )
    .await;
    let out = match r {
        Ok(r) if crate::value::truthy(&r["error"]) => Err(format!("ask {aid}: {r}").into()),
        Ok(_) => {
            if !passes.quiet(0, 3.0, timeout).await {
                println!("  ** {aid}: the chain did not go quiet in {timeout:.0}s **");
            }
            Ok(())
        }
        Err(e) => Err(e),
    };
    passes.close();
    out
}

/// What the agent SAID (assistant messages) from row index `since` on.
#[must_use]
pub fn answers(rows: &[Value], since: usize) -> String {
    rows.iter()
        .skip(since)
        .filter(|r| r["role"] == "assistant")
        .map(|r| {
            r["content"].as_str().map_or_else(
                || {
                    if r["content"].is_null() {
                        String::new()
                    } else {
                        r["content"].to_string()
                    }
                },
                str::to_string,
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every file the agent asked `notes` to read, in order.
#[must_use]
pub fn reads(rows: &[Value], path_prefix: &str) -> Vec<String> {
    ctx_score::calls_made(rows, Some("notes"), Some("read"))
        .into_iter()
        .map(|c| {
            c.payload["path"]
                .as_str()
                .map_or_else(String::new, str::to_string)
        })
        .filter(|p| p.starts_with(path_prefix))
        .collect()
}

/// Every file whose read REPLY reached the agent — a read cancelled mid-flight (its
/// reply never delivered) is not one. The reply's `origin` names the path.
///
/// # Errors
/// A prefix that is not a pattern.
pub fn seen(rows: &[Value], path_prefix: &str) -> Result<BTreeSet<String>> {
    let re = Regex::new(&format!(r"{}[\w.]+\.txt", regex::escape(path_prefix)))?;
    Ok(ctx_score::reply_blocks(rows, "notes", "read")
        .iter()
        .flat_map(|b| {
            re.find_iter(b)
                .map(|m| m.as_str().to_string())
                .collect::<Vec<_>>()
        })
        .collect())
}

/// `context_status` of `aid`.
///
/// # Errors
/// A transport failure.
pub async fn status(k: &HostKernel, aid: &str) -> Result<Value> {
    wire::send(k, aid, json!({"type": "context_status"})).await
}

/// Print each named check; true when all hold.
#[must_use]
pub fn report(checks: &[(String, bool)]) -> bool {
    for (name, ok) in checks {
        println!("  [{}] {name}", if *ok { "ok" } else { "XX" });
    }
    checks.iter().all(|(_, ok)| *ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::toolparse::send_text;

    fn read(path: &str) -> String {
        send_text("notes", &json!({"type": "read", "path": path}))
    }

    #[test]
    fn what_the_agent_said_and_read() {
        let rows = vec![
            json!({"role": "user", "content": "task"}),
            json!({"role": "assistant", "content": format!("a {}", read("filler_1.txt"))}),
            json!({"role": "user", "content": "[reply to 1 · notes read · \"x\"]\norigin: filler_1.txt\nbody\n\n[reply to 2 · notes read]\nfiller_2.txt cut"}),
            json!({"role": "assistant", "content": format!("b {}{}", read("other.txt"), read("filler_2.txt"))}),
        ];
        assert_eq!(
            answers(&rows, 0),
            format!(
                "a {} b {}{}",
                read("filler_1.txt"),
                read("other.txt"),
                read("filler_2.txt")
            )
        );
        assert_eq!(
            answers(&rows, 3),
            format!("b {}{}", read("other.txt"), read("filler_2.txt"))
        );
        assert_eq!(reads(&rows, "filler_"), ["filler_1.txt", "filler_2.txt"]);
        assert_eq!(
            seen(&rows, "filler_")
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>(),
            ["filler_1.txt", "filler_2.txt"]
        );
        assert!(seen(&rows[..2], "filler_").unwrap().is_empty());
    }

    #[test]
    fn the_window_is_named_or_the_default() {
        // (the env is the process's: only the unset case is asserted here)
        if std::env::var("E2E_WINDOW").is_err() {
            assert_eq!(window().unwrap(), 32_000);
        }
        assert!(report(&[("a".into(), true)]));
        assert!(!report(&[("a".into(), true), ("b".into(), false)]));
    }
}
