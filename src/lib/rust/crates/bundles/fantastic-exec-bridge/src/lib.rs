//! Process edge of the io family — the exec bridge bundle. The machinery it drives
//! (job table, PTY jobs, relay, monitors) is the `fantastic-exec` library.
//!
//! Who may call the bridge is the kernel's `can` lines alone (and the ancestor
//! cap); the bridge itself is bound by a **regex command ALLOWLIST**:
//! `allowed` on the record is a list of regexes, and `start {command, args}`
//! refuses unless the shell-joined line fullmatches one. No per-call override,
//! no default, no PATH fallback — an empty `allowed` runs nothing. A `command` of
//! several words with no `args` is a shell line: it is, and is matched as, `sh -c LINE`.
//!
//! A PTY `start` with no `command` runs the CHILD's own `$SHELL`, read from the
//! environment the record passes down (`inherit_env` / `env`) — autodiscovery,
//! never a default. The record's `shell` (`true` → `$SHELL`, `"login"` →
//! `$SHELL -l`) permits exactly that line without an `allowed` entry.
//!
//! It is a GENERAL-PURPOSE COMMAND runner. A program is a FILE some process (or a `write_stream`) put on disk; running it is `command` +
//! `args`, exactly like anything else — so the job table / output pump / connector
//! relay / fd passing / task-table rows / mail contract are all language-blind.
//!
//! The bridge publishes a WIRE — the inherited `FANTASTIC_CTRL_FD`, framed
//! `[4-byte BE length | kind | rest]` (T = JSON, B = raw bytes) — and nothing else. A program that wants a
//! `kernel` global includes the reference wire client ([`CONNECTOR_SRC`]) in its
//! own source; the bridge prepends nothing. `start` spawns in the BACKGROUND and
//! acks at once with `{job_id, status:"running"}`; the job's exit reaches the starter later as
//! ONE message (`send`, carrying `run`'s settle), streaming `progress` / `job_done`;
//! `boot` is a no-op (nothing auto-restarts — a command is started by a caller,
//! not the record). A verb the running program declared is MAIL for it
//! (`{queued:true}`); jobs are kernel TASKS (`ps`/`cancel`, `on_cancel`
//! SIGKILLs the real process).
//!
//! **NOT a sandbox.** An allowlisted command is a NAMED command, with all of that
//! command's reach — an interpreter it permits still has `open()`, `socket`,
//! `subprocess`. The allowlist buys exactly one property: the OPERATOR chose WHICH
//! commands may run, and a program cannot pick a different one. Anything stronger
//! needs an OS mechanism (`sandbox-exec`, a separate uid, a container) and is
//! DEFERRED.
//!
//! ## Verbs
//!
//! Declared in [`verbs`]; `reflect` and `docs` render them. The program a job runs may
//! declare verbs of its own (`declare_verbs`): mail is a call of one of those, checked
//! by the same entry against the schema the program declared, and acknowledged
//! `{queued:true}` while a job is live. There is no other mail.

#![deny(missing_docs)]

use async_trait::async_trait;
use fantastic_bundle::{io_error_str, py_repr_value, quote_str};
use fantastic_exec::{child_env, jobs, monitor, no_such_job, pty, relay, spawn, sys, tail, JobRef};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal::{
    bad, refusal, refusal_hint, with, BAD_ARG, MISSING_ARG, TRANSPORT_ERROR, UNAUTHORIZED,
    UNHANDLED,
};
use fantastic_kernel::{body_at, AgentId, Blob, Kernel, TaskId};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// The child-side connector (`connector.py` beside this file).
///
/// It is pure-stdlib Python (`os, json, socket, struct, threading, queue, sys`) with
/// no other dependency. A program that wants a `kernel` global
/// INCLUDES this text in its own source (it is a library the program bundles, not
/// something the bridge prepends). That makes the wire identical by construction rather
/// than by discipline: `[4-byte BE length | kind | rest]` (T = JSON, B = the io_bridge
/// binary frame for raw bytes), with `FANTASTIC_CTRL_FD` /
/// `FANTASTIC_SELF_ID` in the child env.
pub const CONNECTOR_SRC: &str = include_str!("connector.py");

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "exec_bridge.tools";

// ── the command gate: a REGEX allowlist ──

/// This leg's `allowed` — regexes a command line must fullmatch to run. Empty ⇒ the
/// leg runs nothing (a legal state: wired but given nothing to run, refusing loudly).
pub fn allowed_patterns(meta: &Map<String, Value>) -> Vec<String> {
    meta.get("allowed")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Compile one `allowed` pattern in a backtracking dialect.
///
/// `fancy-regex`, not `regex`: a backtracking engine is what the operator's
/// allowlist may legitimately use `(?P<name>…)`, `(?P=name)`, a backreference or
/// lookaround — every one of which `regex` rejects at compile time, turning a
/// working policy into a leg that permits nothing.
fn compile_pattern(pat: &str) -> Result<fancy_regex::Regex, fancy_regex::Error> {
    fancy_regex::Regex::new(pat)
}

/// Appended to the allowlist refusal of a shell line: how the program itself is named.
pub fn command_one_program() -> &'static str {
    REFUSALS.text("command_one_program")
}

