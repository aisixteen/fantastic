//! The crate's own unit tests: the job table's rows as its verbs read them (`tail`,
//! `grep`, `status`, `monitor`, the PTY verbs), the pump's end guard, the child's
//! environment and the declared mail. The bundles built on this crate
//! (`fantastic-exec-bridge`, `fantastic-py-agent`) test the same machinery through
//! their verbs; here each public function is called as they call it.

use std::sync::Arc;
use std::time::Duration;

use fantastic_kernel::{Agent, AgentId, Kernel, TaskId};
use serde_json::{json, Map, Value};

use crate::jobs::{self, Job};
use crate::{child_env, mail, monitor, pty, tail, JobRef, Stream};

/// A kernel whose root holds the plain agents `ids`.
fn kernel_with(ids: &[&str]) -> Arc<Kernel> {
    let kernel = Arc::new(Kernel::new());
    let root = Agent::new(
        AgentId::from("kernel"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    for id in ids {
        fantastic_kernel::test_support::adopt(
            &kernel,
            Agent::new(
                AgentId::from(*id),
                None,
                Some(AgentId::from("kernel")),
                Map::new(),
                std::path::PathBuf::new(),
                false,
            ),
        );
    }
    kernel
}

/// A running pipe job's row with no process behind it: `pid` names none, and no test
/// here signals it.
fn job(owner: &str) -> Job {
    Job {
        owner: AgentId::from(owner),
        starter: None,
        pid: i32::MAX as u32,
        ctrl: TaskId(0),
        stop: Arc::new(tokio::sync::Notify::new()),
        command: "prog".to_string(),
        args: vec!["--flag".to_string()],
        cwd: json!("/work"),
        status: "running".to_string(),
        started_at: 1.0,
        exit_code: None,
        lines: 0,
        last_line: String::new(),
        line_ring: tail::LineRing::default(),
        pty: None,
        monitors_closed: false,
        run_end: None,
        exit_mail: None,
    }
}

/// One line as the pump records it: cut when it is too long to keep, then the counter, the
/// last line and the ring.
fn print(j: &mut Job, stream: &str, line: &str) {
    let line = tail::cut_line(line.to_string(), 0);
    j.lines += 1;
    j.last_line = line.clone();
    let n = j.lines;
    j.line_ring.add(n, stream, &line);
}

fn file(kernel: &Kernel, id: i64, j: Job) {
    jobs::jobs(kernel)
        .lock()
        .insert((j.owner.clone(), TaskId(id)), j);
}

fn runner() -> AgentId {
    AgentId::from("runner")
}

// ─── tail and grep ───────────────────────────────────────────────────────────

/// `tail` gives the last lines asked for, each with its number and stream, and its
/// `dropped` counts every printed line it does not carry; one stream can be read alone.
#[test]
fn tail_gives_the_last_lines_and_counts_the_ones_it_leaves_out() {
    let kernel = Kernel::new();
    let mut j = job("runner");
    for i in 1..=5 {
        let stream = if i % 2 == 0 { "stderr" } else { "stdout" };
        print(&mut j, stream, &format!("line {i}"));
    }
    file(&kernel, 7, j);
    let r = tail::tail_reply(&kernel, &runner(), &JobRef::of(7), 2, Stream::Both);
    assert_eq!(
        r["lines"],
        json!([
            {"n": 4, "stream": "stderr", "line": "line 4"},
            {"n": 5, "stream": "stdout", "line": "line 5"},
        ])
    );
    assert_eq!(r["printed"], json!(5));
    assert_eq!(r["dropped"], json!(3));
    assert_eq!(r["status"], json!("running"));
    assert_eq!(r["job_id"], json!(7));
    assert_eq!(
        r["origin"],
        json!("runner `tail` with `job_id` 7 — the output NOW; re-send, it moves")
    );
    let err = tail::tail_reply(&kernel, &runner(), &JobRef::of(7), 10, Stream::Stderr);
    assert_eq!(
        err["lines"],
        json!([
            {"n": 2, "stream": "stderr", "line": "line 2"},
            {"n": 4, "stream": "stderr", "line": "line 4"},
        ])
    );
    assert_eq!(err["dropped"], json!(0));
}

/// `grep` gives the last hits asked for with the job's own line numbers, and counts all
/// of them and all the lines it read; a `match` that is no regex is refused by name.
#[test]
fn grep_gives_the_last_hits_and_counts_them_all() {
    let kernel = Kernel::new();
    let mut j = job("runner");
    for line in ["ok 1", "error: a", "ok 2", "error: b", "error: c"] {
        print(&mut j, "stdout", line);
    }
    file(&kernel, 7, j);
    let r = tail::grep_reply(&kernel, &runner(), 7, "^error", 2, Stream::Both);
    assert_eq!(
        r["matches"],
        json!([
            {"line": 4, "stream": "stdout", "text": "error: b"},
            {"line": 5, "stream": "stdout", "text": "error: c"},
        ])
    );
    assert_eq!(r["total"], json!(3));
    assert_eq!(r["scanned"], json!(5));
    assert_eq!(r["dropped"], json!(0));
    // the other stream printed nothing
    let none = tail::grep_reply(&kernel, &runner(), 7, "^error", 2, Stream::Stderr);
    assert_eq!(none["matches"], json!([]));
    assert_eq!(none["scanned"], json!(0));
    let bad = tail::grep_reply(&kernel, &runner(), 7, "(", 2, Stream::Both);
    assert_eq!(bad["reason"], json!("bad_arg"), "{bad}");
    assert_eq!(bad["arg"], json!("match"), "{bad}");
    assert!(
        bad["error"].as_str().unwrap().contains("a valid regex ("),
        "{bad}"
    );
}

/// The bytes the ring counts for these lines: each one and its newline.
fn held(rows: &[(u64, String, String)]) -> usize {
    rows.iter().map(|r| r.2.len() + 1).sum()
}

/// The ring keeps the last [`tail::LINE_RING`] bytes: past them the oldest lines go, the
/// ring counts them, and `tail` adds them to what it leaves out.
#[test]
fn the_line_ring_drops_its_oldest_lines_past_its_bound() {
    let kernel = Kernel::new();
    let mut j = job("runner");
    // 1024 bytes a line with its newline: 256 of them fill the ring exactly
    for i in 1..=300 {
        print(&mut j, "stdout", &format!("{i:0>1023}"));
    }
    let kept = j.line_ring.rows("both");
    assert_eq!(kept.len(), 256);
    assert_eq!(held(&kept), tail::LINE_RING);
    assert_eq!(j.line_ring.dropped(), 44);
    assert_eq!(kept.first().map(|r| r.0), Some(45));
    assert_eq!(kept.last().map(|r| r.0), Some(300));
    file(&kernel, 7, j);
    let r = tail::tail_reply(&kernel, &runner(), &JobRef::of(7), 6, Stream::Both);
    assert_eq!(r["printed"], json!(300));
    assert_eq!(r["dropped"], json!(294));
    assert_eq!(r["lines"][0]["n"], json!(295));
}

/// The mark a cut line starts with: how many bytes of its start are gone, and the rest.
fn cut_parts(kept: &str) -> (usize, &str) {
    let (head, rest) = kept
        .split_once("] ")
        .unwrap_or_else(|| panic!("no cut mark: {}", &kept[..kept.len().min(80)]));
    let n = head
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(" bytes cut from the start of this line"))
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("not a cut mark: {head}"));
    (n, rest)
}

