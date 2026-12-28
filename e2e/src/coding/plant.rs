//! A CONVERSATION WRITTEN FROM ABOVE (`helpers/memory.py:plant`, `facts_arm.plant_store`).
//!
//! A fold test needs a past long enough to overflow the window; producing it live — the
//! model reading N files one per pass — would be most of every test's wall. The past is
//! PLANTED instead: rows into the agent's memory store under its id, with the original
//! instruction, per file the model's `read` call and its reply with the text INLINE
//! (a reply's body is never persisted, so a planted history carries it inline). The
//! LAST reply is delivered live, as the reply a live run would have received.
//!
//! Over the wire the harness cannot mint a row id, so a planted row carries a
//! PLACEHOLDER ([`crate::agentic::common::Rig::mint_id`]); the leg appends one throwaway row per
//! row under its own key (the kernel stays the only allocator), the tables are dumped,
//! those throwaways dropped, the rows added under `<guid>|<agent>` with the minted ids
//! and every reference remapped ([`remap_row`]), and the tables injected — ONE round per
//! plant: the kernel's ledger records every inject WITH its payload, so a round per row
//! would grow the next dump by the whole store each time.

use super::arm::{arm_can, record_of, ArmDef};
use super::measure::{budget, measure_system, view_tokens, Sys, FOLD_THRESHOLD};
use crate::agentic::common::Rig;
use crate::ai::memstore;
use crate::ai::toolparse::send_routed;
use crate::Result;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Where a planted past must land, as a share of the FOLD TRIGGER: just over it by
/// default — exactly one fold at boot.
pub const FIT_ONE: (f64, f64) = (1.00, 1.10);
/// Well over it, for the tests whose subject is heavy compaction: several folds, folds
/// of folds.
pub const FIT_MANY: (f64, f64) = (1.30, 1.40);

/// The window each fitted agent runs at: the arms' window unless the planted past was
/// over its band.
fn fit_windows() -> &'static Mutex<HashMap<String, i64>> {
    static W: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();
    W.get_or_init(Mutex::default)
}

/// The window `aid` runs at: its fitted one, or the arms' `window`.
#[must_use]
pub fn arm_window(aid: &str) -> i64 {
    fit_windows()
        .lock()
        .expect("fit windows")
        .get(aid)
        .copied()
        .unwrap_or_else(super::arm::window)
}

/// The filler text a fit pads a short past with.
#[must_use]
pub fn lorem() -> &'static str {
    static L: OnceLock<String> = OnceLock::new();
    L.get_or_init(|| "the quick brown fox jumps over the lazy dog ".repeat(150))
}

/// Placeholder id to the id the store assigned, in the order they were assigned.
#[derive(Debug, Default, Clone)]
pub struct Seen {
    order: Vec<(i64, i64)>,
    by: HashMap<i64, i64>,
}

impl Seen {
    /// Record `old` as `new`.
    pub fn put(&mut self, old: i64, new: i64) {
        if self.by.insert(old, new).is_none() {
            self.order.push((old, new));
        }
    }

    /// What `old` became.
    #[must_use]
    pub fn get(&self, old: i64) -> Option<i64> {
        self.by.get(&old).copied()
    }
}

fn int_of(v: &Value) -> Option<i64> {
    v.as_i64()
}