/// The argv a call names. A `command` of several words with no `args` is a shell LINE and runs
/// as `sh -c LINE` (`cmd /C` on Windows), written out here so the allowlist reads exactly what
/// runs. A file of that very name is that program.
fn argv_of(command: &str, args: &[String]) -> Vec<String> {
    let line = args.is_empty()
        && command.trim().contains(char::is_whitespace)
        && !std::path::Path::new(command).is_file();
    if line {
        let (sh, flag) = if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        };
        return vec![sh.to_string(), flag.to_string(), command.to_string()];
    }
    std::iter::once(command)
        .map(str::to_string)
        .chain(args.iter().cloned())
        .collect()
}

/// `None` when `line` fullmatches an allowed pattern; else the refusal text.
///
/// The FULL command line (command + args, shell-joined) is matched, ANCHORED — the
/// full match of the line, dot matching newlines, is
/// `\A(?s:PAT)\z`: `\A`/`\z` pin both ends so `echo.*` cannot smuggle
/// `echo; rm -rf /` past a prefix, and `(?s)` makes `.` span newlines (an argv
/// element may legitimately contain them). An empty allowlist runs nothing.
pub fn command_permitted(meta: &Map<String, Value>, line: &str) -> Option<String> {
    let pats = allowed_patterns(meta);
    if pats.is_empty() {
        return Some(REFUSALS.text("none_allowed").to_string());
    }
    for pat in &pats {
        // A broken pattern permits nothing; validate_meta refuses new ones. The
        // BARE pattern compiles first: wrapped, an unbalanced one (`x)|(?:.*`)
        // closes the group early and matches every line.
        if compile_pattern(pat).is_err() {
            continue;
        }
        if let Ok(re) = compile_pattern(&format!(r"\A(?s:{pat})\z")) {
            if re.is_match(line).unwrap_or(false) {
                return None;
            }
        }
    }
    // the line is quoted and the list printed as a list of strings.
    Some(REFUSALS.render(
        "not_allowed",
        &[
            ("line", &quote_str(line)),
            ("permits", &py_repr_value(&json!(pats))),
        ],
    ))
}

/// Shell-join argv — POSIX quoting, so the joined
/// line the allowlist matches is the same one a shell would see. A token with only
/// shell-safe characters is passed through; anything else is single-quoted with inner
/// `'` escaped as `'"'"'`; an empty token becomes `''`.
pub fn shlex_join(argv: &[String]) -> String {
    argv.iter()
        .map(|s| shlex_quote(s))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One token, quoted as a POSIX shell quotes it. Safe set is `[\w@%+=:,./-]`
/// (ASCII word chars plus `@%+=:,./-`); anything else forces single-quoting.
fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    let safe = s.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-'
            )
    });
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

// ── the child's own shell ──
//
// A PTY `start` that names no `command` runs the CHILD's `$SHELL`: a client with
// no environment of its own (a browser page) cannot name the shell, but the
// record can — `inherit_env`/`env` decide what the child's environment holds,
// and `SHELL` is read from THAT, never from the kernel's own env unless it was
// passed down. One read, no chain: a child env without `SHELL` is refused loud.
//
// The ALLOWLIST still decides what may run. A record writer who does not know
// the shell's path cannot write an exact `allowed` line for it, so the record's
// `shell` field permits the resolved shell line itself — and nothing wider:
//
//   shell: true     → exactly [$SHELL]        (the bare shell)
//   shell: "login"  → exactly [$SHELL, "-l"]  (a login shell)
//
// `SHELL` and `-l` are unix's; the OS names both (`sys::SHELL_VAR`,
// `sys::LOGIN_ARGS` — `COMSPEC` and nothing on Windows).
//
// It is a LINE, not a pattern: any other argv, and every pipe job, still has to
// fullmatch `allowed`. Who may set `shell` is who may write the record — the
// same authority that writes `allowed`.

/// The child env var a PTY `start` without `command` runs (`SHELL`; the OS
/// names it — [`sys::SHELL_VAR`]).
pub const SHELL_VAR: &str = sys::SHELL_VAR;

/// The argv the record's `shell` permits AFTER `$SHELL`, or `None` when the record
/// permits no shell line. Only JSON `true` and the string `"login"` count — a `1`
/// is not `true`.
pub fn shell_tail(meta: &Map<String, Value>) -> Option<Vec<String>> {
    match meta.get("shell") {
        Some(Value::Bool(true)) => Some(vec![]),
        Some(Value::String(s)) if s == "login" => {
            Some(sys::LOGIN_ARGS.iter().map(|a| (*a).to_string()).collect())
        }
        _ => None,
    }
}

/// One var of the child's environment as the CHILD will see it (the record
/// declares every value a string).
fn child_var(env: &Map<String, Value>, name: &str) -> Option<String> {
    env.get(name).and_then(Value::as_str).map(str::to_string)
}

/// True when `argv` is exactly the shell line the record's `shell` permits: a PTY
/// job whose argv is the child's own `$SHELL` plus the tail its `shell` value
/// names. Judged on the RESOLVED argv, so it holds whether the caller named the
/// shell or left `command` out.
fn shell_permits(
    meta: &Map<String, Value>,
    env: &Map<String, Value>,
    argv: &[String],
    pty: bool,
) -> bool {
    let (Some(tail), Some(shell)) = (shell_tail(meta), child_var(env, SHELL_VAR)) else {
        return false;
    };
    if !pty || shell.is_empty() {
        return false;
    }
    let mut want = Vec::with_capacity(tail.len() + 1);
    want.push(shell);
    want.extend(tail);
    argv == want.as_slice()
}

// ── bundle impl ─────────────────────────────────────────────────────

