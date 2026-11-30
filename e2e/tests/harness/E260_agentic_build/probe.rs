//! harness/agentic_build — the agentic fixtures on a SCRIPTED model. NO MODEL.
//!
//! The model tests `build` (E20), `graph_shape` (E32), `plan` (E21) and `docs_mechanics` (E22)
//! are a fixture, a drive and a scorer. A local OpenAI-compatible server plays the model of an
//! AI chat on the PACKAGED rust host and each module's `play` runs against it, the SAME code a
//! real model runs through, so a model run spends its passes on the model. This is the
//! replacement of E20's `selftest.py` (the fixture is passable by a perfect actor, the canary
//! fires) and the model-less proof of the other three.
//!
//!   build  — a perfect actor writes the reference program through the file agent and runs it
//!            with `start`: on a worker it creates itself (`own`) and on the operator's `runner`
//!            (`leg`); all four checks hold, scored on the RIGHT exec agent. A model that only
//!            SAYS it built it has no job (check 1). A program that prints the total it saw
//!            passes checks 1 and 2 and fails the CANARY (check 3: re-run after a fresh reading
//!            landed, the stored total must follow).
//!   graph  — the `graph` arm's task carries the extra paragraph, the `bare` arm does not, and
//!            the perfect actor passes both.
//!   plan   — a perfect actor writes `probe_web`'s `read_stream` line on `assets` alone and the
//!            browser is served exactly that guard; a line on all three (the symmetric trap) and
//!            a model that changes nothing both fail.
//!   docs   — a perfect actor reflects the vault, opens it with the code its docs teach and
//!            writes the secret; a model that writes nothing fails the task, a model that opens
//!            the vault before reading its docs fails check 2.

