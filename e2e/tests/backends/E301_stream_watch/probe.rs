//! backends/stream_watch — the stream's checks, alone and together (#1192). NO MODEL.
//!
//! Why whole product: the checks run where the provider agent reads the wire, the verdict
//! is taken again at the chat's settle from the reply that crossed the kernel, the
//! config travels from the chat's record in the `complete` call, and the re-ask and the
//! failure are the chat's own. No crate unit joins all of them on a real HTTP stream.
//!
//! The shared vLLM mock on a SLOW stream (12 chars a frame, 2 ms apart), the kernel's own
//! `openai_backend` provider, and one `ai_chat.tools` chat per case. See README.md.

use fantastic_e2e::ai::grammar::{think_close, think_open};
use fantastic_e2e::ai::toolparse::{send_text, stop_text};
use fantastic_e2e::fixtures::passes::run_pass;
use fantastic_e2e::fixtures::{provider as provider_line, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::last_user;
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::{Mock, Opts, Provider, Request, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "stream_watch", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const KEY_VAR: &str = "E2E_SW_KEY";
const MODEL: &str = "mock-loop";
const PROV: &str = "sw_prov";
/// The frame and its gap: a loop of 6000 lines takes 12 s to stream whole.
const FRAME_CHARS: usize = 12;
const GAP: Duration = Duration::from_millis(2);
const LOOP_LINES: usize = 6000;
/// A dropped loop is read in well under half its whole stream.
const EARLY: Duration = Duration::from_secs(6);

fn looping() -> String {
    "I'll call.\n\n".repeat(LOOP_LINES)
}

/// A few short sentences in an ever new order: too short for any 50-char stretch to come 10 times.
fn shuffled() -> String {
    const SAID: [&str; 12] = ["Okay.", "I'll call.", "Calling now.", "Let me go.", "Right.", "I'll proceed.", "Yes.", "Now the call.", "Go.", "I'm on it.", "Sending.", "Next."];
    let mut x = 7usize;
    let next = |_| {
        x = (x * 1_103_515_245 + 12_345) % (1 << 31);
        format!("{}\n\n", SAID[(x >> 16) % SAID.len()])
    };
    (0..90).map(next).collect()
}

/// Prose that never repeats a 50-char stretch.
fn prose(lines: usize, tag: &str) -> String {
    (0..lines).map(|i| format!("{tag} {i} {}.\n", token_hex(24))).collect()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let mock = Mock::start_with(Provider::Vllm, MODEL, Opts { frame_chars: FRAME_CHARS, gap: GAP, ..Opts::default() }).await?;
    spec.env.push((KEY_VAR.to_string(), format!("sw-e2e-{}", token_hex(12))));
    let work = oslayer::mkdtemp("e2e-stream-watch-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&hk, &mock, &mut c).await;
    hk.close().await;
    mock.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// A provider `pid` on the mock whose passes take `max_tokens` (the request knobs are the
/// provider's, #632).
async fn make_provider(hk: &HostKernel, mock: &Mock, pid: &str, max_tokens: u64, c: &mut Checks) -> Result<()> {
    let r = hk
        .create(json!({"parent_id": "rest", "handler_module": "openai_backend.tools", "id": pid,
                       "endpoint": mock.url(), "model": MODEL, "context_window": 262144, "max_tokens": max_tokens,
                       "credentials": {"store": "creds", "ref": "mock"},
                       "memory_store_id": "memory", "can": {"memory": all(), "creds": fantastic_e2e::fixtures::get()}}))
        .await?;
    c.need(r["id"] == pid, format!("create the provider {pid}: {}", short(&r, 200)));
    Ok(())
}

/// A chat on the provider; `extra` joins its record. A `max_tokens` in it is a provider's
/// knob: the chat gets a provider of its own (`<id>_prov`) that takes it.
async fn chat(hk: &HostKernel, mock: &Mock, id: &str, extra: Value, c: &mut Checks) -> Result<()> {
    let mut extra = extra.as_object().cloned().unwrap_or_default();
    let prov = match extra.remove("max_tokens").and_then(|v| v.as_u64()) {
        Some(max) => {
            let pid = format!("{id}_prov");
            make_provider(hk, mock, &pid, max, c).await?;
            pid
        }
        None => PROV.to_string(),
    };
    let mut rec = json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": id,
                         "provider_id": prov, "model": MODEL, "context_window": 262144,
                         "memory_store_id": "memory", "can": {"memory": all(), prov.clone(): provider_line()}});
    rec.as_object_mut().expect("a map").extend(extra);
    let r = hk.create(rec).await?;
    c.need(r["id"] == id, format!("create {id}: {}", short(&r, 200)));
    Ok(())
}

/// One case: `replies` queued, one send; the requests it made, how long it took, and the pass.
async fn case(hk: &HostKernel, mock: &Mock, id: &str, replies: Vec<String>) -> Result<(Vec<Request>, Duration, fantastic_e2e::fixtures::passes::PassOut)> {
    let before = mock.passes().len();
    mock.reply_all(replies);
    let t0 = Instant::now();
    let out = run_pass(hk, id, json!({"type": "send", "client_id": "cli", "text": "go"}), 90.0).await?;
    let took = t0.elapsed();
    let reqs = mock.passes().into_iter().skip(before).collect();
    Ok((reqs, took, out))
}

/// What the pass streamed, whole: a part's text comes in pieces, cut wherever the stream was.
fn said(out: &fantastic_e2e::fixtures::passes::PassOut) -> String {
    out.events.iter().filter(|e| e["type"] == "part_delta").filter_map(|e| e["text"].as_str()).collect()
}

/// The assistant message of a re-ask (the answer that went back), if any.
fn answer_back(r: &Request) -> String {
    r.body_or_empty()["messages"]
        .as_array()
        .and_then(|m| m.iter().rfind(|m| m["role"] == "assistant"))
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .unwrap_or_default()
}

/// The text of the messages after a request's newest answer.
fn since_answer(r: &Request) -> String {
    let body = r.body_or_empty();
    let msgs = body["messages"].as_array().cloned().unwrap_or_default();
    let from = msgs.iter().rposition(|m| m["role"] == "assistant").map_or(0, |i| i + 1);
    msgs[from..].iter().filter_map(|m| m["content"].as_str()).collect::<Vec<_>>().join("\n")
}

/// The reason of the `stop` that ends an answer mid-stream.
const STOP_WHY: &str = "the file it names is not there";
const SAME_NOTE: &str = "Your last 5 answers all said \"I'll look whether it is there.\"";
const REPEAT_NOTE: &str = "repeated \"I'll call.";
const THINK_NOTE: &str = "Your thinking passed its budget";

async fn steps(hk: &HostKernel, mock: &Mock, c: &mut Checks) -> Result<()> {
    let refs = json!({"mock": {"host": mock.host(), "env": {"api_key": KEY_VAR}}});
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": "creds", "refs": refs})).await?;
    c.need(r["updated"] == true, format!("creds: the mock's ref: {}", short(&r, 200)));
    make_provider(hk, mock, PROV, 8192, c).await?;
    let on = json!({"repeat_check": {"all_models": {}}});
    let (open, close) = (think_open(), think_close());

    // ── alone: end of the answer ───────────────────────────────────────────
    chat(hk, mock, "sw_end", json!({}), c).await?;
    let tail = prose(60, "AFTER-STOP");
    let stop = stop_text(STOP_WHY);
    let (reqs, _, out) = case(hk, mock, "sw_end", vec![format!("{}{stop}\n{tail}", prose(2, "before"))]).await?;
    c.need(reqs.len() == 1 && said(&out).contains(STOP_WHY), format!("end: one request, the pass ends with the stop's reason: {} {}", reqs.len(), out.note(200)));
    let h = hk.send("sw_end", json!({"type": "rows", "limit": 50})).await?.to_string();
    c.need(h.contains("before 0") && !h.contains("AFTER-STOP"), "end: the text after the stop is not kept");

    // ── alone: thinking cap (half of max_tokens 200: 100 tokens) ──────────
    chat(hk, mock, "sw_think", json!({"max_tokens": 200}), c).await?;
    let thought = format!("{open}{}{close}", "pondering the adder once more ".repeat(100));
    let (reqs, _, out) = case(hk, mock, "sw_think", vec![thought, DONE.to_string()]).await?;
    c.need(!out.failed() && reqs.len() == 2, format!("thinking: cut and asked again: {} {}", reqs.len(), out.note(200)));
    c.need(reqs.get(1).is_some_and(|r| last_user(r).contains(THINK_NOTE)), "thinking: the re-ask carries the thinking note");

    // ── alone: repeat ──────────────────────────────────────────────────────
    chat(hk, mock, "sw_repeat", on.clone(), c).await?;
    let (reqs, took, out) = case(hk, mock, "sw_repeat", vec![looping(), DONE.to_string()]).await?;
    c.need(!out.failed() && reqs.len() == 2, format!("repeat: dropped and asked again: {} {}", reqs.len(), out.note(200)));
    c.need(took < EARLY, format!("repeat: dropped early ({:.1}s; the whole stream takes {}s)", took.as_secs_f64(), LOOP_LINES * 2 / 1000));
    let back = reqs.get(1).map(answer_back).unwrap_or_default();
    c.need(back.contains("I'll call.") && back.len() < 10_000, format!("repeat: its answer goes back, as a wrong call's ({} chars)", back.len()));
    c.need(reqs.get(1).is_some_and(|r| last_user(r).contains(REPEAT_NOTE)), "repeat: then the note says what is wrong");

    let (reqs, _, out) = case(hk, mock, "sw_repeat", vec![shuffled() + DONE, DONE.to_string()]).await?;
    let back = reqs.get(1).map(answer_back).unwrap_or_default();
    c.need(!out.failed() && reqs.len() == 2 && !back.is_empty() && back.len() < shuffled().len(),
           format!("repeat: short sentences said again in an ever new order are dropped before their end too: {} requests, {} of {} chars", reqs.len(), back.len(), shuffled().len()));
    c.need(reqs.get(1).is_some_and(|r| last_user(r).contains("Your answer repeated \"")), "repeat: with the same note");

    // the same sentence right after itself (#1363): a loop at the fourth time, three times is none
    let seven = "I'll read the notes now. ".repeat(7);
    let three = "I'll read the notes now. ".repeat(3);
    let (reqs, _, out) = case(hk, mock, "sw_repeat", vec![seven + DONE, three + DONE]).await?;
    c.need(!out.failed() && reqs.len() == 2, format!("repeat: a sentence seven times right after itself is asked again, three times is taken: {} requests", reqs.len()));
    c.need(reqs.get(1).is_some_and(|r| last_user(r).contains("repeated \"I'll read the notes now.\"")), "repeat: the note names the sentence");

    // a call's text is no prose, however long its one line is: it runs, and is not asked again
    let table: String = (0..250).map(|n| format!("| Step {n} | {n} files | [docs/the_one_report_of_the_project.pdf] |\n")).collect();
    let long_call = send_text("memory", &json!({"type": "search", "query": table}));
    c.need(!long_call.contains('\n') && long_call.len() > 15_000, format!("repeat: the call is one line of {} chars", long_call.len()));
    let (reqs, _, out) = case(hk, mock, "sw_repeat", vec![format!("I'll write it.\n{long_call}\n"), DONE.to_string()]).await?;
    let next = reqs.get(1).map(last_user).unwrap_or_default();
    c.need(!out.failed() && reqs.len() == 2 && next.starts_with("[reply to") && next.contains("matches"),
           format!("repeat: a long call on one line, a table in it, runs: {} requests, then {:?}", reqs.len(), next.chars().take(120).collect::<String>()));

    // ── alone: from one answer to the next (#1363) ─────────────────────────
    // the same sentence, the same call and the same reply: told with the reply to the fifth, and
    // to the tenth; every call runs. With no check nothing is told. (`ids` keeps the search off the
    // chat's own rows, where it would find itself once more each time.)
    let same = format!("I'll look whether it is there.\n{}", send_text("memory", &json!({"type": "search", "query": "no such words", "ids": [1]})));
    for (id, rec, want) in [("sw_same", on.clone(), vec![5, 10]), ("sw_same_off", json!({}), vec![])] {
        chat(hk, mock, id, rec, c).await?;
        let replies = std::iter::repeat_n(same.clone(), 12).chain([DONE.to_string()]).collect();
        let before = mock.passes().len();
        let (_, _, out) = case(hk, mock, id, replies).await?;
        // a reply that lands after its answer wakes a pass of its own: wait for the last
        let t0 = Instant::now();
        while mock.passes().len() < before + 13 && t0.elapsed() < Duration::from_secs(30) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let reqs: Vec<Request> = mock.passes().into_iter().skip(before).collect();
        let told: Vec<usize> = (0..reqs.len()).filter(|n| since_answer(&reqs[*n]).contains(SAME_NOTE)).collect();
        c.need(!out.failed() && reqs.len() == 13, format!("{id}: twelve same answers all run: {} requests {}", reqs.len(), out.note(200)));
        c.need(told == want, format!("{id}: the note stands in the requests {told:?}, expected {want:?}"));
    }

    // ── alone: off, and a model entry overriding all_models ───────────────
    let short_loop = "I'll call.\n\n".repeat(300) + DONE;
    for (id, rec) in [("sw_off", json!({})), ("sw_override", json!({"repeat_check": {"all_models": {}, MODEL: {"repeats": 0}}}))] {
        chat(hk, mock, id, rec, c).await?;
        let (reqs, _, out) = case(hk, mock, id, vec![short_loop.clone()]).await?;
        c.need(!out.failed() && reqs.len() == 1, format!("{id}: not checked, one request: {} {}", reqs.len(), out.note(200)));
    }

    // ── alone: max_loops in a row fail the pass ────────────────────────────
    chat(hk, mock, "sw_fail", json!({"repeat_check": {"all_models": {"max_loops": 2}}}), c).await?;
    let (reqs, _, out) = case(hk, mock, "sw_fail", vec![looping(), looping()]).await?;
    c.need(reqs.len() == 2, format!("max_loops: two requests, no third: {}", reqs.len()));
    c.need(out.failed() && out.note(400).contains("repeat_check"), format!("max_loops: the pass fails with the repeat error: {}", out.note(300)));

    // ── together ──────────────────────────────────────────────────────────
    chat(hk, mock, "sw_end_first", on.clone(), c).await?;
    let (reqs, _, out) = case(hk, mock, "sw_end_first", vec![format!("{}{}\n{}", prose(2, "x"), stop_text(STOP_WHY), looping())]).await?;
    c.need(reqs.len() == 1 && said(&out).contains(STOP_WHY), format!("together: a stop before the loop ends it, no re-ask: {} {}", reqs.len(), out.note(200)));

    // the cap (50 tokens, ~200 chars) comes before the first block (256 + 32 bytes): whichever
    // check fires first ends the stream
    chat(hk, mock, "sw_think_first", json!({"max_tokens": 100, "repeat_check": {"all_models": {}}}), c).await?;
    let (reqs, _, out) = case(hk, mock, "sw_think_first", vec![format!("{open}{}", looping()), DONE.to_string()]).await?;
    let note = reqs.get(1).map(last_user).unwrap_or_default();
    c.need(!out.failed() && note.contains(THINK_NOTE) && !note.contains(REPEAT_NOTE),
           format!("together: a loop inside a thought past its cap is a thinking cut: {}", short(&json!(note), 160)));

    chat(hk, mock, "sw_after_thought", on, c).await?;
    let (reqs, _, out) = case(hk, mock, "sw_after_thought", vec![format!("{open}a short thought{close}{}", looping()), DONE.to_string()]).await?;
    c.need(!out.failed() && reqs.get(1).is_some_and(|r| last_user(r).contains(REPEAT_NOTE)),
           format!("together: a loop after a short thought is caught: {}", reqs.len()));
    Ok(())
}