/// The agent's renderer (an ES module, `export function mount(ctx)`): the page's terminal
/// (`ctx.page.terminal(ctx)`), which drives the agent by its own verbs.
const RENDERER: &str = include_str!("terminal_renderer.js");

/// The exec_bridge bundle.
pub struct ExecBridgeBundle;

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

#[async_trait]
impl Handler for ExecBridgeBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        "exec_bridge"
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    /// The verbs the agent's running program declared (mail).
    fn dynamic_verbs(
        &self,
        agent: &fantastic_kernel::Agent,
        kernel: &fantastic_kernel::Kernel,
    ) -> Vec<fantastic_kernel::DynVerb> {
        fantastic_exec::mail::declared(kernel, &agent.id)
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The page's terminal with the agent's head of live jobs (`terminal_renderer.js`).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// Refuse a write this bundle cannot honour, at the WRITE, next to the typo:
    /// what the declared record cannot say, `allowed`
    /// as compilable regexes.
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        _record: &Map<String, Value>,
    ) -> Option<String> {
        // `allowed` must hold compilable regexes: what a declaration cannot say.
        for pat in allowed_patterns(meta) {
            if let Err(e) = compile_pattern(&pat) {
                return Some(REFUSALS.render(
                    "broken_regex",
                    &[("pattern", &quote_str(&pat)), ("e", &e.to_string())],
                ));
            }
        }
        None
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(self.handle_binary(agent_id, call, None, kernel).await?.0)
    }

    /// The kernel's dispatch, every verb: `write` reads ITS key — the request body at
    /// `bytes`, written verbatim — and `paste_image` the body at `data`. A body under
    /// any other key, or none, is not the chunk.
    async fn handle_binary(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        body: Option<Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<Blob>), BundleError> {
        use verbs::Call;
        let reply = match call {
            Call::Reflect(_) => reflect_reply(agent_id, kernel),
            Call::Shutdown(_) => Value::Null,
            Call::Start(a) => {
                let started =
                    start_job(agent_id, a.command.as_deref(), a.args, a.pty, kernel).await;
                start_reply(agent_id, started, kernel)
            }
            Call::Run(a) => {
                let started =
                    start_job(agent_id, a.command.as_deref(), a.args, a.pty, kernel).await;
                reply_at_exit(agent_id, started, a.tail, kernel)
            }
            Call::Status(a) => status_reply(agent_id, &a, kernel),
            Call::Clear(a) => clear_reply(agent_id, a.job_id.map(JobRef::of).as_ref(), kernel),
            Call::Interrupt(a) => {
                interrupt_reply(agent_id, a.job_id.map(JobRef::of).as_ref(), kernel)
            }
            Call::Stop(a) => stop_reply(agent_id, a.job_id.map(JobRef::of).as_ref(), kernel),
            Call::Write(a) => {
                pty::write_reply(
                    kernel,
                    agent_id,
                    a.job_id,
                    a.data.as_deref(),
                    a.bytes.as_deref(),
                    body_at(body.as_ref(), "bytes"),
                )
                .await
            }
            Call::Resize(a) => pty::resize_reply(kernel, agent_id, a.job_id, a.cols, a.rows),
            Call::Ack(a) => pty::ack_reply(kernel, agent_id, a.job_id, a.chars),
            Call::Output(a) => pty::output_reply(kernel, agent_id, a.job_id, a.max_bytes),
            Call::Tail(a) => {
                tail::tail_reply(kernel, agent_id, &JobRef::of(a.job_id), a.lines, a.stream)
            }
            Call::Grep(a) => {
                tail::grep_reply(kernel, agent_id, a.job_id, &a.pattern, a.lines, a.stream)
            }
            Call::Monitor(a) => {
                monitor::monitor_reply(
                    agent_id,
                    &monitor::MonitorArgs {
                        job_id: a.job_id,
                        notify: a.notify,
                        pattern: a.pattern,
                        every: a.every,
                        tail: a.tail,
                        label: a.label,
                    },
                    kernel,
                )
                .await
            }
            Call::Monitors(_) => monitor::monitors_reply(kernel, agent_id),
            Call::Unmonitor(a) => monitor::unmonitor_reply(agent_id, a.monitor_id, kernel).await,
            // `data` is the request body: on the text channel there is none to paste.
            Call::PasteImage(a) => match body_at(body.as_ref(), "data") {
                Some(data) => {
                    pty::paste_image_reply(kernel, agent_id, a.job_id, a.mime, data).await
                }
                None => pty::paste_image_text(kernel, agent_id, a.job_id),
            },
            // The reference wire client SOURCE — a model pastes it at the top of
            // its program instead of re-deriving the socket framing (int(fd),
            // buffering, not-seekable). Ungated like reflect.
            Call::Connector(_) => json!({"source": CONNECTOR_SRC}),
            Call::DeclareVerbs(a) => mail::declare_reply(kernel, agent_id, &a),
            // MAIL — a verb the running program declared, its arguments already
            // checked against the declared schema. The substrate's fanout has ALREADY
            // delivered it to the job's `_xbself_` proxy, so this only ACKs.
            // Re-emitting would double it.
            Call::Dynamic(c) => {
                if jobs::has_running_job(kernel, agent_id) {
                    json!({"queued": true})
                } else {
                    let mut r = refusal(
                        UNHANDLED,
                        REFUSALS.render("mail_no_job", &[("verb", &quote_str(&c.name))]),
                    );
                    with(&mut r, "verb", json!(c.name));
                    r
                }
            }
        };
        Ok((Some(reply), None))
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        // Every job of this agent, so the dir can be rmtreed without leaking children.
        {
            let table = jobs::jobs(kernel);
            let mut g = table.lock();
            for j in g.values_mut().filter(|j| &j.owner == agent_id) {
                jobs::teardown(j);
            }
        }
        fantastic_exec::mail::forget(kernel, agent_id);
        Ok(())
    }
    /// Shutdown frees what delete frees — declared, never a fallback.
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        self.on_delete(agent_id, kernel).await
    }

    /// A task of this agent is being cancelled — SIGKILL its subprocess FIRST.
    /// A job's child is spawned with `kill_on_drop(false)`, so dropping the
    /// future would leave a live process with no parent and no owner:
    /// an orphan. Aborting a future frees no OS resource; this hook does.
    ///
    /// TASK-SCOPED. `cancel <task_id>` must kill THAT job, not every child of the
    /// agent — a durable tool and a one-shot job can be in flight together, and
    /// cancelling one must not take out the other.
    ///
    /// The kernel runs every `on_cancel` in the subtree BEFORE aborting any future,
    /// so the OS process dies before its pump is dropped. Aborting a
    /// task frees no OS resource; this is the half that does.
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        let table = jobs::jobs(kernel);
        let mut g = table.lock();
        // A job's id IS its pump's task id, so the key names the job to kill.
        if let Some(j) = g.get_mut(&(agent_id.clone(), *task_id)) {
            jobs::teardown(j);
        }
        drop(g);
        Ok(())
    }
}

