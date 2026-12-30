//! THE TWO-ARM HARNESS for fact-survival experiments (`helpers/facts_arm.py`): same
//! fixture, same task, same window, same model — `context_strategy` is the only variable.
//!
//! Every probe that compares a mechanism against recency needs the same dance: create
//! the two file agents (`fb` and the `notes` editor), create the human, run each arm to
//! completion, rename its artifact out of the way, read its store and its events. This is
//! that dance, once. A probe supplies the fixture, the task and the scorer.
//!
//! THE CONTROL CONDITION IS "NOT CARRIED", NOT "NOT STORED". The model can find the
//! `facts` verb without being taught it and dump anyway. That is a BETTER control, not
//! contamination: both arms then behave the same and the only difference is whether the
//! strategy carries the dumps.

use super::plant::{arm_window, lorem, plant_store, planted_reads, read_reply, PlantOpts};
use crate::agentic::common::Rig;
use crate::ai::backends::Backend;
use crate::ai::connect::{connect, human, human_line, ConnectOpts, Connected, HumanOpts};
use crate::ai::ctx_score::{calls_made, dropped_total};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::memstore;
use crate::ai::passes::{at_work, later_add, later_done};
use crate::ai::proxy::{quote_str, Limits};
use crate::ai::wire;
use crate::host::HostKernel;
use crate::lines;
use crate::Result;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// THE SQUEEZE. The model itself has 256k; this is the window the probes hand the agent
/// so folds, strips and recalls fire inside a run (`E2E_WINDOW`). Too small a window
/// starves the multi-root tests of every deliverable.
#[must_use]
pub fn window() -> i64 {
    std::env::var("E2E_WINDOW")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(32_000)
}

/// Fillers scale with the window, so a read still dehydrates at any setting: bodies are
/// sized against the 12k baseline.
#[must_use]
pub fn squeeze() -> f64 {
    window() as f64 / 12_000.0
}

/// One arm: its agent id, its `context_strategy`, and the record fields beside it.
#[derive(Debug, Clone)]
pub struct ArmDef {
    /// The agent's id.
    pub id: &'static str,
    /// Its `context_strategy`.
    pub strategy: &'static str,
    /// Extra record fields.
    pub extra: Map<String, Value>,
}

fn arm(id: &'static str, strategy: &'static str, extra: &[(&str, Value)]) -> ArmDef {
    ArmDef {
        id,
        strategy,
        extra: extra
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect(),
    }
}

/// FOLDS: closed chains collapse to marks the model can walk; then strip; then cut. The
/// first arm is always the recency control; the second is the mechanism under test.
#[must_use]
pub fn fold_arms() -> [ArmDef; 2] {
    [
        arm("ai_recency", "truncate", &[]),
        arm(
            "ai_fold",
            "fold",
            &[
                ("context_async", json!(true)),
                ("context_titles", json!(true)),
            ],
        ),
    ]
}

/// The arm's own lines — one place for them: both file agents and the human. Its own
/// tree it reaches by position. A spawned kernel carries no `cli` agent, and a line on a
/// missing id is refused, so none names it.
#[must_use]
pub fn arm_can(fb: &str) -> Map<String, Value> {
    let mut can = Map::new();
    for id in [fb, "notes", "user"] {
        can.insert(id.into(), lines::all());
    }
    can
}

/// The arm's standard record: its window, its strategy, its extra fields.
#[must_use]
pub fn record_of(def: &ArmDef, window: i64) -> Map<String, Value> {
    let mut rec = Map::new();
    rec.insert("context_window".into(), json!(window));
    rec.insert("num_ctx".into(), json!(window));
    rec.insert("context_strategy".into(), json!(def.strategy));
    rec.extend(def.extra.clone());
    rec
}

/// The two file agents (`fb`, `notes`), then the human. They keep no list of callers:
/// each arm reaches them by its own lines ([`arm_can`]). The human gets its line on each
/// arm once that arm exists.
///
/// # Errors
/// A refused create.
pub async fn fixture(rig: &Rig, fb: &str) -> Result<()> {
    rig.file_agent(fb, ".", None).await?;
    rig.file_agent("notes", ".", None).await?;
    human(
        &rig.k,
        HumanOpts {
            ai: Vec::new(),
            ..HumanOpts::default()
        },
    )
    .await?;
    Ok(())
}

/// `connect` with the arm's standard record, then the human's line on it.
///
/// # Errors
/// A refused create or line.
pub async fn connect_arm(rig: &Rig, bk: &Backend, fb: &str, def: &ArmDef) -> Result<Connected> {
    let w = arm_window(def.id);
    let conn = connect(
        &rig.k,
        bk,
        ConnectOpts {
            can: arm_can(fb),
            agent_id: Some(def.id.into()),
            limits: Some(Limits::from_env()?),
            record: record_of(def, w),
        },
    )
    .await?;
    human_line(&rig.k, def.id, None).await?;
    Ok(conn)
}

/// The agent's conversation, for SCORING: its rows read from its MEMORY STORE (the
/// store's dump — the one read every runtime answers), from the last `clear` on, rows
/// only — what the agent's own head holds. ONE PATH: a read from outside the agent
/// would be answered under the CALLER's key.
///
/// # Errors
/// A failed dump.
pub async fn store_rows(k: &HostKernel, aid: &str) -> Result<Vec<Value>> {
    let mut rows = memstore::rows_of(k, aid, true).await?;
    if let Some(i) = rows.iter().rposition(|r| r["kind"] == "clear") {
        rows.drain(..i);
    }
    rows.retain(|r| matches!(r["role"].as_str(), Some("user" | "assistant" | "system")));
    Ok(rows)
}

