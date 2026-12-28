//! A terminal is a PTY JOB (terminal_backend merged in), plus the record-owned environment
//! (`the_kernel_env_reaches_a_child_only_by_name`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fantastic_kernel::{Agent, AgentId, Item, Kernel};
use serde_json::{json, Map, Value};
use tempfile::TempDir;

use crate::{ExecBridgeBundle, HANDLER_MODULE};
use fantastic_exec::sys::ENTER;

/// A tiny program that proves it sits on a terminal: its stdin is a tty, TERM is
/// set, the window size is the one asked for, and a typed line reaches it. A
/// resize is announced where the OS signals one (SIGWINCH), by a plain write: the signal may
/// come inside a `print`, which cannot be entered twice.
const CHILD: &str = "import os,sys,signal
def size():
    return tuple(os.get_terminal_size(1))
if hasattr(signal, 'SIGWINCH'):
    signal.signal(signal.SIGWINCH, lambda *a: os.write(1, b'WINCH %d %d\\n' % size()))
print('TTY', os.isatty(0), os.environ.get('TERM'), flush=True)
print('SIZE %d %d' % size(), flush=True)
line = sys.stdin.readline()
print('GOT', line.strip(), flush=True)
";

fn python() -> Option<PathBuf> {
    which::which("python3").ok()
}

async fn kernel_with(tmp: &TempDir, id: &str, extra: Value) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, ExecBridgeBundle);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let mut create = json!({
        "type": "create_agent", "parent_id": "kernel", "id": id,
        "handler_module": HANDLER_MODULE,
        "cwd": tmp.path().to_string_lossy(), "allowed": [".*"],
    });
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        create[k] = v;
    }
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], json!(id), "{r}");
    kernel
}

async fn call(kernel: &Arc<Kernel>, id: &str, p: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(AgentId::from(id), p)])
        .await
        .remove(0)
        .result
}

/// `start` acks at once with its job (#839): the job it started, as
/// [`crate::tests::started`] reads it.
async fn start_call(kernel: &Arc<Kernel>, id: &str, p: Value) -> Value {
    crate::tests::started(kernel, &AgentId::from(id), p).await
}

/// Collect `output` text until `pred`, returning it.
async fn output_until(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    pred: impl Fn(&str) -> bool,
) -> String {
    let mut text = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !pred(&text) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out; got {text:?}"
        );
        if let Ok(Some(item)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            if item.payload["type"] == "output" {
                text.push_str(item.payload["data"].as_str().unwrap_or(""));
            }
        }
    }
    text
}

async fn next_of(rx: &mut fantastic_kernel::inbox::InboxReceiver, ty: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        assert!(tokio::time::Instant::now() < deadline, "no {ty}");
        if let Ok(Some(item)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            if item.payload["type"] == ty {
                return item.into_payload();
            }
        }
    }
}

