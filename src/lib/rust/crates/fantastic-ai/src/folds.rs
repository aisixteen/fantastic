//! FOLDS — a compaction MARK, not a deletion.
//!
//! A fold is an ordinary appended row that names the rows it collapses (`refs`),
//! carries a title (what the model reads every pass), a body (a short summary,
//! pulled if it wants more), and stays one descent from its members:
//! `grep`/`pull` on a fold id expand to its refs. Nothing is rewritten, nothing
//! is lost, and the history becomes a tree of marks the model walks down as far
//! as it needs.
//!
//! CHAINS ARE DERIVED, NEVER STORED. A chain is a root row plus everything
//! reachable from it through `parent`. A model attributes rows to interleaved
//! chains from `parent` alone, so the
//! agent carries no thread concept — this module walks the links when a
//! projection needs to know what is closed.
//!
//! A FOLD CARRIES ITS OWN PLACE. Its `anchor` is the smallest LEAF id it covers
//! (a leaf is a non-fold row; a member fold contributes its own anchor). Row ids
//! come from the kernel's one counter, so an anchor orders a fold in time without
//! any of its members present: the view array names folds without the rows they
//! hide, and `context_forget` prunes those rows from the store. A fold without
//! the field is not a fold row: it is counted, never placed by guessing.
//!

use crate::row::{values, AsRow};
use crate::tool_parse::calls_of;
use fantastic_bundle::py_json_dumps;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// The opener a fold row's rendered content carries: the grammar's `headers.fold`.
#[must_use]
pub fn fold_tag() -> &'static str {
    crate::route::header::fold_open(crate::grammar::Grammar::shipped())
}

pub use crate::constants::SUMMARY_INPUT_CAP;

/// A row's `id`, when it has one.
#[must_use]
pub fn row_id(row: &Value) -> Option<i64> {
    row.get("id").and_then(Value::as_i64)
}

/// A row's `parent`, when it has one.
#[must_use]
pub fn row_parent(row: &Value) -> Option<i64> {
    row.get("parent").and_then(Value::as_i64)
}

/// A row's `content` as text (the empty string when absent).
#[must_use]
pub fn row_content(row: &Value) -> &str {
    row.get("content").and_then(Value::as_str).unwrap_or("")
}

/// A row's `role`.
#[must_use]
pub fn row_role(row: &Value) -> &str {
    row.get("role").and_then(Value::as_str).unwrap_or("")
}

#[must_use]
/// Is this row a fold MARK (rather than a message)?
pub fn is_fold(row: &Value) -> bool {
    row.get("kind").and_then(Value::as_str) == Some("fold")
}

