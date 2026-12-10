//! py_agent — a program run as an agent.
//! Python `py_agent.tools`, text for text.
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
//! Nothing respawns. SECURITY: the program runs with the user's OS rights; the
//! command is one word, never a shell line.
//!
//! THE WEB SIDE: the record's `renderer` names an ES module in `folder`
//! ([`Handler::renderer`]); the renderer's `agent.call(payload)` arrives as the
//! declared `web_call {payload}` and goes to the program as the call
//! `{type:"web_call", payload}` (the helper's `serve(handlers, web=…)` answers it).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_bundle::{quote_str, py_repr_value};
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
mod starter;
pub mod verbs;

/// What py_agent is for — its one short man text; the verbs are rendered from their
/// declarations (`docs`, `reflect`).
const MAN: &str = "A program run as an agent: the kernel runs the program named by the record's `command` (+ `args`, cwd = `folder`), and the program answers the verbs the record's `verbs` names, over the connector channel. The channel is the fd in env FANTASTIC_CTRL_FD; each frame is [4-byte big-endian length of what follows | kind byte | body], kind T = a UTF-8 JSON object. The program writes {op:\"hello\", verbs:[…]} first (the verbs must equal the record's), then gets {op:\"call\", rid, payload} for each call (payload.type is the verb) and writes {op:\"result\", rid, result} back (a refusal is data). Its renderer's calls arrive as payload {type:\"web_call\", payload:{type, …}}; the record's `renderer` names the renderer file in `folder`.";

/// The handler module an agent is created with.
pub const HANDLER_MODULE: &str = "py_agent.tools";
/// The bundle's name.
pub const NAME: &str = "py_agent";
/// Said in every instance's reflect.
pub const SECURITY: &str = "a py_agent program runs with the user's OS rights — its own \
                            subprocesses, files and network never pass a gate";
/// Chars of the program's stderr kept for its instance's reflect.
pub const STDERR_TAIL: usize = 2000;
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
            return Err(
                "command: required — the program, one word (a path or a name found on PATH), \
                 its arguments in `args`"
                    .to_string(),
            );
        };
        let mut argv = vec![command.to_string()];
        match meta.get("args") {
            None | Some(Value::Null) => {}
            Some(Value::Array(a)) => {
                for v in a {
                    let Some(s) = v.as_str() else {
                        return Err("args: a list of strings".to_string());
                    };
                    argv.push(s.to_string());
                }
            }
            Some(_) => return Err("args: a list of strings".to_string()),
        }
        let Some(folder) = meta
            .get("folder")
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
        else {
            return Err(
                "folder: required — the program's folder (its cwd; the renderer is read from it)"
                    .to_string(),
            );
        };
        // an agent whose record names a renderer is reached through its `web_call`
        // alone: its own verbs may be none (`verbs: {}`)
        let renders = meta
            .get("renderer")
            .and_then(Value::as_str)
            .is_some_and(|r| !r.trim().is_empty());
        let verbs = meta.get("verbs").and_then(Value::as_object).filter(|m| {
            (renders || !m.is_empty()) && m.iter().all(|(k, v)| !k.is_empty() && verb_decl(v))
        });
        let Some(verbs) = verbs.cloned() else {
            return Err(
                "verbs: required — a map of verb → {doc: <text>, schema: <JSON schema \
                 of the call's arguments, an object>}; `{}` only when `renderer` \
                 names a renderer"
                    .to_string(),
            );
        };
        let taken: Vec<&str> = verbs
            .keys()
            .map(String::as_str)
            .filter(|v| reserved(v))
            .collect();
        if !taken.is_empty() {
            return Err(format!(
                "verbs: {} — answered by the kernel; name the program's verbs otherwise",
                taken.join(", ")
            ));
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
    /// The last [`STDERR_TAIL`] chars of the program's stderr — said in reflect.
    stderr: Mutex<String>,
}

