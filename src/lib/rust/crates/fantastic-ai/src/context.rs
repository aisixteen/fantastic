//! Context-window budgeting primitives for the overflow strategies — a
//! char-based token ESTIMATE, deliberately tokenizer-agnostic (exactness
//! is irrelevant for a fit-to-window budget, and tiktoken would be the
//! WRONG tokenizer for gemma/nemotron). Plus window/budget resolution off
//! the agent record meta.

use crate::constants::{BUDGET_FLOOR, CHARS_PER_TOKEN};
use crate::dialect::Dialect;
use fantastic_bundle::py_json_dumps;
use serde_json::{json, Map, Value};

/// Rough token estimate for ONE message — counts the SERIALIZED form, because
/// role + content + the JSON envelope all consume real context.
///
/// It counts what it is given: on the pass path that is the message as the pass sends
/// it ([`crate::model_format::pass::Pass::tokens`]), so no stored attribute and no
/// internal key is counted.
pub fn estimate_one(message: &Value) -> i64 {
    // THE `json.dumps` SHAPE AND ITS LENGTH: `, `/`: ` separators, `\uXXXX`
    // escapes (ensure_ascii), and CODE POINTS. `serde_json`'s compact separators
    // and byte length made every estimate smaller — by 2 chars per
    // key, and by 5 per non-ASCII character.
    let n = py_json_dumps(message, true, None).chars().count();
    n.div_ceil(CHARS_PER_TOKEN) as i64
}

/// Sum of [`estimate_one`] across a message slice.
pub fn estimate_tokens(messages: &[Value]) -> i64 {
    messages.iter().map(estimate_one).sum()
}

/// The model's usable window, by STATIC precedence (no fallback-chain):
/// `context_window` (the explicit per-agent override — works on any
/// backend incl. vllm/responses which have no `num_ctx`) → `num_ctx`
/// (ollama's real knob) → `model_window`, THE BACKEND'S OWN window
/// ([`crate::agent_loop::BackendConfig::model_window`]):
/// [`crate::constants::DEFAULT_CONTEXT_WINDOW`]
/// for a server whose window the kernel cannot know, the model's real window
/// where the backend can read it. Named at every call — a backend's window is never assumed.
pub fn resolve_context_window(meta: &Map<String, Value>, model_window: i64) -> i64 {
    for key in ["context_window", "num_ctx"] {
        if let Some(v) = meta.get(key).and_then(Value::as_i64) {
            return v;
        }
    }
    model_window
}

/// Output headroom reserved out of the window: the record's `output_reserve` (its
/// declared range and default are the record's, see [`crate::record::AiRecord`]).
pub fn output_reserve(meta: &Map<String, Value>) -> i64 {
    crate::record::ai::RECORD
        .get(meta, "output_reserve")
        .and_then(|v| v.as_i64())
        .expect("output_reserve declares its default")
}

/// Token budget for the INPUT (window minus output headroom), floored.
pub fn budget(meta: &Map<String, Value>, model_window: i64) -> i64 {
    (resolve_context_window(meta, model_window) - output_reserve(meta)).max(BUDGET_FLOOR)
}

/// A fold summary's budget, in tokens: the record's `summary_tokens` (its declared
/// minimum and default are the record's, see [`crate::record::AiRecord`]). Read at every
/// fold, so an edit applies to a living chat.
pub fn summary_tokens(meta: &Map<String, Value>) -> i64 {
    crate::record::ai::RECORD
        .get(meta, "summary_tokens")
        .and_then(|v| v.as_i64())
        .expect("summary_tokens declares its default")
}

/// How many times a fold summary over its budget is asked again: the record's
/// `summary_retries` (its declared range and default are the record's).
pub fn summary_retries(meta: &Map<String, Value>) -> usize {
    crate::record::ai::RECORD
        .get(meta, "summary_retries")
        .and_then(|v| v.as_i64())
        .expect("summary_retries declares its default") as usize
}

/// THE MARKS A COMPACTION RUNS ON, as shares: the trigger is the record's
/// `fold_threshold` (percent of the budget); the others are the constants written for the
/// default threshold ([`crate::constants::FOLD_THRESHOLD`]) in the same ratio to the
/// chat's own, so a compaction always lands under its trigger. At the default every share
/// is the constant itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marks {
    /// The projection fires once the whole prompt passes this share of the budget.
    pub trigger: f64,
    /// A compaction lands at this share ([`crate::constants::LOW`] at the default).
    pub low: f64,
    /// The fold strategy folds once the view passes this share of the body budget
    /// ([`crate::constants::FOLD_AT`] at the default); never over the whole of it.
    pub fold_at: f64,
    /// The strip strategy strips once the view passes this share of the body budget (the
    /// whole of it at the default); never over the whole of it.
    pub strip_at: f64,
}