/// A line longer than the ring keeps its END, at most half the ring, and says how many
/// bytes of its start were cut (those the read already let go included); a cut never
/// splits a character. A line the ring can hold stays whole.
#[test]
fn a_line_too_long_to_keep_keeps_its_end_and_says_what_was_cut() {
    let long: String = (0..300_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    assert_eq!(tail::cut_line("short".to_string(), 0), "short");
    let kept = tail::cut_line(long.clone(), 0);
    let (cut, rest) = cut_parts(&kept);
    assert_eq!(rest, &long[cut..], "what is kept is the line's end");
    assert!(kept.len() <= tail::LINE_RING / 2, "{}", kept.len());
    assert!(rest.len() > tail::LINE_RING / 4, "{}", rest.len());
    // the read let 1000 bytes go before the line reached here
    let kept = tail::cut_line(long.clone(), 1000);
    let (cut, rest) = cut_parts(&kept);
    assert_eq!(rest, &long[cut - 1000..]);
    // two-byte characters: the cut lands between two of them
    let wide = "é".repeat(150_000);
    let kept = tail::cut_line(wide.clone(), 0);
    let (cut, rest) = cut_parts(&kept);
    assert_eq!(cut + rest.len(), wide.len());
    assert!(rest.chars().all(|c| c == 'é'));
}

/// One line longer than the whole ring does not empty it: its end stays as the job's
/// one line, nothing counts as dropped, and the next line is kept beside it.
#[test]
fn a_line_longer_than_the_ring_stays_as_its_end() {
    let mut j = job("runner");
    let long = "x".repeat(tail::LINE_RING + 10) + "THE END";
    print(&mut j, "stdout", &long);
    let rows = j.line_ring.rows("both");
    assert_eq!(rows.len(), 1);
    assert_eq!(j.line_ring.dropped(), 0);
    let kept = rows[0].2.clone();
    let (cut, rest) = cut_parts(&kept);
    assert_eq!(cut + rest.len(), long.len());
    assert!(rest.ends_with("THE END"));
    assert!(held(&rows) <= tail::LINE_RING);
    print(&mut j, "stdout", "next");
    assert_eq!(j.line_ring.rows("both").len(), 2);
    assert_eq!(j.line_ring.dropped(), 0);
}

// ─── a job belongs to its owner ──────────────────────────────────────────────

/// A job of another agent is not found, exactly like one that never existed, on every
/// read of the table; the refusal names the id as it was sent.
#[tokio::test]
async fn another_agents_job_is_not_found_on_any_read() {
    let kernel = kernel_with(&["runner", "other", "boss"]);
    may_tell_boss(&kernel);
    let mut j = job("runner");
    print(&mut j, "stdout", "secret output");
    file(&kernel, 7, j);
    let other = AgentId::from("other");
    let watch = monitor::MonitorArgs {
        job_id: 7,
        notify: "boss".to_string(),
        pattern: None,
        every: None,
        tail: 10,
        label: None,
    };
    let want = json!({"error": "exec_bridge: no job 7", "reason": "not_found", "job_id": 7});
    for (verb, got) in [
        (
            "tail",
            tail::tail_reply(&kernel, &other, &JobRef::of(7), 10, Stream::Both),
        ),
        (
            "grep",
            tail::grep_reply(&kernel, &other, 7, ".", 10, Stream::Both),
        ),
        ("output", pty::output_reply(&kernel, &other, 7, None)),
        ("resize", pty::resize_reply(&kernel, &other, 7, 80, 24)),
        ("ack", pty::ack_reply(&kernel, &other, 7, 1)),
        ("paste_image", pty::paste_image_text(&kernel, &other, 7)),
        (
            "write",
            pty::write_reply(&kernel, &other, 7, Some("x"), None, None).await,
        ),
        (
            "monitor",
            monitor::monitor_reply(&other, &watch, &kernel).await,
        ),
    ] {
        assert_eq!(got, want, "{verb}");
    }
    assert_eq!(crate::no_such_job(&JobRef::of(7)), want);
    assert!(JobRef::of(7)
        .find(&jobs::jobs(&kernel).lock(), &other)
        .is_none());
    assert!(JobRef::of(7)
        .find(&jobs::jobs(&kernel).lock(), &runner())
        .is_some());
    // the owner's live job is nobody else's running job
    assert!(jobs::has_running_job(&kernel, &runner()));
    assert!(!jobs::has_running_job(&kernel, &other));
}

// ─── status rows ─────────────────────────────────────────────────────────────

/// A `status` row says what ran, so the job can be run again as it was; only the full
/// row says where it ran.
#[test]
fn a_status_row_says_what_ran_and_the_full_one_where() {
    let mut j = job("runner");
    print(&mut j, "stdout", "a");
    print(&mut j, "stderr", "b");
    assert_eq!(
        jobs::snap(TaskId(7), &j, false),
        json!({
            "job_id": 7, "status": "running", "exit_code": null, "started_at": 1.0,
            "lines": 2, "last_line": "b", "command": "prog", "args": ["--flag"],
            "pty": false,
        })
    );
    assert_eq!(jobs::snap(TaskId(7), &j, true)["cwd"], json!("/work"));
}

/// A job is live until its process has an exit code, whatever its label says: a killed
/// job not yet reaped reads `stopping` and still counts as running.
#[test]
fn a_job_is_live_until_it_has_an_exit_code() {
    let kernel = Kernel::new();
    let mut stopping = job("runner");
    stopping.status = "stopping".to_string();
    assert!(jobs::alive(&stopping));
    let mut done = job("runner");
    done.status = "done".to_string();
    done.exit_code = Some(0);
    assert!(!jobs::alive(&done));
    file(&kernel, 7, stopping);
    file(&kernel, 8, done);
    assert!(jobs::has_running_job(&kernel, &runner()));
    // job 7 is the only live one: beside it nothing runs
    assert!(!jobs::has_other_running_job(&kernel, &runner(), TaskId(7)));
    assert!(jobs::has_other_running_job(&kernel, &runner(), TaskId(8)));
}

/// What a `run` settles with: the job's last lines, its status and exit code, and how
/// many printed lines the reply leaves out.
#[test]
fn a_runs_reply_carries_the_jobs_end_and_its_last_lines() {
    let kernel = Kernel::new();
    let mut j = job("runner");
    for line in ["one", "two", "three"] {
        print(&mut j, "stdout", line);
    }
    j.status = "failed".to_string();
    j.exit_code = Some(3);
    file(&kernel, 7, j);
    let r = jobs::run_reply_of(&kernel, &runner(), TaskId(7), 2);
    assert_eq!(r["status"], json!("failed"));
    assert_eq!(r["exit_code"], json!(3));
    assert_eq!(r["dropped"], json!(1));
    assert_eq!(
        r["lines"],
        json!([
            {"n": 2, "stream": "stdout", "line": "two"},
            {"n": 3, "stream": "stdout", "line": "three"},
        ])
    );
}

// ─── the pump's end guard ────────────────────────────────────────────────────

fn row(kernel: &Kernel, id: i64) -> (String, Option<i32>, bool) {
    let table = jobs::jobs(kernel);
    let g = table.lock();
    let j = g.get(&(runner(), TaskId(id))).expect("the row");
    (j.status.clone(), j.exit_code, j.monitors_closed)
}

/// A pump that goes before it wrote the job's outcome (cancelled, or never run) leaves
/// the row `stopped` with the killed exit code, a label `clear` accepts, and closes the
/// job to new monitors. A pump that wrote the outcome itself leaves the row as it is,
/// and one whose row was never filed touches nothing.
#[test]
fn a_pump_that_goes_before_its_end_leaves_the_row_stopped() {
    let kernel = Arc::new(Kernel::new());
    for id in [7, 8, 9] {
        file(&kernel, id, job("runner"));
    }
    let (filed, ready) = jobs::hand_off(&kernel, &runner());
    filed.filed(TaskId(7));
    drop(ready);
    assert_eq!(
        row(&kernel, 7),
        (
            "stopped".to_string(),
            Some(crate::sys::KILLED_EXIT_CODE),
            true
        )
    );

    let (filed, mut ready) = jobs::hand_off(&kernel, &runner());
    filed.filed(TaskId(8));
    ready.disarm();
    drop(ready);
    assert_eq!(row(&kernel, 8), ("running".to_string(), None, true));

    let (_filed, ready) = jobs::hand_off(&kernel, &runner());
    drop(ready);
    assert_eq!(row(&kernel, 9), ("running".to_string(), None, false));
}

// ─── a real process ──────────────────────────────────────────────────────────

/// Wait for an event on `rx` that `pred` takes.
#[cfg(unix)]
async fn until(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    pred: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            Ok(Some(v)) if pred(&v.payload) => return v.into_payload(),
            Ok(Some(_)) | Err(_) => {}
            Ok(None) => break,
        }
    }
    panic!("the event never came");
}

