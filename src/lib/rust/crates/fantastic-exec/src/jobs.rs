//! The job table and the pump.
//!
//! A job OUTLIVES the `start` dispatch that made it, so it is registered in the kernel
//! TASK TABLE: it shows in `ps`, and `cancel` reaches it through `on_cancel`, which
//! kills the real OS process. A subprocess nobody can reach is the orphan bug.

use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, OnceLock};

use fantastic_kernel::{AgentId, Kernel, TaskId};
use indexmap::IndexMap;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

/// The longest line a pipe is read as whole. Of a longer one only its end is kept, so
/// an unterminated stream is never buffered without bound.
const LINE_LIMIT: usize = 16 * 1024 * 1024;

/// The most one read of a pipe takes: what a pipe holds. A line is put together from as
/// many reads as it takes, so the reader's own buffer need not hold a line: a buffer of
/// [`LINE_LIMIT`] for each of a job's two pipes stood in memory for as long as the job ran.
const PIPE_READ: usize = 64 * 1024;

/// How often a pipe job's live `progress` goes out, per stream. A program can print
/// far faster than any view reads: one event per line pinned a kernel worker and
/// flooded every watcher. A line inside the window is held and replaces the held
/// one; the newest goes out when the window closes or the stream ends, so the last
/// line is always seen. Every line still reaches the job's ring, its counter and
/// its monitors: `tail` and `grep` read them all.
const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// One in-flight (or finished) program.
///
/// Keyed in [`jobs`] by its id — which IS the kernel TASK id of its pump, minted
/// by the one counter when `start` forks it. The row carries no
/// second copy of that number: the key is the job's id in `status`, its row in
/// `ps`, and what `cancel task_id=` names.
pub struct Job {
    /// The agent that owns it. Every verb filters on this, so a known job_id from
    /// another agent is still "no job".
    pub owner: AgentId,
    /// The agent that started it; `None`: the operator. Several agents may run their
    /// commands here: a `stop` or `interrupt` that names no job is for its caller's own.
    pub starter: Option<AgentId>,
    /// OS pid — what `stop` kills the job's session (Job Object) by and
    /// `interrupt` addresses.
    pub pid: u32,
    /// The relay task serving this job's control socket — its row in the kernel
    /// task table, like the pump above. It is real work (a send per frame the
    /// program writes), so it is visible to `ps` and reachable by `cancel`.
    pub ctrl: TaskId,
    /// The relay's STOP SIGNAL — raised by [`teardown`] instead of aborting
    /// `ctrl`. An abort drops `serve` at its await point, so the release code
    /// that runs AFTER its read loop never runs: every proxy the job held would
    /// stay in `kernel.inboxes` and in each watched source's watcher set, with
    /// orphan drain tasks writing into a closed socket. `serve` selects this
    /// against its read and falls through to its own cleanup.
    pub stop: Arc<tokio::sync::Notify>,
    /// The exact invocation — the program/binary. Reported by `status` so a caller
    /// that wants to re-run a job re-issues these verbatim.
    pub command: String,
    /// The exact invocation — the argv passed to `command`.
    pub args: Vec<String>,
    /// The working directory the job ran in, exactly as `start` resolved it
    /// (payload, else record, else null) — reported raw by `status`.
    pub cwd: Value,
    /// `running` | `stopping` | `done` | `failed` | `stopped`.
    pub status: String,
    /// Unix epoch seconds at spawn.
    pub started_at: f64,
    /// Process exit code; `None` while it runs. Negative on a signal death (unix).
    pub exit_code: Option<i32>,
    /// Output lines seen so far — ONE counter across stdout and stderr.
    pub lines: u64,
    /// The most recent output line.
    pub last_line: String,
    /// THE LIVE LINE RING: every line a pipe job prints, as
    /// `(n, stream, line)`, the last `LINE_RING` bytes — what `tail`/`grep` read,
    /// running or ended. The job's only copy of its output.
    pub line_ring: crate::tail::LineRing,
    /// The terminal of a PTY job (`start pty={cols,rows}`); `None` for a pipe job.
    pub pty: Option<Arc<crate::pty::Pty>>,
    /// Set when the pump told this job's monitors it ended
    /// `monitors_closed`). `monitor` refuses the job from then on, even while its
    /// process still reads alive — a monitor filed after the end would never end.
    pub monitors_closed: bool,
    /// A `run` whose reply is the job's END: its deferred settle, taken once when
    /// the job ends ([`settle_run`]).
    pub run_end: Option<RunEnd>,
    /// A `start` whose caller is told the job's END as one message ([`mail_exit`]),
    /// taken once when the job ends.
    pub exit_mail: Option<ExitMail>,
}

