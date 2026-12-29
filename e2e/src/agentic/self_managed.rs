//! LIVE TEST — SELF-MANAGED GROUPS (#174): ONE master AI finishes a queue of Exercism
//! python tasks by running up to `MAX_GROUPS` worker groups at once, from its prompt
//! alone. There is no group code: a group is four agents the master creates under one
//! id prefix (`g<k>_worker` an AI chat, and under it its provider `g<k>_worker_prov`,
//! `g<k>_editor` a file_bridge and `g<k>_runner` an exec_bridge — E43's runner trio)
//! with the kernel verbs every AI has, and deletes when its task is checked.
//!
//! THE HARNESS CREATES NO GROUPS. It builds the queue (`queue`, a file agent over the
//! copied exercises), creates the master with its recipe as `pre_system_prompt` and its
//! `create` line on itself (`who` the group prefix, of the chat and the provider bundles;
//! a worker chat's `can` forced to the memory store and the queue, its provider's to the
//! memory store and the key store, so the master hands a worker no line it does not hold)
//! ([`groups::master_prompt`]), says "begin", and then only watches: it samples the live
//! agent ids on a timer into a [`GroupLedger`].
//!
//! Scored on:
//!   1. the bound held — never more than MAX_GROUPS groups live in one sample;
//!   2. no orphans — no group agent is left when the master says it is done;
//!   3. every task's own suite passes, rerun by the probe, test files untouched;
//!   4. the master's prompt stayed bounded — its largest pass input (system prompt plus
//!      conversation, in characters) is under MASTER_INPUT_CHARS_MAX.
//!
//! Reported: the model per agent (`Backend::models_used`), wall time, each group's
//! lifetime and passes per agent. Run it twice, MAX_GROUPS=1 and MAX_GROUPS=3, to
//! compare.

use super::common::{file_agent, reach, Env, Rig};
use super::groups::{self, make_queue, master_prompt, wall_seconds, GroupLedger, PromptSpec, Task};
use crate::ai::backends::Backend;
use crate::ai::connect::{
    add_lines, chat_pair, connect, probe_agent, relay, ConnectOpts, CHAT_MODULE,
};
use crate::ai::memstore;
use crate::ai::passes::{Ends, QuietWatch, IDLE_END};
use crate::ai::proxy::{quote_str, Limits, W};
use crate::ai::wire;
use crate::fixtures::{get, text_of};
use crate::host::HostKernel;
use crate::lines::{self, is_not_allowed};
use crate::stores::{CREDS, MEMORY};
use crate::verdict::Outcome;
use crate::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The master's id.
pub const MASTER: &str = "ai";
/// The task queue's file agent.
pub const QUEUE: &str = "queue";
/// The group id prefix.
pub const PREFIX: &str = "g";
/// Every group's worker chat, `<k>` its group: the id its model is asked for by.
pub const WORKER: &str = "g<k>_worker";

/// The variables a group's runner gets, those the recipe names ([`groups::master_prompt`]): the
/// master's `create` line forces them, so no runner it makes holds the run's model key (#1286).
pub const RUNNER_ENV: [&str; 2] = ["PATH", "HOME"];

/// What the master's prompt names itself (ids, position, the provider the chat names, the
/// model it sets on the chat), and the `can` its `create` line forces.
pub const NAMED: [&str; 6] = ["type", "id", "parent_id", "provider_id", "model", "can"];

/// What the operator names and nothing defaults (`_required_int`, `EXERCISES`).
#[derive(Debug, Clone)]
pub struct Required {
    /// `MAX_GROUPS`.
    pub max_groups: u64,
    /// `EXERCISES`: the polyglot python exercises, in order.
    pub exercises: Vec<String>,
    /// `MASTER_INPUT_CHARS_MAX`.
    pub master_input_chars_max: usize,
}

