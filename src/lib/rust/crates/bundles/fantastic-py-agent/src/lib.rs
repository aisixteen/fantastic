//! py_agent — a program run as an agent.
//!
//! An agent is created straight with `create_agent handler_module=py_agent.tools`;
//! its own record names its program (`command`, `args`), its verbs (`verbs`: verb →
//! {doc, schema}, the one truth `docs` and `reflect` read) and the two agents it goes
//! through (#935): `exec_bridge_id` runs the program and `file_bridge_id` serves its
//! `folder`. py_agent starts no process and touches no file itself: the program is a
//! job of the exec agent (its `cwd`, its `allowed` list and its environment are the
//! program's), and the renderer and a starter's files are read and written by the
//! file agent's own verbs. Every one of those calls is this agent's own call, checked
//! like any other; with no bridge named, or one that refuses, the start fails and
//! says which. Callers reach the program only through verbs — there are no process
//! verbs.
//!
//! THE WIRE is the exec agent's connector channel, as it publishes it. The program
//! takes its agent's mail (`onmessage`), declares one mail verb there (`declare_verbs`:
//! `call {rid, payload, reply_to}`) and emits `{type: "hello", verbs}` (must equal the
//! record's `verbs`). A call of this agent then reaches it as that mail, and it answers
//! by sending `result {rid, result}` to `reply_to` — this agent — AS its exec agent:
//! only the agent `exec_bridge_id` names is taken for it, and its `can` holds the line.
//! What the program emits, wrapped as `{type: "event", payload}`, is emitted again on
//! this agent; the job's end is the exec agent's `job_done`.
//! Nothing respawns, unless the record says `restart: true`: a program that exits on its
//! own is then started again after a backoff ([`respawn`]). SECURITY: the program runs
//! with the user's OS rights; the command is one word, never a shell line.
//!
//! THE WEB SIDE: the record's `renderer` names an ES module in `folder`
//! ([`Handler::renderer`]), read through the file agent and kept in RAM ([`redraw`]);
//! the renderer's `agent.call(payload)` is a call of one of the program's own verbs,
//! forwarded as any call is.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use fantastic_bundle::py_repr_value;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal::{
    refusal, refusal_hint, BAD_ARG, MISSING_ARG, NOT_FOUND, TRANSPORT_CLOSED, TRANSPORT_ERROR,
    UNAUTHORIZED, UNKNOWN_AGENT,
};
use fantastic_kernel::{AgentId, Item, Kernel, Outcome, Status, SubscriberToken, TaskId};
use fantastic_kernel::{DynVerb, Verb};
use serde_json::{json, Map, Value};
use tokio::sync::{oneshot, watch};

pub mod record;
mod redraw;
mod starter;
pub mod verbs;

/// What py_agent is for — its one short man text; the verbs are rendered from their
/// declarations (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

/// The handler module an agent is created with.
pub const HANDLER_MODULE: &str = "py_agent.tools";
/// The bundle's name.
pub const NAME: &str = "py_agent";
/// Said in every instance's reflect.
pub fn security() -> &'static str {
    TEXTS.text("security")
}
/// Chars of the program's stderr kept for its instance's reflect.
pub const STDERR_TAIL: usize = 2000;
/// The lines of the job's stderr asked of the exec agent when the program exited.
const STDERR_LINES: u64 = 200;
/// The mail verb the program declares on its exec agent: a call of this agent.
const MAIL_VERB: &str = "call";

/// Is `verb` one the kernel or py_agent answers (a record cannot declare it)? The
/// declared lists say, not a second copy.
fn reserved(verb: &str) -> bool {
    [verbs::VERBS, fantastic_kernel::declared::common::VERBS]
        .iter()
        .any(|list| list.iter().any(|v| v.name == verb))
}

/// The `py_agent` bundle: one agent runs one program.
#[derive(Default)]
pub struct PyAgentBundle {
    /// The renderers read so far: [`Handler::renderer`] is given a record and nothing
    /// else, so what the file agent answered is kept here.
    renderers: Arc<redraw::Renderers>,
}

// ─── the record's settings ──────────────────────────────────────────

/// A verb as the record declares it: `{doc: <text>, schema: <object>}`.
fn verb_decl(v: &Value) -> bool {
    v.get("doc").is_some_and(Value::is_string)
        && v.get("schema").is_some_and(Value::is_object)
        && v.as_object().is_some_and(|m| m.len() == 2)
}

/// A field of `meta` that holds a non-empty text.
fn text_of<'a>(meta: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    meta.get(field)
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
}

/// The folder and the two bridges a record names: `(folder, exec, files)`, or the
/// refusal text naming the field that is missing.
pub(crate) fn places(meta: &Map<String, Value>) -> Result<(String, String, String), String> {
    let field = |name: &str, missing: &str| {
        text_of(meta, name)
            .map(str::to_string)
            .ok_or_else(|| TEXTS.text(missing).to_string())
    };
    let folder = field("folder", "folder_required")?;
    // both bridges in one refusal: it names each field that is missing
    let named = |name: &str| text_of(meta, name).map(str::to_string);
    match (named("exec_bridge_id"), named("file_bridge_id")) {
        (Some(exec), Some(files)) => Ok((folder, exec, files)),
        (exec, files) => {
            let missing: Vec<&str> = [("exec_bridge_id", exec), ("file_bridge_id", files)]
                .iter()
                .filter(|(_, has)| has.is_none())
                .map(|(name, _)| *name)
                .collect();
            Err(TEXTS.render("bridges_required", &[("missing", &missing.join(", "))]))
        }
    }
}

/// The program's settings as an agent's own record states them.
struct Spec {
    argv: Vec<String>,
    /// The exec agent that runs the program.
    exec: String,
    verbs: Map<String, Value>,
}