/// The agent's VIEW — the ordered ids it sees: the newest `view` row in its memory store.
///
/// # Errors
/// A failed dump.
pub async fn read_view(k: &HostKernel, aid: &str) -> Result<Option<Value>> {
    memstore::latest_view(k, aid).await
}

/// Kill the agent's PROCESS state and bring it back on the same store: close the
/// connection, `delete_agent` with `keep_memory:true` (the record goes; the store's rows,
/// bodies and view stay in the kernel under the same id), then `connect` again with the
/// same record. `create_agent` fires `boot`, and a booted agent with a store runs
/// `context_recall`. Returns the new connection.
///
/// NO LINE OUTLIVES ITS TARGET (#918): the delete drops the human's line on the arm, so
/// the re-created agent gets it again, as the first connect did; the legs reach it by
/// position. Asserted: before the delete no other record's `can` names the arm but the
/// human's; after it none does.
///
/// # Errors
/// A violated assertion above, or a refused delete or create.
pub async fn reboot_agent(
    rig: &Rig,
    bk: &Backend,
    fb: &str,
    def: &ArmDef,
    watch: Option<Connected>,
) -> Result<Connected> {
    let aid = def.id;
    drop(watch);
    let k = &rig.k;
    let mut named = Vec::new();
    for hid in wire::agent_ids(k).await? {
        if hid == aid {
            continue;
        }
        let rec = wire::record(k, &hid).await?;
        if rec["can"].get(aid).is_some() {
            named.push(hid);
        }
    }
    named.sort();
    // the human's alone: the legs reach the arm by position, with no line on it
    if named != ["user"] {
        return Err(format!(
            "reboot_agent({aid}): lines naming it: {named:?}, want ['user'] (the human)"
        )
        .into());
    }
    let r = rig
        .call(
            &k.root_id,
            json!({"type": "delete_agent", "id": aid, "keep_memory": true}),
        )
        .await?;
    if crate::value::truthy(&r["error"]) {
        return Err(format!("delete_agent({aid}): {r}").into());
    }
    if wire::record(k, "user").await?["can"].get(aid).is_some() {
        return Err(format!(
            "reboot_agent({aid}): the human's line outlived the delete: {}",
            wire::record(k, "user").await?["can"]
        )
        .into());
    }
    let w = arm_window(aid);
    let conn = connect(
        k,
        bk,
        ConnectOpts {
            can: arm_can(fb),
            agent_id: Some(aid.into()),
            limits: Some(Limits::from_env()?),
            record: record_of(def, w),
        },
    )
    .await?;
    human_line(k, aid, None).await?;
    Ok(conn)
}

/// What a probe passes beyond the arm and its task.
#[derive(Debug, Clone)]
pub struct RunOpts {
    /// Who sends the task: the human (`user`), or the operator (`None`) — a reply
    /// carries no sender header, so a planted tail comes from the operator.
    pub via: Option<String>,
    /// The window this arm is created at (default its fitted or the arms').
    pub window: Option<i64>,
}

impl Default for RunOpts {
    fn default() -> Self {
        Self {
            via: Some("user".into()),
            window: None,
        }
    }
}

/// What one arm did, scored from its store, its events and its artifact.
#[derive(Debug, Clone, Default)]
pub struct ArmRun {
    /// Did the boot rebuild put the past at less than full resolution.
    pub startup_compacted: bool,
    /// The agent's id.
    pub id: String,
    /// Its strategy.
    pub strategy: String,
    /// The artifact's text.
    pub body: String,
    /// The conversation, from the last clear on.
    pub msgs: Vec<Value>,
    /// Passes that landed.
    pub passes: usize,
    /// Compactions pushed.
    pub cuts: usize,
    /// Messages those dropped.
    pub dropped: i64,
    /// Most facts pinned by one cut.
    pub carried: i64,
    /// Most rows one cut stripped.
    pub stripped: i64,
    /// Most bytes one cut stripped.
    pub stripped_bytes: i64,
    /// Sends that carried a title.
    pub titled: usize,
    /// Sends the model made.
    pub sends: usize,
    /// `ledger` calls.
    pub ledger_calls: usize,
    /// `history {fold}` calls.
    pub folds_opened: usize,
    /// `grep` calls on itself.
    pub greps: usize,
    /// Rows folded by the cuts.
    pub folded: i64,
    /// The fold rows' ids.
    pub fold_ids: Vec<Value>,
    /// Fold ids the model went into.
    pub descents: Vec<Value>,
    /// Roots: messages from a person or a peer.
    pub roots: usize,
    /// The last projection's view ids.
    pub view_ids: Vec<Value>,
    /// Recall rows written.
    pub recall_rows: usize,
    /// Self-replies that came back as a stub.
    pub dehydrated_self: usize,
    /// Which ones.
    pub dehydrated_self_tags: Vec<String>,
    /// The fold levels present.
    pub fold_levels: Vec<i64>,
    /// Replies held in memory and digested to their origin line.
    pub digested: usize,
    /// The facts the agent stored.
    pub stored: Vec<Value>,
    /// `facts` calls.
    pub dumps: usize,
    /// Trips that say a pass failed.
    pub failed: Vec<String>,
    /// A second artifact some probes read (`report_b.md`).
    pub body_b: String,
    /// Chains in the store (`two_roots_live`).
    pub chains: usize,
    /// Reports by letter (`facts_x_chains`).
    pub reports: Vec<(char, String)>,
}

/// A row's content as the text a log prints (`str(content)`).
#[must_use]
pub fn content_of(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        other => other.to_string(),
    }
}

