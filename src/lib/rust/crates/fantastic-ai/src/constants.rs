//! THE TUNABLES of ai-core — every number the loop, the context machinery and the
//! fold strategy run on, in ONE place. Each keeps the note that says why it has
//! the value it has; a change here is a change to measured behaviour, so
//! re-measure before moving one.
//! The constants are grouped by what they govern.
//!
//! The modules that use these re-export them by name
//! (`crate::strategies::fold::KEEP_TAIL`, `crate::SEND_TIMEOUT_SECS`, …),
//! so every existing path keeps working. Nothing here may depend on another
//! ai-core module.

// ─── the context window ─────────────────────────────────

/// ~chars per token for the estimate.
pub const CHARS_PER_TOKEN: usize = 4;
/// Default window when nothing is configured.
///
/// Was 4096, which no longer fit the kernel's OWN system block: budget =
/// 4096 − 1024 output reserve = 3072 against a ~3174-token default prompt, so
/// every agent created without an explicit `context_window` failfasted
/// `too_small` before the model was ever called. The margin had reached zero
/// and a ~100-token verb-doc addition took it negative.
///
/// 128k is not a guess about any particular model: it is the window a caller
/// gets when they say NOTHING, and the honest default is one that fits this
/// kernel's own prompt with room to work. A model with a smaller real window is
/// named on the record (`context_window`, or ollama's `num_ctx`) — the explicit
/// lever always wins.
pub const DEFAULT_CONTEXT_WINDOW: i64 = 131_072;
/// Never project to a budget below this.
pub const BUDGET_FLOOR: i64 = 256;

// ─── the pass loop ─────────────────────────────────────────

/// Fold rows between automatic recalls.
pub const RECALL_EVERY: usize = 3;

/// THE TRIGGER, in percent of the budget, of a chat that sets no `fold_threshold`
/// ([`crate::context::marks`]): compaction fires once the calibrated prompt passes this
/// share of the budget — early enough that the summariser itself has headroom. The
/// other marks ([`LOW`], [`FOLD_AT`], the strip's high mark) are written for this value
/// and follow a chat's own threshold in the same ratio.
pub const FOLD_THRESHOLD: i64 = 80;

/// THE LONGEST WAIT A SERVER MAY STATE (its `Retry-After`) that a retry of the link
/// holds off for, in seconds: a longer one is not waited out, the pass fails.
pub const RETRY_AFTER_MAX_SECS: u64 = 120;

/// Default per-`send` ceiling, in seconds — the root record's `send_timeout`
/// field overrides it per kernel (see [`send_timeout_secs`]); a slow LOCAL model
/// can raise it there (the hard ceiling per generation;
/// releases the lock). The same field is the route's default per-call deadline
/// (see `route::route_deadline`).
pub const SEND_TIMEOUT_SECS: f64 = 600.0;

/// The output budget a request carries when the record names no `max_tokens`
/// (#495): bounded, so a degenerate generation is cut by the model's own stop
/// long before [`SEND_TIMEOUT_SECS`] instead of asking for the model's maximum.
pub const DEFAULT_PASS_TOKENS: i64 = 260_000;

/// HIDDEN THINKING ON THE CLOCK (#973): a thinking span that streams no text (a model that
/// thinks by itself with its display off) has no characters to count against the pass's
/// thinking cap ([`crate::record::thinking_cap`]), so the harness bounds how long it stays
/// open instead, at this many tokens a second: the cap's tokens over this rate are its
/// seconds (a cap of 8192 tokens is about 164 s). A pass with no cap (its chat names no
/// `max_tokens`) has no clock either. A slow rate, so only a runaway is cut: a hermes-type
/// answer that thought 16-18k tokens in 227 s thought ~75 tokens a second.
pub const HIDDEN_THINKING_TOKENS_PER_SEC: f64 = 50.0;

/// The default `max_tokens` for a record that names none: [`DEFAULT_PASS_TOKENS`],
/// never above `model_max` — the model's own maximum. Such a pass has no thinking cap
/// ([`crate::record::thinking_cap`]), so nothing is added for one.
#[must_use]
pub fn default_max_tokens(model_max: i64) -> i64 {
    DEFAULT_PASS_TOKENS.min(model_max)
}

