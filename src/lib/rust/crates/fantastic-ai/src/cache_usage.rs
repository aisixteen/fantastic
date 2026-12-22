//! CACHE USE, read from the stored rows (#781): the `cache` part of `context_status`
//! (one chat) and the `cache_usage` verb (every chat the asker reaches, each asked its own
//! `context_status` for the asker).
//!
//! Nothing here is kept in RAM or pushed into the system block: each figure is read when
//! asked, from what the rows hold.
//! - the thread's totals: `used.running.total` of the newest assistant row the chat wrote
//!   that carries it;
//! - the last pass's request: the newest assistant row's `window`
//!   (`{prompt, cache_read, cache_write}`); a part the endpoint did not report is
//!   absent from the window and `null` here (unknown, not zero);
//! - the render cache: the newest `pass`-mode `render_cold`/`render_warm` trace row's
//!   `kept` and `kept_endpoint`, and COUNTS of the misses (`render_cold` rows, and the
//!   `cache_dropped` rows, each a row rendered again), over the trace rows kept (at most
//!   [`crate::constants::TRACE_CAP`]); a chat's first pass renders cold, so it counts as
//!   a miss. A miss is counted, never explained.
//!
//! Hit ratio = `cache_read / (prompt + cache_read + cache_write)` over the totals, the
//! three being disjoint ([`crate::used::Counts`]); `null` when no prompt was counted or no
//! request named what its cache served. A cache total no request named is `null` too.

use std::sync::{Arc, Mutex};

use fantastic_kernel::refusal::{refusal, UNKNOWN_AGENT};
use fantastic_kernel::{Asker, Item, Kernel};
use serde_json::{json, Value};

use crate::projection::round3;
use crate::used::Counts;

/// The share of the prompt tokens the endpoint's cache served; `null` when none counted, or
/// the endpoint does not say.
fn hit_ratio(c: &Counts) -> Value {
    let Some(read) = c.cache_read else {
        return Value::Null;
    };
    let all = c
        .prompt
        .saturating_add(read)
        .saturating_add(c.cache_write.unwrap_or(0));
    if all <= 0 {
        return Value::Null;
    }
    json!(round3(read as f64 / all as f64))
}

fn counts_json(c: &Counts) -> Value {
    json!({
        "prompt": c.prompt,
        "completion": c.completion,
        "cache_read": c.cache_read,
        "cache_write": c.cache_write,
    })
}