impl Spec {
    /// Read the settings from `meta`, or the refusal text naming the field.
    fn of(meta: &Map<String, Value>) -> Result<Self, String> {
        let Some(command) = text_of(meta, "command") else {
            return Err(TEXTS.text("command_required").to_string());
        };
        let mut argv = vec![command.to_string()];
        match meta.get("args") {
            None | Some(Value::Null) => {}
            Some(Value::Array(a)) => {
                for v in a {
                    let Some(s) = v.as_str() else {
                        return Err(TEXTS.text("args_list").to_string());
                    };
                    argv.push(s.to_string());
                }
            }
            Some(_) => return Err(TEXTS.text("args_list").to_string()),
        }
        let (_, exec, _) = places(meta)?;
        // an agent whose record names a renderer may declare no verb (`verbs: {}`): its
        // renderer draws what it emits
        let renders = meta
            .get("renderer")
            .and_then(Value::as_str)
            .is_some_and(|r| !r.trim().is_empty());
        let verbs = meta.get("verbs").and_then(Value::as_object).filter(|m| {
            (renders || !m.is_empty()) && m.iter().all(|(k, v)| !k.is_empty() && verb_decl(v))
        });
        let Some(verbs) = verbs.cloned() else {
            return Err(TEXTS.text("verbs_required").to_string());
        };
        let taken: Vec<&str> = verbs
            .keys()
            .map(String::as_str)
            .filter(|v| reserved(v))
            .collect();
        if !taken.is_empty() {
            return Err(TEXTS.render("verbs_reserved", &[("verbs", &taken.join(", "))]));
        }
        Ok(Self { argv, exec, verbs })
    }
}

/// What the record alone says of a start: nothing when its settings hold (a starter's
/// come at its first boot), else the refusal naming the field.
fn settings(id: &AgentId, record: &Map<String, Value>) -> Option<Value> {
    if record.contains_key("starter") && !record.contains_key("command") {
        return starter::check(record)
            .err()
            .map(|e| refusal(BAD_ARG, format!("{}: {e}", id.as_str())));
    }
    Spec::of(record)
        .err()
        .map(|e| refusal(MISSING_ARG, format!("{}: {e}", id.as_str())))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Starting,
    Running,
    Stopped,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Phase::Starting => "starting",
            Phase::Running => "running",
            Phase::Stopped => "stopped",
        }
    }
}

/// The exec agent's job a run's program is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    /// Its `start` was not sent.
    Unasked,
    /// Its `start` is on the way: a job may come of it.
    Asked,
    /// The job's id, as `start` answered it.
    Is(i64),
    /// `start` was refused: there is no job.
    Refused,
}

/// One instance's running program.
struct Run {
    phase: watch::Sender<Phase>,
    error: Mutex<Option<String>>,
    code: Mutex<Option<i32>>,
    /// rid → the call that waits for the program's `result`.
    pending: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    rid: AtomicU64,
    /// The exec agent that runs the program: `result` is taken from it alone.
    exec: Mutex<String>,
    /// The exec agent's job the program is.
    job: watch::Sender<Job>,
    task_ids: Mutex<HashSet<i64>>,
    /// The last [`STDERR_TAIL`] chars of the program's stderr, asked of the exec agent
    /// once the program exited (its exit settles at once, with no wait for them, #1267)
    /// — said in reflect; a watcher of the tail is told when it comes.
    stderr: watch::Sender<String>,
    /// When the program was started: a run shorter than [`STEADY`] counts toward the backoff.
    started: Instant,
}

impl Run {
    fn new() -> Self {
        Self {
            phase: watch::Sender::new(Phase::Starting),
            error: Mutex::new(None),
            code: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            rid: AtomicU64::new(0),
            exec: Mutex::new(String::new()),
            job: watch::Sender::new(Job::Unasked),
            task_ids: Mutex::new(HashSet::new()),
            stderr: watch::Sender::new(String::new()),
            started: Instant::now(),
        }
    }

    fn exec(&self) -> String {
        self.exec.lock().expect("exec").clone()
    }

    fn stopped(&self) -> bool {
        *self.phase.borrow() == Phase::Stopped
    }
}

/// A run at least this long resets the restart backoff.
const STEADY: Duration = Duration::from_secs(60);
/// The longest wait before a restart.
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// instance id → how many times in a row its program exited before [`STEADY`], kept on the
/// kernel: the backoff of the next restart.
fn quick_exits(kernel: &Kernel) -> Arc<Mutex<HashMap<String, u32>>> {
    kernel.extension::<Mutex<HashMap<String, u32>>>("py_agent.quick_exits")
}

/// A boxed `Send` future: a start runs inside tasks a start itself spawns (the restart, a
/// starter's first run), so the call must not name `start`'s own future type.
type Boxed<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>;

/// [`start`], boxed.
fn start_again(id: AgentId, kernel: Arc<Kernel>, cache: Arc<redraw::Renderers>) -> Boxed<Value> {
    Box::pin(async move { start(&id, &kernel, &cache).await })
}

/// THE RESTART of a program that exited on its own, when its record says `restart: true`:
/// wait the backoff (1 s doubling to [`MAX_BACKOFF`] while each run is shorter than
/// [`STEADY`]; a steady run starts it over), say so as a `status` event, then start it
/// again. After each wait it reads the record again and stops if `restart` is no longer
/// true, the agent is gone, or `exited` is no longer its run (it was started, or deleted
/// and created again). A start that fails before a new run exists is tried again after the
/// next backoff; a run that starts has its own exit watcher. Runs in the exited run's own
/// task, so stopping the kernel cancels the wait.
async fn respawn(
    kernel: &Arc<Kernel>,
    id: &AgentId,
    exited: &Arc<Run>,
    cache: &Arc<redraw::Renderers>,
) {
    let mut ran = exited.started.elapsed();
    let mut last = Arc::clone(exited);
    loop {
        let restarts = |k: &Arc<Kernel>| {
            k.resolve_target(id.as_str()).is_some_and(|a| {
                a.record().meta.get("restart").and_then(Value::as_bool) == Some(true)
            })
        };
        if !restarts(kernel) {
            return;
        }
        let n = {
            let map = quick_exits(kernel);
            let mut m = map.lock().expect("quick exits");
            let n = if ran >= STEADY {
                1
            } else {
                m.get(id.as_str()).copied().unwrap_or(0) + 1
            };
            m.insert(id.as_str().to_string(), n);
            n
        };
        let wait = Duration::from_secs(1u64 << (n - 1).min(6)).min(MAX_BACKOFF);
        kernel
            .emit(id, json!({"type": "status", "phase": "restarting", "attempt": n, "in_seconds": wait.as_secs()}))
            .await;
        tokio::time::sleep(wait).await;
        let ours =
            |k: &Arc<Kernel>, r: &Arc<Run>| run_of(k, id).is_some_and(|x| Arc::ptr_eq(&x, r));
        if !restarts(kernel) || !ours(kernel, &last) {
            return;
        }
        let reply = start_again(id.clone(), Arc::clone(kernel), Arc::clone(cache)).await;
        if reply.is_null() {
            return;
        }
        kernel.emit(id, json!({"type": "status", "phase": "stopped", "reason": TEXTS.text("restart_failed"), "error": reply})).await;
        // the start that failed left its own stopped run: the next wait is for that one
        let Some(now) = run_of(kernel, id).filter(|r| r.stopped()) else {
            return;
        };
        last = now;
        ran = Duration::ZERO;
    }
}