/// The effective per-`send` ceiling of THIS kernel: the root record's existing
/// `send_timeout` field (any finite positive number, no floor), else
/// [`SEND_TIMEOUT_SECS`]. A float: `0.05` is a sub-second ceiling and the ceiling
/// printed in a refusal reads like a float (`600.0s`). It is the kernel's own
/// field, so two kernels in one process hold their own ceilings.
pub fn send_timeout_secs(kernel: &fantastic_kernel::Kernel) -> f64 {
    kernel
        .root()
        .and_then(|r| r.record().meta.get("send_timeout").cloned())
        .and_then(|v| v.as_f64())
        .unwrap_or(SEND_TIMEOUT_SECS)
}

/// Recursion guard: AI→AI→… chains refuse past this depth (the old
/// `MAX_CALL_DEPTH`). The guard is the KERNEL's (`call_guard`), shared by
/// every bundle, so the value lives there; it is named here so this file lists
/// every number ai-core runs on.
pub use fantastic_kernel::call_guard::MAX_CALL_DEPTH;

// ─── folds ────────────────────────────────────────────────

// ─── projection ─────────────────────────────────

/// Fixed token budget reserved at the seam for the notice WRAPPER prose
/// (everything in the notice except the summary the strategy already
/// pays for). Keeps ONE budget authority.
///
/// MEASURED, not guessed. It was 80 against a real envelope of ~132, and that
/// 50-token shortfall was not harmless: it put the strategy's projection just
/// over budget, which woke the seam's backstop, which trims from the FRONT —
/// where `compact` had just pinned the goal message. The under-reserve was
/// therefore the mechanism that undid "PIN THE GOAL". Re-measure this if the
/// notice text changes.
pub const NOTICE_ENVELOPE_RESERVE: i64 = 160;

// ─── the strip strategy ────────────────────────

/// Strip down to this fraction of the budget once over it.
pub const LOW: f64 = 0.6;

// ─── the fold strategy ──────────────────────────

/// The longest a fold title may be, in chars.
pub const MAX_TITLE: usize = 140;

/// THE SUMMARY BUDGET: a fold summary gets a FIXED 1024
/// tokens, and the model is told exactly that number; the fold's mechanical index
/// rides beside it, outside the budget. A budget derived from the span (a fifth of
/// it, minus the index) puts short, user-heavy chat spans on a tiny floor the
/// model overshoots, and nothing folds.
/// The number is the default of the record's `summary_tokens`
/// ([`crate::context::summary_tokens`]); a chat may set its own.
pub const SUMMARY_BUDGET: i64 = 1024;
/// Re-summarises after the first answer; past them the fold fails LOUD (the pass
/// ends `reason: fold_summary`), never a silent unfolded span. The default of the
/// record's `summary_retries` ([`crate::context::summary_retries`]).
pub const SUMMARY_RETRIES: i64 = 10;
/// THE THINKING ALLOWANCE on a summary call's `max_tokens`.
/// The endpoint counts a reasoning model's thought against `max_tokens`; at a bare
/// budget (as small as ~93 tokens for a short span) the thought alone hit the
/// bound, every small summary was cut and refused, and the last-resort cut dropped
/// the fold that held the run's decision. The SUMMARY TEXT
/// — thought stripped — must still fit the budget; the allowance is for the
/// thinking only. A model that thinks for thousands of tokens over a span writes no
/// text at all at a small one, and every fold is left with its titles only.
pub const THINK_ALLOWANCE: i64 = 15 * 1024;
/// The part of [`THINK_ALLOWANCE`] a summary call always has: what is above it is only
/// asked where the provider's window and its own `max_tokens` leave room for it.
pub const THINK_ALLOWANCE_MIN: i64 = 1024;
/// The user's own words, verbatim, at most this much per fold.
pub const INDEX_USER_CHARS: usize = 1200;
/// Rows at the end of the view that never fold — the live tail.
pub const KEEP_TAIL: usize = 6;
/// WHEN AND HOW MUCH TO FOLD — shares of the body budget, never a row count. A
/// fold starts once the view passes `FOLD_AT` of the
/// budget; ONE fold then takes the oldest foldable rows, by tokens, until the view
/// lands at `LOW` or under. A row count folds a chat a few rows at a time into
/// fold rows nearly as big as the rows: many folds, several levels, and a long
/// wait before the first answer.
pub const FOLD_AT: f64 = 0.95;
/// Tokens per body over which an answered reply folds to an anchor in the model's
/// view (#556); start there and watch the behaviour.
pub const AUTOFOLD_AT: usize = 16_000;
/// Tokens a `keep` summary may take (#641): over it the summary is discarded and the
/// folded block shows the plain anchor. Well under the blocks that fold.
pub const KEEP_SUMMARY_MAX: usize = 300;
/// Adjacent folds at the head of the view before they fold as a group.
///
/// THREE, not four. A real run folds at most once per pass — each projection
/// drops the view under the watermark and stops — so the head accumulates folds
/// one at a time and this threshold is the whole story. At four it never fires:
/// the head ends `levels [1]` and grows one fold per span forever, which is the
/// growth this constant exists to stop.
///
/// Three still skips-then-batches, so depth grows as log₃ of the history rather
/// than one level per cut.
pub const FOLD_RUN: usize = 3;

