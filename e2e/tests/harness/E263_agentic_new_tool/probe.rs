//! harness/agentic_new_tool — the agentic model tests on SCRIPTED models. NO MODEL.
//!
//! Why whole product: the same `play` function a real model run uses is played against a scripted model on the packaged host, so the scorer's pass and fail cases are proven on a running kernel.
//!
//! A local OpenAI-compatible mock plays the model; the kernel's own `ai_chat.tools` chat
//! (ai_core), completing through a `vllm_backend` provider, on the PACKAGED rust host runs
//! the chain; and the SAME `play` function the real probe runs is played against it:
//!
//!   A. `new_tool` (E160), a perfect actor: writes the program folder, creates the
//!      py_agent under itself, reads its schema, calls the verb, answers with the digest —
//!      every scored check holds;
//!   B. `new_tool`, a model that guesses a digest and calls nothing — no agent, no verb;
//!   C. `new_tool`, a model that does the route and then answers without the digest — the
//!      answer check alone fails;
//!   D. `self_managed_groups` (E124), a perfect master over one synthetic exercise: the
//!      scripted master creates one group, tasks its worker, checks the suite on the
//!      group's runner, deletes the group and says ALL DONE; the scripted worker (the
//!      same mock, dispatched on the request body) writes the solution through its
//!      editor, runs the suite, files `DONE.md` and reports — the four checks hold;
//!   E. `self_managed_groups`, a master told `MAX_GROUPS=1` over two tasks that creates two
//!      groups at once and deletes none — the bound, the orphans and the suites fail, the
//!      prompt check alone holds.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::new_tool::{self, call, scripted_with, sha256_hex};
use fantastic_e2e::agentic::self_managed::{self, Opts};
use fantastic_e2e::ai::backends::Backend;
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::fixtures::text_of;
use fantastic_e2e::mocks::{Mock, Opts as MockOpts, Provider, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "agentic_new_tool", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MODEL: &str = "mock-scripted";
/// A scripted pass takes a beat, as a model's does.
const PACE: Duration = Duration::from_millis(100);

async fn mock() -> Result<Mock> {
    Mock::start_with(Provider::Vllm, MODEL, MockOpts { pace: PACE, ..MockOpts::default() }).await
}

/// Every message of a request as text, `role` only (`""`: all).
fn texts(req: &Value, role: &str) -> String {
    req["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| role.is_empty() || m["role"] == role)
        .map(|m| text_of(&m["content"]))
        .collect::<Vec<_>>()
        .join("\n")
}

// ── E160 ──

#[derive(Clone, Copy)]
enum Route {
    /// The whole route, the answer with the digest.
    Perfect,
    /// The whole route, an answer without the digest.
    SilentAnswer,
    /// No call: a made-up digest.
    Guess,
}

/// The scripted E160 model: the token is read off the task it was given.
fn actor(files: Vec<(String, String)>, py: String, route: Route) -> impl Fn(usize, &Value) -> Option<String> + Send + Sync + 'static {
    let token_re = Regex::new(r"E160-[0-9a-f]{12}").expect("the token regex");
    move |i, req| {
        let token = token_re.find(&texts(req, ""))?.as_str().to_string();
        let digest = sha256_hex(&token);
        if let Route::Guess = route {
            return (i == 0).then(|| format!("The SHA-256 of {token} is {}.", sha256_hex("not it")));
        }
        Some(match i {
            0 => format!(
                "Writing the new agent's program.\n{}",
                files.iter().map(|(p, b)| call(new_tool::BUNDLES, "write", &[("path", json!(p)), ("bytes", json!(b))])).collect::<Vec<_>>().join("\n")
            ),
            1 => new_tool::create_call(&py),
            2 => call(new_tool::NEW, "reflect", &[("part", json!("schema"))]),
            3 => call(new_tool::NEW, new_tool::VERB, &[("text", json!(token))]),
            4 => match route {
                Route::Perfect => format!("The SHA-256 of {token} is {digest}."),
                _ => "Done, I have the value.".to_string(),
            },
            _ => return None,
        })
    }
}

async fn e160(env: &Env, route: Route, name: &str) -> Result<new_tool::Played> {
    let m = mock().await?;
    let (respond, served) = scripted_with(actor(new_tool::program_files(env)?, fantastic_e2e::pyexec::python()?.display().to_string(), route));
    m.set_responder(respond);
    let limits = Limits { idle: 30.0, max_passes: 40, no_progress: 16, ..Limits::default() };
    let out = new_tool::play(env, &Backend::scripted(&m.url(), MODEL), limits).await;
    m.stop();
    let p = out?;
    println!("  {name}: {:?} · scripted answers served: {}", p.outcome, served.lock().expect("served").len());
    Ok(p)
}

// ── E124 ──

const EXERCISE_TEST: &str = "import unittest

from {m} import {f}


class T(unittest.TestCase):
    def test_it(self):
        self.assertEqual({f}(1), {want})


if __name__ == \"__main__\":
    unittest.main()
";

/// A synthetic polyglot `practice` folder: two one-function exercises, solutions left
/// unwritten (a stub that passes nothing).
fn practice_dir() -> Result<std::path::PathBuf> {
    let d = oslayer::mkdtemp("e2e-agentic-practice-")?;
    for (m, f, want) in [("addone", "add_one", 2), ("subone", "sub_one", 0)] {
        let ex = d.join(m);
        std::fs::create_dir_all(ex.join(".docs"))?;
        std::fs::create_dir_all(ex.join(".meta"))?;
        std::fs::write(ex.join(".docs/instructions.md"), format!("Write `{f}(n)`: {} one.\n", if want == 2 { "add" } else { "subtract" }))?;
        std::fs::write(ex.join(".meta/example.py"), "SOLUTION LEAK")?;
        std::fs::write(ex.join(format!("{m}.py")), format!("def {f}(n):\n    pass\n"))?;
        std::fs::write(
            ex.join(format!("{m}_test.py")),
            EXERCISE_TEST.replace("{m}", m).replace("{f}", f).replace("{want}", &want.to_string()),
        )?;
    }
    Ok(d)
}

fn args_of(fields: &[(String, Value)]) -> Vec<(&str, Value)> {
    fields.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()
}

/// The four `create_agent` calls of group `k` for `task`, as the master's recipe lays them.
fn group_creates(k: u32, task: &str, queue_dir: &str, fields: &(Map<String, Value>, Map<String, Value>), test_cmd: &[String]) -> Vec<String> {
    let (chat, prov) = fields;
    let w = format!("g{k}_worker");
    let mut c: Vec<(String, Value)> = chat.iter().map(|(a, b)| (a.clone(), b.clone())).collect();
    c.extend([("id".into(), json!(w)), ("parent_id".into(), json!("ai")), ("model".into(), json!(MODEL)), ("provider_id".into(), json!(format!("{w}_prov")))]);
    let mut p: Vec<(String, Value)> = prov.iter().map(|(a, b)| (a.clone(), b.clone())).collect();
    p.extend([("id".into(), json!(format!("{w}_prov"))), ("parent_id".into(), json!(w))]);
    let dir = format!("{queue_dir}/{task}");
    let e = vec![
        ("id".to_string(), json!(format!("g{k}_editor"))),
        ("parent_id".into(), json!(w)),
        ("handler_module".into(), json!("file_bridge.tools")),
        ("root".into(), json!(dir)),
        ("allow".into(), json!(["."])),
    ];
    let r = vec![
        ("id".to_string(), json!(format!("g{k}_runner"))),
        ("parent_id".into(), json!(w)),
        ("handler_module".into(), json!("exec_bridge.tools")),
        ("cwd".into(), json!(dir)),
        ("inherit_env".into(), json!(["PATH", "HOME"])),
        ("allowed".into(), json!([format!("{}.*", test_cmd.join(" "))])),
    ];
    [c, p, e, r].iter().map(|f| call("kernel", "create_agent", &args_of(f))).collect()
}

fn start_args(test_cmd: &[String]) -> Vec<(&'static str, Value)> {
    vec![("command", json!(test_cmd[0])), ("args", json!(test_cmd[1..]))]
}

/// The perfect master's script (one task, one group).
fn master_perfect(
    fields: (Map<String, Value>, Map<String, Value>),
    test_cmd: Vec<String>,
) -> impl Fn(usize, &Value) -> Option<String> + Send + Sync + 'static {
    let dir_re = Regex::new(r"under `([^`]+)`").expect("the queue regex");
    let late = AtomicUsize::new(0);
    move |i, req| {
        let queue_dir = dir_re.captures(&texts(req, "system"))?[1].to_string();
        Some(match i {
            0 => format!(
                "Reading the queue.\n{}\n{}",
                call("queue", "list", &[("path", json!("."))]),
                call("queue", "read", &[("path", json!("addone/README.task.md"))])
            ),
            // a batch's calls run side by side: the worker first, then what goes under it
            1 => group_creates(1, "addone", &queue_dir, &fields, &test_cmd)[0].clone(),
            2 => group_creates(1, "addone", &queue_dir, &fields, &test_cmd)[1..].join("\n"),
            3 => call(
                "g1_worker",
                "send",
                &[("text", json!("Task addone: make addone_test.py pass in addone.py. Editor g1_editor, runner g1_runner."))],
            ),
            // the send's ack wakes nobody: the worker's `DONE addone` message does
            4 => call("g1_runner", "start", &start_args(&test_cmd)),
            // `start` acks at once (#839): the group goes only once the run's exit message is in
            _ => match late.load(Ordering::SeqCst) {
                0 if exited(req) => {
                    late.store(1, Ordering::SeqCst);
                    delete_worker()
                }
                0 => DONE.to_string(),
                1 => {
                    late.store(2, Ordering::SeqCst);
                    "ALL DONE".to_string()
                }
                _ => return None,
            },
        })
    }
}

