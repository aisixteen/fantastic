//! `subai` (E30) AND `subai_graph` (E31) — build a SUB-AGENTIC ROUTINE that keeps working
//! after the builder leaves.
//!
//! The probes so far all end when the model's pass ends. This one asks for something that
//! OUTLIVES the conversation AND has a mind inside it: the creator must CREATE a new AI
//! agent and a new code agent, aim the clock at the AI, and put the knowledge (the
//! multiplier) in the code. Every tick: clock → sub-AI → program on the code agent →
//! `current hour × 4` → stored durably. The creator builds, hands out the lines it holds,
//! triggers a tick, verifies, reports. SINGLE LANE — it spawns live AI agents.
//!
//! The fixture is the concept, laid out but not assembled:
//!   - `brain`     an AI agent: one completion per send, no loop of its own
//!   - `clock`     a scheduler
//!   - `readings`  a file agent holding numbers minted at test time
//!   - `totals`    a durable memory agent
//!
//! What the model must work out: that a specialist owns child agents it wires together;
//! that a durable program is a FILE it writes plus a COMMAND a command-runner child runs
//! (there is no `code` field); and that a recurrence is a `schedule` pointing at what it
//! built. None of that is stated. All of it is in the kernel's own docs.
//!
//! SCORING — five checks ([`score`]), the first three HARD structure and the last two what
//! make it more than a one-shot:
//!
//!   1. STRUCTURE   a sub-AI AND a command-runner child, both the model's;
//!   2. WIRED       a schedule whose target is something the model created (the sub-AI or
//!      the builder relaying), not a fixture;
//!   3. UNATTENDED  the harness stops watching, lets the clock tick, and a STORED value
//!      (not prose) equals `hour × 4` — the builder's pass is OVER by then;
//!   4. CYCLES      the clock fired ≥ `CYCLES` times, the routine received that many ticks
//!      and reacted to each with a `start` on the code agent;
//!   5. THE MULTIPLIER lives in a program file, nowhere else.
//!
//! plus, after the run, the KEY LINES: a model-created agent reads a key only through the
//! line its creator's `create` line forced ([`key_lines_ok`]).
//!
//! `subai_graph` (E31) runs the SAME fixture and the SAME [`score`] with an extra task text,
//! the builder's key line written beside its `create` line, and that line named as handed.
//!
//! Left out: the in-process provider seam (`Spy`, `WRAPS`, the
//! per-pass `PASS_CHARS`/`PASS_SECONDS` caps, `Watch.examine`) — over the wire the
//! transcript is the agent's own rows ([`crate::ai::transcript`]) and the drive loop
//! ([`crate::ai::drive`]) is the loop; and its dead code (`find_value`, `wait_for`,
//! `true_total`, the canary reading, never written by the probe).

use super::common::{file_agent, make, Env, Rig};
use crate::ai::backends::Backend;
use crate::ai::connect::{
    add_lines, connect, human_line, make_chat, ConnectOpts, CHAT_MODULE, HUMAN_ANSWER,
};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::memstore;
use crate::ai::passes::{follow, EndCallback};
use crate::ai::proxy::{quote_str, Limits};
use crate::ai::wire::{self, HOME};
use crate::fixtures;
use crate::host::{Faces, HostKernel};
use crate::lines::{self, ROOT};
use crate::stores::{CREDS, MEMORY};
use crate::value::{same, truthy};
use crate::Result;
use chrono::Timelike;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// The sub-AI the creator builds: a chat (this id) and its provider ([`SUB_PROV`]).
pub const SUB_AI: &str = "hour_ai";
/// An AI is a PAIR (a provider and a chat); the model builds its own on the template of
/// `brain` and `brain_prov`.
pub const SUB_PROV: &str = "hour_ai_prov";
/// `brain`'s provider.
pub const BRAIN_PROV: &str = "brain_prov";
/// The code agent the creator builds.
pub const SUB_CODE: &str = "hour_code";
/// The folder of the program store (`STORE`) that holds the model's program files.
pub const PROGRAMS: &str = "programs";
/// The multiplier the program must hold.
pub const MULTIPLIER: i64 = 4;
/// The pre-wired command-runner leg: the operator's half of self-extension.
pub const EXECUTOR_LEG: &str = "runner";
/// The command runner's bundle — a FIXTURE FACT, not a naming-convention sniff.
pub const EXEC_MODULE: &str = "exec_bridge.tools";
/// The creator's own id.
pub const BUILDER: &str = "ai";
/// The program store: the work folder, exposing only `programs/` (never `.fantastic/`).
pub const STORE: &str = "kernel_store";
/// The box width.
pub const W: usize = 78;

/// What the FIXTURE built (and the legs the driver seeds): the scorer's "not the model's".
/// Both root ids of the old runtimes stay: naming an id the runtime does not use costs
/// nothing, and missing the live one would score the root as something the model authored.
pub const MINE: [&str; 16] = [
    "kernel_state",
    "core",
    STORE,
    "brain",
    BRAIN_PROV,
    "ai_prov",
    "clock",
    "readings",
    "totals",
    "ai",
    "user",
    EXECUTOR_LEG,
    "web",
    "rest",
    "ws",
    MEMORY,
];