/// The `start` caller waiting to hear the job end: who to tell (sent FOR it, as its own
/// call, so the runner needs no line on its caller), how many of the last
/// lines the message carries, and the kernel it goes out on.
pub struct ExitMail {
    pub asker: fantastic_kernel::Asker,
    pub starter: AgentId,
    pub tail: u64,
    pub kernel: Arc<Kernel>,
}

/// The `run` call waiting for its job's end: the execution that settles then, how
/// many of the last lines its reply carries, and the kernel it settles on.
pub struct RunEnd {
    pub pid: TaskId,
    pub tail: u64,
    pub kernel: Arc<Kernel>,
}

/// `run`'s reply: the job's last `tail` lines, its status and its exit code. Its
/// `dropped` counts the printed lines the reply does not carry: those `tail` left
/// out as well as those the ring lost ([`crate::tail::tail_reply`], #1291).
pub fn run_reply_of(kernel: &Kernel, owner: &AgentId, job_id: TaskId, tail: u64) -> Value {
    let jid = crate::JobRef::of(job_id.get());
    let (status, exit_code) = {
        let table = jobs(kernel);
        let g = table.lock();
        match jid.find(&g, owner) {
            Some(j) => (j.status.clone(), j.exit_code),
            None => ("ended".to_string(), None),
        }
    };
    let mut reply = crate::tail::tail_reply(kernel, owner, &jid, tail, crate::Stream::Both);
    fantastic_kernel::refusal::with(&mut reply, "status", json!(status));
    fantastic_kernel::refusal::with(&mut reply, "exit_code", json!(exit_code));
    reply
}

/// THE JOB ENDED: a `run` waiting for it settles now with its output, as a message
/// to its caller (the kernel delivers it). No lock is held while it settles.
pub fn settle_run(kernel: &Kernel, owner: &AgentId, job_id: TaskId) {
    // a `start`'s caller is told too
    mail_exit(kernel, owner, job_id);
    let waiting = jobs(kernel)
        .lock()
        .get_mut(&(owner.clone(), job_id))
        .and_then(|j| j.run_end.take());
    let Some(end) = waiting else { return };
    let reply = run_reply_of(kernel, owner, job_id, end.tail);
    let out =
        fantastic_kernel::Outcome::new(Some(end.pid), fantastic_kernel::Status::Completed, reply);
    end.kernel.settle_deferred(end.pid, out);
}

/// THE JOB ENDED: the caller that started it hears it as ONE message — a `send` made as
/// that caller's own call, whose text is `res/exit_message.txt` over what a `run` settles
/// with (`{job_id, status, exit_code, lines}`, the last `tail` lines). A caller with no
/// `send` verb gets none (the refusal is logged); an operator has no inbox and gets none.
pub fn mail_exit(kernel: &Kernel, owner: &AgentId, job_id: TaskId) {
    let waiting = jobs(kernel)
        .lock()
        .get_mut(&(owner.clone(), job_id))
        .and_then(|j| j.exit_mail.take());
    let Some(mail) = waiting else { return };
    send_exit(owner, job_id, mail);
}

