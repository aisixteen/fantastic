//! The MODEL VIEW of the conversation — the trimmers and the autofold that shape
//! what the prompt carries, and nothing else.
//!
//! THE STORE IS NEVER TOUCHED. Every function is pure: they take the durable
//! rows and return a VIEW. The durable JSONL sidecar keeps every row verbatim,
//! so the trace stays complete and `recall` can page anything back.
//!
//! Why trim at all. Reflect replies — many of them repeats of a target already
//! reflected — can be a large share of the whole conversation. That bulk is what
//! fills the window; a full window is what forces compaction; compaction is what
//! puts the run's goal at risk. Trimming it attacks the cause, not the symptom.
//!
//! The rule is narrow on purpose. A reply may be dropped only when a LATER reply
//! makes it strictly redundant, which requires the verb to return WHOLE state
//! rather than an answer to a question:
//!
//!   `reflect` · `ps` · `keys` → whole-state. The newest reply IS
//!       the truth; older copies describe a state that no longer exists and can
//!       only mislead. Safe to drop.
//!   `read` · `list` · `status` · `get` → PARAMETERISED. Two `read`s on the same
//!       agent are different files; the tag carries no args, so deduping them
//!       would silently delete content. NEVER dropped.
//!
//! AUTOFOLD ([`autofold`], #556) then shows a thought and a large or recalled reply as a
//! marker piece ([`crate::model_format::map::Piece`]), at assembly time and never stored;
//! the type's words for it are written by the map.

use crate::constants::{AUTOFOLD_AT, CHARS_PER_TOKEN, KEEP_SUMMARY_MAX};
use crate::model_format::map::{pieces_of, with_pieces, FoldKind, Piece};
use serde_json::Value;

/// The `\S` class — a char that is not whitespace.
fn is_non_space(c: char) -> bool {
    !c.is_whitespace()
}

/// The leading `\S+` run of `s` and the rest, or `None` when the run is empty.
fn take_run(s: &str) -> Option<(&str, &str)> {
    let end = s.find(|c: char| !is_non_space(c)).unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    Some((&s[..end], &s[end..]))
}

/// Read a `[reply to <pid> · <agent> <verb>…]` tag off the FRONT of `s` and
/// answer `(agent, verb)`. A hand-scan of
/// `^\[reply to \S+ · (\S+) (\S+)[^\]]*\]` — including the trailing `[^\]]*`,
/// which is what absorbs the optional ` · N of M in batch <token>` suffix.
///
/// No regex dependency: this crate has none, and one matcher used by two trimmers
/// does not earn one.
pub fn parse_reply_tag(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix("[reply to ")?;
    let (_pid, rest) = take_run(rest)?;
    let rest = rest.strip_prefix(" · ")?;
    let (agent, rest) = take_run(rest)?;
    let rest = rest.strip_prefix(' ')?;
    let (verb_run, tail) = take_run(rest)?;
    // The verb group is `[^\]\s]+`, so a `]` ENDS it: the first bracket in the run is
    // the tag's own closer, never one carried in from the body. With `\S+`, on
    // `[reply to x · notes reflect]\n{"verbs":["read"]}` the group takes
    // `reflect]` and `[^\]]*\]` closes on a bracket inside the BODY — the verb then
    // reads `reflect]`, matches no vocabulary, and both trimmers silently do nothing
    // for every reply containing a bracket (which is every reflect: bodies are JSON).
    if let Some(i) = verb_run.find(']') {
        if i == 0 {
            return None; // `[^\]\s]+` must match at least one char
        }
        return Some((agent, &verb_run[..i]));
    }
    // No bracket in the run: the tag can still close later (the ` · N of M in batch`
    // suffix), but there must BE a `]` ahead or the regex would not have matched.
    if !tail.contains(']') {
        return None;
    }
    Some((agent, verb_run))
}

/// True when `s` OPENS with a reply tag's head (`[reply to \S+ · `) — the
/// lookahead half of `_BLOCK_SPLIT`.
fn starts_a_block(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("[reply to ") else {
        return false;
    };
    take_run(rest).is_some_and(|(_, r)| r.starts_with(" · "))
}