// ── snapshot helpers ────────────────────────────────────────────────

/// Snapshot the agent record's meta map. Returns an empty map if the
/// agent has been deleted concurrently.
fn snapshot_meta(agent_id: &AgentId, kernel: &Kernel) -> Map<String, Value> {
    match kernel.resolve_target(agent_id.as_str()) {
        Some(a) => a.record().meta.clone(),
        None => Map::new(),
    }
}

// ── verb implementations ────────────────────────────────────────────

fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let meta = snapshot_meta(agent_id, kernel);
    // the record's, reported as written; null when unset.
    let cwd_val = meta.get("cwd").cloned().unwrap_or(Value::Null);
    // Liveness = the OS process has not exited — ONE definition (`jobs::alive`).
    let running = jobs::jobs(kernel)
        .lock()
        .values()
        .filter(|j| &j.owner == agent_id && jobs::alive(j))
        .count();
    json!({
        "id": agent_id.as_str(),
        "sentence": MAN,
        "cwd": cwd_val,
        // THE GATE, advertised: a caller must see what it may run, where, and with
        // which of the kernel's env vars.
        "allowed": allowed_patterns(&meta),
        "inherit_env": meta.get("inherit_env").cloned().unwrap_or_else(|| json!([])),
        // The shell line the record permits without an `allowed` entry: false
        // (none), true ($SHELL bare) or "login" ($SHELL -l).
        "shell": record::RECORD.get(&meta, "shell"),
        "running": running,
    })
}

mod mail;
pub mod record;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_support;
pub mod verbs;

#[cfg(test)]
mod pty_tests;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_monitor;

/// What `interrupt` / `stop` do to a live job.
#[derive(Clone, Copy)]
enum Signal {
    /// Its Ctrl-C ([`jobs::interrupt`]).
    Interrupt,
    /// Its whole session, killed ([`jobs::kill`]).
    Kill,
}

/// `interrupt` / `stop` — signal one named job, or every job the caller started.
///
/// Both now address the JOB TABLE. There is exactly one registry: a private pid set
/// alongside it would be a second truth, and `start`'s jobs would be invisible to it.
fn signal_jobs(agent_id: &AgentId, want: Option<&JobRef>, sig: Signal, kernel: &Kernel) -> u64 {
    let caller = fantastic_kernel::current_origin();
    let table = jobs::jobs(kernel);
    let mut g = table.lock();
    let mut n = 0u64;
    for ((_, id), j) in g.iter_mut() {
        if &j.owner != agent_id || want.map_or(j.starter != caller, |w| w.id != *id) {
            continue;
        }
        let live = jobs::alive(j);
        let signalled = match sig {
            Signal::Kill => {
                if live {
                    j.status = "stopping".to_string();
                }
                // an ended job: what its command left running
                jobs::kill(j)
            }
            // already gone — never pretend
            Signal::Interrupt => live && jobs::interrupt(j),
        };
        if signalled {
            n += 1;
        }
    }
    n
}

/// The `not_found` refusal for a named job this agent does not own, or `None`.
///
/// A `job_id` naming nothing must not answer `{killed:0}`/`{interrupted:0}` —
/// the same reply as "it had already exited", so a typo would read as success —
/// nor a bare `{error}` with no code: a caller branches on
/// `reason == "not_found"` (what the corpus and the e2e scenarios pin).
fn no_job(agent_id: &AgentId, want: Option<&JobRef>, kernel: &Kernel) -> Option<Value> {
    let jid = want?;
    let table = jobs::jobs(kernel);
    let missing = jid.find(&table.lock(), agent_id).is_none();
    missing.then(|| no_such_job(jid))
}

fn interrupt_reply(agent_id: &AgentId, want: Option<&JobRef>, kernel: &Kernel) -> Value {
    no_job(agent_id, want, kernel).unwrap_or_else(
        || json!({"interrupted": signal_jobs(agent_id, want, Signal::Interrupt, kernel)}),
    )
}