async fn start(kernel: &Arc<Kernel>, id: &str, py: &Path) -> i64 {
    let r = start_call(
        kernel,
        id,
        json!({"type": "start", "command": py.to_string_lossy(), "args": ["-c", CHILD],
               "pty": {"cols": 91, "rows": 37}}),
    )
    .await;
    assert_eq!(r["pty"], json!(true), "{r}");
    r["job_id"].as_i64().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pty_job_runs_on_a_terminal_and_takes_keystrokes() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_a", json!({})).await;
    let mut rx = k.ensure_inbox(&AgentId::from("term_a"));
    let jid = start(&k, "term_a", &py).await;
    let text = output_until(&mut rx, |t| t.contains("SIZE")).await;
    assert!(text.contains("TTY True xterm-256color"), "{text}");
    assert!(text.contains("SIZE 91 37"), "{text}");
    let w = call(
        &k,
        "term_a",
        json!({"type": "write", "job_id": jid, "data": format!("hello{ENTER}")}),
    )
    .await;
    assert_eq!(w, json!({"written": 6}));
    output_until(&mut rx, |t| t.contains("GOT hello")).await;
    let done = next_of(&mut rx, "job_done").await;
    assert_eq!(
        done,
        json!({"type": "job_done", "job_id": jid, "exit_code": 0, "ok": true})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resize_reaches_the_program_and_status_reports_it() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_r", json!({})).await;
    let mut rx = k.ensure_inbox(&AgentId::from("term_r"));
    let jid = start(&k, "term_r", &py).await;
    output_until(&mut rx, |t| t.contains("SIZE")).await;
    let r = call(
        &k,
        "term_r",
        json!({"type": "resize", "job_id": jid, "cols": 120, "rows": 40}),
    )
    .await;
    assert_eq!(r, json!({"resized": true, "cols": 120, "rows": 40}));
    // SIGWINCH is unix's: a Windows console program is not signalled a resize.
    #[cfg(unix)]
    output_until(&mut rx, |t| t.contains("WINCH 120 40")).await;
    let snap = call(&k, "term_r", json!({"type": "status", "job_id": jid})).await;
    let s = &snap["jobs"][0];
    assert_eq!(
        (&s["pty"], &s["cols"], &s["rows"]),
        (&json!(true), &json!(120), &json!(40)),
        "{snap}"
    );
    assert!(
        s.get("stdout").is_none(),
        "a PTY job has no stdout/stderr split: {snap}"
    );
    call(
        &k,
        "term_r",
        json!({"type": "write", "job_id": jid, "data": format!("x{ENTER}")}),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn output_replays_the_ring_for_a_client_that_re_attaches() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_o", json!({})).await;
    let mut rx = k.ensure_inbox(&AgentId::from("term_o"));
    let jid = start(&k, "term_o", &py).await;
    output_until(&mut rx, |t| t.contains("SIZE")).await;
    // the ring once the guest's last line is all in, its end too (it then waits on
    // input and prints nothing more): waited on that content, not on a quiet spell
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let ring = loop {
        let now = call(&k, "term_o", json!({"type": "output", "job_id": jid})).await;
        let now = now["output"].as_str().unwrap().to_string();
        if now.contains("SIZE 91 37") && now.ends_with('\n') {
            break now;
        }
        assert!(tokio::time::Instant::now() < deadline, "{now:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(
        ring.contains("TTY True") && ring.contains("SIZE 91 37"),
        "{ring}"
    );
    let tail = call(
        &k,
        "term_o",
        json!({"type": "output", "job_id": jid, "max_bytes": 8}),
    )
    .await;
    let tail = tail["output"].as_str().unwrap();
    assert!(tail.len() <= 8 && ring.ends_with(tail), "{tail:?}");
    call(
        &k,
        "term_o",
        json!({"type": "write", "job_id": jid, "data": format!("x{ENTER}")}),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pty_job_is_gated_like_any_start_and_its_verbs_want_a_pty_job() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(
        &tmp,
        "term_g",
        // the shell-joined line, the interpreter's path regex-escaped (a Windows
        // path's `\` is a regex escape)
        json!({"allowed": [format!(
            "{} -c .*",
            fancy_regex::escape(&crate::shlex_join(&[py.to_string_lossy().to_string()]))
        )]}),
    )
    .await;
    let r = start_call(&k, "term_g", json!({"type": "start", "command": "/bin/sh", "args": ["-i"], "pty": {"cols": 80, "rows": 24}}))
    .await;
    assert_eq!(r["reason"], "unauthorized", "{r}");
    let r = start_call(&k, "term_g", json!({"type": "start", "command": py.to_string_lossy(), "args": ["-c", "0"], "pty": {"cols": 0, "rows": 24}}))
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    let r = call(
        &k,
        "term_g",
        json!({"type": "write", "job_id": 999_999, "data": "x"}),
    )
    .await;
    assert_eq!(r["reason"], "not_found", "{r}");
    let pipe = start_call(
        &k,
        "term_g",
        json!({"type": "start", "command": py.to_string_lossy(), "args": ["-c", "input()"]}),
    )
    .await;
    let r = call(
        &k,
        "term_g",
        json!({"type": "write", "job_id": pipe["job_id"], "data": "x"}),
    )
    .await;
    assert_eq!(
        (&r["reason"], &r["arg"]),
        (&json!("bad_arg"), &json!("job_id")),
        "{r}"
    );
    call(
        &k,
        "term_g",
        json!({"type": "stop", "job_id": pipe["job_id"]}),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paste_image_types_a_saved_path() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_p", json!({})).await;
    let mut rx = k.ensure_inbox(&AgentId::from("term_p"));
    let jid = start(&k, "term_p", &py).await;
    output_until(&mut rx, |t| t.contains("SIZE")).await;
    // The mime is the caller's to state — never guessed.
    let item = Item::new(
        AgentId::from("term_p"),
        json!({"type": "paste_image", "job_id": jid}),
    )
    .with_binary_key("data", b"\x89PNG".to_vec());
    let r = fantastic_kernel::test_support::send_settled(&k, vec![item])
        .await
        .remove(0)
        .result;
    assert_eq!(
        (&r["reason"], &r["arg"]),
        (&json!("missing_arg"), &json!("mime")),
        "{r}"
    );
    let item = Item::new(
        AgentId::from("term_p"),
        json!({"type": "paste_image", "job_id": jid, "mime": "image/png"}),
    )
    .with_binary_key("data", b"\x89PNG....".to_vec());
    let r = fantastic_kernel::test_support::send_settled(&k, vec![item])
        .await
        .remove(0)
        .result;
    assert_eq!(r["bytes"], json!(8), "{r}");
    let path = r["path"].as_str().unwrap().to_string();
    assert!(path.ends_with(".png"), "{r}");
    call(
        &k,
        "term_p",
        json!({"type": "write", "job_id": jid, "data": ENTER}),
    )
    .await;
    let text = output_until(&mut rx, |t| t.contains("GOT") && t.contains(".png")).await;
    assert!(text.contains(&path), "{text}");
}

/// The kernel's environment reaches a child only by NAME (`inherit_env`); `["*"]`
/// is the operator's wildcard; nothing is inherited by default.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kernel_env_reaches_a_child_only_by_name() {
    std::env::set_var("FT_SECRET_RS", "s3cret");
    std::env::set_var("FT_OPEN_RS", "open");
    let (command, args) = fantastic_exec::sys::print_env_job();
    for (id, inherit, want) in [
        ("env_bare", Value::Null, "none/none"),
        ("env_named", json!(["FT_OPEN_RS"]), "none/open"),
        ("env_all", json!(["*"]), "s3cret/open"),
    ] {
        let tmp = TempDir::new().unwrap();
        let extra = if inherit.is_null() {
            json!({})
        } else {
            json!({"inherit_env": inherit})
        };
        let k = kernel_with(&tmp, id, extra).await;
        let mut rx = k.ensure_inbox(&AgentId::from(id));
        start_call(
            &k,
            id,
            json!({"type": "start", "command": command, "args": args}),
        )
        .await;
        let done = next_of(&mut rx, "job_done").await;
        // a console program on Windows ends its line with `\r\n`
        let printed = fantastic_exec::jobs::printed(&k, &AgentId::from(id), &done, "stdout");
        assert_eq!(
            json!(printed.replace("\r\n", "\n")),
            json!(format!("{want}\n")),
            "{id}: {done}"
        );
    }
}

/// A leg with no `cwd` runs nothing — where a command runs is never guessed.
#[tokio::test]
async fn a_leg_with_no_cwd_runs_nothing() {
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "nocwd", json!({"cwd": null})).await;
    let r = start_call(
        &k,
        "nocwd",
        json!({"type": "start", "command": "/bin/sh", "args": ["-c", "true"]}),
    )
    .await;
    assert_eq!(
        (&r["reason"], &r["arg"]),
        (&json!("missing_arg"), &json!("cwd")),
        "{r}"
    );
}

/// The processes in the job `leader` leads, other than the leader: its session
/// on unix, its Job Object on Windows.
fn in_session(leader: u32) -> Vec<u32> {
    fantastic_exec::sys::job_members(leader)
}

/// Is `pid` a process that can still run? A killed process nobody has reaped yet
/// (a zombie: its parent is a dead shell and init has not collected it, or the
/// pump has not yet awaited the leader) still answers `kill(pid, 0)`, but it is
/// dead — so on Linux a zombie does not count.
fn exists(pid: u32) -> bool {
    fantastic_kernel::lock::pid_alive(pid) && !is_zombie(pid)
}

/// `/proc/<pid>/stat` state `Z`; the state follows the `)` closing the command name.
#[cfg(target_os = "linux")]
fn is_zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            s.rsplit_once(')')
                .map(|(_, rest)| rest.trim_start().starts_with('Z'))
        })
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn is_zombie(_pid: u32) -> bool {
    false
}

/// A process that has exited but is not yet reaped is not `exists`.
#[cfg(target_os = "linux")]
#[test]
fn an_unreaped_zombie_does_not_exist() {
    let mut child = std::process::Command::new("/bin/true").spawn().unwrap();
    let pid = child.id();
    for _ in 0..100 {
        if is_zombie(pid) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        fantastic_kernel::lock::pid_alive(pid),
        "zombie still answers kill 0"
    );
    assert!(!exists(pid));
    child.wait().unwrap();
}

/// A shell puts each job it starts in its OWN process group inside the PTY
/// session, so killing the leader alone (and the tty's hangup, which reaches the
/// foreground group only) would leave `sleep &` and a `nohup` running,
/// reparented to init. `stop` and `delete_agent` (the kernel's shutdown runs the
/// same teardown) kill the whole session — on Windows, the job's Job Object.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_teardown_kills_the_whole_session() {
    let (command, args, env, typed) = fantastic_exec::sys::interactive_shell();
    for (aid, end) in [("sh_stop", "stop"), ("sh_delete", "delete_agent")] {
        let tmp = TempDir::new().unwrap();
        let k = kernel_with(&tmp, aid, json!({"env": env})).await;
        let r = start_call(
            &k,
            aid,
            json!({"type": "start", "command": command, "args": args,
                   "pty": {"cols": 80, "rows": 24}}),
        )
        .await;
        let jid = r["job_id"].as_i64().expect("job_id");
        let leader = fantastic_exec::jobs::jobs(&k)
            .lock()
            .get(&(AgentId::from(aid), fantastic_kernel::TaskId(jid)))
            .expect("job row")
            .pid;
        call(
            &k,
            aid,
            json!({"type": "write", "job_id": jid, "data": typed}),
        )
        .await;
        let mut members = Vec::new();
        for _ in 0..100 {
            members = in_session(leader);
            if members.len() >= 3 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(members.len() >= 3, "{end}: {members:?}");
        if end == "stop" {
            call(&k, aid, json!({"type": "stop", "job_id": jid})).await;
        } else {
            call(
                &k,
                "kernel_state",
                json!({"type": "delete_agent", "id": aid}),
            )
            .await;
        }
        let mut alive: Vec<u32> = std::iter::once(leader).chain(members).collect();
        for _ in 0..100 {
            alive.retain(|p| exists(*p));
            if alive.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(alive.is_empty(), "{end}: survivors {alive:?}");
    }
}

/// A plain (pipe) job leads its own session too, so `stop` and `delete_agent`
/// take what it launched — a script's `sleep &` and a `nohup` included.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_and_delete_kill_everything_a_job_launched() {
    let (command, args, env) = fantastic_exec::sys::launcher_job();
    for (aid, end) in [("pipe_stop", "stop"), ("pipe_delete", "delete_agent")] {
        let tmp = TempDir::new().unwrap();
        let k = kernel_with(&tmp, aid, json!({"env": env})).await;
        let r = start_call(
            &k,
            aid,
            json!({"type": "start", "command": command, "args": args}),
        )
        .await;
        let jid = r["job_id"].as_i64().expect("job_id");
        let leader = fantastic_exec::jobs::jobs(&k)
            .lock()
            .get(&(AgentId::from(aid), fantastic_kernel::TaskId(jid)))
            .expect("job row")
            .pid;
        let mut members = Vec::new();
        for _ in 0..100 {
            members = in_session(leader);
            if members.len() >= 3 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(members.len() >= 3, "{end}: {members:?}");
        if end == "stop" {
            call(&k, aid, json!({"type": "stop", "job_id": jid})).await;
        } else {
            call(
                &k,
                "kernel_state",
                json!({"type": "delete_agent", "id": aid}),
            )
            .await;
        }
        let mut alive: Vec<u32> = std::iter::once(leader).chain(members).collect();
        for _ in 0..100 {
            alive.retain(|p| exists(*p));
            if alive.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(alive.is_empty(), "{end}: survivors {alive:?}");
    }
}

/// A key ending in Enter rides
/// `bytes`, written verbatim; exactly one of the two.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_bytes_is_verbatim_so_enter_reaches_the_program() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_b", json!({})).await;
    let mut rx = k.ensure_inbox(&AgentId::from("term_b"));
    let jid = start(&k, "term_b", &py).await;
    output_until(&mut rx, |t| t.contains("SIZE")).await;
    let both = call(
        &k,
        "term_b",
        json!({"type": "write", "job_id": jid, "data": "a", "bytes": "b"}),
    )
    .await;
    assert_eq!(both["arg"], json!("data"), "{both}");
    let w = call(
        &k,
        "term_b",
        json!({"type": "write", "job_id": jid, "bytes": format!("hello{ENTER}")}),
    )
    .await;
    assert_eq!(w, json!({"written": 6}));
    output_until(&mut rx, |t| t.contains("GOT hello")).await;
}

/// Floods past the high-water mark, then prints a marker and waits on a line.
const FLOOD: &str = "import sys
sys.stdout.write('x' * 150000 + '\\nDONE\\n')
sys.stdout.flush()
sys.stdin.readline()
";

/// Where `text` first shows something a program printed, past the escape
/// sequences a terminal writes on its own (ConPTY's init preamble): CSI
/// `ESC [ … final`, OSC `ESC ] … BEL|ESC \` and a two-char `ESC x`.
fn first_printed(text: &str) -> Option<usize> {
    let mut it = text.char_indices();
    while let Some((i, c)) = it.next() {
        if c != '\x1b' {
            if !c.is_whitespace() && !c.is_control() {
                return Some(i);
            }
            continue;
        }
        match it.next().map(|(_, c)| c) {
            Some('[') => {
                for (_, c) in it.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => loop {
                match it.next().map(|(_, c)| c) {
                    None | Some('\x07') => break,
                    Some('\x1b') => {
                        it.next();
                        break;
                    }
                    Some(_) => {}
                }
            },
            _ => {}
        }
    }
    None
}

#[test]
fn first_printed_skips_what_the_terminal_writes_on_its_own() {
    assert_eq!(first_printed(""), None);
    assert_eq!(first_printed(" \r\n\x07"), None);
    assert_eq!(first_printed("xx"), Some(0));
    // ConPTY's preamble: modes, clear, home, then the window title
    let pre = "\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[H\x1b]0;C:\\py.exe\x07";
    assert_eq!(first_printed(pre), None);
    assert_eq!(
        first_printed(&format!("{pre}\x1b[?25hxx")),
        Some(pre.len() + 6)
    );
    // an OSC ended by ST, a two-char escape, and a sequence cut at the end
    assert_eq!(first_printed("\x1b]0;t\x1b\\\x1b=x"), Some(9));
    assert_eq!(first_printed("\x1b]0;title"), None);
    assert_eq!(first_printed("\x1b[?25"), None);
    assert_eq!(first_printed("\x1b"), None);
}

/// What the flood test saw, for its failure messages (#93): when the child's
/// first printed output and each change of the backlog showed up, from spawn.
struct FloodEvidence {
    spawn: tokio::time::Instant,
    pty: Arc<fantastic_exec::pty::Pty>,
    first_printed: Option<Duration>,
    /// `(since spawn, ring bytes, ack reply)`, one entry per change.
    states: Vec<(Duration, usize, Value)>,
}

impl FloodEvidence {
    fn sample(&mut self, st: &Value) {
        let at = self.spawn.elapsed();
        let (ring, _) = self.pty.ring_text();
        if self.first_printed.is_none() && first_printed(&ring).is_some() {
            self.first_printed = Some(at);
        }
        let changed = self
            .states
            .last()
            .is_none_or(|(_, bytes, last)| *bytes != ring.len() || last != st);
        if changed {
            self.states.push((at, ring.len(), st.clone()));
        }
    }
}

impl std::fmt::Display for FloodEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "after {:?} the child had produced {} bytes; first printed output seen at {:?}; states:",
            self.spawn.elapsed(),
            self.pty.ring_text().0.len(),
            self.first_printed,
        )?;
        for (at, bytes, st) in &self.states {
            write!(f, " {at:?} {bytes}B {st};")?;
        }
        Ok(())
    }
}