/// How many times a pass re-asks its model after an answer with a malformed or foreign
/// call, or with no call (#766 Q1, #795): at most `1 + CALL_RETRIES` attempts per sequence. After the last one
/// failed the harness stops the pass with the `stop` call; the model is not asked again.
pub const CALL_RETRIES: usize = 2;

// ─── inline agent views (#339) ──────────────────────────────────────────────

/// The tallest a chat card may be, in CSS px. A card fills the chat column's
/// width and its panel defines its height; content taller than this scrolls
/// inside the card. The canvas's TS twin (`chat_card.ts`) says the same 1200 —
/// a test reads both.
pub const CHAT_CARD_MAX_HEIGHT: i64 = 1200;

// ─── fork points (#425) ─────────────────────────────────────────────────────

/// How many `mark` rows an agent keeps: a new mark prunes the oldest beyond this.
/// A constant, not a record field — the issue says "config" and names none.
pub const MAX_MARKS: usize = 20;
/// How long a provider keeps a prompt prefix warm after a send ended (seconds).
/// `fork_points` reports an agent `warm` while its last send is younger than this.
pub const CACHE_LIFETIME_SECS: f64 = 300.0;

// ─── the render cache (#766) ────────────────────────────────────────────────

/// The default bound of one chat's render cache, in bytes (source + rendered text of
/// its entries): the record field `render_cache_bytes` overrides it per chat.
pub const RENDER_CACHE_BYTES: usize = 256 * 1024 * 1024;

// ─── traces (#766) ──────────────────────────────────────────────────────────

/// How many trace rows one chat keeps in its store (Q4): after a pass's append, the
/// oldest beyond this are pruned by id. 0 writes none.
pub const TRACE_CAP: usize = 1000;

// ─── usage ───────────────────────────────────────────────────────────────────

/// The four token counts a backend's usage map carries, in this order: fresh
/// input, cache writes, cache reads, output. A writer of a usage map and a reader
/// of one spell them from here.
pub const USAGE_KEYS: [&str; 4] = [
    "input_tokens",
    "cache_write_tokens",
    "cache_read_tokens",
    "output_tokens",
];

#[cfg(test)]
mod default_max_tokens_tests {
    use super::*;

    #[test]
    fn the_default_is_bounded_and_stops_at_the_models_maximum() {
        assert_eq!(default_max_tokens(64000), 64000);
        assert_eq!(default_max_tokens(1_000_000), 260_000);
        assert_eq!(default_max_tokens(8000), 8000);
        assert_eq!(default_max_tokens(i64::MAX), 260_000);
    }
}