fn stop_reply(agent_id: &AgentId, want: Option<&JobRef>, kernel: &Kernel) -> Value {
    no_job(agent_id, want, kernel)
        .unwrap_or_else(|| json!({"killed": signal_jobs(agent_id, want, Signal::Kill, kernel)}))
}

/// The agent's own folder (empty when it is gone).
fn agent_own_root(kernel: &Kernel, id: &AgentId) -> std::path::PathBuf {
    kernel
        .resolve_target(id.as_str())
        .map(|a| a.root_path.clone())
        .unwrap_or_default()
}

/// A `cwd` the kernel's rule cannot place, as a refusal naming it.
fn cwd_refusal(cwd: &str, why: &str) -> Value {
    let mut v = refusal_hint(
        MISSING_ARG,
        format!("exec_bridge: cwd {cwd:?}: {why}"),
        REFUSALS.text("cwd_hint"),
    );
    with(&mut v, "arg", json!("cwd"));
    v
}

/// Start the job: its task id and whether it runs on a terminal, or the refusal.
async fn start_job(
    agent_id: &AgentId,
    command: Option<&str>,
    args: Option<Vec<String>>,
    pty: Option<verbs::Terminal>,
    kernel: &Arc<Kernel>,
) -> Result<(TaskId, bool), Value> {
    let meta = snapshot_meta(agent_id, kernel);
    // EVERY refusal on this verb carries a CODE, so nothing has to tell a typo
    // from a policy refusal by matching prose.
    // WHERE and WITH WHAT a command runs are the OPERATOR's: the call declares no
    // `env` or `cwd` (they would change what an allowlisted line actually runs), nor
    // a `notify`: a WAKE-UP is a monitor's, never the start's.
    let mut args: Vec<String> = args.unwrap_or_default();
    let dims = pty.map(|t| (t.cols, t.rows));
    // The child's WHOLE environment, from the record — built before the command
    // is resolved, because an absent `command` on a PTY start is read from it.
    let mut env = child_env(&meta);
    let command = match command {
        // AUTODISCOVERY, not a default: the shell is whatever the record passed
        // down to the child as SHELL. No chain (zsh → bash → sh) behind it — a
        // child env without one is refused, naming where it comes from.
        None if dims.is_some() => match child_var(&env, SHELL_VAR).filter(|s| !s.is_empty()) {
            Some(shell) => {
                // …and with no `args` either, it is the SHELL LINE the record
                // permits: `$SHELL` under `shell: true`, its login line under
                // `shell: "login"` (`-l`; nothing on Windows) — a client asks for
                // "the shell" without knowing which OS, or which flag, makes it a
                // login shell.
                if args.is_empty() {
                    args = shell_tail(&meta).unwrap_or_default();
                }
                shell
            }
            None => {
                let mut v = refusal_hint(
                    MISSING_ARG,
                    REFUSALS.render("no_shell", &[("var", SHELL_VAR)]),
                    REFUSALS.render(
                        "no_shell_hint",
                        &[("agent_id", &agent_id.to_string()), ("var", SHELL_VAR)],
                    ),
                );
                with(&mut v, "arg", json!(SHELL_VAR));
                return Err(v);
            }
        },
        None => String::new(),
        Some(v) => v.to_string(),
    };
    // A given `command` is never blank (the declared `pattern`) and a call naming
    // neither `command` nor `pty` is refused by the engine (the declared `anyOf`).
    // The FULL argv, shell-joined, matched against the allowlist BEFORE spawning.
    let argv = argv_of(&command, &args);
    let line = shlex_join(&argv);
    // Two ways a line is permitted, both written on the RECORD: the shell line
    // its `shell` field names, or a fullmatch against `allowed`. Checked in that
    // order only because the first is an exact comparison; neither widens the
    // other.
    let why = if shell_permits(&meta, &env, &argv, dims.is_some()) {
        None
    } else {
        command_permitted(&meta, &line)
    };
    if let Some(mut why) = why {
        // An AUTHORIZATION denial, not a bad argument: the command line is
        // well-formed and the LEG refused it: the operator has not permitted it.
        if let Some(tail) = shell_tail(&meta) {
            // Say what `shell` DOES permit, so a caller that passed extra args (or
            // a pipe job) learns why the shell permission did not cover it. The
            // value is JSON (`true`/`"login"`), the wire's own spelling, so every
            // runtime prints the same bytes; the line is the quoted
            // shell-joined argv, `'$SHELL'` when the child has none.
            let shell = child_var(&env, SHELL_VAR)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("${SHELL_VAR}"));
            let mut permitted = vec![shell];
            permitted.extend(tail);
            why.push_str(
                &REFUSALS.render(
                    "shell_permits",
                    &[
                        (
                            "shell",
                            &serde_json::to_string(meta.get("shell").unwrap_or(&Value::Null))
                                .unwrap_or_default(),
                        ),
                        ("line", &quote_str(&shlex_join(&permitted))),
                    ],
                ),
            );
        }
        if args.is_empty() && argv.len() > 1 {
            // The line is matched as `sh -c LINE`, so no pattern over `<program> <args>`
            // can match it: say where the words go.
            why.push_str(command_one_program());
        }
        return Err(refusal_hint(
            UNAUTHORIZED,
            why,
            REFUSALS.text("allowed_hint"),
        ));
    }
    let Some(cwd) = meta
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .map(str::to_string)
    else {
        let mut v = refusal_hint(
            MISSING_ARG,
            REFUSALS.text("no_cwd"),
            format!("update_agent {agent_id} cwd=<dir>"),
        );
        with(&mut v, "arg", json!("cwd"));
        return Err(v);
    };
    // The kernel's one record-path rule: `@state`/`@self` under their folders,
    // anything else (relative or absolute) under the work folder.
    // An absolute path needs no base: it is its own place, so the answer is the
    // same with or without a folder to join it to.
    let cwd = if std::path::Path::new(&cwd).is_absolute() {
        cwd
    } else {
        match kernel.record_root(&cwd, &agent_own_root(kernel, agent_id)) {
            Ok((base, rel)) => match std::path::absolute(base.join(rel)) {
                Ok(p) => p.to_string_lossy().into_owned(),
                Err(e) => return Err(cwd_refusal(&cwd, &e.to_string())),
            },
            Err(e) => return Err(cwd_refusal(&cwd, &e)),
        }
    };

    if dims.is_some() {
        env.insert("TERM".to_string(), json!("xterm-256color"));
    }
    // the OS reads the program and enters its folder before it answers: off the threads
    // the agents share
    let (me, at) = (agent_id.clone(), cwd.clone());
    let spawned = fantastic_fs::off(move || {
        let made = match dims {
            None => spawn::spawn_job(&argv, me.as_str(), &env, &at).map(|s| (s, None)),
            Some((cols, rows)) => spawn::spawn_pty(&argv, me.as_str(), &env, &at, cols, rows)
                .map(|(s, master)| (s, Some(pty::Pty::new(master, cols, rows)))),
        };
        made.map(|(s, p)| (spawn::Unheld::from(s), p)).map_err(|e| {
            let cwd_failed = sys::cwd_failed(&e, &at);
            (e, cwd_failed)
        })
    })
    .await;
    let (spawned, pty_state) = match spawned {
        Ok((s, p)) => (s.hold(), p),
        Err((e, _)) if e.get_ref().is_some_and(|r| r.is::<spawn::NoPath>()) => {
            let mut v = refusal_hint(
                MISSING_ARG,
                REFUSALS.render("bare_command", &[("command", &quote_str(&command))]),
                REFUSALS.render("bare_command_hint", &[("agent_id", &agent_id.to_string())]),
            );
            with(&mut v, "arg", json!("PATH"));
            return Err(v);
        }
        Err((e, cwd_failed)) => {
            // The spawn error names the COMMAND as the filename (`No such file or
            // directory: 'nope'`). A MISSING `cwd` is named instead: a leg
            // whose cwd does not exist answering `No such file or directory:
            // 'python3'` would send the model hunting an interpreter that is there.
            let culprit = if cwd_failed { &cwd } else { &command };
            let error = REFUSALS.render(
                "spawn_failed",
                &[("error", &io_error_str(&e, std::path::Path::new(culprit)))],
            );
            // Several words as `command` beside `args` are looked up as ONE file name:
            // say how a program, and how a line, is given instead.
            if !cwd_failed && command.trim().contains(char::is_whitespace) {
                let mut v = refusal_hint(BAD_ARG, error, REFUSALS.text("command_alone_hint"));
                with(&mut v, "arg", json!("command"));
                return Err(v);
            }
            return Err(refusal(TRANSPORT_ERROR, error));
        }
    };
    let spawn::Spawned { child, ctrl } = spawned;
    let Some(pid) = child.id() else {
        return Err(refusal(TRANSPORT_ERROR, REFUSALS.text("child_exited")));
    };
    let (rd, wr) = ctrl.into_split();
    // THE PROGRAM'S SENDS ARE THIS AGENT'S SENDS — `spawn_task` carries the
    // dispatch identity into the relay. A `tokio::spawn` inherits no task-local,
    // so the relay would forward frames with NO sender, i.e. as the OPERATOR,
    // ungated, and a spawned program could reach any agent. The runner's
    // `can` lines bound its programs.
    // The relay's stop signal, held on the job row. `teardown` raises it instead of
    // aborting this task, so the relay leaves by its own read loop and the proxy
    // release after that loop actually runs.
    let stop = Arc::new(tokio::sync::Notify::new());

    // THE PUMP IS THE JOB'S TASK, and the job's id IS that task's id — minted by
    // the kernel's one counter when the pump is forked. One number
    // names the job everywhere: `status`/`stop`/`write` take it as `job_id`, `ps`
    // lists it, `cancel task_id=` kills it. (A random hex id would not survive a
    // model's `<job_id>04203581</job_id>`: coerced into an int or an infinite
    // float, it could not be addressed again.)
    //
    // The id exists only once the fork does, and a forked task may already be
    // running on another worker, so the pump learns its id through `ready` — sent
    // only after the row is filed below. The pump takes everything else BY VALUE:
    // it never reads its own row before it is told the row exists.
    let (filed, ready) = jobs::hand_off(kernel, agent_id);
    let owner = agent_id.clone();
    let k = Arc::clone(kernel);
    let (print, printed) = tokio::sync::watch::channel(());
    let job_id = match &pty_state {
        None => kernel.spawn_task(agent_id, "start", async move {
            jobs::pump(owner, ready, child, k).await;
        }),
        Some(p) => {
            let p = Arc::clone(p);
            kernel.spawn_task(agent_id, "start", async move {
                pty::pump(owner, ready, child, p, print, k).await;
            })
        }
    };
    // REGISTERED: the relay outlives this `start` dispatch and issues a send per
    // frame the program writes, so it belongs in `ps` and within reach of
    // `cancel` like the pump above. Forked AFTER the pump, so the
    // job's id is the lower of the two.
    let ctrl_task = kernel.spawn_task(
        agent_id,
        "relay",
        relay::serve(
            rd,
            wr,
            agent_id.clone(),
            job_id,
            Arc::clone(kernel),
            Arc::clone(&stop),
            mail::is_mail,
        ),
    );
    jobs::jobs(kernel).lock().insert(
        (agent_id.clone(), job_id),
        jobs::Job {
            owner: agent_id.clone(),
            starter: fantastic_kernel::current_origin(),
            pid,
            ctrl: ctrl_task,
            stop,
            // WHAT ran — so a caller can re-issue this job verbatim.
            command: command.clone(),
            args: args.clone(),
            cwd: json!(cwd),
            status: "running".to_string(),
            started_at: now_secs(),
            exit_code: None,
            lines: 0,
            last_line: String::new(),
            line_ring: tail::LineRing::default(),
            pty: pty_state.clone(),
            monitors_closed: false,
            run_end: None,
            exit_mail: None,
        },
    );
    // The row exists: the pump's end guard covers it from here.
    filed.filed(job_id);
    // The RESOLVED invocation rides the announcement: a client that let the
    // kernel pick the shell learns which one ran, and can re-issue it verbatim.
    // It goes out BEFORE the pump reads a byte, so `job_started` is the first thing
    // the job's watchers hear of it — never its output (the pump runs on another
    // worker the moment it is told its id).
    kernel
        .emit(
            agent_id,
            json!({"type": "job_started", "job_id": job_id.get(), "command": command, "args": args}),
        )
        .await;
    filed.go();
    if pty_state.is_some() && args == sys::LOGIN_ARGS {
        watch_last_cmd(kernel, agent_id, job_id, printed, sys::process_table);
    }
    Ok((job_id, pty_state.is_some()))
}

