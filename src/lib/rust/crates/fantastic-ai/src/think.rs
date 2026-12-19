//! Thinking: neither DISPATCHED nor PERSISTED — only the answer acts.
//!
//! A reasoning model streams two things. ollama labels them `message.thinking` /
//! `message.content`; vLLM labels them `reasoning_content` / `content`. We must
//! read BOTH — a pass spent entirely reasoning is otherwise an empty completion
//! that silently ends the chain. But we
//! must not KEEP both: feeding a reasoning model its own prior deliberation back
//! is against every vendor's guidance, and it compounds — a long early
//! deliberation is re-sent in every later prompt, crowding out the task.
//!
//! Providers wrap reasoning in these markers, and everything downstream reads the
//! ANSWER — the text with every span dropped whole: dispatch parses it and history
//! persists it. A call written inside thinking is thinking: a call drafted in
//! thought either copies an answer call (the action would run twice) or is a
//! draft the model never wrote in its answer. One convention, no provider learns
//! anything about the tool protocol.
//!
//! This lives in its own module because the provider crates (ollama, vllm) import
//! [`ThinkWrap`] — the markers are wire vocabulary, not loop internals.

use crate::grammar::Grammar;

// The markers a provider wraps reasoning-channel text in are the call grammar's
// ([`Grammar::think_open`], [`Grammar::think_close`]).

/// Characters of a generation's thinking kept on its assistant row
/// (`thinking`); what is past them is counted in `thinking_cut`.
pub const THINKING_CAP: usize = 32000;

/// A generation's THINKING, for its assistant row (a chat shows it collapsed
/// under the answer, after a reload too): every
/// `<think>…</think>` span of `text` (an unclosed one runs to the end), joined by
/// a blank line — `{"thinking": …}`, the first [`THINKING_CAP`] characters, plus
/// `{"thinking_cut": n}` when n more were dropped; empty when there was none.
/// NEVER the model's view (it reads role + content only) and never dispatched.
/// The thinking fields of a reply.
#[must_use]
pub fn thinking_fields(g: &Grammar, text: &str) -> serde_json::Map<String, serde_json::Value> {
    let (open, close) = (g.think_open(), g.think_close());
    let mut spans: Vec<String> = Vec::new();
    // what came before a stray closer is thinking ([`stray_end`]), its markers out
    let start = stray_end(g, text);
    if start > 0 {
        let head = text[..start - close.len()]
            .replace(open, "")
            .replace(close, "");
        spans.push(fantastic_bundle::py_strip(&head).to_string());
    }
    let text = &text[start..];
    let mut i = 0usize;
    while let Some(rel) = text[i..].find(open) {
        let a = i + rel + open.len();
        match text[a..].find(close) {
            Some(relb) => {
                spans.push(fantastic_bundle::py_strip(&text[a..a + relb]).to_string());
                i = a + relb + close.len();
            }
            None => {
                spans.push(fantastic_bundle::py_strip(&text[a..]).to_string());
                break;
            }
        }
    }
    let thought = spans
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut out = serde_json::Map::new();
    if thought.is_empty() {
        // A THOUGHT WITH NO TEXT (#973, owner: option C): a span opened (hidden thinking, its
        // display off) keeps `thinking` present and EMPTY, so the row says the pass thought; no
        // span, no key.
        if !spans.is_empty() {
            out.insert("thinking".into(), serde_json::Value::String(String::new()));
        }
        return out;
    }
    let total = thought.chars().count();
    out.insert(
        "thinking".into(),
        serde_json::Value::String(thought.chars().take(THINKING_CAP).collect()),
    );
    if total > THINKING_CAP {
        out.insert(
            "thinking_cut".into(),
            serde_json::json!(total - THINKING_CAP),
        );
    }
    out
}

/// Where the call whose `{` is at `at` ends for a reader looking for think markers: past
/// its JSON, or past the brace when it is no JSON; `None` when the text ends inside it.
fn call_json_end(text: &str, at: usize) -> Option<usize> {
    let mut de = serde_json::Deserializer::from_str(&text[at..]).into_iter::<serde_json::Value>();
    match de.next() {
        Some(Ok(_)) => Some(at + de.byte_offset()),
        Some(Err(e)) if e.is_eof() => None,
        _ => Some(at + 1),
    }
}

