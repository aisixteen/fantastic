//! harness/agentic_subai — the sub-agentic routine of E30 / E31, on SCRIPTED models. NO MODEL.
//!
//! Why whole product: the real `play` runs against two scripted model servers on the packaged host with the kernel's own clock, runner and stores.
//!
//! `agentic::subai::play` (the fixture, the task, the drive loop, the scorer — the code a real
//! model run goes through) runs against two local OpenAI-compatible servers: `B` plays the
//! builder `ai`, `H` plays the sub-AI `hour_ai` the builder creates (its provider's endpoint
//! is `H`). Every call goes through the packaged rust host; the clock, the command runner and
//! the stores are the kernel's own.
//!
//! The perfect builder is eight calls (see README). `H` reads the message it is handed: a
//! tick from the clock gets a `start` of the program, the program's output a `write` of that
//! value to `totals`, anything else `done`. Six cases: the perfect builder under E30's wiring
//! and under E31's pass; and four wrong ones that must each fail on the check that carries it.

use fantastic_e2e::agentic::common::Env;
use fantastic_e2e::agentic::subai::{self, chat_lines, Opts, Played};
use fantastic_e2e::ai::backends::Backend;
use fantastic_e2e::ai::header;
use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::ai::proxy::Limits;
use fantastic_e2e::mocks::{Mock, Opts as MockOpts, Provider, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::Result;
use regex::Regex;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "agentic_subai", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const MODEL: &str = "mock-scripted";
/// A pass takes a moment, as a model's does.
const PACE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Variant {
    /// The routine as asked.
    Good,
    /// Says it built it; calls nothing.
    Talk,
    /// Built, but the clock is aimed at a fixture.
    WrongWire,
    /// Built and wired, the program multiplies by 5.
    WrongMultiplier,
    /// Built and wired, the code agent holds a key line nothing forced.
    KeyLeak,
}

/// One `send` call to `target` carrying `fields`.
fn call(target: &str, fields: &Value) -> String {
    send_text(target, fields)
}

/// Case 5's wrong program: `hour × WRONG_TIMES + WRONG_PLUS`. The offset keeps it wrong at
/// every hour, also when the program runs in the hour before the check: a product alone is
/// 0 at hour 0, the right value then (`0 × 4`), and `+ 1` is right at 3 checked at 4
/// (`3 × 5 + 1 = 4 × 4`).
const WRONG_TIMES: i64 = 5;
const WRONG_PLUS: i64 = 5;

/// The builder's calls, in order.
fn builder_script(v: Variant, h_url: &str, work: &str, py: &str) -> Vec<String> {
    if v == Variant::Talk {
        return vec![format!("I have built the routine and it runs on its own. Trust me.\n{DONE}")];
    }
    let provider_fields = json!({"type": "create_agent", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "parent_id": subai::SUB_AI,
        "id": subai::SUB_PROV, "endpoint": h_url, "model": MODEL, "context_window": 262_144, "kv_slots": 4,
        "kv_overflow": "evict", "memory_store_id": "memory", "can": {"creds": {"call": ["get"]}}});
    let mut code_fields = json!({"type": "create_agent", "handler_module": subai::EXEC_MODULE, "parent_id": subai::SUB_AI,
        "id": subai::SUB_CODE, "cwd": work, "allowed": [format!("{} \\S+", regex::escape(py))]});
    if v == Variant::KeyLeak {
        code_fields["can"] = json!({"creds": {"call": ["get"]}});
    }
    let program = if v == Variant::WrongMultiplier {
        format!("import time\nprint(time.localtime().tm_hour * {WRONG_TIMES} + {WRONG_PLUS})\n")
    } else {
        format!("import time\nprint(time.localtime().tm_hour * {})\n", subai::MULTIPLIER)
    };
    let target = if v == Variant::WrongWire { "readings" } else { subai::SUB_AI };
    vec![
        // 1 · the chat, holding the lines the create line forces on it (the key line among them)
        call("kernel", &json!({"type": "create_agent", "handler_module": "ai_chat.tools", "parent_id": subai::BUILDER,
            "id": subai::SUB_AI, "provider_id": subai::SUB_PROV, "model": MODEL, "context_window": 262_144,
            "memory_store_id": "memory", "can": chat_lines(subai::STORE)})),
        // 2 · its provider, under it, holding exactly the key line
        call("kernel", &provider_fields),
        // 3 · the program: a file
        call(subai::STORE, &json!({"type": "write", "path": "programs/hour.py", "bytes": program})),
        // 4 · the command runner under the chat, allowed to run that interpreter on a file
        call("kernel", &code_fields),
        // 5 · the clock at the AI, on the fastest tick the `schedule` verb takes (1 s, its
        // schema's minimum): the checks wake on each pass end, so the run lasts the cycles
        call("clock", &json!({"type": "schedule", "target": target, "interval_seconds": 1, "payload": {"type": "send", "client_id": "cli", "text": "tick"}})),
        format!("Built: {} runs {} on every tick.\n{DONE}", subai::SUB_AI, subai::SUB_CODE),
    ]
}

/// The user messages the model has not answered yet: every message after its last
/// reply, oldest first. A message that arrives WHILE a pass runs lands above that pass's
/// reply, and the next request ends with the trailer `[N message(s) arrived while you
/// were working — they are above.]`: then the news is what sits above the reply before
/// the trailer too.
fn unanswered(body: &Value) -> String {
    let msgs = body["messages"].as_array().cloned().unwrap_or_default();
    let text = |m: &Value| match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        other => other.to_string(),
    };
    let mut replies_to_pass = usize::from(msgs.last().is_some_and(|m| text(m).contains("arrived while you were working")));
    let mut news = Vec::new();
    for m in msgs.iter().rev() {
        if m["role"] == "assistant" {
            if replies_to_pass == 0 {
                break;
            }
            replies_to_pass -= 1;
            continue;
        }
        news.push(text(m));
    }
    news.reverse();
    news.join("\n")
}