/// The `refs` a fold names.
#[must_use]
pub fn refs_of(row: &Value) -> Vec<i64> {
    row.get("refs")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

/// Row indices grouped by root, in root arrival order. A row whose parent is
/// unknown (absent, or pointing outside `rows`) is its own root.
#[must_use]
pub fn chains<R: AsRow>(rows: &[R]) -> Vec<Vec<usize>> {
    let by_id: HashMap<i64, usize> = values(rows)
        .enumerate()
        .filter_map(|(i, r)| row_id(r).map(|id| (id, i)))
        .collect();
    let mut root_of: HashMap<usize, usize> = HashMap::new();
    for i in 0..rows.len() {
        if root_of.contains_key(&i) {
            continue;
        }
        let mut seen = vec![i];
        let mut cur = i;
        while let Some(&j) = row_parent(rows[cur].stored()).and_then(|par| by_id.get(&par)) {
            if seen.contains(&j) {
                break;
            }
            seen.push(j);
            cur = j;
        }
        for k in seen {
            root_of.insert(k, cur);
        }
    }
    // Groups in ROOT INDEX order (the group keys are sorted).
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..rows.len() {
        groups.entry(root_of[&i]).or_default().push(i);
    }
    let mut keys: Vec<usize> = groups.keys().copied().collect();
    keys.sort_unstable();
    keys.into_iter().map(|k| groups[&k].clone()).collect()
}

/// A chain is OPEN while its last row is an assistant message that made a `send` —
/// a reply is still owed. A cancelled or failed call settles as a reply row, so
/// a cancel closes a chain the same way an answer does.
#[must_use]
pub fn is_open<R: AsRow>(rows: &[R], chain: &[usize]) -> bool {
    let Some(&last_i) = chain.last() else {
        return false;
    };
    let last = rows[last_i].stored();
    // a kept failed attempt made no call
    if row_role(last) != "assistant" || last.get("kind").and_then(Value::as_str) == Some("attempt")
    {
        return false;
    }
    calls_of(crate::grammar::Grammar::shipped(), row_content(last))
        .iter()
        .any(|c| c.name == "send")
}

/// Every id named by any fold's refs.
#[must_use]
pub fn covered<R: AsRow>(rows: &[R]) -> HashSet<i64> {
    let mut out = HashSet::new();
    for r in values(rows) {
        if is_fold(r) {
            out.extend(refs_of(r));
        }
    }
    out
}

/// A fold title lives inside the tag; it may not close it or quote itself.
#[must_use]
pub fn clean_title(t: &str) -> String {
    let squashed: String = t
        .replace(']', ")")
        .replace('"', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = squashed.chars().take(140).collect();
    if cut.is_empty() {
        "(untitled)".to_string()
    } else {
        cut
    }
}

/// The shape of a fold row: every field is required, `anchor` included.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub struct FoldRow {
    /// Always `user`: a fold is a message like any other.
    pub role: String,
    /// The id the store minted.
    pub id: i64,
    /// The first member's parent, so the fold stays inside the chain it collapsed.
    pub parent: Option<i64>,
    /// Always `fold`.
    pub kind: String,
    /// The ids of the rows it collapses.
    pub refs: Vec<i64>,
    /// What the model reads every pass.
    pub title: String,
    /// The summary.
    pub body: String,
    /// One above the deepest member fold.
    pub level: i64,
    /// The smallest leaf id the fold covers.
    pub anchor: i64,
    /// The rendered text.
    pub content: String,
}

/// A fold row. Its id is MINTED BY THE STORE and passed in — a fold is a message
/// like any other, never self-named. `anchor` is the smallest leaf id it covers
/// (`member_anchor` over its members).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn make_fold(
    refs: &[i64],
    title: &str,
    body: &str,
    degraded: bool,
    id: i64,
    anchor: i64,
    lvl: i64,
    parent: Option<i64>,
) -> Value {
    let title = clean_title(title);
    let head = crate::route::header::fold_head(
        crate::grammar::Grammar::shipped(),
        id,
        refs.len(),
        lvl,
        &title,
    );
    let note = if degraded {
        crate::REFUSALS.text("folds.degraded_note")
    } else {
        ""
    };
    let row = FoldRow {
        role: "user".to_string(),
        id,
        parent,
        kind: "fold".to_string(),
        refs: refs.to_vec(),
        title,
        body: body.to_string(),
        level: lvl,
        anchor,
        content: format!("{head}{note}\n{body}"),
    };
    serde_json::to_value(row).expect("a fold row is JSON")
}

/// The id a fold row carries until it is written: the `n`-th fold made by one
/// projection or verb (0-based) is `-(n + 1)`, an id the kernel's counter never mints.
/// [`crate::memory::save_view`] mints the real ids inside the append that writes the
/// folds with their view row (#766, fold id order), so a fold's id is above every row
/// appended before it, a row appended while its summarizer ran included.
#[must_use]
pub fn provisional_id<R: AsRow>(rows: &[R]) -> i64 {
    let made = values(rows)
        .filter(|r| row_id(r).is_some_and(|id| id < 0))
        .count();
    -1 - i64::try_from(made).unwrap_or(i64::MAX - 1)
}

/// Rewrite the provisional ids of `map` (provisional -> minted) in one row: its `id`,
/// its `parent`, each of its `refs`, and the id in a fold's head (`[fold <id> · `, the
/// start of its `content`). A view row's `ids` entries are rewritten by their `id`.
/// Any other text is left as it is.
pub fn remap_ids(row: &mut Value, map: &std::collections::BTreeMap<i64, i64>) {
    let to = |v: &Value| v.as_i64().and_then(|id| map.get(&id)).copied();
    let Some(obj) = row.as_object_mut() else {
        return;
    };
    let old = obj.get("id").and_then(Value::as_i64);
    if let Some(new) = obj.get("id").and_then(to) {
        obj.insert("id".to_string(), Value::from(new));
        if let (Some(old), Some(Value::String(c))) = (old, obj.get_mut("content")) {
            let from = format!("{}{old} · ", fold_tag());
            if let Some(rest) = c.strip_prefix(&from) {
                *c = format!("{}{new} · {rest}", fold_tag());
            }
        }
    }
    if let Some(new) = obj.get("parent").and_then(to) {
        obj.insert("parent".to_string(), Value::from(new));
    }
    for key in ["refs", "ids"] {
        if let Some(Value::Array(a)) = obj.get_mut(key) {
            for e in a.iter_mut() {
                if let Some(new) = to(&*e) {
                    *e = Value::from(new);
                } else if let Some(new) = e.get("id").and_then(to) {
                    e["id"] = Value::from(new);
                }
            }
        }
    }
}

