//! THE LAUNCHER — run the suite, N at a time, every test its own process.
//!
//! The properties of the launcher:
//!
//! * ONE VERDICT TOKEN. A probe prints `E2E-VERDICT: PASS|FAIL`; one that prints
//!   none is `no verdict` — never guessed into a pass.
//! * LANES ARE A SHARED RESOURCE, for MODEL tests only: a free test (`costs: free`)
//!   takes no lane and starts at once. `long: true` takes one of two long slots
//!   first; a browser test one of `E2E_CHROME_LANES` slots; `exclusive: true` runs
//!   after the pool, alone.
//! * EVERY RUN KEEPS ITS LOG: `e2e/runs/<stamp>/<group>.<id>.log` (`:` as `@`), a
//!   result line per test, the final table, and `SUMMARY.txt`
//!   (`state\tname\tnote`) — the forms the rig's watchers read.
//! * A RUN WITH A MODEL says what it used (#1284): before the final table, one table of the
//!   `· usage` lines its paid tests printed ([`crate::ai::usage`]).
//! * A RUN WITH A BUDGET ENDS ITSELF (#1284, `--budget`): past the tokens it gives a test or
//!   the run, or when a chat reads too little from the cache ([`crate::ai::halt`]), every lane
//!   is stopped and the test it stopped for scores `FAIL — HALTED: <the rule and its numbers>`.
//! * THE NO-PROGRESS STOP: a test whose log gets no new output for 120 s (or its
//!   `no_progress_seconds`) is stopped, its group killed 20 s later, and scored
//!   `FAIL — NO PROGRESS: <its last line>`. There is no wall-clock cap: a test that
//!   keeps writing runs as long as it needs.
//! * NOTHING A TEST STARTED OUTLIVES IT (Linux): the launcher and every lane are child
//!   subreapers, so a process a lane started stays below the lane while it runs and
//!   becomes the launcher's child when it exits, whatever group or session it moved
//!   to. When a lane ends (it exited, or was stopped or killed), every such child of
//!   the launcher is killed with everything below it; an interrupt kills them all.

use crate::ai::{halt, usage};
use crate::probe::Probe;
use crate::suite::{self, Selection, TestCase};
use crate::verdict::MARKER;
use crate::{artifacts, oslayer, Result};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// The probe registry: `(repo-relative test dir, its probe)`.
pub type Registry = [(&'static str, &'static Probe)];

/// Long tests share the model: at most two at once.
pub const LONG_LANES: usize = 2;
/// The prebuilt binaries `E2E_ARTIFACTS` hands a run, and the variable each lands in.
pub const PREBUILT_BINS: [(&str, &str); 3] = [
    ("FANTASTIC_BIN", "fantastic"),
    ("FANTASTIC_TUI_RIG", "screenshot"),
    ("FANTASTIC_EMBEDDER", "embedder"),
];

/// The command line.
#[derive(Debug, Clone, Default)]
pub struct Args {
    /// `--lanes` (default `LANES`, else 6).
    pub lanes: usize,
    /// `--group`.
    pub groups: Vec<String>,
    /// `--id`.
    pub ids: Vec<String>,
    /// `--runtime`.
    pub runtimes: Vec<String>,
    /// `--exclude-runtime`.
    pub excluded: Vec<String>,
    /// `--free`: include free tests.
    pub free: bool,
    /// `--no-model`.
    pub no_model: bool,
    /// `--shard i/n`.
    pub shard: Option<String>,
    /// `--list`.
    pub list: bool,
    /// `--order short`.
    pub short_first: bool,
    /// `--dry-run`.
    pub dry_run: bool,
    /// `--rerun-changed`: only the last run's failed tests and the new or changed ones.
    pub rerun_changed: bool,
    /// `--budget TEST/RUN`: the run ends itself past these tokens or on a low cache share.
    pub budget: Option<halt::Budget>,
}

/// The flags.
pub const USAGE: &str = "usage: fantastic-e2e [--lanes N] [--group G]… [--id ID]… [--runtime R]… \
[--exclude-runtime R]… [--free] [--no-model] [--shard i/n] [--list] [--order long|short] [--dry-run] [--rerun-changed] [--budget TEST/RUN]\n\
       fantastic-e2e probe <test dir>   (one probe, in this process: RUNTIME=… as the launcher sets it)";

/// Parse the launcher's flags.
///
/// # Errors
/// An unknown flag or a missing value.
pub fn parse_args(argv: &[String]) -> Result<Args> {
    let lanes = std::env::var("LANES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let mut a = Args {
        lanes,
        ..Args::default()
    };
    let mut it = argv.iter();
    while let Some(flag) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--lanes" => a.lanes = val()?.parse().map_err(|_| "--lanes takes a number")?,
            "--group" => a.groups.push(val()?),
            "--id" => a.ids.push(val()?),
            "--runtime" => a.runtimes.push(val()?),
            "--exclude-runtime" => a.excluded.push(val()?),
            "--free" => a.free = true,
            "--no-model" => a.no_model = true,
            "--shard" => a.shard = Some(val()?),
            "--list" => a.list = true,
            "--dry-run" => a.dry_run = true,
            "--rerun-changed" => a.rerun_changed = true,
            "--budget" => a.budget = Some(val()?.parse()?),
            "--order" => match val()?.as_str() {
                "long" => a.short_first = false,
                "short" => a.short_first = true,
                o => return Err(format!("--order long|short, got {o:?}").into()),
            },
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown flag {other:?}\n{USAGE}").into()),
        }
    }
    if a.lanes == 0 {
        return Err("--lanes must be at least 1".into());
    }
    Ok(a)
}

/// The model plug as the launcher names it in a log head.
#[derive(Debug, Clone)]
pub struct Backend {
    /// `BACKEND`, or `none` for a free-only run.
    pub name: String,
    /// `FANTASTIC_AI_MODEL`, or `-`.
    pub model: String,
}

/// The plug for this run: a free-only run with no `BACKEND` names none; any run
/// that can select a paid test must name it.
///
/// # Errors
/// A run that can select a paid test with no `BACKEND`.
pub fn backend(no_model: bool) -> Result<Backend> {
    let name = std::env::var("BACKEND").ok().filter(|b| !b.is_empty());
    match name {
        None if no_model => Ok(Backend {
            name: "none".into(),
            model: "-".into(),
        }),
        None => Err("BACKEND must be named (or run --no-model)".into()),
        Some(name) => Ok(Backend {
            name,
            model: std::env::var("FANTASTIC_AI_MODEL")
                .ok()
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "-".into()),
        }),
    }
}

