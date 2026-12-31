//! PTY jobs — a terminal is a JOB of exec_bridge (terminal_backend merged in).
//!
//! `start pty={cols,rows}`
//! spawns through the same gate and the same spawner ([`crate::spawn::spawn_pty`]);
//! the job streams `output` events and is driven with `write` / `resize` / `ack` /
//! `output` / `paste_image`. terminal_backend's robustness, ported onto the job
//! table: incremental UTF-8 decode (a multi-byte char split across reads is not
//! `<?>` litter), writes in FULL and serialized per job (a bracketed paste is never
//! truncated or interleaved), a bounded scrollback RING for re-attach, and VSCode's
//! flow control (once a viewer acks the job's output, the reader pauses past
//! [`HIGH_WATERMARK`] unacked chars; its `ack` resumes it under
//! [`LOW_WATERMARK`], and so does a watcher of the agent leaving).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use fantastic_bundle::py_splitlines;
use fantastic_kernel::refusal::{bad, refusal, with, NOT_FOUND, TRANSPORT_ERROR};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

use crate::jobs;
use crate::sys;
use crate::{JobRef, Mime};

/// The scrollback ring a re-attaching client replays.
pub const PTY_RING: usize = 256 * 1024;
/// Pause the reader past this many unacked chars (VSCode's constant).
pub const HIGH_WATERMARK: usize = 100_000;
/// Resume it once acks drain the backlog below this.
pub const LOW_WATERMARK: usize = 5_000;
/// A pasted image's size cap.
pub const MAX_PASTE_IMAGE: usize = 5 * 1024 * 1024;
/// One PTY job's terminal: the master end and its mutable state.
pub struct Pty {
    master: sys::PtyMaster,
    st: Mutex<PtyInner>,
    /// Woken by `ack` when the backlog drains — the PUMP re-reads, in its own task.
    wake: tokio::sync::Notify,
    /// Serializes writes: two interleaved `write_all`s would corrupt a bracketed paste.
    write_lock: tokio::sync::Mutex<()>,
}

struct PtyInner {
    cols: u16,
    rows: u16,
    ring: VecDeque<String>,
    ring_bytes: usize,
    /// Lines the ring already dropped from its front.
    ring_dropped: u64,
    unacked: usize,
    paused: bool,
    /// No viewer has acked since the job started or was last replayed: until one does,
    /// the backlog does not pause the reader. A watcher of the agent need not take this
    /// job's output, and a replay's own counts are not its viewer's to ack yet.
    grace: bool,
    eof: bool,
    decoder: encoding_rs::Decoder,
    paste_dir: Option<PathBuf>,
}