/// Split a delivered message into its reply BLOCKS: `_BLOCK_SPLIT` (`\n\n(?=\[reply to \S+ · )`).
///
/// A delivered message carries ONE OR MORE blocks — a batch arrives whole, one block
/// per call, joined by a blank line. The trimmers below work on the BLOCK, the
/// unit they were written for; treating the whole message as one reply would either
/// delete siblings (the reflect cut) or trim nothing (a count guard that skips
/// every multi-reply message).
pub fn reply_blocks(content: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while let Some(rel) = content[i..].find("\n\n") {
        let at = i + rel;
        if starts_a_block(&content[at + 2..]) {
            out.push(&content[start..at]);
            start = at + 2;
            i = start;
        } else {
            // The engine advances ONE char and retries — `\n\n\n[reply to …`
            // splits at the SECOND newline pair, not the first.
            i = at + 1;
        }
    }
    out.push(&content[start..]);
    out
}

/// The message's content, or `""`.
fn content_of(message: &Value) -> &str {
    message.get("content").and_then(Value::as_str).unwrap_or("")
}

/// A refusal of the model's own call — a verb its target does not answer
/// (`unhandled`, naming that verb), or an argument it did not send (`missing_arg`
/// naming the `arg`) — names where the fix is, the target's `reflect` with a `tier`,
/// when it carries no hint of its own. Decided on the machine `reason`, never on
/// prose.
///
/// A missing BODY (`missing_arg` naming `bytes`, #818) shows where the body goes
/// instead, after the refusal's own hint when it has one
/// ([`crate::model_format::texts::BODY`]).
#[must_use]
pub fn point_to_docs(target: &str, verb: &str, result: &Value) -> Option<Value> {
    let o = result.as_object()?;
    let reason = o.get("reason").and_then(Value::as_str);
    if reason == Some("missing_arg")
        && o.get("arg").and_then(Value::as_str) == Some(crate::tool_parse::BODY)
    {
        let body = crate::model_format::texts::BODY;
        let hint = match o.get("hint").and_then(Value::as_str) {
            Some(h) if !h.is_empty() => format!("{h}\n{body}"),
            _ => body.to_string(),
        };
        let mut m = o.clone();
        m.insert("hint".to_string(), Value::String(hint));
        return Some(Value::Object(m));
    }
    if o.contains_key("hint") {
        return None;
    }
    let hint = if reason == Some("unhandled") && o.get("verb").and_then(Value::as_str) == Some(verb)
    {
        format!("the verbs {target} answers: send {target} {{type: reflect, tier: oneliners}}")
    } else if reason == Some("missing_arg") && o.get("arg").is_some_and(Value::is_string) {
        format!("how to call it: send {target} {{type: reflect, verb: '{verb}', tier: detailed}}")
    } else {
        return None;
    };
    let mut m = o.clone();
    m.insert("hint".to_string(), Value::String(hint));
    Some(Value::Object(m))
}

/// The tokens of `n` characters of text: `ceil(n / CHARS_PER_TOKEN)`.
fn body_tokens(body: &str) -> usize {
    body.chars().count().div_ceil(CHARS_PER_TOKEN)
}

/// The text of a block after its first line (the tag line).
fn body_of(block: &str) -> &str {
    block.split_once('\n').map_or("", |(_, b)| b)
}

/// `s` capped at 120 characters.
fn cap120(s: &str) -> String {
    s.chars().take(120).collect()
}

/// The `thinking` size the row records, in tokens (`thinking` plus `thinking_cut`),
/// when it has thinking.
fn thinking_tokens(row: &Value) -> Option<usize> {
    let t = row.get("thinking").and_then(Value::as_str)?;
    if t.is_empty() {
        return None;
    }
    let cut = row
        .get("thinking_cut")
        .and_then(Value::as_u64)
        .map_or(0, |n| n as usize);
    Some((t.chars().count() + cut).div_ceil(CHARS_PER_TOKEN))
}

/// Whether a user message's content will fold once it is answered: it opens with a
/// reply tag and carries a recall reply or a body over [`AUTOFOLD_AT`] tokens (a
/// `reflect` never folds).
#[must_use]
pub fn will_fold(content: &str) -> bool {
    parse_reply_tag(content).is_some() && reply_blocks(content).into_iter().any(block_folds)
}

/// Whether one reply block is folded (from its first send, #868): a body over
/// [`AUTOFOLD_AT`] tokens that is not a `reflect` or a `recall`.
fn block_folds(block: &str) -> bool {
    let verb = parse_reply_tag(block).map_or("", |(_, v)| v);
    verb != "recall" && verb != "reflect" && body_tokens(body_of(block)) > AUTOFOLD_AT
}