/// Everything [`play`] takes: the knobs of the probe, so a scripted run shortens
/// each wait.
#[derive(Debug, Clone)]
pub struct Opts {
    /// The bound the master keeps.
    pub max_groups: u64,
    /// The queue's tasks (`EXERCISES[:QUEUE_SIZE]`).
    pub tasks: Vec<String>,
    /// The master's largest pass input allowed, in characters.
    pub master_input_chars_max: usize,
    /// A worker's window (`CTX`, default 65536).
    pub ctx: u64,
    /// How long the run may last, seconds (`UNATTENDED`, default 3600).
    pub unattended: f64,
    /// The ledger's sampling period, seconds (`SAMPLE_EVERY`, default 5).
    pub sample_every: f64,
    /// The report period of the watch loop, seconds (15).
    pub poll_every: f64,
    /// Seconds of quiet that end the run ([`IDLE_END`], 30).
    pub idle_end: f64,
    /// The master's bounds.
    pub limits: Limits,
    /// The polyglot clone's python practice folder.
    pub practice: PathBuf,
    /// The argv a task's suite runs with (`<python> -m pytest -q`).
    pub test_cmd: Vec<String>,
    /// A suite's timeout, seconds (300).
    pub suite_timeout: f64,
}

/// What a played run left, for a scripted validation to read.
#[derive(Debug, Clone)]
pub struct Played {
    /// The verdict.
    pub outcome: Outcome,
    /// The four scored checks.
    pub checks: [bool; 4],
    /// The most groups live in one sample.
    pub max_live: usize,
    /// The group agents left at the end.
    pub orphans: Vec<String>,
    /// Per task: its suite passed and its tests are untouched, and the suite's last line.
    pub results: Vec<(String, bool, String)>,
    /// The master's largest pass input, in characters.
    pub biggest: usize,
    /// The master said ALL DONE with no group live.
    pub finished: bool,
}

/// `Some(why)` when the run cannot happen here: the plug is not ready or the polyglot
/// clone is missing. A missing resource is a SKIP, never a FAIL.
#[must_use]
pub fn skip_reason(bk: &Backend, practice: &std::path::Path) -> Option<String> {
    if let Some(b) = bk.blockers().first() {
        return Some(format!("{} is not ready: {b}", bk.name));
    }
    if !practice.is_dir() {
        return Some(format!(
            "polyglot-benchmark clone missing at {} and the runner could not fetch it",
            practice.display()
        ));
    }
    None
}

/// The one worker pair the plug makes (#632), as [`chat_pair`] builds them: the provider
/// (`g<k>_worker_prov`: the plug's handler, endpoint and key ref, its memory store) and
/// the chat (`g<k>_worker`: `ai_chat.tools`, the memory store and the window) whose
/// `provider_id` names it. `<k>` stays a placeholder: the master fills it.
///
/// # Errors
/// A pair the plug cannot make.
pub fn worker_pair(bk: &Backend, ctx: u64) -> Result<(Map<String, Value>, Map<String, Value>)> {
    let mut chat = Map::new();
    chat.insert("id".into(), json!(WORKER));
    chat.insert("context_window".into(), json!(ctx));
    chat.insert("memory_store_id".into(), json!(MEMORY));
    chat_pair(bk, &chat, None, MASTER)
}

/// `(chat fields, provider fields)` each worker half gets verbatim: [`worker_pair`] minus
/// [`NAMED`].
///
/// # Errors
/// As [`worker_pair`].
pub fn worker_fields(bk: &Backend, ctx: u64) -> Result<(Map<String, Value>, Map<String, Value>)> {
    let (prov, chat) = worker_pair(bk, ctx)?;
    let keep = |m: Map<String, Value>| {
        m.into_iter()
            .filter(|(k, _)| !NAMED.contains(&k.as_str()))
            .collect::<Map<_, _>>()
    };
    Ok((keep(chat), keep(prov)))
}

/// The key store's `get` when the plug has a key (the provider's forced line names it),
/// else nothing.
///
/// # Errors
/// As [`worker_pair`].
pub fn key_line(bk: &Backend, ctx: u64) -> Result<Map<String, Value>> {
    let (prov, _) = worker_pair(bk, ctx)?;
    let mut m = Map::new();
    if prov["can"]
        .as_object()
        .is_some_and(|c| c.contains_key(CREDS))
    {
        m.insert(CREDS.into(), get());
    }
    Ok(m)
}