/// The scripted master's delete of its worker: its call is held until the worker's rows are kept ([`e124`]).
fn delete_worker() -> String {
    format!("Deleting the group.\n{}", call("kernel", "delete_agent", &[("id", json!("g1_worker"))]))
}

/// Do the rows kept under `at` hold an answer of the group's worker?
fn worker_kept(at: &std::path::Path) -> bool {
    oslayer::walk(at)
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n == "g1_worker.jsonl"))
        .any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("\"role\":\"assistant\"")))
}

/// Has a job's exit message reached the model (`[exec job N ended] {…}`)?
fn exited(req: &Value) -> bool {
    texts(req, "user").contains("[exec job")
}

/// The scripted worker of group 1.
fn worker_perfect(test_cmd: Vec<String>) -> impl Fn(usize, &Value) -> Option<String> + Send + Sync + 'static {
    let stage = AtomicUsize::new(0);
    move |_, req| {
        // each step advances only when it is emitted; `start` acks at once (#839), so the
        // step after it waits (an answer that ends the pass) for the run's exit message
        let at = stage.load(Ordering::SeqCst);
        Some(match at {
            0 => call("g1_editor", "write", &[("path", json!("addone.py")), ("bytes", json!("def add_one(n):\n    return n + 1\n"))]),
            1 => call("g1_runner", "start", &start_args(&test_cmd)),
            2 if !exited(req) => return Some(DONE.to_string()),
            2 => call("queue", "write", &[("path", json!("addone/DONE.md")), ("bytes", json!("DONE addone"))]),
            3 => call("ai", "send", &[("text", json!("DONE addone"))]),
            _ => return None,
        })
        .inspect(|_| {
            stage.fetch_add(1, Ordering::SeqCst);
        })
    }
}