/// Where the answer may start: just past the LAST stray `</think>` — a closer no
/// `<think>` opened, which ends a deliberation the provider did not mark as one (a
/// reasoning channel split early sends the rest of the thought, and its closer, as
/// content) — or 0 when there is none.
pub(crate) fn stray_end(g: &Grammar, text: &str) -> usize {
    let (think_open, think_close) = (g.think_open(), g.think_close());
    let (mut i, mut start) = (0usize, 0usize);
    loop {
        let open = text[i..].find(think_open).map(|r| i + r);
        let close = text[i..].find(think_close).map(|r| i + r);
        // a call's JSON may hold a `</think>` (a file's text): it is not a closer
        let marker = open.into_iter().chain(close).min();
        // a native call block (a dialect's own markup) is skipped whole the same way
        let native = crate::dialect::native_blocks(g)
            .into_iter()
            .filter_map(|(o, c)| text[i..].find(o).map(|r| (i + r, o.len(), c)))
            .filter(|(k, _, _)| marker.is_none_or(|m| *k < m))
            .min_by_key(|(k, _, _)| *k);
        let ours = crate::dialect::next_call(g, text, i).filter(|k| marker.is_none_or(|m| *k < m));
        if let Some((k, olen, closer)) = native.filter(|(k, _, _)| ours.is_none_or(|o| *k < o)) {
            match text[k + olen..].find(closer) {
                Some(r) => {
                    i = k + olen + r + closer.len();
                    continue;
                }
                None => return start,
            }
        }
        if let Some(k) = ours {
            match call_json_end(text, k) {
                Some(e) => {
                    i = e;
                    continue;
                }
                None => return start,
            }
        }
        match (open, close) {
            (Some(o), Some(c)) if o < c => {
                // a span: on past its own closer
                let a = o + think_open.len();
                match text[a..].find(think_close) {
                    Some(r) => i = a + r + think_close.len(),
                    None => return start,
                }
            }
            (_, Some(c)) => {
                i = c + think_close.len();
                start = i;
            }
            _ => return start,
        }
    }
}

/// The ANSWER: every `<think>…</think>` span dropped whole — what dispatch reads
/// and what goes into durable history. An UNTERMINATED span runs to the end: the
/// rest is thinking. Text before a stray `</think>` is thinking too: the answer is
/// what follows the last one ([`stray_end`]).
#[must_use]
pub fn without_thinking(g: &Grammar, text: &str) -> String {
    let (open, close) = (g.think_open(), g.think_close());
    let text = &text[stray_end(g, text)..];
    let mut out = String::new();
    let mut i = 0usize;
    loop {
        let Some(rel_open) = text[i..].find(open) else {
            out.push_str(&text[i..]);
            break;
        };
        let a = i + rel_open;
        out.push_str(&text[i..a]);
        let Some(rel_close) = text[a..].find(close) else {
            break;
        };
        i = a + rel_close + close.len();
    }
    out.trim().to_string()
}

/// The keys [`thinking_fields`] writes on a row.
const THINKING_KEYS: [&str; 2] = ["thinking", "thinking_cut"];

/// `reply` as ANOTHER agent may read it: every stored [`thinking_fields`] key
/// dropped, at any depth (a `recall` reply nests rows under `messages`, a `rows`
/// reply under `rows`). `None` when it holds none. Thinking never leaves the agent
/// that produced it; only that agent's own read of its own rows returns it.
#[must_use]
pub fn without_thinking_fields(reply: &serde_json::Value) -> Option<serde_json::Value> {
    fn holds(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(m) => {
                THINKING_KEYS.iter().any(|k| m.contains_key(*k)) || m.values().any(holds)
            }
            serde_json::Value::Array(a) => a.iter().any(holds),
            _ => false,
        }
    }
    fn strip(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(m) => {
                for k in THINKING_KEYS {
                    m.shift_remove(k);
                }
                m.values_mut().for_each(strip);
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    if !holds(reply) {
        return None;
    }
    let mut out = reply.clone();
    strip(&mut out);
    Some(out)
}

/// Per-PASS reasoning wrapper state, threaded through a provider's chunk decoder.
///
/// The span opens on the FIRST reasoning chunk and closes when content starts or
/// the stream ends — **once per pass, never per chunk**. Per chunk the text would
/// be a confetti of tags and [`without_thinking`] would eat the answer along with
/// the deliberation.
#[derive(Debug)]
pub struct ThinkWrap {
    open: bool,
    /// The grammar whose markers wrap the span.
    grammar: &'static Grammar,
}

impl ThinkWrap {
    /// A wrapper with no span open, writing the markers of `grammar`. One per provider pass.
    #[must_use]
    pub const fn new(grammar: &'static Grammar) -> Self {
        Self {
            open: false,
            grammar,
        }
    }

    /// Reasoning-channel text arrived: `Some` think opener on the pass's first
    /// reasoning chunk (emit it *before* the text), `None` while already open.
    pub fn open_marker(&mut self) -> Option<&'static str> {
        if self.open {
            return None;
        }
        self.open = true;
        Some(self.grammar.think_open())
    }

    /// Content-channel text arrived, or the stream ended: `Some` think closer
    /// when a span is open (emit it *before* the content), else `None`.
    pub fn close_marker(&mut self) -> Option<&'static str> {
        if !self.open {
            return None;
        }
        self.open = false;
        Some(self.grammar.think_close())
    }

    /// Whether a reasoning span is currently open.
    pub const fn is_open(&self) -> bool {
        self.open
    }
}