/// instance id → its running program, kept on the kernel ([`Kernel::extension`]): two
/// kernels in one process never see each other's programs.
fn runs(kernel: &Kernel) -> Arc<Mutex<HashMap<String, Arc<Run>>>> {
    kernel.extension::<Mutex<HashMap<String, Arc<Run>>>>("py_agent.runs")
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
            .and_then(|a| a.record().meta.get("folder").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        let mut out = json!({
            "id": id.as_str(),
            "folder": folder,
            "program": run.as_ref().map_or("not started", |r| r.phase.borrow().as_str()),
            "security": SECURITY,
        });
        if let Some(r) = &run {
            if let Some(c) = *r.code.lock().expect("code") {
                out["exit_code"] = json!(c);
            }
            if let Some(e) = r.error.lock().expect("error").clone() {
                out["program_error"] = json!(e);
            }
            let tail = r.stderr.lock().expect("stderr").clone();
            if !tail.is_empty() {
                out["stderr_tail"] = json!(tail);
            }
        }
        out
    }

    /// Spawn the instance's program (idempotent while it runs).
    pub(crate) async fn start(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Value {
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
                    format!(
                        "{}: {} is a bare command and the program gets no PATH to find it in \
                         — the kernel's own PATH is not the child's",
                        name,
                        quote_str(&spec.argv[0])
                    ),
                    "the agent's record: inherit_env [PATH] (or an absolute command)",
                );
                with(&mut v, "arg", json!("PATH"));
                return v;
            }
            Err(e) => {
                return refusal(
                    TRANSPORT_ERROR,
                    format!(
                        "{}: spawn failed: {}",
                        name,
                        fantastic_bundle::io_error_str(&e, Path::new(&spec.argv[0]))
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
            stderr: Mutex::new(String::new()),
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
                                format!(
                                    "{name}: the program serves {got} but the record declares {} \
                                     — they must match",
                                    py_repr_value(&json!(want))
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
        // stdout is the program's own; stderr's tail is kept for reflect (a crash's
        // traceback is the one thing that says why it died).
        let (mut so, mut se) = (child.stdout.take(), child.stderr.take());
        let r3 = Arc::clone(&run);
        let output = async move {
            use tokio::io::AsyncReadExt;
            let out = async {
                if let Some(o) = so.as_mut() {
                    let mut buf = vec![0u8; 65536];
                    while matches!(o.read(&mut buf).await, Ok(n) if n > 0) {}
                }
            };
            let err = async {
                if let Some(e) = se.as_mut() {
                    let mut buf = vec![0u8; 65536];
                    while let Ok(n) = e.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        let mut t = r3.stderr.lock().expect("stderr");
                        t.push_str(&String::from_utf8_lossy(&buf[..n]));
                        let extra = t.chars().count().saturating_sub(STDERR_TAIL);
                        if extra > 0 {
                            *t = t.chars().skip(extra).collect();
                        }
                    }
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
                    format!("{}: its program exited (code {shown})", me2.as_str()),
                    true,
                );
                k2.emit(
                    &me2,
                    json!({"type": "status", "phase": "stopped", "reason": "exited", "code": code}),
                )
                .await;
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
            let why = run_of(kernel, id)
                .and_then(|r| r.error.lock().expect("error").clone())
                .unwrap_or_else(|| format!("{}: its program is not running", id.as_str()));
            return refusal_hint(
                TRANSPORT_CLOSED,
                why,
                "nothing respawns: delete the agent and create it again",
            );
        };
        let mut rx = run.phase.subscribe();
        let _ = rx.wait_for(|p| *p != Phase::Starting).await;
        if *run.phase.borrow() != Phase::Running {
            let why = run
                .error
                .lock()
                .expect("error")
                .clone()
                .unwrap_or_else(|| format!("{}: its program stopped", id.as_str()));
            return refusal(TRANSPORT_CLOSED, why);
        }
        let rid = (run.rid.fetch_add(1, Ordering::SeqCst) + 1).to_string();
        let (tx, rx) = oneshot::channel();
        run.pending.lock().expect("pending").insert(rid.clone(), tx);
        let _ = run
            .out
            .send(json!({"op": "call", "rid": rid, "payload": payload}));
        match rx.await {
            Ok(v) => v,
            Err(_) => refusal(
                TRANSPORT_CLOSED,
                format!("{}: its program stopped", id.as_str()),
            ),
        }
    }
}

/// The text of renderer file `rel` inside `folder`: `rel` is relative and stays in
/// the folder (no `..`, no root, no link out of it); a missing file is `None`.
fn renderer_in(folder: &Path, rel: &str) -> Option<String> {
    let p = Path::new(rel);
    let plain = !rel.is_empty()
        && p
            .components()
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
/// in-flight call with `why`, release the waiters. Python `_stop`.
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
    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent, _kernel: &fantastic_kernel::Kernel) -> Vec<DynVerb> {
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
            // the renderer's call: to the program as `{type:"web_call", payload}`
            verbs::Call::WebCall(w) => {
                let mut inner = w.payload.rest;
                inner.insert("type".to_string(), json!(w.payload.r#type));
                self.call(
                    agent_id,
                    kernel,
                    &json!({"type": "web_call", "payload": Value::Object(inner)}),
                )
                .await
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

    async fn on_delete(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        stop_by_id(kernel, agent_id, format!("{}: deleted", agent_id.as_str()));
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
            format!("{}: the kernel stopped", agent_id.as_str()),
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