/// An int as `_int` reads one: an integer, or a string of ASCII digits.
fn as_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().ok()
        }
        _ => None,
    }
}

/// A fold's own `anchor` field, when it carries one.
#[must_use]
pub fn own_anchor(fold: &Value) -> Option<i64> {
    fold.get("anchor").and_then(Value::as_i64)
}

/// A new fold's anchor cannot be known: a member fold with no anchor, a member
/// row without an int id, or no member at all. The `ValueError` out of
/// `member_anchor` — the pass fails, loud and reported, never a panic.
#[derive(Debug, Clone)]
pub struct FoldAnchorError(pub String);

impl std::fmt::Display for FoldAnchorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ValueError: {}", self.0)
    }
}

impl std::error::Error for FoldAnchorError {}

/// The anchor a new fold over `rows[i] for i in idxs` carries: the smallest leaf
/// id, a member fold contributing its anchor. A member fold with no known anchor
/// cannot be in the view, so it cannot be a member.
///
/// # Errors
/// A member fold without an anchor, a member row without an int id, or no
/// member — the fold cannot be written, and the pass says so.
pub fn member_anchor<R: AsRow>(rows: &[R], idxs: &[usize]) -> Result<i64, FoldAnchorError> {
    let mut best: Option<i64> = None;
    for &i in idxs {
        let r = rows[i].stored();
        let a = if is_fold(r) {
            own_anchor(r).ok_or_else(|| {
                FoldAnchorError(
                    crate::REFUSALS.render(
                        "folds.no_anchor",
                        &[(
                            "id",
                            &r.get("id")
                                .map_or_else(|| "None".to_string(), crate::helpers::shown),
                        )],
                    ),
                )
            })?
        } else {
            // `_int(r.get("id"))`: an integer, or a string of ASCII digits
            r.get("id").and_then(as_int).ok_or_else(|| {
                FoldAnchorError(
                    crate::REFUSALS.render("folds.no_int_id", &[("id", &quoted_id(r).to_string())]),
                )
            })?
        };
        best = Some(best.map_or(a, |b| b.min(a)));
    }
    best.ok_or_else(|| FoldAnchorError(crate::REFUSALS.text("folds.no_member").to_string()))
}

/// A row's `id` as `{r.get('id')!r}` prints it.
fn quoted_id(r: &Value) -> String {
    r.get("id")
        .map_or_else(|| "None".to_string(), fantastic_bundle::py_repr_value)
}

/// Row index → the folds placed before that row, each with its anchor.
type Placement<'a, R> = HashMap<usize, Vec<(i64, &'a R)>>;

/// (placement, unanchored). Each fold not covered by another
/// fold in `rows` sits immediately before the first non-fold row whose id is at
/// or past its anchor, or at the end when there is none.
fn placed<R: AsRow>(rows: &[R]) -> (Placement<'_, R>, usize) {
    let cov = covered(rows);
    // first_at(a) = the smallest row index whose id is >= a: ids sorted
    // ascending, each paired with the smallest index among the ids at or above.
    let mut eligible: Vec<(i64, usize)> = values(rows)
        .enumerate()
        .filter(|(_, x)| !is_fold(x))
        .filter_map(|(i, x)| row_id(x).map(|id| (id, i)))
        .collect();
    eligible.sort_unstable();
    let mut least = vec![rows.len(); eligible.len() + 1];
    for j in (0..eligible.len()).rev() {
        least[j] = eligible[j].1.min(least[j + 1]);
    }
    let mut place: Placement<'_, R> = HashMap::new();
    let mut unanchored = 0;
    for r in rows {
        let row = r.stored();
        if !is_fold(row) || row_id(row).is_some_and(|id| cov.contains(&id)) {
            continue;
        }
        let Some(a) = own_anchor(row) else {
            unanchored += 1;
            continue;
        };
        let j = eligible.partition_point(|e| e.0 < a);
        place.entry(least[j]).or_default().push((a, r));
    }
    for v in place.values_mut() {
        v.sort_by_key(|p| p.0); // stable: same anchor keeps row order
    }
    (place, unanchored)
}