/// The `can` every worker CHAT carries, forced by the master's `create` line: the memory
/// store its conversation lives in, the queue it writes DONE.md into, and a `send` line on
/// the master, so it can report its result (everything is async: the master's `send` to
/// it answers only an ack). Its provider is below it (reached by position) and holds the
/// key. A forced line counts as handed out by whoever wrote the `create` line (Q23): the
/// fixture.
///
/// THE KEY LINE (owner option 1, as E31): when the provider holds the key store's `get`,
/// every ancestor of it must hold that line too, or the ancestor cap cuts it — so the chat
/// above the provider carries it, and the master holds it to hand it down.
///
/// # Errors
/// As [`worker_pair`].
pub fn worker_can(bk: &Backend, ctx: u64) -> Result<Map<String, Value>> {
    let mut can = Map::new();
    can.insert(MEMORY.into(), lines::all());
    can.insert(QUEUE.into(), lines::all());
    can.insert(MASTER.into(), lines::call(&["send"]));
    can.extend(key_line(bk, ctx)?);
    Ok(can)
}

/// The `can` every worker's PROVIDER carries, forced by the master's `create` line:
/// [`chat_pair`]'s — the memory store, and the key store's `get` when the plug has a key.
///
/// # Errors
/// As [`worker_pair`].
pub fn provider_can(bk: &Backend, ctx: u64) -> Result<Value> {
    Ok(worker_pair(bk, ctx)?.0["can"].clone())
}

/// The master's `create` line on ITSELF: `g*` ids, of the four bundles a group is (the
/// worker chat, its provider, the editor, the runner), with exactly the fields the recipe
/// sets (every field a create carries must be named by the line). The runner's `inherit_env` is
/// forced to [`RUNNER_ENV`]: the kernel writes it over what the master names.
///
/// # Errors
/// As [`worker_pair`].
pub fn master_lines(bk: &Backend, ctx: u64) -> Result<Map<String, Value>> {
    let prov = bk
        .record(Some(WORKER), &Map::new())
        .get("handler_module")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let mut what = Map::new();
    what.insert(
        CHAT_MODULE.into(),
        json!({"*": "*", "can": worker_can(bk, ctx)?}),
    );
    what.insert(prov, json!({"*": "*", "can": provider_can(bk, ctx)?}));
    what.insert(
        "file_bridge.tools".into(),
        json!({"root": "*", "allow": "*"}),
    );
    what.insert(
        "exec_bridge.tools".into(),
        json!({"cwd": "*", "inherit_env": RUNNER_ENV, "allowed": "*"}),
    );
    let mut out = key_line(bk, ctx)?;
    out.insert(
        MASTER.into(),
        lines::create(&[&format!("{PREFIX}*")], Value::Object(what)),
    );
    Ok(out)
}

/// The largest input the master sent in one pass, in characters: its system prompt plus
/// every conversation row before that pass's reply.
#[must_use]
pub fn max_pass_input(prompt: &str, conv: &[Value]) -> usize {
    let (mut best, mut seen) = (0, prompt.chars().count());
    for r in conv {
        if r["role"] == "assistant" {
            best = best.max(seen);
        }
        seen += if r["content"].is_null() {
            0
        } else {
            text_of(&r["content"]).chars().count()
        };
    }
    best
}

/// A task's suite, run in its folder: `(passed, the last non-empty line, cut to 80)`.
pub async fn run_suite(cmd: &[String], cwd: &str, timeout: f64) -> (bool, String) {
    let Some((prog, args)) = cmd.split_first() else {
        return (false, "no test command".into());
    };
    let mut c = tokio::process::Command::new(prog);
    c.args(args)
        .current_dir(cwd)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs_f64(timeout), c.output()).await {
        Err(_) => (false, format!("suite timed out ({timeout:.0}s)")),
        Ok(Err(e)) => (false, format!("{e}")),
        Ok(Ok(out)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let last = text
                .trim()
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            (out.status.success(), crate::value::cut(last, 80))
        }
    }
}

async fn live_ids(k: &HostKernel) -> Result<BTreeSet<String>> {
    Ok(wire::agent_ids(k).await?.into_iter().collect())
}

/// The conversation rows of `aid`; a deleted agent's rows may be gone with it.
async fn rows(k: &HostKernel, aid: &str) -> Vec<Value> {
    memstore::rows_of(k, aid, true).await.unwrap_or_default()
}