impl Pty {
    /// Wrap a fresh master at the size it was opened with.
    pub fn new(master: sys::PtyMaster, cols: u16, rows: u16) -> Arc<Self> {
        Arc::new(Self {
            master,
            st: Mutex::new(PtyInner {
                cols,
                rows,
                ring: VecDeque::new(),
                ring_bytes: 0,
                ring_dropped: 0,
                unacked: 0,
                paused: false,
                grace: true,
                eof: false,
                decoder: encoding_rs::UTF_8.new_decoder_without_bom_handling(),
                paste_dir: None,
            }),
            wake: tokio::sync::Notify::new(),
            write_lock: tokio::sync::Mutex::new(()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, PtyInner> {
        self.st.lock().expect("pty poisoned")
    }

    /// The ring's text NOW and how many lines it lost before it — what `tail`/`grep`
    /// read on a PTY job.
    pub fn ring_text(&self) -> (String, u64) {
        let g = self.lock();
        (g.ring.iter().map(String::as_str).collect(), g.ring_dropped)
    }

    /// `(cols, rows)` — for `status`.
    pub fn dims(&self) -> (u16, u16) {
        let g = self.lock();
        (g.cols, g.rows)
    }

    /// The master end — what [`crate::jobs::interrupt`] types a Ctrl-C into where
    /// the OS interrupts a terminal job through its console.
    pub fn master(&self) -> &sys::PtyMaster {
        &self.master
    }
}

/// THE JOB'S TASK for a PTY job. It owns the reader — reading
/// HERE, never in a verb's dispatch, keeps every `output` emit in the job's own
/// context — pauses it past a viewer's high-water mark until an `ack` wakes it, and
/// settles the job at the command's exit with `job_done`. It reads on while a process
/// the command left holds the terminal. Each read is marked on `printed`, which closes
/// with this task.
pub async fn pump(
    owner: AgentId,
    mut ready: jobs::Ready,
    mut child: sys::Child,
    pty: Arc<Pty>,
    printed: tokio::sync::watch::Sender<()>,
    kernel: Arc<Kernel>,
) {
    // The job's id is this task's own id, sent once `start` has filed the row.
    let Some(job_id) = ready.id(&child).await else {
        return;
    };
    // dropped at the job's end: it tells the monitors
    let mut ready = Some(ready);
    let mut buf = vec![0u8; 4096];
    // the command's exit, once seen, and its code
    let mut exited: Option<Option<i32>> = None;
    // each watcher of the agent that leaves; `None` once the agent itself is gone
    let mut left = kernel.watchers_left(&owner);
    loop {
        // THE COMMAND'S EXIT IS NOT THE TERMINAL'S END: what it left running may hold
        // the terminal open. The job ends once all the command printed is read.
        if let Some(code) = exited {
            if !pty.master.held() {
                if let Some(ready) = ready.take() {
                    end(&owner, job_id, ready, code, &pty, &kernel).await;
                }
            }
        }
        // no viewer's backlog holds a command that has exited
        let paused = exited.is_none() && pty.lock().paused;
        let read = tokio::select! {
            r = pty.master.read(&mut buf), if !paused => Some(r),
            () = pty.wake.notified(), if paused => None,
            gone = watcher_left(&mut left) => {
                // A WATCHER LEFT, and it may be the viewer that acked: a page that closed
                // or a connection that dropped acks no more. What is printed is owed to no
                // one until a viewer acks again, as after a replay.
                if gone {
                    let mut g = pty.lock();
                    g.unacked = 0;
                    g.grace = true;
                    g.paused = false;
                } else {
                    left = None;
                }
                None
            }
            s = child.wait(), if exited.is_none() => {
                exited = Some(s.ok().and_then(jobs::exit_code));
                None
            }
        };
        let n = match read {
            None => continue,
            // EOF, or EIO once the child closed the slave: the program is done.
            Some(Ok(0) | Err(_)) => {
                pty.lock().eof = true;
                break;
            }
            Some(Ok(n)) => n,
        };
        let (text, past_high) = {
            let mut g = pty.lock();
            let mut out =
                String::with_capacity(g.decoder.max_utf8_buffer_length(n).unwrap_or(n * 3 + 4));
            let _ = g.decoder.decode_to_string(&buf[..n], &mut out, false);
            let returned = g.ring.back().is_some_and(|t| t.ends_with('\r'));
            one_return(&mut out, returned);
            if out.is_empty() {
                continue;
            }
            ring_add(&mut g, &out);
            g.unacked += out.chars().count();
            (out, g.unacked > HIGH_WATERMARK && !g.grace)
        };
        // The viewer that acked has left: with nothing mirroring the job nobody is there
        // to ack, and what is printed is owed to no one until another does.
        if past_high && !kernel.has_watchers(&owner).await {
            let mut g = pty.lock();
            g.unacked = 0;
            g.grace = true;
        }
        {
            let mut g = pty.lock();
            if g.unacked > HIGH_WATERMARK && !g.grace {
                g.paused = true;
            }
        }
        printed.send_replace(());
        crate::monitor::feed_text(&kernel, &owner, job_id, &text);
        kernel
            .emit(
                &owner,
                json!({"type": "output", "job_id": job_id.get(), "data": text}),
            )
            .await;
    }
    if let Some(ready) = ready.take() {
        let code = match exited {
            Some(code) => code,
            None => child.wait().await.ok().and_then(jobs::exit_code),
        };
        end(&owner, job_id, ready, code, &pty, &kernel).await;
    }
}

/// Until a watcher of the job's agent leaves (`true`), or the agent is gone (`false`);
/// never, once it is.
async fn watcher_left(left: &mut Option<tokio::sync::watch::Receiver<u64>>) -> bool {
    match left {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

/// THE JOB ENDED with `code`: its row finalised, its caller told, `job_done` out.
async fn end(
    owner: &AgentId,
    job_id: fantastic_kernel::TaskId,
    mut ready: jobs::Ready,
    code: Option<i32>,
    pty: &Pty,
    kernel: &Arc<Kernel>,
) {
    ready.disarm();
    {
        let table = jobs::jobs(kernel);
        let mut g = table.lock();
        if let Some(j) = g.get_mut(&(owner.clone(), job_id)) {
            j.exit_code = code;
            j.status = if j.status == "stopping" {
                "stopped".to_string()
            } else if code == Some(0) {
                "done".to_string()
            } else {
                "failed".to_string()
            };
        }
    }
    let pasted = pty.lock().paste_dir.take();
    if let Some(dir) = pasted {
        let _ = fantastic_fs::off(move || fantastic_fs::remove(&dir, "", true)).await;
    }
    jobs::settle_run(kernel, owner, job_id);
    kernel
        .emit(
            owner,
            json!({"type": "job_done", "job_id": job_id.get(), "exit_code": code,
                   "ok": code == Some(0)}),
        )
        .await;
}

/// A terminal sends `\r\n` for a program's `\n`. A program that writes `\r\n` itself gets
/// `\r\r\n`, and so does any on macOS now and then, where the buffer fills at the return. A
/// return right after a return moves nothing, but the split into lines takes it for an empty
/// line: it is left out. `returned`: the text before this one ended in a return.
fn one_return(text: &mut String, mut returned: bool) {
    text.retain(|c| {
        let again = returned && c == '\r';
        returned = c == '\r';
        !again
    });
}

fn ring_add(g: &mut PtyInner, text: &str) {
    g.ring.push_back(text.to_string());
    g.ring_bytes += text.len();
    while g.ring_bytes > PTY_RING {
        match g.ring.pop_front() {
            Some(mut old) => {
                g.ring_bytes -= old.len();
                // The line still held at the cut is not lost, and a `\r\n` cut in two ends
                // one line: count the lines up to the next char, less the one it is on.
                old.push(g.ring.front().and_then(|t| t.chars().next()).unwrap_or(' '));
                g.ring_dropped += py_splitlines(&old).len() as u64 - 1;
            }
            None => break,
        }
    }
}

/// Write the FULL buffer to the master: a write short-writes when the tty buffer
/// is full; one unchecked write drops the tail — a bracketed paste then loses its
/// end marker and the shell sticks in paste mode. Loop until every byte lands.
async fn write_all(pty: &Pty, data: &[u8]) -> std::io::Result<usize> {
    let mut written = 0;
    while written < data.len() {
        written += pty.master.write(&data[written..]).await?;
    }
    Ok(written)
}

/// `(pty, None)` for a live PTY job this agent owns, or the refusal.
fn pty_job(verb: &str, kernel: &Kernel, owner: &AgentId, jid: &JobRef) -> Result<Arc<Pty>, Value> {
    let table = jobs::jobs(kernel);
    let g = table.lock();
    let Some(job) = jid.find(&g, owner) else {
        return Err(crate::no_such_job(jid));
    };
    let Some(pty) = job.pty.clone() else {
        return Err(bad(verb, "job_id", crate::REFUSALS.text("pty_job_started")));
    };
    if !jobs::alive(job) || pty.lock().eof {
        let mut v = refusal(
            NOT_FOUND,
            crate::REFUSALS.render("job_ended_pty", &[("job", &jid.id.0.to_string())]),
        );
        with(&mut v, "job_id", json!(jid.id.0));
        return Err(v);
    }
    Ok(pty)
}

/// `write {job_id, data | bytes}` — keystrokes / paste. `bytes` is written
/// VERBATIM (a trailing Enter rides `bytes`, which is never trimmed, where a
/// scalar like `data` is read as text); `raw` is the binary body when `bytes` rode the binary
/// channel.
pub async fn write_reply(
    kernel: &Kernel,
    owner: &AgentId,
    job_id: i64,
    data: Option<&str>,
    bytes: Option<&str>,
    raw: Option<&[u8]>,
) -> Value {
    let pty = match pty_job("write", kernel, owner, &JobRef::of(job_id)) {
        Ok(p) => p,
        Err(e) => return e,
    };
    if data.is_some() == (raw.is_some() || bytes.is_some()) {
        return bad("write", "data", crate::REFUSALS.text("one_of_data"));
    }
    let buf: Vec<u8> = match (raw, bytes, data) {
        (Some(r), _, _) => r.to_vec(),
        (None, Some(b), _) => b.as_bytes().to_vec(),
        (None, None, Some(d)) => d.as_bytes().to_vec(),
        (None, None, None) => Vec::new(),
    };
    let _guard = pty.write_lock.lock().await;
    match write_all(&pty, &buf).await {
        Ok(n) => json!({"written": n}),
        Err(e) => refusal(
            TRANSPORT_ERROR,
            crate::REFUSALS.render("write_failed", &[("e", &e.to_string())]),
        ),
    }
}

/// `resize {job_id, cols, rows}`.
pub fn resize_reply(kernel: &Kernel, owner: &AgentId, job_id: i64, cols: u16, rows: u16) -> Value {
    let pty = match pty_job("resize", kernel, owner, &JobRef::of(job_id)) {
        Ok(p) => p,
        Err(e) => return e,
    };
    {
        let mut g = pty.lock();
        g.cols = cols;
        g.rows = rows;
    }
    if let Err(e) = pty.master.resize(cols, rows) {
        return refusal(
            TRANSPORT_ERROR,
            crate::REFUSALS.render("resize_failed", &[("e", &e.to_string())]),
        );
    }
    json!({"resized": true, "cols": cols, "rows": rows})
}

/// `ack {job_id, chars}` — flow control.
pub fn ack_reply(kernel: &Kernel, owner: &AgentId, job_id: i64, chars: u64) -> Value {
    let pty = match pty_job("ack", kernel, owner, &JobRef::of(job_id)) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let (unacked, paused) = {
        let mut g = pty.lock();
        // the grace ends at a viewer's first ack
        g.grace = false;
        g.unacked = g
            .unacked
            .saturating_sub(usize::try_from(chars).unwrap_or(usize::MAX));
        if g.paused && g.unacked < LOW_WATERMARK {
            g.paused = false;
            // the pump re-reads in the job's own context
            pty.wake.notify_one();
        }
        (g.unacked, g.paused)
    };
    json!({"unacked": unacked, "paused": paused})
}

/// `output {job_id, max_bytes?}` — the ring, for a client re-attaching.
pub fn output_reply(
    kernel: &Kernel,
    owner: &AgentId,
    job_id: i64,
    max_bytes: Option<u64>,
) -> Value {
    let jid = JobRef::of(job_id);
    let table = jobs::jobs(kernel);
    let g = table.lock();
    let Some(job) = jid.find(&g, owner) else {
        return crate::no_such_job(&jid);
    };
    let Some(pty) = job.pty.clone() else {
        return bad("output", "job_id", crate::REFUSALS.text("pty_job_output"));
    };
    drop(g);
    let mut text: String = {
        let mut g = pty.lock();
        // The replay hands this viewer everything so far: what a gone viewer
        // streamed but never acked is owed to no one, so the backlog clears and
        // the reader resumes.
        g.unacked = 0;
        g.grace = true;
        if g.paused {
            g.paused = false;
            // the pump re-reads in the job's own context
            pty.wake.notify_one();
        }
        g.ring.iter().map(String::as_str).collect()
    };
    if let Some(mb) = max_bytes {
        let mb = usize::try_from(mb).unwrap_or(usize::MAX);
        if mb < text.len() {
            // the BYTES are sliced and a char cut
            // at the front is dropped, never shown as litter.
            let mut start = text.len() - mb;
            while start < text.len() && !text.is_char_boundary(start) {
                start += 1;
            }
            text = text[start..].to_string();
        }
    }
    let shown = jid.id.0;
    json!({
        "job_id": jid.id.0,
        "output": text,
        "origin": crate::REFUSALS.render(
            "output_origin",
            &[("owner", &owner.to_string()), ("shown", &shown.to_string())],
        ),
    })
}

/// `paste_image` on the TEXT channel: there are no bytes to paste — the job is
/// checked first, then `data` refuses.
pub fn paste_image_text(kernel: &Kernel, owner: &AgentId, job_id: i64) -> Value {
    match pty_job("paste_image", kernel, owner, &JobRef::of(job_id)) {
        Ok(_) => bad("paste_image", "data", crate::REFUSALS.text("raw_bytes")),
        Err(e) => e,
    }
}

/// The pasted image as a file of the terminal's scratch folder, made with the first one.
fn pasted(pty: &Pty, owner: &AgentId, mime: Mime, data: &[u8]) -> Result<PathBuf, String> {
    let known = pty.lock().paste_dir.clone();
    let dir = match known {
        Some(d) => d,
        None => {
            let made =
                sys::mkdtemp(&format!("fantastic_paste_{owner}_")).map_err(|e| e.to_string())?;
            // two first pastes at once: one folder stays
            let kept = pty
                .lock()
                .paste_dir
                .get_or_insert_with(|| made.clone())
                .clone();
            if kept != made {
                let _ = fantastic_fs::remove(&made, "", true);
            }
            kept
        }
    };
    let name = format!("paste_{}.{}", crate::rand_hex8(), mime.ext());
    // The scratch dir is a system temp dir (outside cwd by design) — written
    // through `fs`, the one disk module.
    fantastic_fs::write_bytes(&dir, &name, data, false, None)?;
    Ok(dir.join(&name))
}

/// `paste_image {job_id, data:bytes, mime}` — the BINARY channel: `data` IS the blob.
pub async fn paste_image_reply(
    kernel: &Kernel,
    owner: &AgentId,
    job_id: i64,
    mime: Mime,
    data: &[u8],
) -> Value {
    let pty = match pty_job("paste_image", kernel, owner, &JobRef::of(job_id)) {
        Ok(p) => p,
        Err(e) => return e,
    };
    if data.len() > MAX_PASTE_IMAGE {
        return bad(
            "paste_image",
            "data",
            &crate::REFUSALS.render("at_most", &[("max", &MAX_PASTE_IMAGE.to_string())]),
        );
    }
    let failed = |e: &str| {
        refusal(
            TRANSPORT_ERROR,
            crate::REFUSALS.render("paste_failed", &[("e", e)]),
        )
    };
    let (at, by, image) = (Arc::clone(&pty), owner.clone(), data.to_vec());
    let path = match fantastic_fs::off(move || pasted(&at, &by, mime, &image)).await {
        Ok(p) => p.to_string_lossy().to_string(),
        Err(e) => return failed(&e),
    };
    let _guard = pty.write_lock.lock().await;
    // the path at the cursor with a trailing space, no newline — pasting must not submit
    if let Err(e) = write_all(&pty, format!("{path} ").as_bytes()).await {
        return refusal(
            TRANSPORT_ERROR,
            crate::REFUSALS.render("paste_failed", &[("e", &e.to_string())]),
        );
    }
    json!({"path": path, "bytes": data.len()})
}