impl Marks {
    /// The marks of the threshold `percent`.
    #[must_use]
    pub fn of(percent: i64) -> Self {
        let scale = percent as f64 / crate::constants::FOLD_THRESHOLD as f64;
        Self {
            trigger: percent as f64 / 100.0,
            low: crate::constants::LOW * scale,
            fold_at: (crate::constants::FOLD_AT * scale).min(1.0),
            strip_at: scale.min(1.0),
        }
    }
}

/// The record's `fold_threshold`, in percent (its declared range and default are the
/// record's). Read at every pass, so an edit applies to a living chat.
pub fn fold_threshold(meta: &Map<String, Value>) -> i64 {
    crate::record::ai::RECORD
        .get(meta, "fold_threshold")
        .and_then(|v| v.as_i64())
        .expect("fold_threshold declares its default")
}

/// The chat's compaction marks ([`Marks::of`] its `fold_threshold`).
pub fn marks(meta: &Map<String, Value>) -> Marks {
    Marks::of(fold_threshold(meta))
}

/// Tokens a chat template adds around one message (role markers, separators) — a
/// generous bound (Qwen's ChatML adds ~5).
pub const MESSAGE_OVERHEAD: i64 = 16;

/// An UPPER bound on the prompt's tokens: every byte of each message's role and
/// content (a byte-level BPE token is at least one byte) plus
/// [`MESSAGE_OVERHEAD`] per message. Never below the server's count, so a pass it
/// lets keep its `max_tokens` fits the window.
#[must_use]
pub fn prompt_bound(messages: &[Value]) -> i64 {
    messages
        .iter()
        .map(|m| {
            let role = m.get("role").map(crate::helpers::shown).unwrap_or_default();
            let content = match m.get("content") {
                Some(Value::String(s)) => s.len(),
                Some(v) => serde_json::to_string(v).map_or(0, |s| s.len()),
                None => "null".len(),
            };
            i64::try_from(role.len() + content).unwrap_or(i64::MAX) + MESSAGE_OVERHEAD
        })
        .sum()
}

/// The agent's configured `recent_n` (verbatim recent messages kept by
/// compact/truncate); its range and default are the record's declared ones.
pub fn recent_n(meta: &Map<String, Value>) -> usize {
    crate::record::ai::RECORD
        .get(meta, "recent_n")
        .and_then(|v| v.as_i64())
        .expect("recent_n declares its default") as usize
}

/// Tokens a reply may occupy INLINE in the model's next pass. Above this it is
/// stored and digested. An eighth of the input budget: a 12k window inlines
/// ~1.4k tokens (a reflect, an error, a short read) and digests a 6.8KB file
/// body.
#[must_use]
pub fn inline_cap(meta: &Map<String, Value>, model_window: i64) -> i64 {
    (budget(meta, model_window) / 8).max(BUDGET_FLOOR)
}

/// The tokens of a reply as the model of a chat in `dialect` reads it: what the inline cap is
/// compared with, by the delivery and by each verb that trims its page to it.
#[must_use]
pub fn reply_tokens(dialect: &Dialect, verb: &str, reply: &Value) -> i64 {
    let read = crate::model_format::stored::reply(dialect, verb, reply)
        .unwrap_or_else(|_| crate::tool_parse::render_reply(reply));
    estimate_one(&json!({"role": "user", "content": read}))
}

/// THE CAP INVARIANT. Every verb an agent calls on itself must answer UNDER the
/// inline cap, or its answer is stored and digested and the model pulls its own
/// reply (a large grep result comes back as a receipt and the run drowns in
/// pulls). Keep items from the front while the
/// rendered reply fits. Returns `(kept, truncated)`.
///
/// MEASURED AS THE MODEL READS IT, in the chat's dialect ([`reply_tokens`]), with headroom for the envelope the verb
/// wraps around these items (`total`, `next`, …). JSON escaping inflates raw
/// text by up to ~30% on newline-heavy bodies; the margin is what keeps "fits"
/// true at the seam.
///
/// NEVER AN EMPTY PAGE WHILE ITEMS REMAIN (#1069): an item that alone is over the
/// cap still goes out, ALONE on its page, and the reply then takes the existing
/// over-cap form (stored and digested, pulled by the model). An empty page read as
/// the end (`next: null`) and stopped paging before the older items. `truncated`
/// is true only when items remain after it, so the cursor points past it. A limit
/// already met (a negative one) is still the empty page.
///
/// A FEW RENDERINGS, NOT ONE PER ITEM (#1327): the page is doubled until it is over the cap,
/// then the cut is halved in between, so its cost grows with what it holds. `entry` writes an
/// item as the page shows it, and only the items a page is tried with are written (#1357).
#[must_use]
pub fn fit_reply<T>(
    items: &[T],
    entry: impl Fn(&T) -> Value,
    cap_tokens: i64,
    limit: Option<i64>,
    dialect: &Dialect,
    verb: &str,
) -> (Vec<Value>, bool) {
    let cap = (cap_tokens as f64 * 0.8) as i64;
    // SIGNED: a NEGATIVE limit is already satisfied by the empty page, so it returns one;
    // `as usize` alone turned `-1` into "no limit" and served every row that fit.
    let max = limit.map_or(items.len(), |l| items.len().min(l.max(0) as usize));
    let mut written: Vec<Value> = Vec::new();
    let write = |written: &mut Vec<Value>, n: usize| {
        let from = written.len().min(n);
        written.extend(items[from..n].iter().map(&entry));
    };
    let mut fits = |n: usize| {
        write(&mut written, n);
        reply_tokens(dialect, verb, &Value::Array(written[..n].to_vec())) <= cap
    };
    // the longest page known to fit, the shortest known not to
    let (mut fit, mut over) = (0usize, max + 1);
    while fit + 1 < over {
        let n = if over > max {
            (fit * 2).clamp(1, max)
        } else {
            fit + (over - fit) / 2
        };
        if fits(n) {
            fit = n;
        } else {
            over = n;
        }
    }
    let kept = if fit == 0 { max.min(1) } else { fit };
    write(&mut written, kept);
    written.truncate(kept);
    (written, kept < items.len())
}