/// The run with the optional knobs read from the environment, as the probe's
/// defaults do (`QUEUE_SIZE`, `CTX`, `UNATTENDED`, `SAMPLE_EVERY`, the
/// limits).
///
/// # Errors
/// A knob that is set and is not a number, or a setup step that fails (no verdict).
pub async fn run(env: &Env, bk: &Backend, req: Required) -> Result<Outcome> {
    fn knob<T: std::str::FromStr>(var: &str, default: T) -> Result<T> {
        match std::env::var(var) {
            Ok(v) if !v.is_empty() => v
                .trim()
                .parse::<T>()
                .map_err(|_| format!("{var}={v:?} is not a number").into()),
            _ => Ok(default),
        }
    }
    let queue_size: usize = knob("QUEUE_SIZE", req.exercises.len())?;
    let tasks: Vec<String> = req.exercises.iter().take(queue_size).cloned().collect();
    let py = crate::pyexec::python()?.display().to_string();
    let opts = Opts {
        max_groups: req.max_groups,
        tasks,
        master_input_chars_max: req.master_input_chars_max,
        ctx: knob("CTX", 65_536)?,
        unattended: knob("UNATTENDED", 3600.0)?,
        sample_every: knob("SAMPLE_EVERY", 5.0)?,
        poll_every: 15.0,
        idle_end: IDLE_END,
        limits: Limits::from_env()?,
        practice: groups::practice(),
        test_cmd: vec![py, "-m".into(), "pytest".into(), "-q".into()],
        suite_timeout: 300.0,
    };
    Ok(play(env, bk, &opts).await?.outcome)
}

/// The test against the plug `bk`: the master's run, watched, then scored. A scripted
/// model validates it (`harness/agentic_new_tool`).
///
/// # Errors
/// A setup step that fails (no verdict).
pub async fn play(env: &Env, bk: &Backend, o: &Opts) -> Result<Played> {
    let missing: Vec<&String> = o
        .tasks
        .iter()
        .filter(|n| !o.practice.join(n).is_dir())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "exercises missing under {}: {} — clone the polyglot benchmark there (see tests/coding_exercism/README.md)",
            o.practice.display(),
            quote_str(&json!(missing))
        )
        .into());
    }
    let wmodel = bk.model_for(Some(WORKER));
    let _ = bk.model_for(Some(MASTER));
    let bar = "=".repeat(W + 4);
    println!("{bar}");
    println!(
        "  SELF-MANAGED GROUPS · {} · MAX_GROUPS={} · tasks={}",
        bk.name,
        o.max_groups,
        quote_str(&json!(o.tasks))
    );
    for (id, model) in bk.models_used() {
        println!("    {id:<12} -> {model}");
    }
    println!("{bar}");
    let rig = env.rig("groups_", reach(&[QUEUE, MASTER])).await?;
    let out = steps(&rig, bk, o, &wmodel).await;
    rig.close().await;
    out
}