/// Like `GATED_FLOOD`, but the child is silent for 8 s before its flood: the Windows (ConPTY) stall
/// seen in #93, where a started child can print nothing for several seconds.
const SLOW_FLOOD: &str = "import sys, time
sys.stdin.readline()
time.sleep(8)
sys.stdout.write('x' * 150000 + '\\nDONE\\n')
sys.stdout.flush()
sys.stdin.readline()
";

/// A viewer that streamed but never acked (a reloaded page) leaves `unacked` past
/// HIGH and the reader paused. The new viewer's `output` replay hands it everything
/// so far, so it zeroes the count and resumes the reader.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replay_clears_the_backlog_a_gone_viewer_left() {
    replay_clears_the_backlog("term_f", GATED_FLOOD).await;
}

/// The same replay, when the child stays silent for a while before its flood
/// (ConPTY's slow start, #93): the backlog must still pause the reader and the
/// replay must still clear it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replay_clears_the_backlog_after_a_slow_start() {
    replay_clears_the_backlog("term_h", SLOW_FLOOD).await;
}

async fn replay_clears_the_backlog(id: &str, program: &str) {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, id, json!({})).await;
    // the viewer READS ALL ALONG, as a socket's drain does: a full inbox holds
    // its senders (the probes below included), so a reader that only reads at
    // the end would hold the very calls it makes
    let mut inbox = k.ensure_inbox(&AgentId::from(id));
    let (otx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(item) = inbox.recv().await {
            if otx.send(item).is_err() {
                break;
            }
        }
    });
    unacked_viewer(&k, id).await;
    let spawn = tokio::time::Instant::now();
    let r = start_call(
        &k,
        id,
        json!({"type": "start", "command": py.to_string_lossy(), "args": ["-c", program],
               "pty": {"cols": 80, "rows": 24}}),
    )
    .await;
    let jid = r["job_id"].as_i64().unwrap();
    let pty = fantastic_exec::jobs::jobs(&k)
        .lock()
        .get(&(AgentId::from(id), fantastic_kernel::TaskId(jid)))
        .and_then(|j| j.pty.clone())
        .expect("pty job row");
    let mut ev = FloodEvidence {
        spawn,
        pty,
        first_printed: None,
        states: Vec::new(),
    };
    let probe = json!({"type": "ack", "job_id": jid, "chars": 0});
    // a job pauses only for a viewer that acks: the first ack is in before the flood starts
    call(&k, id, probe.clone()).await;
    let line = json!({"type": "write", "job_id": jid, "data": ENTER});
    call(&k, id, line).await;
    // Wait on the observable state, not a fixed window: a child on a slow start
    // (ConPTY, #93) may print nothing for a long while before its flood lands.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut st = json!({});
    loop {
        st = call(&k, id, probe.clone()).await;
        ev.sample(&st);
        if st["paused"] == json!(true) || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        st["paused"] == json!(true)
            && st["unacked"].as_u64().unwrap() > fantastic_exec::pty::HIGH_WATERMARK as u64,
        "{st}; {ev}"
    );
    call(&k, id, json!({"type": "output", "job_id": jid})).await;
    let st = call(&k, id, probe).await;
    ev.sample(&st);
    // the count restarted at 0; the resumed reader may already have counted more
    assert!(
        st["paused"] == json!(false)
            && st["unacked"].as_u64().unwrap() < fantastic_exec::pty::HIGH_WATERMARK as u64,
        "{st}; {ev}"
    );
    // the rest of the flood (under HIGH) arrives with no further ack
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut text = String::new();
    while !text.contains("DONE") {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out; got {text:?}"
        );
        if let Ok(Some(item)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            if item.payload["type"] == "output" {
                text.push_str(item.payload["data"].as_str().unwrap_or(""));
            }
        }
    }
    call(
        &k,
        id,
        json!({"type": "write", "job_id": jid, "data": ENTER}),
    )
    .await;
}