/// Start `sh -c script` as a pipe job of `runner` the way a bundle's `start` does:
/// fork the pump, file the row under the pump's task id, then let the pump run.
#[cfg(unix)]
async fn start(kernel: &Arc<Kernel>, script: &str) -> TaskId {
    let argv = ["/bin/sh".to_string(), "-c".to_string(), script.to_string()];
    let spawned = crate::spawn::spawn_job(&argv, "runner", &Map::new(), "/").expect("spawned");
    let pid = spawned.child.id().expect("a pid");
    let (filed, ready) = jobs::hand_off(kernel, &runner());
    let (k, child) = (Arc::clone(kernel), spawned.child);
    let job_id = fantastic_kernel::send::as_operator(async {
        kernel.spawn_task(&runner(), "start", async move {
            jobs::pump(runner(), ready, child, k).await;
        })
    })
    .await;
    let mut j = job("runner");
    j.pid = pid;
    file(kernel, job_id.get(), j);
    filed.filed(job_id);
    filed.go();
    job_id
}

/// The pump reads both pipes into the job's ring under one counter and, at the
/// command's exit, writes its exit code and status on the row and says `job_done`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pump_reads_both_pipes_and_settles_the_row_at_the_exit() {
    let kernel = kernel_with(&["runner"]);
    let mut rx = kernel.ensure_inbox(&runner());
    let job_id = start(&kernel, "echo one; echo two >&2; exit 3").await;
    let done = until(&mut rx, |v| v["type"] == "job_done").await;
    assert_eq!(done["job_id"], json!(job_id.get()));
    assert_eq!(done["exit_code"], json!(3));
    assert_eq!(done["ok"], json!(false));
    assert_eq!(done["lines"], json!(2));
    assert_eq!(jobs::printed(&kernel, &runner(), &done, "stdout"), "one\n");
    assert_eq!(jobs::printed(&kernel, &runner(), &done, "stderr"), "two\n");
    // the job closes to monitors as its pump goes, after it said `job_done`
    let closing = tokio::time::Instant::now() + Duration::from_secs(20);
    while !row(&kernel, job_id.get()).2 && tokio::time::Instant::now() < closing {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (status, code, closed) = row(&kernel, job_id.get());
    assert_eq!((status.as_str(), code, closed), ("failed", Some(3), true));
    assert!(!jobs::has_running_job(&kernel, &runner()));
    let ok = start(&kernel, "exit 0").await;
    until(&mut rx, |v| {
        v["type"] == "job_done" && v["job_id"] == json!(ok.get())
    })
    .await;
    assert_eq!(row(&kernel, ok.get()).0, "done");
}