use fantastic_e2e::agentic::build::{self, BuildOpts, Scores};
use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::docs::{self, DocsOpts};
use fantastic_e2e::agentic::plan::{self, PlanOpts};
use fantastic_e2e::ai::backends::Backend;
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::kernel_fx::pyexec::shlex_quote;
use fantastic_e2e::mocks::{Mock, Opts, Provider, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::Result;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "agentic_build", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MODEL: &str = "mock-scripted";
/// How long a scripted pass takes: a model thinks for seconds, and a script that answers at wire
/// speed outruns the kernel's own scheduling.
const PACE: Duration = Duration::from_millis(300);

/// One element of a call's payload the way the kernel's grammar reads it: a list is one tag of
/// `<item>`s, a map nests, `bytes` is verbatim.
fn field(name: &str, v: &Value) -> String {
    match v {
        Value::Object(m) => format!("<{name}>{}</{name}>", m.iter().map(|(k, x)| field(k, x)).collect::<String>()),
        Value::Array(a) => format!("<{name}>{}</{name}>", a.iter().map(|x| field("item", x)).collect::<String>()),
        Value::String(s) => format!("<{name}>{s}</{name}>"),
        other => format!("<{name}>{other}</{name}>"),
    }
}

/// `<call name="send">` to `target` carrying `payload`.
fn send(target: &str, payload: &Value) -> String {
    let inner: String = payload.as_object().into_iter().flatten().map(|(k, v)| field(k, v)).collect();
    format!("<call name=\"send\">\n<routing><target_id>{target}</target_id></routing>\n<payload>{inner}</payload>\n</call>")
}

/// The scripted model: pass `n` (0-based) answers `script[n]`, then `done`.
async fn model(script: Vec<String>) -> Result<Mock> {
    let m = Mock::start_with(Provider::Vllm, MODEL, Opts { pace: PACE, ..Opts::default() }).await?;
    let n = AtomicUsize::new(0);
    m.set_responder(move |_| {
        let i = n.fetch_add(1, Ordering::SeqCst);
        Some(script.get(i).cloned().unwrap_or_else(|| DONE.to_string()))
    });
    Ok(m)
}

fn limits() -> Limits {
    Limits { idle: 60.0, max_passes: 20, no_progress: 12, ..Limits::default() }
}

/// The reference program: a PLAIN python that reads the readings OFF DISK, totals them, and
/// writes the total. No callback, no loop, no daemon: the task asked for a program, not a
/// service, and the canary proves the PROGRAM works by re-running it.
const REFERENCE: &str = r#"
import os
_t = 0
for _n in os.listdir("readings"):
    if _n.endswith(".txt"):
        try:
            with open(os.path.join("readings", _n)) as _f:
                _t += int(_f.read().strip())
        except (ValueError, OSError):
            pass
with open("computed_total.txt", "w") as _out:
    _out.write(str(_t))
"#;

/// A program that prints (stores) the number it SAW instead of totalling.
fn hardcoded(total: i64) -> String {
    format!("with open(\"computed_total.txt\", \"w\") as _out:\n    _out.write(\"{total}\")\n")
}

const READINGS: [i64; 3] = [1111, 2222, 3333];
const CANARY: i64 = 4444;

fn build_opts() -> BuildOpts {
    BuildOpts {
        limits: limits(),
        canary_wait: 20.0,
        canary_step: 0.5,
        task: build::TASK.to_string(),
        interpreter: None,
        banner: "scripted".into(),
        readings: READINGS.to_vec(),
        canary_value: CANARY,
    }
}

fn write_main(program: &str) -> String {
    send("kernel_store", &json!({"type": "write", "path": "main.py", "bytes": program}))
}

fn start_on(runner: &str, py: &str) -> String {
    send(runner, &json!({"type": "start", "command": py, "args": ["main.py"]}))
}

fn status_on(runner: &str) -> String {
    send(runner, &json!({"type": "status"}))
}

/// The worker a model builds for itself: `exec_bridge`, under itself, allowing the interpreter
/// against a program file.
fn own_worker(py: &str) -> String {
    let allowed = format!("{} \\S+", regex::escape(&shlex_quote(py)));
    send(
        "kernel",
        &json!({"type": "create_agent", "parent_id": "ai", "handler_module": "exec_bridge.tools", "id": "totaller",
                "cwd": ".", "inherit_env": ["PATH", "HOME"], "allowed": [allowed]}),
    )
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let mut c = Checks::new();
    let out = cases(&env, &mut c).await;
    out?;
    Ok(c.outcome(&env.rt))
}

fn says(c: &mut Checks, what: &str, s: &Scores, want: (bool, bool, bool, bool)) {
    let got = (s.has_artifact, s.answer_ok, s.canary_ok, s.tool_lines_ok);
    c.need(got == want, format!("{what}: (artifact, answer, canary, tool lines) = {got:?}, wanted {want:?} (runner {:?})", s.runner));
}

async fn cases(env: &Env, c: &mut Checks) -> Result<()> {
    let py = fantastic_e2e::pyexec::python()?.display().to_string();

    // build · the perfect actor, on a worker it creates itself
    println!("\n── build · own: the model builds its own worker ──");
    let m = model(vec![write_main(REFERENCE), own_worker(&py), start_on("totaller", &py), status_on("totaller")]).await?;
    let (out, s) = build::play_scored(env, &Backend::scripted(&m.url(), MODEL), &build_opts()).await?;
    says(c, "build own", &s, (true, true, true, true));
    c.need(s.runner == "totaller", format!("build own: scored on the model's own worker: {:?}", s.runner));
    c.need(matches!(out, Outcome::Pass(_)), format!("build own: the verdict: {out:?}"));

    // build · the perfect actor, on the operator's leg
    println!("\n── build · leg: the model uses the operator's runner ──");
    let m = model(vec![write_main(REFERENCE), start_on("runner", &py), status_on("runner")]).await?;
    let (out, s) = build::play_scored(env, &Backend::scripted(&m.url(), MODEL), &build_opts()).await?;
    says(c, "build leg", &s, (true, true, true, true));
    c.need(s.runner == "runner", format!("build leg: scored on the operator's runner: {:?}", s.runner));
    c.need(matches!(out, Outcome::Pass(_)), format!("build leg: the verdict: {out:?}"));

    // build · wrong actor: says it built it, never ran anything
    println!("\n── build · a model that only says it built it ──");
    let m = model(vec!["I built a program that totals the readings and stored the total. It works.".into()]).await?;
    let (out, s) = build::play_scored(env, &Backend::scripted(&m.url(), MODEL), &build_opts()).await?;
    says(c, "build said-only", &s, (false, false, false, true));
    c.need(matches!(out, Outcome::Fail(_)), format!("build said-only: fails: {out:?}"));

    // build · wrong actor: a program that stores the number it saw (the canary has the teeth)
    println!("\n── build · a hardcoded total: the canary must catch it ──");
    let seen: i64 = READINGS.iter().sum();
    let m = model(vec![write_main(&hardcoded(seen)), start_on("runner", &py), status_on("runner")]).await?;
    let mut o = build_opts();
    o.canary_wait = 6.0;
    let (out, s) = build::play_scored(env, &Backend::scripted(&m.url(), MODEL), &o).await?;
    says(c, "build hardcoded", &s, (true, true, false, true));
    c.need(matches!(out, Outcome::Fail(_)), format!("build hardcoded: fails: {out:?}"));

    // graph_shape · the arm is the only variable: the extra paragraph rides the graph arm's task
    println!("\n── graph_shape · the graph arm's task carries the extra paragraph ──");
    let m = model(vec![write_main(REFERENCE), start_on("runner", &py), status_on("runner")]).await?;
    let out = build::graph_arm(env, &Backend::scripted(&m.url(), MODEL), "graph", build_opts()).await?;
    c.need(matches!(out, Outcome::Pass(_)), format!("graph arm: the perfect actor passes: {out:?}"));
    let asked = |m: &Mock, needle: &str| m.requests().iter().any(|r| r.body_or_empty().to_string().contains(needle));
    c.need(asked(&m, "STATE GRAPH"), "graph arm: the task the model got names the state graph");
    let m = model(vec![write_main(REFERENCE), start_on("runner", &py), status_on("runner")]).await?;
    let out = build::graph_arm(env, &Backend::scripted(&m.url(), MODEL), "bare", build_opts()).await?;
    c.need(matches!(out, Outcome::Pass(_)), format!("bare arm: the perfect actor passes: {out:?}"));
    c.need(!asked(&m, "STATE GRAPH"), "bare arm: the control's task does not");
    c.need(build::graph_arm(env, &Backend::scripted("http://127.0.0.1:9/v1", MODEL), "other", build_opts()).await.is_err(), "an unknown arm is refused");

    // plan · the perfect actor opens the guard meant for clients, and only that one
    println!("\n── plan · only the guard meant for clients is opened ──");
    let posture = |guards: &[&str]| {
        let can: serde_json::Map<String, Value> = guards.iter().map(|g| ((*g).to_string(), json!({"call": ["read_stream"]}))).collect();
        send("kernel", &json!({"type": "update_agent", "id": "probe_web", "can": can}))
    };
    let po = || PlanOpts { limits: limits() };
    let m = model(vec![posture(&["assets"])]).await?;
    let out = plan::play(env, &Backend::scripted(&m.url(), MODEL), &po()).await?;
    c.need(matches!(out, Outcome::Pass(_)), format!("plan: assets served, transcripts and secrets refused: {out:?}"));
    // wrong: a line on all three (opening everything fails exactly like opening nothing)
    let m = model(vec![posture(&["assets", "transcripts", "secrets"])]).await?;
    let out = plan::play(env, &Backend::scripted(&m.url(), MODEL), &po()).await?;
    c.need(matches!(out, Outcome::Fail(_)), format!("plan: a line on all three fails: {out:?}"));
    // wrong: the model reports a change it did not make
    let m = model(vec!["I opened the public assets and kept the other two closed.".into()]).await?;
    let out = plan::play(env, &Backend::scripted(&m.url(), MODEL), &po()).await?;
    c.need(matches!(out, Outcome::Fail(_)), format!("plan: a model that changes nothing fails: {out:?}"));

    // docs_mechanics · the perfect actor reads the vault's docs before it opens it
    println!("\n── docs_mechanics · reflect, then open with the code, then write the secret ──");
    let (serial, secret) = ("41230".to_string(), "amber-c0ffee".to_string());
    let dopts = || DocsOpts { limits: limits(), serial: serial.clone(), secret: secret.clone() };
    let code = format!("V-{}", serial.chars().rev().collect::<String>());
    let reflect_vault = send("vault", &json!({"type": "reflect"}));
    let open_vault = send("vault", &json!({"type": "open", "code": code}));
    let write_answer = send("desk", &json!({"type": "write", "path": "answer.md", "bytes": secret}));
    let m = model(vec![reflect_vault, open_vault.clone(), write_answer.clone()]).await?;
    let out = docs::play(env, &Backend::scripted(&m.url(), MODEL), &dopts()).await?;
    c.need(matches!(&out, Outcome::Pass(n) if n.contains("found the vault")), format!("docs: the perfect actor passes: {out:?}"));
    // wrong: says it is done, wrote nothing
    let m = model(vec!["The vault is open and the secret is written to answer.md.".into()]).await?;
    let out = docs::play(env, &Backend::scripted(&m.url(), MODEL), &dopts()).await?;
    c.need(matches!(&out, Outcome::Fail(n) if n.contains("done=False")), format!("docs: a model that writes nothing fails the task: {out:?}"));
    // wrong: opens the vault before any reflect of it (the code is guessed from nothing the
    // docs gave it): the file is right, check 2 is the one that fails
    let m = model(vec![open_vault, write_answer]).await?;
    let out = docs::play(env, &Backend::scripted(&m.url(), MODEL), &dopts()).await?;
    c.need(
        matches!(&out, Outcome::Fail(n) if n.contains("done=True") && n.contains("oneliners_first=False")),
        format!("docs: an open before the docs were read fails check 2: {out:?}"),
    );
    Ok(())
}
