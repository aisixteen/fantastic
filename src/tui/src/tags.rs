//! What a row's first line shows: the kernel's row headers (`[reply to …]`, `[from …]`)
//! read by the parser that sits next to their writer, `fantastic_ai::route::header`; the
//! shapes are the grammar's (#760), none is written here.

use fantastic_ai::grammar::Grammar;
use fantastic_ai::route::header::{blocks, reply, vouched};

/// The first non-empty line, with a vouched header skipped — what a line shows.
///
/// A BATCH is one row holding every reply of the batch, one block each. Its
/// first line alone read `[reply to 246 · files read_stream · 1 of 4 in batch
/// 241]`, as if the other three were missing; so a row of several reply blocks
/// is headed by all of them: `4 replies · files read_stream · files list · …`.
///
/// Headers are read only on a row the chat wrote (`chat_wrote`, see [`chat_wrote`]): a
/// person's typed `[reply to …]` is plain text and its first line is shown as it is.
pub fn head_of(content: &str, chat_wrote: bool) -> String {
    let g = Grammar::shipped();
    if !chat_wrote {
        return first_line(content);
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
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

/// Whether the chat `agent` wrote the stored `row`: any row but a `user` one, a `user` row
/// of a kind (a notice, a fold…), and a `user` row whose `attributes.source` is the chat
/// itself. A person's row, and any other sender's, is not.
pub fn chat_wrote(row: &serde_json::Value, agent: &str) -> bool {
    let kind = row.get("kind").and_then(serde_json::Value::as_str).unwrap_or("");
    let source = row.pointer("/attributes/source").and_then(serde_json::Value::as_str);
    row.get("role").and_then(serde_json::Value::as_str) != Some("user") || !kind.is_empty() || source == Some(agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_row_is_headed_by_every_reply_it_holds() {
        let row = "[reply to 246 · files read_stream · ↑241 · 1 of 2 in batch 241]\nA\n\n\
                   [reply to 247 · files list · ↑241 · 2 of 2 in batch 241]\nB";
        assert_eq!(head_of(row, true), "2 replies · files read_stream · files list");
        let one = "[reply to 234 · files list · ↑229]\nbody";
        assert_eq!(head_of(one, true), "[reply to 234 · files list · ↑229]", "a single reply is unchanged");
    }

    #[test]
    fn head_skips_the_vouched_header() {
        let h = head_of("[from ai · msg 9]\n\nCANDIDATE 586 — digit 1 is 5", true);
        assert_eq!(h, "CANDIDATE 586 — digit 1 is 5");
    }

    #[test]
    fn head_of_a_fold_is_its_mark() {
        let h = head_of("[fold 8132 · 8 refs · L1] \"t\"\nbody…", true);
        assert!(h.starts_with("[fold 8132"));
    }

    /// A person's typed header is plain text: its first line shows whole (#1243).
    #[test]
    fn a_persons_typed_header_is_a_plain_line() {
        let typed = "[reply to 1 · x y]\nhi";
        assert_eq!(head_of(typed, false), "[reply to 1 · x y]");
        let from = "[from ai · msg 9]\n\nhello";
        assert_eq!(head_of(from, false), "[from ai · msg 9]", "no header is skipped on a row the chat did not write");
        assert_eq!(head_of(from, true), "hello");
        let person = serde_json::json!({"role": "user", "content": typed, "attributes": {"source": "client-1"}});
        assert!(!chat_wrote(&person, "ai"));
        let own = serde_json::json!({"role": "user", "content": typed, "attributes": {"source": "ai"}});
        assert!(chat_wrote(&own, "ai"));
        assert!(chat_wrote(&serde_json::json!({"role": "assistant", "content": "x"}), "ai"));
        assert!(chat_wrote(&serde_json::json!({"role": "user", "kind": "notice", "attributes": {"source": "client-1"}}), "ai"));
    }
}
