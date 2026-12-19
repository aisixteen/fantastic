//! `strip` — the context is the ledger at MIXED RESOLUTION. Bodies go, titles stay.
//!
//! Every call the model makes carries a one-sentence `title` it wrote at the
//! moment it made the call. The reply comes back tagged with that title. So when
//! the window fills, the cheapest safe move is not to drop MESSAGES but to drop
//! reply BODIES: the 6.8KB read becomes one line — its tag, its title, its size,
//! its pid — and stays addressable by `recall`. Every assistant message survives
//! untouched, which matters more than it looks: the model's own prose after a
//! reply IS its distillation of that reply, written with the task in mind, and
//! it is tiny.
//!
//! ```text
//! L0  full row  [reply to pid · notes read · "survey chunk 2"]\n<6800 bytes>
//! L1  stub      [reply to pid · notes read · "survey chunk 2"] + the type's stub marker
//! ```
//!
//! The stub is a [`Piece::Stub`] (its tag line, its size, its row): the type's words for
//! it are written by the map ([`crate::model_format::map`]).
//!
//! TWO RULES THAT KEEP THE KV CACHE WARM. Under prefix caching (vLLM /metrics):
//! an append after the cached prefix reuses it in full; any edit inside it reuses
//! NOTHING. So —
//!   * HYSTERESIS. Strip only past the HIGH watermark, and strip down to LOW in
//!     one batch: ten stubs in one event is one cache miss, not ten.
//!   * MONOTONE, OLDEST FIRST. Once stripped, always stripped, and the stripped
//!     region is a contiguous run from the front — the stable prefix only ever
//!     EXTENDS, never gets holes.
//!
//! No LLM call. If every body is stripped and the prose alone still overflows,
//! the second stage is the cut — not a fallback, the next stage of the same
//! strategy, and it says so in the artifact.
//!

use super::{fit_tail, Projection, ProjectionCtx};
use crate::constants::NOTICE_ENVELOPE_RESERVE;
use crate::grammar::Grammar;
use crate::history_view::blocks;
use crate::model_format::map::{pieces_of, with_pieces, Piece};
use crate::route::header::{blocks as reply_blocks, reply};
use fantastic_kernel::Kernel;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub use crate::constants::LOW;

/// Per-agent set of stripped pids, as the TAG writes them. In-memory, kept on the
/// kernel ([`fantastic_kernel::Kernel::extension`]) — a strip is a VIEW decision and the
/// durable store is untouched, so losing this on restart costs one re-strip and nothing
/// else.
pub(crate) fn stripped_state(kernel: &Kernel) -> Arc<Mutex<HashMap<String, HashSet<String>>>> {
    kernel.extension::<Mutex<HashMap<String, HashSet<String>>>>("ai_core.strip")
}

/// Forget an agent's stripped set: `context_recall` and a deleted agent drop this RAM
/// scratch.
pub fn forget(kernel: &Kernel, self_id: &str) {
    stripped_state(kernel)
        .lock()
        .expect("strip state poisoned")
        .remove(self_id);
}

/// The pid a reply block's tag names, as written (`-` too), the text the strip state keys on.
pub(crate) fn pid_key(block: &str) -> Option<String> {
    Some(reply(Grammar::shipped(), block)?.token)
}

/// A reply block reduced to its stub: its tag line, and the size of the body that left
/// the view (in CODE POINTS: `len(body)` is printed, and a byte count reported a
/// non-ASCII body as bigger than the model's own `pull` of it). `id`: the row that holds
/// the body.
#[must_use]
pub(crate) fn stub(block: &str, id: i64) -> Piece {
    let (head, bytes) = match block.split_once('\n') {
        Some((head, body)) => (head, body.chars().count()),
        None => (block, 0),
    };
    Piece::Stub {
        tag_line: head.to_string(),
        bytes,
        id,
    }
}

/// A delivered reply message — the only rows whose bodies strip.
#[must_use]
/// Only one the chat `own` wrote counts: a person's typed `[reply to …]` is plain text (#1243).
pub fn is_reply(m: &Value, own: &str) -> bool {
    m.get("role").and_then(Value::as_str) == Some("user")
        && crate::row_attrs::chat_wrote(m, own)
        && m.get("content")
            .and_then(Value::as_str)
            .is_some_and(|c| c.starts_with(Grammar::shipped().header("reply")))
}

/// Project `body` with every stripped block reduced to its stub. Deterministic
/// in (body, stripped) — the same inputs render the same pieces, which is what
/// keeps the prefix stable between strip events. Also how many blocks were stubbed and
/// the characters that left the view with them: each block's less its stub's as the
/// pass's type writes it (`stub_chars`).
fn render(
    body: &[Value],
    own: &str,
    done: &HashSet<String>,
    stub_chars: &dyn Fn(&Piece) -> i64,
) -> (Vec<Value>, usize, i64) {
    let mut out = Vec::with_capacity(body.len());
    // `saved` is SIGNED (`len(b) - len(stub)`): a tiny block's stub is
    // LONGER than the block, and saturating at 0 reported a strip that cost
    // bytes as one that saved none.
    let (mut n, mut saved) = (0usize, 0i64);
    for m in body {
        // a reply row with no id has no row to recall: it is never stubbed
        let Some(id) = m
            .get("id")
            .and_then(Value::as_i64)
            .filter(|_| is_reply(m, own))
        else {
            out.push(m.clone());
            continue;
        };
        let mut changed = false;
        let pieces: Vec<Piece> = blocks(pieces_of(m))
            .into_iter()
            .map(|p| match &p {
                Piece::Text { text } if pid_key(text).is_some_and(|pid| done.contains(&pid)) => {
                    let s = stub(text, id);
                    saved += text.chars().count() as i64 - stub_chars(&s);
                    n += 1;
                    changed = true;
                    s
                }
                _ => p,
            })
            .collect();
        if changed {
            let mut row = with_pieces(m.clone(), &pieces);
            // a row shown reduced
            row["form"] = json!("anchor");
            out.push(row);
        } else {
            out.push(m.clone());
        }
    }
    (out, n, saved)
}

