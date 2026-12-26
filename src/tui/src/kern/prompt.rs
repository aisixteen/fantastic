//! THE PROJECT'S SYSTEM BLOCK: `prompt.md`, in the state folder (owner 2026-10-08:
//! "bundled default, seeded, then replace if defined, no appends").
//!
//! - SEEDED when missing, at every boot, through the persistence bridge (the root's
//!   `store_id`), with [`DEFAULT`] — ai_core's own block
//!   written in its placeholders (`{self}\n\n{howto}`, ai_core's
//!   default), then the CLI's building rules — until the human edits it. A
//!   human, or a coding CLI reading the folder, sees and changes it.
//! - A chat READS it, as itself, through the file view its own record names
//!   (`file_bridge_id`, the `prompt_file` view of the `store` bridge, and
//!   `system_prompt_file`), by its own line on that view (`read`, `watch`). The
//!   block is fixed at the run's first request (#868): a save is the block after the
//!   chat restarts. An AI's own `system_prompt` beats the file; nothing is
//!   appended. A missing or EMPTY file FAILS the pass loud (the lib: no fallback
//!   to the default block) — the file is re-seeded at the next boot.

use serde_json::{json, Value};

use fantastic_host::Host;

/// The file, in the state folder (the `store` bridge's root), the view's own `path`.
pub const FILE: &str = "prompt.md";
/// What a fresh project's file holds: ai_core's default block, as placeholders,
/// then the CLI's building rules (owner 2026-10-16: agents through `create_agent`,
/// a new bundle only when the user asks, `fit` an html cell after placing it).
pub const DEFAULT: &str = include_str!("res/prompt_default.md");

fn err_of(r: &Value) -> Option<String> {
    r.get("error").and_then(Value::as_str).map(str::to_string)
}

/// Seed the file when it is missing: it is READ through the persistence bridge (the root's
/// `store_id`, a call), and only a read refused as `not_found` writes [`DEFAULT`] through the
/// same bridge (a second call); any other refusal is logged and the file is left as it is. Both
/// calls are the operator's, and each is answered in its own continuation: nothing waits, and a
/// trouble is logged when its call settles. A root naming no store is the one answer at once.
pub async fn ensure(h: &Host) -> Result<(), String> {
    let Some(store) = h.store_id() else {
        return Err("the root names no `store_id`: the prompt file has no bridge".to_string());
    };
    let host = h.clone();
    let store2 = store.clone();
    h.operator_then(
        &store,
        json!({"type": "read", "path": FILE}),
        move |out| async move {
            let Some(e) = err_of(&out.result) else {
                return;
            };
            if !is_missing(&out.result) {
                tracing::warn!("{FILE}: {e}");
                return;
            }
            host.operator_then(
                &store2,
                json!({"type": "write", "path": FILE, "bytes": DEFAULT}),
                |out| async move {
                    if let Some(e) = err_of(&out.result) {
                        tracing::warn!("{FILE}: {e}");
                    }
                },
            )
            .await;
        },
    )
    .await;
    Ok(())
}

/// Is a refusal the file being missing (`not_found`), the one case the seed answers?
fn is_missing(r: &Value) -> bool {
    r.get("reason").and_then(Value::as_str) == Some(fantastic_kernel::refusal::NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_file_is_seeded() {
        assert!(is_missing(
            &json!({"error": "file 'prompt.md' not found", "reason": "not_found"})
        ));
        assert!(!is_missing(
            &json!({"error": "denied", "reason": "transport_error"})
        ));
        assert!(!is_missing(&json!({"error": "no reason"})));
    }

    /// The file is seeded with the default when it is missing, and left alone when it is
    /// there or cannot be read.
    #[tokio::test]
    async fn the_prompt_file_is_written_only_when_it_is_missing() {
        use crate::kern::scripted::{host, Scripted};
        let missing = json!({"error": "no such file", "reason": "not_found"});
        for (tag, read, writes) in [
            ("missing", missing, 1),
            ("there", json!({"content": "mine"}), 0),
            (
                "denied",
                json!({"error": "denied", "reason": "not_allowed"}),
                0,
            ),
        ] {
            let (bridge, asked) = Scripted::new(json!({"read": read}));
            let (h, dir) = host(
                &format!("prompt-{tag}"),
                json!({"store_id": "store"}),
                &[("store", "file_bridge.tools", json!({}))],
                vec![("file_bridge.tools", bridge)],
            );
            assert_eq!(ensure(&h).await, Ok(()));
            drop(h);
            let calls = asked.all().await;
            assert_eq!(calls[0].1, json!({"type": "read", "path": FILE}), "{tag}");
            let written: Vec<_> = calls[1..].iter().map(|(_, p)| p.clone()).collect();
            let seed = json!({"type": "write", "path": FILE, "bytes": DEFAULT});
            assert_eq!(written, vec![seed; writes], "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn a_root_with_no_store_has_no_prompt_file() {
        let (h, dir) = crate::kern::scripted::host("prompt-none", json!({}), &[], vec![]);
        assert!(ensure(&h).await.unwrap_err().contains("no `store_id`"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