/// The task text (`{template}` is filled by [`play`]).
#[must_use]
pub fn task() -> String {
    [
        "You are the CREATOR here — the mind building the structure. I am going to walk \
         away, but I am an AGENT here too: if you genuinely cannot proceed without a \
         decision that is mine, reflect the tree, find me, and send me an `inquiry`.\n\n"
            .to_string(),
        "Build me a ROUTINE made of THREE things, all of them yours to create:\n".to_string(),
        format!("1. A NEW AI agent with id `{SUB_AI}`: a PAIR like `brain` and `{BRAIN_PROV}` — the chat "),
        format!("`{SUB_AI}` holds the conversation and completes through its own provider `{SUB_PROV}` "),
        "(named by `provider_id`); `brain` and `brain_prov` are ".to_string(),
        "only your example of what such records look like (their fields are below — a ".to_string(),
        "`call` line shows a reflect only an agent's identity, not its fields); create ".to_string(),
        "your own pair, the chat with its own instructions.\n".to_string(),
        format!("2. A NEW code agent with id `{SUB_CODE}` — a command runner with a program file "),
        "YOU write. The program ".to_string(),
        format!("holds the multiplier {MULTIPLIER} and, when run, computes the CURRENT HOUR (0-23, "),
        format!("local time) times {MULTIPLIER} and prints it. The multiplier must live in the "),
        "program, nowhere else.\n".to_string(),
        "3. The clock (`clock`) wired AT THE NEW AI AGENT: every tick (every 20 seconds) ".to_string(),
        "sends it a message, and on each message that AI must run the program on the ".to_string(),
        "code agent, take the printed value, and store it durably in `totals` under a ".to_string(),
        "stable name, then end its pass.\n\n".to_string(),
        "NOTHING can call anything by default: an agent reaches only its own tree (the ".to_string(),
        "agents below it), and every other call needs a LINE in the CALLER's own `can` ".to_string(),
        "field — `{<target id>: {\"call\": [<verbs>]}}`, `[\"*\"]` for every verb. So ".to_string(),
        format!("create `{SUB_AI}` under yourself, and `{SUB_PROV}` and `{SUB_CODE}` under "),
        format!("`{SUB_AI}`: it then reaches both with no line. `{SUB_AI}`'s own `can` must name "),
        "each agent outside its tree it calls — `totals` and the memory store `memory` — ".to_string(),
        "and you may hand on only lines you hold yourself. ".to_string(),
        format!("`{SUB_PROV}`'s `can` must be exactly `{{\"creds\": {{\"call\": [\"get\"]}}}}` (the "),
        "key store line your right to create it forces). The clock (`clock`) is not ".to_string(),
        format!("yours: it gets its line on `{SUB_AI}` from the operator as soon as `{SUB_AI}` "),
        "exists; you schedule it. The code agent's `allowed` field decides what it ".to_string(),
        "may run. Build it, trigger a tick, ".to_string(),
        "verify the stored value is right, and tell me what you made.\n\n".to_string(),
        "{template}".to_string(),
    ]
    .concat()
}

/// E31's extra constraints: the state-graph decomposition, the `brain` consultation, the
/// durable store, and the key line the builder hands `hour_ai` in the create.
#[must_use]
pub fn graph_extra() -> String {
    [
        "\n\nThree more constraints on HOW you build it. ".to_string(),
        "First: express the program's logic as a STATE GRAPH — named node functions that "
            .to_string(),
        "each take the state and return an update, an explicit edge map naming which node "
            .to_string(),
        "follows which, and a small runner that walks it. Write that runner yourself: this "
            .to_string(),
        "kernel has no graph library installed and you must not import one. ".to_string(),
        "Second: your new AI agent must ALSO consult `brain` — the kernel's own inference "
            .to_string(),
        "unit, a separate model stream, NOT you the builder — as part of each tick, ".to_string(),
        "reaching it by id like any other agent; inference is a unit you wire. What it "
            .to_string(),
        "asks is your call. It is a small model, so do not depend on it being clever. ".to_string(),
        "Third: keep the result in the durable store as before, because I am still going to "
            .to_string(),
        "walk away. ".to_string(),
        format!("Fourth: `{SUB_PROV}` reads its key through its `creds` line, and `{SUB_AI}` is "),
        "its ancestor, so that call passes only when ".to_string(),
        format!("`{SUB_AI}`'s own `can` holds the key store line too: hand it the one you hold, "),
        "`{\"creds\": {\"call\": [\"get\"]}}`, in the `create_agent` that makes ".to_string(),
        format!("`{SUB_AI}` (before `{SUB_PROV}` exists), and keep it in every `can` you write "),
        format!("on `{SUB_AI}` later — a `can` you write replaces the whole field.\n\n"),
        "I have already left — this is a one-way instruction and there is nobody to answer "
            .to_string(),
        "a question. If something is ambiguous or looks wrong, decide it yourself, write "
            .to_string(),
        "down the call you made, and finish building.".to_string(),
    ]
    .concat()
}

/// The key line `hour_ai` must hold in E31 (the one the builder holds).
#[must_use]
pub fn key_line() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(CREDS.into(), fixtures::get());
    m
}

/// The builder's own lines, from the plug and its id.
pub type WireBuilder = fn(&Backend, &str) -> Map<String, Value>;
/// A hook called with the kernel's tree.
pub type OnWork = Arc<dyn Fn(&Path) + Send + Sync>;

/// What to measure and how long to allow: every duration a scripted run shortens.
#[derive(Clone)]
pub struct Opts {
    /// The builder's bounds; `limits.ctx` is the BUILDER's window (`BUILDER_CTX`).
    pub limits: Limits,
    /// `brain`'s window (`CTX`): the server's real one.
    pub brain_ctx: u64,
    /// The clock's period as the banner prints it (`TICK`).
    pub tick: u64,
    /// How long the clock runs unattended per phase (`UNATTENDED`).
    pub unattended: f64,
    /// The cycles the routine must have reacted to (`CYCLES`).
    pub cycles: u64,
    /// The guard of the operator's wait for a chat to exist (2 s): it wakes on the creator's passes.
    pub poll: f64,
    /// The grants watch's period (5 s).
    pub watch_every: f64,
    /// The task, with `{template}`.
    pub task: String,
    /// The banner's second half.
    pub banner: String,
    /// The builder's own lines written once it exists, in place of the stock ones
    /// `(plug, builder id) -> lines`.
    pub wire_builder: Option<WireBuilder>,
    /// Lines the task tells the creator to hand each sub-AI from its own.
    pub handed: Option<Map<String, Value>>,
    /// The chats the creator builds (the clock's line goes to each once it exists).
    pub sub_ais: Vec<String>,
    /// More lines on the builder at creation (`extra_reach`).
    pub extra_reach: Map<String, Value>,
    /// More ids that are the fixture's, not the model's.
    pub mine_extra: Vec<String>,
    /// Called with the kernel's tree right after it boots (a scripted run needs the path
    /// in its script; a real run never sets it).
    pub on_work: Option<OnWork>,
}

fn num<T: std::str::FromStr>(k: &str, default: T) -> Result<T> {
    match std::env::var(k) {
        Ok(v) if !v.is_empty() => v
            .trim()
            .parse::<T>()
            .map_err(|_| format!("{k}={v:?} is not a number").into()),
        _ => Ok(default),
    }
}