/// How long after a login terminal printed its foreground is looked at: the typed line is
/// echoed before its command runs.
const LAST_CMD_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// THE LAST LAUNCHED COMMAND of a login-shell terminal (`$SHELL -l` on a PTY): after the
/// terminal printed (`printed`, a typed line's echo included), the command its shell runs
/// in the foreground ([`fantastic_exec::last_cmd`]); an idle terminal is not looked at.
/// A new one is written on this agent's own record
/// (`last_cmd`, it survives a restart) and emitted on it (`{type: "last_cmd", cmd}`): the
/// terminal cell shows it, and after a restart offers to run it again. The watch is the
/// agent's own task, so the write is its own; it ends with the job, or at once where the
/// OS has no process table.
fn watch_last_cmd(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    job_id: TaskId,
    mut printed: tokio::sync::watch::Receiver<()>,
    table: fn() -> Option<String>,
) {
    let (k, me) = (Arc::clone(kernel), agent_id.clone());
    kernel.spawn_task(agent_id, "last_cmd", async move {
        // the pid of the last command seen, so one long run is one launch
        let mut seen: Option<u32> = None;
        while printed.changed().await.is_ok() {
            tokio::time::sleep(LAST_CMD_DELAY).await;
            let shell = jobs::jobs(&k)
                .lock()
                .get(&(me.clone(), job_id))
                .filter(|j| jobs::alive(j))
                .map(|j| j.pid);
            let Some(shell) = shell else { return };
            let Some(out) = tokio::task::spawn_blocking(table).await.ok().flatten() else {
                return;
            };
            let procs = fantastic_exec::last_cmd::parse_ps(&out);
            let Some(fg) = fantastic_exec::last_cmd::foreground_child(&procs, shell) else {
                continue;
            };
            if seen == Some(fg.pid) {
                continue;
            }
            seen = Some(fg.pid);
            let cmd = fg.args.clone();
            let mut patch = Map::new();
            patch.insert("last_cmd".to_string(), json!(cmd));
            let (k2, who) = (Arc::clone(&k), me.clone());
            k.write_own(&me, patch, move |r| async move {
                if fantastic_kernel::is_refused(&r) {
                    fantastic_kernel::elog!("  [exec_bridge] {who}: last_cmd not written: {r}");
                    return;
                }
                k2.emit(&who, json!({"type": "last_cmd", "cmd": cmd})).await;
            })
            .await;
        }
    });
}