/// Send the exit message of a job already ended.
pub fn send_exit(owner: &AgentId, job_id: TaskId, mail: ExitMail) {
    let reply = run_reply_of(&mail.kernel, owner, job_id, mail.tail);
    let text = EXIT_MESSAGE
        .replace("{job_id}", &job_id.get().to_string())
        .replace("{result}", &reply.to_string());
    // the end comes from this exec agent: its id is the message's client
    let item = fantastic_kernel::Item::new(
        mail.starter.clone(),
        json!({"type": "send", "text": text, "client_id": owner.as_str()}),
    );
    let k = Arc::clone(&mail.kernel);
    let (asker, starter, owner_id) = (mail.asker, mail.starter, owner.clone());
    mail.kernel.spawn_task(owner, "exec_exit_mail", async move {
        k.call_for_then(&asker, item, move |out| async move {
            if out.status != fantastic_kernel::Status::Completed {
                fantastic_kernel::elog!(
                    "  [exec_bridge] {owner_id}: the exit of job {} was not taken by {starter}: {}",
                    job_id.get(),
                    out.result
                );
            }
        })
        .await;
    });
}

/// The exit message's text: the model reads it, so it lives in a resource (#760).
const EXIT_MESSAGE: &str = include_str!("res/exit_message.txt");

/// A job's key: its OWNER and its id (the pump's kernel task id).
///
/// Within one kernel the task id alone is unique, and the table is kept on its
/// kernel, so another kernel's jobs are never in it. Every verb already looks a job
/// up for ONE owner, so the owner is part of the key: a job of another agent is
/// simply not found.
pub type JobKey = (AgentId, TaskId);

/// The job table: insertion-ordered, so `status` with no `job_id` answers this
/// agent's jobs in START order, and `clear` removes with `shift_remove` so the
/// survivors keep it.
#[derive(Default)]
pub struct Jobs(Mutex<IndexMap<JobKey, Job>>);

impl Jobs {
    /// Lock the table. Every operation filters by `owner`.
    pub fn lock(&self) -> MutexGuard<'_, IndexMap<JobKey, Job>> {
        self.0.lock().expect("JOBS poisoned")
    }
}

/// The job table of `kernel`, shared by every exec agent on it. Hold the returned
/// handle in a binding and `lock()` it: `let table = jobs(kernel); let g = table.lock();`.
pub fn jobs(kernel: &Kernel) -> Arc<Jobs> {
    kernel.extension::<Jobs>("exec.jobs")
}

/// THE definition of a live job: its OS process has not exited.
///
/// ONE definition for everything that asks — mail, reflect's count,
/// `stop`/`interrupt`, `teardown`. The status STRING lags reality (a killed-but-
/// unreaped job reads `stopping` while its process is very much alive), and `clear`
/// is the only caller that legitimately wants the label.
#[must_use]
pub fn alive(j: &Job) -> bool {
    j.exit_code.is_none()
}

/// Any live process of this owner.
pub fn has_running_job(kernel: &Kernel, owner: &AgentId) -> bool {
    jobs(kernel)
        .lock()
        .values()
        .any(|j| &j.owner == owner && alive(j))
}

/// Any live process of this owner beside job `except`.
pub fn has_other_running_job(kernel: &Kernel, owner: &AgentId, except: TaskId) -> bool {
    jobs(kernel)
        .lock()
        .iter()
        .any(|((o, id), j)| o == owner && *id != except && alive(j))
}

/// A `status` snapshot. `full` adds the collected output.
///
/// `job_id` is the job's kernel TASK id, an INT — `cancel task_id=<job_id>` takes
/// the same number — so there is no separate `task_id` field to disagree with it.
pub fn snap(job_id: TaskId, j: &Job, full: bool) -> Value {
    let mut v = json!({
        "job_id": job_id.get(),
        "status": j.status,
        "exit_code": j.exit_code,
        "started_at": j.started_at,
        "lines": j.lines,
        "last_line": j.last_line,
        // WHAT ran — so a caller can re-issue this job verbatim.
        "command": j.command,
        "args": j.args,
        "pty": j.pty.is_some(),
    });
    if let Some(p) = &j.pty {
        let (cols, rows) = p.dims();
        v["cols"] = json!(cols);
        v["rows"] = json!(rows);
    }
    if full {
        v["cwd"] = j.cwd.clone();
    }
    v
}

/// The pump's own line counter, shared by the job's two pipes.
///
/// It lives HERE and not on the job row because the counter belongs to the pump that
/// reads both pipes, not to the row.
#[derive(Default)]
struct Counter {
    n: u64,
}

