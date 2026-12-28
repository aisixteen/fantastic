//! WHAT THE FIT OF A PLANTED PAST NEEDS TO KNOW — measured, not assumed.
//!
//! A planted conversation must land just over the agent's FOLD TRIGGER (the body's part
//! of a share of the budget: the window less the output reserve, that share of it, less
//! the system block). The harness never links the product, so:
//!
//! * the constants and the view arithmetic below are COPIED from `fantastic-ai`
//!   (`constants.rs`, `context.rs`, `folds.rs`);
//! * the system block's size and the record's output reserve are READ OFF A REAL
//!   KERNEL: [`measure_system`] puts a throwaway AI of the arm's own lines on a scripted
//!   model, runs one pass, and takes the system message of the request the model got.

use crate::ai::backends::Backend;
use crate::ai::connect::{connect, ConnectOpts};
use crate::ai::proxy::Limits;
use crate::ai::wire;
use crate::fixtures::passes::run_pass;
use crate::host::HostKernel;
use crate::mocks::{Mock, Opts, Provider};
use crate::Result;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// A fold starts once the whole prompt passes this share of the budget (the default of
/// the record's `fold_threshold`, in percent: `FOLD_THRESHOLD`).
pub const FOLD_THRESHOLD: i64 = 80;
/// Room kept for the notice envelope (`NOTICE_ENVELOPE_RESERVE`).
pub const NOTICE_ENVELOPE_RESERVE: i64 = 160;
/// The budget floor (`BUDGET_FLOOR`).
pub const BUDGET_FLOOR: i64 = 256;

/// The model name of the scripted plug a measurement runs on.
const MODEL: &str = "mock-measure";

/// The length of `v` as JSON text with every non-ASCII character escaped, in code points of the text.
#[must_use]
pub fn dumps_len(v: &Value) -> usize {
    crate::fixtures::py_dumps(v)
        .chars()
        .map(|c| match c {
            '\u{7f}' => 6,
            c if c.is_ascii() => 1,
            c if (c as u32) <= 0xFFFF => 6,
            _ => 12,
        })
        .sum()
}

/// `estimate_one`: the serialized message over four, rounded up.
#[must_use]
pub fn estimate_one(m: &Value) -> i64 {
    dumps_len(m).div_ceil(4) as i64
}

/// `estimate_tokens`: the sum over `rows`.
#[must_use]
pub fn estimate_tokens(rows: &[Value]) -> i64 {
    rows.iter().map(estimate_one).sum()
}

/// The token budget of a window: the window less the output reserve, floored.
#[must_use]
pub fn budget(window: i64, output_reserve: i64) -> i64 {
    (window - output_reserve).max(BUDGET_FLOOR)
}

/// What `_int` takes for an id: an int (not a bool) or a string of digits.
#[must_use]
pub fn as_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => {
            s.parse().ok()
        }
        _ => None,
    }
}

/// Is `r` a fold row.
#[must_use]
pub fn is_fold(r: &Value) -> bool {
    r["kind"] == "fold"
}

fn key(v: &Value) -> String {
    v.to_string()
}

/// Every id named by any fold's refs.
#[must_use]
pub fn covered(rows: &[Value]) -> HashSet<String> {
    rows.iter()
        .filter(|r| is_fold(r))
        .flat_map(|r| r["refs"].as_array().into_iter().flatten().map(key))
        .collect()
}

fn recorded_anchors(rows: &[Value]) -> HashMap<i64, i64> {
    let mut out = HashMap::new();
    for r in rows {
        if r["kind"] != "anchors" {
            continue;
        }
        if let Some(m) = r["anchors"].as_object() {
            for (k, v) in m {
                if let (Some(f), Some(a)) = (as_int(&Value::String(k.clone())), as_int(v)) {
                    out.insert(f, a);
                }
            }
        }
    }
    out
}

fn derive(
    fold: &Value,
    by_id: &HashMap<String, &Value>,
    recorded: &HashMap<i64, i64>,
    seen: &HashSet<String>,
) -> Option<i64> {
    let fid = key(&fold["id"]);
    if seen.contains(&fid) {
        return None;
    }
    let mut seen = seen.clone();
    seen.insert(fid);
    let mut best: Option<i64> = None;
    for r in fold["refs"].as_array().into_iter().flatten() {
        let Some(row) = by_id.get(&key(r)) else {
            continue;
        };
        let a = if is_fold(row) {
            as_int(&row["anchor"])
                .or_else(|| as_int(r).and_then(|i| recorded.get(&i).copied()))
                .or_else(|| derive(row, by_id, recorded, &seen))
        } else {
            as_int(r)
        };
        if let Some(a) = a {
            if best.is_none_or(|b| a < b) {
                best = Some(a);
            }
        }
    }
    best
}