/// Waits for a typed line, floods past HIGH, waits for a line, floods again, then
/// waits — each flood is started by a line the test types, so the test decides when
/// it lands.
const GATED_FLOOD: &str = "import sys
sys.stdin.readline()
sys.stdout.write('x' * 150000 + '\\nDONE1\\n')
sys.stdout.flush()
sys.stdin.readline()
sys.stdout.write('x' * 150000 + '\\nDONE2\\n')
sys.stdout.flush()
sys.stdin.readline()
";

/// A viewer on `owner`'s output: a registered reader that watches it. Its inbox is
/// returned so the reader stays registered for the test.
async fn watch_as_viewer(
    kernel: &Arc<Kernel>,
    owner: &str,
    viewer: &str,
) -> fantastic_kernel::inbox::InboxReceiver {
    let viewer = AgentId::from(viewer);
    let rx = kernel.ensure_inbox(&viewer);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from(owner), viewer))
            .await
            .is_none()
    );
    rx
}

/// A viewer on `owner` that takes its stream and never acks.
async fn unacked_viewer(kernel: &Arc<Kernel>, owner: &str) {
    let mut rx = watch_as_viewer(kernel, owner, "viewer_unacked").await;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
}

/// The job's printed lines, joined: what `tail` reads from the ring, with no ack.
async fn printed(kernel: &Arc<Kernel>, id: &str, jid: i64) -> String {
    let t = call(
        kernel,
        id,
        json!({"type": "tail", "job_id": jid, "lines": 500}),
    )
    .await;
    t["lines"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|r| r["line"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// Start `program` as a PTY job of `id`, returning its id.
async fn start_program(kernel: &Arc<Kernel>, id: &str, py: &Path, program: &str) -> i64 {
    let r = start_call(
        kernel,
        id,
        json!({"type": "start", "command": py.to_string_lossy(), "args": ["-c", program],
               "pty": {"cols": 80, "rows": 24}}),
    )
    .await;
    r["job_id"].as_i64().unwrap()
}

/// A re-attaching viewer's replay opens a grace: a flood past HIGH during it does
/// not pause the reader, and the first ack reports the backlog as it stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_during_a_re_attach_grace_does_not_pause_the_reader() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_g1", json!({})).await;
    let mut rx = k.ensure_inbox(&AgentId::from("term_g1"));
    // the re-attaching viewer is watching: its stream is what the grace belongs to
    let _viewer = watch_as_viewer(&k, "term_g1", "viewer_g1").await;
    let jid = start_program(&k, "term_g1", &py, GATED_FLOOD).await;
    call(&k, "term_g1", json!({"type": "output", "job_id": jid})).await;
    call(
        &k,
        "term_g1",
        json!({"type": "write", "job_id": jid, "data": format!("go{ENTER}")}),
    )
    .await;
    output_until(&mut rx, |t| t.contains("DONE1")).await;
    let st = call(
        &k,
        "term_g1",
        json!({"type": "ack", "job_id": jid, "chars": 0}),
    )
    .await;
    assert!(
        st["paused"] == json!(false)
            && st["unacked"].as_u64().unwrap() > fantastic_exec::pty::HIGH_WATERMARK as u64,
        "{st}"
    );
}

/// Once the re-attaching viewer has acked, the grace is over: a flood past HIGH
/// pauses the reader again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_after_the_first_ack_pauses_the_reader() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_g2", json!({})).await;
    unacked_viewer(&k, "term_g2").await;
    let jid = start_program(&k, "term_g2", &py, GATED_FLOOD).await;
    call(&k, "term_g2", json!({"type": "output", "job_id": jid})).await;
    let st = call(
        &k,
        "term_g2",
        json!({"type": "ack", "job_id": jid, "chars": 0}),
    )
    .await;
    assert_eq!(st, json!({"unacked": 0, "paused": false}), "{st}");
    call(
        &k,
        "term_g2",
        json!({"type": "write", "job_id": jid, "data": format!("go{ENTER}")}),
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut st = json!({});
    loop {
        st = call(
            &k,
            "term_g2",
            json!({"type": "ack", "job_id": jid, "chars": 0}),
        )
        .await;
        if st["paused"] == json!(true) || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        st["paused"] == json!(true)
            && st["unacked"].as_u64().unwrap() > fantastic_exec::pty::HIGH_WATERMARK as u64,
        "{st}"
    );
}

/// A PTY job is listed by `status` with no job_id as `{job_id, status, exit_code,
/// started_at, pty: true}`: running, then ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_without_a_job_id_lists_a_pty_job_short() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_l", json!({})).await;
    let mut rx = k.ensure_inbox(&AgentId::from("term_l"));
    let jid = start(&k, "term_l", &py).await;
    output_until(&mut rx, |t| t.contains("SIZE")).await;
    let st = call(&k, "term_l", json!({"type": "status"})).await;
    let rows = st["jobs"].as_array().expect("jobs");
    assert_eq!(rows.len(), 1, "{st}");
    let row = rows[0].as_object().unwrap();
    let mut keys: Vec<&str> = row.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["exit_code", "job_id", "pty", "started_at", "status"],
        "{st}"
    );
    assert_eq!(
        (
            &row["job_id"],
            &row["status"],
            &row["exit_code"],
            &row["pty"]
        ),
        (&json!(jid), &json!("running"), &Value::Null, &json!(true)),
        "{st}"
    );
    call(
        &k,
        "term_l",
        json!({"type": "write", "job_id": jid, "data": format!("x{ENTER}")}),
    )
    .await;
    next_of(&mut rx, "job_done").await;
    let after = call(&k, "term_l", json!({"type": "status"})).await;
    assert_eq!(after["jobs"][0]["job_id"], json!(jid), "{after}");
    assert_ne!(after["jobs"][0]["status"], json!("running"), "{after}");
}

