//! THE LAST SYSTEM BLOCK, FOR AUDIT (#942): the system block of the chat's last request,
//! written to `last_system_block.txt` in the chat's own folder, beside its record.
//!
//! Audit only: nothing reads it back, to restore or rebuild a chat, and it never enters
//! the history store. The block is fixed for a run and is not a row, so after a run this
//! file is the only place to read what the model was told. The text last written is kept
//! in RAM only (`BackendState::audit_block`), so an unchanged block costs no write.

use serde_json::Value;

/// The file, in the chat's own folder.
pub(crate) const FILE: &str = "last_system_block.txt";

/// The text of a message's `content`: a string, or the text parts of a list.
fn text_of(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => Some(
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}

/// Record the system block of `request` (the messages about to be sent): written beside the
/// chat's record when it differs from the one last written in this run. A failed write is
/// not an error of the pass (it is audit, nothing depends on it) and is tried again at the
/// next request.
pub(crate) fn last_system_block(kernel: &fantastic_kernel::Kernel, self_id: &fantastic_kernel::AgentId, request: &[Value]) {
    let Some(text) = request
        .first()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("system"))
        .and_then(|m| m.get("content"))
        .and_then(text_of)
    else {
        return;
    };
    let Some(agent) = kernel.resolve_target(self_id.as_str()) else { return };
    if agent.ephemeral || agent.root_path.as_os_str().is_empty() {
        return;
    }
    let state = crate::state::state_for(kernel, self_id);
    let mut last = state.audit_block.lock().expect("audit_block poisoned");
    if last.as_deref() == Some(text.as_str()) {
        return;
    }
    let written = std::fs::create_dir_all(&agent.root_path).and_then(|()| std::fs::write(agent.root_path.join(FILE), &text));
    if written.is_ok() {
        *last = Some(text);
    }
}