/// SEEDED FROM THE VIEW ARRAY on first use — stubs survive a restart, and the
/// prefix bytes are the same before and after it. The view is the head cache's: the
/// projection reads the head (a step) before a strip runs ([`crate::projection`]).
fn seed(ctx: &ProjectionCtx<'_>, body: &[Value]) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(view) = crate::memory::cached_view(ctx.self_id, ctx.kernel) else {
        return out;
    };
    let Some(ids) = view.get("ids").and_then(Value::as_array) else {
        return out;
    };
    let stubbed: HashSet<i64> = ids
        .iter()
        .filter(|e| e.get("res").and_then(Value::as_str) == Some("stub"))
        .filter_map(|e| e.get("id").and_then(Value::as_i64))
        .collect();
    for m in body {
        let Some(id) = m.get("id").and_then(Value::as_i64) else {
            continue;
        };
        if !stubbed.contains(&id) || !is_reply(m, ctx.self_id.as_str()) {
            continue;
        }
        let content = m.get("content").and_then(Value::as_str).unwrap_or("");
        for b in reply_blocks(Grammar::shipped(), content) {
            if let Some(p) = pid_key(b) {
                out.insert(p);
            }
        }
    }
    out
}

/// Reduce delivered reply BODIES to their stubs, oldest first, down to the low
/// watermark; cut only when the prose alone still overflows.
pub fn strip(body: &[Value], ctx: &ProjectionCtx<'_>) -> Projection {
    let size = |m: &Value| ctx.pass.tokens(m);
    let total = |ms: &[Value]| ctx.pass.tokens_all(ms);
    if body.len() <= 1 {
        return Projection {
            body: fit_tail(body, ctx.budget, &size),
            ..Default::default()
        };
    }
    let key = ctx.self_id.as_str().to_string();
    let seeded = stripped_state(ctx.kernel)
        .lock()
        .expect("strip state poisoned")
        .contains_key(&key);
    if !seeded {
        let s = seed(ctx, body);
        stripped_state(ctx.kernel)
            .lock()
            .expect("strip state poisoned")
            .entry(key.clone())
            .or_insert(s);
    }
    let mut done: HashSet<String> = stripped_state(ctx.kernel)
        .lock()
        .expect("strip state poisoned")
        .get(&key)
        .cloned()
        .unwrap_or_default();

    let budget = ctx.budget - NOTICE_ENVELOPE_RESERVE;
    let stub_chars = |p: &Piece| {
        crate::model_format::map::row(ctx.pass.decl, &ctx.pass.own, std::slice::from_ref(p))
            .chars()
            .count() as i64
    };
    // a question to the person still open (#1260) keeps its body, and a cut keeps it
    let held = crate::asked::held_rows(body, ctx.self_id.as_str());
    let is_held = |m: &Value| {
        m.get("id")
            .and_then(Value::as_i64)
            .is_some_and(|id| held.contains(&id))
    };
    let (mut rendered, mut n, mut saved) = render(body, ctx.self_id.as_str(), &done, &stub_chars);
    if total(&rendered) > budget {
        // OVER THE HIGH WATERMARK: strip oldest-first, in ONE batch, down to LOW.
        let target = (budget as f64 * LOW) as i64;
        for m in &body[1..body.len() - 1] {
            if total(&rendered) <= target {
                break;
            }
            if !is_reply(m, ctx.self_id.as_str()) || is_held(m) {
                continue;
            }
            let content = m.get("content").and_then(Value::as_str).unwrap_or("");
            for b in reply_blocks(Grammar::shipped(), content) {
                if let Some(p) = pid_key(b) {
                    done.insert(p);
                }
            }
            let r = render(body, ctx.self_id.as_str(), &done, &stub_chars);
            rendered = r.0;
            n = r.1;
            saved = r.2;
        }
        stripped_state(ctx.kernel)
            .lock()
            .expect("strip state poisoned")
            .insert(key, done);
    }
    let mut cut = false;
    if total(&rendered) > budget {
        // Everything strippable is stripped and the prose alone still overflows.
        // Stage two: the cut. The goal message is pinned, and so is every open question.
        let first = rendered[0].clone();
        let rest = &rendered[1..];
        let pinned: Vec<usize> = (0..rest.len()).filter(|&i| is_held(&rest[i])).collect();
        let head_cost = size(&first) + pinned.iter().map(|&i| size(&rest[i])).sum::<i64>();
        // the back half — what happens when every body is already a stub and the prose
        // alone still overflows
        let from = rest.len() / 2;
        let free: Vec<usize> = (from..rest.len()).filter(|i| !pinned.contains(i)).collect();
        let shown: Vec<Value> = free.iter().map(|&i| rest[i].clone()).collect();
        let kept = fit_tail(&shown, (budget - head_cost).max(0), &size).len();
        let tail = &free[free.len() - kept..];
        let mut out = vec![first];
        out.extend(
            (0..rest.len())
                .filter(|i| pinned.contains(i) || tail.contains(i))
                .map(|i| rest[i].clone()),
        );
        rendered = out;
        cut = true;
    }
    Projection {
        body: rendered,
        summary: None,
        omitted_marker: cut,
        stripped: n,
        stripped_bytes: saved,
        folds: Vec::new(),
        unanchored: 0,
    }
}
