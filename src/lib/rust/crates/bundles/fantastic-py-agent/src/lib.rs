//! py_agent — a program run as an agent.
//!
//! An agent is created straight with `create_agent handler_module=py_agent.tools`;
//! its own record names its program (`command`, `args`, run with cwd = `folder`) and
//! its verbs (`verbs`: verb → {doc, schema}, the one truth `docs` and `reflect`
//! read). The kernel starts the program when the agent boots and kills it when the
//! agent is deleted or the kernel stops; callers reach it only through verbs —
//! there are no process verbs.
//!
//! THE WIRE is the exec_bridge connector channel — the one relay
//! ([`fantastic_exec::relay::serve`]) with two more ops: child → kernel
//! `{op:"hello", verbs}` first (must equal the record's `verbs`), kernel → child
//! `{op:"call", rid, payload}`, child → kernel `{op:"result", rid, result}`.
//! Nothing respawns, unless the record says `restart: true`: a program that exits on its
//! own is then started again after a backoff ([`respawn`]). SECURITY: the program runs with the user's OS rights; the
//! command is one word, never a shell line.
//!
//! THE WEB SIDE: the record's `renderer` names an ES module in `folder`
//! ([`Handler::renderer`]); the renderer's `agent.call(payload)` is a call of one of
//! the program's own verbs, forwarded as any call is.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use fantastic_bundle::{py_repr_value, quote_str};
use fantastic_exec::relay::{serve, Extra};
use fantastic_exec::spawn::{kill_session, spawn_job, NoPath};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal::{
    refusal, refusal_hint, with, MISSING_ARG, TRANSPORT_CLOSED, TRANSPORT_ERROR,
};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use fantastic_kernel::{DynVerb, Verb};
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot, watch, Notify};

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
/// Chars of one program output line written to the kernel's log; the rest is cut.
pub const LOG_LINE: usize = 2000;

/// One line the program printed (stdout or stderr), into the kernel's own log:
/// `  [py_agent <id>] <line>`, cut at [`LOG_LINE`] chars.
fn log_line(id: &str, line: &str) {
    use std::io::Write;
    // a closed or failing stderr loses the line, never the drain
    let _ = writeln!(std::io::stderr(), "{}", log_text(id, line));
}

/// Read `pipe` to its end, handing `line` each line (lossy UTF-8, no newline) with at
/// most [`LOG_LINE`] chars' worth of bytes kept: the rest of a longer line is read and
/// dropped, so neither a line with no newline nor bytes that are not UTF-8 grow memory
/// or stop the drain (an undrained pipe blocks the program once it fills).
async fn drain_lines<R: tokio::io::AsyncRead + Unpin>(mut pipe: R, mut line: impl FnMut(&str)) {
    use tokio::io::AsyncReadExt;
    let cap = LOG_LINE * 4;
    let mut buf = vec![0u8; 65536];
    let mut cur: Vec<u8> = Vec::new();
    loop {
        let n = match pipe.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for &b in &buf[..n] {
            if b == b'\n' {
                line(&String::from_utf8_lossy(&cur));
                cur.clear();
            } else if cur.len() < cap {
                cur.push(b);
            }
        }
    }
    if !cur.is_empty() {
        line(&String::from_utf8_lossy(&cur));
    }
}

fn log_text(id: &str, line: &str) -> String {
    let cut: String = line.chars().take(LOG_LINE).collect();
    format!("  [py_agent {id}] {cut}")
}
/// Is `verb` one the kernel or py_agent answers (a record cannot declare it)? The
/// declared lists say, not a second copy.
fn reserved(verb: &str) -> bool {
    [verbs::VERBS, fantastic_kernel::declared::common::VERBS]
        .iter()
        .any(|list| list.iter().any(|v| v.name == verb))
}

/// The `py_agent` bundle: one agent runs one program.
pub struct PyAgentBundle;

// ─── the record's settings ──────────────────────────────────────────

/// A verb as the record declares it: `{doc: <text>, schema: <object>}`.
fn verb_decl(v: &Value) -> bool {
    v.get("doc").is_some_and(Value::is_string)
        && v.get("schema").is_some_and(Value::is_object)
        && v.as_object().is_some_and(|m| m.len() == 2)
}

