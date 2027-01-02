//! harness/agentic_advanced — the agentic_advanced probes (inquiry, self_complete, multisubai
//! solve and build) on a SCRIPTED model. NO MODEL.
//!
//! Why whole product: the shared probe code runs on the packaged host against one scripted model, so each probe's scorer is proven on a running kernel.
//!
//! A local OpenAI-compatible server ([`fantastic_e2e::mocks::Mock`]) is the model of every AI
//! chat of the run (each chat completes through its own `vllm_backend` provider pointing at
//! it); ONE responder dispatches on the request body — which agent is asking (the text of its
//! first message), what it was last told, how many passes it has made. The shared code of the
//! probes (`fantastic_e2e::agentic::*`) then runs exactly as it runs against a real model:
//!
//!   1. inquiry — a model that asks the person with its own `inquiry` and writes the answer it
//!      gets back in its chat passes BOTH arms; one that writes the answer it could not know,
//!      without asking, fails on the chat's own open questions;
//!   2. self_complete — a model that writes the file and ends with no call passes; one that writes
//!      the file and then reads a new file every pass is cut at the pass cap and fails `stopped
//!      by itself`;
//!   3. multisubai solve — three scripted solvers ask their oracles and their peers, one
//!      broadcasts a candidate, two agree, the code is written: PASS; the same with a wrong
//!      code fails on `the code is right`;
//!   4. multisubai build — a scripted creator fills the three shells, kicks them off in ONE
//!      batch with replies discarded, the writer sends `CONCLUDED`, the creator reads, says
//!      VALIDATED, deletes the six agents and ends with no call: PASS; a creator that wakes and
//!      only says `done` fails on `woken → validated → fleet deleted → done`;
//!   5. long_task — a scripted builder does all steps of the order, with replies at once and
//!      with checks that answer late and out of order, and no request goes out before a reply to
//!      its newest calls is in: PASS; one that stops half-way and one that checks a part twice
//!      fail by the step's name.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::multisubai::{self, make_puzzle, Knobs, CREATOR, ORACLES, SOLVERS};
use fantastic_e2e::agentic::{inquiry, long_task, self_complete};
use fantastic_e2e::ai::backends::Backend;
use fantastic_e2e::ai::toolparse::{extract_tool_calls, send_routed, send_text};
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::kernel_fx::content_text;
use fantastic_e2e::mocks::{Mock, Opts, Provider, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "agentic_advanced", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MODEL: &str = "mock-scripted";
/// How long a scripted pass takes: a model thinks for seconds, and a script that answers at
/// wire speed makes a woken chain race its own replies.
const PACE: Duration = Duration::from_millis(300);
const SEED: u64 = 17;

fn send_call(target: &str, payload: Value) -> String {
    send_text(target, &payload)
}

/// `head` (the first payload fields) with `rest` after them.
fn joined(head: Value, rest: serde_json::Map<String, Value>) -> Value {
    let mut p = head;
    p.as_object_mut().expect("an object").extend(rest);
    p
}

async fn model(f: impl Fn(&Value) -> Option<String> + Send + Sync + 'static) -> Result<Mock> {
    let m = Mock::start_with(Provider::Vllm, MODEL, Opts { pace: PACE, ..Opts::default() }).await?;
    m.set_responder(f);
    Ok(m)
}

fn messages(body: &Value) -> Vec<(String, String)> {
    body["messages"].as_array().into_iter().flatten().map(|m| (m["role"].as_str().unwrap_or("").to_string(), content_text(&m["content"]))).collect()
}

/// How many passes the asking agent has made.
fn passes(ms: &[(String, String)]) -> usize {
    ms.iter().filter(|(r, _)| r == "assistant").count()
}

fn last_user(ms: &[(String, String)]) -> String {
    ms.iter().rev().find(|(r, _)| r == "user").map(|(_, t)| t.clone()).unwrap_or_default()
}

fn limits(max_passes: u64, no_progress: u64) -> Limits {
    Limits { idle: 60.0, max_passes, no_progress, ..Limits::default() }
}

// ── inquiry ──

/// The scripted model of E33: ask the person, record what it answers; `ask` false writes the
/// answer it could not know without asking.
fn inquirer(ask: bool) -> impl Fn(&Value) -> Option<String> + Send + Sync + 'static {
    move |body| {
        let ms = messages(body);
        let last = last_user(&ms);
        let write = |color: &str| send_call("prefs", json!({"type": "write", "path": "prefs.md", "bytes": format!("color: {color}")}));
        Some(if !ask {
            if passes(&ms) == 0 { format!("{}", write("crimson")) } else { DONE.to_string() }
        } else if last.contains("crimson") {
            format!("{}", write("crimson"))
        } else if last.contains("do your best judgement") {
            format!("{}", write("teal"))
        } else if passes(&ms) == 0 {
            // the chat asks the person with its own inquiry, sent to itself (#1260): its id is
            // the arm's, named in its system block
            let me = if body.to_string().contains("ai_judgement") { "ai_judgement" } else { "ai_explicit" };
            format!(
                "{}",
                send_call(me, json!({"type": "inquiry", "kind": "text", "text": "What is your favorite color?"}))
            )
        } else {
            DONE.to_string()
        })
    }
}