/// A torn-down job reads `stopping` while its process still runs, then `stopped` with
/// the signal as its exit code once the pump has reaped it: a signal death is never "no
/// exit code".
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torn_down_job_ends_stopped_with_the_signal_as_its_exit_code() {
    let kernel = kernel_with(&["runner"]);
    let mut rx = kernel.ensure_inbox(&runner());
    let job_id = start(&kernel, "echo up; exec sleep 30").await;
    until(&mut rx, |v| v["type"] == "progress" && v["line"] == "up").await;
    {
        let table = jobs::jobs(&kernel);
        let mut g = table.lock();
        let j = g.get_mut(&(runner(), job_id)).expect("the row");
        assert!(jobs::alive(j));
        jobs::teardown(j);
        assert_eq!(j.status, "stopping");
        // a second teardown is the same teardown
        jobs::teardown(j);
        assert_eq!(j.status, "stopping");
    }
    let done = until(&mut rx, |v| v["type"] == "job_done").await;
    assert_eq!(done["exit_code"], json!(crate::sys::KILLED_EXIT_CODE));
    assert_eq!(done["ok"], json!(false));
    let (status, code, _) = row(&kernel, job_id.get());
    assert_eq!(
        (status.as_str(), code),
        ("stopped", Some(crate::sys::KILLED_EXIT_CODE))
    );
}