/// A terminal whose output no viewer takes never freezes its program: past HIGH the
/// reader reads on, so the job reaches its end — with nothing watching the agent, after
/// a viewer replayed or acked and left, and with a watcher that never took this job's
/// output (a list of agents watches every one).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_viewer_a_flood_does_not_pause_the_reader() {
    let Some(py) = python() else { return };
    let program = "import sys\nsys.stdin.readline()\n\
                   sys.stdout.write('x' * 500000 + '\\nLAST\\n')";
    for (took, stays) in [
        (None, false),
        (Some(json!({"type": "output"})), false),
        (Some(json!({"type": "ack", "chars": 0})), false),
        (None, true),
    ] {
        let tmp = TempDir::new().unwrap();
        let k = kernel_with(&tmp, "term_g3", json!({})).await;
        let viewer = AgentId::from("viewer_g3");
        let mut rx = watch_as_viewer(&k, "term_g3", viewer.as_str()).await;
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let jid = start_program(&k, "term_g3", &py, program).await;
        if let Some(mut took) = took {
            took["job_id"] = json!(jid);
            call(&k, "term_g3", took).await;
        }
        if !stays {
            k.unwatch(&AgentId::from("term_g3"), &viewer).await;
        }
        let go = json!({"type": "write", "job_id": jid, "data": ENTER});
        call(&k, "term_g3", go).await;
        ended(&k, "term_g3", jid).await;
        assert!(printed(&k, "term_g3", jid).await.contains("LAST"));
    }
}

