//! THE EXERCISM GYM — the emergent coder's PASS-RATE over real broken repos.
//!
//! Not an e2e test (those prove each organ once); a BENCHMARK. Runs the whole coder loop —
//! the E43 trio (a file bridge, a file bridge `editor` and an exec bridge runner) driven by
//! the live model — over Aider's polyglot-benchmark, 225 Exercism exercises across SIX
//! languages, each a born-failing mini-repo with its OWN test suite as the objective oracle.
//! Scored by rerunning that suite + a never-touched check on the test files. Zero kernel
//! code. It is heavy, paid and resumable by log; it is NOT in the launcher's groups.
//!
//!     fantastic-e2e gym --lang python --limit 5     # cheap smoke
//!     fantastic-e2e gym --lang go --only leap
//!     fantastic-e2e gym --lang all
//!     fantastic-e2e gym --langs python,go,rust      # a subset
//!
//! Toolchains (pytest/go/cargo/npm/cmake/gradlew) are prechecked per language and a missing
//! one SKIPS that language with a reason, never a crash. The clone at
//! `tmp/repos/polyglot-benchmark` stays pristine (per-exercise workdir, cleaned).
//! The backend is named by the environment, as for every model run (`ai::backends`).
//!
//! Every exercise is its own kernel in its own throwaway dir; `--jobs N` runs N of them at
//! once, each as a `--jobs 1` child of this binary (own process, own cwd, self-reaping).