/// Replace placeholder ids with the ids the store assigned. An id that is not in
/// `seen` passes through untouched. The kernel deliberately does not guess which of a
/// row's fields are ids (guessing would corrupt a fold's `refs`), so the fields that
/// hold references are named here: `parent`, `refs`, a fold's own id in its head, a
/// reply tag's pid and its `↑<call>` link.
#[must_use]
pub fn remap_row(row: &Value, seen: &Seen) -> Value {
    let mut out = row.as_object().cloned().unwrap_or_default();
    out.shift_remove("id"); // the store is the only allocator
    if let Some(p) = out.get("parent").and_then(int_of).and_then(|p| seen.get(p)) {
        out.insert("parent".into(), json!(p));
    }
    // a fold is placed by its anchor (its first member's id): unmoved, it names no row
    if let Some(a) = out.get("anchor").and_then(int_of).and_then(|a| seen.get(a)) {
        out.insert("anchor".into(), json!(a));
    }
    if let Some(Value::Array(refs)) = out.get("refs").cloned() {
        let mapped: Vec<Value> = refs
            .iter()
            .map(|x| {
                int_of(x)
                    .and_then(|i| seen.get(i))
                    .map_or_else(|| x.clone(), |n| json!(n))
            })
            .collect();
        out.insert("refs".into(), Value::Array(mapped));
    }
    let content = row["content"].as_str().map(str::to_string);
    if let Some(c) = &content {
        // A FOLD ROW NAMES ITSELF in its head (`[fold <id> · …]`) — the id the model
        // descends by. Left as the placeholder, the model is pointed at a row that does
        // not exist.
        if crate::ai::header::opens_fold(c) {
            if let Some(new) = row["id"].as_i64().and_then(|o| seen.get(o).map(|n| (o, n))) {
                let (open, now) = (
                    crate::ai::header::fold_open_of(new.0),
                    crate::ai::header::fold_open_of(new.1),
                );
                out.insert("content".into(), json!(c.replacen(&open, &now, 1)));
            }
        }
        // The reply TAG carries the pid in its text — remap it there too, or a planted
        // reply names a row that does not exist and `grep` / `history` find nothing.
        if let Some(tag) = crate::ai::header::reply(c) {
            let old_pid: Option<i64> = tag.pid.parse().ok();
            if let Some((_, new)) = old_pid.and_then(|o| seen.get(o).map(|n| (o, n))) {
                if let Some(c2) = crate::ai::header::with_pid(c, &new.to_string()) {
                    out.insert("content".into(), json!(c2));
                }
            }
            // …and its `↑<call>` link: the pass that made the call this answers.
            let cur = out
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or(c)
                .to_string();
            let (mut head, rest) = match cur.split_once('\n') {
                Some((h, r)) => (h.to_string(), Some(r.to_string())),
                None => (cur.clone(), None),
            };
            for (old, new) in &seen.order {
                let (up, close) = (
                    crate::ai::header::header("up"),
                    crate::ai::header::header("close"),
                );
                head = head
                    .replace(&format!("{up}{old}{close}"), &format!("{up}{new}{close}"))
                    .replace(&format!("{up}{old} "), &format!("{up}{new} "));
            }
            out.insert(
                "content".into(),
                json!(match rest {
                    Some(r) => format!("{head}\n{r}"),
                    None => head,
                }),
            );
        }
    }
    Value::Object(out)
}