/// Fold id to anchor for every fold in `rows` whose anchor is known.
#[must_use]
pub fn anchors_of(rows: &[Value]) -> HashMap<i64, i64> {
    let recorded = recorded_anchors(rows);
    let by_id: HashMap<String, &Value> = rows
        .iter()
        .filter(|r| !r["id"].is_null())
        .map(|r| (key(&r["id"]), r))
        .collect();
    let mut out = HashMap::new();
    for r in rows.iter().filter(|r| is_fold(r)) {
        let id = as_int(&r["id"]);
        let a = as_int(&r["anchor"])
            .or_else(|| id.and_then(|i| recorded.get(&i).copied()))
            .or_else(|| derive(r, &by_id, &recorded, &HashSet::new()));
        if let (Some(a), Some(id)) = (a, id) {
            out.insert(id, a);
        }
    }
    out
}

/// Row index to the `(anchor, fold)` pairs that sit before it.
fn placed(rows: &[Value], anchors: &HashMap<i64, i64>) -> HashMap<usize, Vec<(i64, Value)>> {
    let cov = covered(rows);
    let mut eligible: Vec<(i64, usize)> = rows
        .iter()
        .enumerate()
        .filter(|(_, x)| !is_fold(x))
        .filter_map(|(i, x)| as_int(&x["id"]).map(|id| (id, i)))
        .collect();
    eligible.sort_unstable();
    let keys: Vec<i64> = eligible.iter().map(|e| e.0).collect();
    let mut least = vec![rows.len(); eligible.len() + 1];
    for j in (0..eligible.len()).rev() {
        least[j] = eligible[j].1.min(least[j + 1]);
    }
    let mut place: HashMap<usize, Vec<(i64, Value)>> = HashMap::new();
    for r in rows {
        if !is_fold(r) || cov.contains(&key(&r["id"])) {
            continue;
        }
        let Some(a) = as_int(&r["anchor"])
            .or_else(|| as_int(&r["id"]).and_then(|i| anchors.get(&i).copied()))
        else {
            continue;
        };
        place
            .entry(least[keys.partition_point(|k| *k < a)])
            .or_default()
            .push((a, r.clone()));
    }
    place
}

/// The view with folded rows hidden and each fold sitting at its anchor.
#[must_use]
pub fn render(rows: &[Value], anchors: &HashMap<i64, i64>) -> Vec<Value> {
    let cov = covered(rows);
    let place = placed(rows, anchors);
    let sorted = |at: usize| -> Vec<Value> {
        let mut v = place.get(&at).cloned().unwrap_or_default();
        v.sort_by_key(|p| p.0);
        v.into_iter().map(|p| p.1).collect()
    };
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        out.extend(sorted(i));
        if cov.contains(&key(&r["id"])) || is_fold(r) {
            continue;
        }
        out.push(r.clone());
    }
    out.extend(sorted(rows.len()));
    out
}

/// The rendered view's size in tokens.
#[must_use]
pub fn view_tokens(rows: &[Value]) -> i64 {
    estimate_tokens(&render(rows, &anchors_of(rows)))
}

/// What a kernel's agent costs before its conversation: the system block and the
/// record's output reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sys {
    /// The system block, in estimated tokens.
    pub tokens: i64,
    /// The output reserve the record carries.
    pub output_reserve: i64,
}

/// The system text of a pass request body (a string, or the text parts of a list).
#[must_use]
pub fn system_text(body: &Value) -> Option<String> {
    let m = body["messages"]
        .as_array()?
        .iter()
        .find(|m| m["role"] == "system")?;
    match &m["content"] {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => Some(
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join(""),
        ),
        _ => None,
    }
}