/// The view with folded rows hidden and each fold sitting at its anchor
/// (the members need not be in `rows`). A fold covered by another fold in `rows` stays hidden; a fold whose
/// anchor is unknown is left out (`unanchored` counts it). Deterministic in
/// `rows`, so a view renders the same bytes until a new fold lands.
#[must_use]
pub fn render<R: AsRow>(rows: &[R]) -> Vec<R> {
    let cov = covered(rows);
    let (place, _) = placed(rows);
    let mut out: Vec<R> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if let Some(fs) = place.get(&i) {
            out.extend(fs.iter().map(|(_, f)| (*f).clone()));
        }
        let row = r.stored();
        if row_id(row).is_some_and(|id| cov.contains(&id)) || is_fold(row) {
            continue; // hidden, or a fold rendered at its anchor
        }
        out.push(r.clone());
    }
    if let Some(fs) = place.get(&rows.len()) {
        out.extend(fs.iter().map(|(_, f)| (*f).clone()));
    }
    out
}

/// How many folds `render` leaves out because no anchor is known for them.
#[must_use]
pub fn unanchored<R: AsRow>(rows: &[R]) -> usize {
    placed(rows).1
}

/// Replace fold ids with their refs, recursively — the descent path.
#[must_use]
pub fn expand_ids<R: AsRow>(rows: &[R], ids: &[i64]) -> Vec<i64> {
    let folds: HashMap<i64, Vec<i64>> = values(rows)
        .filter(|r| is_fold(r))
        .filter_map(|r| row_id(r).map(|id| (id, refs_of(r))))
        .collect();
    let mut out: Vec<i64> = Vec::new();
    let mut stack: Vec<i64> = ids.to_vec();
    let mut seen: HashSet<i64> = HashSet::new();
    while !stack.is_empty() {
        let x = stack.remove(0);
        if !seen.insert(x) {
            continue;
        }
        match folds.get(&x) {
            Some(refs) => {
                let mut next = refs.clone();
                next.append(&mut stack);
                stack = next;
            }
            None => out.push(x),
        }
    }
    out
}

/// 1 for a fold of rows, 2 for a fold of folds, and so on.
#[must_use]
pub fn level<R: AsRow>(rows: &[R], fold_row: &Value) -> i64 {
    let by_id: HashMap<i64, &Value> = values(rows)
        .filter_map(|r| row_id(r).map(|id| (id, r)))
        .collect();
    let mut best = 0;
    for reff in refs_of(fold_row) {
        if let Some(r) = by_id.get(&reff) {
            if is_fold(r) {
                best = best.max(level(rows, r));
            }
        }
    }
    best + 1
}

/// What the summarizer reads. CAPPED per row and in total: a chain with big
/// inline rows would otherwise make the fold call itself the reply that does
/// not fit.
#[must_use]
pub fn chain_text<R: AsRow>(rows: &[R], chain: &[usize]) -> String {
    let per = (SUMMARY_INPUT_CAP / chain.len().max(1)).max(400);
    let items: Vec<Value> = chain
        .iter()
        .map(|&i| {
            let row = rows[i].stored();
            let c = row_content(row);
            let chars: Vec<char> = c.chars().collect();
            let text = if chars.len() > per {
                // `c[: per // 2] + … + c[-per // 2 :]`: `-per // 2` FLOORS,
                // so the tail is `(per + 1) / 2` — one longer than the head when
                // `per` is odd. Halving both ends dropped a character.
                let head_n = per / 2;
                let tail_n = per.div_ceil(2);
                let head: String = chars[..head_n].iter().collect();
                let tail: String = chars[chars.len() - tail_n..].iter().collect();
                crate::REFUSALS.render(
                    "folds.elided",
                    &[
                        ("head", &head),
                        ("count", &(chars.len() - per).to_string()),
                        ("tail", &tail),
                    ],
                )
            } else {
                c.to_string()
            };
            json!({"role": row_role(row), "id": row_id(row), "content": text})
        })
        .collect();
    // `json.dumps(items, ensure_ascii=False, default=str)[:CAP]` — the
    // separators are `, `/`: `, non-ASCII rides RAW, and the cut is code points.
    let s = py_json_dumps(&Value::Array(items), false, None);
    s.chars().take(SUMMARY_INPUT_CAP).collect()
}

/// The title of the first reply tag in a rendered row (wherever it stands: a row may open
/// with other text) that carries one of 1 to 140 characters.
#[must_use]
pub fn quoted_title(content: &str) -> Option<String> {
    crate::route::header::replies(crate::grammar::Grammar::shipped(), content)
        .into_iter()
        .filter_map(|t| t.title)
        .find(|t| (1..=140).contains(&t.chars().count()))
}