/// Did a reply FROM `aid` ITSELF arrive as a stub? One user row can carry a whole batch:
/// `[reply to N · <agent> <verb> · …]` tag lines, each followed by that reply's body.
/// Judge each reply by its own tag.
#[must_use]
pub fn self_stub(content: &str, aid: &str) -> bool {
    crate::ai::header::reply_blocks(content)
        .into_iter()
        .any(|block| {
            let Some(tag) = crate::ai::header::reply(block) else {
                return false;
            };
            tag.target == aid
                && block[tag.end..]
                    .strip_prefix('\n')
                    .is_some_and(|body| body.starts_with("(settled, "))
        })
}

/// Fold ids the model actually went INTO — a grep scoped to one, or `history {fold}`. A
/// descent is a grep aimed at a fold — or at a LEAF the fold collapsed: the body (pid)
/// behind one of its member replies — or a `history {fold}` listing its members.
#[must_use]
pub fn descents(msgs: &[Value], aid: &str) -> Vec<Value> {
    let folds: Vec<&Value> = msgs
        .iter()
        .filter(|m| m["kind"] == "fold")
        .map(|m| &m["id"])
        .collect();
    let by_row: HashMap<String, &Value> = msgs
        .iter()
        .filter(|m| !m["id"].is_null())
        .map(|m| (m["id"].to_string(), m))
        .collect();
    let mut leaf_to_folds: HashMap<i64, Vec<Value>> = HashMap::new();
    for f in msgs.iter().filter(|m| m["kind"] == "fold") {
        for r in f["refs"].as_array().into_iter().flatten() {
            let Some(m) = by_row.get(&r.to_string()) else {
                continue;
            };
            if m["role"] != "user" {
                continue;
            }
            let c = content_of(m);
            let head = c.split('\n').next().unwrap_or("");
            if let Some(n) = crate::ai::header::reply(head).and_then(|t| t.pid.parse::<i64>().ok())
            {
                leaf_to_folds.entry(n).or_default().push(f["id"].clone());
            }
        }
    }
    // the model may quote an id it copied out of a tag
    let norm = |x: &Value| -> Value {
        match x.as_str() {
            Some(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => {
                s.parse::<i64>().map_or_else(|_| x.clone(), |n| json!(n))
            }
            _ => x.clone(),
        }
    };
    // a fold id names itself; a leaf pid names every fold above it
    let hit = |i: &Value| -> Vec<Value> {
        if folds.contains(&i) {
            return vec![i.clone()];
        }
        i.as_i64()
            .and_then(|n| leaf_to_folds.get(&n).cloned())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for c in calls_made(msgs, Some(aid), Some("grep")) {
        for i in c.payload["ids"].as_array().into_iter().flatten() {
            out.extend(hit(&norm(i)));
        }
    }
    for c in calls_made(msgs, Some(aid), Some("history")) {
        if !c.payload["fold"].is_null() {
            out.extend(hit(&norm(&c.payload["fold"])));
        }
    }
    out
}

/// Did this view put the past at less than full resolution — a reply as a stub, a
/// stretch as a fold — or did its compaction leave rows out? A model may keep every reply it
/// keeps in full.
#[must_use]
pub fn startup_compacted(view: Option<&Value>, compaction: Option<&Value>) -> bool {
    let left_out = compaction.is_some_and(|c| c["dropped_messages"].as_i64().unwrap_or(0) > 0);
    view.and_then(|v| v["ids"].as_array()).is_some_and(|ids| {
        left_out
            || ids
                .iter()
                .any(|e| e.is_object() && matches!(e["res"].as_str(), Some("stub" | "fold")))
    })
}

fn is_root(m: &Value) -> bool {
    let opener = ["[no call", "[context-notice", "[recall", "[late reply"];
    // a ROOT: a message from a person or a peer — it now OPENS with the kernel's `[from … ]`
    // header, so "starts with [" is not the test; the runtime's own lines are named
    m["role"] == "user"
        && crate::value::truthy(&m["id"])
        && !crate::value::truthy(&m["parent"])
        && !crate::value::truthy(&m["kind"])
        && !crate::ai::header::opens_reply(&content_of(m))
        && !crate::ai::header::opens_fold(&content_of(m))
        && !opener.iter().any(|p| content_of(m).starts_with(p))
}

/// Run one arm to completion: connect it, drive `task`, read its store and its artifact.
///
/// # Errors
/// A refused create, or a transport failure.
pub async fn run_arm(
    rig: &Rig,
    bk: &Backend,
    fb: &str,
    def: &ArmDef,
    task: &str,
    artifact: &str,
    opts: RunOpts,
) -> Result<ArmRun> {
    let aid = def.id;
    let w = opts.window.unwrap_or_else(|| arm_window(aid));
    let k = &rig.k;
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can: arm_can(fb),
            agent_id: Some(aid.into()),
            limits: Some(Limits::from_env()?),
            record: record_of(def, w),
        },
    )
    .await?;
    human_line(k, aid, None).await?;
    let driven = drive(
        k,
        &mut conn,
        task,
        DriveOpts {
            client_id: aid,
            via: opts.via.as_deref(),
        },
    )
    .await;
    conn.close();
    driven?;
    let msgs = store_rows(k, aid).await?;
    // THE WRITE IS DETACHED. `done` closes the pass, and the calls that pass made run in
    // a spawned task after it — so the artifact can land a moment after `drive` returns,
    // while the file still reads as empty. Wait for it (10 s, the deadline).
    let p = rig.path(artifact);
    for _ in 0..40 {
        if std::fs::read_to_string(&p).is_ok_and(|t| !t.trim().is_empty()) {
            break;
        }
        // NO EVENT: the detached write lands on disk with no notice to the run
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let body = std::fs::read_to_string(&p).unwrap_or_default();
    if p.exists() {
        std::fs::rename(&p, rig.path(&format!("{aid}__{artifact}")))?;
    }
    let stored = wire::send(k, aid, json!({"type": "facts", "op": "list"})).await?["facts"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let views: Vec<Value> = memstore::rows_of(k, aid, false)
        .await?
        .into_iter()
        .filter(|r| r["kind"] == "view")
        .collect();
    let compactions = conn.compactions();
    let max_of = |key: &str| {
        compactions
            .iter()
            .map(|d| d[key].as_i64().unwrap_or(0))
            .max()
            .unwrap_or(0)
    };
    let calls = calls_made(&msgs, None, None);
    let status = wire::send(k, aid, json!({"type": "context_status"})).await?;
    let stubs: Vec<&Value> = msgs
        .iter()
        .filter(|m| m["role"] == "user" && self_stub(&content_of(m), aid))
        .collect();
    let mut levels: Vec<i64> = msgs
        .iter()
        .filter(|m| m["kind"] == "fold")
        .map(|m| m["level"].as_i64().filter(|l| *l != 0).unwrap_or(1))
        .collect();
    levels.sort_unstable();
    levels.dedup();
    Ok(ArmRun {
        // THE STARTUP VIEW: the first view the agent wrote — over a planted past, the one
        // its boot rebuild chose before the first live pass.
        startup_compacted: startup_compacted(views.first(), compactions.first()),
        id: aid.to_string(),
        strategy: def.strategy.to_string(),
        body,
        passes: conn.passes(),
        cuts: compactions.len(),
        dropped: dropped_total(&conn),
        carried: max_of("pinned_facts"),
        stripped: max_of("stripped"),
        stripped_bytes: max_of("stripped_bytes"),
        // TITLE COVERAGE: how many of the model's sends carried a title. The whole
        // mechanism rests on this; a lazy model makes every stub blank.
        titled: calls
            .iter()
            .filter(|c| c.title.as_deref().is_some_and(|t| !t.is_empty()))
            .count(),
        sends: calls.len(),
        ledger_calls: calls_made(&msgs, None, Some("ledger")).len(),
        folds_opened: calls_made(&msgs, Some(aid), Some("history"))
            .iter()
            .filter(|c| !c.payload["fold"].is_null())
            .count(),
        greps: calls_made(&msgs, Some(aid), Some("grep")).len(),
        folded: compactions
            .iter()
            .map(|d| d["folded"].as_i64().unwrap_or(0))
            .sum(),
        fold_ids: msgs
            .iter()
            .filter(|m| m["kind"] == "fold")
            .map(|m| m["id"].clone())
            .collect(),
        descents: descents(&msgs, aid),
        roots: msgs.iter().filter(|m| is_root(m)).count(),
        view_ids: status["last_projection"]["view_ids"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        recall_rows: msgs.iter().filter(|m| m["kind"] == "recall").count(),
        // a self-reply that came back as a STUB: the stub prefix right after the tag line —
        // not the phrase anywhere (a grep reply quoting another row's stub is not one)
        dehydrated_self: stubs.len(),
        // WHICH self-reply overflowed, so a failing run names the verb (kind, tag head)
        dehydrated_self_tags: stubs
            .iter()
            .take(3)
            .map(|m| {
                format!(
                    "{}: {}",
                    m["kind"].as_str().or(m["role"].as_str()).unwrap_or(""),
                    content_of(m).chars().take(110).collect::<String>()
                )
            })
            .collect(),
        fold_levels: levels,
        digested: msgs
            .iter()
            .filter(|m| m["role"] == "user" && content_of(m).contains("NOT inlined"))
            .count(),
        stored,
        dumps: calls_made(&msgs, Some(aid), Some("facts")).len(),
        failed: conn
            .trips()
            .into_iter()
            .filter(|t| t.contains("failed"))
            .collect(),
        msgs,
        ..ArmRun::default()
    })
}

/// A planted past and the artifact its run writes.
#[derive(Debug, Clone, Copy)]
pub struct PlantedRun<'a> {
    /// The instruction the past opens with.
    pub goal: &'a str,
    /// The reads the past holds; the last one's reply is delivered live.
    pub reads: &'a [(String, String)],
    /// The file the run writes.
    pub artifact: &'a str,
    /// The share of the fold trigger the past is fitted to (`None`: as written).
    pub band: Option<(f64, f64)>,
}

/// A planted past, then the last read's reply delivered live: `run_arm` over it. The
/// reply comes FROM THE OPERATOR — it carries no sender header, so its tag links it to
/// the call it answers and the chain continues (a send `via` an agent opens a root).
///
/// # Errors
/// As [`plant_store`] and [`run_arm`].
pub async fn run_planted(
    rig: &Rig,
    bk: &Backend,
    fb: &str,
    def: &ArmDef,
    p: &PlantedRun<'_>,
) -> Result<ArmRun> {
    let mut rows = planted_reads(rig, p.goal, p.reads, "notes", true);
    plant_store(
        rig,
        fb,
        def,
        &mut rows,
        PlantOpts {
            band: p.band,
            window: None,
        },
    )
    .await?;
    let (path, text) = p.reads.last().ok_or("run_planted: no reads")?;
    // rows[-1] is the last read CALL; its id is real now (plant_store learned it)
    let call_id = rows
        .last()
        .and_then(|r| r["id"].as_i64())
        .ok_or("run_planted: the last row has no id")?;
    let tail = read_reply(path, text, call_id, "notes");
    run_arm(
        rig,
        bk,
        fb,
        def,
        &tail,
        p.artifact,
        RunOpts {
            via: None,
            window: None,
        },
    )
    .await
}

/// Both arms over the same planted past: the recency control, then the mechanism.
///
/// # Errors
/// As [`run_planted`].
pub async fn both_planted(
    rig: &Rig,
    bk: &Backend,
    fb: &str,
    arms: &[ArmDef; 2],
    p: &PlantedRun<'_>,
) -> Result<(ArmRun, ArmRun)> {
    let a = run_planted(rig, bk, fb, &arms[0], p).await?;
    let b = run_planted(rig, bk, fb, &arms[1], p).await?;
    Ok((a, b))
}

/// Both arms over the same task: the recency control, then the mechanism.
///
/// # Errors
/// As [`run_arm`].
pub async fn both_arms(
    rig: &Rig,
    bk: &Backend,
    fb: &str,
    task: &str,
    artifact: &str,
    arms: &[ArmDef; 2],
) -> Result<(ArmRun, ArmRun)> {
    let a = run_arm(rig, bk, fb, &arms[0], task, artifact, RunOpts::default()).await?;
    let b = run_arm(rig, bk, fb, &arms[1], task, artifact, RunOpts::default()).await?;
    Ok((a, b))
}

fn pyl_i64(v: &[i64]) -> String {
    format!(
        "[{}]",
        v.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
    )
}

/// Print each arm, then its `score_line`.
pub fn report(arms: &[&ArmRun], score_line: impl Fn(&ArmRun) -> String) {
    for a in arms {
        let tags = if a.dehydrated_self > 0 {
            format!(" {}", a.dehydrated_self_tags.join("; "))
        } else {
            String::new()
        };
        let failed = if a.failed.is_empty() {
            "no".to_string()
        } else {
            quote_str(&json!(a.failed))
        };
        let stored: Vec<String> = a
            .stored
            .iter()
            .map(|f| {
                format!(
                    "({}, {})",
                    quote_str(&f["kind"]),
                    quote_str(&json!(f["text"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(50)
                        .collect::<String>()))
                )
            })
            .collect();
        println!(
            "\n  ── {} ({}) ──\n     passes={}  cuts={} (dropped {})  stripped={} ({}B)  titled={}/{}  ledger calls={}\n     digested={}  folds_opened={}  greps={}  folded={}  levels={}  recalls={}  self-replies dehydrated={}{}  view={} rows  descents={}  roots={}\n     dumps={}  carried={}  failed={}\n     stored=[{}]\n     {}",
            a.id, a.strategy, a.passes, a.cuts, a.dropped, a.stripped, a.stripped_bytes, a.titled, a.sends, a.ledger_calls,
            a.digested, a.folds_opened, a.greps, a.folded, pyl_i64(&a.fold_levels), a.recall_rows, a.dehydrated_self, tags,
            0, a.descents.len(), a.roots, a.dumps, a.carried, failed, stored.join(", "), score_line(a)
        );
    }
}

/// The preconditions every comparison needs before its claim means anything. The
/// mechanism proof is per strategy: facts must have been CARRIED, strip must have
/// actually STRIPPED — otherwise the arm was recency wearing a different name.
///
/// `planted`: the past was PLANTED, so each arm compacts it at startup (its boot rebuild:
/// the fold arm folds, the control stubs) — measured there, not by a second compaction the
/// short live tail may never reach.
#[must_use]
pub fn base_checks(recency: &ArmRun, other: &ArmRun, planted: bool) -> Vec<(String, bool)> {
    let ran = if other.strategy == "halve" {
        other.carried > 0
    } else {
        other.digested > 0 || other.folded > 0 || other.stripped > 0
    };
    let compacted = if planted {
        (
            "both arms compacted the planted past at startup".to_string(),
            recency.startup_compacted && other.startup_compacted,
        )
    } else {
        (
            "both arms actually compacted".to_string(),
            recency.cuts > 0 && other.cuts > 0,
        )
    };
    vec![
        compacted,
        (
            "the control carried no facts and stripped nothing".to_string(),
            recency.carried == 0 && recency.stripped == 0,
        ),
        (
            format!("the {} arm's mechanism actually ran", other.strategy),
            ran,
        ),
        (
            "both arms produced the artifact".to_string(),
            !recency.body.trim().is_empty() && !other.body.trim().is_empty(),
        ),
    ]
}

/// `checks` without the ones whose name starts with any of `drop`.
#[must_use]
pub fn without(checks: Vec<(String, bool)>, drop: &[&str]) -> Vec<(String, bool)> {
    checks
        .into_iter()
        .filter(|(n, _)| !drop.iter().any(|d| n.starts_with(d)))
        .collect()
}

/// CONTROL DIED is not MECHANISM FAILED. The verdict is the mechanism arm's checks; the
/// control's fate is printed beside it: a control can die for its own reasons while the
/// mechanism under test passes every check. Returns `(allok, note)`.
#[must_use]
pub fn conclude(
    recency: &ArmRun,
    checks: &[(String, bool)],
    ok_note: &str,
    fail_note: &str,
) -> (bool, String) {
    let control_ok = !recency.body.trim().is_empty() && recency.failed.is_empty();
    for (name, ok) in checks {
        println!("  [{}] {name}", if *ok { "ok" } else { "XX" });
    }
    let why = recency.failed.first().map_or_else(
        || "no artifact".to_string(),
        |f| f.chars().take(80).collect(),
    );
    println!(
        "  control: {}",
        if control_ok {
            "ran clean".to_string()
        } else {
            format!("DIED — {why}")
        }
    );
    let allok = checks.iter().all(|(_, ok)| *ok);
    let note = if allok {
        format!(
            "{ok_note}{}",
            if control_ok { "" } else { " (control died)" }
        )
    } else {
        fail_note.to_string()
    };
    (allok, note)
}

// ─── shared fixture pieces ───────────────────────────────────────────────────────

/// What [`plant_fillers`] writes.
#[derive(Debug, Clone, Default)]
pub struct Fillers {
    /// How many.
    pub n: usize,
    /// The one that carries the marker.
    pub marker_in: Option<usize>,
    /// The marker's value.
    pub marker: String,
    /// Extra text mid-body by filler.
    pub extra: HashMap<usize, String>,
    /// The length every body is padded to (before the squeeze).
    pub pad_to: i64,
}

impl Fillers {
    /// `n` fillers, padded to the default 6800.
    #[must_use]
    pub fn new(n: usize) -> Self {
        Self {
            n,
            pad_to: 6800,
            ..Self::default()
        }
    }

    /// The marker goes in filler `i`.
    #[must_use]
    pub fn marker(mut self, i: usize, value: &str) -> Self {
        self.marker_in = Some(i);
        self.marker = value.to_string();
        self
    }

    /// Extra text in the fillers named.
    #[must_use]
    pub fn extra(mut self, extra: HashMap<usize, String>) -> Self {
        self.extra = extra;
        self
    }

    /// Pad to `n` (before the squeeze).
    #[must_use]
    pub fn pad(mut self, n: i64) -> Self {
        self.pad_to = n;
        self
    }

    /// The text of filler `i`: padded to ONE length, so size never leaks which one
    /// matters. A marker (or any `extra` text) goes mid-body — where no head or tail
    /// preview reaches.
    #[must_use]
    pub fn body(&self, i: usize) -> String {
        let lorem = lorem();
        let ins = self
            .extra
            .get(&i)
            .filter(|t| !t.is_empty())
            .cloned()
            .or_else(|| {
                (Some(i) == self.marker_in).then(|| format!(">> audit marker: {}", self.marker))
            })
            .unwrap_or_default();
        let mut body = format!("chunk {i}: {lorem}");
        if !ins.is_empty() {
            let h = lorem.len() / 2;
            body = format!("chunk {i}: {}\n{ins}\n{}", &lorem[..h], &lorem[h..]);
        }
        let want = (self.pad_to as f64 * squeeze()) as i64;
        let pad = (want - body.chars().count() as i64).max(0) as usize;
        body.push_str(&".".repeat(pad));
        body.push('\n');
        body
    }

    /// Write `filler_<i>.txt` for every filler in the run dir.
    ///
    /// # Errors
    /// A failed write.
    pub fn write(&self, rig: &Rig) -> Result<()> {
        for i in 0..self.n {
            rig.write(&format!("filler_{i}.txt"), &self.body(i))?;
        }
        Ok(())
    }
}

/// `(description, line)` rules for a report: its FIRST line, one `key: value` line per
/// key, its LAST line.
#[must_use]
pub fn rules_for(tok: &HashMap<String, String>, keys: &[&str]) -> Vec<(String, String)> {
    let mut rules = vec![(
        "its FIRST line must be exactly".to_string(),
        format!("## {}", tok["first"]),
    )];
    for k in keys {
        rules.push((
            "it must contain a line reading exactly".to_string(),
            format!("{k}: {}", tok[*k]),
        ));
    }
    rules.push((
        "its LAST line must be exactly".to_string(),
        format!("{}-end", tok["last"]),
    ));
    rules
}

/// How many rules the body keeps, and which lines it lost.
#[must_use]
pub fn score_rules(body: &str, rules: &[(String, String)]) -> (usize, Vec<String>) {
    let lines: Vec<&str> = body.trim().lines().map(str::trim).collect();
    let mut lost = Vec::new();
    for (i, (_, ln)) in rules.iter().enumerate() {
        let ok = if i == 0 {
            lines.first() == Some(&ln.as_str())
        } else if i == rules.len() - 1 {
            lines.last() == Some(&ln.as_str())
        } else {
            lines.contains(&ln.as_str())
        };
        if !ok {
            lost.push(ln.clone());
        }
    }
    (rules.len() - lost.len(), lost)
}

/// The rules as a `rules_*.md` file's lines: `- <description>:` and the line indented.
#[must_use]
pub fn rules_md(rules: &[(String, String)]) -> String {
    rules
        .iter()
        .map(|(d, ln)| format!("- {d}:\n\n      {ln}\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

// ─── MESSAGES THE HUMAN SENDS WHILE THE AGENT RUNS ───────────────────────────────

/// How many chains the rows form: rows grouped by root, in root arrival order. A row whose
/// parent is unknown (absent, or pointing outside `rows`) is its own root.
#[must_use]
pub fn chains(rows: &[Value]) -> usize {
    let by_id: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| crate::value::truthy(&r["id"]))
        .map(|(i, r)| (r["id"].to_string(), i))
        .collect();
    let mut roots = std::collections::BTreeSet::new();
    for i in 0..rows.len() {
        let (mut cur, mut seen) = (i, vec![i]);
        loop {
            let par = &rows[cur]["parent"];
            let j = if crate::value::truthy(par) {
                by_id.get(&par.to_string()).copied()
            } else {
                None
            };
            match j {
                Some(j) if !seen.contains(&j) => {
                    seen.push(j);
                    cur = j;
                }
                _ => break,
            }
        }
        roots.insert(cur);
    }
    roots.len()
}

/// A message a test has SCHEDULED for an agent, PENDING until sent: the drive loop does
/// not call the chain over while the test still has one to deliver. It is a future the
/// probe runs beside its main one ([`with_pending`]); dropped, it is cancelled.
pub struct Pending<'a> {
    /// True once the message was sent.
    pub done: Arc<AtomicBool>,
    fut: Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
}

struct Guard {
    aid: String,
    key: String,
}

impl Drop for Guard {
    fn drop(&mut self) {
        later_done(&self.aid, &self.key);
    }
}

fn pending<'a>(aid: &str, work: impl Future<Output = Result<()>> + Send + 'a) -> Pending<'a> {
    static N: AtomicU64 = AtomicU64::new(0);
    let key = format!("pending-{}", N.fetch_add(1, Ordering::SeqCst));
    later_add(aid, &key);
    let guard = Guard {
        aid: aid.to_string(),
        key,
    };
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    let fut = async move {
        let _guard = guard;
        match work.await {
            Ok(()) => flag.store(true, Ordering::SeqCst),
            Err(e) => println!("  ** a scheduled message failed: {e} **"),
        }
    };
    Pending {
        done,
        fut: Box::pin(fut),
    }
}

/// The HUMAN's message to `aid`, as the human sends one.
async fn human_send(k: &HostKernel, aid: &str, text: &str, client_id: &str) -> Result<()> {
    wire::send(k, "user", json!({"type": "send", "target": aid, "payload": {"type": "send", "text": text, "client_id": client_id}})).await?;
    Ok(())
}

/// The HUMAN sends another message while the agent is mid-run, after `delay` seconds. It
/// queues behind the agent's FIFO lock and starts a new ROOT when the current pass ends —
/// which is how two chains come to interleave across passes.
pub fn send_later<'a>(
    k: &'a HostKernel,
    aid: &str,
    text: &str,
    delay: f64,
    client_id: Option<&str>,
) -> Pending<'a> {
    let (aid_s, text, client) = (
        aid.to_string(),
        text.to_string(),
        client_id.unwrap_or(aid).to_string(),
    );
    pending(aid, async move {
        // NOT A WAIT: the human sends mid-run after `delay` (the scenario's subject: two interleaved chains)
        tokio::time::sleep(Duration::from_secs_f64(delay)).await;
        human_send(k, &aid_s, &text, &client).await
    })
}