/// instance id → its running program, kept on the kernel ([`Kernel::extension`]): two
/// kernels in one process never see each other's programs.
fn runs(kernel: &Kernel) -> Arc<Mutex<HashMap<String, Arc<Run>>>> {
    kernel.extension::<Mutex<HashMap<String, Arc<Run>>>>("py_agent.runs")
}

/// instance id → the refusal its last `start` returned (cleared by a start that succeeds).
fn start_errors(kernel: &Kernel) -> Arc<Mutex<HashMap<String, Value>>> {
    kernel.extension::<Mutex<HashMap<String, Value>>>("py_agent.start_errors")
}

/// The refusal of `id`'s last start is no more.
fn forget_refusal(kernel: &Kernel, id: &AgentId) {
    start_errors(kernel)
        .lock()
        .expect("start errors")
        .remove(id.as_str());
}

fn run_of(kernel: &Kernel, id: &AgentId) -> Option<Arc<Run>> {
    runs(kernel)
        .lock()
        .expect("py_agent runs")
        .get(id.as_str())
        .cloned()
}

/// The record of agent `id` as it stands (empty when the agent is gone).
fn record_of(kernel: &Kernel, id: &AgentId) -> Map<String, Value> {
    kernel
        .resolve_target(id.as_str())
        .map(|a| a.record().meta)
        .unwrap_or_default()
}

// ─── the calls this agent makes ─────────────────────────────────────