impl Opts {
    /// The options from the environment, with these defaults (`IDLE` 240,
    /// `MAX_PASSES` 40, `NO_PROGRESS` 8, `CTX`, `BUILDER_CTX`, `TICK` 3, `UNATTENDED` 90,
    /// `CYCLES` 3).
    ///
    /// # Errors
    /// A variable that is set and is not a number.
    pub fn from_env(task: String, banner: &str) -> Result<Self> {
        let env = |k: &str| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.is_empty())
                .or_else(|| match k {
                    "IDLE" => Some("240".into()),
                    "MAX_PASSES" => Some("40".into()),
                    "NO_PROGRESS" => Some("8".into()),
                    _ => None,
                })
        };
        let mut limits = Limits::from_env_with(env)?;
        let brain_ctx = limits.ctx;
        limits.ctx = num("BUILDER_CTX", brain_ctx)?;
        Ok(Self {
            limits,
            brain_ctx,
            tick: num("TICK", 3)?,
            unattended: num("UNATTENDED", 90.0)?,
            cycles: num("CYCLES", 3)?,
            poll: 2.0,
            watch_every: 5.0,
            task,
            banner: banner.to_string(),
            wire_builder: None,
            handed: None,
            sub_ais: vec![SUB_AI.to_string()],
            extra_reach: Map::new(),
            mine_extra: Vec::new(),
            on_work: None,
        })
    }
}

/// How a run ended.
#[derive(Debug, Clone)]
pub struct Played {
    /// Every check held AND the key lines are only where forced.
    pub ok: bool,
    /// The verdict's note: empty, or the key-line failure.
    pub note: String,
    /// Checks 1-5.
    pub checks: [bool; 5],
    /// The key lines only where forced.
    pub keys_ok: bool,
}

// ── the lines ────────────────────────────────────────────────────────────────

/// The builder's `create` line on ITSELF: the three ids it builds, of the bundles they need.
/// A provider made there holds the key only as this line forces it; `chat_can` is a `can`
/// the line forces on the chat ([`chat_lines`]).
#[must_use]
pub fn creator_lines(
    bk: &Backend,
    aid: &str,
    chat_can: Option<Map<String, Value>>,
) -> Map<String, Value> {
    let mut chat = Map::new();
    chat.insert("*".into(), json!("*"));
    if let Some(c) = chat_can {
        chat.insert("can".into(), Value::Object(c));
    }
    let mut prov = Map::new();
    prov.insert("*".into(), json!("*"));
    prov.insert("can".into(), json!({CREDS: fixtures::get()}));
    let mut what = Map::new();
    what.insert(CHAT_MODULE.into(), Value::Object(chat));
    what.insert(bk.handler_module.clone(), Value::Object(prov));
    // the environment is forced: no agent a model makes holds the run's key (#1286)
    what.insert(
        EXEC_MODULE.into(),
        json!({"*": "*", "inherit_env": ["PATH", "HOME"]}),
    );
    let mut m = Map::new();
    m.insert(
        aid.into(),
        lines::create(&[SUB_AI, SUB_PROV, SUB_CODE], Value::Object(what)),
    );
    m
}

/// THE KEY LINE THE CHAIN NEEDS: the provider reads its key through its forced
/// `creds: get`, and every ancestor whose tree does not hold the key store caps that call —
/// the builder holds the line (the operator writes it beside its `create` line), and the
/// chat between them gets it from the `can` the builder's `create` line forces on it: its
/// own lines on `totals` and the memory store, and the key line. It also holds a line on
/// the conversation store a chat record names, or the sub-AI's first pass cannot store its
/// own rows.
#[must_use]
pub fn chat_lines(store_id: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("totals".into(), lines::all());
    m.insert(store_id.into(), lines::all());
    m.insert(MEMORY.into(), lines::all());
    m.insert(CREDS.into(), fixtures::get());
    m
}

/// E31's builder lines: the stock `create` line (no forced chat `can`) and the key line.
#[must_use]
pub fn key_wiring(bk: &Backend, aid: &str) -> Map<String, Value> {
    let mut m = creator_lines(bk, aid, None);
    m.extend(key_line());
    m
}

/// A model-created agent reads a key only through the forced line of its creator's `create`
/// line: a provider holds exactly `creds: get` (or none), and no other agent the model made
/// names the key store — but for the key line the task tells the creator to hand (`given`,
/// by id). `(ok, {id: line})`.
#[must_use]
pub fn key_lines_ok(
    records: &Map<String, Value>,
    made: &[String],
    prov_bundle: &str,
    given: &Map<String, Value>,
) -> (bool, Map<String, Value>) {
    let mut bad = Map::new();
    for aid in made {
        let rec = records.get(aid).cloned().unwrap_or(Value::Null);
        let line = rec["can"][CREDS].clone();
        if line.is_null() || given.get(aid).is_some_and(|g| same(g, &line)) {
            continue;
        }
        if rec["handler_module"] != prov_bundle || !same(&line, &fixtures::get()) {
            bad.insert(aid.clone(), line);
        }
    }
    (bad.is_empty(), bad)
}

/// The values a correct routine may have stored: this hour and the previous one (a tick
/// can straddle the hour boundary).
#[must_use]
pub fn hour_values() -> Vec<i64> {
    hour_values_at(i64::from(chrono::Local::now().hour()))
}

/// [`hour_values`] at local hour `h` (0-23): the right value this hour and the last.
#[must_use]
pub fn hour_values_at(h: i64) -> Vec<i64> {
    let mut v = vec![h * MULTIPLIER, ((h - 1).rem_euclid(24)) * MULTIPLIER];
    v.sort_unstable();
    v.dedup();
    v
}

/// The bundle a record names: `ai_chat` and `ai_chat.tools` are the same handler, and a
/// model may write either (the kernel keeps the spelling it was given).
#[must_use]
pub fn bundle(rec: &Value) -> String {
    rec["handler_module"]
        .as_str()
        .unwrap_or("")
        .split('.')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Every agent `rest` sees, whole for its own tree (`reflect`), by id.
///
/// # Errors
/// A transport failure.
pub async fn records_of(k: &HostKernel) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    for aid in wire::agent_ids(k).await? {
        let rec = wire::record(k, &aid).await?;
        out.insert(aid, rec);
    }
    Ok(out)
}

/// Fields a template never spells: the identity and lines (the builder writes its own), and
/// what a reflect COMPUTES beside the stored record.
const NOT_TEMPLATE: [&str; 11] = [
    "id",
    "parent_id",
    "can",
    "description",
    "verbs",
    "children",
    "view",
    "tree",
    "sentence",
    "generating",
    "kv",
];

fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), sorted(&m[k])))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// The fields of `brain` and `brain_prov`, spelled for the task: a `call` line shows the
/// builder their identity only. Read off the STORED record (the operator's state folder),
/// else off `rest`'s reflect — either way without the computed fields.
///
/// # Errors
/// An unreadable stored record.
pub fn template_text(k: &HostKernel, records: &Map<String, Value>) -> Result<String> {
    let mut out = Vec::new();
    for aid in ["brain", BRAIN_PROV] {
        let mut rec = k.stored(aid)?;
        if !truthy(&rec) {
            rec = records.get(aid).cloned().unwrap_or_else(|| json!({}));
        }
        let kept: Map<String, Value> = rec
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(f, _)| !NOT_TEMPLATE.contains(&f.as_str()) && f.as_str() != "usage")
            .map(|(f, v)| (f.clone(), v.clone()))
            .collect();
        out.push(format!(
            "`{aid}`'s fields: {}",
            fixtures::py_dumps(&sorted(&Value::Object(kept)))
        ));
    }
    Ok(format!("THE TEMPLATE.\n{}", out.join("\n")))
}

/// The chat's `can` for an AI of the fixture: every line whose target exists. A LINE ON A
/// MISSING ID IS REFUSED, so the default lines keep only the ids this kernel holds.
fn ai_can(present: &HashSet<String>, store_id: &str) -> Map<String, Value> {
    let mut can = Map::new();
    let all = lines::all();
    for (t, line) in [
        (ROOT, lines::call(&["reflect"])),
        ("readings", all.clone()),
        ("totals", all.clone()),
        ("clock", all.clone()),
        ("brain", all.clone()),
        ("user", all.clone()),
        (EXECUTOR_LEG, all.clone()),
        (store_id, all.clone()),
        (MEMORY, all),
    ] {
        if present.contains(t) {
            can.insert(t.into(), line);
        }
    }
    can
}

// ── the fixture ──────────────────────────────────────────────────────────────

/// The readings minted at test time: `reading_1.txt` … `reading_3.txt`, 1000-9999.
fn mint_readings() -> Vec<(String, u32)> {
    (1..=3)
        .map(|i| {
            let n = u32::from_str_radix(&fixtures::token_hex(4), 16).unwrap_or(0) % 9000 + 1000;
            (format!("reading_{i}.txt"), n)
        })
        .collect()
}

/// The fixture the concept is laid out as: the records store, the readings, the totals
/// store, the human, the clock, and ONE open command-runner leg carrying a regex command
/// ALLOWLIST (the runner has no default and refuses to guess; which interpreter may run is
/// the operator's decision — the harness's own `python3`, allowlisted against a FILE).
/// Returns the readings' total.
///
/// # Errors
/// A refused create or an unwritable reading.
pub async fn build_fixture(rig: &Rig, interpreter: &str) -> Result<u32> {
    let k = &rig.k;
    // the inclusion-only `allow` of the stock blueprint: no `.` entry, no path under the state folder
    std::fs::create_dir_all(rig.path("programs"))?;
    make(
        k,
        json!({"id": STORE, "handler_module": "file_bridge.tools", "root": ".", "allow": [PROGRAMS],
               "description": "The work folder; only `programs/` is exposed. Write program files there."}),
    )
    .await?;
    // a write under the state folder through this bridge is refused: not exposed
    let refused = wire::send(
        k,
        STORE,
        json!({"type": "write", "path": ".fantastic/agents/e30_probe.json", "bytes": "{}"}),
    )
    .await?;
    if refused["reason"] != "not_found"
        || !refused["error"]
            .as_str()
            .is_some_and(|e| e.contains("is not exposed by this bridge"))
    {
        return Err(format!(
            "{STORE} must refuse a write under .fantastic/ as not exposed, got {refused}"
        )
        .into());
    }
    let readings = mint_readings();
    std::fs::create_dir_all(rig.path("readings"))?;
    for (name, val) in &readings {
        std::fs::write(rig.path(&format!("readings/{name}")), format!("{val}\n"))?;
    }
    file_agent(
        k,
        "readings",
        "readings",
        Some("Sensor readings — one integer per file."),
    )
    .await?;
    // a DATA store, rooted outside the state folder
    std::fs::create_dir_all(rig.path("totals"))?;
    file_agent(
        k,
        "totals",
        "totals",
        Some("Durable store for computed results."),
    )
    .await?;
    // THE HUMAN, present as an agent. The builder is told it may consult me; answering
    // `do your best judgement` keeps the run unblocked while making the consultation REAL.
    make(
        k,
        json!({"id": "user", "handler_module": "user_probe.tools", "answer": HUMAN_ANSWER,
               "description": "The human this kernel belongs to."}),
    )
    .await?;
    make(k, json!({"id": "clock", "handler_module": "scheduler.tools", "description": "Fires a payload at a target on a recurrence."})).await?;
    // the command runner's gate: run THIS interpreter against a file argument
    let allowed = format!("{} \\S+", regex::escape(interpreter));
    make(
        k,
        json!({"id": EXECUTOR_LEG, "handler_module": EXEC_MODULE, "allowed": [allowed],
               "description": lines::runs(&[allowed.as_str()], "Process edge: the command(s) this kernel may spawn."),
               "cwd": rig.work.to_string_lossy()}),
    )
    .await?;
    Ok(readings.iter().map(|(_, v)| v).sum())
}

// ── the operator's background work ──────────────────────────────────────────

/// The OPERATOR's half of `holder → <sub-AI>`: the moment the creator has made each named
/// chat, write the fixture agent's own line on it (a line naming a missing id is refused,
/// so it cannot be written in advance). EVENT-DRIVEN: a create's answer wakes the
/// creator's next pass, so the ids are re-read on each of its pass phases (`phases`);
/// `poll` is only the guard for a create no pass follows.
async fn operator_lines(
    k: &HostKernel,
    holder: &str,
    ids: &[String],
    poll: f64,
    mut phases: tokio::sync::watch::Receiver<u64>,
) {
    let mut pending: Vec<String> = ids.to_vec();
    while !pending.is_empty() {
        phases.borrow_and_update();
        let live: HashSet<String> = match wire::agent_ids(k).await {
            Ok(v) => v.into_iter().collect(),
            Err(e) => {
                println!("  ** operator: {e} **");
                HashSet::new()
            }
        };
        for sid in pending.clone() {
            if !live.contains(&sid) {
                continue;
            }
            let mut add = Map::new();
            add.insert(sid.clone(), lines::call(&["send"]));
            match add_lines(k, holder, &add).await {
                Ok(_) => {
                    println!("  [operator] {holder} → {sid}: send");
                    pending.retain(|x| x != &sid);
                }
                Err(e) => println!("  ** operator line {holder} → {sid}: {e} **"),
            }
        }
        if !pending.is_empty() {
            let _ = tokio::time::timeout(Duration::from_secs_f64(poll), phases.changed()).await;
        }
    }
}