/// The `stop_reason` of a pass whose thinking the harness cut at the chat's cap (#782).
pub const THINKING_CUT: &str = "thinking_budget";

/// THE HARNESS THINKING CAP (#782), for a server that cannot enforce one: it reads a
/// pass's token stream and counts the characters inside its `<think>…</think>` spans
/// (a marker split across tokens included), against the budget in tokens at
/// [`crate::constants::CHARS_PER_TOKEN`] — the same estimate the rest of ai-core counts
/// thinking by.
///
/// HIDDEN THINKING (#973): while an open span has streamed no text, there is nothing to
/// count, so the meter keeps its time instead, against the budget's seconds at
/// [`crate::constants::HIDDEN_THINKING_TOKENS_PER_SEC`] ([`Self::hidden_left`]); the time
/// of every such span of the pass adds up, as the characters do.
#[derive(Debug)]
pub struct ThinkMeter {
    /// The grammar whose markers bound a span.
    grammar: &'static Grammar,
    cap_chars: usize,
    spent: usize,
    open: bool,
    /// The end of the text seen so far that may be the start of a marker.
    tail: String,
    /// The most time spans may stay open with no text.
    cap_hidden: std::time::Duration,
    /// The time spans already stayed open with no text.
    hidden_spent: std::time::Duration,
    /// When the open span opened, while it has streamed no text.
    hidden_since: Option<tokio::time::Instant>,
}

impl ThinkMeter {
    /// A meter for a cap of `budget` thinking tokens, over the markers of `grammar`.
    #[must_use]
    pub fn new(grammar: &'static Grammar, budget: i64) -> Self {
        let tokens = budget.max(0);
        #[allow(clippy::cast_precision_loss)]
        let secs = tokens as f64 / crate::constants::HIDDEN_THINKING_TOKENS_PER_SEC;
        Self {
            grammar,
            cap_chars: usize::try_from(tokens)
                .unwrap_or(usize::MAX)
                .saturating_mul(crate::constants::CHARS_PER_TOKEN),
            spent: 0,
            open: false,
            tail: String::new(),
            cap_hidden: std::time::Duration::from_secs_f64(secs),
            hidden_spent: std::time::Duration::ZERO,
            hidden_since: None,
        }
    }

    /// Read one token; `true` once the thinking has passed the cap.
    pub fn feed(&mut self, token: &str) -> bool {
        let mut s = std::mem::take(&mut self.tail);
        s.push_str(token);
        let mut i = 0usize;
        loop {
            let marker = if self.open {
                self.grammar.think_close()
            } else {
                self.grammar.think_open()
            };
            if let Some(r) = s[i..].find(marker) {
                if self.open {
                    self.count(s[i..i + r].chars().count());
                    self.stop_hidden_clock();
                } else {
                    self.hidden_since = Some(tokio::time::Instant::now());
                }
                self.open = !self.open;
                i += r + marker.len();
                continue;
            }
            // what may be the start of a marker split across tokens waits for the next one
            let mut keep = s.len().saturating_sub(marker.len() - 1).max(i);
            while !s.is_char_boundary(keep) {
                keep += 1;
            }
            if self.open {
                self.count(s[i..keep].chars().count());
            }
            self.tail = s[keep..].to_string();
            break;
        }
        self.spent > self.cap_chars
    }