/// Call `target` as the running agent and take its settle: what the call answered, a
/// launch's refusal included. Awaited only from the agent's own tasks.
pub(crate) async fn ask(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Outcome {
    let (tx, rx) = oneshot::channel();
    kernel
        .call_then(
            Item::new(AgentId::from(target), payload),
            move |out| async move {
                let _ = tx.send(out);
            },
        )
        .await;
    rx.await.unwrap_or_else(|_| {
        Outcome::new(
            None,
            Status::Errored,
            refusal(
                TRANSPORT_CLOSED,
                TEXTS.render("unsettled", &[("target", target)]),
            ),
        )
    })
}

/// Call `target` as the running agent and go on at once: nothing waits for the answer.
async fn tell(kernel: &Arc<Kernel>, target: &str, payload: Value) {
    let _ = kernel
        .call(Item::new(AgentId::from(target), payload), |_| async {})
        .await;
}

/// The refusal a bridge answered `verb` with, as this agent's own: it names the bridge
/// and the verb, and keeps the bridge's reason and hint.
pub(crate) fn bridge_refused(id: &AgentId, bridge: &str, verb: &str, answer: &Value) -> Value {
    let error = fantastic_kernel::error_text(answer).unwrap_or_else(|| answer.to_string());
    let text = TEXTS.render(
        "bridge_refused",
        &[
            ("name", id.as_str()),
            ("bridge", bridge),
            ("verb", verb),
            ("error", &error),
        ],
    );
    let code = answer
        .get("reason")
        .and_then(Value::as_str)
        .filter(|r| fantastic_kernel::refusal::CODES.contains(r))
        .unwrap_or(TRANSPORT_ERROR);
    match answer.get("hint").and_then(Value::as_str) {
        Some(hint) => refusal_hint(code, text, hint),
        None => refusal(code, text),
    }
}

// ─── the program's life ─────────────────────────────────────────────

/// A new run for `id`, unless its program runs already: the look and the new run are one
/// step, so there is one run at a time.
fn claim(kernel: &Kernel, id: &AgentId) -> Option<Arc<Run>> {
    let map = runs(kernel);
    let mut map = map.lock().expect("py_agent runs");
    if map.get(id.as_str()).is_some_and(|r| !r.stopped()) {
        return None;
    }
    let run = Arc::new(Run::new());
    map.insert(id.as_str().to_string(), Arc::clone(&run));
    Some(run)
}

/// Start the instance's program (idempotent while it runs): a starter's files first, then
/// the program as a job of its exec agent. A refusal is kept as the agent's last start
/// error — a call answers with it — until a start succeeds.
pub(crate) async fn start(
    id: &AgentId,
    kernel: &Arc<Kernel>,
    cache: &Arc<redraw::Renderers>,
) -> Value {
    match claim(kernel, id) {
        Some(run) => go(id, kernel, &run, cache).await,
        None => Value::Null,
    }
}

/// The start as the agent's own task, unless its program runs already. The run is there when
/// this returns: a call that comes next waits for it.
fn begin(id: &AgentId, kernel: &Arc<Kernel>, cache: &Arc<redraw::Renderers>) {
    let Some(run) = claim(kernel, id) else {
        return;
    };
    let (k, me, cache) = (Arc::clone(kernel), id.clone(), Arc::clone(cache));
    let this = Arc::clone(&run);
    let task = kernel.spawn_task(id, "boot", async move {
        go(&me, &k, &this, &cache).await;
    });
    // a start that is cancelled stops the run: a call would wait for it for ever
    run.task_ids.lock().expect("task ids").insert(task.0);
}

/// [`launch`] the claimed `run`, and keep what it answered.
async fn go(
    id: &AgentId,
    kernel: &Arc<Kernel>,
    run: &Arc<Run>,
    cache: &Arc<redraw::Renderers>,
) -> Value {
    redraw::follow(id, kernel, cache);
    match launch(id, kernel, run, cache).await {
        Ok(()) => {
            forget_refusal(kernel, id);
            Value::Null
        }
        Err(refused) => {
            // kept before the run stops: a call that waited for this start answers with it
            start_errors(kernel)
                .lock()
                .expect("start errors")
                .insert(id.as_str().to_string(), refused.clone());
            // said in its reflect too, with the way out
            let mut why =
                fantastic_kernel::error_text(&refused).unwrap_or_else(|| refused.to_string());
            if let Some(hint) = refused.get("hint").and_then(Value::as_str) {
                why = format!("{why}. {hint}");
            }
            stop_run(run, why);
            refused
        }
    }
}

/// The steps of a start, in order: a starter's files and settings, the watch of the exec
/// agent, the program's `start` there. `Err` is the refusal the start answers.
async fn launch(
    id: &AgentId,
    kernel: &Arc<Kernel>,
    run: &Arc<Run>,
    cache: &Arc<redraw::Renderers>,
) -> Result<(), Value> {
    // a boot the kernel stopped (a delete, a shutdown) starts nothing
    if run.stopped() {
        return Ok(());
    }
    let mut record = record_of(kernel, id);
    if record.contains_key("starter") && !record.contains_key("command") {
        helpers_there(kernel, id, &record)?;
        starter::seed(id, kernel, &record).await?;
        record = record_of(kernel, id);
    }
    let spec =
        Spec::of(&record).map_err(|e| refusal(MISSING_ARG, format!("{}: {e}", id.as_str())))?;
    helpers_there(kernel, id, &record)?;
    take_exec(kernel, id, run, &spec.exec)?;
    may_run(kernel, id, &record, &spec).await?;
    let exec = AgentId::from(spec.exec.as_str());
    // THE READER REGISTERS FIRST, and the watch is there before the program starts: its
    // `hello`, its events and the job's end all come on the exec agent's inbox
    let proxy = AgentId::from(format!("_py_{}", kernel.mint_id()).as_str());
    let rx = kernel.ensure_inbox(&proxy);
    if let Some(denied) = kernel.watch(&exec, proxy.clone()).await {
        kernel.remove_inbox(&proxy);
        return Err(bridge_refused(id, &spec.exec, "watch", &denied));
    }
    let gone = Gone::of(kernel, &exec);
    let declared: HashSet<String> = spec.verbs.keys().cloned().collect();
    let task = kernel.spawn_task(
        id,
        "program",
        relay(
            Arc::clone(kernel),
            id.clone(),
            Arc::clone(run),
            rx,
            proxy,
            gone,
            declared,
            Arc::clone(cache),
        ),
    );
    run.task_ids.lock().expect("task ids").insert(task.0);
    run.job.send_replace(Job::Asked);
    // a delete that came during the steps above saw no start on its way and did not wait for one: nothing starts
    if run.stopped() {
        run.job.send_replace(Job::Refused);
        return Ok(());
    }
    let (tx, rx) = oneshot::channel();
    let (k, r, to) = (Arc::clone(kernel), Arc::clone(run), spec.exec.clone());
    kernel
        .call_then(
            Item::new(
                exec,
                json!({"type": "start", "command": spec.argv[0], "args": &spec.argv[1..]}),
            ),
            move |out| async move {
                let job = out.result.get("job_id").and_then(Value::as_i64);
                // the job is told first, then the phase read; a stop sets the phase first,
                // then reads the job ([`halt`]): one of the two sees the other
                r.job.send_replace(job.map_or(Job::Refused, Job::Is));
                if let (Some(job), true) = (job, r.stopped()) {
                    tell(&k, &to, json!({"type": "stop", "job_id": job})).await;
                }
                let _ = tx.send(out.result);
            },
        )
        .await;
    let started = rx.await.unwrap_or(Value::Null);
    if started.get("job_id").and_then(Value::as_i64).is_none() {
        return Err(bridge_refused(id, &spec.exec, "start", &started));
    }
    Ok(())
}

/// ONE EXEC AGENT RUNS ONE PROGRAM (its declared mail verb and its inbox are one each):
/// `run` takes `exec`, unless the program of another agent runs there. The look and the
/// taking are one step, so of two starts at once one is refused.
fn take_exec(kernel: &Kernel, id: &AgentId, run: &Run, exec: &str) -> Result<(), Value> {
    let map = runs(kernel);
    let map = map.lock().expect("py_agent runs");
    let other = map
        .iter()
        .find(|(name, r)| name.as_str() != id.as_str() && !r.stopped() && r.exec() == exec);
    if let Some((other, _)) = other {
        let of = [("name", id.as_str()), ("exec", exec), ("other", other)];
        return Err(refusal(BAD_ARG, TEXTS.render("exec_taken", &of)));
    }
    *run.exec.lock().expect("exec") = exec.to_string();
    Ok(())
}

/// What this agent calls on its exec agent beside `start`: without one of them its program
/// could not be called, stopped, or known to have ended.
const EXEC_VERBS: [&str; 5] = ["watch", "stop", "status", "tail", MAIL_VERB];
/// What this agent calls on its file agent to draw its renderer.
const RENDERER_VERBS: [&str; 4] = ["read_stream", "watch", "watch_path", "unwatch_path"];

/// THE TWO AGENTS IT GOES THROUGH ARE MADE AFTER IT, each by a create of its own: until both are
/// there the start is refused, naming the ones that are not and how to make them, and it is
/// tried again when one comes ([`try_again`]).
fn helpers_there(kernel: &Kernel, id: &AgentId, record: &Map<String, Value>) -> Result<(), Value> {
    let (_, exec, files) =
        places(record).map_err(|e| refusal(MISSING_ARG, format!("{}: {e}", id.as_str())))?;
    let (mut names, mut ways) = (Vec::new(), Vec::new());
    for (helper, way) in [(&exec, "make_exec"), (&files, "make_files")] {
        if kernel.resolve_target(helper).is_none() {
            names.push(helper.as_str());
            ways.push(TEXTS.render(way, &[("name", id.as_str()), ("helper", helper)]));
        }
    }
    if names.is_empty() {
        return Ok(());
    }
    let of = [("name", id.as_str()), ("missing", &names.join(", "))];
    let ways = ways.join("; ");
    Err(refusal_hint(
        UNKNOWN_AGENT,
        TEXTS.render("waits_for", &of),
        TEXTS.render("make_helpers", &[("name", id.as_str()), ("ways", &ways)]),
    ))
}

/// A start refused for an agent that is not there or a line that is not held is tried again, once
/// the one under way has ended: called when the agent, or one of the two it goes through, was
/// made or changed. A program that ran, or runs, is left alone, as is any other refusal.
fn try_again(id: &AgentId, kernel: &Arc<Kernel>, cache: &Arc<redraw::Renderers>) {
    let refused = |k: &Kernel, id: &AgentId| {
        let errors = start_errors(k);
        let errors = errors.lock().expect("start errors");
        let why = errors.get(id.as_str()).map(|e| e["reason"].clone());
        why.is_some_and(|r| r == UNKNOWN_AGENT || r == UNAUTHORIZED)
    };
    let under_way = run_of(kernel, id).filter(|r| *r.phase.borrow() == Phase::Starting);
    if under_way.is_none() {
        if refused(kernel, id) {
            begin(id, kernel, cache);
        }
        return;
    }
    let (k, me, cache) = (Arc::clone(kernel), id.clone(), Arc::clone(cache));
    kernel.spawn_task(id, "boot", async move {
        if let Some(run) = under_way {
            let mut phase = run.phase.subscribe();
            let _ = phase.wait_for(|p| *p != Phase::Starting).await;
        }
        if k.exists(me.as_str()) && refused(&k, &me) {
            begin(&me, &k, &cache);
        }
    });
}

/// Refused when this agent may not call each of `verbs` on `bridge`: it names them.
fn holds_lines(
    kernel: &Kernel,
    id: &AgentId,
    bridge: &AgentId,
    verbs: &[&str],
) -> Result<(), Value> {
    let missing: Vec<&str> = verbs
        .iter()
        .copied()
        .filter(|v| !kernel.may_call(id, v, bridge))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(refusal_hint(
        UNAUTHORIZED,
        TEXTS.render(
            "no_line",
            &[
                ("name", id.as_str()),
                ("bridge", bridge.as_str()),
                ("verbs", &missing.join(", ")),
            ],
        ),
        TEXTS.render("below_needs_none", &[("name", id.as_str())]),
    ))
}

/// BEFORE ANYTHING STARTS: both bridges are there and every line the run needs is held, or
/// the refusal that names what is missing.
async fn may_run(
    kernel: &Arc<Kernel>,
    id: &AgentId,
    record: &Map<String, Value>,
    spec: &Spec,
) -> Result<(), Value> {
    let exec = AgentId::from(spec.exec.as_str());
    let mut on_exec = vec!["start"];
    on_exec.extend(EXEC_VERBS);
    holds_lines(kernel, id, &exec, &on_exec)?;
    // the program answers as its exec agent: with no `result` line there, no call of this
    // agent would ever be answered
    if !kernel.may_call(&exec, "result", id) {
        let of = [("name", id.as_str()), ("exec", exec.as_str())];
        return Err(refusal(UNAUTHORIZED, TEXTS.render("no_result_line", &of)));
    }
    let (folder, _, files) =
        places(record).map_err(|e| refusal(MISSING_ARG, format!("{}: {e}", id.as_str())))?;
    let listed = ask(kernel, &files, json!({"type": "list", "path": folder}))
        .await
        .result;
    if fantastic_kernel::is_refused(&listed) {
        return Err(bridge_refused(id, &files, "list", &listed));
    }
    if text_of(record, "renderer").is_some() {
        holds_lines(kernel, id, &AgentId::from(files.as_str()), &RENDERER_VERBS)?;
    }
    Ok(())
}

/// Told when an agent is deleted: what an exec agent emits after that reaches nobody, the
/// end of its job included.
struct Gone {
    kernel: Arc<Kernel>,
    token: SubscriberToken,
    told: watch::Receiver<bool>,
}

impl Gone {
    fn of(kernel: &Arc<Kernel>, id: &AgentId) -> Self {
        let (tx, told) = watch::channel(false);
        let of = id.as_str().to_string();
        let token = kernel.add_lifecycle_subscriber(Arc::new(move |ev: &Value, _| {
            if ev["kind"] == "removed" && ev["agent_id"] == of.as_str() {
                tx.send_replace(true);
            }
        }));
        Self {
            kernel: Arc::clone(kernel),
            token,
            told,
        }
    }
}

impl Drop for Gone {
    fn drop(&mut self) {
        self.kernel.remove_state_subscriber(self.token);
    }
}

/// The run's job id once the exec agent's `start` answered; `None` when the run stopped
/// before it did.
async fn job_of(run: &Run) -> Option<i64> {
    let mut job = run.job.subscribe();
    let mut phase = run.phase.subscribe();
    tokio::select! {
        j = job.wait_for(|j| matches!(j, Job::Is(_))) => match j.ok().map(|j| *j) {
            Some(Job::Is(id)) => Some(id),
            _ => None,
        },
        _ = phase.wait_for(|p| *p == Phase::Stopped) => None,
    }
}

/// Did the job end, by what its exec agent's `status` answered: its exit code (`None`
/// inside when there is none to tell). A job that still runs, or a refusal that says
/// nothing of the job, is no end; one its exec agent no longer lists has ended.
fn ended(status: &Value) -> Option<Option<i32>> {
    if status.get("reason").and_then(Value::as_str) == Some(NOT_FOUND) {
        return Some(None);
    }
    let job = status.pointer("/jobs/0")?;
    if let Some(code) = job.get("exit_code").and_then(Value::as_i64) {
        return Some(i32::try_from(code).ok());
    }
    let live = matches!(
        job.get("status").and_then(Value::as_str),
        None | Some("running" | "stopping")
    );
    (!live).then_some(None)
}

/// How a run's program ended on its own.
enum End {
    /// Its job ended: the job, and its exit code.
    Exited(i64, Option<i32>),
    /// Its exec agent was deleted, and its job with it.
    ExecGone,
}

/// THE PROGRAM'S SIDE OF A RUN, read off the exec agent's inbox until the run stops or
/// its job ends: the program's `hello` (its verbs must be the record's), what it emits
/// (`{type: "event", payload}`, emitted again on this agent) and the job's `job_done`.
/// Everything else on that inbox (the calls made to the exec agent, its own telemetry)
/// is not the program's. A `job_done` is taken only when the exec agent's `status` says the
/// job ended ([`ended`]). A job that ended on its own, or whose exec agent was deleted,
/// stops the run, settles its calls, and is started again when the record says so
/// ([`respawn`]).
async fn relay(
    kernel: Arc<Kernel>,
    me: AgentId,
    run: Arc<Run>,
    mut rx: fantastic_kernel::inbox::InboxReceiver,
    proxy: AgentId,
    mut gone: Gone,
    declared: HashSet<String>,
    cache: Arc<redraw::Renderers>,
) {
    let exec = run.exec();
    let mut phase = run.phase.subscribe();
    let exited = loop {
        let item = tokio::select! {
            _ = phase.wait_for(|p| *p == Phase::Stopped) => break None,
            _ = gone.told.wait_for(|g| *g) => break Some(End::ExecGone),
            item = rx.recv() => item,
        };
        let Some(item) = item else { break None };
        match item.payload.get("type").and_then(Value::as_str) {
            Some("job_done") => {
                let Some(job) = job_of(&run).await else {
                    break None;
                };
                if item.payload.get("job_id").and_then(Value::as_i64) != Some(job) {
                    continue;
                }
                // THE EXEC AGENT SAYS WHETHER THE JOB ENDED: a watcher is also shown the
                // calls made to the agent it watches, so a `job_done` here may be a call
                // someone made to the exec agent, not its own word.
                let said = ask(&kernel, &exec, json!({"type": "status", "job_id": job})).await;
                let Some(code) = ended(&said.result) else {
                    continue;
                };
                break Some(End::Exited(job, code));
            }
            Some("hello") if *run.phase.borrow() == Phase::Starting => {
                if let Err(why) = hello(&me, &declared, &item.payload) {
                    halt(&kernel, &run, why).await;
                    break None;
                }
                run.phase.send_replace(Phase::Running);
                kernel
                    .emit(&me, json!({"type": "status", "phase": "running"}))
                    .await;
            }
            Some("event") => {
                let Some(inner) = item.payload.get("payload").filter(|p| p.is_object()) else {
                    continue;
                };
                // a payload holding bytes is emitted WHOLE: the body at its path
                let out = match item.body.clone().and_then(|b| b.under("payload")) {
                    Some(b) => fantastic_kernel::inbox::InboxItem::binary(inner.clone(), b),
                    None => fantastic_kernel::inbox::InboxItem::text(inner.clone()),
                };
                kernel.emit_item(&me, out).await;
            }
            _ => {}
        }
    };
    kernel.unwatch(&AgentId::from(exec.as_str()), &proxy).await;
    kernel.remove_inbox(&proxy);
    drop(gone);
    let (job, code, why) = match exited {
        None => return,
        Some(End::Exited(job, code)) => {
            let shown = code.map_or_else(|| "None".to_string(), |c| c.to_string());
            let of = [("id", me.as_str()), ("code", shown.as_str())];
            (Some(job), code, TEXTS.render("exited", &of))
        }
        Some(End::ExecGone) => {
            let of = [("id", me.as_str()), ("exec", exec.as_str())];
            (None, None, TEXTS.render("exec_gone", &of))
        }
    };
    *run.code.lock().expect("code") = code;
    if !stop_run(&run, why) {
        return;
    }
    kernel
        .emit(
            &me,
            json!({"type": "status", "phase": "stopped", "reason": "exited", "code": code}),
        )
        .await;
    if let Some(job) = job {
        keep_stderr(&kernel, &run, &exec, job).await;
    }
    respawn(&kernel, &me, &run, &cache).await;
}

/// Why the program died: the end of what it wrote to stderr, as its exec agent kept it.
async fn keep_stderr(kernel: &Arc<Kernel>, run: &Run, exec: &str, job: i64) {
    let tail = ask(
        kernel,
        exec,
        json!({"type": "tail", "job_id": job, "lines": STDERR_LINES, "stream": "stderr"}),
    )
    .await
    .result;
    let mut text = String::new();
    for l in tail
        .get("lines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(line) = l.get("line").and_then(Value::as_str) {
            text.push_str(line);
            text.push('\n');
        }
    }
    let extra = text.chars().count().saturating_sub(STDERR_TAIL);
    if extra > 0 {
        text = text.chars().skip(extra).collect();
    }
    if !text.is_empty() {
        run.stderr.send_replace(text);
    }
}