fn int(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn is_trace(r: &Value, event: &str) -> bool {
    r.get("kind").and_then(Value::as_str) == Some("trace")
        && r.get("event").and_then(Value::as_str) == Some(event)
}

/// The totals and hit ratio of the chat `own` over `rows`: `{totals, hit_ratio}`.
fn thread_of(own: &str, rows: &[Value]) -> (Counts, Value) {
    let totals = crate::row_attrs::seed_used(rows, own)
        .unwrap_or_default()
        .total;
    let ratio = hit_ratio(&totals);
    (totals, ratio)
}

/// The `cache` part of the chat `own` over its stored `rows`.
pub(crate) fn cache_of(own: &str, rows: &[Value]) -> Value {
    let (totals, ratio) = thread_of(own, rows);
    let window = rows
        .iter()
        .rev()
        .find(|r| r.get("role").and_then(Value::as_str) == Some("assistant"))
        .and_then(|r| r.get("attributes")?.get("window"));
    // a part the endpoint did not report is absent from the window: null (unknown), not 0
    let last_pass = window.map_or(Value::Null, |w| {
        let part = |key: &str| w.get(key).and_then(Value::as_i64);
        let (read, write) = (part("cache_read"), part("cache_write"));
        json!({
            "prompt_tokens": int(w, "prompt")
                .saturating_add(read.unwrap_or(0))
                .saturating_add(write.unwrap_or(0)),
            "cache_read": read,
            "cache_write": write,
        })
    });
    let is_pass = |r: &&Value| r.get("mode").and_then(Value::as_str) == Some("pass");
    let render = rows
        .iter()
        .rev()
        .filter(is_pass)
        .find(|r| is_trace(r, "render_cold") || is_trace(r, "render_warm"));
    let count = |event: &str| {
        rows.iter()
            .filter(is_pass)
            .filter(|r| is_trace(r, event))
            .count()
    };
    json!({
        "last_pass": last_pass,
        "kept": render.map_or(Value::Null, |r| json!(int(r, "kept"))),
        "kept_endpoint": render.map_or(Value::Null, |r| json!(int(r, "kept_endpoint"))),
        "misses": {"passes": count("render_cold"), "rows": count("cache_dropped")},
        "totals": counts_json(&totals),
        "hit_ratio": ratio,
    })
}

/// The `cache_usage` reply over each reachable chat's `(id, cache part)`, and the grand
/// total.
fn usage_of(found: Vec<(String, Value)>) -> Value {
    let mut grand = Counts::default();
    let mut chats = Vec::new();
    for (id, cache) in found {
        let t = &cache["totals"];
        grand = grand.plus(Counts {
            prompt: int(t, "prompt"),
            completion: int(t, "completion"),
            cache_read: t["cache_read"].as_i64(),
            cache_write: t["cache_write"].as_i64(),
            ..Counts::default()
        });
        chats.push(json!({"id": id, "totals": t, "hit_ratio": cache["hit_ratio"]}));
    }
    json!({
        "chats": chats,
        "total": {"totals": counts_json(&grand), "hit_ratio": hit_ratio(&grand)},
    })
}

/// The agents of the chat bundle, a meta bundle on it included.
fn chats(kernel: &Kernel) -> Vec<fantastic_kernel::AgentId> {
    kernel
        .agent_ids()
        .into_iter()
        .filter(|id| {
            kernel
                .resolve_target(id.as_str())
                .and_then(|a| a.handler_module.clone())
                .and_then(|hm| kernel.bundles.get(&hm))
                .is_some_and(|b| b.name() == crate::chat::NAME)
        })
        .collect()
}

/// `cache_usage`: each chat is asked `context_status` FOR THE ASKER, so the kernel's gate
/// decides who is reached and a chat reads its own store; a chat the asker's lines do
/// not reach answers a refusal and is left out, never named. All are asked at once; the
/// last answer settles the call.
pub(crate) async fn cache_usage(kernel: &Arc<Kernel>, settle: crate::steps::Settle) {
    let Some(asker) = Asker::current() else {
        return settle.reply(refusal(
            UNKNOWN_AGENT,
            crate::REFUSALS.text("cache_usage.no_asker"),
        ));
    };
    let all = chats(kernel);
    if all.is_empty() {
        return settle.reply(usage_of(Vec::new()));
    }
    struct Gather {
        left: usize,
        found: Vec<(usize, String, Value)>,
        settle: Option<crate::steps::Settle>,
    }
    let gather = Arc::new(Mutex::new(Gather {
        left: all.len(),
        found: Vec::new(),
        settle: Some(settle),
    }));
    for (at, chat) in all.into_iter().enumerate() {
        let (g, id) = (Arc::clone(&gather), chat.as_str().to_string());
        let item = Item::new(chat, json!({"type": "context_status"}));
        crate::steps::call_for(kernel, &asker, item, (), move |(), out| async move {
            let done = {
                let mut g = g.lock().expect("gather poisoned");
                if let Some(cache) = out.result.get("cache").filter(|c| c.is_object()) {
                    g.found.push((at, id, cache.clone()));
                }
                g.left -= 1;
                (g.left == 0).then(|| (std::mem::take(&mut g.found), g.settle.take()))
            };
            if let Some((mut found, Some(settle))) = done {
                found.sort_by_key(|(at, _, _)| *at);
                settle.reply(usage_of(
                    found.into_iter().map(|(_, id, c)| (id, c)).collect(),
                ));
            }
        })
        .await;
    }
}