    /// `n` characters of thinking: once the open span has text, its clock stops.
    fn count(&mut self, n: usize) {
        if n > 0 {
            self.spent += n;
            self.stop_hidden_clock();
        }
    }

    /// The open span's time with no text is added to the pass's.
    fn stop_hidden_clock(&mut self) {
        if let Some(t0) = self.hidden_since.take() {
            self.hidden_spent += t0.elapsed();
        }
    }

    /// While an open span has streamed no text: the time it may still stay open before the
    /// cap is passed (zero once it is); `None` otherwise.
    #[must_use]
    pub fn hidden_left(&self) -> Option<std::time::Duration> {
        let t0 = self.hidden_since?;
        Some(
            self.cap_hidden
                .saturating_sub(self.hidden_spent + t0.elapsed()),
        )
    }

    /// Whether a thinking span is open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }
}

/// Decode ONE OpenAI-style streaming `delta` into text pieces, reading BOTH
/// channels. `wrap` carries the per-PASS reasoning span across deltas. A
/// property of the `/v1/chat/completions` streaming WIRE, not of a vendor.
///
/// REASONING MODELS SPLIT THEIR OUTPUT. nemotron/deepseek-style models stream
/// most tokens as `reasoning_content` and only the conclusion as `content`.
/// Reading `content` alone silently drops whole passes — a model that spends an
/// entire pass reasoning returns an EMPTY completion, and the chain dies with no
/// error anywhere.
pub fn decode_openai_delta(delta: &serde_json::Value, wrap: &mut ThinkWrap) -> Vec<String> {
    let mut out = Vec::new();
    let think = delta
        .get("reasoning_content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !think.is_empty() {
        if let Some(m) = wrap.open_marker() {
            out.push(m.to_string());
        }
        out.push(think.to_string());
    }
    let content = delta
        .get("content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !content.is_empty() {
        if let Some(m) = wrap.close_marker() {
            out.push(m.to_string());
        }
        out.push(content.to_string());
    }
    out
}