/// The program's `hello`: the verbs it serves must be the record's. `Err` is the text the
/// run stops with.
fn hello(me: &AgentId, declared: &HashSet<String>, m: &Value) -> Result<(), String> {
    let served = m.get("verbs").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>()
    });
    let ok = served.as_ref().is_some_and(|s| {
        s.len() == m["verbs"].as_array().map_or(0, Vec::len)
            && s.iter().cloned().collect::<HashSet<_>>() == *declared
    });
    if ok {
        return Ok(());
    }
    let got = match &served {
        Some(s) => {
            let mut s = s.clone();
            s.sort();
            py_repr_value(&json!(s))
        }
        None => py_repr_value(m.get("verbs").unwrap_or(&Value::Null)),
    };
    let mut want: Vec<&String> = declared.iter().collect();
    want.sort();
    Err(TEXTS.render(
        "serves_mismatch",
        &[
            ("name", me.as_str()),
            ("got", &got.to_string()),
            ("declared", &py_repr_value(&json!(want))),
        ],
    ))
}

/// The run is over: every in-flight call settles with `why`, the waiters wake. Returns
/// whether it was still running (a run stops once).
fn stop_run(run: &Run, why: String) -> bool {
    // The phase is set and the waiting calls answered under the table's lock: a call
    // enters the table under it too ([`enter`]), so none starts to wait after this.
    let mut pending = run.pending.lock().expect("pending");
    if run.stopped() {
        return false;
    }
    *run.error.lock().expect("error") = Some(why.clone());
    run.phase.send_replace(Phase::Stopped);
    for (_, tx) in pending.drain() {
        let _ = tx.send(refusal(TRANSPORT_CLOSED, why.clone()));
    }
    true
}