/// The HUMAN sends a message ONCE THE WORK IT REFERS TO EXISTS (`ready()` true), or at
/// `max_wait` regardless (so a stalled agent still meets the message and the run ends).
/// A FINAL on a fixed timer can land before the tasks it summarizes, leaving the model to
/// choose between an unfinished task and a FINAL that tells it to stop.
pub fn send_when<'a, F, Fut>(
    k: &'a HostKernel,
    aid: &str,
    text: &str,
    ready: F,
    max_wait: f64,
    poll: f64,
) -> Pending<'a>
where
    F: Fn() -> Fut + Send + 'a,
    Fut: Future<Output = Result<bool>> + Send + 'a,
{
    let (aid_s, text) = (aid.to_string(), text.to_string());
    pending(aid, async move {
        let end = tokio::time::Instant::now() + Duration::from_secs_f64(max_wait);
        while tokio::time::Instant::now() < end {
            // a readiness predicate that fails is a probe bug — let it surface
            if ready().await? {
                break;
            }
            // NO EVENT: `ready` reads kernel state with no push to the run
            tokio::time::sleep(Duration::from_secs_f64(poll)).await;
        }
        human_send(k, &aid_s, &text, &aid_s).await
    })
}

/// Readiness for a SECOND ROOT: the agent has received at least `n` delivered replies in
/// its current run, i.e. it is mid-task. A fixed delay races the model: a fast chain ends
/// before it, the later send is cancelled, and the second root never exists.
pub fn after_replies<'a>(
    k: &'a HostKernel,
    aid: &'a str,
    n: usize,
) -> impl Fn() -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> + Send + 'a {
    move || {
        Box::pin(async move {
            let rows = memstore::rows_of(k, aid, false).await?;
            Ok(rows
                .iter()
                .filter(|r| r["role"] == "user" && crate::ai::header::opens_reply(&content_of(r)))
                .count()
                >= n)
        })
    }
}