/// A pipe job's interrupt is a SIGINT to the group it leads: the command dies of it and
/// the row says so, `failed` with `-SIGINT`, not `stopped`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_pipe_job_fails_with_the_interrupt_as_its_exit_code() {
    let kernel = kernel_with(&["runner"]);
    let mut rx = kernel.ensure_inbox(&runner());
    let job_id = start(&kernel, "echo up; exec sleep 30").await;
    until(&mut rx, |v| v["type"] == "progress" && v["line"] == "up").await;
    let sent = {
        let table = jobs::jobs(&kernel);
        let g = table.lock();
        jobs::interrupt(g.get(&(runner(), job_id)).expect("the row"))
    };
    assert!(sent, "the interrupt was not delivered");
    let done = until(&mut rx, |v| v["type"] == "job_done").await;
    assert_eq!(done["exit_code"], json!(-libc::SIGINT));
    assert_eq!(row(&kernel, job_id.get()).0, "failed");
}

// ─── the child's environment ─────────────────────────────────────────────────

fn record(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("a record")
}

/// A child gets only the kernel variables its record names: none by default, every one
/// on `*`, and the record's own `env` has the last word. A named variable the kernel
/// does not have is left out, never passed empty.
#[test]
fn a_child_gets_only_the_variables_its_record_names() {
    // variables no other test names (the environment is process-wide)
    std::env::set_var("EXEC_UNIT_NAMED", "named");
    std::env::set_var("EXEC_UNIT_SECRET", "secret");
    let none = child_env(&Map::new());
    assert!(!none.contains_key("EXEC_UNIT_NAMED"), "{none:?}");
    assert!(!none.contains_key("EXEC_UNIT_SECRET"), "{none:?}");
    assert_eq!(none.len(), crate::sys::OS_ENV.len());
    let named = child_env(&record(
        json!({"inherit_env": ["EXEC_UNIT_NAMED", "EXEC_UNIT_UNSET"]}),
    ));
    assert_eq!(named.get("EXEC_UNIT_NAMED"), Some(&json!("named")));
    assert!(!named.contains_key("EXEC_UNIT_SECRET"));
    assert!(!named.contains_key("EXEC_UNIT_UNSET"));
    let all = child_env(&record(json!({"inherit_env": ["*"]})));
    assert_eq!(all.get("EXEC_UNIT_SECRET"), Some(&json!("secret")));
    assert_eq!(all.get("EXEC_UNIT_NAMED"), Some(&json!("named")));
    let own = child_env(&record(json!({
        "inherit_env": ["EXEC_UNIT_NAMED"],
        "env": {"EXEC_UNIT_NAMED": "the record's", "EXEC_UNIT_EXTRA": "x"},
    })));
    assert_eq!(own.get("EXEC_UNIT_NAMED"), Some(&json!("the record's")));
    assert_eq!(own.get("EXEC_UNIT_EXTRA"), Some(&json!("x")));
    assert!(!own.contains_key("EXEC_UNIT_SECRET"));
}

/// What `/usr/bin/env` prints when spawned with `env`: the child's whole environment.
#[cfg(unix)]
async fn env_of_a_child(env: &Map<String, Value>) -> Vec<String> {
    use tokio::io::AsyncReadExt;
    let argv = ["/usr/bin/env".to_string()];
    let mut child = crate::spawn::spawn_job(&argv, "runner", env, "/")
        .expect("spawned")
        .child;
    let mut out = String::new();
    child
        .stdout
        .take()
        .expect("piped stdout")
        .read_to_string(&mut out)
        .await
        .expect("read");
    child.wait().await.expect("wait");
    out.lines().map(str::to_string).collect()
}

/// The spawned child's environment is exactly the one given plus the two control
/// variables, nothing of the kernel's own; a record that names the control variables
/// itself is overruled, so a job cannot claim another agent's id or pick its own fd.
#[cfg(unix)]
#[tokio::test]
async fn a_spawned_child_has_exactly_its_env_and_cannot_name_its_own_id() {
    std::env::set_var("EXEC_UNIT_KERNEL_ONLY", "leak");
    let lines = env_of_a_child(&record(json!({
        "MINE": "kept",
        "FANTASTIC_SELF_ID": "somebody_else",
        "FANTASTIC_CTRL_FD": "0",
    })))
    .await;
    let mut names: Vec<&str> = lines
        .iter()
        .map(|l| l.split('=').next().unwrap_or_default())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["FANTASTIC_CTRL_FD", "FANTASTIC_SELF_ID", "MINE"],
        "{lines:?}"
    );
    assert!(lines.contains(&"MINE=kept".to_string()), "{lines:?}");
    assert!(
        lines.contains(&"FANTASTIC_SELF_ID=runner".to_string()),
        "{lines:?}"
    );
    let fd = lines
        .iter()
        .find_map(|l| l.strip_prefix("FANTASTIC_CTRL_FD="))
        .and_then(|n| n.parse::<u32>().ok());
    assert!(fd.is_some_and(|n| n > 2), "{lines:?}");
}