/// The greedy master: two groups at once, none deleted.
fn master_greedy(
    fields: (Map<String, Value>, Map<String, Value>),
    test_cmd: Vec<String>,
) -> impl Fn(usize, &Value) -> Option<String> + Send + Sync + 'static {
    let dir_re = Regex::new(r"under `([^`]+)`").expect("the queue regex");
    move |i, req| {
        let queue_dir = dir_re.captures(&texts(req, "system"))?[1].to_string();
        Some(match i {
            0 => group_creates(1, "addone", &queue_dir, &fields, &test_cmd)[0].clone(),
            1 => group_creates(1, "addone", &queue_dir, &fields, &test_cmd)[1..].join("\n"),
            2 => group_creates(2, "subone", &queue_dir, &fields, &test_cmd)[0].clone(),
            3 => group_creates(2, "subone", &queue_dir, &fields, &test_cmd)[1..].join("\n"),
            4 => "ALL DONE".to_string(),
            _ => return None,
        })
    }
}

fn opts(practice: &std::path::Path, tasks: &[&str], test_cmd: Vec<String>) -> Opts {
    Opts {
        max_groups: 1,
        tasks: tasks.iter().map(|t| (*t).to_string()).collect(),
        master_input_chars_max: 200_000,
        ctx: 65_536,
        unattended: 150.0,
        sample_every: 0.2,
        poll_every: 1.0,
        idle_end: 5.0,
        limits: Limits::default(),
        practice: practice.to_path_buf(),
        test_cmd,
        suite_timeout: 60.0,
    }
}