/// The job's status once it left `running`/`stopping`.
async fn ended(kernel: &Arc<Kernel>, id: &str, jid: i64) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let st = call(kernel, id, json!({"type": "status", "job_id": jid})).await;
        let status = st["jobs"][0]["status"].as_str().unwrap().to_string();
        if status != "running" && status != "stopping" {
            return status;
        }
        assert!(tokio::time::Instant::now() < deadline, "never ended: {st}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A paused reader still sees its program end: a viewer that never acks pauses it, and
/// `stop` ends the job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_a_job_whose_reader_is_paused() {
    let Some(py) = python() else { return };
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_p", json!({})).await;
    unacked_viewer(&k, "term_p").await;
    let jid = start_program(&k, "term_p", &py, FLOOD).await;
    paused(&k, "term_p", jid).await;
    call(&k, "term_p", json!({"type": "stop", "job_id": jid})).await;
    assert_eq!(ended(&k, "term_p", jid).await, "stopped");
}

/// A viewer acks `id`'s terminal job, its backlog pauses the reader, and it detaches:
/// the job must still reach its end with all it printed.
async fn leaves_a_paused_reader(id: &str, another_stays: bool) {
    let Some(py) = python() else { return };
    let program = "import sys\ninput()\nsys.stdout.write('x' * 500000 + '\\nLAST\\n')";
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, id, json!({})).await;
    let viewer = AgentId::from("viewer_v");
    let mut rx = watch_as_viewer(&k, id, viewer.as_str()).await;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    if another_stays {
        unacked_viewer(&k, id).await;
    }
    let jid = start_program(&k, id, &py, program).await;
    acked_then_go(&k, id, jid).await;
    paused(&k, id, jid).await;
    k.unwatch(&AgentId::from(id), &viewer).await;
    assert_ne!(ended(&k, id, jid).await, "stopped");
    assert!(printed(&k, id, jid).await.contains("LAST"));
}