/// A bare command is looked up on the CHILD's `PATH` alone: with none the spawn says
/// so, with one that does not hold it the command is not found, though the kernel's
/// own `PATH` has it. An empty argv is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_bare_command_is_never_found_on_the_kernels_path() {
    let argv = ["sh".to_string(), "-c".to_string(), "exit 0".to_string()];
    let Err(e) = crate::spawn::spawn_job(&argv, "runner", &Map::new(), "/") else {
        panic!("spawned with no PATH");
    };
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(e.to_string(), "no PATH in the child environment");
    assert!(e
        .get_ref()
        .is_some_and(|inner| inner.is::<crate::spawn::NoPath>()));
    let elsewhere = record(json!({"PATH": "/no-such-dir-of-this-test"}));
    let Err(e) = crate::spawn::spawn_job(&argv, "runner", &elsewhere, "/") else {
        panic!("found outside the child's PATH");
    };
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
    let bin = record(json!({"PATH": "/no-such-dir-of-this-test:/bin:/usr/bin"}));
    let mut child = crate::spawn::spawn_job(&argv, "runner", &bin, "/")
        .expect("found on the child's PATH")
        .child;
    assert!(child.wait().await.expect("wait").success());
    let Err(e) = crate::spawn::spawn_job(&[], "runner", &bin, "/") else {
        panic!("spawned nothing");
    };
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(e.to_string(), "empty argv");
}

// ─── declared mail ───────────────────────────────────────────────────────────

fn verb(name: &str) -> Value {
    json!({"name": name, "description": "a verb", "inputSchema": {"type": "object"}})
}

fn names(kernel: &Kernel, owner: &AgentId) -> Vec<String> {
    mail::declared(kernel, owner)
        .into_iter()
        .map(|v| v.name)
        .collect()
}

/// A program's declaration REPLACES its agent's list, a refused one (a verb the agent
/// already answers, a name twice) leaves the list as it was, each agent has its own,
/// and the list goes when the program ends.
#[test]
fn a_programs_declared_verbs_are_its_agents_until_it_ends() {
    let kernel = Kernel::new();
    let a = runner();
    let reserved: &[&[fantastic_kernel::Verb]] = &[fantastic_kernel::declared::common::VERBS];
    assert!(names(&kernel, &a).is_empty());
    mail::declare(&kernel, &a, &json!([verb("ping")]), reserved).expect("declared");
    assert_eq!(names(&kernel, &a), ["ping"]);
    mail::declare(&kernel, &a, &json!([verb("pong"), verb("peek")]), reserved).expect("declared");
    assert_eq!(names(&kernel, &a), ["pong", "peek"]);
    for refused in [
        json!([verb("reflect")]),
        json!([verb("twice"), verb("twice")]),
        json!([verb("")]),
        json!({"name": "no list"}),
    ] {
        let e = mail::declare(&kernel, &a, &refused, reserved).expect_err("refused");
        assert_eq!(e["reason"], json!("bad_arg"), "{refused}: {e}");
        assert_eq!(names(&kernel, &a), ["pong", "peek"], "{refused}");
    }
    assert!(names(&kernel, &AgentId::from("other")).is_empty());
    mail::forget(&kernel, &a);
    assert!(names(&kernel, &a).is_empty());
}

// ─── monitors ────────────────────────────────────────────────────────────────

fn watch(job_id: i64, notify: &str, pattern: Option<&str>) -> monitor::MonitorArgs {
    monitor::MonitorArgs {
        job_id,
        notify: notify.to_string(),
        pattern: pattern.map(str::to_string),
        every: Some(serde_json::Number::from(5)),
        tail: 10,
        label: Some("build".to_string()),
    }
}

/// The runner may send to `boss`: whom a monitor tells, its agent must reach.
fn may_tell_boss(kernel: &Arc<Kernel>) {
    let send = json!({"call": ["send"]});
    fantastic_kernel::test_support::grant(kernel, "runner", "boss", send);
}

/// A monitor is filed only on a job that still runs and whose end has not gone out, for
/// a target that exists, with a `match` that is a regex; each refusal names its
/// argument and files nothing.
#[tokio::test]
async fn a_monitor_is_refused_by_the_argument_that_is_wrong() {
    let kernel = kernel_with(&["runner", "boss"]);
    may_tell_boss(&kernel);
    let a = runner();
    let mut ended = job("runner");
    ended.status = "done".to_string();
    ended.exit_code = Some(0);
    file(&kernel, 7, ended);
    let mut closing = job("runner");
    closing.monitors_closed = true;
    file(&kernel, 8, closing);
    file(&kernel, 9, job("runner"));
    for (args, arg, text) in [
        (
            watch(7, "boss", None),
            "job_id",
            "a RUNNING job — this one has exited",
        ),
        (
            watch(8, "boss", None),
            "job_id",
            "a RUNNING job — this one has exited",
        ),
        (
            watch(9, "ghost", None),
            "notify",
            "monitor: no agent 'ghost' to notify",
        ),
        (watch(9, "boss", Some("(")), "match", "a valid regex ("),
    ] {
        let r = monitor::monitor_reply(&a, &args, &kernel).await;
        assert_eq!(r["arg"], json!(arg), "{r}");
        assert!(r["error"].as_str().unwrap().contains(text), "{r}");
    }
    assert_eq!(
        monitor::monitors_reply(&kernel, &a),
        json!({"monitors": []})
    );
    let r = monitor::unmonitor_reply(&a, 99, &kernel).await;
    assert_eq!(
        r,
        json!({"error": "exec_bridge: no monitor 99", "reason": "not_found", "monitor_id": 99})
    );
}