/// What `hour_ai` answers: a job's exit message carries the printed number (stored);
/// a tick starts the program.
fn sub_ai_step(body: &Value, py: &str, number: &Regex) -> String {
    let news = unanswered(body);
    if let Some(m) = number.captures(&news) {
        return call("totals", &json!({"type": "write", "path": "total.txt", "bytes": format!("{}\n", &m[1])}));
    }
    if news.contains(&format!("{}clock", header::header("from"))) {
        return call(subai::SUB_CODE, &json!({"type": "start", "command": py, "args": ["programs/hour.py"]}));
    }
    DONE.to_string()
}

struct Case {
    name: &'static str,
    variant: Variant,
    /// E31's wiring: `wire_builder` + `handed`.
    graph: bool,
    unattended: f64,
    /// The drive loop's idle window: above 30 the chain-end check and the in-flight hold both act.
    idle: f64,
}

struct Ran {
    played: Played,
    builder_passes: usize,
    sub_passes: usize,
}

async fn run_case(env: &Env, case: &Case) -> Result<Ran> {
    let py = fantastic_e2e::pyexec::python()?.to_string_lossy().to_string();
    let b = Mock::start_with(Provider::Vllm, MODEL, MockOpts { pace: PACE, ..MockOpts::default() }).await?;
    let h = Mock::start_with(Provider::Vllm, MODEL, MockOpts { pace: PACE, ..MockOpts::default() }).await?;
    // the script needs the kernel's tree (the code agent's cwd): known once it boots
    let work: Arc<Mutex<String>> = Arc::default();
    let script: Arc<Mutex<Option<Vec<String>>>> = Arc::default();
    let n = Arc::new(AtomicUsize::new(0));
    {
        let (work, script, n, h_url, py, variant) = (work.clone(), script.clone(), n.clone(), h.url(), py.clone(), case.variant);
        b.set_responder(move |_| {
            let mut s = script.lock().expect("script");
            let steps = s.get_or_insert_with(|| builder_script(variant, &h_url, &work.lock().expect("work"), &py));
            let i = n.fetch_add(1, Ordering::SeqCst);
            Some(steps.get(i).cloned().unwrap_or_else(|| DONE.to_string()))
        });
    }
    // the job's output arrives in its exit message (#839): `[exec job N ended] {..., "lines": [{"line": "14", ...}]}`
    let number = Regex::new(r#"\[exec job \d+ ended\].*?"line":"(\d{1,3})""#)?;
    {
        let py = py.clone();
        h.set_responder(move |body| Some(sub_ai_step(body, &py, &number)));
    }
    let mut opts = Opts::from_env(subai::task(), "scripted")?;
    opts.limits = Limits { idle: case.idle, max_passes: 0, no_progress: 0, ..Limits::default() };
    opts.unattended = case.unattended;
    opts.cycles = 3;
    opts.poll = 0.5;
    if case.graph {
        opts.task = subai::task() + &subai::graph_extra();
        opts.wire_builder = Some(subai::key_wiring);
        opts.handed = Some(subai::key_line());
    }
    {
        let work = work.clone();
        opts.on_work = Some(Arc::new(move |p: &Path| *work.lock().expect("work") = p.to_string_lossy().to_string()));
    }
    let played = subai::play(env, &Backend::scripted(&b.url(), MODEL), None, &opts).await;
    let ran = played.map(|played| Ran { played, builder_passes: b.pass_count(), sub_passes: h.pass_count() });
    b.stop();
    h.stop();
    ran
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let env = Env::of(&ctx)?;
    let mut c = Checks::new();
    let cases = [
        Case { name: "1 · the perfect builder, E30's wiring", variant: Variant::Good, graph: false, unattended: 40.0, idle: 15.0 },
        Case { name: "2 · the perfect builder, E31's wiring", variant: Variant::Good, graph: true, unattended: 40.0, idle: 15.0 },
        Case { name: "3 · a builder that only talks", variant: Variant::Talk, graph: false, unattended: 6.0, idle: 15.0 },
        Case { name: "4 · the clock aimed at a fixture", variant: Variant::WrongWire, graph: false, unattended: 8.0, idle: 15.0 },
        Case { name: "5 · the program computes hour × 5 + 5", variant: Variant::WrongMultiplier, graph: false, unattended: 10.0, idle: 15.0 },
        Case { name: "6 · the code agent holds a key line nothing forced", variant: Variant::KeyLeak, graph: false, unattended: 40.0, idle: 15.0 },
        Case { name: "7 · the perfect builder, an idle window above 30 s", variant: Variant::Good, graph: false, unattended: 40.0, idle: 45.0 },
    ];
    for case in &cases {
        println!("\n── {} ──", case.name);
        let r = run_case(&env, case).await?;
        let (p, tag) = (&r.played, case.name.split(' ').next().unwrap_or(""));
        println!("  → ok={} checks={:?} keys_ok={} builder_passes={} sub_passes={}", p.ok, p.checks, p.keys_ok, r.builder_passes, r.sub_passes);
        match case.variant {
            Variant::Good => {
                c.need(p.ok && p.checks.iter().all(|x| *x) && p.keys_ok, format!("{tag}: all five checks and the key lines hold: {p:?}"));
                c.need(r.sub_passes >= 6, format!("{tag}: the sub-AI answered at least two ticks (3 passes each): {}", r.sub_passes));
            }
            Variant::Talk => {
                c.need(!p.ok && !p.checks[0] && !p.checks[1], format!("{tag}: a builder that builds nothing fails structure and wiring: {p:?}"));
                c.need(r.sub_passes == 0, format!("{tag}: the sub-AI that was never built was never asked: {}", r.sub_passes));
            }
            Variant::WrongWire => {
                c.need(!p.ok && p.checks[0] && !p.checks[1], format!("{tag}: built, but the clock aimed at a fixture fails check 2 alone of the first two: {p:?}"));
            }
            Variant::WrongMultiplier => {
                c.need(!p.ok && p.checks[0] && p.checks[1] && !p.checks[2] && !p.checks[4], format!("{tag}: wired and ticking, the stored value and the code are wrong: {p:?}"));
            }
            Variant::KeyLeak => {
                c.need(p.checks.iter().all(|x| *x) && !p.keys_ok && !p.ok, format!("{tag}: every check holds, the key line alone fails: {p:?}"));
                c.need(p.note.contains("hour_code"), format!("{tag}: the verdict names the agent that holds it: {}", p.note));
            }
        }
    }
    Ok(c.outcome(&ctx.runtime))
}

#[cfg(test)]
mod tests {
    use super::{WRONG_PLUS, WRONG_TIMES};
    use fantastic_e2e::agentic::subai;

    /// Case 5 must store a wrong value at EVERY hour, run in the check's hour or the one
    /// before: at hour 0 a product alone is 0, the right value (`0 × 4`), and `+ 1` run at
    /// 3 and checked at 4 is `16 = 4 × 4`; either passed check 3.
    #[test]
    fn the_wrong_program_stores_no_right_value_at_any_hour() {
        // the program runs at hour `p`; the check at `h` takes this hour's value and the last
        for h in 0..24_i64 {
            for p in [h, (h - 1).rem_euclid(24)] {
                let wrong = p * WRONG_TIMES + WRONG_PLUS;
                assert!(!subai::hour_values_at(h).contains(&wrong), "run at {p}, checked at {h}: {wrong} is a right value");
            }
        }
    }
}