/// The program's settings as an agent's own record states them.
struct Spec {
    argv: Vec<String>,
    folder: PathBuf,
    verbs: Map<String, Value>,
}

impl Spec {
    /// Read the settings from `meta`, or the refusal text naming the field.
    fn of(meta: &Map<String, Value>) -> Result<Self, String> {
        let command = meta
            .get("command")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty());
        let Some(command) = command else {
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
        let Some(folder) = meta
            .get("folder")
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
        else {
            return Err(TEXTS.text("folder_required").to_string());
        };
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
        Ok(Self {
            argv,
            folder: PathBuf::from(folder),
            verbs,
        })
    }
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

/// One instance's running program.
struct Run {
    phase: watch::Sender<Phase>,
    error: Mutex<Option<String>>,
    code: Mutex<Option<i32>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    rid: AtomicU64,
    out: mpsc::UnboundedSender<Value>,
    pid: i32,
    stop: Arc<Notify>,
    task_ids: Mutex<HashSet<i64>>,
    /// The last [`STDERR_TAIL`] chars of the program's stderr — said in reflect. Lines
    /// that come after the program exited are kept too (its exit settles at once, with
    /// no wait for them, #1267): the next reflect shows them, and a watcher of the tail
    /// is told each change.
    stderr: watch::Sender<String>,
    /// When the program was started: a run shorter than [`STEADY`] counts toward the backoff.
    started: Instant,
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

/// `start`, boxed as a `Send` future: the restart runs inside a run's own task, which
/// `start` spawns, so the call must not name `start`'s own future type.
fn start_again(
    id: AgentId,
    kernel: Arc<Kernel>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send>> {
    Box::pin(async move { PyAgentBundle.start(&id, &kernel).await })
}

/// THE RESTART of a program that exited on its own, when its record says `restart: true`:
/// wait the backoff (1 s doubling to [`MAX_BACKOFF`] while each run is shorter than
/// [`STEADY`]; a steady run starts it over), say so as a `status` event, then start it
/// again. After each wait it reads the record again and stops if `restart` is no longer
/// true, the agent is gone, or `exited` is no longer its run (it was started, or deleted
/// and created again). A start that fails before a new run exists is tried again after the
/// next backoff; a run that starts has its own exit watcher. Runs in the exited run's own
/// task, so stopping the kernel cancels the wait.
async fn respawn(kernel: &Arc<Kernel>, id: &AgentId, exited: &Arc<Run>) {
    let mut ran = exited.started.elapsed();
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
        let ours = |k: &Arc<Kernel>| run_of(k, id).is_some_and(|r| Arc::ptr_eq(&r, exited));
        if !restarts(kernel) || !ours(kernel) {
            return;
        }
        let reply = start_again(id.clone(), Arc::clone(kernel)).await;
        if reply.is_null() {
            return;
        }
        kernel.emit(id, json!({"type": "status", "phase": "stopped", "reason": TEXTS.text("restart_failed"), "error": reply})).await;
        if !ours(kernel) {
            return;
        }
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

fn run_of(kernel: &Kernel, id: &AgentId) -> Option<Arc<Run>> {
    runs(kernel)
        .lock()
        .expect("py_agent runs")
        .get(id.as_str())
        .cloned()
}

impl PyAgentBundle {
    fn instance_reflect(&self, kernel: &Arc<Kernel>, id: &AgentId) -> Value {
        let run = run_of(kernel, id);
        let folder = kernel
            .resolve_target(id.as_str())
            .and_then(|a| {
                a.record()
                    .meta
                    .get("folder")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();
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

    /// Spawn the instance's program (idempotent while it runs). A refusal is kept as the
    /// agent's last start error — [`PyAgentBundle::call`] answers with it — until a start succeeds.
    pub(crate) async fn start(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Value {
        if let Some(a) = kernel.resolve_target(id.as_str()) {
            redraw::follow(id, kernel, &a.record().meta);
        }
        let reply = self.try_start(id, kernel).await;
        let errors = start_errors(kernel);
        let mut errors = errors.lock().expect("start errors");
        if reply.is_null() {
            errors.remove(id.as_str());
        } else {
            errors.insert(id.as_str().to_string(), reply.clone());
        }
        reply
    }

    async fn try_start(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Value {
        if let Some(r) = run_of(kernel, id) {
            if *r.phase.borrow() != Phase::Stopped {
                return Value::Null;
            }
        }
        let record = kernel
            .resolve_target(id.as_str())
            .map(|a| a.record().meta)
            .unwrap_or_default();
        if record.contains_key("starter") && !record.contains_key("command") {
            return starter::seed(id, kernel, &record).await;
        }
        let spec = match Spec::of(&record) {
            Ok(s) => s,
            Err(e) => return refusal(MISSING_ARG, format!("{}: {e}", id.as_str())),
        };
        let env = fantastic_exec::child_env(&record);
        let cwd = spec.folder.to_string_lossy().to_string();
        let name = id.as_str().to_string();
        let spawned = match spawn_job(&spec.argv, id.as_str(), &env, &cwd) {
            Ok(s) => s,
            Err(e) if e.get_ref().is_some_and(|r| r.is::<NoPath>()) => {
                let mut v = refusal_hint(
                    MISSING_ARG,
                    TEXTS.render(
                        "bare_command",
                        &[
                            ("name", &name.to_string()),
                            ("command", &quote_str(&spec.argv[0])),
                        ],
                    ),
                    TEXTS.text("inherit_env_hint"),
                );
                with(&mut v, "arg", json!("PATH"));
                return v;
            }
            Err(e) => {
                // a missing folder answers as a missing program does: the one that is
                // missing is named
                let culprit = if fantastic_exec::sys::cwd_failed(&e, &cwd) {
                    Path::new(&cwd)
                } else {
                    Path::new(&spec.argv[0])
                };
                return refusal(
                    TRANSPORT_ERROR,
                    TEXTS.render(
                        "spawn_failed",
                        &[
                            ("name", &name.to_string()),
                            (
                                "error",
                                &fantastic_bundle::io_error_str(&e, culprit),
                            ),
                        ],
                    ),
                );
            }
        };
        let fantastic_exec::spawn::Spawned { mut child, ctrl } = spawned;
        let pid = child.id().map_or(-1, |p| p as i32);
        let (rd, wr) = ctrl.into_split();
        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<Value>();
        let (out_tx, out_rx) = mpsc::unbounded_channel::<Value>();
        let (phase, _) = watch::channel(Phase::Starting);
        let stop = Arc::new(Notify::new());
        let run = Arc::new(Run {
            phase,
            error: Mutex::new(None),
            code: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            rid: AtomicU64::new(0),
            out: out_tx,
            pid,
            stop: Arc::clone(&stop),
            task_ids: Mutex::new(HashSet::new()),
            stderr: watch::Sender::new(String::new()),
            started: Instant::now(),
        });
        runs(kernel)
            .lock()
            .expect("py_agent runs")
            .insert(id.as_str().to_string(), Arc::clone(&run));

        let relay_id = TaskId(kernel.mint_id());
        let relay = serve(
            rd,
            wr,
            id.clone(),
            relay_id,
            Arc::clone(kernel),
            stop,
            Some(Extra {
                inbound: in_tx,
                outbound: out_rx,
            }),
            // a py_agent takes no mail: nothing a program declares is delivered
            |_, _, _| false,
        );
        // the ops py_agent adds to the relay: hello, result
        let (k, me, r) = (Arc::clone(kernel), id.clone(), Arc::clone(&run));
        let declared: HashSet<String> = spec.verbs.keys().cloned().collect();
        let ops = async move {
            while let Some(m) = in_rx.recv().await {
                match m.get("op").and_then(Value::as_str) {
                    Some("hello") => {
                        let served = m.get("verbs").and_then(Value::as_array).map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect::<Vec<_>>()
                        });
                        let ok = served.as_ref().is_some_and(|s| {
                            s.len() == m["verbs"].as_array().map_or(0, Vec::len)
                                && s.iter().cloned().collect::<HashSet<_>>() == declared
                        });
                        if !ok {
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
                            stop_run(
                                &me,
                                &r,
                                TEXTS.render(
                                    "serves_mismatch",
                                    &[
                                        ("name", &name.to_string()),
                                        ("got", &got.to_string()),
                                        ("declared", &py_repr_value(&json!(want))),
                                    ],
                                ),
                                false,
                            );
                            continue;
                        }
                        r.phase.send_replace(Phase::Running);
                        k.emit(&me, json!({"type": "status", "phase": "running"}))
                            .await;
                    }
                    Some("result") => {
                        let rid = m
                            .get("rid")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        if let Some(tx) = r.pending.lock().expect("pending").remove(&rid) {
                            let _ = tx.send(m.get("result").cloned().unwrap_or(Value::Null));
                        }
                    }
                    _ => {}
                }
            }
        };
        // stdout/stderr are PIPES: unread, a chatty program blocks once one fills.
        // Each line of either goes to the kernel's own log (stderr), prefixed with the
        // agent id and cut at [`LOG_LINE`] chars, so a program logs by printing.
        // stderr's tail is also kept for reflect (a crash's traceback is the one thing
        // that says why it died).
        let (so, se) = (child.stdout.take(), child.stderr.take());
        let r3 = Arc::clone(&run);
        let (me_out, me_err) = (id.as_str().to_string(), id.as_str().to_string());
        let output = async move {
            let out = async {
                if let Some(o) = so {
                    drain_lines(o, |l| log_line(&me_out, l)).await;
                }
            };
            let err = async {
                if let Some(e) = se {
                    drain_lines(e, |l| {
                        log_line(&me_err, l);
                        r3.stderr.send_modify(|t| {
                            t.push_str(l);
                            t.push('\n');
                            let extra = t.chars().count().saturating_sub(STDERR_TAIL);
                            if extra > 0 {
                                *t = t.chars().skip(extra).collect();
                            }
                        });
                    })
                    .await;
                }
            };
            tokio::join!(out, err);
        };
        let (k2, me2, r2) = (Arc::clone(kernel), id.clone(), Arc::clone(&run));
        let wait = async move {
            let code = child
                .wait()
                .await
                .ok()
                .and_then(fantastic_exec::jobs::exit_code);
            if *r2.phase.borrow() != Phase::Stopped {
                *r2.code.lock().expect("code") = code;
                let shown = code.map_or_else(|| "None".to_string(), |c| c.to_string());
                stop_run(
                    &me2,
                    &r2,
                    TEXTS.render("exited", &[("id", me2.as_str()), ("code", &shown)]),
                    true,
                );
                k2.emit(
                    &me2,
                    json!({"type": "status", "phase": "stopped", "reason": "exited", "code": code}),
                )
                .await;
                respawn(&k2, &me2, &r2).await;
            }
        };
        let tasks = [
            kernel.spawn_task(id, "relay", relay),
            kernel.spawn_task(id, "ops", ops),
            kernel.spawn_task(id, "program", wait),
            kernel.spawn_task(id, "output", output),
        ];
        run.task_ids
            .lock()
            .expect("task ids")
            .extend(tasks.iter().map(|t| t.0));
        Value::Null
    }

    async fn call(&self, id: &AgentId, kernel: &Kernel, payload: &Value) -> Value {
        let run = run_of(kernel, id);
        let Some(run) = run.filter(|r| *r.phase.borrow() != Phase::Stopped) else {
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
        let rid = (run.rid.fetch_add(1, Ordering::SeqCst) + 1).to_string();
        let (tx, rx) = oneshot::channel();
        // The phase is read and the call entered under one lock: `stop_run` answers what
        // waits in `pending` once, after it set `Stopped`, so a call entered after that
        // would never be answered.
        let entered = {
            let mut pending = run.pending.lock().expect("pending");
            let running = *run.phase.borrow() == Phase::Running;
            if running {
                pending.insert(rid.clone(), tx);
            }
            running
        };
        if !entered {
            let why = run
                .error
                .lock()
                .expect("error")
                .clone()
                .unwrap_or_else(|| TEXTS.render("stopped", &[("id", id.as_str())]));
            return refusal(TRANSPORT_CLOSED, why);
        }
        let _ = run
            .out
            .send(json!({"op": "call", "rid": rid, "payload": payload}));
        match rx.await {
            Ok(v) => v,
            Err(_) => refusal(
                TRANSPORT_CLOSED,
                TEXTS.render("stopped", &[("id", id.as_str())]),
            ),
        }
    }
}

/// The text of renderer file `rel` inside `folder`: `rel` is relative and stays in
/// the folder (no `..`, no root, no link out of it); a missing file is `None`.
fn renderer_in(folder: &Path, rel: &str) -> Option<String> {
    let p = Path::new(rel);
    let plain = !rel.is_empty()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if !plain {
        return None;
    }
    let real = folder.join(p).canonicalize().ok()?;
    if !real.starts_with(folder.canonicalize().ok()?) {
        return None;
    }
    std::fs::read_to_string(real).ok()
}

/// Stop the program (kill its session unless it already exited), settle every
/// in-flight call with `why`, release the waiters.
fn stop_run(id: &AgentId, run: &Run, why: String, exited: bool) {
    let _ = id;
    if *run.phase.borrow() == Phase::Stopped {
        return;
    }
    *run.error.lock().expect("error") = Some(why.clone());
    run.phase.send_replace(Phase::Stopped);
    if !exited && run.pid > 0 {
        kill_session(run.pid);
    }
    for (_, tx) in run.pending.lock().expect("pending").drain() {
        let _ = tx.send(refusal(TRANSPORT_CLOSED, why.clone()));
    }
    run.stop.notify_one();
}

fn stop_by_id(kernel: &Kernel, id: &AgentId, why: String) {
    if let Some(r) = run_of(kernel, id) {
        stop_run(id, &r, why, false);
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

    /// The program's verbs, as the agent's record names them: each with its doc and
    /// its declared argument schema.
    fn dynamic_verbs(
        &self,
        agent: &fantastic_kernel::Agent,
        _kernel: &fantastic_kernel::Kernel,
    ) -> Vec<DynVerb> {
        let record = agent.record().meta;
        let Some(verbs) = record.get("verbs").and_then(Value::as_object) else {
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

    /// The file the record's `renderer` names, read from inside the record's
    /// `folder`; none when the field is absent, leaves the folder, or the file is missing.
    fn renderer(&self, record: &Map<String, Value>) -> Option<String> {
        renderer_in(
            Path::new(record.get("folder")?.as_str()?),
            record.get("renderer")?.as_str()?,
        )
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let reply = match call {
            verbs::Call::Reflect(_) => self.instance_reflect(kernel, agent_id),
            verbs::Call::Boot(_) => self.start(agent_id, kernel).await,
            verbs::Call::Shutdown(a) => {
                let why = format!("{}: {}", agent_id.as_str(), a.reason);
                stop_by_id(kernel, agent_id, why);
                Value::Null
            }
            // one of the program's verbs: forwarded as the call it was
            verbs::Call::Dynamic(c) => {
                let mut payload = Map::new();
                payload.insert("type".to_string(), json!(c.name));
                if let Value::Object(args) = c.args {
                    payload.extend(args);
                }
                self.call(agent_id, kernel, &Value::Object(payload)).await
            }
        };
        if reply.is_null() {
            return Ok(None);
        }
        Ok(Some(reply))
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        stop_by_id(kernel, agent_id, format!("{}: deleted", agent_id.as_str()));
        redraw::forget(agent_id, kernel);
        // an agent created again under this id starts with no run and no backoff
        runs(kernel)
            .lock()
            .expect("py_agent runs")
            .remove(agent_id.as_str());
        quick_exits(kernel)
            .lock()
            .expect("quick exits")
            .remove(agent_id.as_str());
        start_errors(kernel)
            .lock()
            .expect("start errors")
            .remove(agent_id.as_str());
        Ok(())
    }

    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        stop_by_id(
            kernel,
            agent_id,
            TEXTS.render("kernel_stopped", &[("id", agent_id.as_str())]),
        );
        Ok(())
    }

    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        // the program's own task (relay / ops / wait) cancelled: the process goes too
        if let Some(r) = run_of(kernel, agent_id) {
            if r.task_ids.lock().expect("task ids").contains(&task_id.0) {
                stop_run(
                    agent_id,
                    &r,
                    format!("{}: cancelled", agent_id.as_str()),
                    false,
                );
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