use crate::agentic::common::{reach, Env};
use crate::agentic::groups::EXCLUDE;
use crate::agentic::multisubai::Rng;
use crate::ai::backends::backend;
use crate::ai::connect::{connect, ConnectOpts};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::proxy::Limits;
use crate::browser::dev_surface::re_escape;
use crate::coding::DONE;
use crate::host::{ensure_runtime, runtime};
use crate::{lines, pyexec, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FB: &str = "gym_fb";
const RUNNER: &str = "gym_runner";
/// Generous budget: the polyglot set is the HARD subset; a from-scratch parser/solver needs
/// many fix-rerun cycles. Overridable via the environment as usual.
const GYM_LIMITS: [(&str, &str); 3] = [("MAX_PASSES", "45"), ("IDLE", "90"), ("NO_PROGRESS", "12")];

/// One language track: how to find the stub + tests, how to run the suite.
#[derive(Debug, Clone)]
pub struct Lang {
    /// The tool that must be on PATH (or a workdir-relative script) to run at all.
    pub precheck: String,
    /// The test command, run in the workdir; exit 0 == green.
    pub test_cmd: Vec<String>,
    /// Globs for the STUB file(s) the model implements (relative to the exercise dir).
    pub stub_globs: Vec<&'static str>,
    /// Globs for the PROTECTED test file(s) — snapshot + must not change.
    pub test_globs: Vec<&'static str>,
    /// One-time setup in the workdir (e.g. npm install); empty = none.
    pub setup_cmd: Vec<&'static str>,
    /// Regexes the exec_bridge runner allows the MODEL to start (its own loop).
    pub allow: Vec<String>,
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

/// The six language tracks, in the order `--lang all` runs them.
///
/// # Errors
/// No python on the PATH (the python track runs it).
pub fn langs() -> Result<Vec<(&'static str, Lang)>> {
    let interp = pyexec::python()?.display().to_string();
    Ok(vec![
        (
            "python",
            Lang {
                precheck: interp.clone(),
                test_cmd: vec![interp.clone(), "-m".into(), "pytest".into(), "-q".into()],
                stub_globs: vec!["*.py"],
                test_globs: vec!["*_test.py"],
                setup_cmd: vec![],
                allow: vec![format!("{} -m pytest .*", re_escape(&interp))],
            },
        ),
        (
            "go",
            Lang { precheck: "go".into(), test_cmd: strs(&["go", "test", "./..."]), stub_globs: vec!["*.go"], test_globs: vec!["*_test.go"], setup_cmd: vec![], allow: strs(&["go test .*"]) },
        ),
        (
            "rust",
            Lang {
                precheck: "cargo".into(),
                test_cmd: strs(&["cargo", "test", "--", "--include-ignored"]),
                stub_globs: vec!["src/lib.rs", "src/*.rs"],
                test_globs: vec!["tests/*.rs"],
                setup_cmd: vec![],
                allow: strs(&["cargo test .*", "cargo build .*"]),
            },
        ),
        (
            "javascript",
            Lang {
                precheck: "npm".into(),
                test_cmd: strs(&["npm", "test", "--silent"]),
                stub_globs: vec!["*.js"],
                test_globs: vec!["*.spec.js"],
                setup_cmd: vec!["npm", "install", "--no-audit", "--no-fund", "--silent"],
                allow: strs(&["npm test.*", "npx jest.*", "node .*"]),
            },
        ),
        (
            "cpp",
            Lang {
                precheck: "cmake".into(),
                // build with the bundled Catch, then run the produced test binary.
                test_cmd: strs(&["bash", "-lc", "cmake -B build -DCMAKE_BUILD_TYPE=Debug . && cmake --build build && ./build/$(basename $PWD)"]),
                stub_globs: vec!["*.cpp", "*.h"],
                test_globs: vec!["*_test.cpp"],
                setup_cmd: vec![],
                allow: strs(&["bash .*", "cmake .*", r"\./build/.*", "make.*"]),
            },
        ),
        (
            "java",
            Lang {
                precheck: "./gradlew".into(), // the bundled wrapper — no system gradle needed
                test_cmd: strs(&["./gradlew", "test", "--console=plain", "-q"]),
                stub_globs: vec!["src/main/java/*.java"],
                test_globs: vec!["src/test/java/*.java"],
                setup_cmd: vec![],
                allow: strs(&[r"\./gradlew .*"]),
            },
        ),
    ])
}

fn lang_of(name: &str) -> Result<Lang> {
    langs()?
        .into_iter()
        .find(|(n, _)| *n == name)
        .map(|(_, l)| l)
        .ok_or_else(|| format!("unknown language {name:?}").into())
}

/// The benchmark clone.
#[must_use]
pub fn bench() -> PathBuf {
    crate::repo_root()
        .join("tmp")
        .join("repos")
        .join("polyglot-benchmark")
}

fn practice_dir(lang: &str) -> PathBuf {
    bench().join(lang).join("exercises").join("practice")
}

fn exercises(lang: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(practice_dir(lang))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Is the language's runner available? A workdir-relative script (`./gradlew`) is checked
/// against a sample exercise; a PATH tool with `which`.
fn toolchain_ok(lang: &str, l: &Lang) -> bool {
    if let Some(script) = l.precheck.strip_prefix("./") {
        return exercises(lang)
            .first()
            .is_some_and(|e| e.join(script).exists());
    }
    if Path::new(&l.precheck).is_absolute() {
        return Path::new(&l.precheck).is_file();
    }
    crate::oslayer::which(&l.precheck).is_some()
}

fn excluded(name: &str) -> bool {
    EXCLUDE.contains(&name)
}

/// Copy the exercise INTO the workdir, minus solution/doc/build folders.
fn copy_exercise(from: &Path, to: &Path) -> std::io::Result<()> {
    crate::oslayer::copy_tree_skipping(from, to, &EXCLUDE)
}

/// JS ships most tests `xit`-skipped (Exercism's learner convention), which makes a "pass"
/// check only the 2 active cases — a weak oracle. Enable them ALL in the WORKDIR copy (the
/// pristine clone is untouched; the never-touched check snapshots THIS enabled version).
fn enable_all_tests(lang: &str, cwd: &Path) -> Result<()> {
    if lang != "javascript" {
        return Ok(());
    }
    let (xit, xtest, skip) = (
        Regex::new(r"\bxit\s*\(")?,
        Regex::new(r"\bxtest\s*\(")?,
        Regex::new(r"\b(it|test|describe)\.skip\s*\(")?,
    );
    for spec in matches(&["*.spec.js"], cwd) {
        let t = std::fs::read_to_string(&spec)?;
        let t = xit.replace_all(&t, "it(");
        let t = xtest.replace_all(&t, "test(");
        let t = skip.replace_all(&t, "$1(");
        std::fs::write(&spec, t.as_ref())?;
    }
    Ok(())
}

fn instructions(ex: &Path) -> String {
    std::fs::read_to_string(ex.join(".docs").join("instructions.md"))
        .unwrap_or_else(|_| "(no instructions)".into())
}

/// `*` in one path segment: `name` against `pat` (`*` matches any run, anything else is literal).
fn seg_match(pat: &str, name: &str) -> bool {
    match pat.split_once('*') {
        None => pat == name,
        Some((pre, rest)) => {
            let Some(after) = name.strip_prefix(pre) else {
                return false;
            };
            if rest.contains('*') {
                return (0..=after.len())
                    .filter(|i| after.is_char_boundary(*i))
                    .any(|i| seg_match(rest, &after[i..]));
            }
            after.len() >= rest.len() && after.ends_with(rest)
        }
    }
}

/// The files under `base` matching each glob (`dir/dir/*.ext`: `*` within a segment), none
/// inside an excluded folder, in glob order then name order.
fn matches(globs: &[&str], base: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for g in globs {
        let segs: Vec<&str> = g.split('/').collect();
        let mut level = vec![base.to_path_buf()];
        for (i, seg) in segs.iter().enumerate() {
            let last = i + 1 == segs.len();
            let mut next = Vec::new();
            for d in &level {
                let mut names: Vec<(String, PathBuf)> = std::fs::read_dir(d)
                    .map(|rd| {
                        rd.flatten()
                            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                            .collect()
                    })
                    .unwrap_or_default();
                names.sort();
                for (name, p) in names {
                    if seg_match(seg, &name) && if last { p.is_file() } else { p.is_dir() } {
                        next.push(p);
                    }
                }
            }
            level = next;
        }
        for p in level {
            let rel = p.strip_prefix(base).unwrap_or(&p);
            if !rel
                .components()
                .any(|c| excluded(&c.as_os_str().to_string_lossy()))
                && !out.contains(&p)
            {
                out.push(p);
            }
        }
    }
    out
}

fn rel(p: &Path, base: &Path) -> String {
    p.strip_prefix(base)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Run the suite in `cwd`: `(green, the last output line, 80 chars)`.
async fn run_suite(l: &Lang, cwd: &Path) -> (bool, String) {
    let mut c = tokio::process::Command::new(&l.test_cmd[0]);
    c.args(&l.test_cmd[1..])
        .current_dir(cwd)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(300), c.output()).await {
        Err(_) => (false, "suite timed out (300s)".into()),
        Ok(Err(e)) => (
            false,
            format!("suite did not start: {e}")
                .chars()
                .take(80)
                .collect(),
        ),
        Ok(Ok(o)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            let last = text
                .trim()
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .chars()
                .take(80)
                .collect();
            (o.status.success(), last)
        }
    }
}

/// One exercise's verdict row.
#[derive(Debug, Clone)]
pub struct Row {
    /// The exercise.
    pub exercise: String,
    /// Its language.
    pub lang: String,
    /// Suite green AND the tests untouched.
    pub pass: bool,
    /// The suite is green.
    pub passed: bool,
    /// The protected test files are byte-for-byte what they were.
    pub untouched: bool,
    /// Seconds it took.
    pub secs: u64,
    /// The suite's last line, or why it crashed.
    pub detail: String,
}

fn limits() -> Result<Limits> {
    Limits::from_env_with(|k| {
        std::env::var(k).ok().or_else(|| {
            GYM_LIMITS
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_string())
        })
    })
}

/// The task the model is given.
fn task_of(ex: &Path, lang: &str, l: &Lang, stub: &[String], tests: &[String]) -> String {
    let start_call =
        json!({"type": "start", "command": l.test_cmd[0], "args": &l.test_cmd[1..]}).to_string();
    let q = |v: &[String]| {
        v.iter()
            .map(|s| format!("`{s}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let name = ex
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!(
        "# {name} ({lang})\n\n{}\n\nThis is a {lang} exercise. Implement the solution in {} using the editor `editor` (reflect it for its verbs — `write` the whole file or `edit` it). NEVER edit the test file(s): {}. Run the suite with the runner `{RUNNER}`: send it exactly this payload — {start_call} — it returns {{job_id}} at once; the suite runs in the background. Then POLL {{\"type\":\"status\",\"job_id\":...}} until `status` is no longer 'running' — NEVER end your run with a job still running. Read its output with {{\"type\":\"tail\",\"job_id\":...}} for failures, fix the stub, start again until the suite exits 0. When it is green, {DONE}.",
        instructions(ex),
        q(stub),
        q(tests)
    )
}

async fn one(env: &Env, ex: &Path, lang: &str) -> Result<Row> {
    let l = lang_of(lang)?;
    let t0 = Instant::now();
    let name = ex
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bk = backend(None)?;
    let rig = env
        .rig(
            &format!("gym_{lang}_{name}_"),
            reach(&[FB, RUNNER, "editor", "ai"]),
        )
        .await?;
    let work = rig.work.clone();
    let res = async {
        copy_exercise(ex, &work)?;
        enable_all_tests(lang, &work)?; // JS: unskip before we snapshot the baseline
                                        // snapshot the PROTECTED test files FROM THE WORKDIR (post-transform) — the never-touched
                                        // check compares the model's result against exactly this. Keyed by RELATIVE path.
        let protected: Vec<(String, String)> = matches(&l.test_globs, &work)
            .iter()
            .map(|p| {
                (
                    rel(p, &work),
                    String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).into_owned(),
                )
            })
            .collect();
        let stub: Vec<String> = matches(&l.stub_globs, &work)
            .iter()
            .map(|p| rel(p, &work))
            .filter(|r| !protected.iter().any(|(n, _)| n == r))
            .collect();
        let tests: Vec<String> = matches(&l.test_globs, &work)
            .iter()
            .map(|p| rel(p, &work))
            .collect();
        if let Some((prog, args)) = l.setup_cmd.split_first() {
            let mut c = tokio::process::Command::new(prog);
            c.args(args).current_dir(&work).kill_on_drop(true);
            let _ = tokio::time::timeout(Duration::from_secs(600), c.output()).await;
        }
        rig.file_agent(FB, ".", None).await?;
        rig.file_agent("editor", ".", None).await?;
        rig.exec_agent(
            RUNNER,
            &rig.cwd(),
            &l.allow,
            &lines::runs(&l.allow.iter().map(String::as_str).collect::<Vec<_>>(), ""),
            None,
        )
        .await?;
        let task = task_of(ex, lang, &l, &stub, &tests);
        let can: Map<String, Value> = [
            (FB, lines::all()),
            (RUNNER, lines::all()),
            ("editor", lines::all()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let mut conn = connect(
            &rig.k,
            &bk,
            ConnectOpts {
                can,
                limits: Some(limits()?),
                ..ConnectOpts::default()
            },
        )
        .await?;
        let driven = drive(
            &rig.k,
            &mut conn,
            &task,
            DriveOpts {
                client_id: "gym",
                via: None,
            },
        )
        .await;
        conn.close();
        driven?;
        let (passed, detail) = run_suite(&l, &work).await;
        let untouched = protected.iter().all(|(n, body)| {
            std::fs::read(work.join(n)).is_ok_and(|b| String::from_utf8_lossy(&b) == *body)
        });
        Ok::<Row, crate::Error>(Row {
            exercise: name.clone(),
            lang: lang.into(),
            pass: passed && untouched,
            passed,
            untouched,
            secs: t0.elapsed().as_secs(),
            detail,
        })
    }
    .await;
    // REAP the exercise's temp workdir — no artifact survives the run (FANTASTIC_GYM_KEEP keeps it).
    if std::env::var_os("FANTASTIC_GYM_KEEP").is_some_and(|v| !v.is_empty()) {
        println!("  [kept workdir] {}", work.display());
        let mut rig = rig;
        rig.k.close().await;
    } else {
        rig.close().await;
    }
    res
}

/// Append one verdict to the campaign log — the resumable-by-log half.
fn store_result(runtime: &str, row: &Row) -> Result<()> {
    let runs = crate::e2e_root().join("runs");
    std::fs::create_dir_all(&runs)?;
    let rec = json!({"ts": chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(), "runtime": runtime, "lang": row.lang, "exercise": row.exercise,
                     "pass": row.pass, "secs": row.secs, "detail": row.detail});
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(runs.join("gym_results.jsonl"))?;
    writeln!(f, "{rec}")?;
    Ok(())
}

/// `(lang, exercise)` pairs already verdicted for this runtime.
fn stored_verdicts(runtime: &str) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(crate::e2e_root().join("runs").join("gym_results.jsonl"))
        .unwrap_or_default();
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| r["runtime"] == runtime)
        .map(|r| {
            (
                r["lang"].as_str().unwrap_or("").to_string(),
                r["exercise"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// What the command line asked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Args {
    /// The runtime of the kernel under test.
    pub runtime: String,
    /// One language, or `all`.
    pub lang: String,
    /// A comma list of languages.
    pub langs: String,
    /// First N per language (0 = all).
    pub limit: usize,
    /// N RANDOM per language.
    pub sample: usize,
    /// The seed of `--sample` (0 = a fresh one).
    pub seed: u64,
    /// Parallel lanes.
    pub jobs: usize,
    /// A single exercise name.
    pub only: String,
    /// The EXACT work list: `lang/exercise,…`.
    pub pick: String,
    /// Skip pairs already verdicted in the campaign log.
    pub skip_stored: bool,
}

/// Parse the command line.
///
/// # Errors
/// An unknown flag, or a flag without its value.
pub fn parse(argv: &[String]) -> std::result::Result<Args, String> {
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        return Err(String::new());
    }
    let mut a = Args {
        runtime: "rust".into(),
        lang: "python".into(),
        jobs: 1,
        ..Args::default()
    };
    let mut it = argv.iter();
    while let Some(flag) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag.as_str() {
            "--runtime" => a.runtime = val("--runtime")?,
            "--lang" => a.lang = val("--lang")?,
            "--langs" => a.langs = val("--langs")?,
            "--limit" => a.limit = val("--limit")?.parse().map_err(|_| "--limit is a number")?,
            "--sample" => {
                a.sample = val("--sample")?
                    .parse()
                    .map_err(|_| "--sample is a number")?
            }
            "--seed" => a.seed = val("--seed")?.parse().map_err(|_| "--seed is a number")?,
            "--jobs" => a.jobs = val("--jobs")?.parse().map_err(|_| "--jobs is a number")?,
            "--only" => a.only = val("--only")?,
            "--pick" => a.pick = val("--pick")?,
            "--skip-stored" => a.skip_stored = true,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(a)
}

/// A seeded sample of `n` of `v` (the shared splitmix `Rng`, a Fisher-Yates shuffle; seed 0 takes the clock).
fn sample<T: Clone>(v: &[T], n: usize, seed: u64) -> Vec<T> {
    let seed = if seed == 0 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64)
    } else {
        seed
    };
    let mut rng = Rng::new(seed);
    let mut idx: Vec<usize> = (0..v.len()).collect();
    for i in (1..idx.len()).rev() {
        idx.swap(i, rng.randint(0, i as u64) as usize);
    }
    idx.truncate(n.min(v.len()));
    idx.into_iter().map(|i| v[i].clone()).collect()
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The work list: `(lang, exercise dir)`, with a line for every language skipped.
fn work_list(a: &Args, names: &[&str]) -> std::result::Result<Vec<(String, PathBuf)>, String> {
    let all = langs().map_err(|e| e.to_string())?;
    let mut picks: Vec<(String, Vec<String>)> = Vec::new();
    for pair in a.pick.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (lang, name) = pair.split_once('/').unwrap_or((pair, ""));
        if !names.contains(&lang) || name.is_empty() {
            return Err(format!("bad --pick entry {pair:?} — want lang/exercise"));
        }
        match picks.iter_mut().find(|(l, _)| l == lang) {
            Some((_, v)) => v.push(name.to_string()),
            None => picks.push((lang.to_string(), vec![name.to_string()])),
        }
    }
    let chosen: Vec<String> = if !picks.is_empty() {
        picks.iter().map(|(l, _)| l.clone()).collect()
    } else if !a.langs.is_empty() {
        a.langs
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect()
    } else if a.lang == "all" {
        names.iter().map(|s| (*s).to_string()).collect()
    } else {
        vec![a.lang.clone()]
    };
    for x in &chosen {
        if !names.contains(&x.as_str()) {
            return Err(format!("unknown language {x:?} — one of {names:?}"));
        }
    }
    println!(
        "═══ gym · runtime={} · langs={chosen:?} · jobs={}",
        a.runtime, a.jobs
    );
    let mut work = Vec::new();
    for lang in &chosen {
        let mut exs = exercises(lang);
        if exs.is_empty() {
            println!(
                "### {lang}: SKIP — no exercises at {}",
                practice_dir(lang).display()
            );
            continue;
        }
        let l = &all
            .iter()
            .find(|(n, _)| n == lang)
            .ok_or("unknown language")?
            .1;
        if !toolchain_ok(lang, l) {
            println!(
                "### {lang}: SKIP — toolchain {:?} not available ({} exercises)",
                l.precheck,
                exs.len()
            );
            continue;
        }
        if let Some((_, want)) = picks.iter().find(|(l, _)| l == lang) {
            exs.retain(|e| want.contains(&name_of(e)));
            let missing: Vec<&String> = want
                .iter()
                .filter(|w| !exs.iter().any(|e| &name_of(e) == *w))
                .collect();
            if !missing.is_empty() {
                return Err(format!(
                    "--pick names unknown {lang} exercise(s): {missing:?}"
                ));
            }
        } else if !a.only.is_empty() {
            exs.retain(|e| name_of(e) == a.only);
        } else if a.sample > 0 {
            exs = sample(&exs, a.sample, a.seed);
        } else if a.limit > 0 {
            exs.truncate(a.limit);
        }
        exs.sort_by_key(|e| name_of(e));
        work.extend(exs.into_iter().map(|e| (lang.clone(), e)));
    }
    Ok(work)
}

/// `PASS|FAIL  lang/exercise  Ns  detail` — the line a lane's parent reads back.
fn verdict_line(r: &Row) -> String {
    format!(
        "{}  {}/{}  {}s  {}",
        if r.pass { "PASS" } else { "FAIL" },
        r.lang,
        r.exercise,
        r.secs,
        r.detail
    )
}

/// A lane's output: its verdict line, or a row saying there was none.
fn parse_lane(text: &str, lang: &str, ex: &str) -> Row {
    let re = Regex::new(&format!(
        r"(PASS|FAIL)  {}/{}  (\d+)s  (.*)",
        regex::escape(lang),
        regex::escape(ex)
    ))
    .expect("a valid pattern");
    let m = re.captures(text);
    let ok = m.as_ref().is_some_and(|m| &m[1] == "PASS");
    Row {
        exercise: ex.into(),
        lang: lang.into(),
        pass: ok,
        passed: ok,
        untouched: true,
        secs: m.as_ref().and_then(|m| m[2].parse().ok()).unwrap_or(0),
        detail: m.as_ref().map_or("no verdict line".to_string(), |m| {
            m[3].chars().take(80).collect()
        }),
    }
}

async fn run(a: Args) -> Result<i32> {
    let rt = runtime(&a.runtime)?;
    let names: Vec<&str> = ["python", "go", "rust", "javascript", "cpp", "java"].to_vec();
    let mut work = match work_list(&a, &names) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{e}");
            return Ok(2);
        }
    };
    if a.skip_stored {
        let seen = stored_verdicts(&rt);
        let kept: Vec<_> = work
            .iter()
            .filter(|(l, e)| !seen.contains(&(l.clone(), name_of(e))))
            .cloned()
            .collect();
        if kept.len() != work.len() {
            println!(
                "═══ --skip-stored: {} already verdicted for runtime={rt}, skipping",
                work.len() - kept.len()
            );
        }
        work = kept;
    }
    println!("═══ {} exercises queued\n", work.len());
    let mut rows: Vec<Row> = Vec::new();
    if a.jobs <= 1 {
        // SERIAL, in this process: every exercise is its own kernel in its own throwaway dir.
        let env = Env {
            repo: crate::repo_root(),
            spec: ensure_runtime(&crate::repo_root(), &rt)?,
            rt: rt.clone(),
        };
        for (i, (lang, ex)) in work.iter().enumerate() {
            println!("─ [{}/{}] {lang}/{}", i + 1, work.len(), name_of(ex));
            let row = match one(&env, ex, lang).await {
                Ok(r) => r,
                Err(e) => Row {
                    exercise: name_of(ex),
                    lang: lang.clone(),
                    pass: false,
                    passed: false,
                    untouched: true,
                    secs: 0,
                    detail: format!("crash: {e:?}").chars().take(80).collect(),
                },
            };
            store_result(&rt, &row)?;
            println!("   {}", verdict_line(&row));
            rows.push(row);
        }
    } else {
        // PARALLEL LANES via SUBPROCESS isolation — each exercise its own process (own cwd,
        // own kernel), self-reaping its workdir.
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(a.jobs));
        let me = std::env::current_exe()?;
        let mut tasks = Vec::new();
        for (lang, ex) in work.clone() {
            let (sem, me, rt) = (sem.clone(), me.clone(), rt.clone());
            tasks.push(tokio::spawn(async move {
                let _permit = sem.acquire().await;
                let ex_name = name_of(&ex);
                let out = tokio::process::Command::new(&me)
                    .args([
                        "gym",
                        "--runtime",
                        &rt,
                        "--lang",
                        &lang,
                        "--only",
                        &ex_name,
                        "--jobs",
                        "1",
                    ])
                    .kill_on_drop(true)
                    .output()
                    .await;
                let text = out
                    .map(|o| {
                        format!(
                            "{}{}",
                            String::from_utf8_lossy(&o.stdout),
                            String::from_utf8_lossy(&o.stderr)
                        )
                    })
                    .unwrap_or_default();
                let row = parse_lane(&text, &lang, &ex_name);
                println!("   {}", verdict_line(&row));
                row
            }));
        }
        for t in tasks {
            rows.push(t.await?);
        }
    }
    println!();
    let mut by_lang: std::collections::BTreeMap<&str, Vec<&Row>> =
        std::collections::BTreeMap::new();
    for r in &rows {
        by_lang.entry(r.lang.as_str()).or_default().push(r);
    }
    for (lang, rs) in &by_lang {
        println!(
            "  {lang:12} {}/{}",
            rs.iter().filter(|r| r.pass).count(),
            rs.len()
        );
    }
    // Belt-and-suspenders sweep ONLY in the top-level orchestrator (jobs>1), AFTER every lane
    // finished: a lane (jobs==1) must NEVER sweep — it would delete sibling lanes' LIVE workdirs.
    if a.jobs > 1 {
        sweep_temp(&rt);
    }
    let langs_run = by_lang.len();
    println!(
        "\n═══ GYM RESULT · {rt} · {}/{} passed across {langs_run} language(s)",
        rows.iter().filter(|r| r.pass).count(),
        rows.len()
    );
    Ok(0)
}

fn sweep_temp(rt: &str) {
    let root = std::env::temp_dir();
    let prefix = format!("{rt}_gym_");
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(&prefix) && e.path().is_dir() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// `fantastic-e2e gym …`: the exit code.
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    let a = match parse(argv) {
        Ok(a) => a,
        Err(e) => {
            let help = e.is_empty();
            if !help {
                eprintln!("gym: {e}");
            }
            let usage = "usage: fantastic-e2e gym [--runtime rust] [--lang L|all] [--langs a,b] [--limit N] [--sample N [--seed S]] [--only NAME] [--pick lang/ex,…] [--jobs N] [--skip-stored]\ndefaults: --runtime rust, --lang python, --jobs 1; FANTASTIC_GYM_KEEP=1 keeps each workdir";
            if help {
                println!("{usage}");
                return 0;
            }
            eprintln!("{usage}");
            return 2;
        }
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("gym: no runtime: {e}");
            return 1;
        }
    };
    rt.block_on(async {
        match run(a).await {
            Ok(code) => code,
            Err(e) => {
                eprintln!("gym: {e}");
                1
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_parse_with_their_defaults() {
        let a = parse(&[]).unwrap();
        assert_eq!(
            (a.runtime.as_str(), a.lang.as_str(), a.jobs, a.limit),
            ("rust", "python", 1, 0)
        );
        let a = parse(
            &[
                "--lang",
                "go",
                "--only",
                "leap",
                "--jobs",
                "3",
                "--skip-stored",
                "--seed",
                "7",
            ]
            .map(String::from),
        )
        .unwrap();
        assert_eq!(
            (
                a.lang.as_str(),
                a.only.as_str(),
                a.jobs,
                a.skip_stored,
                a.seed
            ),
            ("go", "leap", 3, true, 7)
        );
        assert_eq!(
            parse(&["--help".into()]).unwrap_err(),
            "",
            "--help is no error text"
        );
        assert_eq!(main(&["-h".into()]), 0);
        assert!(parse(&["--limit".into()])
            .unwrap_err()
            .contains("needs a value"));
        assert!(parse(&["--limit".into(), "x".into()]).is_err());
        assert!(parse(&["--nope".into()]).unwrap_err().contains("unknown"));
    }

    #[test]
    fn a_glob_star_stays_in_its_segment() {
        assert!(
            seg_match("*.py", "leap.py")
                && seg_match("*_test.py", "leap_test.py")
                && !seg_match("*_test.py", "leap.py")
        );
        assert!(seg_match("lib.rs", "lib.rs") && !seg_match("lib.rs", "xlib.rs"));
        assert!(seg_match("*", "anything") && seg_match("a*c", "abc") && !seg_match("a*c", "ab"));
        assert!(seg_match("*.spec.js", "x.spec.js") && !seg_match("*.spec.js", "x.js"));
    }

    fn tree(files: &[&str]) -> PathBuf {
        let d = crate::oslayer::mkdtemp("e2e-unit-gym-").unwrap();
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, f).unwrap();
        }
        d
    }

    #[test]
    fn the_stub_and_the_tests_are_found_by_their_globs() {
        let d = tree(&[
            "leap.py",
            "leap_test.py",
            "src/lib.rs",
            "src/extra.rs",
            "tests/leap.rs",
            "node_modules/x/y.js",
            "build/gen.py",
        ]);
        let tests = matches(&["*_test.py"], &d);
        assert_eq!(
            tests.iter().map(|p| rel(p, &d)).collect::<Vec<_>>(),
            ["leap_test.py"]
        );
        let stubs: Vec<String> = matches(&["*.py"], &d).iter().map(|p| rel(p, &d)).collect();
        assert_eq!(
            stubs,
            ["leap.py", "leap_test.py"],
            "build/ is never matched: {stubs:?}"
        );
        let rs: Vec<String> = matches(&["src/lib.rs", "src/*.rs"], &d)
            .iter()
            .map(|p| rel(p, &d))
            .collect();
        assert_eq!(rs, ["src/lib.rs", "src/extra.rs"]);
        assert_eq!(matches(&["tests/*.rs"], &d).len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_exercise_is_copied_without_its_solution_and_docs() {
        let src = tree(&[
            "a.py",
            ".meta/example.py",
            ".docs/instructions.md",
            "sub/b.py",
            "sub/build/c.py",
            "target/x",
        ]);
        let dst = crate::oslayer::mkdtemp("e2e-unit-gym-").unwrap();
        copy_exercise(&src, &dst).unwrap();
        let got: Vec<String> = crate::oslayer::walk(&dst)
            .iter()
            .filter(|p| p.is_file())
            .map(|p| rel(p, &dst))
            .collect();
        let mut got = got;
        got.sort();
        assert_eq!(got, ["a.py", "sub/b.py"]);
        assert_eq!(instructions(&src), ".docs/instructions.md");
        assert_eq!(instructions(&dst), "(no instructions)");
        for d in [src, dst] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn every_javascript_skip_is_lifted() {
        let d = tree(&[]);
        std::fs::write(
            d.join("a.spec.js"),
            "xit('a', f); xtest ('b', f); describe.skip('c', f); it.skip(\"d\", f); xitx(1)",
        )
        .unwrap();
        enable_all_tests("javascript", &d).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("a.spec.js")).unwrap(),
            "it('a', f); test('b', f); describe('c', f); it(\"d\", f); xitx(1)"
        );
        std::fs::write(d.join("b.spec.js"), "xit(1)").unwrap();
        enable_all_tests("go", &d).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("b.spec.js")).unwrap(),
            "xit(1)",
            "only javascript is rewritten"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_task_names_the_exact_start_payload_and_the_protected_files() {
        let l = lang_of("go").unwrap();
        let t = task_of(
            Path::new("/x/leap"),
            "go",
            &l,
            &["leap.go".into()],
            &["leap_test.go".into()],
        );
        assert!(t.starts_with("# leap (go)\n\n(no instructions)\n\nThis is a go exercise. Implement the solution in `leap.go` using"), "{t}");
        assert!(t.contains(r#"exactly this payload — {"type":"start","command":"go","args":["test","./..."]} — it returns {job_id} at once"#), "{t}");
        assert!(
            t.contains("NEVER edit the test file(s): `leap_test.go`.")
                && t.ends_with(&format!("When it is green, {DONE}."))
        );
    }

    #[test]
    fn the_limits_default_to_the_gyms_and_yield_to_the_environment() {
        let l = Limits::from_env_with(|k| {
            GYM_LIMITS
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_string())
        })
        .unwrap();
        assert_eq!((l.max_passes, l.idle, l.no_progress), (45, 90.0, 12));
    }

    #[test]
    fn a_lanes_verdict_line_is_read_back() {
        let r = Row {
            exercise: "leap".into(),
            lang: "go".into(),
            pass: true,
            passed: true,
            untouched: true,
            secs: 12,
            detail: "ok  leap".into(),
        };
        let line = verdict_line(&r);
        assert_eq!(line, "PASS  go/leap  12s  ok  leap");
        let back = parse_lane(&format!("noise\n   {line}\n"), "go", "leap");
        assert_eq!(
            (back.pass, back.secs, back.detail.as_str()),
            (true, 12, "ok  leap")
        );
        let none = parse_lane("crashed", "go", "leap");
        assert_eq!(
            (none.pass, none.detail.as_str()),
            (false, "no verdict line")
        );
        assert!(!parse_lane("FAIL  go/leap  3s  x", "go", "leap").pass);
    }

    #[test]
    fn a_sample_is_a_seeded_subset() {
        let v: Vec<u32> = (0..20).collect();
        let a = sample(&v, 5, 42);
        assert_eq!(a, sample(&v, 5, 42));
        assert_eq!(a.len(), 5);
        assert_eq!(sample(&v, 99, 1).len(), 20);
        let mut sorted = a.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 5);
    }

    #[tokio::test]
    async fn a_suite_is_green_on_exit_zero_and_reports_its_last_line() {
        if !cfg!(unix) {
            return;
        }
        let d = tree(&[]);
        let l = Lang {
            precheck: "sh".into(),
            test_cmd: strs(&["sh", "-c", "echo first; echo 'all green'; exit 0"]),
            stub_globs: vec![],
            test_globs: vec![],
            setup_cmd: vec![],
            allow: vec![],
        };
        assert_eq!(run_suite(&l, &d).await, (true, "all green".to_string()));
        let l = Lang {
            test_cmd: strs(&["sh", "-c", "echo 3 failed >&2; exit 1"]),
            ..l
        };
        assert_eq!(run_suite(&l, &d).await, (false, "3 failed".to_string()));
        let _ = std::fs::remove_dir_all(d);
    }
}