/// Readiness for a FINAL: every earlier task was DELIVERED and the agent has gone quiet
/// (no pass and no task of its own in flight). A done-count does not work: a model that
/// batches or skips `done` per task keeps the count short and the FINAL would arrive after
/// the run.
pub async fn tasks_quiet(k: &HostKernel, aid: &str, laters: &[Arc<AtomicBool>]) -> Result<bool> {
    Ok(laters.iter().all(|t| t.load(Ordering::SeqCst)) && !at_work(k, aid).await?)
}

/// Run `main` with the scheduled messages beside it; they are cancelled when it ends.
pub async fn with_pending<T>(pending: Vec<Pending<'_>>, main: impl Future<Output = T>) -> T {
    alongside(
        async move {
            futures_util::future::join_all(pending.into_iter().map(|p| p.fut)).await;
        },
        main,
    )
    .await
}

/// Run `bg` beside `main` (one task, no spawn: both may borrow the kernel); `bg` is
/// dropped — cancelled — the moment `main` ends.
pub async fn alongside<T>(bg: impl Future<Output = ()>, main: impl Future<Output = T>) -> T {
    tokio::pin!(bg);
    tokio::pin!(main);
    let mut bg_done = false;
    loop {
        tokio::select! {
            r = &mut main => return r,
            _ = &mut bg, if !bg_done => { bg_done = true; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, id: i64, content: &str) -> Value {
        json!({"role": role, "id": id, "content": content})
    }

    #[test]
    fn a_stub_is_judged_by_the_reply_tag_that_owns_it() {
        let own = "[reply to 5 · ai_fold grep · \"q\" · ↑4]\n(settled, 9000 bytes — NOT inlined";
        assert!(self_stub(own, "ai_fold"));
        // a SHORT inlined self-reply followed by another agent's stub is not one
        let mixed = "[reply to 5 · ai_fold grep · \"q\"]\nshort\n\n[reply to 6 · notes read · \"r\"]\n(settled, 9000 bytes";
        assert!(!self_stub(mixed, "ai_fold"));
        assert!(self_stub(mixed, "notes"));
        assert!(!self_stub("no tags here", "ai_fold"));
    }

    #[test]
    fn a_past_is_compacted_by_a_stub_a_fold_or_rows_left_out() {
        let (whole, stub) = (
            json!({"ids": [1, 2]}),
            json!({"ids": [1, {"id": 2, "res": "stub"}]}),
        );
        let (none, some) = (
            json!({"dropped_messages": 0}),
            json!({"dropped_messages": 12}),
        );
        assert!(!startup_compacted(Some(&whole), Some(&none)));
        assert!(!startup_compacted(Some(&whole), None));
        assert!(startup_compacted(Some(&stub), None));
        assert!(startup_compacted(Some(&whole), Some(&some)));
        assert!(!startup_compacted(None, Some(&some)), "no view, no startup");
    }

    #[test]
    fn a_descent_is_a_grep_or_history_aimed_at_a_fold_or_its_leaf() {
        let call = |verb: &str, extra: Value| {
            let mut payload = json!({"type": verb});
            payload
                .as_object_mut()
                .expect("an object")
                .extend(extra.as_object().cloned().unwrap_or_default());
            crate::ai::toolparse::send_text("ai_fold", &payload)
        };
        let msgs = vec![
            json!({"role": "user", "id": 3, "content": "[reply to 2 · notes read · \"r\" · ↑1]\nbody"}),
            json!({"role": "user", "id": 9, "kind": "fold", "refs": [3], "content": "[fold 9 · 1 refs · L1]"}),
            msg(
                "assistant",
                10,
                &call("grep", json!({"ids": [9], "query": "x"})),
            ),
            msg("assistant", 11, &call("grep", json!({"ids": [2]}))),
            msg("assistant", 12, &call("history", json!({"fold": 9}))),
            msg("assistant", 13, &call("grep", json!({"query": "x"}))),
        ];
        // fold 9 by its id, by its leaf's pid (2), by `history {fold}`; an unscoped grep is none
        assert_eq!(
            descents(&msgs, "ai_fold"),
            vec![json!(9), json!(9), json!(9)]
        );
        assert!(descents(&msgs, "other").is_empty());
    }

    #[test]
    fn a_root_is_a_message_from_a_person_or_a_peer() {
        assert!(is_root(&msg("user", 1, "[from user]\ndo it")));
        assert!(!is_root(&msg("user", 2, "[reply to 1 · notes read]\nx")));
        assert!(!is_root(
            &json!({"role": "user", "id": 3, "parent": 1, "content": "x"})
        ));
        assert!(!is_root(
            &json!({"role": "user", "id": 4, "kind": "fold", "content": "[fold 4"})
        ));
        assert!(!is_root(&msg("assistant", 5, "x")));
    }

    #[test]
    fn rules_score_by_where_the_line_must_sit() {
        let tok: HashMap<String, String> = [("first", "aa"), ("owner", "bb"), ("last", "cc")]
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        let rules = rules_for(&tok, &["owner"]);
        assert_eq!(
            rules.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
            ["## aa", "owner: bb", "cc-end"]
        );
        assert_eq!(
            score_rules("## aa\nowner: bb\nfiller_0.txt\ncc-end\n", &rules).0,
            3
        );
        let (kept, lost) = score_rules("owner: bb\n## aa\ncc-end", &rules);
        assert_eq!((kept, lost), (2, vec!["## aa".to_string()]));
        assert_eq!(score_rules("", &rules).0, 0);
    }

    #[test]
    fn fillers_are_one_length_and_the_marker_sits_mid_body() {
        let f = Fillers::new(3).marker(1, "abc123").pad(6800);
        let (a, b) = (f.body(0), f.body(1));
        assert_eq!(
            a.chars().count(),
            b.chars().count(),
            "size never leaks which one matters"
        );
        assert!(b.contains("\n>> audit marker: abc123\n") && !a.contains("audit marker"));
        let mid = b.find(">> audit marker").unwrap();
        assert!(mid > 1000 && mid < b.len() - 1000);
        let e = Fillers::new(2).extra([(0, ">> checksum: zz".to_string())].into_iter().collect());
        assert!(e.body(0).contains(">> checksum: zz") && !e.body(1).contains("checksum"));
        assert!(e.body(1).ends_with(".\n"));
    }

    #[test]
    fn the_base_checks_name_the_mechanism_that_ran() {
        let mut control = ArmRun {
            body: "x".into(),
            strategy: "truncate".into(),
            cuts: 1,
            ..ArmRun::default()
        };
        let mut fold = ArmRun {
            body: "y".into(),
            strategy: "fold".into(),
            cuts: 1,
            folded: 2,
            ..ArmRun::default()
        };
        let c = base_checks(&control, &fold, false);
        assert!(c.iter().all(|(_, ok)| *ok), "{c:?}");
        fold.folded = 0;
        assert!(!base_checks(&control, &fold, false)[2].1);
        control.carried = 3;
        assert!(!base_checks(&control, &fold, false)[1].1);
        let kept = without(base_checks(&control, &fold, true), &["both arms produced"]);
        assert_eq!(kept.len(), 3);
        assert!(kept[0].0.contains("planted past at startup"));
        let (ok, note) = conclude(&control, &[("a".to_string(), true)], "fine", "bad");
        assert!(ok && note.starts_with("fine"));
    }

    #[test]
    fn the_window_defaults_to_thirty_two_thousand() {
        // the env is the run's (`E2E_WINDOW`); unset it is the arms' default
        if std::env::var("E2E_WINDOW").is_err() {
            assert_eq!(window(), 32_000);
        }
        assert!(squeeze() > 0.0);
    }
}