/// `status` — one job (full detail) or every job of THIS agent, short (id, status, exit code, start, pty): a snapshot, now. A
/// job's end is the settle of the `run` that started it, or the exit message a `start`'s
/// caller gets.
fn status_reply(agent_id: &AgentId, a: &verbs::Status, kernel: &Kernel) -> Value {
    let want = a.job_id.map(JobRef::of);
    let table = jobs::jobs(kernel);
    let g = table.lock();
    match want {
        Some(jid) => match jid.find(&g, agent_id) {
            Some(j) => json!({
                "jobs": [jobs::snap(jid.id, j, true)],
                "origin": REFUSALS.render(
                    "status_job_origin",
                    &[
                        ("agent_id", &agent_id.to_string()),
                        ("job_id", &jid.id.get().to_string()),
                    ],
                ),
            }),
            None => no_such_job(&jid),
        },
        None => json!({
            "jobs": g.iter()
                .filter(|(_, j)| &j.owner == agent_id)
                .map(|((_, id), j)| json!({
                    "job_id": id.get(),
                    "status": j.status,
                    "exit_code": j.exit_code,
                    "started_at": j.started_at,
                    "pty": j.pty.is_some(),
                }))
                .collect::<Vec<_>>(),
            "origin": REFUSALS.render("status_table_origin", &[("agent_id", &agent_id.to_string())]),
        }),
    }
}

