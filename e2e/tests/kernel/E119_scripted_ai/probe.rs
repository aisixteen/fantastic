//! kernel/scripted_ai — an AI agent's call loop against a SCRIPTED model. NO MODEL.
//!
//! A local OpenAI-compatible server (the vLLM mock with its thought channel
//! `reasoning_content`) plays the model; the kernel's own `ai_chat.tools` chat
//! (ai_core), completing through a `vllm_backend` provider, on the PACKAGED rust host
//! runs the chain, every call from the test through `web_rest`. Tool calling is the
//! prompt-taught `<call name>` tag grammar — the request carries no `tools`. Every
//! field the backend needs is SET, so nothing is read from the server.
//!
//! The script, one model answer per request:
//!
//!   1. `<call name="send">` → `reflect` on the root: dispatched; its result comes back
//!      as the NEXT request's last user message, carrying the root's id and NOT its guid;
//!   2. a `write` to a file_bridge, `bytes` verbatim: the file lands on disk with exactly
//!      those bytes; the next request carries the `write` reply;
//!   - 3-5 are ONE pass, re-asked inside it (#766: at most 3 attempts):
//!   3. attempt 1, a call written WRONG: fails at the first foreign tag, nothing runs;
//!      request 4 is the RE-ASK with the compiler-style report;
//!   4. attempt 2, an envelope with text outside a tag: not dispatched; request 5 is
//!      request 4's messages, then this attempt and its fault;
//!   5. attempt 3, a call INSIDE the thought and a real call in the answer: accepted;
//!      the thought's call is not dispatched; nothing of attempts 1 and 2 is stored;
//!   - 6-7 are ONE pass (#795): 6. an answer with no call, re-asked inside the pass;
//!   7. a plain answer + `done`: the chain ends.
//!
//! Across the run: every request is a streamed chat completion naming the record's
//! model, with no `tools` array; the backend made no `/models` or `/metrics` probe.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{content_text, idle, last_user, messages, passes_at_least};
use fantastic_e2e::lines::{all, call, ROOT};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Kind, Mock};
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

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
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
        format!("Looking around first.\n<call name=\"send\">\n<routing><target_id>{root}</target_id></routing>\n<payload><type>reflect</type>\n<tree>none</tree></payload>\n</call>"),
        // 2 · a file write, bytes verbatim
        format!("<call name=\"send\">\n<routing><target_id>{FILES}</target_id></routing>\n<payload><type>write</type>\n<path>out.txt</path>\n<bytes>{token}\n\"quoted\" & <raw></bytes></payload>\n</call>"),
        // 3 · attempt 1 of one pass: a call written wrong
        "I will write it.\n<tool_call><function=call name=\"send\"><target_id>files</target_id><type>write</type><path>bad.txt</path></function></tool_call>".to_string(),
        // 4 · attempt 2: an envelope with text outside a tag
        format!("<call name=\"send\">oops<routing><target_id>{FILES}</target_id></routing><payload><type>reflect</type></payload></call>"),
        // 5 · attempt 3: a call inside the thought, a real one in the answer
        format!("<think>I could run <call name=\"send\"><routing><target_id>{FILES}</target_id></routing><payload><type>write</type><path>think.txt</path><bytes>x</bytes></payload></call> but I will not.</think>Thinking it over.\n<call name=\"send\"><routing><target_id>{FILES}</target_id></routing><payload><type>reflect</type></payload></call>"),
        // 6 · attempt 1 of the next pass: prose only
        "Let me look at that reply first.".to_string(),
        // 7 · a plain answer, and the chain ends
        "All finished: the file is written.\n<call name=\"done\"></call>".to_string(),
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
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": PROV, "endpoint": m.url(),
                       "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                       "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let mut can_ai = can.as_object().cloned().unwrap_or_default();
    can_ai.insert(PROV.into(), provider());
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI, "provider_id": PROV,
                       "model": MODEL, "max_tokens": 8192, "context_window": 262144, "memory_store_id": "memory",
                       "can": Value::Object(can_ai)}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    m.reply_all(script.clone());
    let out = hk.send(AI, json!({"type": "send", "text": format!("Write {token} to out.txt.")})).await?;
    c.need(!truthy(&out["error"]), format!("the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, n, Duration::from_secs(60)).await;
    c.need(idle(hk, &[AI], Duration::from_secs(60)).await?, "the chain settles (no AI task left in `ps`)");
    let passes = m.passes();
    for (i, t) in passes.iter().enumerate() {
        let lu = cut(&last_user(t), 400);
        println!("  ── request {} : last user message ──\n{}", i + 1, lu.lines().map(|l| format!("     {l}")).collect::<Vec<_>>().join("\n"));
    }
    c.need(passes.len() == n, format!("one request per scripted answer, none after `done`: {} for {n}", passes.len()));
    let mut u: Vec<String> = passes.iter().map(last_user).collect();
    u.resize(n.max(u.len()), String::new());

    // 1 → 2
    *req2 = u[1].clone();
    c.need(
        u[1].contains("[reply to ") && u[1].contains(&format!("{root} reflect")) && u[1].contains(&format!("<id>{root}</id>")),
        format!("request 2 carries the root's reflect reply (its id): {:?}", cut(&u[1], 200)),
    );
    // 2 → 3
    let body = std::fs::read(work.join("files/out.txt")).ok();
    c.need(
        body.as_deref() == Some(format!("{token}\n\"quoted\" & <raw>").as_bytes()),
        format!("the write landed verbatim: {body:?}"),
    );
    c.need(
        u[2].contains("[reply to ") && u[2].contains(&format!("{FILES} write")),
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
        u[3].contains("[malformed call — nothing ran] line 2, col 12") && u[3].contains("^~") && u[3].contains("write it as:") && u[3].contains("<call name=\"send\">"),
        format!("request 4 carries the compiler-style report: {:?}", cut(&u[3], 200)),
    );
    c.need(
        msgs[3].len() == msgs[2].len() + 2 && msgs[3][..msgs[3].len().saturating_sub(2)] == msgs[2][..],
        "request 4 is the re-ask: request 3's messages unchanged, then one pair",
    );
    let reask1 = if msgs[3].len() >= 2 { msgs[3][msgs[3].len() - 2].clone() } else { (String::new(), json!("")) };
    c.need(
        reask1.0 == "assistant" && content_text(&reask1.1).starts_with("I will write it.\n<tool_call>"),
        format!("request 4's re-ask pair holds attempt 1 as written: {:?}", cut(&content_text(&reask1.1), 120)),
    );
    c.need(!json!(msgs[3]).to_string().contains("bad.txt"), "attempt 1 is read no further than its first foreign tag: nothing after it is quoted");
    c.need(u[4].contains("call NOT dispatched: text outside a tag (`oops`)"), "request 5 carries the broken envelope's fault");
    c.need(
        msgs[4].len() == msgs[3].len() + 2
            && msgs[4][..msgs[4].len() - 2] == msgs[3][..]
            && msgs[4][msgs[4].len() - 2].0 == "assistant"
            && content_text(&msgs[4][msgs[4].len() - 2].1).contains("oops"),
        "request 5 is the second re-ask: request 4's messages, then attempt 2 and its fault",
    );
    // 5 → 6
    c.need(!work.join("files/think.txt").exists(), "a call inside the thought was not dispatched");
    let gone = ["I will write it.", "<tool_call>", "oops", "[malformed call", "text outside a tag"];
    let later = json!(msgs[5.min(msgs.len())..passes.len().max(5.min(msgs.len()))]
        .iter()
        .map(|r| r.iter().filter(|x| x.0 != "system").collect::<Vec<_>>())
        .collect::<Vec<_>>())
    .to_string();
    let hit: Vec<&str> = gone.iter().copied().filter(|g| later.contains(g)).collect();
    c.need(hit.is_empty(), format!("no request after the accepted attempt holds attempt 1, attempt 2 or a report: {hit:?}"));
    let stored = history().await?.to_string();
    let hit: Vec<&str> = gone.iter().copied().filter(|g| stored.contains(g)).collect();
    c.need(hit.is_empty(), format!("the store holds neither failed attempt nor a report: {hit:?}"));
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
        u[5].contains("[reply to ") && u[5].contains(&format!("{FILES} reflect")),
        format!("request 6 carries the reflect reply of the accepted attempt: {:?}", cut(&u[5], 160)),
    );
    // 6 → 7
    c.need(u[6].starts_with("[no call was dispatched]"), format!("request 7 carries the no-call report: {:?}", cut(&u[6], 160)));
    c.need(
        msgs[6].len() == msgs[5].len() + 2
            && msgs[6][..msgs[6].len() - 2] == msgs[5][..]
            && msgs[6][msgs[6].len() - 2] == ("assistant".to_string(), json!("Let me look at that reply first.")),
        "request 7 is the re-ask: request 6's messages, then the answer and the report",
    );
    c.need(!history().await?.to_string().contains("Let me look at that reply first."), "the call-less answer is not stored");
    // across the run
    c.need(
        passes.iter().all(|t| {
            let b = t.body.clone().unwrap_or(json!({}));
            b["stream"] == true && b["model"] == MODEL && b.get("tools").is_none()
        }),
        "every request: streamed, the record's model, no `tools` array",
    );
    let mut probes: Vec<String> = m.requests().iter().filter(|r| r.kind != Kind::Pass).map(|r| r.path.clone()).collect();
    probes.sort();
    probes.dedup();
    c.need(probes.is_empty(), format!("nothing read from the server (every field set): {probes:?}"));
    Ok(())
}