#[cfg(test)]
mod tests {
    use crate::dialect::Dialect;
    use serde_json::{json, Value};

    fn json_form() -> &'static Dialect {
        crate::dialect::by_id("json")
    }

    fn fit_reply(items: &[Value], cap: i64, limit: Option<i64>) -> (Vec<Value>, bool) {
        super::fit_reply(items, Value::clone, cap, limit, json_form(), "history")
    }

    /// Ids of every item, paged through with `fit_reply` the way `history` pages:
    /// each page resumes past the last kept item while `truncated` says more remain.
    fn page_all(items: &[Value], cap: i64) -> Vec<Vec<i64>> {
        let mut pages = Vec::new();
        let mut from = 0;
        loop {
            let (kept, more) = fit_reply(&items[from..], cap, None);
            assert!(
                !kept.is_empty() || from == items.len(),
                "an empty page while items remain at {from}"
            );
            from += kept.len();
            pages.push(kept.iter().map(|v| v["id"].as_i64().unwrap()).collect());
            if !more {
                return pages;
            }
        }
    }

    fn row(id: i64, chars: usize) -> Value {
        json!({"id": id, "head": "x".repeat(chars)})
    }

    #[test]
    fn a_window_with_one_row_over_the_cap_pages_through_every_row() {
        // cap 256 tokens → 204 after the margin ≈ 816 chars: rows of 100 chars fit
        // several to a page, the 5000-char row is over the cap on its own
        let items = vec![
            row(1, 100),
            row(2, 100),
            row(3, 5000),
            row(4, 100),
            row(5, 100),
        ];
        let pages = page_all(&items, 256);
        let seen: Vec<i64> = pages.concat();
        assert_eq!(seen, vec![1, 2, 3, 4, 5], "{pages:?}");
        assert!(
            pages.contains(&vec![3]),
            "the row over the cap goes out alone: {pages:?}"
        );
    }

    #[test]
    fn a_first_row_over_the_cap_goes_out_alone_and_points_past_itself() {
        let items = vec![row(1, 5000), row(2, 10)];
        let (kept, more) = fit_reply(&items, 256, None);
        assert_eq!(kept, vec![items[0].clone()]);
        assert!(more, "a row remains after it");
        let (kept, more) = fit_reply(&items[..1], 256, None);
        assert_eq!(kept.len(), 1, "the only row still goes out");
        assert!(!more, "nothing remains after the last row");
    }

    #[test]
    fn a_met_limit_is_still_the_empty_page() {
        let items = vec![row(1, 5000)];
        assert_eq!(fit_reply(&items, 256, Some(-1)), (vec![], true));
        assert_eq!(fit_reply(&items, 256, Some(0)), (vec![], true));
        assert_eq!(fit_reply(&[], 256, None), (vec![], false));
    }

    /// #1327: the cost of a page grows with what it holds, not with its square: judged
    /// against one rendering of all the rows, so the machine's speed does not count.
    #[test]
    fn a_long_page_is_cut_in_a_few_renderings_of_it() {
        let items: Vec<Value> = (1..=1000).map(|i| row(i, 300)).collect();
        let all = Value::Array(items.clone());
        // what the first rendering of a process loads is not counted
        let _ = super::reply_tokens(json_form(), "history", &all);
        let at = std::time::Instant::now();
        let whole = super::reply_tokens(json_form(), "history", &all);
        let one = at.elapsed();
        let cap = whole; // 80 percent of the rows fit
        let at = std::time::Instant::now();
        let (kept, more) = fit_reply(&items, cap, None);
        let took = at.elapsed();
        assert!(
            more && kept.len() > 700 && kept.len() < 1000,
            "{}",
            kept.len()
        );
        assert!(took < one * 60, "one rendering {one:?}, the page {took:?}");
    }

    #[test]
    fn rows_under_the_cap_page_as_before() {
        let items: Vec<Value> = (1..=20).map(|i| row(i, 100)).collect();
        let (kept, more) = fit_reply(&items, 256, None);
        assert!(more && kept.len() > 1 && kept.len() < 20, "{}", kept.len());
    }
}