/// [`stop_run`], and the program's job stopped through its exec agent (a job whose
/// `start` has not answered yet is stopped when it does, [`launch`]).
async fn halt(kernel: &Arc<Kernel>, run: &Run, why: String) {
    if !stop_run(run, why) {
        return;
    }
    let job = *run.job.borrow();
    if let Job::Is(job) = job {
        tell(kernel, &run.exec(), json!({"type": "stop", "job_id": job})).await;
    }
}

async fn halt_by_id(kernel: &Arc<Kernel>, id: &AgentId, why: String) {
    if let Some(r) = run_of(kernel, id) {
        halt(kernel, &r, why).await;
    }
}

/// Enter a call into the run's table of waiting calls: its rid and where its answer
/// comes. `Err` is the answer of a run that stopped. The phase is read and the call
/// entered under one lock: [`stop_run`] answers what waits once, so a call entered after
/// it would never be answered.
fn enter(id: &AgentId, run: &Run) -> Result<(String, oneshot::Receiver<Value>), Value> {
    let rid = (run.rid.fetch_add(1, Ordering::SeqCst) + 1).to_string();
    let (tx, rx) = oneshot::channel();
    let mut pending = run.pending.lock().expect("pending");
    if *run.phase.borrow() != Phase::Running {
        drop(pending);
        let why = run
            .error
            .lock()
            .expect("error")
            .clone()
            .unwrap_or_else(|| TEXTS.render("stopped", &[("id", id.as_str())]));
        return Err(refusal(TRANSPORT_CLOSED, why));
    }
    pending.insert(rid.clone(), tx);
    Ok((rid, rx))
}