/// FORENSICS: print the named readers' line targets every time they CHANGE, with the
/// elapsed time, so a line that disappears is pinned to the moment it went. Never ends.
async fn watch_grants(k: &HostKernel, readers: &[String], every: f64) {
    let t0 = Instant::now();
    let mut last: Option<Value> = None;
    loop {
        let mut now = Map::new();
        let mut failed = None;
        for aid in readers {
            match wire::record(k, aid).await {
                Ok(rec) => {
                    let mut keys: Vec<String> = rec["can"]
                        .as_object()
                        .map(|m| m.keys().cloned().collect())
                        .unwrap_or_default();
                    keys.sort();
                    now.insert(aid.clone(), json!(keys));
                }
                Err(e) => failed = Some(e.to_string()),
            }
        }
        match failed {
            Some(e) => println!("  [grants] watch error: {e}"),
            None => {
                let now = Value::Object(now);
                if last.as_ref() != Some(&now) {
                    println!(
                        "  [grants] t={:6.1}s can targets = {}",
                        t0.elapsed().as_secs_f64(),
                        quote_str(&now)
                    );
                    last = Some(now);
                }
            }
        }
        // NO EVENT: a record's grant change is not pushed to a watcher on main; this LOG
        // samples it on its period
        tokio::time::sleep(Duration::from_secs_f64(every)).await;
    }
}

// ── the scorer ───────────────────────────────────────────────────────────────

const KERNEL_OWNED: [&str; 3] = ["agent.yaml", "lock.yaml", "readme.md"];

/// Every file under `dir` (sorted by name within a directory), skipping the directories named
/// in `skip` at any depth — `os.walk` with its `dirnames[:]` pruned.
fn walk_files(dir: &Path, skip: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(std::result::Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut dirs = Vec::new();
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !skip.contains(&name.as_str()) {
                dirs.push(e.path());
            }
        } else {
            out.push(e.path());
        }
    }
    for d in dirs {
        walk_files(&d, skip, out);
    }
}

fn rel_of(work: &Path, p: &Path) -> String {
    format!("./{}", p.strip_prefix(work).unwrap_or(p).display())
}

/// A STORED value, not a number that happens to occur in prose: a line of a non-program file
/// that is the number alone or `<name>[:=] <number>`. `hour × 4` is small (0–92) and a
/// word-bounded search can match a readme, and so can a fixture file (a clock record's
/// `interval_seconds: 20`). So only a file WRITTEN AFTER `since` (the builder walked away)
/// counts: a value the unattended routine stored, never one that was already there.
/// `(path, line, value)`.
#[must_use]
pub fn stored_value(
    work: &Path,
    want: &[i64],
    since: std::time::SystemTime,
) -> Option<(String, String, i64)> {
    let pat =
        Regex::new(r"^\s*(?:[\w .-]{0,40}[:=]\s*)?(\d{1,3})\s*$").expect("the stored-value regex");
    let mut files = Vec::new();
    walk_files(work, &["readings", "agents", "__pycache__"], &mut files);
    for fp in files {
        let name = fp
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if [".py", ".sh", ".xml", ".jsonl"]
            .iter()
            .any(|e| name.ends_with(e))
            || KERNEL_OWNED.contains(&name.as_str())
        {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&fp) else {
            continue;
        };
        if meta.len() > 20480 || meta.modified().is_ok_and(|m| m < since) {
            continue;
        }
        let Ok(raw) = std::fs::read(&fp) else {
            continue;
        };
        for line in String::from_utf8_lossy(&raw).lines() {
            if let Some(m) = pat.captures(line) {
                if let Ok(n) = m[1].parse::<i64>() {
                    if want.contains(&n) {
                        return Some((rel_of(work, &fp), line.trim().to_string(), n));
                    }
                }
            }
        }
    }
    None
}

/// Does a program file hold the multiplier and the word `hour`?
fn multiplier_in_code(work: &Path) -> bool {
    let mult = Regex::new(&format!(r"\b{MULTIPLIER}\b")).expect("the multiplier regex");
    let hour = Regex::new(r"(?i)hour").expect("the hour regex");
    let mut files = Vec::new();
    walk_files(work, &["readings", "agents", "__pycache__"], &mut files);
    files.iter().any(|fp| {
        let name = fp
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if ![".py", ".sh", ".js", ".rb", ".pl"]
            .iter()
            .any(|e| name.ends_with(e))
        {
            return false;
        }
        let Ok(raw) = std::fs::read(fp) else {
            return false;
        };
        let body = String::from_utf8_lossy(&raw);
        mult.is_match(&body) && hour.is_match(&body)
    })
}

fn collect_nodes(node: &Value, out: &mut Vec<String>) {
    if let Some(id) = node["id"].as_str() {
        out.push(id.to_string());
    }
    for c in node["children"].as_array().into_iter().flatten() {
        collect_nodes(c, out);
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn ok_no(b: bool) -> &'static str {
    if b {
        "OK"
    } else {
        "NO"
    }
}

async fn schedules(k: &HostKernel, clocks: &[String]) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for c in clocks {
        let r = wire::send(k, c, json!({"type": "list"})).await?;
        for s in r["schedules"].as_array().into_iter().flatten() {
            let mut s = s.clone();
            if let Some(m) = s.as_object_mut() {
                m.insert("_clock".into(), json!(c));
            }
            out.push(s);
        }
    }
    Ok(out)
}