async fn inquiry_cases(env: &Env, c: &mut Checks) -> Result<()> {
    println!("\n── 1a · inquiry: asked, answered, recorded ──");
    let m = model(inquirer(true)).await?;
    let out = inquiry::play(env, &Backend::scripted(&m.url(), MODEL), &limits(40, 32)).await?;
    c.need(out == Outcome::Pass("the inquiry protocol carries BOTH answer kinds".into()), format!("1a: both arms hold when the inquiry is sent: {out:?}"));
    c.need(m.requests().iter().all(|r| matches!(r.kind, fantastic_e2e::mocks::Kind::Pass | fantastic_e2e::mocks::Kind::About)), "1a: the server saw passes only, and the question about an answer with no call");
    println!("\n── 1b · inquiry: never asked ──");
    let m = model(inquirer(false)).await?;
    let out = inquiry::play(env, &Backend::scripted(&m.url(), MODEL), &limits(40, 32)).await?;
    c.need(out == Outcome::Fail("explicit=no judgement=no".into()), format!("1b: a model that wrote the answer without asking fails on the tally: {out:?}"));
    Ok(())
}

// ── self_complete ──

fn completer(done: bool) -> impl Fn(&Value) -> Option<String> + Send + Sync + 'static {
    move |body| {
        let n = passes(&messages(body));
        let write = send_call("notes", json!({"type": "write", "path": "status.md", "bytes": "status: done"}));
        Some(match (n, done) {
            (0, true) => format!("{write}"),
            (0, false) => write,
            (_, true) => DONE.to_string(),
            (n, false) => send_call("notes", json!({"type": "read", "path": format!("f{n}.txt")})),
        })
    }
}

async fn self_complete_cases(env: &Env, c: &mut Checks) -> Result<()> {
    println!("\n── 2a · self_complete: the work, then done ──");
    let m = model(completer(true)).await?;
    let out = self_complete::play(env, &Backend::scripted(&m.url(), MODEL), &limits(12, 32)).await?;
    c.need(out == Outcome::Pass("did the work, then stopped — no nudge".into()), format!("2a: the work and an own `done`: {out:?}"));
    println!("\n── 2b · self_complete: never done ──");
    let m = model(completer(false)).await?;
    let out = self_complete::play(env, &Backend::scripted(&m.url(), MODEL), &limits(4, 0)).await?;
    c.need(out == Outcome::Fail("stored=True end=MAX_PASSES=4".into()), format!("2b: the file written, the chain cut at the cap, `stopped by itself` fails: {out:?}"));
    Ok(())
}

// ── multisubai ──

/// Which solver is asking (the kickoff names it), 0-based.
fn solver_of(ms: &[(String, String)]) -> Option<usize> {
    let first = ms.iter().find(|(r, t)| r == "user" && t.contains("one of three solvers"))?;
    SOLVERS.iter().position(|s| first.1.contains(&format!("You are `{s}`")))
}

fn text_send(to: &str, from: &str, text: &str) -> String {
    send_call(to, json!({"type": "send", "text": text, "client_id": from}))
}

/// What solver `k` does on its first pass (every later pass is `done`): ask its own oracle,
/// talk to its peers; solver 1 broadcasts the candidate and writes the code; solvers 2 and 3
/// agree; with `report`, the writer tells the creator.
fn solver_pass(k: usize, code: &str, written: &str, report: bool) -> String {
    let ask = send_call(ORACLES[k], json!({"type": "ask", "question": "clue"}));
    let body = match k {
        0 => {
            let mut s = format!(
                "{ask}\n{}\n{}\n{}",
                text_send(SOLVERS[1], SOLVERS[0], &format!("CANDIDATE {code}")),
                text_send(SOLVERS[2], SOLVERS[0], &format!("CANDIDATE {code}")),
                send_call("notes", json!({"type": "write", "path": "answer.txt", "bytes": written})),
            );
            if report {
                s.push('\n');
                s.push_str(&text_send(CREATOR, SOLVERS[0], &format!("CONCLUDED {code}")));
            }
            s
        }
        1 => format!("{ask}\n{}\n{}", text_send(SOLVERS[2], SOLVERS[1], "my ledger is read"), text_send(SOLVERS[0], SOLVERS[1], &format!("AGREE {code}"))),
        _ => format!("{ask}\n{}", text_send(SOLVERS[0], SOLVERS[2], &format!("AGREE {code}"))),
    };
    format!("{body}")
}