/// A viewer that acked and then left holds nothing: the reader its backlog paused reads
/// on once it detaches, and the job reaches its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewer_that_leaves_frees_the_reader_it_paused() {
    leaves_a_paused_reader("term_v1", false).await;
}

/// The same while another watcher of the agent stays, one that never took the job's
/// output (a list of agents watches every one).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewer_that_leaves_frees_the_reader_while_another_watches() {
    leaves_a_paused_reader("term_v2", true).await;
}

/// The viewer is an agent, and it is deleted: it watches no more, and the reader its
/// backlog paused reads on, while another watcher of the agent stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_viewer_frees_the_reader_it_paused() {
    let Some(py) = python() else { return };
    let program = "import sys\ninput()\nsys.stdout.write('x' * 500000 + '\\nLAST\\n')";
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_v3", json!({})).await;
    let made = call(
        &k,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel", "id": "viewer_agent",
               "handler_module": HANDLER_MODULE}),
    )
    .await;
    assert_eq!(made["id"], json!("viewer_agent"), "{made}");
    let mut rx = watch_as_viewer(&k, "term_v3", "viewer_agent").await;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    unacked_viewer(&k, "term_v3").await;
    let jid = start_program(&k, "term_v3", &py, program).await;
    acked_then_go(&k, "term_v3", jid).await;
    paused(&k, "term_v3", jid).await;
    let gone = call(
        &k,
        "kernel_state",
        json!({"type": "delete_agent", "id": "viewer_agent"}),
    )
    .await;
    assert!(
        fantastic_kernel::refusal::error_text(&gone).is_none(),
        "{gone}"
    );
    assert_ne!(ended(&k, "term_v3", jid).await, "stopped");
    assert!(printed(&k, "term_v3", jid).await.contains("LAST"));
}

/// A terminal job ends when its command exits, though a process it left behind still
/// holds the terminal.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_job_ends_at_its_exit_whatever_it_left_running() {
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_l", json!({"env": {"PATH": "/usr/bin:/bin"}})).await;
    let r = start_call(
        &k,
        "term_l",
        json!({"type": "start", "command": "/bin/sh",
               "args": ["-c", "trap '' HUP; sleep 30 & echo started"],
               "pty": {"cols": 80, "rows": 24}}),
    )
    .await;
    let jid = r["job_id"].as_i64().unwrap();
    assert_eq!(ended(&k, "term_l", jid).await, "done");
    assert!(printed(&k, "term_l", jid).await.contains("started"));
    call(
        &k,
        "kernel_state",
        json!({"type": "delete_agent", "id": "term_l"}),
    )
    .await;
}

/// The viewer acks the job before it prints: the program waits for a line first. A job
/// that printed all it had before the first ack was never paused.
async fn acked_then_go(kernel: &Arc<Kernel>, id: &str, jid: i64) {
    let ack = json!({"type": "ack", "job_id": jid, "chars": 0});
    let acked = call(kernel, id, ack).await;
    assert!(acked.get("error").is_none(), "{acked}");
    let line = json!({"type": "write", "job_id": jid, "bytes": "\n"});
    let wrote = call(kernel, id, line).await;
    assert!(wrote.get("error").is_none(), "{wrote}");
}

