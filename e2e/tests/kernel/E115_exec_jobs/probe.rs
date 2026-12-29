//! kernel/exec_jobs — exec_bridge jobs over REST, end to end. NO MODEL.
//!
//! Why whole product: real OS child processes and a PTY run behind the packaged host's REST and ws faces; cancel must kill the OS process and job events must arrive over the wire.
//!
//! The kernel's own `exec_bridge` on the PACKAGED rust host, every call through
//! `web_rest`, its events watched over the `ws` face (`ws` reaches `ex` by its
//! seeded `rest` line; `ex` keeps no list of callers):
//!
//!   1. the allowlist: an allow-listed command runs as a job; a line that matches no
//!      pattern is refused `unauthorized` and starts nothing; a record whose only
//!      pattern is a BROKEN regex permits nothing; `update_agent` refuses a broken one;
//!      `start` acks at once with the job id and `running` (#839), the end is read
//!      from `status`/`job_done`, and a `job_started` event named the job while it ran;
//!   2. `job_done` is exactly {type, job_id, exit_code, ok, lines, last_line} — no
//!      stdout/stderr — for a clean exit and a failing one;
//!   3. `tail`/`grep` on a job that printed > 256 KiB: the ring keeps the newest
//!      256 KiB of lines (bytes = len(line)+1), grep's `dropped` counts the rest, a
//!      tail's `dropped` counts every line it leaves out (the ring's and those before
//!      its `lines`, #1291), `printed` counts all; `stream` filters stdout/stderr;
//!   4. a PTY job: `write` reaches it, `tail` and `output` read it, `job_done` is
//!      exactly {type, job_id, exit_code, ok}, `status` carries cols/rows;
//!      a viewer's socket that closes on a PTY job its backlog paused frees the job,
//!      which reads on to its end (#1317);
//!   5. kernel `cancel task_id=<job_id>` on a running job: `ps` listed it, the OS
//!      process is gone, the row settles `stopped` and leaves `ps`;
//!   6. `status` shape: one job (with `cwd`) and the summary (every job, `{job_id, status, exit_code, started_at, pty}`);
//!   7. a program agent (#935): its program is the one job in its exec agent's list and
//!      answers a call; stopped, its process and its job are gone and a call says so; a
//!      command its exec agent does not allow is told and starts nothing; a host stop
//!      leaves no program process.
//!
//! Every job is a Python interpreter running a `-c` program (absolute path, so the
//! child needs no PATH; output written as bytes, so no OS rewrites a line ending) —
//! the same fixture on every OS.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::ws::{collect, EventLog, WsWatcher};
use fantastic_e2e::{oslayer, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "exec_jobs",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

// 20000 lines of 32 chars: 33 ring bytes each (line + 1) → 7943 fit in 256 KiB.
const BIG_N: i64 = 20000;
const BIG_W: i64 = 32;
const RING: i64 = 256 * 1024;
const KEPT: i64 = RING / (BIG_W + 1);
const BIG: &str = "import sys; o = sys.stdout.buffer\nfor i in range(1, 20000 + 1): o.write(b'line %06d xxxxxxxxxxxxxxxxxxxx\\n' % i)";
// past the 100 000 unacked chars that pause a terminal job a viewer acked
const FLOOD: &str = "import sys; sys.stdout.write('x' * 500000 + '\\nLAST\\n')";
/// A program agent's program: one verb, its own process id.
const PROG: &str = "import os\nimport fantastic_agent as fa\n\nfa.serve({'pid': lambda p: {'pid': os.getpid()}})\n";
const ONE_TWO: &str = "import sys; sys.stdout.buffer.write(b'one\\ntwo\\n')";
const DONE_KEYS: [&str; 6] = ["type", "job_id", "exit_code", "ok", "lines", "last_line"];
const PTY_DONE_KEYS: [&str; 4] = ["type", "job_id", "exit_code", "ok"];
const SNAP_KEYS: [&str; 8] = [
    "job_id",
    "status",
    "exit_code",
    "started_at",
    "lines",
    "last_line",
    "command",
    "args",
];

fn snap_keys(extra: &[&str], pty: bool) -> BTreeSet<String> {
    let mut s: BTreeSet<String> = SNAP_KEYS.iter().map(|k| (*k).to_string()).collect();
    s.insert("pty".into());
    let _ = pty;
    s.extend(extra.iter().map(|k| (*k).to_string()));
    s
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

fn keyset(ks: &[&str]) -> BTreeSet<String> {
    ks.iter().map(|k| (*k).to_string()).collect()
}

/// Quotes one word for a POSIX shell.
fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

/// The least environment a spawned interpreter needs: nothing on POSIX; on Windows
/// `SYSTEMROOT`.
fn child_env() -> Value {
    if cfg!(windows) {
        json!({"SYSTEMROOT": fantastic_e2e::probe::knob("SYSTEMROOT").unwrap_or_default()})
    } else {
        json!({})
    }
}

/// A PTY line as the program wrote it: escapes and the trailing CR off.
fn plain(re: &Regex, line: &str) -> String {
    re.replace_all(line, "")
        .trim_end_matches('\r')
        .trim()
        .to_string()
}

async fn pollv<T, F, Fut>(what: &str, timeout: f64, mut f: F) -> Result<Option<T>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<T>>>,
{
    let v = poll(
        Duration::from_secs_f64(timeout),
        Duration::from_millis(50),
        &mut f,
    )
    .await?;
    if v.is_none() {
        println!("  .. timed out waiting for {what}");
    }
    Ok(v)
}

struct Fx {
    hk: Arc<HostKernel>,
    py: String,
    seen: EventLog,
}

impl Fx {
    async fn ex(&self, payload: Value, target: &str) -> Result<Value> {
        let r = self
            .hk
            .send_timeout(target, payload, Duration::from_secs(60))
            .await?;
        Ok(if r.is_object() {
            r.data
        } else {
            json!({"error": format!("non-dict reply {}", r.data)})
        })
    }

    fn start_payload(&self, program: &str, kw: &Value) -> Value {
        let mut p = json!({"type": "start", "command": self.py, "args": ["-c", program]});
        if let (Some(m), Some(k)) = (p.as_object_mut(), kw.as_object()) {
            m.extend(k.clone());
        }
        p
    }

    /// `start` acks at once with the job (#839): its id and `running`.
    async fn ack(&self, program: &str, kw: Value) -> Result<Value> {
        self.ex(self.start_payload(program, &kw), "ex").await
    }

    /// A job to its END: acked, then `status` until it stops running, then its lines.
    async fn start(&self, program: &str, kw: Value) -> Result<Value> {
        let ack = self.ack(program, kw).await?;
        if !ack["job_id"].is_i64() {
            return Ok(ack);
        }
        let jid = ack["job_id"].clone();
        let end = pollv("the job to end", 60.0, || async {
            let s = self.status(&jid).await?;
            Ok((s["status"] != "running").then_some(s))
        })
        .await?
        .unwrap_or(json!({}));
        let t = self
            .ex(json!({"type": "tail", "job_id": jid, "lines": 200}), "ex")
            .await?;
        Ok(
            json!({"job_id": jid, "status": end["status"], "exit_code": end["exit_code"], "lines": t["lines"]}),
        )
    }

    fn started_event(&self, jid: &Value) -> Option<Value> {
        self.seen
            .snapshot()
            .into_iter()
            .find(|e| e["type"] == "job_started" && &e["job_id"] == jid)
    }

    fn done_event(&self, jid: &Value) -> Option<Value> {
        self.seen
            .snapshot()
            .into_iter()
            .find(|e| e["type"] == "job_done" && &e["job_id"] == jid)
    }

    /// A job that RUNS ON: its ack names it.
    async fn started(&self, program: &str, kw: Value) -> Result<Value> {
        Ok(self.ack(program, kw).await?["job_id"].clone())
    }

    async fn status(&self, jid: &Value) -> Result<Value> {
        let r = self
            .ex(json!({"type": "status", "job_id": jid}), "ex")
            .await?;
        Ok(r["jobs"]
            .as_array()
            .and_then(|j| j.first().cloned())
            .unwrap_or(json!({})))
    }

    async fn job_count(&self) -> Result<usize> {
        Ok(self.ex(json!({"type": "status"}), "ex").await?["jobs"]
            .as_array()
            .map_or(0, Vec::len))
    }
}

fn line_list(r: &Value) -> Vec<Value> {
    r["lines"]
        .as_array()
        .map(|ls| ls.iter().map(|x| x["line"].clone()).collect())
        .unwrap_or_default()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-exec-jobs-")?;
    let run_dir = work.join("run");
    std::fs::create_dir_all(&run_dir)?;
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let py_line = regex::escape(&shell_quote(&py));
    // A record carrying a BROKEN regex can only arrive from disk (update_agent
    // refuses one): seeded under the rest leg before the kernel boots.
    let broken = work.join(".fantastic/agents/web/agents/rest/agents/ex_broken");
    std::fs::create_dir_all(&broken)?;
    std::fs::write(
        broken.join("agent.yaml"),
        serde_yaml::to_string(&json!({
            "id": "ex_broken", "handler_module": "exec_bridge.tools", "parent_id": "rest",
            "cwd": run_dir.to_string_lossy(), "env": child_env(), "allowed": [format!("{py_line} -c (.*")]}))?,
    )?;
    let mut c = Checks::new();
    let out = steps(&spec, &work, &run_dir, &py, &py_line, &mut c).await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

#[allow(clippy::too_many_lines)]
async fn steps(
    spec: &fantastic_e2e::host::KernelSpec,
    work: &std::path::Path,
    run_dir: &std::path::Path,
    py: &str,
    py_line: &str,
    c: &mut Checks,
) -> Result<()> {
    let hk = Arc::new(HostKernel::boot(spec, work).await?);
    let root = hk.root_id.clone();
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": "ex",
                       "cwd": run_dir.to_string_lossy(), "env": child_env(), "allowed": [format!("{py_line} -c .*")]}))
        .await?;
    c.need(
        rec["id"] == "ex",
        format!("create ex: {}", short(&rec, 200)),
    );
    let fx = Fx {
        hk: hk.clone(),
        py: py.to_string(),
        seen: collect(hk.port, "ex"),
    };
    let esc = Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")?;

    // 1 · the allowlist. The first job doubles as the watcher's barrier: its
    // job_done arriving proves the ws watch is live.
    let ack = fx.ack("import time; time.sleep(0.5)", json!({})).await?;
    c.need(
        ack["job_id"].is_i64() && ack["status"] == "running",
        format!("start acks at once with the job id: {ack}"),
    );
    let s = fx.start(ONE_TWO, json!({})).await?;
    let mut jid = s["job_id"].clone();
    c.need(
        jid.is_i64()
            && s["status"] == "done"
            && s["exit_code"] == 0
            && line_list(&s) == vec![json!("one"), json!("two")],
        format!("an allow-listed line runs a job, and its end reads from status and tail: {s}"),
    );
    let mut ev = pollv("job_done of the first job", 5.0, || async {
        Ok(fx.done_event(&jid))
    })
    .await?;
    if ev.is_none() {
        // The watch may have registered after the job ended: one more job.
        jid = fx.start(ONE_TWO, json!({})).await?["job_id"].clone();
        ev = pollv("job_done (retry after watch)", 30.0, || async {
            Ok(fx.done_event(&jid))
        })
        .await?;
    }
    c.need(ev.is_some(), "job_done arrives on the agent's event stream");
    let ev = ev.unwrap_or(json!({}));
    c.need(
        keys(&ev) == keyset(&DONE_KEYS),
        format!(
            "job_done keys exactly {:?}: {:?}",
            {
                let mut k = DONE_KEYS.to_vec();
                k.sort_unstable();
                k
            },
            keys(&ev)
        ),
    );
    c.need(
        ev["exit_code"] == 0 && ev["ok"] == true && ev["lines"] == 2 && ev["last_line"] == "two",
        format!("job_done values: {ev}"),
    );
    c.need(
        ev.get("stdout").is_none() && ev.get("stderr").is_none(),
        "job_done carries no stdout/stderr",
    );

    let before = fx.job_count().await?;
    let r = fx
        .ex(
            json!({"type": "start", "command": py, "args": ["-V"]}),
            "ex",
        )
        .await?;
    c.need(
        r["reason"] == "unauthorized" && r.get("job_id").is_none(),
        format!(
            "a line no pattern matches is refused unauthorized: {}",
            short(&r, 200)
        ),
    );
    let after = fx.job_count().await?;
    c.need(
        after == before,
        format!("the refused line started nothing ({before} → {after} jobs)"),
    );
    let r = fx
        .ex(
            json!({"type": "start", "command": format!("{py} -c print(1)")}),
            "ex",
        )
        .await?;
    c.need(
        r["reason"] == "unauthorized",
        format!(
            "a whole line in `command` is one word, refused: {}",
            short(&r, 160)
        ),
    );

    let r = fx
        .ex(
            json!({"type": "start", "command": py, "args": ["-c", "print(1)"]}),
            "ex_broken",
        )
        .await?;
    c.need(
        r["reason"] == "unauthorized" && r.get("job_id").is_none(),
        format!(
            "a broken `allowed` regex permits nothing: {}",
            short(&r, 200)
        ),
    );
    let r = hk
        .send(
            &root,
            json!({"type": "update_agent", "id": "ex", "allowed": [format!("{py_line} (.*")]}),
        )
        .await?;
    c.need(
        truthy(&r["error"]) && r["updated"] != true,
        format!("update_agent refuses a broken regex: {}", short(&r, 200)),
    );
    let r = fx.start("print('still')", json!({})).await?;
    c.need(
        r["job_id"].is_i64(),
        format!(
            "the refused update left the allowlist as it was: {}",
            short(&r, 160)
        ),
    );

    // 2 · a failing job: exit code, ok, stderr counted as lines
    let j2 = fx
        .start(
            "import sys\nsys.stdout.buffer.write(b'out1\\n'); sys.stdout.flush()\nsys.stderr.buffer.write(b'err1\\n'); sys.stderr.flush()\nsys.stdout.buffer.write(b'out2\\n'); sys.exit(3)",
            json!({}),
        )
        .await?["job_id"]
        .clone();
    let ev2 = pollv("job_done of the failing job", 30.0, || async {
        Ok(fx.done_event(&j2))
    })
    .await?
    .unwrap_or(json!({}));
    // (a job started once the watch is live, so its announcement is seen)
    c.need(
        fx.started_event(&j2).is_some(),
        "job_started named the job while it ran",
    );
    c.need(
        keys(&ev2) == keyset(&DONE_KEYS)
            && ev2["exit_code"] == 3
            && ev2["ok"] == false
            && ev2["lines"] == 3,
        format!("a failing job's job_done: {ev2}"),
    );
    let t = fx
        .ex(
            json!({"type": "tail", "job_id": j2, "stream": "stderr"}),
            "ex",
        )
        .await?;
    c.need(
        line_list(&t) == vec![json!("err1")]
            && t["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .all(|x| x["stream"] == "stderr"),
        format!("tail stream=stderr: {}", t["lines"]),
    );
    let t = fx
        .ex(
            json!({"type": "tail", "job_id": j2, "stream": "stdout"}),
            "ex",
        )
        .await?;
    c.need(
        line_list(&t) == vec![json!("out1"), json!("out2")],
        format!("tail stream=stdout: {}", t["lines"]),
    );
    let st = fx.status(&j2).await?;
    c.need(
        st["status"] == "failed",
        format!("status of a failing job: {st}"),
    );

    // 3 · > 256 KiB of output: the ring
    let jb = fx.start(BIG, json!({})).await?["job_id"].clone();
    let st = pollv("the big job to end", 120.0, || async {
        let s = fx.status(&jb).await?;
        Ok((s["status"] != "running").then_some(s))
    })
    .await?
    .unwrap_or(json!({}));
    c.need(
        st["status"] == "done" && st["lines"] == BIG_N,
        format!("the big job ends with {BIG_N} lines: {}", short(&st, 200)),
    );
    let evb = pollv("job_done of the big job", 60.0, || async {
        Ok(fx.done_event(&jb))
    })
    .await?
    .unwrap_or(json!({}));
    c.need(
        evb["lines"] == BIG_N && keys(&evb) == keyset(&DONE_KEYS),
        format!(
            "big job_done: {}",
            json!({"lines": evb["lines"], "exit_code": evb["exit_code"]})
        ),
    );
    let t = fx
        .ex(json!({"type": "tail", "job_id": jb, "lines": 3}), "ex")
        .await?;
    let tl = t["lines"].as_array().cloned().unwrap_or_default();
    c.need(
        tl.iter().map(|x| x["n"].clone()).collect::<Vec<_>>()
            == vec![json!(BIG_N - 2), json!(BIG_N - 1), json!(BIG_N)]
            && tl.last().is_some_and(|l| {
                l["line"] == format!("line {BIG_N:06} xxxxxxxxxxxxxxxxxxxx").as_str()
                    && l["stream"] == "stdout"
            }),
        format!("tail reads the newest lines: {}", t["lines"]),
    );
    c.need(
        t["printed"] == BIG_N && t["dropped"] == BIG_N - 3,
        format!(
            "tail: printed={} dropped={} (want {BIG_N}, {})",
            t["printed"],
            t["dropped"],
            BIG_N - 3
        ),
    );
    let tk = keys(&t);
    c.need(
        ["job_id", "status", "lines", "printed", "dropped"]
            .iter()
            .all(|k| tk.contains(*k)),
        format!("tail shape: {tk:?}"),
    );
    let first_kept = BIG_N - KEPT + 1;
    let g = fx
        .ex(
            json!({"type": "grep", "job_id": jb, "match": format!("^line {first_kept:06} ")}),
            "ex",
        )
        .await?;
    c.need(
        g["total"] == 1 && g["matches"][0]["line"] == first_kept,
        format!(
            "grep finds the oldest kept line {first_kept}: {}",
            short(&g, 200)
        ),
    );
    let g = fx
        .ex(
            json!({"type": "grep", "job_id": jb, "match": format!("^line {:06} ", first_kept - 1)}),
            "ex",
        )
        .await?;
    c.need(
        g["total"] == 0,
        format!("grep cannot find a dropped line: total={}", g["total"]),
    );
    let g = fx
        .ex(
            json!({"type": "grep", "job_id": jb, "match": "^line 0199[0-9]{2} ", "lines": 5}),
            "ex",
        )
        .await?;
    let last: Vec<Value> = g["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| m["line"].clone())
        .collect();
    c.need(
        g["total"] == 100
            && last == (19995..20000).map(|n| json!(n)).collect::<Vec<_>>()
            && g["scanned"] == KEPT
            && g["dropped"] == BIG_N - KEPT,
        format!(
            "grep: total={} scanned={} dropped={} last={last:?}",
            g["total"], g["scanned"], g["dropped"]
        ),
    );
    let r = fx
        .ex(json!({"type": "tail", "job_id": jb, "lines": 501}), "ex")
        .await?;
    c.need(
        r["reason"] == "bad_arg",
        format!("tail lines > 500 refused: {}", short(&r, 120)),
    );
    let r = fx
        .ex(json!({"type": "grep", "job_id": jb, "match": "("}), "ex")
        .await?;
    c.need(
        r["reason"] == "bad_arg",
        format!("grep with a broken regex refused: {}", short(&r, 120)),
    );

    // 4 · a PTY job
    let jp = fx
        .started(
            "x = input(); print('got:' + x)",
            json!({"pty": {"cols": 100, "rows": 30}}),
        )
        .await?;
    c.need(jp.is_i64(), format!("a PTY start names its job: {jp}"));
    let sj = fx.status(&jp).await?;
    c.need(
        sj["pty"] == true && sj["cols"] == 100 && sj["rows"] == 30,
        format!("PTY status carries cols/rows: {sj}"),
    );
    let w = fx
        .ex(json!({"type": "write", "job_id": jp, "data": "zz\r"}), "ex")
        .await?;
    c.need(!truthy(&w["error"]), format!("write to the PTY: {w}"));
    let evp = pollv("job_done of the PTY job", 30.0, || async {
        Ok(fx.done_event(&jp))
    })
    .await?
    .unwrap_or(json!({}));
    c.need(
        keys(&evp) == keyset(&PTY_DONE_KEYS) && evp["exit_code"] == 0 && evp["ok"] == true,
        format!("PTY job_done exactly {:?}: {evp}", {
            let mut k = PTY_DONE_KEYS.to_vec();
            k.sort_unstable();
            k
        }),
    );
    let t = fx.ex(json!({"type": "tail", "job_id": jp}), "ex").await?;
    let tl = t["lines"].as_array().cloned().unwrap_or_default();
    c.need(
        tl.iter()
            .any(|x| plain(&esc, x["line"].as_str().unwrap_or("")) == "got:zz")
            && tl.iter().all(|x| x["stream"] == "pty"),
        format!("tail on a PTY job: {}", t["lines"]),
    );
    let o = fx.ex(json!({"type": "output", "job_id": jp}), "ex").await?;
    c.need(
        o["output"].as_str().is_some_and(|s| s.contains("got:zz")),
        format!("output replays the PTY ring: {}", short(&o, 160)),
    );

    // 4b · a viewer that leaves holds nothing: its socket watched the terminal, the
    // output it never acked paused the job, and the socket closes (a closed page, a
    // lost connection). The probe's own watch on `ex` stays the whole time.
    let viewer = WsWatcher::connect(hk.port, "ex", true).await?;
    let jv = fx
        .started(FLOOD, json!({"pty": {"cols": 100, "rows": 30}}))
        .await?;
    let held = pollv("the viewer's backlog to pause the terminal", 30.0, || async {
        let a = fx
            .ex(json!({"type": "ack", "job_id": jv, "chars": 0}), "ex")
            .await?;
        Ok((a["paused"] == true).then_some(a))
    })
    .await?;
    c.need(
        held.is_some(),
        format!("an unacked flood pauses the PTY job {jv} while a viewer watches"),
    );
    viewer.close().await;
    let sv = pollv("the paused PTY job to end", 30.0, || async {
        let s = fx.status(&jv).await?;
        Ok((s["status"] != "running").then_some(s))
    })
    .await?
    .unwrap_or(json!({}));
    let tv = fx
        .ex(json!({"type": "tail", "job_id": jv, "lines": 3}), "ex")
        .await?;
    c.need(
        sv["status"] == "done"
            && line_list(&tv)
                .iter()
                .any(|l| plain(&esc, l.as_str().unwrap_or("")) == "LAST"),
        format!(
            "the viewer's socket closed and the job read on to its end: {sv} · {}",
            short(&tv["lines"], 160)
        ),
    );

    // 5 · cancel a running job
    let jc = fx
        .started(
            "import os, sys, time\nsys.stdout.buffer.write(b'%d\\n' % os.getpid()); sys.stdout.flush()\ntime.sleep(60)",
            json!({}),
        )
        .await?;
    let pid_line = pollv("the sleeper's pid", 30.0, || async {
        let t = fx.ex(json!({"type": "tail", "job_id": jc}), "ex").await?;
        Ok(t["lines"].as_array().and_then(|l| l.first().cloned()))
    })
    .await?;
    let pid: Option<u32> = pid_line
        .as_ref()
        .and_then(|l| l["line"].as_str())
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse().ok());
    c.need(
        pid.is_some(),
        format!(
            "the sleeper printed its pid: {}",
            pid_line.clone().unwrap_or(Value::Null)
        ),
    );
    let ps = hk.send("kernel", json!({"type": "ps"})).await?;
    c.need(
        ps["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|t| t["id"] == jc),
        format!("ps lists the running job {jc}"),
    );
    let cn = hk
        .send("kernel", json!({"type": "cancel", "task_id": jc}))
        .await?;
    c.need(
        cn["cancelled"] == true
            && cn["killed"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|k| *k == jc),
        format!("cancel task_id=<job_id>: {}", cn.data),
    );
    let sc = pollv("the cancelled row to settle", 30.0, || async {
        let s = fx.status(&jc).await?;
        Ok((s["status"] == "stopped").then_some(s))
    })
    .await?;
    let sc = match sc {
        Some(s) => s,
        None => fx.status(&jc).await?,
    };
    c.need(
        sc["status"] == "stopped",
        format!("the cancelled job settles stopped: {sc}"),
    );
    let dead = match pid {
        Some(p) => pollv("the OS process to die", 10.0, || async {
            Ok((!oslayer::pid_alive(p)).then_some(()))
        })
        .await?
        .is_some(),
        None => false,
    };
    c.need(
        dead,
        format!(
            "the OS process {} is gone",
            pid.map_or("None".into(), |p| p.to_string())
        ),
    );
    let ps = hk.send("kernel", json!({"type": "ps"})).await?;
    c.need(
        !ps["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|t| t["id"] == jc),
        "the cancelled job left ps",
    );

    // 6 · status shape
    let one = fx
        .ex(json!({"type": "status", "job_id": jid}), "ex")
        .await?;
    let oj = one["jobs"]
        .as_array()
        .and_then(|j| j.first().cloned())
        .unwrap_or(json!({}));
    c.need(
        keys(&oj) == snap_keys(&["cwd"], false)
            && oj["cwd"] == run_dir.to_string_lossy().as_ref()
            && oj["command"] == py
            && oj["args"] == json!(["-c", ONE_TWO])
            && oj["status"] == "done"
            && oj["exit_code"] == 0
            && oj["started_at"].is_number(),
        format!("status job_id=: {oj}"),
    );
    let all = fx.ex(json!({"type": "status"}), "ex").await?;
    let allj = all["jobs"].as_array().cloned().unwrap_or_default();
    let want: BTreeSet<String> = ["job_id", "status", "exit_code", "started_at", "pty"]
        .iter()
        .map(|k| (*k).to_string())
        .collect();
    c.need(
        allj.len() >= 6
            && allj.iter().all(|j| keys(j) == want)
            && allj
                .iter()
                .any(|j| j["job_id"] == jid && j["status"] != "running"),
        format!(
            "status summary: every job, short, {} rows, keys {:?}",
            allj.len(),
            allj.iter().flat_map(keys).collect::<BTreeSet<_>>()
        ),
    );
    let r = fx
        .ex(json!({"type": "status", "job_id": "one"}), "ex")
        .await?;
    c.need(
        r["reason"] == "bad_arg",
        format!("a job_id that is no number is refused: {}", short(&r, 120)),
    );
    let r = fx
        .ex(json!({"type": "status", "job_id": 999_999_999}), "ex")
        .await?;
    c.need(
        r["reason"] == "not_found",
        format!("an unknown job_id: {}", short(&r, 120)),
    );

    // 7 · a program agent's program is a job of its exec agent (#935)
    let verbs = json!({"pid": {"doc": "The program's process id. Returns {pid}.",
                               "schema": {"type": "object", "properties": {}}}});
    let mut prog = fantastic_e2e::kernel_fx::dialects::program(work, "prog", PROG, &verbs)?;
    prog["agents"][0]["env"] = child_env();
    let rec = hk.create(prog).await?;
    c.need(
        rec["id"] == "prog",
        format!("create prog: {}", short(&rec, 200)),
    );
    let pid_of = |r: &Value| r["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
    let said = hk.send("prog", json!({"type": "pid"})).await?;
    let pid = pid_of(&said).unwrap_or(0);
    c.need(
        pid != 0 && Some(pid) != hk.pid() && oslayer::pid_alive(pid),
        format!(
            "the program answers a call, from its own process: {}",
            short(&said, 200)
        ),
    );
    let st = hk.send("prog_exec", json!({"type": "status"})).await?;
    let running = |st: &Value| {
        let jobs = st["jobs"].as_array().cloned().unwrap_or_default();
        jobs.iter().filter(|j| j["status"] == "running").count()
    };
    c.need(
        st["jobs"].as_array().map(Vec::len) == Some(1) && running(&st) == 1,
        format!(
            "the program is the one job in its exec agent's list: {}",
            short(&st, 300)
        ),
    );
    let _ = hk
        .send(
            "prog",
            json!({"type": "shutdown", "reason": "stopped by the test"}),
        )
        .await?;
    let gone = pollv("the stopped program's process to go", 10.0, || async {
        Ok((!oslayer::pid_alive(pid)).then_some(()))
    })
    .await?;
    let st = hk.send("prog_exec", json!({"type": "status"})).await?;
    let after = hk.send("prog", json!({"type": "pid"})).await?;
    c.need(
        gone.is_some() && running(&st) == 0 && after["reason"] == "transport_closed",
        format!(
            "a stopped program is gone: its process, its job, and a call says so: {} / {}",
            short(&st, 200),
            short(&after, 200)
        ),
    );
    // a command its exec agent does not allow is not started, and the call says who refused
    let mut no = fantastic_e2e::kernel_fx::dialects::program(work, "prog_no", PROG, &verbs)?;
    no["agents"][0]["allowed"] = json!(["^never$"]);
    no["agents"][0]["shell"] = json!(false);
    no["agents"][0]["env"] = child_env();
    let rec = hk.create(no).await?;
    c.need(
        rec["id"] == "prog_no",
        format!("create prog_no: {}", short(&rec, 200)),
    );
    let refused = hk.send("prog_no", json!({"type": "pid"})).await?;
    let st = hk.send("prog_no_exec", json!({"type": "status"})).await?;
    c.need(
        refused["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("prog_no: prog_no_exec refused start: "))
            && st["jobs"] == json!([]),
        format!(
            "a command the exec agent does not allow is told and starts nothing: {} / {}",
            short(&refused, 300),
            short(&st, 120)
        ),
    );
    // the host stops: the program started again goes with it
    let _ = hk.send("prog", json!({"type": "boot"})).await?;
    let again = hk.send("prog", json!({"type": "pid"})).await?;
    let pid2 = pid_of(&again).unwrap_or(0);
    c.need(
        pid2 != 0 && pid2 != pid && oslayer::pid_alive(pid2),
        format!(
            "booted again, the program answers from a new process: {}",
            short(&again, 200)
        ),
    );
    drop(fx);
    let mut host = Arc::try_unwrap(hk).map_err(|_| "the host is still shared")?;
    host.stop().await?;
    let gone = pollv(
        "the program's process to go with the host",
        10.0,
        || async { Ok((!oslayer::pid_alive(pid2)).then_some(())) },
    )
    .await?;
    c.need(
        gone.is_some(),
        format!("a host stop leaves no program process (pid {pid2})"),
    );
    // the same tree booted again: the program is a new job of its exec agent and answers
    drop(host);
    let mut host = HostKernel::boot(spec, work).await?;
    let back = host.send("prog", json!({"type": "pid"})).await?;
    let st = host.send("prog_exec", json!({"type": "status"})).await?;
    let jobs = st["jobs"].as_array().cloned().unwrap_or_default();
    let pid3 = pid_of(&back).unwrap_or(0);
    c.need(
        pid3 != 0 && pid3 != pid2 && jobs.len() == 1 && jobs[0]["status"] == "running",
        format!(
            "after a host restart the program runs again as one job: {} / {}",
            short(&back, 200),
            short(&st, 200)
        ),
    );
    host.stop().await?;
    Ok(())
}