/// The registry and the suite agree: every `runner: probe.rs` test dir has a
/// registered probe declaring its `test.yaml` id, and every probe's dir declares
/// `runner: probe.rs`. (The successor of the `verdict(` grep: a probe returns its
/// verdict by type, so the check left is that each probe plays the test it sits in.)
#[must_use]
pub fn check_registry(all: &[TestCase], reg: &Registry) -> Vec<String> {
    let mut out = Vec::new();
    let mut dirs = HashSet::new();
    for t in all {
        dirs.insert(t.rel.as_str());
        let stem = t.id.split(':').next().unwrap_or("");
        match reg.iter().find(|(rel, _)| *rel == t.rel) {
            None => out.push(format!(
                "{}: test.yaml declares runner: probe.rs, but no probe.rs is compiled in",
                t.rel
            )),
            Some((_, p)) if p.id != stem => {
                out.push(format!(
                    "{}: probe.rs plays id {:?}, test.yaml declares {stem:?}",
                    t.rel, p.id
                ));
            }
            Some(_) => {}
        }
    }
    for (rel, _) in reg {
        if !dirs.contains(rel) {
            out.push(format!(
                "{rel}: probe.rs, but its test.yaml does not declare runner: probe.rs"
            ));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// `kernel.yaml` still describes what the probe declares it builds.
#[must_use]
pub fn check_rosters(picked: &[TestCase], reg: &Registry) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for t in picked {
        if !seen.insert(t.rel.clone()) {
            continue;
        }
        let kf = t.dir.join("kernel.yaml");
        let Some((_, p)) = reg.iter().find(|(rel, _)| *rel == t.rel) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&kf) else {
            continue;
        };
        let doc: Value = serde_yaml::from_str(&text).unwrap_or(Value::Null);
        let declared: Vec<(String, String, String)> = doc["roster"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| {
                        let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
                        (s("id"), s("handler_module"), s("parent_id"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let actual: Vec<(String, String, String)> = p
            .roster
            .iter()
            .map(|a| (a.id.into(), a.handler_module.into(), a.parent_id.into()))
            .collect();
        if declared != actual {
            out.push(format!(
                "{}/{}: kernel.yaml declares {} agents, probe.rs declares {}{}",
                t.group,
                t.id,
                declared.len(),
                actual.len(),
                if declared.len() == actual.len() {
                    " (they differ)"
                } else {
                    ""
                }
            ));
        }
    }
    out
}

/// The declared endpoints a selection needs, unset.
#[must_use]
pub fn check_endpoints(picked: &[TestCase], reg: &Registry) -> Vec<String> {
    let mut out = Vec::new();
    for t in picked.iter().filter(|t| t.muted().is_none()) {
        if let Some((_, p)) = reg.iter().find(|(rel, _)| *rel == t.rel) {
            for var in p.endpoints {
                if !std::env::var(var).is_ok_and(|v| !v.is_empty()) {
                    out.push(format!("{}/{}: needs {var}", t.group, t.id));
                }
            }
        }
    }
    out
}

/// How one test ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    /// `pass`, `fail`, `skip`, `no verdict`.
    pub state: &'static str,
    /// The verdict's note.
    pub note: String,
}

/// Read a finished log: an `E2E-SKIP:` line is a skip; else the LAST verdict line
/// decides; none is `no verdict` (`exit=<rc>`), which is not a fail.
#[must_use]
pub fn read_verdict(body: &str, rc: i32) -> Verdict {
    let skip = Regex::new(r"(?m)^E2E-SKIP:\s*(.+)$").expect("skip pattern");
    if let Some(c) = skip.captures(body) {
        return Verdict {
            state: "skip",
            note: crate::value::cut(&c[1], 120),
        };
    }
    let pat = format!(
        r"(?m)^{}\s*(PASS|FAIL)(?:\s+—\s+(.*))?$",
        regex::escape(MARKER)
    );
    let re = Regex::new(&pat).expect("verdict pattern");
    match re.captures_iter(body).last() {
        Some(c) => Verdict {
            state: if &c[1] == "PASS" { "pass" } else { "fail" },
            note: c.get(2).map(|m| m.as_str().to_string()).unwrap_or_default(),
        },
        None => Verdict {
            state: "no verdict",
            note: format!("exit={rc}"),
        },
    }
}

#[derive(Debug, Clone)]
struct Done {
    state: &'static str,
    note: String,
    took: f64,
    muted: bool,
}

struct Run {
    logdir: PathBuf,
    e2e: PathBuf,
    exe: PathBuf,
    bk: Backend,
    lanes: Semaphore,
    long: Semaphore,
    chrome: Semaphore,
    results: Mutex<BTreeMap<String, Done>>,
    running: Mutex<HashSet<u32>>,
}

impl Run {
    /// A run that starts `exe probe <test dir>` per test, with its slots: `lanes` for the
    /// model tests, of them at most [`LONG_LANES`] long ones and `chrome` browser ones.
    fn new(
        logdir: PathBuf,
        e2e: PathBuf,
        exe: PathBuf,
        bk: Backend,
        lanes: usize,
        chrome: usize,
    ) -> Self {
        Self {
            logdir,
            e2e,
            exe,
            bk,
            lanes: Semaphore::new(lanes),
            long: Semaphore::new(LONG_LANES.min(lanes)),
            chrome: Semaphore::new(chrome.min(lanes)),
            results: Mutex::new(BTreeMap::new()),
            running: Mutex::new(HashSet::new()),
        }
    }
}

fn mark(state: &str) -> &'static str {
    match state {
        "pass" => "PASS",
        "fail" => "FAIL",
        "skip" => "SKIP",
        _ => "????",
    }
}

async fn run_one(t: TestCase, run: Arc<Run>) {
    let name = t.name();
    let _long = if t.long() {
        Some(run.long.acquire().await.expect("long slots"))
    } else {
        None
    };
    let _chrome = if t.uses_chrome() && t.muted().is_none() {
        Some(run.chrome.acquire().await.expect("chrome slots"))
    } else {
        None
    };
    let log = run.logdir.join(suite::log_name(&name));
    if let Some(note) = t.mute_note() {
        let _ = std::fs::write(&log, format!("# {name} · {}\n\n{note}\n", t.title));
        println!("  SKIP  {name:<34} {:6.0}s  {note}", 0.0);
        run.results.lock().expect("results").insert(
            name,
            Done {
                state: "skip",
                note,
                took: 0.0,
                muted: true,
            },
        );
        return;
    }
    // A FREE TEST TAKES NO LANE: lanes guard the model endpoint only.
    let _lane = if t.free() {
        None
    } else {
        Some(run.lanes.acquire().await.expect("lanes"))
    };
    let began = Instant::now();
    let (state, note) = match spawn_and_wait(&t, &name, &log, &run).await {
        Ok(rc) => {
            let body =
                String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).to_string();
            let v = read_verdict(&body, rc);
            (v.state, v.note)
        }
        Err(e) => ("no verdict", format!("launch failed: {e}")),
    };
    let took = began.elapsed().as_secs_f64();
    let shown = if state == "skip" {
        crate::value::cut(&note, 80)
    } else {
        note.clone()
    };
    println!("  {}  {name:<34} {took:6.0}s  {shown}", mark(state));
    let _ = std::io::stdout().flush();
    run.results.lock().expect("results").insert(
        name,
        Done {
            state,
            note,
            took,
            muted: false,
        },
    );
}

/// The picked tests as the run takes them: the pool (every test that is not `exclusive`) and
/// the exclusive ones, each in `order`.
fn pool_and_alone(
    picked: &[TestCase],
    order: impl Fn(Vec<TestCase>) -> Vec<TestCase>,
) -> (Vec<TestCase>, Vec<TestCase>) {
    let part = |alone: bool| {
        order(
            picked
                .iter()
                .filter(|t| t.exclusive() == alone)
                .cloned()
                .collect(),
        )
    };
    (part(false), part(true))
}

/// THE SCHEDULE: the pool at once, each test waiting for the slots it takes ([`run_one`]).
/// EXCLUSIVE: a test that takes every model slot itself runs after the pool, one at a
/// time, nothing beside it.
async fn run_all(pool: Vec<TestCase>, alone: Vec<TestCase>, run: Arc<Run>) {
    futures_util::future::join_all(pool.into_iter().map(|t| run_one(t, run.clone()))).await;
    for t in alone {
        run_one(t, run.clone()).await;
    }
}

async fn spawn_and_wait(t: &TestCase, name: &str, log: &Path, run: &Run) -> Result<i32> {
    let mut fh = std::fs::File::create(log)?;
    write!(
        fh,
        "# {name} · {}\n# backend={} model={}\n\n",
        t.title, run.bk.name, run.bk.model
    )?;
    fh.flush()?;
    let mut cmd = tokio::process::Command::new(&run.exe);
    cmd.arg("probe")
        .arg(&t.rel)
        .current_dir(&run.e2e)
        .envs(t.limit_env())
        .env("E2E_RUN_DIR", &run.logdir)
        .stdin(Stdio::null())
        .stdout(fh.try_clone()?)
        .stderr(fh.try_clone()?)
        .kill_on_drop(false);
    // the spawn and the entry in `running` are one step under the lock `end_lane`
    // holds: a live lane is never a child of this process outside `running`
    let (mut child, pid) = {
        let mut running = run.running.lock().expect("running");
        let child = oslayer::lane_tokio(&mut cmd).spawn()?;
        let pid = child.id().ok_or("the probe exited at spawn")?;
        running.insert(pid);
        (child, pid)
    };
    let window = Duration::from_secs(t.no_progress_secs());
    let waited = wait_no_progress(&mut child, pid, log, window, STOP_GRACE).await;
    end_lane(run, pid);
    let (rc, stalled) = waited?;
    if let Some(last) = stalled {
        writeln!(fh, "\n{MARKER} FAIL — NO PROGRESS: {last}")?;
        fh.flush()?;
    }
    Ok(rc)
}

/// Lane `pid` has ended (reaped): drop it from `running` and kill every process it
/// left behind ([`oslayer::kill_strays`]), keeping the live lanes.
fn end_lane(run: &Run, pid: u32) {
    let mut running = run.running.lock().expect("running");
    running.remove(&pid);
    let keep: HashSet<u32> = running.iter().copied().collect();
    oslayer::kill_strays(&keep);
}

/// Between a stop and the kill of its group.
const STOP_GRACE: Duration = Duration::from_secs(20);

/// Wait for `child` (leader of group `pid`, writing `log`). It runs as long as
/// `log` keeps growing; when nothing new was written for `window` its group is
/// stopped, then killed after `grace`. Answers the exit code, and the last line
/// the log held when the test was stopped for making no progress.
async fn wait_no_progress(
    child: &mut tokio::process::Child,
    pid: u32,
    log: &Path,
    window: Duration,
    grace: Duration,
) -> Result<(i32, Option<String>)> {
    let size = || std::fs::metadata(log).map(|m| m.len()).unwrap_or(0);
    let (mut seen, mut since) = (size(), Instant::now());
    // NO EVENT: progress is bytes appearing in a file the probe writes; the poll is
    // the watch (a stalled test is the one case nothing announces)
    let mut tick = tokio::time::interval(
        (window / 4).clamp(Duration::from_millis(100), Duration::from_secs(1)),
    );
    loop {
        tokio::select! {
            st = child.wait() => return Ok((st?.code().unwrap_or(-1), None)),
            _ = tick.tick() => {
                let now = size();
                if now != seen {
                    (seen, since) = (now, Instant::now());
                } else if since.elapsed() >= window {
                    break;
                }
            }
        }
    }
    let last = last_line(log);
    oslayer::stop_group(pid);
    let st = match tokio::time::timeout(grace, child.wait()).await {
        Ok(st) => st?,
        Err(_) => {
            oslayer::kill_group(pid);
            child.wait().await?
        }
    };
    Ok((st.code().unwrap_or(-1), Some(last)))
}

/// The last non-empty line of `log`, cut short, for the note of a stopped test.
fn last_line(log: &Path) -> String {
    let body = String::from_utf8_lossy(&std::fs::read(log).unwrap_or_default()).to_string();
    let line = body
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(no output)");
    crate::value::cut(line, 160)
}

fn refuse(head: &str, lines: &[String]) -> i32 {
    println!("REFUSING TO RUN — {head}");
    for l in lines {
        println!("  · {l}");
    }
    1
}

/// A HARNESS BINARY'S ENTRY, after its own subcommands: `probe <test dir>` runs that
/// one probe in this process (what the launcher spawns per test); anything else is the launcher
/// over this process's [`crate::harness`]. `reg` is the binary's generated registry
/// ([`crate::probe_registry`]). Returns the process exit code.
#[must_use]
pub fn entry(argv: &[String], reg: &'static Registry) -> i32 {
    if argv.first().map(String::as_str) == Some("probe") {
        let Some(rel) = argv.get(1) else {
            println!("{USAGE}");
            return 2;
        };
        let rel = rel.trim_end_matches('/');
        let Some((_, probe)) = reg.iter().find(|(r, _)| *r == rel) else {
            let known: Vec<&str> = reg.iter().map(|(r, _)| *r).collect();
            println!("no probe compiled in for {rel:?}; known: {known:?}");
            return 2;
        };
        return crate::probe::main(probe, crate::harness().repo.join(rel));
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime");
    rt.block_on(main(crate::harness(), argv, reg))
}

/// The launcher over harness `h` — the ONLY harness it reads (repo, harness dir, test
/// roots, plug configs, kernel build). The probes it spawns are this binary again,
/// whose `main` sets the same harness before they read it. Returns the process exit
/// code: 0 iff no fail and no `no verdict`.
pub async fn main(h: &crate::Harness, argv: &[String], reg: &'static Registry) -> i32 {
    match launch(h, argv, reg).await {
        Ok(code) => code,
        Err(e) => {
            println!("{e}");
            1
        }
    }
}

/// What a run on the prebuilt artifacts in `dir` needs there: base's own binaries, each handed on
/// in its variable ([`PREBUILT_BINS`]), or a product's kernel.
///
/// # Errors
/// One of them is not there.
fn take_prebuilt(kernel: &artifacts::Kernel, dir: &Path) -> Result<()> {
    match kernel {
        artifacts::Kernel::Packaged => {
            for (var, bin) in PREBUILT_BINS {
                std::env::set_var(var, artifacts::prebuilt_bin(dir, Path::new(bin))?);
            }
        }
        artifacts::Kernel::Product { bin, .. } => {
            artifacts::prebuilt_bin(dir, bin)?;
        }
    }
    Ok(())
}

async fn launch(h: &crate::Harness, argv: &[String], reg: &'static Registry) -> Result<i32> {
    let a = parse_args(argv)?;
    let repo = h.repo.clone();
    let e2e = h.e2e.clone();
    let prebuilt = artifacts::prebuilt_dir();
    if let Some(dir) = &prebuilt {
        take_prebuilt(&h.kernel, dir)?;
    }
    let bk = match backend(a.no_model) {
        Ok(b) => b,
        Err(e) => return Ok(refuse("no model plug:", &[e.to_string()])),
    };
    // THE PLUG, resolved: a named `BACKEND` is a known one and its model is named, never
    // guessed. A free-only run with no `BACKEND` reaches no model and resolves none.
    let plug = if bk.name == "none" {
        None
    } else {
        match crate::ai::backends::backend_in(&bk.name, &|k| std::env::var(k).ok(), &h.backends) {
            Ok(p) => Some(p),
            Err(e) => return Ok(refuse("no model plug:", &[e.to_string()])),
        }
    };
    let all = suite::load(&repo, &h.test_roots)?;
    let bad = check_registry(&all, reg);
    if !bad.is_empty() {
        return Ok(refuse("the probe registry and the suite disagree:", &bad));
    }
    let base: Vec<TestCase> = if a.no_model {
        all.iter().filter(|t| t.free()).cloned().collect()
    } else {
        all.clone()
    };
    let sel = Selection {
        groups: a.groups.clone(),
        ids: a.ids.clone(),
        runtimes: a.runtimes.clone(),
        excluded: a.excluded.clone(),
        include_free: a.free || a.no_model,
        backend: bk.name.clone(),
    };
    let mut picked = suite::select(&base, &sel);
    std::env::set_var("E2E_EXCLUDE_RUNTIME", a.excluded.join(","));
    if let Some(s) = &a.shard {
        picked = match suite::shard(picked, s) {
            Ok(p) => p,
            Err(e) => {
                println!("REFUSING TO RUN — {e}");
                return Ok(1);
            }
        };
    }
    // `--rerun-changed`: narrow to the last run's failed tests and the new or changed ones.
    let mut last = None;
    let mut why = BTreeMap::new();
    if a.rerun_changed {
        let l = crate::rerun::last_run(&e2e.join("runs"))?;
        let changed = crate::rerun::changed_paths(&repo, &l.head)?;
        why = crate::rerun::pick(&all, &l.states, &changed);
        picked.retain(|t| why.contains_key(&t.name()));
        println!(
            "═══ rerun-changed since {} ({}): {} to run of {} selected",
            l.head,
            l.dir.display(),
            picked.len(),
            base.len()
        );
        last = Some(l);
    }
    let order = |v: Vec<TestCase>| {
        if a.short_first {
            suite::shortest_first(v)
        } else {
            suite::longest_first(v)
        }
    };
    let (pool, alone) = pool_and_alone(&picked, order);
    if a.list {
        for t in pool.iter().chain(&alone) {
            let m = t
                .mute_note()
                .map(|n| format!("  [{n}]"))
                .unwrap_or_default();
            println!("{:<18} {:<20} {:<6} {}{m}", t.group, t.id, t.costs, t.title);
        }
        return Ok(0);
    }
    for (head, lines) in [
        (
            "a test's kernel.yaml no longer matches its probe:",
            check_rosters(&picked, reg),
        ),
        (
            "a `muted:` is not '#<issue>: <one-line reason>':",
            suite::check_muted(&picked),
        ),
        (
            "these would fail for a reason that is not the substrate:",
            plug.as_ref()
                .map(crate::ai::backends::Backend::blockers)
                .unwrap_or_default(),
        ),
        (
            "a probe's declared endpoint is unset (the operator names hosts; nothing is guessed):",
            check_endpoints(&picked, reg),
        ),
    ] {
        if !lines.is_empty() {
            return Ok(refuse(head, &lines));
        }
    }
    if picked.is_empty() {
        // A SHARD THAT HOLDS NONE of a small suite is a slice with nothing in it, not
        // a mis-typed selector: the run says so and passes (CI runs every slice).
        if a.shard.is_some() {
            println!("shard selects nothing");
            return Ok(0);
        }
        if a.rerun_changed {
            println!("nothing failed, new or changed since the last run");
            return Ok(0);
        }
        println!("nothing selected");
        return Ok(1);
    }
    if a.dry_run {
        println!(
            "═══ VIRTUAL RUN · {} tests · {} lanes · {}/{}\n",
            picked.len(),
            a.lanes,
            bk.name,
            bk.model
        );
        for t in &picked {
            println!("  {}", t.name());
            println!("      fantastic-e2e probe {}", t.rel);
            let env = t.limit_env();
            if !env.is_empty() {
                let kv: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
                println!("      env: {}", kv.join(" "));
            }
            println!("      log: runs/<stamp>/{}", suite::log_name(&t.name()));
        }
        println!(
            "\n  nothing was run · {} tests would spend model passes",
            picked.len()
        );
        return Ok(0);
    }

    let logdir = e2e.join("runs").join(oslayer::stamp());
    std::fs::create_dir_all(&logdir)?;
    if let Ok(h) = crate::rerun::head(&repo) {
        std::fs::write(logdir.join("HEAD"), format!("{h}\n"))?;
    }
    println!(
        "═══ {} tests · {} lanes · {}/{}",
        picked.len(),
        a.lanes,
        bk.name,
        bk.model
    );
    println!("═══ logs: {}\n", logdir.display());
    // BUILD EACH KERNEL ONCE, HERE — not once per cell, where concurrent builds would
    // serialise on the toolchain's lock and charge that time to the tests.
    let built = stage_kernels(&h.kernel, &repo, &picked, prebuilt.as_deref()).await?
        | stage_tui(&repo, &picked).await?;
    if built {
        println!();
    }
    oslayer::become_subreaper()?;
    let chrome = std::env::var("E2E_CHROME_LANES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12usize);
    let run = Arc::new(Run::new(
        logdir.clone(),
        e2e,
        std::env::current_exe()?,
        bk,
        a.lanes,
        chrome,
    ));
    let began = Instant::now();
    let paid: Vec<String> = all
        .iter()
        .filter(|t| !t.free())
        .map(TestCase::name)
        .collect();
    let end = play(&run, pool, alone, &paid, a.budget, CLEANUP).await;
    if matches!(end, End::Interrupted) {
        return Ok(130);
    }
    let results = run.results.lock().expect("results").clone();
    let ran: BTreeMap<String, (String, String)> = results
        .iter()
        .map(|(n, r)| (n.clone(), (r.state.to_string(), r.note.clone())))
        .collect();
    let head = crate::rerun::head(&repo).unwrap_or_default();
    std::fs::write(
        logdir.join("COVERAGE.txt"),
        crate::rerun::coverage(&all, &ran, &why, last.as_ref(), &head),
    )?;
    // A rerun's SUMMARY.txt keeps the last run's state of every test it did not run, so the
    // next `--rerun-changed` still finds a line for each (else it reads them all as new).
    let carried: BTreeMap<String, (String, String)> = last
        .as_ref()
        .map(|l| {
            let names: std::collections::BTreeSet<String> =
                all.iter().map(TestCase::name).collect();
            l.states
                .iter()
                .filter(|(n, _)| names.contains(*n) && !results.contains_key(*n))
                .map(|(n, v)| (n.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(t) = usage::table(&usage_of(&paid, &logdir)) {
        println!("\n{t}");
        if matches!(end, End::Halted(..)) {
            println!("  (a stopped test's numbers are its last count, up to a minute old)");
        }
    }
    report(&results, &carried, &logdir, began.elapsed().as_secs_f64())
}

/// How a run ended.
enum End {
    /// Every test it picked was played.
    Played,
    Interrupted,
    /// It ended itself for this test, for this reason.
    Halted(String, String),
}

/// What the probes get to clean up after themselves when the run stops them.
const CLEANUP: Duration = Duration::from_secs(12);

/// Play the picked tests until all have ended, the run is interrupted or it ends itself
/// ([`over_budget`]): then every lane is stopped, killed after `cleanup`, and the test it ended
/// for is a fail that names the rule.
async fn play(
    run: &Arc<Run>,
    pool: Vec<TestCase>,
    alone: Vec<TestCase>,
    paid: &[String],
    budget: Option<halt::Budget>,
    cleanup: Duration,
) -> End {
    let began = Instant::now();
    let end = tokio::select! {
        () = run_all(pool, alone, run.clone()) => return End::Played,
        _ = tokio::signal::ctrl_c() => End::Interrupted,
        () = oslayer::stop_requested() => End::Interrupted,
        (name, why) = over_budget(budget, paid, &run.logdir) => End::Halted(name, why),
    };
    // THE LANES DIE WITH THE RUN: no probe (and no kernel it spawned) outlives it.
    let pids: Vec<u32> = run
        .running
        .lock()
        .expect("running")
        .iter()
        .copied()
        .collect();
    for p in &pids {
        oslayer::stop_group(*p);
    }
    // NO EVENT: a kernel a probe spawned in a group of its own is not the runner's
    // child, so its exit sends no notice here; the wait is the probes' own cleanup grace
    tokio::time::sleep(cleanup).await;
    for p in &pids {
        oslayer::kill_group(*p);
    }
    // what the lanes started, in groups and sessions of their own
    oslayer::kill_strays(&HashSet::new());
    let stopped = pids.len();
    if let End::Halted(name, why) = &end {
        println!("\n═══ HALTED for {name}: {why}; {stopped} lanes stopped");
        let halted = Done {
            state: "fail",
            note: format!("HALTED: {why}"),
            took: began.elapsed().as_secs_f64(),
            muted: false,
        };
        let mut results = run.results.lock().expect("results");
        results.insert(name.clone(), halted);
    } else {
        println!("\n═══ interrupted: {stopped} lanes stopped");
    }
    end
}

/// The logs the `paid` tests of this run hold so far, `(name, text)`: a test not started has none.
/// A free test's numbers are its script's, not a model's.
fn logs_of(paid: &[String], logdir: &Path) -> Vec<(String, String)> {
    let text = |name: &String| {
        let log = std::fs::read(logdir.join(suite::log_name(name))).ok()?;
        Some((name.clone(), String::from_utf8_lossy(&log).into_owned()))
    };
    paid.iter().filter_map(text).collect()
}

/// Resolves when the run must end itself: the test it ends for and why ([`halt::over`]). Never,
/// with no `budget`.
async fn over_budget(
    budget: Option<halt::Budget>,
    paid: &[String],
    logdir: &Path,
) -> (String, String) {
    let Some(budget) = budget else {
        return std::future::pending().await;
    };
    loop {
        // NO EVENT: the counts are lines the tests write into their logs
        tokio::time::sleep(HALT_EVERY).await;
        if let Some(stop) = halt::over(&logs_of(paid, logdir), budget) {
            return stop;
        }
    }
}

/// How often a run with a budget reads its logs.
const HALT_EVERY: Duration = Duration::from_secs(3);

/// What each of the `paid` tests this run started used, by name, read off its log: a test that
/// printed no `· usage` line has none.
fn usage_of(paid: &[String], logdir: &Path) -> Vec<(String, usage::Usage)> {
    let mut out: Vec<(String, usage::Usage)> = logs_of(paid, logdir)
        .into_iter()
        .filter_map(|(name, log)| Some((name, usage::of_log(&log)?)))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// BUILD EACH KERNEL ONCE, before any probe: base's packaged artifact per runtime the
/// picked tests name, or a product's one build when an unmuted picked test spawns a
/// kernel (a runtime cell) — a muted-only or kernel-less selection builds none, and neither
/// does a run whose product kernel is in `prebuilt` ([`take_prebuilt`] looked for it there).
/// Returns whether anything was built.
async fn stage_kernels(
    kernel: &artifacts::Kernel,
    repo: &Path,
    picked: &[TestCase],
    prebuilt: Option<&Path>,
) -> Result<bool> {
    let on_kernel = |t: &&TestCase| {
        t.runtime
            .as_deref()
            .is_some_and(|r| crate::host::RUNTIMES.contains(&r))
    };
    match kernel {
        artifacts::Kernel::Packaged => {
            let mut prebuilt: Vec<String> = picked
                .iter()
                .filter(on_kernel)
                .filter_map(|t| t.runtime.clone())
                .collect();
            prebuilt.sort();
            prebuilt.dedup();
            for rt in &prebuilt {
                let t0 = Instant::now();
                let r2 = repo.to_path_buf();
                let rt2 = rt.clone();
                tokio::task::spawn_blocking(move || artifacts::stage(&r2, &rt2)).await??;
                println!("═══ built {rt} in {:.1}s", t0.elapsed().as_secs_f64());
            }
            Ok(!prebuilt.is_empty())
        }
        artifacts::Kernel::Product { build, bin }
            if prebuilt.is_none()
                && picked.iter().filter(on_kernel).any(|t| t.muted().is_none()) =>
        {
            let t0 = Instant::now();
            let (r2, b2, bin2) = (repo.to_path_buf(), build.clone(), bin.clone());
            let p = tokio::task::spawn_blocking(move || artifacts::build_product(&r2, &b2, &bin2))
                .await??;
            println!(
                "═══ built {} in {:.1}s",
                p.display(),
                t0.elapsed().as_secs_f64()
            );
            Ok(true)
        }
        artifacts::Kernel::Product { .. } => Ok(false),
    }
}

/// BUILD THE SHELL ONCE, before any probe: a local run (no `E2E_ARTIFACTS`) whose picked
/// unmuted tests drive the shell builds every variant and the PTY rig here
/// ([`crate::tui::prebuild`]), so no test builds under its own clock. Returns whether
/// anything was built.
async fn stage_tui(repo: &Path, picked: &[TestCase]) -> Result<bool> {
    let on_tui = picked
        .iter()
        .any(|t| t.runtime.as_deref() == Some("tui") && t.muted().is_none());
    if !on_tui || artifacts::prebuilt_dir().is_some() {
        return Ok(false);
    }
    let t0 = Instant::now();
    let r2 = repo.to_path_buf();
    tokio::task::spawn_blocking(move || {
        crate::tui::prebuild(&r2, &crate::build_out::tui_feature_sets(&r2))
    })
    .await??;
    println!(
        "═══ built the shell variants in {:.1}s",
        t0.elapsed().as_secs_f64()
    );
    Ok(true)
}

fn report(
    results: &BTreeMap<String, Done>,
    carried: &BTreeMap<String, (String, String)>,
    logdir: &Path,
    wall: f64,
) -> Result<i32> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for r in results.values() {
        *counts.entry(r.state).or_default() += 1;
    }
    let bar = "═".repeat(72);
    println!("\n{bar}");
    for (name, r) in results {
        println!("  {:<10} {name:<34} {:6.0}s  {}", r.state, r.took, r.note);
    }
    println!("{bar}");
    let muted: Vec<(&String, &Done)> = results.iter().filter(|(_, r)| r.muted).collect();
    if !muted.is_empty() {
        println!("  MUTED ({}, counted with the skips):", muted.len());
        for (n, r) in &muted {
            println!("    {n}  {}", r.note);
        }
        println!("{bar}");
    }
    let tally: Vec<String> = counts.iter().map(|(k, v)| format!("{k}={v}")).collect();
    println!("  {}  ·  {wall:.0}s wall", tally.join(" · "));
    let mut summary: String = results
        .iter()
        .map(|(n, r)| format!("{}\t{n}\t{}\n", r.state, r.note))
        .collect();
    summary += &carried
        .iter()
        .map(|(n, (s, note))| format!("{s}\t{n}\t{note}\n"))
        .collect::<String>();
    std::fs::write(logdir.join("SUMMARY.txt"), summary)?;
    let failed =
        counts.get("fail").copied().unwrap_or(0) + counts.get("no verdict").copied().unwrap_or(0);
    Ok(i32::from(failed != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{Ctx, ProbeFuture, RosterAgent};
    use crate::verdict::Outcome;

    /// Run `script` as a probe would run: a lane, its output into a log.
    async fn spawn_script(script: &str, tag: &str) -> (tokio::process::Child, u32, PathBuf) {
        let log =
            std::env::temp_dir().join(format!("e2e-noprogress-{}-{tag}.log", std::process::id()));
        let fh = std::fs::File::create(&log).unwrap();
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", script])
            .stdout(fh.try_clone().unwrap())
            .stderr(fh)
            .kill_on_drop(true);
        let child = oslayer::lane_tokio(&mut cmd).spawn().unwrap();
        let pid = child.id().unwrap();
        (child, pid, log)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_test_that_writes_nothing_new_is_stopped_with_its_last_line() {
        let (mut child, pid, log) =
            spawn_script("echo first; echo waiting for the page; sleep 60", "stall").await;
        let began = Instant::now();
        let (rc, stalled) = wait_no_progress(
            &mut child,
            pid,
            &log,
            Duration::from_secs(1),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(stalled.as_deref(), Some("waiting for the page"));
        assert_ne!(rc, 0, "stopped, not finished");
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
        let _ = std::fs::remove_file(&log);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_test_that_keeps_writing_is_never_cut_by_the_clock() {
        // seven lines 0.5 s apart: 3.5 s in all, over the 3 s window; between two lines a
        // loaded machine may take six times as long
        let (mut child, pid, log) = spawn_script(
            "for i in 1 2 3 4 5 6 7; do echo $i; sleep 0.5; done",
            "live",
        )
        .await;
        let (rc, stalled) = wait_no_progress(
            &mut child,
            pid,
            &log,
            Duration::from_secs(3),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!((rc, stalled), (0, None));
        let _ = std::fs::remove_file(&log);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_stopped_test_that_ignores_the_stop_is_killed_after_the_grace() {
        let (mut child, pid, log) = spawn_script(
            "trap '' TERM; echo stuck; while true; do sleep 1; done",
            "kill",
        )
        .await;
        let began = Instant::now();
        let (_, stalled) = wait_no_progress(
            &mut child,
            pid,
            &log,
            Duration::from_secs(1),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(stalled.as_deref(), Some("stuck"));
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
        let _ = std::fs::remove_file(&log);
    }

    /// The scenario of [`a_stalled_lane_leaves_no_process_behind`]: it makes the process
    /// it runs in a subreaper and kills that process's children, so it runs only in a
    /// test process of its own, which that test starts.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "run by a_stalled_lane_leaves_no_process_behind, in a process of its own"]
    async fn a_stalled_lane_scenario() {
        if std::env::var("E2E_UNIT_STALLED_LANE").as_deref() != Ok("1") {
            return;
        }
        oslayer::become_subreaper().unwrap();
        // the lane starts a child in a session (and group) of its own, which starts a
        // grandchild in a session of its own: neither is in the lane's group, as a
        // `fantastic canvas` and its jobs are not in the probe's
        let (mut child, lane, log) = spawn_script(
            "setsid sh -c 'setsid sleep 300 & echo \"grandchild $!\"; wait' & echo \"child $!\"; wait",
            "strays",
        )
        .await;
        let (_, stalled) = wait_no_progress(
            &mut child,
            lane,
            &log,
            Duration::from_secs(2),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(stalled.is_some(), "the watchdog stopped the lane");
        let body = oslayer::read_lossy(&log);
        let pid_of = |tag: &str| -> u32 {
            body.lines()
                .find_map(|l| l.strip_prefix(tag).and_then(|r| r.trim().parse().ok()))
                .unwrap_or_else(|| panic!("no `{tag}` line in the lane's log:\n{body}"))
        };
        let (kid, grandkid) = (pid_of("child "), pid_of("grandchild "));
        assert!(
            crate::app::proc_stat(kid).is_some() && crate::app::proc_stat(grandkid).is_some(),
            "both outlived the stop of the lane's group"
        );
        assert!(oslayer::kill_strays(&HashSet::new()) >= 2);
        // every process is reaped: no /proc entry, not even a zombie; the lane's group is empty
        for (what, pid) in [("lane", lane), ("child", kid), ("grandchild", grandkid)] {
            assert!(
                crate::app::proc_stat(pid).is_none(),
                "the {what} {pid} is still there"
            );
        }
        // SAFETY: signal 0 to a process group probes existence only.
        let r = unsafe { libc::killpg(libc::pid_t::try_from(lane).unwrap(), 0) };
        assert!(
            r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH),
            "the lane's group still has a member"
        );
        let _ = std::fs::remove_file(&log);
        println!("STALLED-LANE-SCENARIO: OK");
    }

    /// A LANE STOPPED BY THE WATCHDOG LEAVES NO PROCESS: what it started in other groups
    /// and sessions is killed and reaped. The scenario runs in a test process of its own;
    /// this waits on that process's exit.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stalled_lane_leaves_no_process_behind() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "runner::tests::a_stalled_lane_scenario",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("E2E_UNIT_STALLED_LANE", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() && text.contains("STALLED-LANE-SCENARIO: OK"),
            "{text}"
        );
    }

    #[test]
    fn verdicts_are_read_as_the_launcher_reads_them() {
        assert_eq!(
            read_verdict("x\nE2E-VERDICT: PASS — rust: 0 failed\n", 0),
            Verdict {
                state: "pass",
                note: "rust: 0 failed".into()
            }
        );
        assert_eq!(
            read_verdict(
                "E2E-VERDICT: PASS\n\nE2E-VERDICT: FAIL — NO PROGRESS: waiting for the page\n",
                -1
            ),
            Verdict {
                state: "fail",
                note: "NO PROGRESS: waiting for the page".into()
            }
        );
        assert_eq!(read_verdict("E2E-VERDICT: PASS\n", 0).note, "");
        assert_eq!(
            read_verdict("E2E-SKIP: needs python\nE2E-VERDICT: PASS\n", 0).state,
            "skip"
        );
        assert_eq!(
            read_verdict("  E2E-VERDICT: PASS\nboom\n", 101),
            Verdict {
                state: "no verdict",
                note: "exit=101".into()
            }
        );
    }

    #[test]
    fn flags() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        let a = parse_args(&s(&[
            "--lanes",
            "999",
            "--group",
            "kernel",
            "--id",
            "E112",
            "--no-model",
            "--order",
            "short",
        ]))
        .unwrap();
        assert_eq!(
            (
                a.lanes,
                a.groups.as_slice(),
                a.ids.as_slice(),
                a.no_model,
                a.short_first
            ),
            (999, &s(&["kernel"])[..], &s(&["E112"])[..], true, true)
        );
        assert!(parse_args(&s(&["--rerun-changed"])).unwrap().rerun_changed);
        assert!(!parse_args(&s(&[])).unwrap().rerun_changed);
        assert!(parse_args(&s(&["--bogus"])).is_err());
        assert!(parse_args(&s(&["--lanes"])).is_err());
    }

    fn nothing(_: Ctx) -> ProbeFuture {
        Box::pin(async { Ok(Outcome::Pass(String::new())) })
    }

    static P_OK: Probe = Probe {
        id: "call_gate",
        endpoints: &[],
        roster: &[],
        run: nothing,
    };
    static P_WRONG: Probe = Probe {
        id: "other",
        endpoints: &["E2E_UNIT_UNSET_EP"],
        roster: &[],
        run: nothing,
    };
    static P_ROSTER: Probe = Probe {
        id: "x",
        endpoints: &[],
        roster: &[RosterAgent {
            id: "a",
            handler_module: "user_probe.tools",
            parent_id: "rest",
        }],
        run: nothing,
    };

    fn case(rel: &str, id: &str) -> TestCase {
        TestCase {
            id: id.into(),
            group: "kernel".into(),
            title: String::new(),
            dir: PathBuf::from("/nonexistent"),
            rel: rel.into(),
            costs: "free".into(),
            runtime: None,
            env: BTreeMap::new(),
            doc: serde_json::Map::new(),
        }
    }

    #[test]
    fn the_registry_and_the_suite_agree() {
        static REG: [(&str, &Probe); 2] = [
            ("e2e/tests/kernel/A", &P_OK),
            ("e2e/tests/kernel/B", &P_WRONG),
        ];
        let all = vec![
            case("e2e/tests/kernel/A", "call_gate:rust"),
            case("e2e/tests/kernel/B", "b"),
            case("e2e/tests/kernel/C", "c"),
        ];
        let bad = check_registry(&all, &REG);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad.iter().any(|b| b.contains("plays id \"other\"")));
        assert!(bad
            .iter()
            .any(|b| b.contains("kernel/C") && b.contains("no probe.rs")));
        assert_eq!(check_registry(&all[..1], &REG[..1]), Vec::<String>::new());
        let orphan = check_registry(&[], &REG[..1]);
        assert!(orphan[0].contains("does not declare runner: probe.rs"));
        assert_eq!(check_endpoints(&all[1..2], &REG).len(), 1);
        // THE NEGATIVE CONTROL of check_endpoints (#928): the same selection with the endpoint set
        // reports nothing, and a probe that declares none needs none.
        std::env::set_var("E2E_UNIT_UNSET_EP", "http://x");
        assert!(check_endpoints(&all[1..2], &REG).is_empty());
        std::env::remove_var("E2E_UNIT_UNSET_EP");
        assert!(check_endpoints(&all[..1], &REG).is_empty());
    }

    #[test]
    fn a_roster_is_checked_against_kernel_yaml() {
        let d = oslayer::mkdtemp("e2e-unit-roster-").unwrap();
        static REG: [(&str, &Probe); 1] = [("t", &P_ROSTER)];
        let mut t = case("t", "x");
        t.dir = d.clone();
        assert!(
            check_rosters(std::slice::from_ref(&t), &REG).is_empty(),
            "no kernel.yaml, nothing to check"
        );
        std::fs::write(
            d.join("kernel.yaml"),
            "roster:\n- id: a\n  handler_module: user_probe.tools\n  parent_id: rest\n",
        )
        .unwrap();
        assert!(check_rosters(std::slice::from_ref(&t), &REG).is_empty());
        std::fs::write(
            d.join("kernel.yaml"),
            "roster:\n- id: a\n  handler_module: file_bridge.tools\n  parent_id: rest\n",
        )
        .unwrap();
        assert_eq!(check_rosters(&[t], &REG).len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_rerun_summary_keeps_the_carried_states_for_the_next_rerun() {
        let d = oslayer::mkdtemp("e2e-unit-carry-").unwrap();
        let mut r = BTreeMap::new();
        r.insert(
            "g.b".to_string(),
            Done {
                state: "pass",
                note: String::new(),
                took: 1.0,
                muted: false,
            },
        );
        let mut carried = BTreeMap::new();
        carried.insert("g.a".to_string(), ("pass".to_string(), String::new()));
        report(&r, &carried, &d, 1.0).unwrap();
        let again =
            crate::rerun::parse_summary(&std::fs::read_to_string(d.join("SUMMARY.txt")).unwrap());
        assert_eq!(again.len(), 2, "the carried test keeps its line");
        assert_eq!(again["g.a"].0, "pass");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_runs_usage_is_read_off_the_logs_of_the_paid_tests_it_played() {
        let d = oslayer::mkdtemp("e2e-unit-usage-").unwrap();
        let reply = |requests: i64| serde_json::json!({"requests": requests, "input_tokens": 10, "output_tokens": 1});
        for (name, body) in [
            ("agentic.b:rust", usage::line("prov", &reply(2))),
            ("agentic.a:rust", usage::line("prov", &reply(3))),
            ("agentic.silent:rust", "E2E-VERDICT: PASS".to_string()),
            ("harness.free:rust", usage::line("prov", &reply(50))),
        ] {
            std::fs::write(d.join(suite::log_name(name)), format!("# {name}\n{body}\n")).unwrap();
        }
        // the free test is not among the paid ones, `not_played` is paid and has no log
        let paid = [
            "agentic.b:rust",
            "agentic.a:rust",
            "agentic.silent:rust",
            "agentic.not_played:rust",
        ]
        .map(String::from);
        let got = usage_of(&paid, &d);
        let short: Vec<(&str, i64)> = got.iter().map(|(n, u)| (n.as_str(), u.requests)).collect();
        assert_eq!(short, [("agentic.a:rust", 3), ("agentic.b:rust", 2)]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_summary_is_tab_separated_and_sorted() {
        let d = oslayer::mkdtemp("e2e-unit-summary-").unwrap();
        let mut r = BTreeMap::new();
        r.insert(
            "kernel.b:rust".to_string(),
            Done {
                state: "fail",
                note: "rust: 1 failed".into(),
                took: 1.0,
                muted: false,
            },
        );
        r.insert(
            "kernel.a:rust".to_string(),
            Done {
                state: "pass",
                note: "rust: 0 failed".into(),
                took: 2.0,
                muted: false,
            },
        );
        r.insert(
            "kernel.m".to_string(),
            Done {
                state: "skip",
                note: "muted #1: x".into(),
                took: 0.0,
                muted: true,
            },
        );
        assert_eq!(report(&r, &BTreeMap::new(), &d, 3.0).unwrap(), 1);
        assert_eq!(
            std::fs::read_to_string(d.join("SUMMARY.txt")).unwrap(),
            "pass\tkernel.a:rust\trust: 0 failed\nfail\tkernel.b:rust\trust: 1 failed\nskip\tkernel.m\tmuted #1: x\n"
        );
        r.remove("kernel.b:rust");
        assert_eq!(
            report(&r, &BTreeMap::new(), &d, 3.0).unwrap(),
            0,
            "a skip does not fail the run"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A run whose launcher binary does not exist: starting any test would fail loudly.
    fn run_with_no_launcher(d: &Path) -> Arc<Run> {
        Arc::new(Run {
            logdir: d.to_path_buf(),
            e2e: d.to_path_buf(),
            exe: PathBuf::from("/nonexistent/would-fail-loudly"),
            bk: Backend {
                name: "none".into(),
                model: "-".into(),
            },
            lanes: Semaphore::new(1),
            long: Semaphore::new(1),
            chrome: Semaphore::new(1),
            results: Mutex::new(BTreeMap::new()),
            running: Mutex::new(HashSet::new()),
        })
    }

    /// Runs `t` and checks the mute contract: not started, SKIP with `muted #<issue>: <reason>`,
    /// counted with the skips, the log carries the text and no verdict, the run does not fail.
    async fn assert_muted_is_skipped(t: TestCase, want: &str) {
        let d = oslayer::mkdtemp("e2e-unit-muted-").unwrap();
        let run = run_with_no_launcher(&d);
        run_one(t.clone(), run.clone()).await;
        let r = run
            .results
            .lock()
            .unwrap()
            .get(&t.name())
            .cloned()
            .expect("a result");
        assert_eq!(
            (r.state, r.note.as_str(), r.muted),
            ("skip", want, true),
            "{}",
            t.name()
        );
        let log = std::fs::read_to_string(d.join(suite::log_name(&t.name()))).unwrap();
        assert!(
            log.contains(want) && !log.contains("launch failed") && !log.contains("E2E-VERDICT"),
            "{log}"
        );
        let results = run.results.lock().unwrap().clone();
        assert_eq!(
            report(&results, &BTreeMap::new(), &d, 1.0).unwrap(),
            0,
            "a skip does not fail the run"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[tokio::test]
    async fn a_muted_test_is_not_started_and_reports_skip() {
        let mut t = case("e2e/tests/kernel/M", "m:rust");
        t.doc.insert(
            "muted".into(),
            serde_json::json!("#616: waits for the redesign"),
        );
        assert_muted_is_skipped(t, "muted #616: waits for the redesign").await;
    }

    /// The same contract on every free muted test of the real suite (none is a particular one).
    /// The floor is on the suite it reads (161 test dirs on 2026-12-11), not on the mutes, which
    /// go as tests are unmuted (#928).
    #[tokio::test]
    async fn every_muted_free_test_of_the_suite_is_skipped_with_its_note() {
        let h = crate::harness();
        let all = suite::load(&h.repo, &h.test_roots).unwrap();
        assert!(all.len() >= 150, "the suite read {} test cells, fewer than 150: a scan that reads nothing proves nothing", all.len());
        for t in all.into_iter().filter(|t| t.muted().is_some() && t.free()) {
            let want = t.mute_note().unwrap();
            assert_muted_is_skipped(t, &want).await;
        }
    }

    static P_EXT: Probe = Probe {
        id: "ext",
        endpoints: &[],
        roster: &[],
        run: nothing,
    };
    static REG_EXT: &Registry = &[("t/grp/X1_ext", &P_EXT)];
    static REG_OK: &Registry = &[("e2e/tests/kernel/A", &P_OK)];

    /// ANOTHER REPO'S HARNESS (#848): its own repo, harness dir, test roots and product
    /// kernel — discovered, registered, listed, run and logged under its own tree.
    #[tokio::test]
    async fn an_external_harness_runs_its_own_tree() {
        let repo = oslayer::mkdtemp("e2e-unit-ext-").unwrap();
        let d = repo.join("t/grp/X1_ext");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("probe.rs"), "").unwrap();
        std::fs::write(
            d.join("test.yaml"),
            "id: ext\ngroup: grp\nrunner: probe.rs\ncosts: free\nmuted: \"#848: unit\"\n",
        )
        .unwrap();
        // base's own roots find nothing here; the harness's roots find the one test
        assert!(suite::load(&repo, &crate::probe_registry::BASE_ROOTS)
            .unwrap()
            .is_empty());
        let roots = vec!["t".to_string()];
        let found = crate::probe_registry::discover(&repo, &roots);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "t/grp/X1_ext");
        assert!(
            crate::probe_registry::source(&found).contains("(\"t/grp/X1_ext\", &probe_0::PROBE),")
        );
        let build = [
            "sh",
            "-c",
            "mkdir -p out && printf '#!/bin/sh\\n' > out/k && chmod +x out/k",
        ]
        .map(String::from)
        .to_vec();
        let h = crate::Harness::product(
            repo.clone(),
            repo.join("e2e"),
            roots,
            artifacts::Kernel::Product {
                build: build.clone(),
                bin: PathBuf::from("out/k"),
            },
        );
        assert_eq!(
            h.backends,
            crate::crate_root().join("backends"),
            "base's plug configs: nothing copied"
        );
        let all = suite::load(&h.repo, &h.test_roots).unwrap();
        assert_eq!((all.len(), all[0].rel.as_str()), (1, "t/grp/X1_ext"));
        assert!(check_registry(&all, REG_EXT).is_empty());
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(main(&h, &s(&["--no-model", "--list"]), REG_EXT).await, 0);
        assert_eq!(
            main(&h, &s(&["--no-model", "--list"]), REG_OK).await,
            1,
            "a registry that is not this tree's is refused"
        );
        // a run: the muted test is skipped, nothing is built, the logs land under the harness's own dir
        assert_eq!(
            main(&h, &s(&["--no-model", "--lanes", "999"]), REG_EXT).await,
            0
        );
        assert!(
            !repo.join("out/k").exists(),
            "a muted-only run builds no kernel"
        );
        let runs: Vec<PathBuf> = std::fs::read_dir(repo.join("e2e/runs"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(runs.len(), 1);
        assert_eq!(
            std::fs::read_to_string(runs[0].join("SUMMARY.txt")).unwrap(),
            "skip\tgrp.ext\tmuted #848: unit\n"
        );
        // the product kernel: none until its one build, then the binary every probe spawns
        assert!(artifacts::product_bin(&repo, Path::new("out/k")).is_err());
        let built = artifacts::build_product(&repo, &build, Path::new("out/k")).unwrap();
        assert_eq!(built, oslayer::exe(&repo.join("out/k")));
        assert_eq!(
            artifacts::product_bin(&repo, Path::new("out/k")).unwrap(),
            built
        );
        assert!(artifacts::build_product(&repo, &[], Path::new("out/k")).is_err());
        assert!(
            artifacts::build_product(&repo, &s(&["sh", "-c", "exit 3"]), Path::new("out/k"))
                .unwrap_err()
                .to_string()
                .contains("failed")
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    /// A PRODUCT KERNEL THROUGH THE RUN (#848): the launcher's staging builds it ONCE
    /// when an unmuted picked test spawns a kernel, none for a muted-only or kernel-less
    /// selection, and every probe's kernel ([`artifacts::kernel_bin`]) is that binary.
    #[tokio::test]
    async fn a_product_kernel_is_built_once_for_its_kernel_cells() {
        let repo = oslayer::mkdtemp("e2e-unit-kern-").unwrap();
        for (id, extra) in [
            ("muted", "runtimes: [rust]\nmuted: \"#848: unit\"\n"),
            ("bare", ""),
            ("k1", "runtimes: [rust]\n"),
            ("k2", "runtimes: [rust]\n"),
        ] {
            let d = repo.join("t/grp").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("test.yaml"),
                format!("id: {id}\ngroup: grp\nrunner: probe.rs\ncosts: free\n{extra}"),
            )
            .unwrap();
        }
        let all = suite::load(&repo, &["t".to_string()]).unwrap();
        let pick = |ids: &[&str]| {
            all.iter()
                .filter(|t| ids.iter().any(|i| t.id.starts_with(i)))
                .cloned()
                .collect::<Vec<_>>()
        };
        // each build appends a line to `builds`
        let build = [
            "sh",
            "-c",
            "echo b >> builds && mkdir -p out && printf '#!/bin/sh\\n' > out/k && chmod +x out/k",
        ]
        .map(String::from)
        .to_vec();
        let kernel = artifacts::Kernel::Product {
            build,
            bin: PathBuf::from("out/k"),
        };
        let builds = || {
            std::fs::read_to_string(repo.join("builds"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        assert!(
            artifacts::kernel_bin(&kernel, &repo, "rust").is_err(),
            "no kernel before its build"
        );
        assert!(!stage_kernels(&kernel, &repo, &pick(&["muted"]), None)
            .await
            .unwrap());
        assert!(
            !stage_kernels(&kernel, &repo, &pick(&["muted", "bare"]), None)
                .await
                .unwrap(),
            "a kernel-less test needs no build"
        );
        assert_eq!(builds(), 0);
        assert!(
            stage_kernels(&kernel, &repo, &pick(&["muted", "bare", "k1", "k2"]), None)
                .await
                .unwrap()
        );
        assert_eq!(builds(), 1, "two kernel cells, one build");
        let bin = artifacts::kernel_bin(&kernel, &repo, "rust").unwrap();
        assert_eq!(bin, oslayer::exe(&repo.join("out/k")));
        assert!(bin.is_file());
        std::fs::remove_dir_all(&repo).unwrap();
    }

    /// A PREBUILT PRODUCT KERNEL (#1286): with artifacts the build command is not run, and the
    /// kernel is the file of the binary's name in their folder, also where the repo has a built
    /// one; without that file the run is refused, in the words of a packaged run.
    #[tokio::test]
    async fn a_prebuilt_product_kernel_is_taken_and_nothing_is_built() {
        let repo = oslayer::mkdtemp("e2e-unit-prebuilt-").unwrap();
        let art = repo.join("art");
        std::fs::create_dir_all(&art).unwrap();
        let bin = PathBuf::from("out/k");
        let kernel = artifacts::Kernel::Product {
            build: ["sh", "-c", "echo b >> builds"].map(String::from).to_vec(),
            bin: bin.clone(),
        };
        let mut cell = case("t/grp/k1", "k1:rust");
        cell.runtime = Some("rust".into());

        let prebuilt = oslayer::exe(&art.join("k"));
        let refusal = |bin: &Path| {
            format!(
                "REFUSING TO RUN — E2E_ARTIFACTS has no {} ({})",
                bin.display(),
                art.display()
            )
        };
        let built = oslayer::exe(&repo.join(&bin));
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::write(&built, "built").unwrap();
        let said = |r: Result<()>| r.unwrap_err().to_string();
        assert_eq!(said(take_prebuilt(&kernel, &art)), refusal(&prebuilt));
        assert_eq!(
            artifacts::product_kernel(&repo, &bin, Some(&art))
                .unwrap_err()
                .to_string(),
            refusal(&prebuilt),
            "the built one does not stand in for it"
        );
        // the packaged run: the first of its own binaries
        assert_eq!(
            said(take_prebuilt(&artifacts::Kernel::Packaged, &art)),
            refusal(&oslayer::exe(&art.join(PREBUILT_BINS[0].1)))
        );

        std::fs::write(&prebuilt, "prebuilt").unwrap();
        take_prebuilt(&kernel, &art).unwrap();
        assert!(!stage_kernels(&kernel, &repo, &[cell], Some(&art))
            .await
            .unwrap());
        assert!(!repo.join("builds").exists(), "nothing is built");
        assert_eq!(
            artifacts::product_kernel(&repo, &bin, Some(&art)).unwrap(),
            prebuilt
        );
        assert_eq!(
            artifacts::product_kernel(&repo, &bin, None).unwrap(),
            built,
            "without artifacts: the built one"
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    /// The binary sets its harness once, first; a second set (or one after a read) is refused.
    #[test]
    fn the_harness_is_set_once() {
        let h = crate::harness();
        assert_eq!(h.kernel, artifacts::Kernel::Packaged);
        assert_eq!(
            h.test_roots,
            crate::probe_registry::BASE_ROOTS.map(String::from).to_vec()
        );
        assert_eq!(
            (crate::repo_root(), crate::e2e_root()),
            (h.repo.clone(), h.e2e.clone())
        );
        assert!(crate::init(crate::Harness::base()).is_err());
    }

    // ---- the lane schedule (team #325) ----------------------------------------------------

    /// A probe for the schedule scenarios: the run starts it as `<exe> probe <test dir>`. It
    /// writes `start <the dir's name>` in the run dir's `journal`, waits for its gate (the
    /// file `go`, or `go.<name>`, in the run dir), writes `end <name>` and says its verdict:
    /// FAIL for a name that starts `fail`, none for one that starts `silent`, else PASS. One that
    /// starts `greedy` says before it waits that it used 1001 tokens.
    #[cfg(unix)]
    const GATED_PROBE: &str = r#"#!/bin/sh
n=$(basename "$2")
d="$E2E_RUN_DIR"
echo "start $n" >> "$d/journal"
case "$n" in
  greedy*) printf '  \302\267 usage p: {"requests": 9, "input_tokens": 900, "output_tokens": 101}\n' ;;
esac
until [ -e "$d/go" ] || [ -e "$d/go.$n" ]; do sleep 0.05; done
echo "end $n" >> "$d/journal"
case "$n" in
  fail*) printf '\nE2E-VERDICT: FAIL \342\200\224 said no\n' ;;
  silent*) ;;
  *) printf '\nE2E-VERDICT: PASS \342\200\224 ok\n' ;;
esac
"#;

    /// A run dir whose launcher is [`GATED_PROBE`], with `lanes` lanes.
    #[cfg(unix)]
    fn gated_run(lanes: usize) -> (PathBuf, Arc<Run>) {
        use std::os::unix::fs::PermissionsExt;
        let d = oslayer::mkdtemp("e2e-unit-sched-").unwrap();
        let exe = d.join("probe.sh");
        std::fs::write(&exe, GATED_PROBE).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bk = Backend {
            name: "none".into(),
            model: "-".into(),
        };
        let run = Run::new(d.clone(), d.clone(), exe, bk, lanes, 12);
        (d, Arc::new(run))
    }

    /// A test the gated probe plays: free, or one that takes a lane (`costs: passes`).
    #[cfg(unix)]
    fn gated(id: &str, free: bool) -> TestCase {
        let mut t = case(&format!("t/{id}"), id);
        if !free {
            t.costs = "passes".into();
        }
        t
    }

    /// The journal's lines as `(start | end, name)`, in the order they were written.
    #[cfg(unix)]
    fn journal(d: &Path) -> Vec<(String, String)> {
        oslayer::read_lossy(&d.join("journal"))
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    /// The names with a `what` line in the journal, in order.
    #[cfg(unix)]
    fn said(d: &Path, what: &str) -> Vec<String> {
        journal(d)
            .into_iter()
            .filter(|(w, _)| w == what)
            .map(|(_, n)| n)
            .collect()
    }

    /// Wait until the journal holds `n` lines of `what` (a file the probes write: no event;
    /// 60 s is a failure guard), then the names.
    #[cfg(unix)]
    async fn wait_said(d: &Path, what: &str, n: usize) -> Vec<String> {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let got = said(d, what);
            if got.len() >= n {
                return got;
            }
            assert!(
                Instant::now() < end,
                "no {n} `{what}` lines in 60 s: {:?}",
                journal(d)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// That nothing starts has no event: the started names after a window in which a test
    /// free to start would have started (a start takes a few milliseconds).
    #[cfg(unix)]
    async fn started_after_a_window(d: &Path) -> Vec<String> {
        tokio::time::sleep(Duration::from_millis(400)).await;
        said(d, "start")
    }

    #[cfg(unix)]
    fn open_gate(d: &Path, name: &str) {
        std::fs::write(d.join(name), "").unwrap();
    }

    /// The most tests of `names` that ran at one moment, by the journal.
    #[cfg(unix)]
    fn most_at_once(d: &Path, names: &[String]) -> usize {
        let (mut now, mut most) = (0usize, 0usize);
        for (what, n) in journal(d) {
            if names.contains(&n) {
                if what == "start" {
                    now += 1;
                    most = most.max(now);
                } else {
                    now -= 1;
                }
            }
        }
        most
    }

    /// The scenarios below start real lanes, and a lane's end kills every other child of the
    /// process it runs in ([`end_lane`]): each runs in a test process of its own, started by
    /// [`in_a_process_of_its_own`] with `--exact`; started any other way it does nothing.
    #[cfg(unix)]
    fn alone_in_this_process() -> bool {
        std::env::args().any(|a| a == "--exact")
    }

    #[cfg(unix)]
    fn in_a_process_of_its_own(scenario: &str) {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("runner::tests::{scenario}"),
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() && text.contains("SCHEDULE-SCENARIO: OK"),
            "{text}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "run by n_lanes_run_n_model_tests_at_once, in a process of its own"]
    async fn n_lanes_scenario() {
        if !alone_in_this_process() {
            return;
        }
        let (d, run) = gated_run(2);
        let model: Vec<String> = (1..=5).map(|i| format!("m{i}")).collect();
        let mut pool: Vec<TestCase> = model.iter().map(|m| gated(m, false)).collect();
        pool.extend([gated("f1", true), gated("f2", true)]);
        let work = tokio::spawn(run_all(pool, Vec::new(), run.clone()));
        // every gate shut: two model tests hold the two lanes; the free ones took none
        wait_said(&d, "start", 4).await;
        let started = started_after_a_window(&d).await;
        let held: Vec<&String> = started.iter().filter(|n| model.contains(n)).collect();
        assert_eq!(held.len(), 2, "two lanes, two model tests: {started:?}");
        assert!(
            started.contains(&"f1".to_string()) && started.contains(&"f2".to_string()),
            "a free test waits for no lane: {started:?}"
        );
        // one lane freed: one more model test starts, and only one
        open_gate(&d, &format!("go.{}", held[0]));
        wait_said(&d, "start", 5).await;
        let started = started_after_a_window(&d).await;
        assert_eq!(started.len(), 5, "{:?}", journal(&d));
        open_gate(&d, "go");
        work.await.unwrap();
        assert_eq!(
            said(&d, "end").len(),
            7,
            "every test ran: {:?}",
            journal(&d)
        );
        assert_eq!(most_at_once(&d, &model), 2, "{:?}", journal(&d));
        let results = run.results.lock().unwrap().clone();
        assert!(
            results.len() == 7 && results.values().all(|r| r.state == "pass"),
            "{results:?}"
        );
        assert_eq!(report(&results, &BTreeMap::new(), &d, 1.0).unwrap(), 0);
        std::fs::remove_dir_all(&d).unwrap();
        println!("SCHEDULE-SCENARIO: OK");
    }

    /// `--budget` (#1284): a test over its tokens ends the run: the lanes that play are stopped, the
    /// test that waits for one never starts, and the one over it is a fail that names the rule.
    #[cfg(unix)]
    #[test]
    fn a_test_over_its_budget_ends_the_run() {
        in_a_process_of_its_own("budget_scenario");
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "run by a_test_over_its_budget_ends_the_run, in a process of its own"]
    async fn budget_scenario() {
        if !alone_in_this_process() {
            return;
        }
        let (d, run) = gated_run(2);
        let tests: Vec<TestCase> = ["greedy", "other", "waiting"]
            .iter()
            .map(|n| gated(n, false))
            .collect();
        let paid: Vec<String> = tests.iter().map(TestCase::name).collect();
        let budget = halt::Budget {
            test: 1000,
            run: 5000,
        };
        let second = Duration::from_secs(1);
        let end = play(&run, tests, Vec::new(), &paid, Some(budget), second);
        let end = tokio::time::timeout(Duration::from_secs(60), end)
            .await
            .expect("the run ends itself");
        assert!(matches!(&end, End::Halted(n, _) if *n == paid[0]));
        let mut started = said(&d, "start");
        started.sort();
        assert_eq!(started, ["greedy", "other"]);
        assert!(said(&d, "end").is_empty(), "no lane played on");
        for p in run.running.lock().unwrap().iter() {
            let there = crate::app::proc_stat(*p);
            assert!(there.is_none(), "lane {p} outlived the run: {there:?}");
        }
        let results = run.results.lock().unwrap().clone();
        assert_eq!(results.len(), 1, "{results:?}");
        let greedy = &results[&paid[0]];
        assert_eq!(greedy.state, "fail");
        assert!(greedy.note.starts_with("HALTED: 1001 tokens"), "{greedy:?}");
        std::fs::remove_dir_all(&d).unwrap();
        println!("SCHEDULE-SCENARIO: OK");
    }

    /// `--lanes N` (team #325): N model tests run at once and no more, the next starts when a
    /// lane frees, a free test takes none, and every test runs.
    #[cfg(unix)]
    #[test]
    fn n_lanes_run_n_model_tests_at_once() {
        in_a_process_of_its_own("n_lanes_scenario");
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "run by exclusive_tests_run_after_the_pool_one_at_a_time, in a process of its own"]
    async fn exclusive_scenario() {
        if !alone_in_this_process() {
            return;
        }
        let (d, run) = gated_run(4);
        let exclusive = |id: &str| {
            let mut t = gated(id, true);
            t.doc.insert("exclusive".into(), serde_json::json!(true));
            t
        };
        let picked = [
            exclusive("x1"),
            gated("p1", true),
            exclusive("x2"),
            gated("p2", true),
        ];
        let (pool, alone) = pool_and_alone(&picked, |v| v);
        let ids = |v: &[TestCase]| v.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(
            (ids(&pool), ids(&alone)),
            (names(&["p1", "p2"]), names(&["x1", "x2"]))
        );
        let work = tokio::spawn(run_all(pool, alone, run.clone()));
        // the pool runs; no exclusive test beside it, though nothing else holds it back
        wait_said(&d, "start", 2).await;
        assert_eq!(
            sorted(started_after_a_window(&d).await),
            names(&["p1", "p2"])
        );
        // one pool test still runs: still none
        open_gate(&d, "go.p1");
        wait_said(&d, "end", 1).await;
        assert_eq!(
            sorted(started_after_a_window(&d).await),
            names(&["p1", "p2"])
        );
        // the pool is done: the first exclusive test, alone
        open_gate(&d, "go.p2");
        wait_said(&d, "start", 3).await;
        assert_eq!(started_after_a_window(&d).await[2..], names(&["x1"]));
        // it ended: the next one
        open_gate(&d, "go.x1");
        wait_said(&d, "start", 4).await;
        open_gate(&d, "go.x2");
        work.await.unwrap();
        let line = |what: &str, n: &str| {
            journal(&d)
                .iter()
                .position(|(w, x)| w == what && x == n)
                .unwrap_or_else(|| panic!("no `{what} {n}`: {:?}", journal(&d)))
        };
        assert!(
            line("end", "p1") < line("start", "x1") && line("end", "p2") < line("start", "x1"),
            "{:?}",
            journal(&d)
        );
        assert!(line("end", "x1") < line("start", "x2"), "{:?}", journal(&d));
        let all = names(&["p1", "p2", "x1", "x2"]);
        assert_eq!(most_at_once(&d, &all[2..]), 1, "{:?}", journal(&d));
        let results = run.results.lock().unwrap().clone();
        assert!(
            results.len() == 4 && results.values().all(|r| r.state == "pass"),
            "{results:?}"
        );
        std::fs::remove_dir_all(&d).unwrap();
        println!("SCHEDULE-SCENARIO: OK");
    }

    #[cfg(unix)]
    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    #[cfg(unix)]
    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_string()).collect()
    }

    /// `exclusive: true` (team #325): such a test is no part of the pool; it starts once every
    /// pool test has ended, and the next exclusive one once it has ended.
    #[cfg(unix)]
    #[test]
    fn exclusive_tests_run_after_the_pool_one_at_a_time() {
        in_a_process_of_its_own("exclusive_scenario");
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "run by a_failed_test_is_the_runs_exit_code, in a process of its own"]
    async fn exit_code_scenario() {
        if !alone_in_this_process() {
            return;
        }
        // (the tests of a run, the state of each, the run's exit code)
        let runs: [(&[&str], &[&str], i32); 3] = [
            (&["ok1", "ok2"], &["pass", "pass"], 0),
            (&["ok1", "fail1", "ok2"], &["pass", "fail", "pass"], 1),
            (&["ok1", "silent1"], &["pass", "no verdict"], 1),
        ];
        for (ids, states, code) in runs {
            let (d, run) = gated_run(2);
            open_gate(&d, "go");
            let pool: Vec<TestCase> = ids.iter().map(|i| gated(i, true)).collect();
            run_all(pool, Vec::new(), run.clone()).await;
            let results = run.results.lock().unwrap().clone();
            let got: Vec<&str> = ids
                .iter()
                .map(|i| results[&format!("kernel.{i}")].state)
                .collect();
            assert_eq!(got, states, "{results:?}");
            assert_eq!(
                report(&results, &BTreeMap::new(), &d, 1.0).unwrap(),
                code,
                "{ids:?}"
            );
            std::fs::remove_dir_all(&d).unwrap();
        }
        println!("SCHEDULE-SCENARIO: OK");
    }

    /// The exit code (team #325): 0 when every test passed; 1 when one failed or gave no
    /// verdict, and the tests beside it still ran to their own result.
    #[cfg(unix)]
    #[test]
    fn a_failed_test_is_the_runs_exit_code() {
        in_a_process_of_its_own("exit_code_scenario");
    }
}