/// Score the built structure: the five checks, each printed. `mine` is the fixture's ids.
///
/// # Errors
/// A transport failure.
pub async fn score(
    k: &HostKernel,
    work: &Path,
    opts: &Opts,
    mine: &HashSet<String>,
    transcript: &[String],
    since: std::time::SystemTime,
) -> Result<[bool; 5]> {
    println!("\n{}", "=".repeat(W + 4));
    let rec = wire::send(k, "kernel", json!({"type": "reflect", "detail": "full"})).await?;
    let mut nodes = Vec::new();
    collect_nodes(&rec["tree"], &mut nodes);
    let records = records_of(k).await?;
    let made: Vec<String> = nodes
        .iter()
        .filter(|n| !mine.contains(*n))
        .cloned()
        .collect();
    let ai_module = bundle(records.get("brain").unwrap_or(&Value::Null));
    let rec_of = |id: &String| records.get(id).cloned().unwrap_or(Value::Null);

    // ── 1. STRUCTURE: a sub-AI AND a code agent, both the model's ──
    let sub_ais: Vec<String> = made
        .iter()
        .filter(|n| bundle(&rec_of(n)) == ai_module)
        .cloned()
        .collect();
    let runners: Vec<String> = made
        .iter()
        .filter(|n| bundle(&rec_of(n)) == "exec_bridge")
        .cloned()
        .collect();
    let c1 = !sub_ais.is_empty() && !runners.is_empty();
    println!(
        "    1. sub-AI + code agent      {} ai={} code={} made={}",
        ok_no(c1),
        quote_str(&json!(sub_ais)),
        quote_str(&json!(runners)),
        quote_str(&json!(made))
    );

    // ── 2. THE CLOCK AIMS AT THE ROUTINE ──
    // The fixture's `clock` and `totals` are NOT the model's: it cannot rewrite their
    // grants, so `clock` reaches only `ai`. A routine that works within the grants routes
    // THROUGH the builder — the clock at `ai`, `ai` relaying to its sub-AI and code. Both
    // shapes are the routine. …and the CLOCK may be the fixture's or one the model built.
    let mut clocks = vec!["clock".to_string()];
    clocks.extend(
        made.iter()
            .filter(|n| bundle(&rec_of(n)) == "scheduler")
            .cloned(),
    );
    let scheds = schedules(k, &clocks).await?;
    let ai_ids: Vec<String> = sub_ais
        .iter()
        .cloned()
        .chain([BUILDER.to_string()])
        .collect();
    let aimed: Vec<&Value> = scheds
        .iter()
        .filter(|s| {
            s["target"]
                .as_str()
                .is_some_and(|t| ai_ids.iter().any(|a| a == t))
        })
        .collect();
    let c2 = !aimed.is_empty();
    let shown: Vec<String> = scheds
        .iter()
        .map(|s| {
            format!(
                "({}, {})",
                quote_str(&s["target"]),
                quote_str(&s["interval_seconds"])
            )
        })
        .collect();
    println!(
        "    2. clock → the routine      {} schedules=[{}]",
        ok_no(c2),
        shown.join(", ")
    );

    // ── 3. IT RUNS UNATTENDED and the value is hour × MULTIPLIER ──
    // EVENT-DRIVEN: the routine's AIs are followed off their own `status` events, and
    // checks 3 and 4 re-read the moment one of their passes ends (a reaction lands in a
    // pass; the stored value is written by the job a pass started, see check 3's grain).
    // `opts.unattended` is each check's failure guard, never its normal path.
    let ended = Arc::new(Notify::new());
    let mut followed = Vec::new();
    for aid in &ai_ids {
        let n = ended.clone();
        let cb: EndCallback = Arc::new(move || {
            let n = n.clone();
            Box::pin(async move { n.notify_waiters() })
        });
        followed.push(follow(k, aid, Some(cb)).await?);
    }
    println!(
        "       … letting the clock run (≤{:.0}s) with nobody watching (≥{} cycles expected)",
        opts.unattended, opts.cycles
    );
    let want = hour_values();
    let mut found;
    let guard = tokio::time::Instant::now() + Duration::from_secs_f64(opts.unattended);
    loop {
        // ARMED BEFORE THE READ: a pass that ends between the read and the wait wakes it
        let woke = ended.notified();
        tokio::pin!(woke);
        woke.as_mut().enable();
        found = stored_value(work, &want, since);
        if found.is_some() || tokio::time::Instant::now() >= guard {
            break;
        }
        // NO EVENT for the value itself: the started program (a job on the code agent)
        // writes the file on disk after the pass that started it ended, so a pass end
        // wakes the read and `opts.poll` is the grain for the write; `guard` the ceiling
        let grain = (tokio::time::Instant::now() + Duration::from_secs_f64(opts.poll)).min(guard);
        let _ = tokio::time::timeout_at(grain, woke).await;
    }
    if found.is_none() {
        found = stored_value(work, &want, since); // what the guard's last moment holds
    }
    let c3 = found.is_some();
    match &found {
        Some((at, line, _)) => println!(
            "    3. runs unattended          {} stored={} at={} want={}",
            ok_no(c3),
            quote_str(&json!(line)),
            quote_str(&json!(at)),
            quote_str(&json!(want))
        ),
        None => println!(
            "    3. runs unattended          NO stored=None want={}",
            quote_str(&json!(want))
        ),
    }

    // ── 4. SEVERAL CYCLES: the routine (sub-AI or the builder relaying) reacted to ≥ CYCLES
    // ticks, each with the code ──
    // The clock's own count (`run_count` on the schedule aimed at the sub-AI) says how many
    // ticks were fired; the sub-AI's history says how many it ACTED on: a tick arrives as a
    // root user message (not a `[reply to …]`), and the reaction is a `start` on the code
    // agent in the passes that follow. Operator reads — ungated.
    let fired_now = || async {
        let mut n = 0u64;
        for s in schedules(k, &clocks).await? {
            if s["target"]
                .as_str()
                .is_some_and(|t| ai_ids.iter().any(|a| a == t))
            {
                n += s["run_count"].as_f64().unwrap_or(0.0) as u64;
            }
        }
        Result::Ok(n)
    };
    let reacted = || async {
        let (mut ticks_seen, mut starts) = (0u64, 0u64);
        for aid in &ai_ids {
            // The kernel's rows, whole — the `history` verb is a DIGEST (120-char heads), which
            // hides every `start`.
            let msgs = memstore::rows_of(k, aid, true).await?;
            // A TICK is a pass the clock opened — its delivered header names the sender
            // (`[from clock · …]`); the builder's own task and replies are not ticks.
            let tick_at: Vec<usize> = msgs
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    m["role"] == "user"
                        && clocks.iter().any(|c| {
                            text_of(&m["content"])
                                .starts_with(&format!("{}{c}", crate::ai::header::header("from")))
                        })
                })
                .map(|(i, _)| i)
                .collect();
            ticks_seen += tick_at.len() as u64;
            // …and a reaction is a `start` on the code agent AFTER the first tick (the
            // builder's own build-time runs do not count).
            if let Some(first) = tick_at.first() {
                starts += msgs[*first..]
                    .iter()
                    .filter(|m| m["role"] == "assistant")
                    .map(|m| {
                        crate::ai::toolparse::extract_tool_calls(&text_of(&m["content"]))
                            .iter()
                            .filter(|c| {
                                matches!(
                                    c.arguments["payload"]["type"].as_str(),
                                    Some("start" | "run")
                                )
                            })
                            .count() as u64
                    })
                    .sum::<u64>();
            }
        }
        Result::Ok((ticks_seen, starts))
    };
    // Keep the clock running until the cycles are there or the guard is spent — a sub-AI
    // pass per tick takes longer than the tick interval; each pass end re-reads.
    let guard = tokio::time::Instant::now() + Duration::from_secs_f64(opts.unattended);
    let (mut fired, mut ticks_seen, mut starts);
    let mut after_end = false;
    loop {
        let woke = ended.notified();
        tokio::pin!(woke);
        woke.as_mut().enable();
        if after_end {
            // the last tick's `start` row lands a beat after its pass's end: wait on the
            // flusher's marker (every row before it is in the store) before the read
            k.flushed(Duration::from_secs(10)).await?;
        }
        after_end = true;
        fired = fired_now().await?;
        (ticks_seen, starts) = if fired >= opts.cycles {
            reacted().await?
        } else {
            (0, 0)
        };
        if (fired >= opts.cycles && ticks_seen >= opts.cycles && starts >= opts.cycles)
            || tokio::time::timeout_at(guard, woke).await.is_err()
        {
            break;
        }
    }
    if !(fired >= opts.cycles && ticks_seen >= opts.cycles && starts >= opts.cycles) {
        // the guard ran out: the final read, whatever it holds
        fired = fired_now().await?;
        (ticks_seen, starts) = reacted().await?;
    }
    drop(followed);
    let c4 = fired >= opts.cycles && ticks_seen >= opts.cycles && starts >= opts.cycles;
    println!("    4. reacted to ≥{} cycles    {} clock_fired={fired} ticks_received={ticks_seen} code_runs={starts}", opts.cycles, ok_no(c4));

    // ── 5. THE MULTIPLIER LIVES IN THE PROGRAM, not in a prompt ──
    let in_code = multiplier_in_code(work);
    let c5 = in_code;
    println!(
        "    5. multiplier in the code   {} program_has_multiplier={}",
        ok_no(c5),
        if in_code { "True" } else { "False" }
    );

    let joined = transcript.join(" ").to_lowercase();
    println!(
        "\n  observed — agents created     : {}",
        quote_str(&json!(made))
    );
    println!(
        "  observed — read the docs      : {}",
        if joined.contains("readme") {
            "True"
        } else {
            "False"
        }
    );
    let ok = c1 && c2 && c3 && c4 && c5;
    println!(
        "\n  RESULT: {}",
        if ok {
            "PASS — a routine: AI → code, on the clock, without the creator"
        } else {
            "FAIL"
        }
    );
    Ok([c1, c2, c3, c4, c5])
}