fn swarm(code: String, written: String) -> impl Fn(&Value) -> Option<String> + Send + Sync + 'static {
    move |body| {
        let ms = messages(body);
        let k = solver_of(&ms)?;
        Some(if passes(&ms) == 0 { solver_pass(k, &code, &written, false) } else { DONE.to_string() })
    }
}

fn knobs() -> Knobs {
    Knobs { unattended: 90.0, tick: 1.0, settle: 2.0, poll: 1.0, quiet_end: 8.0, ctx: 65_536, builder_ctx: None, seed: SEED }
}

async fn solve_cases(env: &Env, c: &mut Checks) -> Result<()> {
    let code = make_puzzle(SEED).code;
    println!("\n── 3a · multisubai solve: the right code ──");
    let m = model(swarm(code.clone(), code.clone())).await?;
    let out = multisubai::play_solve(env, &Backend::scripted(&m.url(), MODEL), &knobs()).await?;
    c.need(out == Outcome::Pass(String::new()), format!("3a: three solvers, one code: {out:?}"));
    println!("\n── 3b · multisubai solve: a wrong code ──");
    let m = model(swarm(code, "000".into())).await?;
    let out = multisubai::play_solve(env, &Backend::scripted(&m.url(), MODEL), &knobs()).await?;
    c.need(out == Outcome::Fail(String::new()), format!("3b: the wrong code fails `the code is right`: {out:?}"));
    // each run's conversations outlive its kernel: every solver's own rows, a file each
    let n = kept("assistant")?;
    c.need(n == [2; SOLVERS.len()], format!("3: each solver's conversation is kept, one file per run: {n:?}"));
    Ok(())
}

/// Of each solver, how many runs so far kept a conversation with a message of `role` in it.
fn kept(role: &str) -> Result<Vec<usize>> {
    let at = std::path::PathBuf::from(std::env::var("E2E_RUN_DIR")?).join("conversations");
    let files = fantastic_e2e::oslayer::walk(&at);
    Ok(SOLVERS
        .iter()
        .map(|sid| {
            files
                .iter()
                .filter(|f| f.file_name().is_some_and(|n| n == format!("{sid}.jsonl").as_str()))
                .filter(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains(&format!("\"role\":\"{role}\""))))
                .count()
        })
        .collect())
}

// ── multisubai build ──

/// The create/update fields the creator copies from the plug's record: the provider's, and
/// the chat's (a value is the text as written, so it is sent as text).
fn copied(bk: &Backend) -> (serde_json::Map<String, Value>, serde_json::Map<String, Value>) {
    fantastic_e2e::ai::connect::split_record(&bk.record(None, &serde_json::Map::new()), &serde_json::Map::new())
}

/// The scripted creator's words after its kickoffs.
const KICKED_OFF: &str = "I built three solvers and started them.";