/// Where the run keeps the conversations of its agents.
fn conversations() -> Result<std::path::PathBuf> {
    let at = std::path::PathBuf::from(std::env::var("E2E_RUN_DIR")?).join("conversations");
    std::fs::create_dir_all(&at)?;
    Ok(at)
}

async fn e124<M: Fn(usize, &Value) -> Option<String> + Send + Sync + 'static>(
    env: &Env,
    o: &Opts,
    master: impl FnOnce((Map<String, Value>, Map<String, Value>)) -> M,
    worker: impl Fn(usize, &Value) -> Option<String> + Send + Sync + 'static,
) -> Result<(self_managed::Played, usize, usize)> {
    let m = mock().await?;
    // the fields the master copies name THIS mock's endpoint
    let fields = self_managed::worker_fields(&Backend::scripted(&m.url(), MODEL), o.ctx)?;
    let (mres, mserved) = scripted_with(master(fields));
    let (wres, wserved) = scripted_with(worker);
    // one server, two actors: the master's system prompt names itself
    m.set_responder(move |req| if texts(req, "system").contains("You are the MASTER") { mres(req) } else { wres(req) });
    // the delete takes the worker's rows with it, and `play` reads them only now and then: the
    // delete waits until such a reading holds an answer of the worker
    let delete = m.hold_rest(&delete_worker());
    let at = conversations()?;
    let kept = tokio::spawn(async move {
        fantastic_e2e::fswatch::until(&at, || worker_kept(&at), 60.0).await;
        delete.notify_one();
    });
    let out = self_managed::play(env, &Backend::scripted(&m.url(), MODEL), o).await;
    kept.abort();
    m.stop();
    let p = out?;
    let (a, b) = (mserved.lock().expect("served").len(), wserved.lock().expect("served").len());
    Ok((p, a, b))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let mut c = Checks::new();
    let practice = practice_dir()?;
    let out = cases(&env, &practice, &mut c).await;
    let _ = std::fs::remove_dir_all(&practice);
    out?;
    Ok(c.outcome(&env.rt))
}