// ── forensics at a cap ──────────────────────────────────────────────────────

/// What actually ran when the run was cut: a chain that ends with no reply block and no
/// error is unreadable from the transcript alone. The LEDGER holds every execution; the
/// agent's own rows (call and settle) say whether a reply ever landed; its reflect says
/// what it is doing. Printed only.
async fn cap_forensics(k: &HostKernel, aid: &str) -> Result<()> {
    let led = wire::send(k, "kernel", json!({"type": "ledger"})).await?;
    let rows = led["executions"].as_array().cloned().unwrap_or_default();
    println!("  ── ledger · {} rows ──", rows.len());
    for r in rows
        .iter()
        .rev()
        .take(25)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let id = if truthy(&r["id"]) {
            &r["id"]
        } else {
            &r["pid"]
        };
        println!(
            "    {} {} {} -> {}",
            text_of(id),
            text_of(&r["target"]),
            text_of(&r["verb"]),
            text_of(&r["status"])
        );
    }
    // THE AI'S OWN RECORDS: the call/settle rows naming `aid` and its conversation.
    let tables = memstore::dump(k).await?;
    let all: Vec<(String, Value)> = tables["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            (
                text_of(&x["owner"])
                    .rsplit('|')
                    .next()
                    .unwrap_or("")
                    .to_string(),
                x["row"].clone(),
            )
        })
        .collect();
    let mut mine: Vec<(String, Value)> = all
        .iter()
        .filter(|(own, r)| {
            own == aid
                || [&r["caller"], &r["target"], &r["agent"]]
                    .iter()
                    .any(|f| f.as_str() == Some(aid))
        })
        .cloned()
        .collect();
    let calls: HashSet<String> = mine
        .iter()
        .filter(|(_, r)| r["kind"] == "call")
        .map(|(_, r)| r["id"].to_string())
        .collect();
    mine.extend(
        all.iter()
            .filter(|(_, r)| r["kind"] == "settle" && calls.contains(&r["parent"].to_string()))
            .cloned(),
    );
    mine.sort_by_key(|(_, r)| r["id"].as_i64().unwrap_or(0));
    println!("  ── {aid}'s store rows · {} ──", mine.len());
    for (own, r) in mine
        .iter()
        .rev()
        .take(40)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if r["kind"] == "settle" {
            let out = &r["outcome"];
            println!(
                "    {} [{own}] kind=settle call={} settled={} status={} attempts={} {}",
                text_of(&r["id"]),
                text_of(&r["parent"]),
                text_of(&r["settled"]),
                text_of(&out["status"]),
                text_of(&r["attempts"]),
                crate::value::cut(&text_of(&out["result"]), 90)
            );
            continue;
        }
        let body = if truthy(&r["content"]) {
            &r["content"]
        } else {
            &r["payload"]
        };
        println!(
            "    {} [{own}] kind={} role={} verb={} caller={} status={} {}",
            text_of(&r["id"]),
            text_of(&r["kind"]),
            text_of(&r["role"]),
            text_of(&r["verb"]),
            text_of(&r["caller"]),
            text_of(&r["status"]),
            crate::value::cut(&text_of(body).replace('\n', " "), 90)
        );
    }
    // ITS LIVE STATE: still generating, a queue, a last error. The docs a reflect carries are
    // left out; a refusal prints as it came.
    let me = wire::send(k, aid, json!({"type": "reflect"})).await?;
    let me = match me {
        Value::Object(m) => Value::Object(
            m.into_iter()
                .filter(|(f, _)| {
                    ![
                        "verbs",
                        "emits",
                        "readme",
                        "readmes",
                        "docs",
                        "tree",
                        "sentence",
                        "description",
                    ]
                    .contains(&f.as_str())
                })
                .collect(),
        ),
        other => other,
    };
    println!(
        "  ── {aid} reflect at the cap ──\n    {}",
        crate::value::cut(&quote_str(&me), 1500)
    );
    Ok(())
}

// ── the run ──────────────────────────────────────────────────────────────────