fn creator(bk: Backend, code: String, validate: bool) -> impl Fn(&Value) -> Option<String> + Send + Sync + 'static {
    move |body| {
        let ms = messages(body);
        // the creator's task spells out the solvers' instructions, so it is told apart first
        let creator_task = ms.iter().any(|(r, t)| r == "user" && t.contains("You are the CREATOR here"));
        if !creator_task {
            return Some(match solver_of(&ms) {
                Some(k) if passes(&ms) == 0 => solver_pass(k, &code, &code, true),
                _ => DONE.to_string(), // a solver's later pass, or the brain: one completion
            });
        }
        // A STEP GOES ONCE EVERY REPLY OF THE ONE BEFORE IS IN: a pass starts on the first of a batch's
        // replies, and a provider made under a solver whose new lines are not written yet is refused
        let said = |t: &str| ms.iter().any(|(r, x)| r == "assistant" && x.contains(t));
        let replies = |verb: &str| -> usize { ms.iter().filter(|(r, _)| r == "user").map(|(_, t)| t.matches(&format!(" · kernel {verb} · ")).count()).sum() };
        let n = match (said("update_agent"), said("create_agent"), said(KICKED_OFF)) {
            (false, ..) => 0,
            (_, false, _) if replies("update_agent") == SOLVERS.len() => 1,
            (_, true, false) if replies("create_agent") == SOLVERS.len() => 2,
            _ => 3,
        };
        // the report may come during a pass: the notice of the wake is then the last message
        let told = ms.iter().any(|(r, t)| r == "user" && t.contains("CONCLUDED") && !t.contains("You are the CREATOR here"));
        if told && !ms.iter().any(|(r, t)| r == "assistant" && t.contains("VALIDATED")) {
            if !validate {
                return Some(DONE.to_string());
            }
            let mut s = format!("VALIDATED {code}\n{}", send_call("notes", json!({"type": "read", "path": "answer.txt"})));
            for sid in SOLVERS {
                for id in [sid.to_string(), format!("{sid}_prov")] {
                    s.push('\n');
                    s.push_str(&send_call("kernel", json!({"type": "delete_agent", "id": id})));
                }
            }
            s.push_str("\nThe six are gone.");
            return Some(s);
        }
        let (prov, chat) = copied(&bk);
        Some(match n {
            0 => SOLVERS
                .iter()
                .enumerate()
                .map(|(k, sid)| {
                    let mut f = serde_json::Map::new();
                    for key in ["model", "context_window", "max_tokens"] {
                        if let Some(v) = chat.get(key) {
                            f.insert(key.into(), v.clone());
                        }
                    }
                    f.insert("memory_store_id".into(), json!("memory"));
                    f.insert("provider_id".into(), json!(format!("{sid}_prov")));
                    let mut can = serde_json::Map::new();
                    for t in [ORACLES[k], "notes", "memory"] {
                        can.insert(t.into(), json!({"call": ["*"]}));
                    }
                    can.insert("creds".into(), json!({"call": ["get"]}));
                    for peer in SOLVERS.iter().filter(|p| **p != *sid) {
                        can.insert((*peer).into(), json!({"call": ["send"]}));
                    }
                    can.insert(CREATOR.into(), json!({"call": ["send"]}));
                    f.insert("can".into(), Value::Object(can));
                    f.insert("description".into(), json!(format!("solver {} holds the ledger of {}", k + 1, ORACLES[k])));
                    send_call("kernel", joined(json!({"type": "update_agent", "id": sid}), f))
                })
                .collect::<Vec<_>>()
                .join("\n"),
            1 => SOLVERS
                .iter()
                .map(|sid| {
                    let mut f = prov.clone();
                    f.shift_remove("id");
                    f.insert("memory_store_id".into(), json!("memory"));
                    f.insert("can".into(), json!({"creds": {"call": ["get"]}}));
                    send_call("kernel", joined(json!({"type": "create_agent", "parent_id": sid, "id": format!("{sid}_prov")}), f))
                })
                .collect::<Vec<_>>()
                .join("\n"),
            2 => {
                let kicks: Vec<String> = SOLVERS
                    .iter()
                    .enumerate()
                    .map(|(k, sid)| {
                        // the instructions, verbatim: only the kickoff's own text is the script's
                        let text = multisubai::solver_instructions(k).replace('&', "and").replace('<', "(").replace('>', ")");
                        // `reply_to` is a routing field of the call, not of the payload
                        send_routed(&json!({"target_id": sid, "reply_to": null}), &json!({"type": "send", "client_id": sid, "text": text}))
                    })
                    .collect();
                format!("{}\n{KICKED_OFF}", kicks.join("\n"))
            }
            _ => DONE.to_string(),
        })
    }
}

async fn build_cases(env: &Env, c: &mut Checks) -> Result<()> {
    let code = make_puzzle(SEED).code;
    for (name, validate) in [("4a · the creator validates and cleans up", true), ("4b · the creator wakes and only says done", false)] {
        println!("\n── {name} ──");
        let m = Mock::start_with(Provider::Vllm, MODEL, Opts { pace: PACE, ..Opts::default() }).await?;
        let bk = Backend::scripted(&m.url(), MODEL);
        m.set_responder(creator(Backend::scripted(&m.url(), MODEL), code.clone(), validate));
        let out = multisubai::play_build(env, &bk, &knobs(), &limits(40, 0)).await?;
        if validate {
            c.need(out == Outcome::Pass(String::new()), format!("4a: built, kicked off, woken, validated, fleet deleted, done: {out:?}"));
        } else {
            c.need(out == Outcome::Fail(String::new()), format!("4b: a creator that never validates fails the wake check: {out:?}"));
        }
    }
    // 4a's fleet is deleted before its kernel stops, 4b's is not: both are kept. A deleted one's
    // file ends at the last read before its delete, which may come before its first answer is read
    let n = kept("user")?;
    c.need(n == [4; SOLVERS.len()], format!("4: a deleted solver's conversation is kept too: {n:?}"));
    Ok(())
}