#[allow(clippy::too_many_lines)]
async fn steps(rig: &Rig, bk: &Backend, o: &Opts, wmodel: &str) -> Result<Played> {
    let k = &rig.k;
    let tasks: Vec<Task> = make_queue(&o.tasks, &rig.work, Some(&o.practice))?;
    let queue_dir = rig.work.join("queue").display().to_string();
    let protected: Vec<Vec<(String, String)>> = tasks
        .iter()
        .map(|t| {
            t.tests
                .iter()
                .map(|f| {
                    (
                        f.clone(),
                        std::fs::read_to_string(std::path::Path::new(&t.dir).join(f))
                            .unwrap_or_default(),
                    )
                })
                .collect()
        })
        .collect();
    file_agent(
        k,
        QUEUE,
        &queue_dir,
        Some("The task queue: one folder per task, README.task.md in each."),
    )
    .await?;
    let (chat_fields, prov_fields) = worker_fields(bk, o.ctx)?;
    let prompt = master_prompt(&PromptSpec {
        worker_chat: Some(&chat_fields),
        worker_provider: Some(&prov_fields),
        test_command: Some(&o.test_cmd),
        ..PromptSpec::new(o.max_groups, wmodel, &queue_dir)
    });
    let mut overrides = Map::new();
    overrides.insert("pre_system_prompt".into(), json!(prompt));
    if bk.name == "anthropic" {
        overrides.insert("caching".into(), json!("provider_cache"));
    }
    // its `create` line names ITSELF, so it is written once it exists
    let mut can = Map::new();
    can.insert(QUEUE.into(), lines::all());
    let mut conn = connect(
        k,
        bk,
        ConnectOpts {
            can,
            agent_id: None,
            limits: Some(o.limits.clone()),
            record: bk.record(Some(MASTER), &overrides),
        },
    )
    .await?;
    add_lines(k, &conn.id, &master_lines(bk, o.ctx)?).await?;
    // THE PREFIX IS THE BOUND OF ITS RIGHT (harness, before the model): a hand holding
    // the master's lines creates a `g…` agent under the master, and an id outside `g*` is
    // `not_allowed` naming `id`.
    let master_can = wire::record(k, &conn.id).await?["can"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    probe_agent(k, "master_hand", Some(&master_can), None).await?;
    let bad = relay(
        k,
        "master_hand",
        "kernel",
        json!({"type": "create_agent", "parent_id": conn.id, "id": "x1_editor", "handler_module": "file_bridge.tools",
               "root": queue_dir, "allow": ["."]}),
    )
    .await?;
    if !is_not_allowed(&bad, "id") {
        return Err(format!("a create outside `{PREFIX}*` under the master: {bad}").into());
    }
    let good = relay(
        k,
        "master_hand",
        "kernel",
        json!({"type": "create_agent", "parent_id": conn.id, "id": format!("{PREFIX}0_editor"), "handler_module": "file_bridge.tools",
               "root": queue_dir, "allow": ["."]}),
    )
    .await?;
    if crate::value::truthy(&good["error"]) || crate::value::truthy(&good["relay"]) {
        return Err(format!("a `{PREFIX}*` create under the master: {good}").into());
    }
    for gone_id in [format!("{PREFIX}0_editor"), "master_hand".to_string()] {
        let gone = wire::send(
            k,
            &k.root_id,
            json!({"type": "delete_agent", "id": gone_id}),
        )
        .await?;
        if crate::value::truthy(&gone["error"]) {
            return Err(format!("delete {gone_id}: {gone}").into());
        }
    }

    let ledger = Arc::new(Mutex::new(GroupLedger::new(PREFIX)));
    let t0 = Instant::now();
    let sampler = async {
        loop {
            if let Ok(ids) = live_ids(k).await {
                ledger
                    .lock()
                    .expect("ledger")
                    .observe(t0.elapsed().as_secs_f64(), ids);
            }
            // the master deletes each group, and its rows with it, once its task is checked
            memstore::keep(k, &rig.work).await;
            // NO EVENT: the group ledger SAMPLES the live ids over time (main pushes no
            // create/delete to a watcher); `sample_every` is its grain
            tokio::time::sleep(Duration::from_secs_f64(o.sample_every)).await;
        }
    };
    let watcher = async {
        let kick = k
            .send_timeout(
                MASTER,
                json!({"type": "send", "client_id": "groups",
                       "text": format!("Begin. The queue has {} tasks. Work through all of them.", tasks.len())}),
                Duration::from_secs_f64(o.unattended),
            )
            .await?;
        if crate::value::truthy(&kick["error"]) {
            println!("  ** the first send failed: {} **", kick.data);
        }
        println!(
            "  kicked off the master; watching up to {:.0}s\n",
            o.unattended
        );
        let mut watch = QuietWatch::with(o.idle_end);
        let mut finished = false;
        let mut seen = 0usize;
        // EVENT-DRIVEN: re-read on each of the master's pass ends (its rows have landed);
        // `poll_every` guards the quiet stop, an ABSENCE of events
        let mut ends = Ends::follow_all(k, &[MASTER]).await;
        while t0.elapsed().as_secs_f64() < o.unattended {
            if ends.next(Duration::from_secs_f64(o.poll_every)).await {
                // the pass's own rows land a beat after its end: the flusher's marker first
                k.flushed(Duration::from_secs(5)).await?;
            }
            let conv = rows(k, MASTER).await;
            for r in conv.iter().skip(seen) {
                let body = text_of(&r["content"])
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let role = r["role"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| r["kind"].as_str())
                    .unwrap_or("None");
                println!("      master {role:9} {}", crate::value::cut(&body, 200));
            }
            seen = conv.len();
            let (live_groups, max_live) = {
                let l = ledger.lock().expect("ledger");
                let live = l
                    .samples
                    .last()
                    .map(|(_, ids)| ids.clone())
                    .unwrap_or_default();
                (
                    l.groups(&live).into_iter().collect::<Vec<u64>>(),
                    l.max_live(),
                )
            };
            let shown = format!(
                "[{}]",
                live_groups
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!(
                "  · {:5.0}s live groups={shown} max={max_live}",
                t0.elapsed().as_secs_f64()
            );
            let said = conv
                .iter()
                .filter(|r| r["role"] == "assistant")
                .map(|r| text_of(&r["content"]))
                .collect::<Vec<_>>()
                .join(" ");
            if said.contains("ALL DONE") && live_groups.is_empty() {
                finished = true;
                break;
            }
            if watch.quiet(k).await? {
                println!(
                    "  · nothing in flight for {:.0}s — the master stopped",
                    o.idle_end
                );
                break;
            }
        }
        Ok::<bool, crate::Error>(finished)
    };
    let finished = tokio::select! {
        r = watcher => r?,
        _ = sampler => return Err("the ledger's sampler ended".into()),
    };
    let final_ids = live_ids(k).await?;
    ledger
        .lock()
        .expect("ledger")
        .observe(t0.elapsed().as_secs_f64(), final_ids.clone());
    conn.close();
    let ledger = ledger.lock().expect("ledger").clone();

    // ── score ──
    println!("\n{}", "=".repeat(W + 4));
    let yn = |b: bool| if b { "OK" } else { "NO" };
    let c1 = (1..=o.max_groups as usize).contains(&ledger.max_live());
    println!(
        "    1. bound held                     {} max_live={} max_groups={}",
        yn(c1),
        ledger.max_live(),
        o.max_groups
    );
    let orphans = ledger.orphans(&final_ids);
    let c2 = orphans.is_empty();
    println!(
        "    2. no orphans                     {} orphans={}",
        yn(c2),
        quote_str(&json!(orphans))
    );
    let mut results: Vec<(String, bool, String)> = Vec::new();
    for (t, prot) in tasks.iter().zip(&protected) {
        let (ok, line) = run_suite(&o.test_cmd, &t.dir, o.suite_timeout).await;
        let untouched = prot.iter().all(|(f, body)| {
            std::fs::read_to_string(std::path::Path::new(&t.dir).join(f))
                .is_ok_and(|now| now == *body)
        });
        results.push((t.name.clone(), ok && untouched, line));
    }
    let c3 = results.iter().all(|r| r.1);
    println!(
        "    3. every suite passes, untouched  {} {}/{}",
        yn(c3),
        results.iter().filter(|r| r.1).count(),
        results.len()
    );
    for (name, ok, line) in &results {
        println!(
            "         {name:<24} {} {line}",
            if *ok { "pass" } else { "FAIL" }
        );
    }
    let biggest = max_pass_input(&prompt, &rows(k, MASTER).await);
    let c4 = 0 < biggest && biggest <= o.master_input_chars_max;
    println!(
        "    4. master prompt bounded          {} max_pass_input={biggest} chars limit={} prompt={}",
        yn(c4),
        o.master_input_chars_max,
        prompt.chars().count()
    );

    println!("\n  ── observed ──");
    println!(
        "  wall (ledger)          : {:.0}s  finished={}",
        wall_seconds(&ledger),
        if finished { "True" } else { "False" }
    );
    for (g, (a, b)) in ledger.lifetimes() {
        println!(
            "  group {g:<3} lived       : {a:6.0}s → {b:6.0}s ({:.0}s)",
            b - a
        );
    }
    let mut agents = vec![MASTER.to_string()];
    for kk in 1..=tasks.len() {
        let w = format!("{PREFIX}{kk}_worker");
        if ledger.samples.iter().any(|(_, ids)| ids.contains(&w)) {
            agents.push(w);
        }
    }
    for aid in &agents {
        let conv = rows(k, aid).await;
        println!(
            "  passes {aid:<16}: {}",
            conv.iter().filter(|r| r["role"] == "assistant").count()
        );
    }
    let ok = c1 && c2 && c3 && c4;
    println!(
        "\n  RESULT: {}",
        if ok {
            "PASS — the master ran its groups within the bound and cleaned up"
        } else {
            "FAIL"
        }
    );
    Ok(Played {
        outcome: Outcome::of(ok, ""),
        checks: [c1, c2, c3, c4],
        max_live: ledger.max_live(),
        orphans,
        results,
        biggest,
        finished,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_pass_input_is_the_prompt_plus_the_rows_before_a_reply() {
        let conv = vec![
            json!({"role": "user", "content": "abcd"}),
            json!({"role": "assistant", "content": "xy"}),
            json!({"role": "user", "content": "1234567"}),
            json!({"role": "assistant", "content": "z"}),
            json!({"role": "user", "content": "tail"}),
        ];
        // pass 1 saw prompt(10) + 4; pass 2 saw prompt + 4 + 2 + 7
        assert_eq!(max_pass_input(&"p".repeat(10), &conv), 10 + 4 + 2 + 7);
        // no reply, no pass
        assert_eq!(
            max_pass_input("prompt", &[json!({"role": "user", "content": "hi"})]),
            0
        );
        assert_eq!(max_pass_input("prompt", &[]), 0);
        // a row with no content adds nothing
        assert_eq!(
            max_pass_input(
                "ab",
                &[
                    json!({"role": "user", "content": null}),
                    json!({"role": "assistant", "content": "x"})
                ]
            ),
            2
        );
    }

    #[test]
    fn a_missing_plug_resource_is_a_skip() {
        let bk = Backend::new("vllm", "vllm_backend.tools", "m");
        let d = crate::oslayer::mkdtemp("e2e-unit-practice-").unwrap();
        assert_eq!(skip_reason(&bk, &d), None);
        let gone = d.join("nope");
        let why = skip_reason(&bk, &gone).unwrap();
        assert!(
            why.starts_with("polyglot-benchmark clone missing at ")
                && why.ends_with("and the runner could not fetch it"),
            "{why}"
        );
        let mut blocked = Backend::new("vllm", "vllm_backend.tools", "m");
        blocked
            .requires
            .push(("E2E_UNIT_NEVER_SET_VAR".into(), "the endpoint".into()));
        assert_eq!(
            skip_reason(&blocked, &d).unwrap(),
            "vllm is not ready: E2E_UNIT_NEVER_SET_VAR is unset — the endpoint"
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_masters_lines_force_what_the_recipe_sets() {
        let mut bk = Backend::new("vllm", "vllm_backend.tools", "m");
        bk.extra
            .insert("endpoint".into(), json!("http://127.0.0.1:9/v1"));
        let (chat, prov) = worker_fields(&bk, 4096).unwrap();
        for named in NAMED {
            assert!(
                !chat.contains_key(named) && !prov.contains_key(named),
                "{named}"
            );
        }
        assert_eq!(chat["handler_module"], CHAT_MODULE);
        assert_eq!(chat["context_window"], 4096);
        assert_eq!(prov["endpoint"], "http://127.0.0.1:9/v1");
        // a keyless plug: no key line anywhere
        assert!(key_line(&bk, 4096).unwrap().is_empty());
        let can = worker_can(&bk, 4096).unwrap();
        assert_eq!(can.keys().collect::<Vec<_>>(), [MEMORY, QUEUE, MASTER]);
        assert_eq!(can[MASTER], lines::call(&["send"]));
        let ml = master_lines(&bk, 4096).unwrap();
        assert_eq!(ml.keys().collect::<Vec<_>>(), [MASTER]);
        let create = &ml[MASTER]["create"];
        assert_eq!(create["who"], json!(["g*"]));
        assert_eq!(create["what"][CHAT_MODULE]["can"], Value::Object(can));
        assert_eq!(
            create["what"]["vllm_backend.tools"]["can"],
            provider_can(&bk, 4096).unwrap()
        );
        assert_eq!(create["what"]["exec_bridge.tools"]["allowed"], "*");
        // the runner's environment is the recipe's, whatever the master names
        assert_eq!(
            create["what"]["exec_bridge.tools"]["inherit_env"],
            json!(["PATH", "HOME"])
        );
        assert!(master_prompt(&PromptSpec::new(1, "m", "/q")).contains(
            r#"handler_module `exec_bridge.tools`, cwd `/q/<task>`, inherit_env ["PATH", "HOME"]"#
        ));
        // a keyed plug hands the key line down: the chat above the provider carries it
        let mut keyed = Backend::new("vllm", "vllm_backend.tools", "m");
        keyed.key_ref = Some("vllm".into());
        assert_eq!(key_line(&keyed, 4096).unwrap()[CREDS], get());
        assert_eq!(worker_can(&keyed, 4096).unwrap()[CREDS], get());
        let ml = master_lines(&keyed, 4096).unwrap();
        assert_eq!(ml.keys().collect::<Vec<_>>(), [CREDS, MASTER]);
    }
}
