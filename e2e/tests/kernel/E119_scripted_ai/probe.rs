//! kernel/scripted_ai — an AI agent's call loop against a SCRIPTED model. NO MODEL.
//!
//! Why whole product: the AI chat's call loop runs on the packaged host against a live HTTP server that plays the model and its thought channel, and each call goes through `web_rest`.
//!
//! A local OpenAI-compatible server (the vLLM mock with its thought channel
//! `reasoning_content`) plays the model; the kernel's own `ai_chat.tools` chat
//! (ai_core), completing through a `vllm_backend` provider, on the PACKAGED rust host
//! runs the chain, every call from the test through `web_rest`. Tool calling is the
//! prompt-taught `{json}` form — the request carries no `tools`. Every
//! field the backend needs is SET, so nothing is read from the server.
//!
//! The script, one model answer per request:
//!
//!   1. a `send` call → `reflect` on the root: dispatched; its result comes back
//!      as the NEXT request's last user message, carrying the root's id and NOT its guid;
//!   2. a `write` to a file_bridge, `bytes` a JSON string: the file lands on disk with exactly
//!      those bytes; the next request carries the `write` reply;
//!   - 3-5 are ONE pass, re-asked inside it (#766: at most 3 attempts):
//!   3. attempt 1, a call written WRONG (a foreign form: our XML twin's call tag): reported at its tag, nothing runs;
//!      request 4 is the RE-ASK with the report (its line and column, "not your call form", the shape);
//!   4. attempt 2, a call with text after its JSON: not dispatched; request 5 is
//!      request 4's messages, then this attempt and its fault;
//!   5. attempt 3, a call INSIDE the thought and a real call in the answer: accepted;
//!      the thought's call is not dispatched; what attempt 1 said stands on top of the answer, and no later
//!      request holds the wrong calls or their reports (#1333); the store keeps them;
//!   6. a plain answer with no call: the chain ends there (#1359), no further request, the
//!      answer stored as it stands and no attempt kept for it. It was asked about once (#1527):
//!      its request, the answer, the note; nothing was added, so it stands;
//!   7. a later message answered with a thought and nothing else: the pass fails at once
//!      with its error, and is not asked again;
//!   8. an answer that only announces its call: asked about, the call is written and runs, both
//!      are one answer in the store; `done` under a text ends the work, with no question.
//!
//! Across the run: every request is a streamed chat completion naming the record's
//! model, with no `tools` array; the backend made no `/models` or `/metrics` probe.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{content_text, idle, last_user, messages, passes_at_least};
use fantastic_e2e::lines::{all, call, ROOT};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Kind, Mock, Request, ABOUT_HEAD};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, ws, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "scripted_ai", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
const FILES: &str = "files";
const PROV: &str = "ai_prov";
const MODEL: &str = "mock-scripted";
/// The answer that ends the chain: text, no call.
const LAST: &str = "All finished: the file is written.";

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Whether `about` is the request `before`, unchanged, then its answer `said` and the note.
fn asks_with(before: &Request, about: &Request, said: &str) -> bool {
    let (b, a) = (messages(before), messages(about));
    a.len() == b.len() + 2
        && a[..b.len()] == b[..]
        && a[b.len()]["role"] == "assistant"
        && content_text(&a[b.len()]["content"]) == said
        && last_user(about).starts_with(ABOUT_HEAD)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let token = format!("E119-{}", &ws::token("t")[2..10]);
    let m = Mock::thinking(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-scripted-ai-")?;
    std::fs::create_dir(work.join("files"))?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let root = hk.root_id.clone();
    let mut c = Checks::new();
    let mut req2 = String::new();
    let out = steps(&hk, &m, &work, &root, &token, &mut c, &mut req2).await;
    hk.close().await;
    m.stop();
    let guid = std::fs::read_to_string(work.join(".fantastic/agent.yaml"))
        .ok()
        .and_then(|t| serde_yaml::from_str::<Value>(&t).ok())
        .and_then(|r| r["guid"].as_str().map(str::to_string));
    let _ = std::fs::remove_dir_all(&work);
    out?;
    c.need(
        guid.as_ref().is_some_and(|g| !g.is_empty() && !req2.contains(g.as_str())),
        format!("request 2 carries no part of the root's guid {guid:?} (operator only)"),
    );
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, m: &Mock, work: &std::path::Path, root: &str, token: &str, c: &mut Checks, req2: &mut String) -> Result<()> {
    let script: Vec<String> = vec![
        // 1 · a call: reflect the root
        format!("Looking around first.\n{}", send_text(root, &json!({"type": "reflect", "tree": "none"}))),
        // 2 · a file write, bytes verbatim
        send_text(FILES, &json!({"type": "write", "path": "out.txt", "bytes": format!("{token}\n\"quoted\" & <raw>")})),
        // 3 · attempt 1 of one pass: a call written wrong
        format!("I will write it.\n{}<parameter name=\"target_id\">files</parameter><parameter name=\"path\">bad.txt</parameter>", fantastic_e2e::ai::grammar::xml_open("send")),
        // 4 · attempt 2: a call whose JSON is broken
        { let good = send_text(FILES, &json!({"type": "reflect"})); format!("{} oops}}", good.trim_end_matches('}')) },
        // 5 · attempt 3: a call inside the thought, a real one in the answer
        format!(
            "<think>I could run {} but I will not.</think>Thinking it over.\n{}",
            send_text(FILES, &json!({"type": "write", "path": "think.txt", "bytes": "x"})),
            send_text(FILES, &json!({"type": "reflect"}))
        ),
        // 6 · a plain answer with no call: the chain ends
        LAST.to_string(),
    ];
    let n = script.len();
    let history = || async {
        let h = hk.send(AI, json!({"type": "history", "limit": 500})).await?;
        let rows = ["rows", "history", "messages"].iter().map(|k| &h[*k]).find(|v| truthy(v)).cloned().unwrap_or(json!([]));
        Ok::<Value, fantastic_e2e::Error>(rows)
    };

    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FILES, "root": "files", "allow": ["."]})).await?;
    c.need(rec["id"] == FILES, format!("create {FILES}: {}", short(&rec, 200)));
    let can = json!({"memory": all(), ROOT: call(&["reflect"]), FILES: all()});
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let mut can_ai = can.as_object().cloned().unwrap_or_default();
    can_ai.insert(PROV.into(), provider());
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI, "provider_id": PROV,
                       "model": MODEL, "context_window": 262144, "memory_store_id": "memory",
                       "can": Value::Object(can_ai)}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    m.reply_all(script.clone());
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": format!("Write {token} to out.txt.")})).await?;
    c.need(!truthy(&out["error"]), format!("the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, n, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chain settles (no AI task left in `ps`)");
    let passes = m.passes();
    for (i, t) in passes.iter().enumerate() {
        let lu = cut(&last_user(t), 400);
        println!("  ── request {} : last user message ──\n{}", i + 1, lu.lines().map(|l| format!("     {l}")).collect::<Vec<_>>().join("\n"));
    }
    c.need(passes.len() == n, format!("one request per scripted answer, none after the answer with no call: {} for {n}", passes.len()));
    let mut u: Vec<String> = passes.iter().map(last_user).collect();
    u.resize(n.max(u.len()), String::new());

    // 1 → 2
    *req2 = u[1].clone();
    c.need(
        u[1].contains(fantastic_e2e::ai::header::header("reply")) && u[1].contains(&format!("{root} reflect")) && u[1].contains(&format!("\"id\":\"{root}\"")),
        format!("request 2 carries the root's reflect reply (its id): {:?}", cut(&u[1], 200)),
    );
    // 2 → 3
    let body = std::fs::read(work.join("files/out.txt")).ok();
    c.need(
        body.as_deref() == Some(format!("{token}\n\"quoted\" & <raw>").as_bytes()),
        format!("the write landed verbatim: {body:?}"),
    );
    c.need(
        u[2].contains(fantastic_e2e::ai::header::header("reply")) && u[2].contains(&format!("{FILES} write")),
        format!("request 3 carries the write reply: {:?}", cut(&u[2], 160)),
    );
    // 3 → 4 → 5
    let mut msgs: Vec<Vec<(String, Value)>> = passes
        .iter()
        .map(|t| messages(t).iter().map(|x| (x["role"].as_str().unwrap_or("").to_string(), x["content"].clone())).collect())
        .collect();
    msgs.resize(n.max(msgs.len()), Vec::new());
    c.need(!work.join("files/bad.txt").exists(), "a call written wrong ran nothing");
    c.need(
        u[3].contains("[malformed call — nothing ran] line 2, col 1") && u[3].contains("not your call form") && u[3].contains("{\"name\":\"send\""),
        format!("request 4 carries the compiler-style report: {:?}", cut(&u[3], 200)),
    );
    c.need(
        msgs[3].len() == msgs[2].len() + 2 && msgs[3][..msgs[3].len().saturating_sub(2)] == msgs[2][..],
        "request 4 is the re-ask: request 3's messages unchanged, then one pair",
    );
    let reask1 = if msgs[3].len() >= 2 { msgs[3][msgs[3].len() - 2].clone() } else { (String::new(), json!("")) };
    c.need(
        reask1.0 == "assistant" && content_text(&reask1.1).starts_with(&format!("I will write it.\n{}", fantastic_e2e::ai::grammar::xml_open("send"))),
        format!("request 4's re-ask pair holds attempt 1 as written: {:?}", cut(&content_text(&reask1.1), 120)),
    );
    c.need(u[4].contains("the call cannot be read — a call is not a valid JSON object"), "request 5 carries the broken call's fault");
    c.need(
        msgs[4].len() == msgs[3].len() + 2
            && msgs[4][..msgs[4].len() - 2] == msgs[3][..]
            && msgs[4][msgs[4].len() - 2].0 == "assistant"
            && content_text(&msgs[4][msgs[4].len() - 2].1).contains("oops"),
        "request 5 is the second re-ask: request 4's messages, then attempt 2 and its fault",
    );
    // 5 → 6
    c.need(!work.join("files/think.txt").exists(), "a call inside the thought was not dispatched");
    let later = json!(msgs[5.min(msgs.len())..passes.len().max(5.min(msgs.len()))]
        .iter()
        .map(|r| r.iter().filter(|x| x.0 != "system").collect::<Vec<_>>())
        .collect::<Vec<_>>())
    .to_string();
    // CORRECTED (#1333): the wrong calls and their reports leave the view, what was said stays
    let kept = ["I will write it.", "bad.txt", "oops", "[malformed call"];
    let held: Vec<&str> = kept.iter().copied().filter(|g| later.contains(g)).collect();
    c.need(held == ["I will write it."], format!("the requests after the accepted attempt hold what attempt 1 said, no wrong call and no report: {held:?}"));
    let stored = history().await?.to_string();
    let held: Vec<&str> = kept.iter().copied().filter(|g| stored.contains(g)).collect();
    c.need(held.len() == kept.len(), format!("the store keeps the failed attempts and their reports: {held:?}"));
    let hist = if passes.len() > 5 { json!(messages(&passes[5])).to_string() } else { "[]".to_string() };
    c.need(
        hist.contains("Thinking it over.") && !hist.contains("think.txt"),
        "the thought is stripped before the pass is stored: request 6 holds the answer, not the thought",
    );
    let marker_in_assistant = passes.len() > 5
        && messages(&passes[5]).iter().any(|x| x["role"] == "assistant" && content_text(&x["content"]).contains("<thought id="));
    c.need(
        u[5].starts_with("<thought id=") && passes.len() > 5 && !marker_in_assistant,
        "request 6 shows the thought as its marker, at the top of the next user-side message and in no assistant message",
    );
    c.need(
        u[5].contains(fantastic_e2e::ai::header::header("reply")) && u[5].contains(&format!("{FILES} reflect")),
        format!("request 6 carries the reflect reply of the accepted attempt: {:?}", cut(&u[5], 160)),
    );
    // 6: the answer with no call is the end
    let rows = history().await?;
    let newest = rows.as_array().and_then(|r| r.last()).cloned().unwrap_or(Value::Null);
    c.need(
        newest["role"] == "assistant" && newest["head"] == LAST && newest["kind"] != "attempt",
        format!("the answer with no call is the chat's newest row, as written, and no attempt: {}", short(&newest, 200)),
    );
    let about: Vec<_> = m.requests().into_iter().filter(|r| r.kind == Kind::About).collect();
    c.need(
        about.len() == 1 && passes.last().is_some_and(|p| asks_with(p, &about[0], LAST)),
        format!("it was asked about once, with its request, itself and the note: {} questions", about.len()),
    );
    // 7: an answer that says nothing is asked again, the same request, 3 times; then its pass fails
    m.reply_all(vec!["<think>Nothing to add.</think>".to_string(); 4]);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "Anything else?"})).await?;
    c.need(!truthy(&out["error"]), format!("the second send is accepted: {}", short(&out, 200)));
    passes_at_least(m, n + 4, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chat settles after the empty answers");
    let asked = m.passes();
    c.need(asked.len() == n + 4, format!("an answer with no text and no call is asked again 3 times: {} requests for {}", asked.len(), n + 4));
    c.need(asked[n..].windows(2).all(|w| messages(&w[0]) == messages(&w[1])), "each time it is the same request, with nothing added");
    let stored = history().await?.to_string();
    c.need(
        stored.contains("The answer held no text and no call, so the pass failed"),
        "the failed pass says why: its error row holds the text",
    );
    // across the run
    c.need(
        passes.iter().all(|t| {
            let b = t.body.clone().unwrap_or(json!({}));
            b["stream"] == true && b["model"] == MODEL && b.get("tools").is_none()
        }),
        "every request: streamed, the record's model, no `tools` array",
    );
    // 8: a call only announced is asked for, and runs; `done` ends the work
    m.script_about();
    let says = "I will look at the files now.";
    let look = send_text(FILES, &json!({"type": "reflect"}));
    let end = format!("The files are as they should be.\n{}", fantastic_e2e::ai::toolparse::done_text());
    m.reply_all(vec![says.to_string(), look.clone(), end.clone()]);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "Check the files."})).await?;
    c.need(!truthy(&out["error"]), format!("the third send is accepted: {}", short(&out, 200)));
    passes_at_least(m, n + 7, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chat settles after `done`");
    let asked = m.passes();
    c.need(asked.len() == n + 7, format!("the announcement, the question, the reply's pass, and none after `done`: {} requests for {}", asked.len(), n + 7));
    if let [.., said, about, reply] = asked.as_slice() {
        c.need(asks_with(said, about, says), "the question is the request before, unchanged, its answer and the note");
        c.need(last_user(reply).contains(&format!("{FILES} reflect")), format!("the added call ran: {:?}", cut(&last_user(reply), 160)));
    }
    let heads: Vec<String> = history().await?.as_array().into_iter().flatten().filter(|r| r["role"] == "assistant").filter_map(|r| r["head"].as_str().map(str::to_string)).collect();
    c.need(heads.iter().filter(|h| h.starts_with(says)).count() == 1 && heads.last().is_some_and(|h| h.starts_with("The files are")), format!("both answers are one in the store, then the last: {:?}", heads.iter().rev().take(3).collect::<Vec<_>>()));
    let mut probes: Vec<String> = m.requests().iter().filter(|r| !matches!(r.kind, Kind::Pass | Kind::About)).map(|r| r.path.clone()).collect();
    probes.sort();
    probes.dedup();
    c.need(probes.is_empty(), format!("nothing read from the server (every field set): {probes:?}"));
    Ok(())
}