/// One pipe read into lines.
///
/// Chunk-by-chunk, not a line iterator: the raw chunk KEEPS its newline and is
/// appended verbatim to the collected text, a lone `\r` is data (only `\n` is
/// stripped for `line`/`last_line`), and a final line with no newline is collected
/// with no newline added. Invalid UTF-8 is REPLACED, not dropped, and the pipe keeps
/// draining past it. A line too long to keep is cut to its end
/// ([`crate::tail::cut_line`]): the monitors match it before that.
///
/// THE COMMAND'S EXIT IS NOT THE PIPE'S END: what it left running holds the pipe open.
/// Told of the exit (`exited`), it reads what the pipe holds then, all the command
/// printed, says so by dropping `drained`, and reads on until the pipe closes: a server
/// left running can go on printing, and its lines are read too.
async fn read_stream<R: tokio::io::AsyncRead + crate::sys::Held + Unpin>(
    reader: R,
    owner: AgentId,
    job_id: TaskId,
    stream: &'static str,
    kernel: Arc<Kernel>,
    counter: Arc<Mutex<Counter>>,
    (mut exited, drained): (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ),
) {
    let mut drained = Some(drained);
    let mut told = false;
    // once told: the bytes still to read of what the pipe held at the exit
    let mut left: Option<usize> = None;
    let mut rd = BufReader::with_capacity(PIPE_READ, reader);
    let mut pace = Pace::default();
    loop {
        // One line, assembled a buffered chunk at a time so the LIMIT is checked as
        // the data arrives — the whole point of it is that an unterminated stream is
        // never buffered without bound.
        let mut raw: Vec<u8> = Vec::new();
        // the bytes of its start already let go
        let mut lost = 0;
        let mut eof = false;
        loop {
            if left == Some(0) {
                // the command's last line, unterminated, goes out as a line first
                if !raw.is_empty() {
                    break;
                }
                left = None;
                pace.flush(&kernel, &owner).await;
                drop(drained.take());
            }
            // a held line goes out when its window closes, even while the program
            // prints nothing more (`fill_buf` is cancel safe: a lost race reads nothing)
            let due = pace.due();
            let window = async {
                match due {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let known = told;
            let read = tokio::select! {
                r = rd.fill_buf() => Some(r),
                () = window => None,
                _ = &mut exited, if !told => {
                    told = true;
                    None
                }
            };
            let Some(read) = read else {
                if told && !known {
                    left = rd.get_ref().held().map(|n| n + rd.buffer().len());
                } else {
                    pace.flush(&kernel, &owner).await;
                }
                continue;
            };
            let chunk = match read {
                Ok(c) => c,
                Err(_) => &[][..],
            };
            if chunk.is_empty() {
                eof = true;
                break;
            }
            let sep = chunk.iter().position(|b| *b == b'\n');
            let take = sep.map_or(chunk.len(), |i| i + 1);
            raw.extend_from_slice(&chunk[..take]);
            rd.consume(take);
            left = left.map(|n| n.saturating_sub(take));
            if raw.len() > LINE_LIMIT {
                let over = raw.len() - crate::tail::LINE_RING;
                raw.drain(..over);
                lost += over;
            }
            if sep.is_some() {
                break;
            }
        }
        if raw.is_empty() {
            pace.flush(&kernel, &owner).await;
            return;
        }
        let text = String::from_utf8_lossy(&raw).into_owned();
        let line = text.trim_end_matches('\n').to_string();
        crate::monitor::feed_line(&kernel, &owner, job_id, &line);
        let line = crate::tail::cut_line(line, lost);
        let n = {
            let mut c = counter.lock().expect("line counter poisoned");
            c.n += 1;
            c.n
        };
        // Touch the table only to WRITE. Reading our own row here would race the
        // `start` that is still holding the lock while spawn_task begins running us.
        {
            let table = jobs(&kernel);
            let mut g = table.lock();
            if let Some(j) = g.get_mut(&(owner.clone(), job_id)) {
                j.lines = n;
                j.last_line = line.clone();
                j.line_ring.add(n, stream, &line);
            }
        }
        // QUIET: watchers get it, the state stream does not (as a streaming
        // `part_delta`): every tap re-framed every line
        pace.offer(
            &kernel,
            &owner,
            json!({"type": "progress", "job_id": job_id.get(), "n": n, "line": line, "stream": stream}),
        )
        .await;
        if eof {
            pace.flush(&kernel, &owner).await;
            return;
        }
    }
}

/// One stream's `progress` pacing ([`PROGRESS_EVERY`]): when the last event went
/// out, and the newest line held since.
#[derive(Default)]
struct Pace {
    sent: Option<tokio::time::Instant>,
    held: Option<Value>,
}

impl Pace {
    /// When the held line is due; `None` when nothing is held.
    fn due(&self) -> Option<tokio::time::Instant> {
        self.held.as_ref()?;
        self.sent.map(|t| t + PROGRESS_EVERY)
    }

    /// A new line: out now when the window is open, else held in place of the last.
    async fn offer(&mut self, kernel: &Arc<Kernel>, owner: &AgentId, ev: Value) {
        let now = tokio::time::Instant::now();
        if self.sent.is_some_and(|t| now < t + PROGRESS_EVERY) {
            self.held = Some(ev);
            return;
        }
        self.held = None;
        self.sent = Some(now);
        kernel.emit_quiet(owner, ev).await;
    }

    /// The held line, out now (its window closed, or the stream ended).
    async fn flush(&mut self, kernel: &Arc<Kernel>, owner: &AgentId) {
        if let Some(ev) = self.held.take() {
            self.sent = Some(tokio::time::Instant::now());
            kernel.emit_quiet(owner, ev).await;
        }
    }
}

/// The pump's end of `start`'s hand-off — and the job's END GUARD, held by the
/// pump's future FROM ITS FORK.
///
/// The job's id is the pump's own task id, so it exists only after `spawn_task` has
/// forked the pump — and a forked task may already be running on another worker by
/// then. `start` files the row FIRST, announces the job, and only then hands the id
/// over ([`Filed`]), so the pump never looks for a row that is not there yet and never emits before `job_started`.
///
/// On EVERY way out of the pump — a return, an abort at an await point, or a cancel
/// that lands before the pump ever RAN (the kernel's task body takes a pending
/// cancel first and drops the future unpolled) — this guard is dropped, and once the
/// row was filed it tells the job's monitors the job ended and, unless the pump wrote
/// the real outcome itself ([`Ready::disarm`]), finalises the row and emits its
/// `job_done`. Without it the row
/// kept the label [`teardown`] left on it — `stopping`, with `exit_code: None` —
/// forever, and `clear` refuses `stopping` rows BY DESIGN, so the row was immortal and
/// the job could never be forgotten. A cancelled pump must finalise the row to
/// `stopped`; this guard is that guarantee, spelled as a `Drop`.
/// It lives in the pump's ARGUMENTS, never in its body: a body that never ran made
/// no guard.
pub struct Ready {
    rx: Option<tokio::sync::oneshot::Receiver<TaskId>>,
    id: Arc<OnceLock<TaskId>>,
    owner: AgentId,
    kernel: Arc<Kernel>,
    armed: bool,
}

/// `start`'s end of the hand-off: the id, given once the row is filed. Dropped
/// before [`Filed::go`] (the `start` dispatch died), the pump kills its child and
/// ends — finalising the row when [`Filed::filed`] named it.
pub struct Filed {
    tx: tokio::sync::oneshot::Sender<TaskId>,
    id: Arc<OnceLock<TaskId>>,
}

/// The hand-off between `start` and the pump of `owner`'s next job.
pub fn hand_off(kernel: &Arc<Kernel>, owner: &AgentId) -> (Filed, Ready) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let id = Arc::new(OnceLock::new());
    (
        Filed {
            tx,
            id: Arc::clone(&id),
        },
        Ready {
            rx: Some(rx),
            id,
            owner: owner.clone(),
            kernel: Arc::clone(kernel),
            armed: true,
        },
    )
}

impl Filed {
    /// The row `job_id` exists: the pump's end guard covers it from here.
    pub fn filed(&self, job_id: TaskId) {
        let _ = self.id.set(job_id);
    }

    /// The pump may run now: it looks for the row [`Filed::filed`] named.
    pub fn go(self) {
        if let Some(&id) = self.id.get() {
            let _ = self.tx.send(id);
        }
    }
}

impl Ready {
    /// Wait for the job's id. `None` only if `start` dropped its [`Filed`] before
    /// [`Filed::go`] — it has no refusal path after the fork, so that means the
    /// dispatch itself died. Nobody may then hold the process's id, so it is killed
    /// here rather than left running unowned (a child is spawned with
    /// `kill_on_drop(false)`); a row already filed is finalised by this guard's drop.
    pub async fn id(&mut self, child: &crate::sys::Child) -> Option<TaskId> {
        let id = if let Some(rx) = self.rx.take() {
            rx.await.ok()
        } else {
            None
        };
        if id.is_none() {
            if let Some(pid) = child.id() {
                crate::spawn::kill_session(pid as i32);
            }
        }
        id
    }

    /// The pump reached the end and wrote the REAL outcome itself.
    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        let Some(&job_id) = self.id.get() else {
            return; // no row was filed: nothing to finalise, no monitor to tell
        };
        crate::monitor::job_ended(&self.kernel, &self.owner, job_id);
        if !self.armed {
            return;
        }
        let key = (self.owner.clone(), job_id);
        let mut done = None;
        {
            let table = jobs(&self.kernel);
            let mut g = table.lock();
            if let Some(j) = g.get_mut(&key) {
                if j.exit_code.is_none() {
                    // `on_cancel` SIGKILLed the child before the abort; say so, and
                    // leave a label `clear` accepts.
                    j.status = "stopped".to_string();
                    j.exit_code = Some(crate::sys::KILLED_EXIT_CODE);
                }
                let mut ev = json!({"type": "job_done", "job_id": job_id.get(),
                                    "exit_code": j.exit_code, "ok": j.exit_code == Some(0)});
                if j.pty.is_none() {
                    ev["lines"] = json!(j.lines);
                    ev["last_line"] = json!(j.last_line);
                }
                done = Some(ev);
            }
        }
        // a `run` of the job is told it ended
        settle_run(&self.kernel, &key.0, key.1);
        // and so is whoever watches: a cancelled job ends with a `job_done` like any other
        // (outside a runtime, at its shutdown, nothing is left to watch)
        if let (Some(ev), Ok(_)) = (done, tokio::runtime::Handle::try_current()) {
            let (k, owner) = (Arc::clone(&self.kernel), key.0.clone());
            self.kernel.spawn_task(&key.0, "job_done", async move {
                k.emit(&owner, ev).await;
            });
        }
    }
}

