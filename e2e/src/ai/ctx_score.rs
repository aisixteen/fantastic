//! Scoring the Context Protocol from a probe: what the MODEL did, not what the task said.
//!
//! Every check here exists because the obvious one is a tautology. Asserting `"recall"
//! in str(history)` and `secret in str(history)` is true before the model acts: the task
//! text names `{type:'recall', query:'passphrase'}`, the task is a user message in the
//! durable store, and the secret arrives in the Step-1 read reply. Such a test passes
//! even when recall returns an empty page and the chain dies.
//!
//! So the rules here are:
//!
//! * scan ASSISTANT messages for calls; a call the TASK described is not a call the
//!   model made;
//! * score a fact by WHICH reply carried it, not by its presence anywhere in the
//!   transcript;
//! * prove compaction HAPPENED before scoring what survived it.

use super::connect::Connected;
use super::toolparse::extract_tool_calls;
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

fn reply_tag() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\[reply to \S+ · (\S+) ([^\]\s]+)[^\]]*\]").expect("the reply tag regex"))
}

fn block_start() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\n\n\[reply to \S+ · ").expect("the block regex"))
}

/// A delivered turn carries ONE OR MORE reply blocks — a batch arrives whole, one block
/// per call, joined by a blank line. Splitting on the reply tag (the kernel's own
/// grammar, not a second one) gives the unit a reply is scored by.
#[must_use]
pub fn reply_blocks_of(content: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    for m in block_start().find_iter(content) {
        out.push(&content[from..m.start()]);
        from = m.start() + 2;
    }
    out.push(&content[from..]);
    out
}

fn content_of(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// One `send` the MODEL emitted.
#[derive(Debug, Clone, PartialEq)]
pub struct CallMade {
    /// Its `target_id`.
    pub target: Option<String>,
    /// Its payload.
    pub payload: Value,
    /// Its `title`.
    pub title: Option<String>,
}

/// The `send` tool-calls the MODEL actually emitted, from its own assistant messages.
/// Reads the same envelopes the runtime dispatches, via the kernel's own grammar — so a
/// call the model only described in prose does not count, and a call the TASK text
/// quoted does not count either (a task is a user message, never scanned here).
#[must_use]
pub fn calls_made(messages: &[Value], target: Option<&str>, verb: Option<&str>) -> Vec<CallMade> {
    let mut out = Vec::new();
    for m in messages.iter().filter(|m| m["role"] == "assistant") {
        for call in extract_tool_calls(&content_of(m)) {
            let args = &call.arguments;
            let payload = &args["payload"];
            if !payload.is_object() {
                continue;
            }
            if target.is_some_and(|t| args["target_id"] != t) || verb.is_some_and(|v| payload["type"] != v) {
                continue;
            }
            out.push(CallMade {
                target: args["target_id"].as_str().map(str::to_string),
                payload: payload.clone(),
                title: args["title"].as_str().map(str::to_string),
            });
        }
    }
    out
}

/// The text of every reply block produced by `<agent> <verb>`. Splitting on the reply
/// tag is what separates "the store contains X" from "the call that was supposed to
/// produce X produced it".
#[must_use]
pub fn reply_blocks(messages: &[Value], agent: &str, verb: &str) -> Vec<String> {
    let mut out = Vec::new();
    for m in messages.iter().filter(|m| m["role"] != "assistant") {
        // replies arrive as user messages; assistant messages are the model's own
        let content = content_of(m);
        for block in reply_blocks_of(&content) {
            if let Some(tag) = reply_tag().captures(block) {
                if &tag[1] == agent && &tag[2] == verb {
                    out.push(block.to_string());
                }
            }
        }
    }
    out
}

/// `(the model called `recall` on itself, that recall's REPLY carried `needle`)`. The
/// second half is the load-bearing one: it is false when recall returned an empty page.
#[must_use]
pub fn recalled(messages: &[Value], self_id: &str, needle: &str) -> (bool, bool) {
    let called = !calls_made(messages, Some(self_id), Some("recall")).is_empty();
    let returned = reply_blocks(messages, self_id, "recall").iter().any(|b| b.contains(needle));
    (called, returned)
}

/// Did compaction actually happen at any point in the run? From the pushed
/// `context:compacted` events, NOT `context_status` — that reports only the LAST
/// projection and is overwritten every pass.
#[must_use]
pub fn fired(conn: &Connected) -> bool {
    !conn.compactions().is_empty()
}

/// The messages compaction dropped, in total.
#[must_use]
pub fn dropped_total(conn: &Connected) -> i64 {
    conn.compactions().iter().map(|d| d["dropped_messages"].as_i64().unwrap_or(0)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::toolparse::send_text;
    use serde_json::json;

    fn call(target: &str, verb: &str, extra: Value) -> String {
        let mut payload = json!({"type": verb});
        payload.as_object_mut().expect("an object").extend(extra.as_object().cloned().unwrap_or_default());
        send_text(target, &payload)
    }

    #[test]
    fn only_calls_the_model_wrote_count() {
        let msgs = vec![
            // the TASK quotes a recall: a user message, never scanned
            json!({"role": "user", "content": call("ai", "recall", json!({"query": "x"}))}),
            json!({"role": "assistant", "content": format!("let me look\n{}", call("notes", "read", json!({"path": "a.txt"})))}),
            json!({"role": "assistant", "content": "I would call recall on myself."}),
            json!({"role": "assistant", "content": format!("{}{}", call("ai", "recall", json!({"id": "7"})), call("notes", "read", json!({"path": "b.txt"})))}),
        ];
        assert_eq!(calls_made(&msgs, None, None).len(), 3);
        let reads = calls_made(&msgs, Some("notes"), Some("read"));
        assert_eq!(reads.iter().map(|c| c.payload["path"].as_str().unwrap()).collect::<Vec<_>>(), ["a.txt", "b.txt"]);
        let rec = calls_made(&msgs, Some("ai"), Some("recall"));
        assert_eq!((rec.len(), rec[0].payload["id"].clone()), (1, json!("7")));
        assert!(calls_made(&msgs, Some("other"), None).is_empty());
    }

    #[test]
    fn a_fact_is_scored_by_the_reply_that_carried_it() {
        let batch = "[reply to 3 · notes read · 12:00]\nline one\n\n[reply to 4 · ai recall · 12:01]\nthe passphrase is KITE\n\n[reply to 5 · notes read]\nKITE again";
        let msgs = vec![
            json!({"role": "user", "content": "the secret KITE is in the task text"}),
            json!({"role": "user", "content": batch}),
            json!({"role": "assistant", "content": call("ai", "recall", json!({"query": "passphrase"}))}),
        ];
        let blocks = reply_blocks(&msgs, "ai", "recall");
        assert_eq!(blocks.len(), 1);
        assert!(blocks[0].starts_with("[reply to 4 · ai recall") && blocks[0].contains("KITE") && !blocks[0].contains("again"));
        assert_eq!(reply_blocks(&msgs, "notes", "read").len(), 2);
        assert_eq!(recalled(&msgs, "ai", "KITE"), (true, true));
        assert_eq!(recalled(&msgs, "ai", "absent"), (true, false));
        // a recall that returned an empty page never carries the secret
        let empty = vec![json!({"role": "user", "content": "[reply to 4 · ai recall]\n(nothing)"}), msgs[2].clone()];
        assert_eq!(recalled(&empty, "ai", "KITE"), (true, false));
        assert_eq!(reply_blocks_of("a\n\nb"), ["a\n\nb"]);
    }
}