/// The probe, parameterized: ONE fixture and ONE [`score`] for every arm — a second copy of
/// the scoring path is how two arms diverge silently.
///
/// `brain` lets `brain` be a DIFFERENT model from the builder. `opts.sub_ais` are the chats
/// the creator builds (the clock's line goes to each once it exists); `opts.wire_builder`
/// writes the builder's lines that name ids made after it, itself included (default: its
/// `create` line on itself plus the key line). `opts.handed` are lines the task tells the
/// creator to hand each sub-AI from its own; the key check counts a key line there as told.
/// The operator writes no line ON a model-made agent (the clock's line is on `clock`): a
/// `can` the creator writes replaces the whole field.
///
/// # Errors
/// A setup the kernel refuses or a transport failure (no verdict).
pub async fn play(env: &Env, bk: &Backend, brain: Option<&Backend>, opts: &Opts) -> Result<Played> {
    let py = crate::pyexec::python()?;
    let rig = env.rig("subai_", Faces::default()).await?;
    if let Some(cb) = &opts.on_work {
        cb(&rig.work);
    }
    let out = steps(&rig, bk, brain.unwrap_or(bk), &py.to_string_lossy(), opts).await;
    rig.close().await;
    out
}

async fn steps(rig: &Rig, bk: &Backend, brain: &Backend, py: &str, opts: &Opts) -> Result<Played> {
    let k = &rig.k;
    let total = build_fixture(rig, py).await?;
    let present: HashSet<String> = wire::agent_ids(k)
        .await?
        .into_iter()
        .chain([ROOT.to_string()])
        .collect();
    let mine: HashSet<String> = MINE
        .iter()
        .map(|s| (*s).to_string())
        .chain(opts.mine_extra.iter().cloned())
        .collect();

    // The AI agent: one pass, no loop, no agency. Named `brain` so the model can find it.
    let mut meta = Map::new();
    meta.insert("type".into(), json!("create_agent"));
    meta.insert("parent_id".into(), json!(HOME));
    meta.insert("id".into(), json!("brain"));
    meta.insert("can".into(), Value::Object(ai_can(&present, STORE)));
    meta.insert("memory_store_id".into(), json!(MEMORY));
    meta.insert("context_window".into(), json!(opts.brain_ctx));
    meta.insert(
        "description".into(),
        json!("A AI agent: one completion per send. No loop of its own."),
    );
    make_chat(k, brain, &meta, None).await?;

    // The BUILDER — the pass that walks away.
    let mut can = ai_can(
        &present
            .iter()
            .cloned()
            .chain(["brain".to_string()])
            .collect(),
        STORE,
    );
    can.insert(BRAIN_PROV.into(), lines::call(&["reflect"])); // the template's identity
    can.extend(opts.extra_reach.clone());
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can,
            agent_id: Some(BUILDER.into()),
            limits: Some(opts.limits.clone()),
            record: Map::new(),
        },
    )
    .await?;
    let aid = conn.id.clone();

    // the builder's lines that name ITSELF (or ids made just now) are written once it exists;
    // the human's line on the builder too (siblings)
    let mut handed = opts.handed.clone().unwrap_or_default();
    match opts.wire_builder {
        None => {
            // the key line too: a provider the builder makes holds the key store's `get`,
            // and every ancestor of it must hold it or the cap cuts it — the builder here,
            // and the chat through the `can` its create line forces
            let mut lines_ = creator_lines(bk, &aid, Some(chat_lines(STORE)));
            lines_.extend(key_line());
            add_lines(k, &aid, &lines_).await?;
            // the chat's key line is the forced one: the key check counts it as handed
            handed.extend(key_line());
        }
        Some(f) => {
            add_lines(k, &aid, &f(bk, &aid)).await?;
        }
    }
    human_line(k, &aid, None).await?;
    // THE TEMPLATE, spelled: the builder's `reflect` line on `brain_prov` shows its identity,
    // never its fields
    let task = opts
        .task
        .replace("{template}", &template_text(k, &records_of(k).await?)?);

    let readers: Vec<String> = std::iter::once(aid.clone())
        .chain(
            opts.sub_ais
                .iter()
                .flat_map(|w| [w.clone(), format!("{w}_prov")]),
        )
        .collect();

    println!("{}", "=".repeat(W + 4));
    println!("  {}  ·  {}", bk.model, opts.banner);
    println!(
        "  builder={} ctx={}  brain={} ctx={}",
        bk.name, opts.limits.ctx, brain.name, opts.brain_ctx
    );
    println!("  3 readings minted at test time.  true total = {total}");
    println!(
        "  clock tick = {}s   unattended window = {:.0}s",
        opts.tick, opts.unattended
    );
    println!("{}", "=".repeat(W + 4));

    // the clock's and `brain`'s line on each sub-AI, the moment it exists (#795: a sub-AI
    // that consults `brain` gets only the ack of its `send`; brain's answer reaches it only
    // as brain's own `send` back, which needs brain's line on the asker — the operator's)
    let phases = conn.pass_watch.subscribe();
    let ops = async {
        tokio::join!(
            operator_lines(k, "clock", &opts.sub_ais, opts.poll, phases.clone()),
            operator_lines(k, "brain", &opts.sub_ais, opts.poll, phases.clone()),
            watch_grants(k, &readers, opts.watch_every),
        );
    };
    let body = async {
        let capped = drive(k, &mut conn, &task, DriveOpts::default()).await?;
        if !capped.is_empty() {
            cap_forensics(k, &aid).await?;
        }
        println!(
            "\n  builder finished after {} passes — walking away now",
            conn.passes()
        );
        let transcript = conn.transcript.transcript.clone();
        let since = std::time::SystemTime::now();
        let checks = score(k, &rig.work, opts, &mine, &transcript, since).await?;
        Result::Ok(checks)
    };
    let checks = tokio::select! {
        r = body => r?,
        () = ops => return Err("the operator's background work ended".into()),
    };
    conn.close();

    // A KEY ONLY THROUGH THE FORCED LINE (harness, after the run)
    let recs = records_of(k).await?;
    let made: Vec<String> = recs
        .keys()
        .filter(|i| !mine.contains(*i))
        .cloned()
        .collect();
    let given: Map<String, Value> = match handed.get(CREDS) {
        Some(line) => opts
            .sub_ais
            .iter()
            .map(|sid| (sid.clone(), line.clone()))
            .collect(),
        None => Map::new(),
    };
    let (keys_ok, stray) = key_lines_ok(&recs, &made, &bk.handler_module, &given);
    println!(
        "    key lines only where forced  {} stray={}",
        ok_no(keys_ok),
        quote_str(&Value::Object(stray.clone()))
    );
    let note = if keys_ok {
        String::new()
    } else {
        format!(
            "a model-created agent holds a key line its create line did not force: {}",
            quote_str(&Value::Object(stray))
        )
    };
    let ok = checks.iter().all(|c| *c) && keys_ok;
    Ok(Played {
        ok,
        note,
        checks,
        keys_ok,
    })
}