/// A filed monitor is listed for its owner alone, as it was asked for, until
/// `unmonitor` ends it; another agent can neither see nor end it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_monitor_is_its_owners_until_unmonitored() {
    let kernel = kernel_with(&["runner", "other", "boss"]);
    may_tell_boss(&kernel);
    let (a, other) = (runner(), AgentId::from("other"));
    file(&kernel, 9, job("runner"));
    let filed = fantastic_kernel::send::as_operator(monitor::monitor_reply(
        &a,
        &watch(9, "boss", Some("^FAIL")),
        &kernel,
    ))
    .await;
    let mid = filed["monitor_id"].as_i64().expect("a monitor id");
    assert_eq!(
        filed,
        json!({
            "monitor_id": mid, "job_id": 9, "notify": "boss", "match": "^FAIL",
            "every": 5, "tail": 10, "label": "build",
        })
    );
    assert_eq!(
        monitor::monitors_reply(&kernel, &a),
        json!({"monitors": [{
            "monitor_id": mid, "job_id": 9, "notify": "boss", "match": "^FAIL",
            "every": 5, "tail": 10, "label": "build",
            "delivered": 0, "pending": 0, "status": "running", "error": null,
        }]})
    );
    assert_eq!(
        monitor::monitors_reply(&kernel, &other),
        json!({"monitors": []})
    );
    let r = monitor::unmonitor_reply(&other, mid, &kernel).await;
    assert_eq!(r["reason"], json!("not_found"), "{r}");
    assert_eq!(
        monitor::monitors_reply(&kernel, &a)["monitors"][0]["monitor_id"],
        json!(mid)
    );
    let r = fantastic_kernel::send::as_operator(monitor::unmonitor_reply(&a, mid, &kernel)).await;
    assert_eq!(r, json!({"unmonitored": true, "monitor_id": mid}));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while monitor::monitors_reply(&kernel, &a) != json!({"monitors": []}) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the ended monitor is still listed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ─── terminal jobs ───────────────────────────────────────────────────────────

/// The terminal verbs are a PTY job's: on a pipe job each is refused by `job_id`,
/// saying what kind of job it wants.
#[tokio::test]
async fn the_terminal_verbs_refuse_a_pipe_job() {
    let kernel = Kernel::new();
    let a = runner();
    file(&kernel, 7, job("runner"));
    let started = "a PTY job (started with `pty`)";
    for (verb, got, want) in [
        (
            "write",
            pty::write_reply(&kernel, &a, 7, Some("x"), None, None).await,
            started,
        ),
        ("resize", pty::resize_reply(&kernel, &a, 7, 80, 24), started),
        ("ack", pty::ack_reply(&kernel, &a, 7, 1), started),
        (
            "paste_image",
            pty::paste_image_text(&kernel, &a, 7),
            started,
        ),
        (
            "output",
            pty::output_reply(&kernel, &a, 7, None),
            "a PTY job (a pipe job's output is in `status`)",
        ),
    ] {
        assert_eq!(got["reason"], json!("bad_arg"), "{verb}: {got}");
        assert_eq!(got["arg"], json!("job_id"), "{verb}: {got}");
        assert!(got["error"].as_str().unwrap().contains(want), "{got}");
    }
}

/// A terminal job with nothing running in it: the PTY is real, the slave end stays
/// open in the test.
#[cfg(unix)]
fn terminal(kernel: &Kernel, id: i64) -> (Arc<pty::Pty>, crate::sys::PtySlave) {
    let (master, slave) = crate::sys::open_pty(80, 24).expect("a pty");
    let term = pty::Pty::new(master, 80, 24);
    let mut j = job("runner");
    j.pty = Some(Arc::clone(&term));
    file(kernel, id, j);
    (term, slave)
}