/// The job's task-table body: read both pipes, and at the command's exit settle the job
/// and emit `job_done`. It reads on while a process the command left holds a pipe.
pub async fn pump(
    owner: AgentId,
    mut ready: Ready,
    mut child: crate::sys::Child,
    kernel: Arc<Kernel>,
) {
    let Some(job_id) = ready.id(&child).await else {
        return;
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // ONE counter across both pipes, held by the PUMP: `n` is a single monotonic
    // sequence over stdout and stderr.
    let counter = Arc::new(Mutex::new(Counter::default()));
    let (out_exited, out_told) = tokio::sync::oneshot::channel();
    let (err_exited, err_told) = tokio::sync::oneshot::channel();
    let (out_drained, out_read) = tokio::sync::oneshot::channel();
    let (err_drained, err_read) = tokio::sync::oneshot::channel();
    let end = async {
        // the end guard goes with the job's end, not with the pipes'
        let mut ready = ready;
        // a signal death is `-signal`, not `None`.
        let code = child.wait().await.ok().and_then(exit_code);
        let _ = (out_exited.send(()), err_exited.send(()));
        let _ = (out_read.await, err_read.await);
        ready.disarm();
        let (lines, last_line) = {
            let table = jobs(&kernel);
            let mut g = table.lock();
            match g.get_mut(&(owner.clone(), job_id)) {
                None => (0, String::new()),
                Some(j) => {
                    j.exit_code = code;
                    j.status = if j.status == "stopping" {
                        "stopped".to_string()
                    } else if code == Some(0) {
                        "done".to_string()
                    } else {
                        "failed".to_string()
                    };
                    (j.lines, j.last_line.clone())
                }
            }
        };
        settle_run(&kernel, &owner, job_id);
        let done = json!({"type": "job_done", "job_id": job_id.get(), "exit_code": code,
                          "ok": code == Some(0), "lines": lines, "last_line": last_line});
        kernel.emit(&owner, done).await;
    };
    tokio::join!(
        end,
        async {
            if let Some(s) = stdout {
                read_stream(
                    s,
                    owner.clone(),
                    job_id,
                    "stdout",
                    Arc::clone(&kernel),
                    Arc::clone(&counter),
                    (out_told, out_drained),
                )
                .await;
            }
        },
        async {
            if let Some(s) = stderr {
                read_stream(
                    s,
                    owner.clone(),
                    job_id,
                    "stderr",
                    Arc::clone(&kernel),
                    Arc::clone(&counter),
                    (err_told, err_drained),
                )
                .await;
            }
        }
    );
}

/// The exit status, or `-N` when a signal killed it.
///
/// `ExitStatus::code()` answers `None` for a signal death, which read as "still
/// running" everywhere liveness is `exit_code.is_none()` and lost the cause of death
/// from `job_done`.
pub fn exit_code(s: std::process::ExitStatus) -> Option<i32> {
    crate::sys::exit_code(s)
}

/// SIGKILL one job: its whole SESSION — the command and everything it launched
/// (a pipe job's `server &`, a PTY shell's background jobs). Every job leads its
/// own session (`spawn`), so this never reaches the kernel. Of a job already ended it
/// kills what the command left running. Returns whether the job's own process, or
/// anything an ended one left, was signalled.
pub fn kill(j: &Job) -> bool {
    if alive(j) {
        crate::spawn::kill_session(j.pid as i32)
    } else {
        crate::sys::kill_rest(j.pid as i32)
    }
}

/// Interrupt one job — its Ctrl-C: typed at a PTY job's terminal; to a pipe job's
/// process group, a SIGINT (on Windows a CTRL_BREAK). Returns whether it was delivered.
pub fn interrupt(j: &Job) -> bool {
    crate::sys::interrupt(j.pid, j.pty.as_deref().map(crate::pty::Pty::master))
}

/// SIGKILL the job's whole session and ask the relay to stop.
/// Idempotent; every death path (`stop`, `cancel`, `on_delete`) goes through here.
pub fn teardown(j: &mut Job) {
    if alive(j) {
        j.status = "stopping".to_string();
    }
    // Best effort: an already-reaped pid is not an error.
    kill(j);
    // SIGNAL, never `ctrl.abort()`. Aborting drops `serve` at its await point, so
    // the proxy/watcher release that runs after its read loop is skipped and every
    // `_xbw_*`/`_xbself_*` id the job held leaks — watcher rows, live mpsc senders
    // in `kernel.inboxes`, and detached drain tasks. `notify_one` leaves a permit
    // if the relay is mid-`send`, so the signal is never missed.
    j.stop.notify_one();
}

/// TEST ONLY: what a job printed on `stream`, from its line ring — one line per
/// entry, each with its newline (the ring keeps lines, not raw text).
#[cfg(any(test, feature = "test-support"))]
pub fn printed(kernel: &Kernel, owner: &AgentId, done: &Value, stream: &str) -> String {
    let jid = TaskId(done["job_id"].as_i64().expect("job_done names its job"));
    jobs(kernel)
        .lock()
        .get(&(owner.clone(), jid))
        .map(|j| {
            j.line_ring
                .rows(stream)
                .iter()
                .map(|(_, _, l)| format!("{l}\n"))
                .collect()
        })
        .unwrap_or_default()
}