impl PyAgentBundle {
    fn instance_reflect(&self, kernel: &Arc<Kernel>, id: &AgentId) -> Value {
        let run = run_of(kernel, id);
        let folder = text_of(&record_of(kernel, id), "folder")
            .unwrap_or_default()
            .to_string();
        let mut out = json!({
            "id": id.as_str(),
            "folder": folder,
            "program": run.as_ref().map_or(TEXTS.text("not_started"), |r| r.phase.borrow().as_str()),
            "security": security(),
        });
        if let Some(r) = &run {
            if let Some(c) = *r.code.lock().expect("code") {
                out["exit_code"] = json!(c);
            }
            if let Some(e) = r.error.lock().expect("error").clone() {
                out["program_error"] = json!(e);
            }
            let tail = r.stderr.borrow().clone();
            if !tail.is_empty() {
                out["stderr_tail"] = json!(tail);
            }
        }
        out
    }

    /// `boot`: what the record alone refuses is the answer; else the start goes on as the
    /// agent's own task (its calls to the two bridges are not waited for here), and a call
    /// made meanwhile waits for it.
    fn boot(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Value {
        redraw::follow(id, kernel, &self.renderers);
        if let Some(refused) = settings(id, &record_of(kernel, id)) {
            start_errors(kernel)
                .lock()
                .expect("start errors")
                .insert(id.as_str().to_string(), refused.clone());
            return refused;
        }
        begin(id, kernel, &self.renderers);
        Value::Null
    }

    /// One call of the program: sent as mail to its exec agent, answered by the program's
    /// `result`.
    async fn call(&self, id: &AgentId, kernel: &Arc<Kernel>, payload: Value) -> Value {
        let run = run_of(kernel, id);
        let Some(run) = run.filter(|r| !r.stopped()) else {
            if let Some(refused) = start_errors(kernel)
                .lock()
                .expect("start errors")
                .get(id.as_str())
                .cloned()
            {
                return refused;
            }
            let why = run_of(kernel, id)
                .and_then(|r| r.error.lock().expect("error").clone())
                .unwrap_or_else(|| TEXTS.render("not_running", &[("id", id.as_str())]));
            let restarts = kernel.resolve_target(id.as_str()).is_some_and(|a| {
                a.record().meta.get("restart").and_then(Value::as_bool) == Some(true)
            });
            let hint = TEXTS.text(if restarts {
                "restart_hint"
            } else {
                "no_respawn_hint"
            });
            return refusal_hint(TRANSPORT_CLOSED, why, hint);
        };
        let mut rx = run.phase.subscribe();
        let _ = rx.wait_for(|p| *p != Phase::Starting).await;
        let (rid, answer) = match enter(id, &run) {
            Ok(entered) => entered,
            Err(stopped) => {
                // a start that failed while this call waited for it: its refusal
                let refused = start_errors(kernel)
                    .lock()
                    .expect("start errors")
                    .get(id.as_str())
                    .cloned();
                return refused.unwrap_or(stopped);
            }
        };
        let exec = run.exec();
        let mail =
            json!({"type": MAIL_VERB, "rid": rid, "payload": payload, "reply_to": id.as_str()});
        // mail the exec agent refuses is the call's answer; taken, the program's `result` is
        let (me, r, bridge) = (id.clone(), Arc::clone(&run), exec.clone());
        kernel
            .call_then(
                Item::new(AgentId::from(exec.as_str()), mail),
                move |out| async move {
                    if !fantastic_kernel::is_refused(&out.result) {
                        return;
                    }
                    let waiting = r.pending.lock().expect("pending").remove(&rid);
                    if let Some(tx) = waiting {
                        let _ = tx.send(bridge_refused(&me, &bridge, MAIL_VERB, &out.result));
                    }
                },
            )
            .await;
        match answer.await {
            Ok(v) => v,
            Err(_) => refusal(
                TRANSPORT_CLOSED,
                TEXTS.render("stopped", &[("id", id.as_str())]),
            ),
        }
    }

    /// `result {rid, result}`: the program's answer to the call `rid`, taken only from the
    /// exec agent that runs it (with no program running, the one the record names). An
    /// answer no call waits for (it timed out, the run stopped) is dropped.
    fn result(&self, id: &AgentId, kernel: &Arc<Kernel>, a: verbs::Answer) -> Value {
        let run = run_of(kernel, id).filter(|r| !r.stopped());
        let record = record_of(kernel, id);
        let named = || text_of(&record, "exec_bridge_id").unwrap_or_default();
        let exec = run.as_ref().map(|r| r.exec()).filter(|e| !e.is_empty());
        let exec = exec.unwrap_or_else(|| named().to_string());
        let from = fantastic_kernel::current_origin();
        if exec.is_empty() || from.as_ref().map(AgentId::as_str) != Some(exec.as_str()) {
            return refusal(
                UNAUTHORIZED,
                TEXTS.render("result_sender", &[("name", id.as_str()), ("exec", &exec)]),
            );
        }
        let waiting = run.and_then(|r| r.pending.lock().expect("pending").remove(&a.rid));
        if let Some(tx) = waiting {
            let _ = tx.send(a.result);
        }
        Value::Null
    }
}

#[async_trait]
impl Handler for PyAgentBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        NAME
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [Verb] {
        verbs::VERBS
    }