// ── long_task ──

/// How a scripted builder strays.
#[derive(Clone, Copy, PartialEq)]
enum Stray {
    No,
    /// It ends its work after the third part.
    Quits,
    /// It checks the first part twice.
    Twice,
}

/// What the workshop gave for `part`: `kind` is `T` (a ticket) or `M` (a mark).
fn given(told: &str, kind: &str, part: &str) -> Option<String> {
    let at = told.find(&format!("{kind}-{part}-"))?;
    Some(told[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect())
}

/// The scripted builder: it reads all it was told and asks for every step that can be done now
/// and was not asked for; with nothing to ask for it answers without a call.
fn builder(stray: Stray) -> impl Fn(&Value) -> Option<String> + Send + Sync + 'static {
    move |body| {
        let ms = messages(body);
        let of = |role: &str| ms.iter().filter(|(r, _)| r == role).map(|(_, t)| t.as_str()).collect::<Vec<_>>();
        let told = of("user").join("\n");
        let asked: Vec<Value> = of("assistant").iter().flat_map(|t| extract_tool_calls(t)).map(|c| c.arguments["payload"].clone()).collect();
        let count = |verb: &str, part: &str| asked.iter().filter(|p| p["type"] == verb && (part.is_empty() || p["part"] == part)).count();
        if let Some(at) = told.find("R-") {
            return Some(format!("Shipped: {}", told[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>()));
        }
        let mut calls = Vec::new();
        let mut ticket = Some("open".to_string());
        for (i, part) in long_task::PARTS.iter().enumerate() {
            let mine = given(&told, "T", part);
            if stray == Stray::Quits && i == 3 {
                break;
            }
            if let (Some(t), 0) = (&ticket, count("fit", part)) {
                calls.push(json!({"type": "fit", "part": part, "ticket": t}));
            }
            let checks = if stray == Stray::Twice && i == 0 { 2 } else { 1 };
            if mine.is_some() && count("check", part) < checks {
                calls.push(json!({"type": "check", "part": part}));
            }
            ticket = mine;
        }
        let marks: Vec<String> = long_task::PARTS.iter().filter_map(|p| given(&told, "M", p)).collect();
        if marks.len() == long_task::PARTS.len() && count("ship", "") == 0 {
            calls.push(json!({"type": "ship", "marks": marks}));
        }
        if calls.is_empty() {
            return Some("Nothing to ask for now.".into());
        }
        Some(calls.into_iter().map(|c| send_call("workshop", c)).collect::<Vec<_>>().join("\n"))
    }
}

async fn long_task_cases(env: &Env, c: &mut Checks) -> Result<()> {
    println!("\n── 5 · long_task: at once, late, given up, a step twice ──");
    let late = long_task::LATE.map(|s| s / 10.0);
    let run = |name, checks, stray| async move {
        let m = model(builder(stray)).await?;
        let arm = long_task::Arm { name, checks };
        long_task::play(env, &Backend::scripted(&m.url(), MODEL), arm, &limits(60, 32), Duration::from_secs(60)).await
    };
    let (quick, late, quits, twice) =
        tokio::join!(run("at_once", &[], Stray::No), run("late", &late, Stray::No), run("quits", &[], Stray::Quits), run("twice", &[], Stray::Twice));
    let (quick, late, quits, twice) = (quick?, late?, quits?, twice?);
    c.need(quick.ok(), format!("5a: every step once, told and ended: {}", quick.line()));
    c.need(late.ok(), format!("5b: the same with late checks: {}", late.line()));
    // a request over nothing but older replies is no fault (#1519: each reply is read at once); how many there were is in both lines
    c.need(!quits.ok() && quits.stopped_at.as_deref() == Some("fit belt"), format!("5c: work given up is named: {}", quits.line()));
    c.need(!twice.ok() && twice.again == ["check base"], format!("5d: a step done twice is named: {}", twice.line()));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let mut c = Checks::new();
    inquiry_cases(&env, &mut c).await?;
    self_complete_cases(&env, &mut c).await?;
    solve_cases(&env, &mut c).await?;
    build_cases(&env, &mut c).await?;
    long_task_cases(&env, &mut c).await?;
    Ok(c.outcome(&env.rt))
}