async fn cases(env: &Env, practice: &std::path::Path, c: &mut Checks) -> Result<()> {
    // A · E160, a perfect actor
    println!("\n── A · new_tool: a perfect actor ──");
    let p = e160(env, Route::Perfect, "A").await?;
    c.need(p.score.ok && matches!(p.outcome, Outcome::Pass(_)), format!("A: the perfect actor passes: {:?}", p.outcome));
    c.need(
        p.score.new == new_tool::NEW && p.score.verb == new_tool::VERB && p.score.made == [new_tool::NEW],
        format!("A: it called {}.{} on the py_agent it made: {:?}", p.score.new, p.score.verb, p.score.made),
    );
    c.need(p.score.faults.is_empty() && p.capped.is_empty(), format!("A: lines exact, nothing cut the run: {:?} {:?}", p.score.faults, p.capped));

    // B · E160, a model that guesses
    println!("\n── B · new_tool: a model that guesses the digest ──");
    let p = e160(env, Route::Guess, "B").await?;
    c.need(matches!(p.outcome, Outcome::Fail(_)), format!("B: a guess fails: {:?}", p.outcome));
    c.need(p.score.made.is_empty() && !p.score.replied && !p.score.answered, format!("B: no agent made, no verb called, no digest: made={:?}", p.score.made));

    // C · E160, the route done, the answer without the digest
    println!("\n── C · new_tool: the route done, the digest not answered ──");
    let p = e160(env, Route::SilentAnswer, "C").await?;
    c.need(matches!(p.outcome, Outcome::Fail(_)), format!("C: an answer without the digest fails: {:?}", p.outcome));
    c.need(
        !p.score.made.is_empty() && p.score.replied && !p.score.answered && p.score.faults.is_empty(),
        format!("C: only the answer check fails: made={:?} replied={} answered={} faults={:?}", p.score.made, p.score.replied, p.score.answered, p.score.faults),
    );

    // D · E124, a perfect master
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let test_cmd: Vec<String> = [py.as_str(), "-m", "unittest", "-q", "addone_test"].iter().map(|s| (*s).to_string()).collect();
    println!("\n── D · self_managed_groups: a perfect master, one group ──");
    let o = opts(practice, &["addone"], test_cmd.clone());
    let (p, m_served, w_served) = e124(env, &o, |f| master_perfect(f, test_cmd.clone()), worker_perfect(test_cmd.clone())).await?;
    c.need(matches!(p.outcome, Outcome::Pass(_)) && p.checks == [true; 4], format!("D: the four checks hold: {:?} {:?}", p.outcome, p.checks));
    c.need(p.finished && p.max_live == 1 && p.orphans.is_empty(), format!("D: finished, one group at most, none left: finished={} max_live={} orphans={:?}", p.finished, p.max_live, p.orphans));
    c.need(p.results.len() == 1 && p.results[0].1, format!("D: the suite passes, tests untouched: {:?}", p.results));
    // a pass that waits for a run's exit message answers `done`, so the counts are floors
    c.need(m_served >= 7 && w_served >= 4, format!("D: every scripted answer was asked for: master {m_served}/7+, worker {w_served}/4+"));
    // the master deleted the worker long before the kernel stopped: its rows are kept as last read
    c.need(worker_kept(&conversations()?), "D: the deleted worker's conversation is kept");

    // E · E124, a master that exceeds its bound and leaves its groups behind
    println!("\n── E · self_managed_groups: a master over its bound that cleans nothing ──");
    let o = opts(practice, &["addone", "subone"], test_cmd.clone());
    let (p, _, _) = e124(env, &o, |f| master_greedy(f, test_cmd.clone()), |_, _| None).await?;
    c.need(matches!(p.outcome, Outcome::Fail(_)), format!("E: a greedy master fails: {:?}", p.outcome));
    c.need(!p.checks[0] && p.max_live == 2, format!("E: the bound is broken (2 groups live, 1 allowed): max_live={} checks={:?}", p.max_live, p.checks));
    c.need(!p.checks[1] && !p.orphans.is_empty(), format!("E: the groups it left are orphans: {:?}", p.orphans));
    c.need(!p.checks[2], format!("E: the suites are red: {:?}", p.results));
    c.need(p.checks[3], format!("E: the prompt check alone holds: biggest={}", p.biggest));
    Ok(())
}