/// The large reply blocks of `rows` that carry no summary yet (no `keep` for their pid) and
/// were never sent: `(pid, body)`, each to be summarised before its first send (#868). A
/// block already sent keeps the form it was sent in, so it is never asked again.
#[must_use]
pub fn unsummarised_large(rows: &[Value]) -> Vec<(i64, String)> {
    let passes = pass_spans(rows);
    let mut out = Vec::new();
    for row in rows.iter().filter(|r| r.get("role").and_then(Value::as_str) == Some("user")) {
        if first_send(&passes, row).is_some() {
            continue;
        }
        for b in reply_blocks(content_of(row)) {
            if !block_folds(b) {
                continue;
            }
            let Some(pid) = reply_pid(b) else { continue };
            if kept_summary(row, Some(pid)).is_some() {
                continue;
            }
            out.push((pid, body_of(b).to_string()));
        }
    }
    out
}

/// The pid a reply block names (`[reply to <pid> · …]`), when it is a number.
#[must_use]
pub fn reply_pid(block: &str) -> Option<i64> {
    let (pid, _) = take_run(block.strip_prefix("[reply to ")?)?;
    pid.parse().ok()
}

/// `pieces` with every stored text of a reply message split into its reply blocks, one
/// piece each: the unit a marker stands for. The map joins a run of texts again with
/// the blank line it was split at, so the bytes do not change.
#[must_use]
pub(crate) fn blocks(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut out = Vec::with_capacity(pieces.len());
    for p in pieces {
        match p {
            Piece::Text { text } if parse_reply_tag(&text).is_some() => {
                out.extend(reply_blocks(&text).into_iter().map(Piece::text));
            }
            other => out.push(other),
        }
    }
    out
}


/// The summary the model kept for the block `pid` of a row (`attributes.keep`), when it
/// is a real one and within [`KEEP_SUMMARY_MAX`] tokens: the placeholder copied back, an
/// empty text or an over-long one is no summary, and the block folds to its plain anchor.
fn kept_summary(row: &Value, pid: Option<i64>) -> Option<&str> {
    let text = row
        .get("attributes")?
        .get("keep")?
        .get(pid?.to_string())?
        .as_str()?
        .trim();
    (says_something(text) && body_tokens(text) <= KEEP_SUMMARY_MAX).then_some(text)
}

/// Whether a summary says anything: an empty text, or one of dots and blanks only (the
/// placeholder copied back), says nothing (#960: a failed attempt, never kept).
#[must_use]
pub(crate) fn says_something(text: &str) -> bool {
    !text
        .trim_matches(|c: char| c == '.' || c == '\u{2026}' || c.is_whitespace())
        .is_empty()
}

/// Each pass of `rows` as `(parent, id)` of one of its rows: the request that pass sent
/// read every row up to its parent ([`crate::memory::pass_parent`]).
fn pass_spans(rows: &[Value]) -> Vec<(i64, i64)> {
    rows.iter()
        .filter_map(|r| Some((crate::memory::pass_parent(r)?, r.get("id")?.as_i64()?)))
        .collect()
}

/// THE FIRST SEND of `row` (#868, #960): the oldest pass row whose request read it (its
/// parent is the row or later); `None` while no request has sent it.
fn first_send(passes: &[(i64, i64)], row: &Value) -> Option<i64> {
    let me = row.get("id")?.as_i64()?;
    passes.iter().filter(|(parent, _)| *parent >= me).map(|(_, id)| *id).min()
}

/// The `keep` rows `keeps` (`(row id, block pid, summary)`) onto the rows that carry those
/// blocks, as `attributes.keep` (pid to summary): what [`autofold`] reads.
///
/// A FOLD KEEPS THE FORM IT WAS FIRST SENT IN (#868 append-only, #960): a block takes
/// the newest `keep` stored before its row's first send; a `keep` stored after it (the
/// model's own `keep` call, a summary that came late) never changes a sent fold.
pub fn attach_kept(rows: &mut [Value], keeps: &[(i64, i64, Value)]) {
    if keeps.is_empty() {
        return;
    }
    let passes = pass_spans(rows);
    for row in rows
        .iter_mut()
        .filter(|r| r.get("role").and_then(Value::as_str) == Some("user"))
    {
        let sent = first_send(&passes, row);
        let mine: serde_json::Map<String, Value> = reply_blocks(content_of(row))
            .into_iter()
            .filter_map(reply_pid)
            .filter_map(|pid| {
                keeps
                    .iter()
                    .filter(|(id, of, _)| *of == pid && sent.is_none_or(|s| *id < s))
                    .max_by_key(|(id, _, _)| *id)
                    .map(|(_, _, s)| (pid.to_string(), s.clone()))
            })
            .collect();
        if mine.is_empty() {
            continue;
        }
        match row["attributes"]["keep"].as_object_mut() {
            Some(had) => had.extend(mine),
            None => row["attributes"]["keep"] = Value::Object(mine),
        }
    }
}