/// Until the reader is paused past HIGH, and its `ack` reply.
async fn paused(kernel: &Arc<Kernel>, id: &str, jid: i64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let st = call(
            kernel,
            id,
            json!({"type": "ack", "job_id": jid, "chars": 0}),
        )
        .await;
        if st["paused"] == json!(true) {
            return st;
        }
        assert!(tokio::time::Instant::now() < deadline, "not paused: {st}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `interrupt` is the Ctrl-C a person types: on a terminal it reaches the command an
/// interactive shell runs in the foreground, and the shell lives on; a pipe job's
/// reaches the command its shell waits for.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_reaches_the_command_a_shell_runs() {
    let tmp = TempDir::new().unwrap();
    let env = json!({"env": {"PATH": "/usr/bin:/bin"}});
    let k = kernel_with(&tmp, "sh_int", env).await;
    for pty in [true, false] {
        let mut p = json!({"type": "start", "command": "/bin/sh",
                           "args": ["-c", "sleep 30; echo next"]});
        if pty {
            p["args"] = json!(["-i"]);
            p["pty"] = json!({"cols": 80, "rows": 24});
        }
        let jid = start_call(&k, "sh_int", p).await["job_id"]
            .as_i64()
            .unwrap();
        let pid = fantastic_exec::jobs::jobs(&k).lock()
            [&(AgentId::from("sh_int"), fantastic_kernel::TaskId(jid))]
            .pid;
        let typed = |s: &str| json!({"type": "write", "job_id": jid, "bytes": s});
        if pty {
            call(&k, "sh_int", typed("sleep 30\n")).await;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while in_session(pid).is_empty() {
            assert!(tokio::time::Instant::now() < deadline, "no sleep");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // the shell has handed the terminal to its command by the time it runs
        tokio::time::sleep(Duration::from_millis(200)).await;
        let r = call(&k, "sh_int", json!({"type": "interrupt", "job_id": jid})).await;
        assert_eq!(r, json!({"interrupted": 1}));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while in_session(pid).into_iter().any(exists) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "pty {pty}: the command runs on"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if pty {
            call(&k, "sh_int", typed("exit 7\n")).await;
            ended(&k, "sh_int", jid).await;
            let st = call(&k, "sh_int", json!({"type": "status", "job_id": jid})).await;
            assert_eq!(st["jobs"][0]["exit_code"], 7, "the shell died: {st}");
        }
    }
}

/// A program that ends its lines with `\r\n` itself: the terminal sends the return twice, in
/// one read or in two, and each line is one line in the count, the numbers and the text (#1350).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_sent_twice_is_no_empty_line() {
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_crlf", json!({"inherit_env": ["PATH"]})).await;
    let line = "printf 'a\\r'; sleep 0.2; printf '\\r\\nb\\r\\n'";
    let r = start_call(
        &k,
        "term_crlf",
        json!({"type": "start", "command": "sh", "args": ["-c", line],
               "pty": {"cols": 80, "rows": 24}}),
    )
    .await;
    let jid = r["job_id"].as_i64().unwrap();
    ended(&k, "term_crlf", jid).await;
    let t = call(&k, "term_crlf", json!({"type": "tail", "job_id": jid})).await;
    assert_eq!(t["printed"], 2, "{t}");
    assert_eq!(
        t["lines"],
        json!([{"n": 1, "stream": "pty", "line": "a"}, {"n": 2, "stream": "pty", "line": "b"}]),
        "{t}"
    );
}

/// A terminal job that printed more than its ring holds: `printed` counts every line,
/// `dropped` the lost ones too, and a line keeps the number it was printed under (#1317).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_job_counts_the_lines_its_ring_lost() {
    let tmp = TempDir::new().unwrap();
    let k = kernel_with(&tmp, "term_lost", json!({"inherit_env": ["PATH"]})).await;
    let r = start_call(
        &k,
        "term_lost",
        json!({"type": "start", "command": "seq", "args": ["60000"],
               "pty": {"cols": 80, "rows": 24}}),
    )
    .await;
    let jid = r["job_id"].as_i64().unwrap();
    ended(&k, "term_lost", jid).await;
    let t = call(
        &k,
        "term_lost",
        json!({"type": "tail", "job_id": jid, "lines": 2}),
    )
    .await;
    assert_eq!(t["printed"], 60000, "{t}");
    assert_eq!(t["dropped"], 59998, "{t}");
    assert_eq!(
        t["lines"][1],
        json!({"n": 60000, "stream": "pty", "line": "60000"}),
        "{t}"
    );
    let g = call(
        &k,
        "term_lost",
        json!({"type": "grep", "job_id": jid, "match": "^59000$"}),
    )
    .await;
    assert_eq!(g["matches"][0]["line"], 59000, "{g}");
    let (scanned, dropped) = (g["scanned"].as_u64(), g["dropped"].as_u64());
    assert!(dropped > Some(0), "{g}");
    assert_eq!(scanned.zip(dropped).map(|(s, d)| s + d), Some(60000), "{g}");
}