/// Measure the system block of an AI holding the lines `can` and the record `record` (its
/// window, its strategy and the extra fields: `context_async` / `context_titles` add
/// how-to sections to the block), and the record's output reserve: a throwaway AI `aid`
/// on a scripted model, one pass, deleted after.
///
/// # Errors
/// A refused create, a pass that never reached the model, a request with no system block.
pub async fn measure_system(
    k: &HostKernel,
    aid: &str,
    can: &Map<String, Value>,
    record: Map<String, Value>,
) -> Result<Sys> {
    let mock = Mock::start_with(Provider::Vllm, MODEL, Opts::default()).await?;
    let limits = Limits {
        idle: 60.0,
        max_passes: 4,
        no_progress: 8,
        ..Limits::default()
    };
    let mut conn = connect(
        k,
        &Backend::scripted(&mock.url(), MODEL),
        ConnectOpts {
            can: can.clone(),
            agent_id: Some(aid.into()),
            limits: Some(limits),
            record,
        },
    )
    .await?;
    let out = run_pass(
        k,
        aid,
        json!({"type": "send", "text": "measure", "client_id": "fit"}),
        60.0,
    )
    .await;
    let status = wire::send(k, aid, json!({"type": "context_status"})).await;
    conn.close();
    for id in [aid.to_string(), format!("{aid}_prov")] {
        let r = wire::send(k, &k.root_id, json!({"type": "delete_agent", "id": id})).await?;
        if r["error"].is_string() {
            println!("  ** fit: delete {id}: {r} **");
        }
    }
    let out = out?;
    if out.failed() {
        return Err(format!(
            "fit[{aid}]: the measuring pass failed: {}",
            out.error.unwrap_or_default()
        )
        .into());
    }
    let status = status?;
    let reserve = status["output_reserve"]
        .as_i64()
        .ok_or_else(|| format!("fit[{aid}]: context_status names no output_reserve: {status}"))?;
    let pass = mock
        .passes()
        .into_iter()
        .next()
        .ok_or_else(|| format!("fit[{aid}]: the measuring pass never reached the model"))?;
    let text = system_text(&pass.body_or_empty())
        .ok_or_else(|| format!("fit[{aid}]: the request carried no system block"))?;
    mock.stop();
    Ok(Sys {
        tokens: estimate_one(&json!({"role": "system", "content": text})),
        output_reserve: reserve,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_the_ascii_json_length_over_four() {
        // {"role": "user", "content": "ab"} = 33 chars → 9
        assert_eq!(dumps_len(&json!({"role": "user", "content": "ab"})), 33);
        assert_eq!(estimate_one(&json!({"role": "user", "content": "ab"})), 9);
        // a non-ASCII code point is escaped to six characters, a astral one to twelve
        assert_eq!(dumps_len(&json!("é")), 8);
        assert_eq!(dumps_len(&json!("\u{1F600}")), 14);
        assert_eq!(estimate_tokens(&[json!("ab"), json!("abcdef")]), 1 + 2);
        assert_eq!(budget(32000, 1024), 30976);
        assert_eq!(budget(10, 1024), BUDGET_FLOOR);
    }

    fn row(id: i64, parent: Value) -> Value {
        json!({"role": "user", "id": id, "parent": parent, "content": format!("row {id}")})
    }

    #[test]
    fn a_fold_hides_its_members_and_sits_at_its_anchor() {
        let rows = vec![
            row(1, Value::Null),
            row(2, json!(1)),
            row(3, json!(2)),
            json!({"role": "user", "id": 9, "kind": "fold", "refs": [2, 3], "anchor": 2, "content": "fold"}),
            row(4, json!(3)),
        ];
        let anchors = anchors_of(&rows);
        assert_eq!(anchors.get(&9), Some(&2));
        let view = render(&rows, &anchors);
        let ids: Vec<i64> = view.iter().map(|r| r["id"].as_i64().unwrap()).collect();
        assert_eq!(
            ids,
            [1, 9, 4],
            "members 2 and 3 are hidden, the fold sits where 2 sat"
        );
        // no fold: the view is the rows
        assert_eq!(render(&rows[..3], &anchors_of(&rows[..3])).len(), 3);
        assert!(view_tokens(&rows) < estimate_tokens(&rows));
    }

    #[test]
    fn an_anchor_is_derived_from_the_members_when_the_fold_names_none() {
        let rows = vec![
            row(5, Value::Null),
            row(6, json!(5)),
            json!({"role": "user", "id": 20, "kind": "fold", "refs": [6, 5], "content": "f"}),
            json!({"role": "user", "id": 21, "kind": "fold", "refs": [20], "content": "ff"}),
        ];
        let a = anchors_of(&rows);
        assert_eq!((a.get(&20), a.get(&21)), (Some(&5), Some(&5)));
        // the outer fold covers the inner one: only it is shown
        let ids: Vec<i64> = render(&rows, &a)
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, [21]);
        // a fold whose members are nowhere and that names no anchor is left out
        assert!(render(
            &[json!({"id": 3, "kind": "fold", "refs": [99]})],
            &HashMap::new()
        )
        .is_empty());
    }

    #[test]
    fn the_system_text_is_read_from_a_string_or_parts() {
        let a = json!({"messages": [{"role": "user", "content": "x"}, {"role": "system", "content": "SYS"}]});
        assert_eq!(system_text(&a).as_deref(), Some("SYS"));
        let b = json!({"messages": [{"role": "system", "content": [{"type": "text", "text": "A"}, {"type": "text", "text": "B"}]}]});
        assert_eq!(system_text(&b).as_deref(), Some("AB"));
        assert_eq!(system_text(&json!({"messages": []})), None);
    }
}