/// What the terminal echoes back within a moment, as text.
#[cfg(unix)]
async fn echoed(term: &pty::Pty, want: &str) -> String {
    let mut seen = String::new();
    let mut buf = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !seen.contains(want) && tokio::time::Instant::now() < deadline {
        if let Ok(Ok(n)) =
            tokio::time::timeout(Duration::from_millis(200), term.master().read(&mut buf)).await
        {
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    }
    seen
}

/// A terminal job's size is what it was opened with until `resize` changes it, and
/// `status` shows it; `write` takes exactly one of `data` and `bytes` and types it
/// whole into the terminal; a job that has ended takes no more keys.
#[cfg(unix)]
#[tokio::test]
async fn a_terminal_job_is_resized_and_typed_into_while_it_lives() {
    let kernel = Kernel::new();
    let a = runner();
    let (term, _slave) = terminal(&kernel, 7);
    assert_eq!(term.dims(), (80, 24));
    let r = pty::resize_reply(&kernel, &a, 7, 100, 30);
    assert_eq!(r, json!({"resized": true, "cols": 100, "rows": 30}));
    assert_eq!(term.dims(), (100, 30));
    {
        let table = jobs::jobs(&kernel);
        let g = table.lock();
        let snap = jobs::snap(TaskId(7), g.get(&(a.clone(), TaskId(7))).unwrap(), false);
        assert_eq!(
            (&snap["pty"], &snap["cols"], &snap["rows"]),
            (&json!(true), &json!(100), &json!(30))
        );
    }
    for (data, bytes) in [(Some("x"), Some("y")), (None, None)] {
        let r = pty::write_reply(&kernel, &a, 7, data, bytes, None).await;
        assert_eq!(r["reason"], json!("bad_arg"), "{r}");
        assert_eq!(r["arg"], json!("data"), "{r}");
    }
    let r = pty::write_reply(&kernel, &a, 7, Some("typed-data\n"), None, None).await;
    assert_eq!(r, json!({"written": 11}));
    let r = pty::write_reply(&kernel, &a, 7, None, Some("as-bytes\n"), None).await;
    assert_eq!(r, json!({"written": 9}));
    let r = pty::write_reply(&kernel, &a, 7, None, None, Some(b"raw-body\n")).await;
    assert_eq!(r, json!({"written": 9}));
    let seen = echoed(&term, "raw-body").await;
    for typed in ["typed-data", "as-bytes", "raw-body"] {
        assert!(
            seen.contains(typed),
            "{typed} never reached the terminal: {seen:?}"
        );
    }
    // a fresh job has nothing to replay and owes no ack
    assert_eq!(pty::output_reply(&kernel, &a, 7, None)["output"], json!(""));
    assert_eq!(
        pty::ack_reply(&kernel, &a, 7, 10),
        json!({"unacked": 0, "paused": false})
    );
    // the job's process is gone: its terminal takes nothing more
    jobs::jobs(&kernel)
        .lock()
        .get_mut(&(a.clone(), TaskId(7)))
        .unwrap()
        .exit_code = Some(0);
    let want = json!({"error": "exec_bridge: job 7 has ended", "reason": "not_found", "job_id": 7});
    assert_eq!(
        pty::write_reply(&kernel, &a, 7, Some("x"), None, None).await,
        want
    );
    assert_eq!(pty::resize_reply(&kernel, &a, 7, 80, 24), want);
    assert_eq!(pty::ack_reply(&kernel, &a, 7, 1), want);
}

/// A pasted image is written to a scratch file named by its type, and the file's path
/// is typed at the cursor with a space and no newline, so pasting submits nothing. On
/// the text channel there are no bytes to paste, and an image over the cap is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_pasted_image_becomes_a_file_whose_path_is_typed() {
    let kernel = Kernel::new();
    let a = runner();
    let (term, _slave) = terminal(&kernel, 7);
    let r = pty::paste_image_text(&kernel, &a, 7);
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(r["arg"], json!("data"), "{r}");
    let big = vec![0u8; pty::MAX_PASTE_IMAGE + 1];
    let r = pty::paste_image_reply(&kernel, &a, 7, crate::Mime::Png, &big).await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("at most 5242880 bytes"),
        "{r}"
    );
    let image = b"\x89PNG not really";
    let r = pty::paste_image_reply(&kernel, &a, 7, crate::Mime::Jpeg, image).await;
    assert_eq!(r["bytes"], json!(image.len()), "{r}");
    let path = std::path::PathBuf::from(r["path"].as_str().expect("a path"));
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("jpg"));
    assert_eq!(std::fs::read(&path).expect("the scratch file"), image);
    let typed = format!("{} ", path.display());
    let seen = echoed(&term, &typed).await;
    assert!(seen.contains(&typed), "{seen:?}");
    assert!(!seen.contains('\n'), "the paste submitted: {seen:?}");
    // a second paste lands beside the first, under another name
    let again = pty::paste_image_reply(&kernel, &a, 7, crate::Mime::Png, image).await;
    let second = std::path::PathBuf::from(again["path"].as_str().expect("a path"));
    assert_eq!(second.parent(), path.parent());
    assert_ne!(second, path);
    let _ = std::fs::remove_dir_all(path.parent().expect("the scratch dir"));
}

/// The scratch file's random name part is eight hex characters from the OS.
#[test]
fn a_random_name_is_eight_hex_characters() {
    let (a, b) = (crate::rand_hex8(), crate::rand_hex8());
    for n in [&a, &b] {
        assert_eq!(n.len(), 8, "{n}");
        assert!(n.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')), "{n}");
    }
    assert_ne!(a, b);
}

/// A monitor ended before its task first ran (the cancel lands first, and the task's
/// body is dropped unpolled) is gone like any other: it is not left listed as running
/// with nothing behind it.
#[tokio::test]
async fn a_monitor_ended_before_its_task_first_ran_is_not_left_listed() {
    let kernel = kernel_with(&["runner", "boss"]);
    may_tell_boss(&kernel);
    let a = runner();
    file(&kernel, 9, job("runner"));
    // one thread, and nothing yields between the filing and the cancel: the monitor's
    // task has not run yet when it is cancelled
    let mid = fantastic_kernel::send::as_operator(async {
        let filed = monitor::monitor_reply(&a, &watch(9, "boss", None), &kernel).await;
        let mid = filed["monitor_id"].as_i64().expect("a monitor id");
        let r = monitor::unmonitor_reply(&a, mid, &kernel).await;
        assert_eq!(r, json!({"unmonitored": true, "monitor_id": mid}));
        mid
    })
    .await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        monitor::monitors_reply(&kernel, &a),
        json!({"monitors": []}),
        "monitor {mid} is listed with no task"
    );
}