/// What [`autofold`] made of a row: the message as the view shows it, the form it took,
/// and the thought marker the next user-side message carries (rule: an assistant
/// message holds only the model's own text).
#[derive(Debug)]
pub(crate) struct Autofolded {
    /// The message: its pieces when a block of it folded.
    pub(crate) msg: Value,
    /// `whole`, `recalled` (a recall reply folded) or `anchor` (a large body folded).
    pub(crate) form: &'static str,
    /// The thought of an assistant row with thinking, for the next user-side message.
    pub(crate) thought: Option<Piece>,
}

/// AUTOFOLD (#556): the row `store[idx]`, whose current message is `msg`, as the
/// model sees it. An assistant row is its own text; its thinking, when it has any, is a
/// [`Piece::Thought`] for the next user-side message. An answered reply message shows each
/// large body or recall reply as a [`Piece::Folded`] (its tag line, its size, the row's id,
/// the summary the model kept). Pure and never stored: the store keeps every row whole,
/// and `recall` with the row's id reads it back. A row with no int `id` comes back
/// unchanged.
#[must_use]
pub(crate) fn autofold(store: &[Value], idx: usize, msg: &Value) -> Autofolded {
    let unchanged = || Autofolded {
        msg: msg.clone(),
        form: "whole",
        thought: None,
    };
    let (Some(row), Some(content)) = (store.get(idx), msg.get("content").and_then(Value::as_str))
    else {
        return unchanged();
    };
    let Some(id) = row.get("id").and_then(Value::as_i64) else {
        return unchanged();
    };
    match row.get("role").and_then(Value::as_str) {
        Some("assistant") => Autofolded {
            thought: thinking_tokens(row).map(|tokens| Piece::Thought { tokens, id }),
            ..unchanged()
        },
        Some("user") => {
            // ANSWERED: an answer after it read it. A message that arrived while a pass
            // worked lies before that pass's answer, which did not read it: an answer
            // reads the rows up to its parent (#795).
            // FOLDED BEFORE SEND (owner, 2026-12-03; #868): a row's form is decided once, before
            // its first send, and never changes after, so the context stays append-only. A large
            // reply is folded from its first send (the model recalls it when it needs the body);
            // a recall reply is never folded: it is sent whole and stays whole.
            if parse_reply_tag(content).is_none() {
                return unchanged();
            }
            let mut changed = false;
            let shown: Vec<Piece> = blocks(pieces_of(msg))
                .into_iter()
                .map(|p| {
                    let Piece::Text { text: b } = &p else {
                        return p;
                    };
                    let body = body_of(b);
                    let tokens = body_tokens(body);
                    let (agent, verb) = parse_reply_tag(b).unwrap_or(("", ""));
                    let tag_line = b.split('\n').next().unwrap_or(b).to_string();
                    let kept = kept_summary(row, reply_pid(b)).map(str::to_string);
                    if verb == "recall" {
                        // the body the model asked back: whole, now and later (#868)
                        p
                    } else if verb != "reflect" && tokens > AUTOFOLD_AT {
                        changed = true;
                        Piece::Folded {
                            kind: FoldKind::Reply,
                            agent: agent.to_string(),
                            verb: verb.to_string(),
                            tokens,
                            id,
                            tag_line,
                            head: cap120(body.split('\n').next().unwrap_or("").trim()),
                            kept,
                            what: String::new(),
                        }
                    } else {
                        p
                    }
                })
                .collect();
            if changed {
                Autofolded {
                    msg: with_pieces(msg.clone(), &shown),
                    form: "anchor",
                    thought: None,
                }
            } else {
                unchanged()
            }
        }
        _ => unchanged(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The verb group must exclude `]`: with `\S+`, on a reply whose BODY carries
    /// a bracket the run keeps `reflect]` and the regex closes on the body's
    /// bracket. The verb then reads `reflect]`, matches no vocabulary, and BOTH
    /// trimmers silently do nothing — on every reflect, since reflect bodies are
    /// JSON and always contain one. Only a fixture with a bracketed body catches it.
    #[test]
    fn the_verb_stops_at_the_tags_own_bracket_not_the_bodys() {
        let real = "[reply to notes:aa \u{b7} notes reflect]\nverbs=[\"read\"]  root=.";
        assert_eq!(parse_reply_tag(real), Some(("notes", "reflect")));
        let stamped =
            "[reply to notes:aa \u{b7} notes reflect \u{b7} 2 of 3 in batch ab12]\nv=[\"x\"]";
        assert_eq!(parse_reply_tag(stamped), Some(("notes", "reflect")));
        assert_eq!(parse_reply_tag("[reply to a:1 notes reflect]"), None);
    }

    /// The tag matcher is a regex, hand-scanned — including the `[^\]]*`
    /// that absorbs the batch suffix.
    #[test]
    fn the_tag_matcher_is_exact() {
        assert_eq!(
            parse_reply_tag("[reply to a:1 · notes reflect]\nbody"),
            Some(("notes", "reflect"))
        );
        assert_eq!(
            parse_reply_tag("[reply to a:1 · notes reflect · 2 of 3 in batch ab12]\nbody"),
            Some(("notes", "reflect"))
        );
        assert_eq!(parse_reply_tag("no tag here"), None);
        assert_eq!(parse_reply_tag("[reply to a:1 notes reflect]"), None);
    }
    // ─── autofold (#556) ────────────────────────────────────────────────────

    fn row(id: i64, role: &str, content: &str) -> Value {
        json!({"role": role, "id": id, "content": content})
    }

    /// The pieces the view shows of `store[idx]` after autofold.
    fn folded(store: &[Value], idx: usize) -> Vec<Piece> {
        pieces_of(&autofold(store, idx, &store[idx]).msg)
    }

    /// The thought marker an assistant row hands the next user-side message.
    fn thought(store: &[Value], idx: usize) -> Option<Piece> {
        autofold(store, idx, &store[idx]).thought
    }

    /// A send to `ai`, as the model writes it.
    fn send_call(payload: Value) -> String {
        crate::tool_parse::render_call(crate::grammar::Grammar::shipped(), &crate::dialect::Call {
            name: "send".into(),
            arguments: json!({"routing": {"target_id": "ai"}, "payload": payload}),
        })
    }

    fn big_body(chars: usize) -> String {
        format!("first line\n{}", "x".repeat(chars - 11))
    }

    /// A folded reply block's piece.
    #[allow(clippy::too_many_arguments)]
    fn fold_piece(
        kind: FoldKind,
        agent: &str,
        verb: &str,
        tokens: usize,
        id: i64,
        tag_line: &str,
        head: &str,
        kept: Option<&str>,
        what: &str,
    ) -> Piece {
        Piece::Folded {
            kind,
            agent: agent.into(),
            verb: verb.into(),
            tokens,
            id,
            tag_line: tag_line.into(),
            head: head.into(),
            kept: kept.map(str::to_string),
            what: what.into(),
        }
    }

    #[test]
    fn a_row_with_thinking_hands_on_its_thought_marker_and_keeps_its_text() {
        let thinking = "t".repeat(400);
        let mut a = row(5, "assistant", "answer");
        a["thinking"] = json!(thinking);
        let store = [a];
        assert_eq!(folded(&store, 0), vec![Piece::text("answer")]);
        assert_eq!(
            thought(&store, 0),
            Some(Piece::Thought { tokens: 100, id: 5 })
        );
        assert_eq!(autofold(&store, 0, &store[0]).form, "whole");
        // no thinking, no marker
        let plain = [row(6, "assistant", "answer")];
        assert_eq!(thought(&plain, 0), None);
        // an empty answer stays empty: the marker is not in the assistant message
        let mut e = row(7, "assistant", "");
        e["thinking"] = json!("t".repeat(8));
        let e = [e];
        assert_eq!(folded(&e, 0), Vec::<Piece>::new());
        assert_eq!(thought(&e, 0), Some(Piece::Thought { tokens: 2, id: 7 }));
    }

    #[test]
    fn the_thought_marker_counts_the_cut_thinking_too() {
        let mut a = row(5, "assistant", "answer");
        a["thinking"] = json!("t".repeat(400));
        a["thinking_cut"] = json!(400);
        assert_eq!(
            thought(&[a], 0),
            Some(Piece::Thought { tokens: 200, id: 5 })
        );
    }

    #[test]
    fn a_reply_body_over_autofold_at_is_folded_from_its_first_send() {
        let tag = "[reply to 3 · notes read]";
        let over = format!("{tag}\n{}", big_body(AUTOFOLD_AT * 4 + 4));
        let store = [row(8, "user", &over), row(9, "assistant", "ok")];
        assert_eq!(
            folded(&store, 0),
            vec![fold_piece(
                FoldKind::Reply,
                "notes",
                "read",
                16001,
                8,
                tag,
                "first line",
                None,
                ""
            )]
        );
        assert_eq!(autofold(&store, 0, &store[0]).form, "anchor");
        let at = format!("{tag}\n{}", big_body(AUTOFOLD_AT * 4));
        let store = [row(8, "user", &at), row(9, "assistant", "ok")];
        assert_eq!(folded(&store, 0), vec![Piece::text(at.as_str())]);
        // not answered yet: folded too, before its first send (#868)
        let store = [row(8, "user", &over)];
        assert!(matches!(folded(&store, 0).as_slice(), [Piece::Folded { kind: FoldKind::Reply, id: 8, .. }]));
    }

    #[test]
    fn a_batch_folds_only_its_large_block() {
        let small = "[reply to 3 · notes list · 1 of 2 in batch b]\nsmall body";
        let tag = "[reply to 3 · notes read · 2 of 2 in batch b]";
        let large = format!("{tag}\n{}", big_body(AUTOFOLD_AT * 4 + 8));
        let content = format!("{small}\n\n{large}");
        let store = [row(8, "user", &content), row(9, "assistant", "ok")];
        let shown = folded(&store, 0);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(shown[0], Piece::text(small));
        assert!(
            matches!(&shown[1], Piece::Folded { kind: FoldKind::Reply, id: 8, tag_line, verb, .. }
                if tag_line == tag && verb == "read"),
            "{shown:?}"
        );
    }

    #[test]
    fn a_recall_reply_stays_whole_answered_or_not() {
        // the body the model asked back is sent whole and never refolded (#868)
        let by_id = send_call(json!({"type": "recall", "id": 12}));
        let store = [
            row(20, "assistant", &by_id),
            row(21, "user", "[reply to 7 · ai recall · ↑20]\ntiny"),
            row(22, "assistant", "ok"),
            row(23, "user", "[reply to 7 · ai recall]\nlater"),
        ];
        assert_eq!(folded(&store, 1), vec![Piece::text("[reply to 7 · ai recall · ↑20]\ntiny")]);
        assert_eq!(folded(&store, 3), vec![Piece::text("[reply to 7 · ai recall]\nlater")]);
    }

    /// H12: an old conversation with a stored correction block. The block shows
    /// whole as the reply block it is, and the row before it shows whole: its
    /// thought marker only, no cut marker.
    #[test]
    fn old_correction_is_a_plain_block() {
        let before = "Sending.\n<function=send>";
        let mut a = row(30, "assistant", before);
        a["thinking"] = json!("t".repeat(28));
        let malformed =
            "[reply to - · - - · ↑30]\n[malformed call — nothing ran] line 2, col 1:\n  \
                         <function=send>\n  ^~~~~~~~~~~~~~~ not a call tag\n";
        let unsupported =
            "[reply to - · - - · ↑30]\n[unsupported tag — not read] line 1, col 1:\n  \
                           <b>\n  ^~~ `<b>` is not part of the call grammar — delete it\n";
        let ordinary = "[reply to 5 · notes read]\nbody";
        let not_run = "[reply to - · - -]\ncall NOT dispatched: a send names its target";
        for next in [malformed, unsupported, ordinary, not_run, "plain user text"] {
            let store = [a.clone(), row(31, "user", next)];
            let out = autofold(&store, 0, &store[0]);
            assert_eq!(out.form, "whole", "{next}");
            assert_eq!(out.msg, store[0], "{next}");
            assert_eq!(
                out.thought,
                Some(Piece::Thought { tokens: 7, id: 30 }),
                "{next}"
            );
            // the block itself, unanswered and answered, is the stored text whole
            let one = autofold(&store, 1, &store[1]);
            assert_eq!(
                (one.msg, one.form, one.thought),
                (store[1].clone(), "whole", None)
            );
            let answered = [a.clone(), row(31, "user", next), row(32, "assistant", "ok")];
            let two = autofold(&answered, 1, &answered[1]);
            assert_eq!(
                (two.msg, two.form),
                (answered[1].clone(), "whole"),
                "{next}"
            );
        }
        // the last row of the store, with no row after it, hands on its thought too
        let store = [a.clone()];
        assert!(autofold(&store, 0, &store[0]).thought.is_some());
    }

    #[test]
    fn a_reflect_reply_never_folds_at_any_size() {
        let big = format!(
            "[reply to 3 \u{b7} ai reflect]\nhead line\n{}",
            "x".repeat(AUTOFOLD_AT * 8)
        );
        assert!(!will_fold(&big));
        let kept = [row(7, "user", &big), row(8, "assistant", "ok")];
        assert_eq!(autofold(&kept, 0, &kept[0]).form, "whole");
    }


    fn kept_row(content: &str, keep: Option<&str>) -> Vec<Value> {
        let mut user = json!({"role": "user", "id": 5, "content": content});
        if let Some(k) = keep {
            user["attributes"] = json!({"keep": {"3": k}});
        }
        vec![user, json!({"role": "assistant", "id": 6, "content": "ok"})]
    }


    #[test]
    fn a_kept_summary_stands_for_the_body_when_it_folds() {
        let big = format!(
            "[reply to 3 · ai read]\nhead\n{}",
            "x".repeat(AUTOFOLD_AT * 4 + 4)
        );
        let store = kept_row(&big, Some("the part I need"));
        let out = autofold(&store, 0, &store[0]);
        assert_eq!(out.form, "anchor");
        assert_eq!(
            pieces_of(&out.msg),
            vec![fold_piece(
                FoldKind::Reply,
                "ai",
                "read",
                16003,
                5,
                "[reply to 3 · ai read]",
                "head",
                Some("the part I need"),
                ""
            )]
        );
    }

    #[test]
    fn no_summary_an_over_cap_one_or_the_placeholder_fold_to_the_plain_marker() {
        let big = format!(
            "[reply to 3 · ai read]\nhead\n{}",
            "x".repeat(AUTOFOLD_AT * 4 + 4)
        );
        let plain = vec![fold_piece(
            FoldKind::Reply,
            "ai",
            "read",
            16003,
            5,
            "[reply to 3 · ai read]",
            "head",
            None,
            "",
        )];
        let long = "y".repeat(KEEP_SUMMARY_MAX * 4 + 4);
        for keep in [
            None,
            Some(long.as_str()),
            Some("\u{2026}"),
            Some(" ... "),
            Some(""),
        ] {
            let store = kept_row(&big, keep);
            assert_eq!(folded(&store, 0), plain, "{keep:?}");
        }
        let at = "y".repeat(KEEP_SUMMARY_MAX * 4);
        let store = kept_row(&big, Some(&at));
        assert!(matches!(&folded(&store, 0)[0], Piece::Folded { kept: Some(k), .. } if *k == at));
    }

    /// #818: a refusal for a missing BODY shows where the body goes,
    /// the refusal's own hint stays first.
    #[test]
    fn a_missing_body_shows_where_the_body_goes_and_other_args_keep_todays_hint() {
        use crate::model_format::texts as default;
        let bare = json!({"error": "write: bytes (document — str is utf-8-encoded) required",
                          "reason": "missing_arg", "arg": "bytes"});
        let pointed = point_to_docs("files", "write", &bare).expect("pointed");
        assert_eq!(pointed["hint"], json!(default::BODY), "{pointed}");
        let text = format!(
            "[reply to 3 \u{b7} files write]\n{}",
            crate::tool_parse::render_reply(&pointed)
        );
        let escaped = json!(default::BODY).to_string();
        assert!(text.contains(&escaped[1..escaped.len() - 1]), "{text}");
        // a schema refusal's own hint stays, the body's place follows it
        let hinted = json!({"error": "write: missing argument 'bytes'", "reason": "missing_arg",
                            "arg": "bytes", "hint": "write takes — path, bytes"});
        let pointed = point_to_docs("files", "write", &hinted).expect("pointed");
        assert_eq!(
            pointed["hint"],
            json!(format!("write takes — path, bytes\n{}", default::BODY)),
            "{pointed}"
        );
        // any other missing argument keeps today's text
        let path = json!({"error": "write: path required", "reason": "missing_arg", "arg": "path"});
        let pointed = point_to_docs("files", "write", &path).expect("pointed");
        assert_eq!(
            pointed["hint"],
            json!("how to call it: send files {type: reflect, verb: 'write', tier: detailed}")
        );
        let own = json!({"error": "x", "reason": "missing_arg", "arg": "path", "hint": "h"});
        assert!(point_to_docs("files", "write", &own).is_none());
    }

    // ─── #960: a fold keeps the form it was first sent in ───────────────────

    fn big(pid: i64) -> String {
        format!("[reply to {pid} · ai read]\nhead\n{}", "x".repeat(AUTOFOLD_AT * 4 + 4))
    }

    /// A conversation: the large reply (row 10), and a pass that read it when `sent`.
    fn sent_or_not(pid: i64, sent: bool) -> Vec<Value> {
        let mut rows = vec![row(9, "user", "go"), json!({"role": "user", "id": 10, "content": big(pid)})];
        if sent {
            rows.push(json!({"role": "assistant", "id": 20, "parent": 10, "content": "ok"}));
        }
        rows
    }

    fn kept_of(rows: &[Value], pid: i64) -> Option<Value> {
        rows[1].get("attributes")?.get("keep")?.get(pid.to_string()).cloned()
    }

    #[test]
    fn says_something_is_false_for_empty_blank_and_dots_only() {
        for nothing in ["", "  \n\t", "...", "\u{2026}", " . \u{2026} . "] {
            assert!(!says_something(nothing), "{nothing:?}");
        }
        for real in ["a", "... the file has 3 lines", "0"] {
            assert!(says_something(real), "{real:?}");
        }
    }

    #[test]
    fn a_keep_before_the_first_send_rides_on_the_fold() {
        let mut rows = sent_or_not(3, true);
        attach_kept(&mut rows, &[(15, 3, json!("before"))]);
        assert_eq!(kept_of(&rows, 3), Some(json!("before")));
    }

    #[test]
    fn a_keep_after_the_first_send_never_rides_on_the_fold() {
        let mut rows = sent_or_not(3, true);
        attach_kept(&mut rows, &[(25, 3, json!("after"))]);
        assert_eq!(kept_of(&rows, 3), None, "the fold was sent plain and stays plain");
        let mut rows = sent_or_not(3, true);
        attach_kept(&mut rows, &[(15, 3, json!("before")), (25, 3, json!("after"))]);
        assert_eq!(kept_of(&rows, 3), Some(json!("before")), "the fold keeps the summary it was sent with");
    }

    #[test]
    fn an_unsent_reply_takes_its_newest_keep() {
        let mut rows = sent_or_not(3, false);
        attach_kept(&mut rows, &[(15, 3, json!("older")), (25, 3, json!("newer")), (30, 4, json!("other"))]);
        assert_eq!(kept_of(&rows, 3), Some(json!("newer")));
        assert_eq!(kept_of(&rows, 4), None, "a keep of another reply is not this one's");
    }

    #[test]
    fn a_pass_that_read_only_older_rows_did_not_send_the_reply() {
        // the pass's request read up to row 9: the reply (row 10) came during it
        let mut rows = sent_or_not(3, false);
        rows.push(json!({"role": "assistant", "id": 20, "parent": 9, "content": "ok"}));
        attach_kept(&mut rows, &[(25, 3, json!("late but first"))]);
        assert_eq!(kept_of(&rows, 3), Some(json!("late but first")));
        assert_eq!(unsummarised_large(&sent_or_not(3, false)).len(), 1);
    }

    #[test]
    fn a_kept_attempt_is_a_send_too() {
        let mut rows = sent_or_not(3, false);
        rows.push(json!({"role": "assistant", "kind": "attempt", "id": 20, "parent": 10, "content": "prose"}));
        attach_kept(&mut rows, &[(25, 3, json!("after"))]);
        assert_eq!(kept_of(&rows, 3), None);
        assert!(unsummarised_large(&rows).is_empty());
    }

    #[test]
    fn attaching_a_keep_adds_to_the_keeps_a_row_already_carries() {
        let both = format!("{}\n\n{}", big(3), big(4));
        let mut rows = vec![json!({"role": "user", "id": 10, "content": both, "attributes": {"keep": {"3": "three"}}})];
        attach_kept(&mut rows, &[(15, 4, json!("four"))]);
        assert_eq!(rows[0]["attributes"]["keep"], json!({"3": "three", "4": "four"}));
    }

    #[test]
    fn only_an_unsent_large_reply_with_no_summary_is_asked() {
        assert_eq!(unsummarised_large(&sent_or_not(3, false)), vec![(3, big(3)[big(3).find('\n').unwrap() + 1..].to_string())]);
        assert!(unsummarised_large(&sent_or_not(3, true)).is_empty(), "a sent reply keeps the form it was sent in");
        let mut kept = sent_or_not(3, false);
        attach_kept(&mut kept, &[(15, 3, json!("got it"))]);
        assert!(unsummarised_large(&kept).is_empty(), "a kept one is not asked again");
        let mut empty = sent_or_not(3, false);
        empty[1]["attributes"] = json!({"keep": {"3": " ... "}});
        assert_eq!(unsummarised_large(&empty).len(), 1, "a summary that says nothing is none");
        let recall = vec![json!({"role": "user", "id": 10, "content": big(3).replace("ai read", "ai recall")})];
        assert!(unsummarised_large(&recall).is_empty(), "a recall reply is never summarised");
    }
}