/// `start` — ACKED AT ONCE with the job's id; the job's end reaches the caller later as
/// its own message ([`jobs::mail_exit`]). A refusal from the start (no command, not
/// allowed, no cwd) is the answer. A caller that is the operator has no inbox: it
/// watches `job_done`. A job that ended before the registration is mailed now.
fn start_reply(
    agent_id: &AgentId,
    started: Result<(TaskId, bool), Value>,
    kernel: &Arc<Kernel>,
) -> Value {
    let (job_id, is_pty) = match started {
        Ok(s) => s,
        Err(refused) => return refused,
    };
    let asker = fantastic_kernel::Asker::current();
    if let Some((asker, starter)) = asker.and_then(|a| a.id().cloned().map(|s| (a, s))) {
        let mail = jobs::ExitMail {
            asker,
            starter,
            tail: verbs::RUN_TAIL,
            kernel: Arc::clone(kernel),
        };
        let ended = {
            let table = jobs::jobs(kernel);
            let mut g = table.lock();
            match g.get_mut(&(agent_id.clone(), job_id)) {
                Some(j) if jobs::alive(j) => {
                    j.exit_mail = Some(mail);
                    None
                }
                _ => Some(mail),
            }
        };
        if let Some(mail) = ended {
            jobs::send_exit(agent_id, job_id, mail);
        }
    }
    // a job that ended before this ack says so: its status (`ended` if the table lost it), not `running`
    let status = jobs::jobs(kernel)
        .lock()
        .get(&(agent_id.clone(), job_id))
        .map_or_else(|| "ended".to_string(), |j| j.status.clone());
    json!({"job_id": job_id.get(), "status": status, "pty": is_pty})
}

/// `run` — the job started, and the call answered when the job ENDS (#795).
///
/// The reply is the job's end: the handler defers its settle and returns, and the
/// job's pump settles it when the process exits — `{job_id, status, exit_code,
/// lines}`, the last `tail` lines — delivered to the starter as a message. Nothing
/// polls and nothing waits: the call's own deadline bounds it (past it the kernel
/// cancels the call, and the job with it). While it runs, `status` lists the job and
/// `job_started` announced its id. A job that ended before the deferral is answered at
/// once; a refusal from the start (no command, not allowed, no cwd) is the answer.
fn reply_at_exit(
    agent_id: &AgentId,
    started: Result<(TaskId, bool), Value>,
    tail: u64,
    kernel: &Arc<Kernel>,
) -> Value {
    let job_id = match started {
        Ok((job_id, _)) => job_id,
        Err(refused) => return refused,
    };
    let deferred = {
        let table = jobs::jobs(kernel);
        let mut g = table.lock();
        match g.get_mut(&(agent_id.clone(), job_id)) {
            // still running: its end settles this call
            Some(j) if jobs::alive(j) => match kernel.defer() {
                Ok(d) => {
                    j.run_end = Some(jobs::RunEnd {
                        pid: d.pid(),
                        tail,
                        kernel: Arc::clone(kernel),
                    });
                    true
                }
                Err(_) => false,
            },
            _ => false,
        }
    };
    if deferred {
        return Value::Null;
    }
    jobs::run_reply_of(kernel, agent_id, job_id, tail)
}

/// `clear` — forget this agent's FINISHED rows: one named job, or every one.
///
/// A NAMED job follows the bare form's rule: a row
/// still `running` or `stopping` is refused. That row is the only handle `stop`,
/// `cancel`, `delete` and shutdown kill its process through — dropped, the process
/// would outlive all four. `clear` is also the one caller that wants the label rather
/// than process liveness — it is deciding what is finished enough to forget. For the
/// same reason the row of a finished job stays while anything its command left lives.
fn clear_reply(agent_id: &AgentId, want: Option<&JobRef>, kernel: &Kernel) -> Value {
    let table = jobs::jobs(kernel);
    let mut g = table.lock();
    if let Some(jid) = want {
        if let Some(j) = jid.find(&g, agent_id) {
            if j.status == "running" || j.status == "stopping" {
                return bad(
                    "clear",
                    "job_id",
                    &REFUSALS.render(
                        "clear_running",
                        &[
                            ("job", &jid.id.0.to_string()),
                            ("status", &j.status.to_string()),
                        ],
                    ),
                );
            }
            if sys::left_running(j.pid as i32) {
                return bad(
                    "clear",
                    "job_id",
                    &REFUSALS.render("clear_left_running", &[("job", &jid.id.0.to_string())]),
                );
            }
        }
    }
    let doomed: Vec<jobs::JobKey> = g
        .iter()
        .filter(|((_, id), j)| {
            &j.owner == agent_id
                && want.is_none_or(|w| w.id == *id)
                && j.status != "running"
                && j.status != "stopping"
                && !sys::left_running(j.pid as i32)
        })
        .map(|(key, _)| key.clone())
        .collect();
    let n = doomed.len();
    for id in doomed {
        // ORDER-PRESERVING: the surviving rows keep their start order.
        g.shift_remove(&id);
    }
    json!({ "cleared": n })
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