    /// The program's verbs, as the agent's record names them (its starter's, until the first
    /// boot has written them there): each with its doc and its declared argument schema.
    fn dynamic_verbs(
        &self,
        agent: &fantastic_kernel::Agent,
        _kernel: &fantastic_kernel::Kernel,
    ) -> Vec<DynVerb> {
        let record = agent.record().meta;
        let to_come = starter::verbs_to_come(&record);
        let verbs = to_come.as_ref().or_else(|| record.get("verbs"));
        let Some(verbs) = verbs.and_then(Value::as_object) else {
            return Vec::new();
        };
        verbs
            .iter()
            .filter(|(_, decl)| verb_decl(decl))
            .map(|(name, decl)| {
                DynVerb::new(
                    name,
                    decl["doc"].as_str().expect("verb_decl checked the doc"),
                    decl["schema"]
                        .as_object()
                        .expect("verb_decl checked the schema"),
                )
            })
            .collect()
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// Refuse a record whose program settings do not hold (see [`Spec::of`]): the
    /// state the write will produce is judged, patch laid over the current record.
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        record: &Map<String, Value>,
    ) -> Option<String> {
        let mut next = record.clone();
        next.extend(meta.iter().map(|(k, v)| (k.clone(), v.clone())));
        // a starter writes its files only where no program is named yet
        let born = next.contains_key("starter") && !record.contains_key("starter");
        if born && next.contains_key("command") {
            return Some(TEXTS.text("starter_command").to_string());
        }
        // born from a starter: its program settings come at its first boot
        if next.contains_key("starter") && !next.contains_key("command") {
            return starter::check(&next).err();
        }
        Spec::of(&next).err()
    }

    /// The file the record's `renderer` names inside its `folder`, as the file agent
    /// answered it at the agent's boot and at each change since ([`redraw`]); none when
    /// the field is absent, leaves the folder, or the file is missing or not read yet.
    fn renderer(&self, record: &Map<String, Value>) -> Option<String> {
        self.renderers.get(&redraw::Target::of(record)?.key())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let reply = match call {
            verbs::Call::Reflect(_) => self.instance_reflect(kernel, agent_id),
            verbs::Call::Boot(_) => self.boot(agent_id, kernel),
            verbs::Call::Shutdown(a) => {
                let why = format!("{}: {}", agent_id.as_str(), a.reason);
                halt_by_id(kernel, agent_id, why).await;
                Value::Null
            }
            verbs::Call::Answer(a) => self.result(agent_id, kernel, a),
            // one of the program's verbs: forwarded as the call it was
            verbs::Call::Dynamic(c) => {
                let mut payload = Map::new();
                payload.insert("type".to_string(), json!(c.name));
                if let Value::Object(args) = c.args {
                    payload.extend(args);
                }
                self.call(agent_id, kernel, Value::Object(payload)).await
            }
        };
        if reply.is_null() {
            return Ok(None);
        }
        Ok(Some(reply))
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        while let Some(run) = run_of(kernel, agent_id) {
            // a refused start is tried again once the one under way ends ([`try_again`]): not now
            forget_refusal(kernel, agent_id);
            halt(kernel, &run, format!("{}: deleted", agent_id.as_str())).await;
            // a job whose `start` is still on the way is stopped before this agent is gone:
            // nobody would stop it after that
            let mut job = run.job.subscribe();
            if *job.borrow() == Job::Asked {
                let job = job.wait_for(|j| *j != Job::Asked).await.map(|j| *j);
                if let Ok(Job::Is(job)) = job {
                    tell(kernel, &run.exec(), json!({"type": "stop", "job_id": job})).await;
                }
            }
            // an agent created again under this id starts with no run and no backoff; a start
            // tried again all the same took this run's place, and is stopped as this one was
            let map = runs(kernel);
            let mut map = map.lock().expect("py_agent runs");
            if map
                .get(agent_id.as_str())
                .is_some_and(|r| Arc::ptr_eq(r, &run))
            {
                map.remove(agent_id.as_str());
            }
        }
        redraw::forget(agent_id, kernel);
        quick_exits(kernel)
            .lock()
            .expect("quick exits")
            .remove(agent_id.as_str());
        forget_refusal(kernel, agent_id);
        Ok(())
    }

    /// The kernel stops: the calls in flight are answered. The program's job ends with its
    /// exec agent, whose own stop kills every job it runs.
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        if let Some(r) = run_of(kernel, agent_id) {
            stop_run(
                &r,
                TEXTS.render("kernel_stopped", &[("id", agent_id.as_str())]),
            );
        }
        Ok(())
    }

    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        // the program's own task cancelled: the job goes too
        if let Some(r) = run_of(kernel, agent_id) {
            if r.task_ids.lock().expect("task ids").contains(&task_id.0) {
                halt(kernel, &r, format!("{}: cancelled", agent_id.as_str())).await;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// The descriptions of this crate's verb and record schemas, by key (#760).
/// The model-visible text this crate builds (#760), by key.
pub(crate) static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/texts.txt"));

pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
