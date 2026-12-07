//! THE PROJECT'S SYSTEM BLOCK: `prompt.md`, in the state folder (owner 2026-10-08:
//! "bundled default, seeded, then replace if defined, no appends").
//!
//! - SEEDED when missing, at every boot, with [`DEFAULT`] — ai_core's own block
//!   written in its placeholders (`{self}\n\n{howto}`, ai_core's
//!   default), then the CLI's building rules — until the human edits it. A
//!   human, or a coding CLI reading the folder, sees and changes it.
//! - Every backend agent READS it, as itself, through [`BRIDGE`] (a file view of
//!   the `store` bridge, the blueprint's record): its record names `file_bridge_id:
//!   prompt_file` and `system_prompt_file: prompt.md` — stamped on
//!   every chat the canvas makes that names neither, AT ITS CREATION and never again: a chat's own setting is
//!   never undone at a restart. A chat
//!   reads it by its own `prompt_file` line (`read`, `watch`). The lib watches the view: a save is the
//!   block from the next pass on, no restart — the KV cache rebuilds once, on
//!   the human's own act. An AI's own `system_prompt` beats the file; nothing is
//!   appended. A missing or EMPTY file FAILS the pass loud (the lib: no fallback
//!   to the default block) — the file is re-seeded at the next boot.

use serde_json::{json, Map, Value};

use crate::kern::host::Host;

/// The file, in the state folder (the `store` bridge's root), the view's own `path`.
pub const FILE: &str = "prompt.md";
/// The file view every AI reads it through.
pub const BRIDGE: &str = "prompt_file";
/// The persistence bridge the view is a view of (the blueprint's `store`): the seed is written
/// through it, as the operator; the view itself holds no `write` line.
const STORE: &str = "store";
/// What a fresh project's file holds: ai_core's default block, as placeholders,
/// then the CLI's building rules (owner 2026-10-16: agents through `create_agent`,
/// a new bundle only when the user asks, `fit` an html cell after placing it).
pub const DEFAULT: &str = "{self}\n\n{howto}\n\n## Building here\n- Make every agent with a `create_agent` call to `kernel`, from the bundles reflect lists.\n- Write a program (a `py_agent.tools` agent, or `spawn` with `bundle`) ONLY when the user asks for one.\n- After placing or updating an html cell, size it to its content: `fit {id}` on its view.\n";

fn err_of(r: &Value) -> Option<String> {
    r.get("error").and_then(Value::as_str).map(str::to_string)
}

/// Seed the file when it is missing: the view is READ (a call), and only a read refused as
/// `not_found` writes [`DEFAULT`] through the `store` bridge (a second call); any other refusal
/// is logged and the file is left as it is. Both calls are the operator's, and each is answered
/// in its own continuation: nothing waits, and a trouble is logged when its call settles. The
/// view not being in the tree is the one answer at once.
pub async fn ensure(h: &Host) -> Result<(), String> {
    if !h.kernel.exists(BRIDGE) {
        return Err(format!("the prompt view `{BRIDGE}` is not in the tree"));
    }
    let host = h.clone();
    h.operator_then(BRIDGE, json!({"type": "read"}), move |out| async move {
        let Some(e) = err_of(&out.result) else {
            return;
        };
        if !is_missing(&out.result) {
            tracing::warn!("{FILE}: {e}");
            return;
        }
        host.operator_then(STORE, json!({"type": "write", "path": FILE, "bytes": DEFAULT}), |out| async move {
            if let Some(e) = err_of(&out.result) {
                tracing::warn!("{FILE}: {e}");
            }
        })
        .await;
    })
    .await;
    Ok(())
}

/// Is a refusal the file being missing (`not_found`), the one case the seed answers?
fn is_missing(r: &Value) -> bool {
    r.get("reason").and_then(Value::as_str) == Some(fantastic_kernel::refusal::NOT_FOUND)
}

/// Does a chat's record name a file, or a bridge, of its own (left as it is)?
#[must_use]
pub fn names_own(record: &Map<String, Value>) -> bool {
    ["system_prompt_file", "file_bridge_id"].iter().any(|k| record.get(*k).is_some_and(|v| !v.is_null()))
}

/// What a new chat is given: the project's file, read through [`BRIDGE`].
#[must_use]
pub fn fields() -> Map<String, Value> {
    Map::from_iter([("file_bridge_id".to_string(), json!(BRIDGE)), ("system_prompt_file".to_string(), json!(FILE))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_file_is_seeded() {
        assert!(is_missing(&json!({"error": "file 'prompt.md' not found", "reason": "not_found"})));
        assert!(!is_missing(&json!({"error": "denied", "reason": "transport_error"})));
        assert!(!is_missing(&json!({"error": "no reason"})));
    }

    #[test]
    fn a_chat_that_names_a_file_or_a_bridge_keeps_its_own() {
        let rec = |v: Value| v.as_object().cloned().unwrap();
        assert!(!names_own(&rec(json!({}))));
        assert!(!names_own(&rec(json!({"system_prompt_file": null}))));
        assert!(names_own(&rec(json!({"system_prompt_file": "mine.md"}))));
        assert!(names_own(&rec(json!({"file_bridge_id": "elsewhere"}))));
        let f = fields();
        assert_eq!(f["file_bridge_id"], json!(BRIDGE));
        assert_eq!(f["system_prompt_file"], json!(FILE));
    }
}