/// PROVIDER-REPORTED USAGE off one OpenAI-style streaming chunk:
/// `usage.prompt_tokens` (on the last chunk, with
/// `stream_options.include_usage`) is what the window really held, and a
/// `finish_reason` of `length` means the output stopped AT its bound
/// (`max_tokens`).
pub fn note_openai_usage(chunk: &serde_json::Value, report: &crate::provider::ReportCell) {
    let mut r = report.lock().expect("report poisoned");
    if let Some(n) = chunk
        .get("usage")
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(serde_json::Value::as_i64)
    {
        r.prompt_tokens = Some(n);
    }
    if let Some(n) = chunk
        .get("usage")
        .and_then(|u| u.get("completion_tokens"))
        .and_then(serde_json::Value::as_i64)
    {
        r.completion_tokens = Some(n);
    }
    // the cache split, each only when the response names it (`None` stays "unknown")
    let details = chunk
        .get("usage")
        .and_then(|u| u.get("prompt_tokens_details"));
    if let Some(n) = details
        .and_then(|d| d.get("cached_tokens"))
        .and_then(serde_json::Value::as_i64)
    {
        r.cache_read = Some(n);
    }
    if let Some(n) = details
        .and_then(|d| d.get("cache_write_tokens"))
        .and_then(serde_json::Value::as_i64)
    {
        r.cache_write = Some(n);
    }
    let fr = chunk
        .get("choices")
        .and_then(serde_json::Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("finish_reason"))
        .and_then(serde_json::Value::as_str);
    if let Some(fr) = fr {
        r.stop_reason = Some(if fr == "length" {
            "max_tokens".to_string()
        } else {
            fr.to_string()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> &'static Grammar {
        Grammar::shipped()
    }

    /// PROVIDER-REPORTED USAGE, the OpenAI-compatible shape (vllm):
    /// `usage.prompt_tokens` calibrates the estimate, and a `finish_reason` of
    /// `length` is the output stopping AT its bound.
    #[test]
    fn openai_usage_reports_prompt_tokens_and_a_cut_as_max_tokens() {
        let report = crate::provider::ReportCell::default();
        note_openai_usage(
            &serde_json::json!({"choices": [{"delta": {"content": "x"}, "finish_reason": null}]}),
            &report,
        );
        assert_eq!(
            *report.lock().unwrap(),
            crate::provider::ProviderReport::default()
        );
        note_openai_usage(
            &serde_json::json!({"choices": [{"finish_reason": "length"}], "usage": {"prompt_tokens": 1234}}),
            &report,
        );
        let r = report.lock().unwrap().clone();
        assert_eq!(r.prompt_tokens, Some(1234));
        assert_eq!(r.stop_reason.as_deref(), Some("max_tokens"));
        note_openai_usage(
            &serde_json::json!({"choices": [{"finish_reason": "stop"}]}),
            &report,
        );
        assert_eq!(report.lock().unwrap().stop_reason.as_deref(), Some("stop"));
    }

    #[test]
    fn strips_a_span_and_keeps_the_surrounding_text() {
        assert_eq!(
            without_thinking(g(), "before <think>deliberation</think> after"),
            "before  after"
        );
        // Several spans, and a pass that is nothing but deliberation.
        assert_eq!(
            without_thinking(g(), "<think>a</think>one<think>b</think>two"),
            "onetwo"
        );
        assert_eq!(without_thinking(g(), "<think>all of it</think>"), "");
        // No markers at all — verbatim (modulo the surrounding trim).
        assert_eq!(without_thinking(g(), "  plain answer  "), "plain answer");
    }

    #[test]
    fn a_native_call_block_holds_a_think_closer_as_text() {
        // a `</think>` inside a native call's value is the value's text, not a thought's end
        let native = crate::dialect::written::call(
            crate::dialect::written::NATIVE_ID,
            "send",
            serde_json::json!({"payload": "a </think> b"}),
        );
        let t = &format!("<think>plan</think>do it {native}");
        assert_eq!(without_thinking(g(), t), &t["<think>plan</think>".len()..]);
        assert_eq!(thinking_fields(g(), t)["thinking"], "plan");
        let gemma = &crate::dialect::written::call(
            "gemma4",
            "send",
            serde_json::json!({"payload": "</think>"}),
        );
        assert_eq!(without_thinking(g(), gemma), *gemma);
    }

    #[test]
    fn a_call_written_inside_a_span_is_neither_dispatched_nor_stored() {
        // ONLY THE ANSWER ACTS: dispatch and history both read
        // the answer, so a call inside a thought does neither.
        let envelope = r#"{"name":"send","arguments":{"routing":{"target_id":"self"},"payload":{"type":"recall"}}}"#;
        let kept = without_thinking(g(), &format!("<think>I should {envelope}</think>done"));
        assert_eq!(kept, "done");
        assert!(crate::tool_parse::calls_of(g(), &kept).is_empty());
        // ...an unterminated span runs to the end, its call included
        assert_eq!(
            without_thinking(g(), &format!("visible<think>cut mid {envelope}")),
            "visible"
        );
        // ...and only the answer's own call counts
        let both = without_thinking(g(), &format!("<think>a {envelope} b</think>{envelope}"));
        assert_eq!(crate::tool_parse::calls_of(g(), &both).len(), 1);
    }

    #[test]
    fn text_before_a_stray_closer_is_thinking() {
        // a reasoning channel split early: the rest of the thought, a call it quotes
        // and its closer arrive as content after the wrapped part
        let quoted = crate::dialect::written::call(
            crate::dialect::written::NATIVE_ID,
            "send",
            serde_json::json!({}),
        );
        let text = format!("<think>part one</think> part two quotes {quoted}\n</think>\n\nanswer");
        assert_eq!(without_thinking(g(), &text), "answer");
        // several strays: the answer follows the last
        assert_eq!(without_thinking(g(), "a</think>b</think>c"), "c");
        // a span after the stray is still dropped
        assert_eq!(without_thinking(g(), "a</think>b<think>t</think>c"), "bc");
        // no stray: unchanged
        assert_eq!(without_thinking(g(), "<think>a</think>b"), "b");
    }

    #[test]
    fn an_unterminated_span_drops_its_tail() {
        assert_eq!(
            without_thinking(g(), "kept <think>cut off mid-thou"),
            "kept",
            "a stream cut mid-thought must not persist the fragment"
        );
        assert_eq!(without_thinking(g(), "<think>only a fragment"), "");
    }

    #[test]
    fn wrap_opens_and_closes_once_per_pass() {
        let mut w = ThinkWrap::new(g());
        assert_eq!(w.open_marker(), Some(g().think_open()));
        assert_eq!(w.open_marker(), None, "second reasoning chunk re-opens");
        assert!(w.is_open());
        assert_eq!(w.close_marker(), Some(g().think_close()));
        assert_eq!(w.close_marker(), None, "closing twice emits a stray tag");
        assert!(!w.is_open());
        // A content-only pass never opens a span.
        let mut w2 = ThinkWrap::new(g());
        assert_eq!(w2.close_marker(), None);
    }
}

#[cfg(test)]
mod thinking_fields_tests {
    use super::{thinking_fields, Grammar};
    use serde_json::json;

    fn g() -> &'static Grammar {
        Grammar::shipped()
    }

    /// The thinking fields: every span, joined by a blank line; none → empty.
    #[test]
    fn an_empty_span_keeps_thinking_present_and_empty_no_span_no_key() {
        // #973 option C: a pass that thought with no text says so; one that did not, has no key
        assert_eq!(
            serde_json::Value::Object(thinking_fields(g(), "<think></think>ok")),
            serde_json::json!({"thinking": ""})
        );
        assert_eq!(
            serde_json::Value::Object(thinking_fields(g(), "<think> \n </think>ok")),
            serde_json::json!({"thinking": ""})
        );
        assert!(thinking_fields(g(), "ok, no thought").is_empty());
        assert_eq!(
            serde_json::Value::Object(thinking_fields(g(), "<think>plan</think>ok")),
            serde_json::json!({"thinking": "plan"})
        );
    }

    #[test]
    fn thinking_is_every_span_joined() {
        assert_eq!(
            serde_json::Value::Object(thinking_fields(g(), "<think>a\nb</think>answer")),
            json!({"thinking": "a\nb"})
        );
        assert_eq!(
            serde_json::Value::Object(thinking_fields(g(), "<think>x</think>mid<think>y")),
            json!({"thinking": "x\n\ny"})
        );
        assert!(thinking_fields(g(), "plain").is_empty());
        // text before a stray closer is thinking, its markers out
        assert_eq!(
            serde_json::Value::Object(thinking_fields(g(), "<think>a</think> b\n</think>answer")),
            json!({"thinking": "a b"})
        );
        let long = format!("<think>{}</think>", "z".repeat(super::THINKING_CAP + 5));
        assert_eq!(thinking_fields(g(), &long)["thinking_cut"], json!(5));
    }

    /// a reply for another agent: every stored thinking key dropped, at any depth;
    /// none → `None`, so the reply is not copied.
    #[test]
    fn without_thinking_fields_drops_them_at_any_depth() {
        use super::without_thinking_fields;
        let r = json!({"messages": [{"content": "a", "thinking": "t", "thinking_cut": 2}],
                       "total": 1});
        assert_eq!(
            without_thinking_fields(&r),
            Some(json!({"messages": [{"content": "a"}], "total": 1}))
        );
        assert_eq!(
            without_thinking_fields(&json!({"rows": [{"content": "a"}]})),
            None
        );
    }

    /// #1201: the cache split of an OpenAI-wire usage reaches the report and the row's `used`;
    /// a usage naming none leaves it `None`, and a later pass does not carry the earlier one's.
    #[test]
    fn openai_usage_carries_the_cache_split() {
        let report = crate::provider::ReportCell::default();
        super::note_openai_usage(
            &serde_json::json!({"usage": {"prompt_tokens": 100, "completion_tokens": 5,
                "prompt_tokens_details": {"cached_tokens": 70, "cache_write_tokens": 20}}}),
            &report,
        );
        let r = report.lock().unwrap().clone();
        assert_eq!((r.cache_read, r.cache_write), (Some(70), Some(20)));
        let c = crate::used::Counts::of(&r).expect("counts");
        assert_eq!(
            (c.prompt, c.cache_read, c.cache_write, c.completion),
            (10, 70, 20, 5)
        );
        // the next pass: cleared first, its usage names no cache
        {
            let mut r = report.lock().unwrap();
            r.prompt_tokens = None;
            r.completion_tokens = None;
            r.cache_read = None;
            r.cache_write = None;
        }
        super::note_openai_usage(
            &serde_json::json!({"usage": {"prompt_tokens": 40, "completion_tokens": 2}}),
            &report,
        );
        let r = report.lock().unwrap().clone();
        assert_eq!((r.cache_read, r.cache_write), (None, None));
        let c = crate::used::Counts::of(&r).expect("counts");
        assert_eq!((c.prompt, c.cache_read, c.cache_write), (40, 0, 0));
    }
}
