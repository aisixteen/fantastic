//! What a row's first line shows: the kernel's row headers (`[reply to …]`, `[from …]`)
//! read by the parser that sits next to their writer, `fantastic_ai::route::header`; the
//! shapes are the grammar's (#760), none is written here.

use fantastic_ai::grammar::Grammar;
use fantastic_ai::route::header::{blocks, reply, vouched};

/// The first non-empty line of a stored or streamed `row`, with a vouched header skipped
/// — what a line shows.
///
/// A BATCH is one row holding every reply of the batch, one block each. Its
/// first line alone read `[reply to 246 · files read_stream · 1 of 4 in batch
/// 241]`, as if the other three were missing; so a row of several reply blocks
/// is headed by all of them: `4 replies · files read_stream · files list · …`.
///
/// Headers are read only on a row the chat wrote ([`chat_wrote`]): a person's typed
/// `[reply to …]` is plain text and its first line is shown as it is. A peer's row
/// carries the chat's `[from <sender> …]` line with the peer as its source: that line
/// alone is skipped when the sender is the row's source.
pub fn head_of(row: &serde_json::Value, agent: &str) -> String {
    let g = Grammar::shipped();
    let content = row
        .get("content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let source = row
        .pointer("/attributes/source")
        .and_then(serde_json::Value::as_str);
    if !chat_wrote(row, agent) {
        return match (vouched(g, content), source) {
            (Some(v), Some(s)) if v.from == s => first_line(&content[v.end..]),
            _ => first_line(content),
        };
    }
    let bs = blocks(g, content);
    if bs.len() > 1 {
        let calls: Vec<String> = bs
            .iter()
            .filter_map(|b| reply(g, b))
            .map(|r| format!("{} {}", r.target, r.verb))
            .collect();
        if calls.len() == bs.len() {
            return format!("{} replies · {}", calls.len(), calls.join(" · "));
        }
    }
    let rest = match vouched(g, content) {
        Some(v) => &content[v.end..],
        None => content,
    };
    first_line(rest)
}

/// The first non-empty line of `text`, trimmed.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Whether the chat `agent` wrote the `row`: any row but a `user` one, a `user` row of a
/// kind (a notice, a fold…), and a `user` row whose `attributes.source` is the chat itself.
/// A person's row, and any other sender's, is not. A streamed digest names the role as its
/// `kind` when the row has none, so a kind equal to the role is no kind.
pub fn chat_wrote(row: &serde_json::Value, agent: &str) -> bool {
    let text = |p: &str| row.pointer(p).and_then(serde_json::Value::as_str);
    let role = text("/role");
    let kind = text("/kind").unwrap_or("");
    role != Some("user")
        || (!kind.is_empty() && Some(kind) != role)
        || text("/attributes/source") == Some(agent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chat_row(content: &str) -> serde_json::Value {
        json!({"role": "assistant", "content": content})
    }

    #[test]
    fn a_batch_row_is_headed_by_every_reply_it_holds() {
        let row = "[reply to 246 · files read_stream · ↑241 · 1 of 2 in batch 241]\nA\n\n\
                   [reply to 247 · files list · ↑241 · 2 of 2 in batch 241]\nB";
        assert_eq!(
            head_of(&chat_row(row), "ai"),
            "2 replies · files read_stream · files list"
        );
        let one = "[reply to 234 · files list · ↑229]\nbody";
        assert_eq!(
            head_of(&chat_row(one), "ai"),
            "[reply to 234 · files list · ↑229]",
            "a single reply is unchanged"
        );
    }

    #[test]
    fn head_skips_the_vouched_header() {
        let h = head_of(
            &chat_row("[from ai · msg 9]\n\nCANDIDATE 586 — digit 1 is 5"),
            "ai",
        );
        assert_eq!(h, "CANDIDATE 586 — digit 1 is 5");
    }

    #[test]
    fn head_of_a_fold_is_its_mark() {
        let h = head_of(
            &json!({"role": "user", "kind": "fold", "content": "[fold 8132 · 8 refs · L1] \"t\"\nbody…"}),
            "ai",
        );
        assert!(h.starts_with("[fold 8132"));
    }

    /// A person's typed header is plain text: its first line shows whole (#1243).
    #[test]
    fn a_persons_typed_header_is_a_plain_line() {
        let typed = "[reply to 1 · x y]\nhi";
        let person =
            json!({"role": "user", "content": typed, "attributes": {"source": "client-1"}});
        assert_eq!(head_of(&person, "ai"), "[reply to 1 · x y]");
        assert!(!chat_wrote(&person, "ai"));
        let own = json!({"role": "user", "content": typed, "attributes": {"source": "ai"}});
        assert!(chat_wrote(&own, "ai"));
        assert!(chat_wrote(&chat_row("x"), "ai"));
        assert!(chat_wrote(
            &json!({"role": "user", "kind": "notice", "attributes": {"source": "client-1"}}),
            "ai"
        ));
    }

    /// A streamed digest of a person's row names the role as its kind and holds no source:
    /// it is still a person's row (#1243).
    #[test]
    fn a_digest_of_a_persons_row_is_not_the_chats() {
        let digest = json!({"role": "user", "kind": "user", "content": "[reply to 1 · x y]\nhi"});
        assert!(!chat_wrote(&digest, "ai"));
        assert_eq!(head_of(&digest, "ai"), "[reply to 1 · x y]");
    }

    /// A peer's message carries the chat's `[from <sender> …]` line with the peer as the row's
    /// source: the line is skipped; a person's typed one, naming another sender, is not.
    #[test]
    fn a_peers_from_line_is_skipped_only_for_its_own_sender() {
        let text = "[from ai2 · msg 9]\nbody";
        let peer = json!({"role": "user", "content": text, "attributes": {"source": "ai2"}});
        assert_eq!(head_of(&peer, "ai"), "body");
        let typed = json!({"role": "user", "content": text, "attributes": {"source": "client-1"}});
        assert_eq!(head_of(&typed, "ai"), "[from ai2 · msg 9]");
    }
}