/// The kernel's guid from its root record on disk (the operator's field, not a reflect).
async fn guid_of(work: &std::path::Path) -> Option<String> {
    for _ in 0..50 {
        let g = std::fs::read_to_string(work.join(".fantastic").join("agent.yaml"))
            .ok()
            .and_then(|t| serde_yaml::from_str::<Value>(&t).ok())
            .and_then(|v| {
                v["guid"]
                    .as_str()
                    .filter(|g| !g.is_empty())
                    .map(str::to_string)
            });
        if g.is_some() {
            return g;
        }
        // NO EVENT: the root record lands on disk with no notice to the run
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

/// Append `rows` to `aid`'s conversation, every row minted a real id and every
/// reference remapped (`remap_row`). Returns the ids, in order. The agent need not
/// exist yet: the store keys rows by owner and rows outlive the agent. Its in-memory
/// head is not touched — plant before its first pass.
///
/// # Errors
/// A refused mint, dump or inject; a root record with no guid.
pub async fn plant(rig: &Rig, aid: &str, rows: &[Value]) -> Result<Vec<i64>> {
    let need = rows.len();
    let r = rig
        .call(
            "memory",
            json!({"type": "append", "rows": vec![json!({"kind": "_mint"}); need]}),
        )
        .await?;
    let minted: Vec<i64> = r["ids"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    if minted.len() != need {
        return Err(format!("memory plant({aid}): minting {need} ids refused: {r}").into());
    }
    let guid = guid_of(&rig.work)
        .await
        .ok_or_else(|| format!("memory plant({aid}): the root record carries no guid"))?;
    let mut tables = memstore::dump(&rig.k).await?;
    let leg_key = format!("{guid}|rest");
    let owner = format!("{guid}|{aid}");
    let mut all: Vec<Value> = tables["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| {
            !(x["owner"] == leg_key.as_str()
                && x["row"]["id"].as_i64().is_some_and(|i| minted.contains(&i)))
        })
        .cloned()
        .collect();
    let mut seen = Seen::default();
    for (x, m) in rows.iter().zip(&minted) {
        if let Some(old) = x["id"].as_i64() {
            seen.put(old, *m);
        }
    }
    let had_refs = tables.get("fold_refs").is_some();
    let mut fold_refs: Vec<Value> = tables["fold_refs"].as_array().cloned().unwrap_or_default();
    let mut ids = Vec::new();
    for (x, m) in rows.iter().zip(&minted) {
        let mut row = remap_row(x, &seen);
        row["id"] = json!(m);
        // a fold's members are the row's `refs`, remapped; they live in `fold_refs`
        let refs = row.as_object_mut().and_then(|o| o.shift_remove("refs"));
        ids.push(*m);
        all.push(json!({"owner": owner, "row": row}));
        if let Some(members @ Value::Array(_)) = refs {
            fold_refs.push(json!({"owner": owner, "fold": m, "members": members}));
        }
    }
    tables["rows"] = Value::Array(all);
    if had_refs || !fold_refs.is_empty() {
        tables["fold_refs"] = Value::Array(fold_refs);
    }
    memstore::inject(&rig.k, tables).await?;
    Ok(ids)
}

/// Print and apply the fit; see [`plant_store`].
async fn fit_planted(
    rig: &Rig,
    fb: &str,
    def: &ArmDef,
    rows: &mut Vec<Value>,
    window: i64,
    band: (f64, f64),
) -> Result<()> {
    let aid = def.id;
    let Sys {
        tokens: sys_tok,
        output_reserve,
    } = measure_system(
        &rig.k,
        &format!("fit_{aid}"),
        &arm_can(fb),
        record_of(def, window),
    )
    .await?;
    // the body's tokens past which the whole prompt is over the threshold
    let trigger_of = |w: i64| budget(w, output_reserve) * FOLD_THRESHOLD / 100 - sys_tok;
    let mut trigger = trigger_of(window);
    let (lo, hi) = band;
    let ratio = |rows: &[Value], trigger: i64| view_tokens(rows) as f64 / trigger as f64;
    let before = ratio(rows, trigger);
    if before > hi {
        // OVER: AUTOSIZE THE WINDOW — the planted content and its needles stay whole;
        // the window grows until the past sits mid-band.
        let size = view_tokens(rows);
        let want = (size as f64 / ((lo + hi) / 2.0)) as i64;
        let mut w = (want + sys_tok) * 100 / FOLD_THRESHOLD + output_reserve;
        while trigger_of(w) < want {
            w += 256;
        }
        fit_windows()
            .lock()
            .expect("fit windows")
            .insert(aid.to_string(), w);
        trigger = trigger_of(w);
        println!(
            "     fit[{aid}]: planted {before:.2}× the fold trigger at window {window} → window {w}: {:.2}× (band {lo:?}–{hi:?}, system {sys_tok})",
            ratio(rows, trigger)
        );
        return Ok(());
    }
    fit_windows().lock().expect("fit windows").remove(aid);
    let mut added = 0;
    if before < lo {
        let goal = rows[0].clone();
        let mut fillers: Vec<Value> = Vec::new();
        let mut k = 0;
        loop {
            let both: Vec<Value> = rows.iter().chain(fillers.iter()).cloned().collect();
            if ratio(&both, trigger) >= (lo + hi) / 2.0 {
                break;
            }
            fillers.push(json!({"role": "user", "id": 0, "parent": null,
                                "content": format!("[from user]\nbackground note {k} (no action needed): {}", &lorem()[..600])}));
            fillers.push(json!({"role": "assistant", "id": 0, "parent": null, "content": "Noted. {\"name\":\"done\",\"arguments\":{}}"}));
            k += 1;
        }
        let n_fill = fillers.len();
        let mut ordered: Vec<Value> = Vec::with_capacity(1 + n_fill + rows.len());
        ordered.push(goal);
        ordered.extend(fillers);
        ordered.extend(rows[1..].iter().cloned());
        let mut seen = Seen::default();
        let mut news = Vec::new();
        for r in &ordered {
            let new = rig.mint_id();
            if let Some(id) = r["id"].as_i64().filter(|i| *i != 0) {
                seen.put(id, new);
            }
            news.push(new);
        }
        let mut out: Vec<Value> = Vec::with_capacity(ordered.len());
        for (r, new) in ordered.iter().zip(&news) {
            let mut remapped = remap_row(r, &seen);
            remapped["id"] = json!(new);
            out.push(remapped);
        }
        // each filler answer's parent is the user filler right before it
        for j in 0..n_fill / 2 {
            let u_id = out[1 + 2 * j]["id"].clone();
            out[2 + 2 * j]["parent"] = u_id;
        }
        // the past goes on AFTER the fillers: its first row's parent was the goal, which
        // would sort it before them and leave its fold at the head, past every newer row
        if n_fill > 0 && out.len() > 1 + n_fill && out[1 + n_fill]["parent"] == out[0]["id"] {
            let last = out[n_fill]["id"].clone();
            out[1 + n_fill]["parent"] = last;
        }
        *rows = out;
        added = n_fill;
    }
    println!(
        "     fit[{aid}]: planted {before:.2}× the fold trigger ({trigger} tok; window {window}, system {sys_tok}) → {:.2}× after +{added} filler rows (band {lo:?}–{hi:?})",
        ratio(rows, trigger)
    );
    Ok(())
}

/// What [`plant_store`] takes beyond the rows.
#[derive(Debug, Clone, Copy)]
pub struct PlantOpts {
    /// The share of the fold trigger the past must land in; `None` plants as written.
    pub band: Option<(f64, f64)>,
    /// The window the fit measures at (default the arms').
    pub window: Option<i64>,
}

impl Default for PlantOpts {
    fn default() -> Self {
        Self {
            band: Some(FIT_ONE),
            window: None,
        }
    }
}

/// Write a conversation FROM ABOVE before the agent exists (or beside it): rows into
/// the agent's MEMORY STORE under its id. FITTED first: against the fold trigger at
/// `window`, in `band` — under it, neutral filler messages go in right after the goal
/// (the oldest region, folded first); over it the agent's window grows (a probe's own
/// rows are never dropped: needles live there). `band: None` plants as written. The
/// caller's rows learn their real ids.
///
/// `fb`/`def` name the arm the past is for: the fit measures the system block of an agent
/// made exactly as that arm is (its lines and its whole record).
///
/// # Errors
/// As [`plant`] and the fit's measurement.
pub async fn plant_store(
    rig: &Rig,
    fb: &str,
    def: &ArmDef,
    rows: &mut Vec<Value>,
    opts: PlantOpts,
) -> Result<()> {
    let aid = def.id;
    if let Some(band) = opts.band {
        fit_planted(
            rig,
            fb,
            def,
            rows,
            opts.window.unwrap_or_else(super::arm::window),
            band,
        )
        .await?;
    }
    let ids = plant(rig, aid, rows).await?;
    for (row, real) in rows.iter_mut().zip(ids) {
        // THE CALLER'S ROW LEARNS ITS REAL ID (a probe scores against it).
        row["id"] = json!(real);
    }
    Ok(())
}

/// Append one row to the agent's OWN store from above — how a probe plants a
/// MISLEADING fold (a summary that contradicts its members) to see whether the model
/// verifies by descending. The store takes the kernel's next id; everything the row
/// REFERS TO (a fold's `refs`, its `parent`) stays as written — those are real ids.
/// The row learns its id.
///
/// # Errors
/// As [`plant`].
pub async fn inject_row(rig: &Rig, aid: &str, row: &mut Value) -> Result<()> {
    let ids = plant(rig, aid, std::slice::from_ref(row)).await?;
    row["id"] = json!(ids[0]);
    Ok(())
}

// ─── A PRE-SEEDED PAST ───────────────────────────────────────────────────────────

/// A fold title lives inside the tag; it may not close it or quote itself
/// (`ai_core::folds::clean_title`).
#[must_use]
pub fn clean_title(t: &str) -> String {
    let cleaned: String = t
        .replace(']', ")")
        .replace('"', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = cleaned.chars().take(140).collect();
    if cut.is_empty() {
        "(untitled)".to_string()
    } else {
        cut
    }
}

/// What a fold row is made of (`ai_core::folds::make_fold`).
#[derive(Debug, Clone)]
pub struct FoldSpec<'a> {
    /// The ids it folds.
    pub refs: &'a [i64],
    /// Its title.
    pub title: &'a str,
    /// Its summary.
    pub body: &'a str,
    /// A summary the model could not make: refs and titles only.
    pub degraded: bool,
    /// Its id: minted by the store, never self-named.
    pub id: i64,
    /// The smallest leaf id it covers.
    pub anchor: i64,
    /// 1 = a fold of rows, 2 = a fold among its members, …
    pub level: i64,
    /// Its parent: its first member's, so it stays inside the chain it collapsed.
    pub parent: Option<i64>,
}

/// A fold row (`ai_core::folds::make_fold`): a message like any other.
#[must_use]
pub fn make_fold(f: &FoldSpec<'_>) -> Value {
    let (id, title) = (f.id, clean_title(f.title));
    let head = crate::ai::header::fold_head(id, f.refs.len(), f.level, &title);
    let note = if f.degraded {
        "  (summary unavailable — refs and titles only)"
    } else {
        ""
    };
    json!({
        "role": "user", "id": id,
        // A fold sits where its members sat: its parent is its first member's parent, so
        // it stays inside the chain it collapsed instead of becoming a root.
        "parent": f.parent,
        "kind": "fold", "refs": f.refs, "title": title, "body": f.body,
        "level": f.level, // 1 = rows, 2 = a fold among its members, …
        "anchor": f.anchor,
        "content": format!("{head}{note}\n{}", f.body),
    })
}

/// The reply a `read` of `path` comes back as — the tag names the call's pid (its
/// message id) and the pass that made it (`↑`).
#[must_use]
pub fn read_reply(path: &str, text: &str, call_id: i64, target: &str) -> String {
    format!(
        "{}\n{}",
        crate::ai::header::reply_head(
            &call_id.to_string(),
            (target, "read"),
            Some(&format!("read {path}")),
            Some(&call_id.to_string())
        ),
        json!({"path": path, "text": text})
    )
}

/// The past a live run would have produced: `goal` (the instruction, a root), then per
/// `(path, text)` the model's `read` call and its reply. With `tail` the LAST reply is
/// left out — the run delivers it live.
#[must_use]
pub fn planted_reads(
    rig: &Rig,
    goal: &str,
    reads: &[(String, String)],
    target: &str,
    tail: bool,
) -> Vec<Value> {
    let goal_row = json!({"role": "user", "id": rig.mint_id(), "parent": null, "content": goal});
    let mut prev = goal_row["id"].clone();
    let mut rows = vec![goal_row];
    for (n, (path, text)) in reads.iter().enumerate() {
        let call_id = rig.mint_id();
        rows.push(json!({"role": "assistant", "id": call_id, "parent": prev,
                         "content": format!("Reading {path}. {}", send_routed(&json!({"target_id": target, "title": format!("read {path}")}), &json!({"type": "read", "path": path})))}));
        if tail && n == reads.len() - 1 {
            break;
        }
        let reply = json!({"role": "user", "id": rig.mint_id(), "parent": call_id, "content": read_reply(path, text, call_id, target)});
        prev = reply["id"].clone();
        rows.push(reply);
    }
    rows
}

/// One finished root: `(goal, reads, answer)`.
pub type ClosedRoot = (String, Vec<(String, String)>, String);

/// Finished roots, one after another: per `(goal, reads, answer)` the goal, its reads
/// with their replies, then the model's `answer` ending in `done`.
#[must_use]
pub fn closed_roots(rig: &Rig, tasks: &[ClosedRoot], target: &str) -> Vec<Value> {
    let mut rows = Vec::new();
    for (goal, reads, answer) in tasks {
        let mut chain = planted_reads(rig, goal, reads, target, false);
        let last = chain.last().map_or(Value::Null, |r| r["id"].clone());
        chain.push(
            json!({"role": "assistant", "id": rig.mint_id(), "parent": last,
                          "content": format!("{answer} {{\"name\":\"done\",\"arguments\":{{}}}}")}),
        );
        rows.extend(chain);
    }
    rows
}

/// `(path, text)` for files the probe wrote in the run dir.
///
/// # Errors
/// A file that is not there: a planted read of nothing would plant a lie.
pub fn file_reads(rig: &Rig, paths: &[String]) -> Result<Vec<(String, String)>> {
    paths
        .iter()
        .map(|p| {
            Ok((
                p.clone(),
                std::fs::read_to_string(rig.path(p)).map_err(|e| format!("plant: {p}: {e}"))?,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::measure::estimate_tokens;
    use super::*;

    fn seen(pairs: &[(i64, i64)]) -> Seen {
        let mut s = Seen::default();
        for (o, n) in pairs {
            s.put(*o, *n);
        }
        s
    }

    #[test]
    fn a_remap_moves_every_reference_and_keeps_what_it_does_not_know() {
        let s = seen(&[(1_000_000_001, 7), (1_000_000_002, 8)]);
        let call = json!({"role": "assistant", "id": 1_000_000_001_i64, "parent": 1_000_000_009_i64, "content": "x"});
        let r = remap_row(&call, &s);
        assert!(r.get("id").is_none(), "the store is the only allocator");
        assert_eq!(
            r["parent"], 1_000_000_009_i64,
            "an id it does not know passes through"
        );
        let reply = json!({"role": "user", "id": 1_000_000_003_i64, "parent": 1_000_000_001_i64,
            "content": "[reply to 1000000001 · notes read · \"read a\" · ↑1000000001]\n{\"text\":\"↑1000000001] stays in the body\"}"});
        let r = remap_row(&reply, &s);
        assert_eq!(r["parent"], 7);
        assert_eq!(r["content"], "[reply to 7 · notes read · \"read a\" · ↑7]\n{\"text\":\"↑1000000001] stays in the body\"}");
        // a pid that is no row's id is left; the link to the call is still moved
        let reply = json!({"role": "user", "parent": 1_000_000_002_i64,
            "content": "[reply to 1000000050 · notes read · \"r\" · ↑1000000002]\nbody"});
        assert_eq!(
            remap_row(&reply, &s)["content"],
            "[reply to 1000000050 · notes read · \"r\" · ↑8]\nbody"
        );
        // a fold names itself in its head, and its refs are remapped
        let fold = json!({"role": "user", "id": 1_000_000_001_i64, "kind": "fold", "refs": [1_000_000_002_i64, 5],
            "anchor": 1_000_000_002_i64, "content": "[fold 1000000001 · 2 refs · L1] \"t\"\nbody"});
        let r = remap_row(&fold, &s);
        assert_eq!(
            (r["refs"].clone(), r["content"].as_str().unwrap()),
            (json!([8, 5]), "[fold 7 · 2 refs · L1] \"t\"\nbody")
        );
        assert_eq!(
            r["anchor"], 8,
            "a fold's anchor moves with its first member"
        );
    }

    #[test]
    fn the_replies_of_a_planted_read_carry_their_call() {
        assert_eq!(
            read_reply("f.txt", "T", 5, "notes"),
            "[reply to 5 · notes read · \"read f.txt\" · ↑5]\n{\"path\":\"f.txt\",\"text\":\"T\"}"
        );
    }

    #[test]
    fn a_fold_row_is_the_products() {
        let f = make_fold(&FoldSpec {
            refs: &[3, 4],
            title: "read \"filler\" ] — its  checksum",
            body: "the body",
            degraded: false,
            id: 9,
            anchor: 3,
            level: 1,
            parent: Some(2),
        });
        assert_eq!(
            f["content"],
            "[fold 9 · 2 refs · L1] \"read 'filler' ) — its checksum\"\nthe body"
        );
        assert_eq!(
            (
                f["kind"].as_str(),
                f["anchor"].as_i64(),
                f["parent"].as_i64(),
                f["level"].as_i64()
            ),
            (Some("fold"), Some(3), Some(2), Some(1))
        );
        assert_eq!(clean_title("   "), "(untitled)");
        assert_eq!(clean_title(&"x".repeat(200)).len(), 140);
        let spec = |degraded| FoldSpec {
            refs: &[1],
            title: "t",
            body: "b",
            degraded,
            id: 5,
            anchor: 1,
            level: 1,
            parent: None,
        };
        assert!(make_fold(&spec(true))["content"]
            .as_str()
            .unwrap()
            .contains("(summary unavailable"));
        assert!(make_fold(&spec(false))["parent"].is_null());
    }

    #[test]
    fn the_filler_text_is_one_hundred_fifty_lines_of_the_fox() {
        assert_eq!(
            lorem().len(),
            "the quick brown fox jumps over the lazy dog ".len() * 150
        );
        assert!(lorem().starts_with("the quick brown fox"));
    }

    #[test]
    fn the_bands_are_the_arms() {
        assert_eq!(FIT_ONE, (1.0, 1.1));
        assert_eq!(FIT_MANY, (1.3, 1.4));
        assert_eq!(estimate_tokens(&[]), 0);
    }
}
