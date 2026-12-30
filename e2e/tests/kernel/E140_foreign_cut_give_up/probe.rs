//! kernel/foreign_cut_give_up — the call checker on the FINISHED answer and its retries
//! inside the pass (#766), against a SCRIPTED model. NO MODEL.
//!
//! Why whole product: the call checker's retries are read in the requests a live model server receives on the packaged host, for an AI and the boss it hands text to.
//!
//! A local OpenAI-compatible server plays the model (two: `m` for the AI, `mb` for the
//! BOSS it hands its text to); the kernel's own AI agents (`ai_chat.tools` chats naming a
//! `vllm_backend` provider, #521) on the PACKAGED rust host run the chains, driven through
//! `web_rest`.
//!
//!   A. the BOSS asks the AI (`inquiry`); the model writes a foreign call tag
//!      (a call tag of our XML twin in a foreign form, followed by a loop of closers) on every attempt: each
//!      attempt fails at the tag and is re-asked inside the same pass (request k+1 is
//!      request 1's messages plus one `{attempt as written, report}` pair per failed
//!      attempt, the report `[malformed call — nothing ran]`); after exactly
//!      `1 + CALL_RETRIES` = 3 attempts (`constants.rs` `CALL_RETRIES = 2`) the harness
//!      stops the pass — no 4th request though the script holds more — and stores
//!      the pass's call `{"name":"stop","arguments":{"reason":…}}` with the reason
//!      `res/texts/stop_reason.txt` filled with 3; no attempt and no loop is stored;
//!      the BOSS, the sender, is told that reason;
//!   B. nine passes in a row that each fail twice and then answer with a real call,
//!      then a pass that fails twice and ends with no call: no count runs across passes
//!      — 30 requests, no stop; each later pass's first request holds what the
//!      earlier passes' failed attempts said, without their calls and reports, for a right answer
//!      followed them (#1333); the first request shows A's stored stop call;
//!   C. a malformed answer after thinking: its re-ask holds the attempt, not the
//!      thought; the stored row is the accepted attempt's, with its own thinking
//!      (`has_thinking`); the failed attempt and its report are kept;
//!   D. the BOSS asks the AI again and the AI answers in plain text, with no
//!      `inquiry_answer` call (#1359): the text ends the AI's work, one request, no
//!      reminder; it is the AI's stored answer and nothing of it reaches the BOSS.

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, last_user, passes_at_least};
use fantastic_e2e::lines::{all, call, ROOT};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Mock, Request};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "foreign_cut_give_up", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
const BOSS: &str = "boss";
const MODEL: &str = "mock-scripted";
const DONE: &str = "finished";
const ATTEMPTS: usize = 3; // 1 + CALL_RETRIES (src/lib/rust/crates/fantastic-ai/src/constants.rs)
const REPORT: &str = "[malformed call — nothing ran]";
const B90: Duration = Duration::from_secs(90);

/// What marks a failed attempt in the transcript.
const ATTEMPT: &str = "Sending it.";

/// A call in a foreign form, then a loop of closers: every attempt fails at the tag.
fn foreign() -> String {
    format!("{ATTEMPT}\n{}{}", fantastic_e2e::ai::grammar::xml_open("send"), "</call>\n".repeat(400))
}

fn stop_reason() -> String {
    // res/texts/stop_reason.txt filled with ATTEMPTS
    format!("{ATTEMPTS} attempts in a row wrote malformed calls, so the harness stopped the pass.")
}

/// A value as text: a string as is, null as `None`, anything else as its JSON.
fn pys(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        other => other.to_string(),
    }
}

fn pairs(t: &Request) -> Vec<(Value, Value)> {
    t.body.as_ref().and_then(|b| b["messages"].as_array().cloned()).unwrap_or_default()
        .iter().map(|x| (x["role"].clone(), x["content"].clone())).collect()
}

/// A request's messages without the system block, as text.
fn convo(t: &Request) -> String {
    let ms: Vec<Value> = t.body.as_ref().and_then(|b| b["messages"].as_array().cloned()).unwrap_or_default()
        .into_iter().filter(|x| x["role"] != "system").collect();
    Value::Array(ms).to_string()
}

/// Requests first+1 .. first+n-1 are re-asks of request `first`: its messages unchanged,
/// then one {assistant: attempt, user: report} pair per failed attempt.
fn reasked(passes: &[Request], first: usize, n: usize) -> bool {
    if passes.len() < first + n {
        return false;
    }
    let base = pairs(&passes[first]);
    for k in 1..n {
        let got = pairs(&passes[first + k]);
        if got.len() != base.len() + 2 * k || got[..base.len()] != base[..] {
            return false;
        }
        for j in 0..k {
            let (a, r) = (&got[base.len() + 2 * j], &got[base.len() + 2 * j + 1]);
            if a.0 != "assistant" || !pys(&a.1).contains(ATTEMPT) || r.0 != "user" || !pys(&r.1).starts_with(REPORT) {
                return false;
            }
        }
    }
    true
}

async fn history(hk: &HostKernel) -> Result<Vec<Value>> {
    let h = hk.send(AI, json!({"type": "history", "limit": 500})).await?;
    for k in ["rows", "history", "messages"] {
        if truthy(&h[k]) {
            return Ok(h[k].as_array().cloned().unwrap_or_default());
        }
    }
    Ok(Vec::new())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::thinking(MODEL).await?;
    let mb = Mock::thinking(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-foreign-cut-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&hk, &m, &mb, &mut c).await;
    hk.close().await;
    m.stop();
    mb.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, m: &Mock, mb: &Mock, c: &mut Checks) -> Result<()> {
    let token = fantastic_e2e::ws::token("E140");
    let root = hk.root_id.clone();
    let stop_reason = stop_reason();
    // the stored row is our `stop` call as JSON (dialect `render_one`); the history digest's
    // `head` caps at 120 code points (verbs.rs `digest`), which this prefix fits
    let stop_head = format!("{{\"name\":\"stop\",\"arguments\":{{\"reason\":\"{stop_reason}");
    let foreign = foreign();
    let ask = send_text(AI, &json!({"type": "inquiry", "text": "go A"}));
    let reflect = format!("Looking around.\n{}", send_text(&root, &json!({"type": "reflect", "tree": "none"})));
    // AI first; its line on BOSS is written once BOSS exists
    let ai_can = json!({"memory": all(), ROOT: call(&["reflect"]), "ai_prov": provider()});
    let boss_can = json!({"memory": all(), AI: call(&["inquiry"])});
    for (aid, pv, mock, can) in [(AI, "ai_prov", m, &ai_can), (BOSS, "boss_prov", mb, &boss_can)] {
        // a provider (the vllm_backend) and the chat (ai_chat.tools) naming it:
        // a `send` to a provider is refused (#521)
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": pv,
                           "kv_slots": 4, "kv_overflow": "evict", "can": {"memory": all()},
                           "endpoint": mock.url(), "model": MODEL, "context_window": 262144,
                           "memory_store_id": "memory"}))
            .await?;
        c.need(rec["id"] == pv, format!("create {pv}: {}", short(&rec, 200)));
        let mut lines = can.as_object().cloned().unwrap_or_default();
        lines.insert(pv.into(), provider());
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": aid,
                           "provider_id": pv, "model": MODEL, 
                           "context_window": 262144, "memory_store_id": "memory", "can": lines}))
            .await?;
        c.need(rec["id"] == aid, format!("create {aid}: {}", short(&rec, 200)));
    }
    let mut ai_lines: Map<String, Value> = ai_can.as_object().cloned().unwrap_or_default();
    ai_lines.insert(BOSS.into(), call(&["send"]));
    let r = hk.send(&root, json!({"type": "update_agent", "id": AI, "can": ai_lines})).await?;
    c.need(r["updated"] == true, format!("AI's line on BOSS: {}", short(&r, 200)));

    // ── A · three failed attempts: the harness stops the pass ─────────────
    m.reply_all(std::iter::repeat_n(foreign.clone(), 12));
    mb.reply(&[&ask, DONE, DONE]);
    let out = hk.send(BOSS, json!({"type": "send", "client_id": "cli", "text": "go A"})).await?;
    c.need(!truthy(&out["error"]), format!("the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, ATTEMPTS, B90).await;
    c.need(idle(hk, &[AI, BOSS], B90).await?, "A: the chains settle");
    tokio::time::sleep(Duration::from_secs(1)).await; // an ABSENCE window: no event says nothing more came, so a short beat is the check
    let passes = m.passes();
    c.need(passes.len() == ATTEMPTS, format!("A: exactly {ATTEMPTS} requests, none after the harness stop: {}", passes.len()));
    c.need(reasked(&passes, 0, ATTEMPTS),
           "A: requests 2-3 are re-asks of request 1 inside the pass, one pair per failed attempt, each report the malformed-call report");
    c.need(passes.iter().all(|t| pairs(t).iter().filter(|p| p.0 == "assistant").all(|p| pys(&p.1).contains(ATTEMPT))),
           "A: each failed attempt is held as written in its re-ask pair");
    let hist = history(hk).await?;
    // THE ATTEMPTS STAY on a harness stop (owner, 2026-12-03): kept as `attempt` rows before it
    let rows: Vec<&Value> = hist.iter().filter(|r| r["role"] == "assistant" && r["kind"] != "attempt").collect();
    // a history head is capped (120 chars): it is the stop call's opening
    let head = rows.first().map(|r| pys(&r["head"]).trim_end_matches('…').to_string()).unwrap_or_default();
    c.need(rows.len() == 1 && head.chars().count() >= 40 && (head.starts_with(&stop_head) || stop_head.starts_with(&head)),
           format!("A: the one stored assistant row is the harness's stop call: {:?}",
                   rows.iter().map(|r| pys(&r["head"]).chars().take(120).collect::<String>()).collect::<Vec<_>>()));
    c.need(hist.iter().any(|r| r["kind"] == "attempt" && pys(&r["head"]).contains(ATTEMPT))
               && hist.iter().any(|r| r["kind"] == "attempt" && pys(&r["head"]).contains(REPORT))
               && !hist.iter().any(|r| r["kind"] != "attempt" && { let h = pys(&r["head"]); h.contains(ATTEMPT) || h.contains(REPORT) }),
           "A: the failed attempts and their reports are kept as attempt rows, nowhere else");
    let mb_users: Vec<String> = mb.passes().iter().map(last_user).collect();
    c.need(mb_users.iter().any(|u| u.contains(&stop_reason)),
           format!("A: the sender (BOSS) was told the stop reason: {:?}",
                   mb_users.iter().map(|u| u.chars().take(120).collect::<String>()).collect::<Vec<_>>()));
    let seen_a: Vec<Value> = hist.iter().map(|r| r["id"].clone()).collect();

    // ── B · nine retried passes in a row, then the end: no stop ────────────
    m.clear();
    mb.clear();
    let mut script: Vec<String> = Vec::new();
    for _ in 0..9 {
        script.extend([foreign.clone(), foreign.clone(), reflect.clone()]);
    }
    script.extend([foreign.clone(), foreign.clone(), DONE.to_string()]);
    m.reply_all(script);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "go B"})).await?;
    c.need(!truthy(&out["error"]), format!("B: the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, 30, B90).await;
    c.need(idle(hk, &[AI, BOSS], B90).await?, "B: the chain settles");
    tokio::time::sleep(Duration::from_secs(1)).await; // an ABSENCE window: no event says nothing more came, so a short beat is the check
    let passes = m.passes();
    c.need(passes.len() == 30, format!("B: exactly 30 requests (10 passes of 3 attempts): {}", passes.len()));
    c.need((0..10).all(|k| reasked(&passes, 3 * k, 3)), "B: in each pass requests 2-3 are re-asks of its first request");
    let firsts: Vec<String> = (0..10).filter(|k| passes.len() > 3 * k).map(|k| convo(&passes[3 * k])).collect();
    // CORRECTED (#1333): a right answer came since, so the wrong calls and the reports are out;
    // what the attempts said stays
    c.need(firsts.len() == 10 && firsts.iter().skip(1).all(|s| s.contains(ATTEMPT) && !s.contains("</call>") && !s.contains(REPORT)),
           "B: each later pass's first request holds what the earlier passes' failed attempts said, no wrong call and no report");
    c.need((1..10).filter(|k| passes.len() > 3 * k).all(|k| last_user(&passes[3 * k]).contains(fantastic_e2e::ai::header::header("reply"))),
           "B: each later pass starts from the reflect reply of the pass before");
    c.need(firsts.first().is_some_and(|f| f.contains(&stop_reason)), "B: request 1 shows A's stored stop call");
    let new_b: Vec<Value> = history(hk).await?.into_iter().filter(|r| !seen_a.contains(&r["id"])).collect();
    c.need(!new_b.iter().any(|r| pys(&r["head"]).starts_with("{\"name\":\"stop\"")), "B: no stop call was stored");
    c.need(!mb.passes().iter().any(|t| t.body.as_ref().is_some_and(|b| b.to_string().contains(&stop_reason))),
           "B: nobody was told of a stop");
    let mut seen_b = seen_a.clone();
    seen_b.extend(new_b.iter().map(|r| r["id"].clone()));

    // ── C · a malformed answer after thinking: re-asked, not stored ───────
    m.clear();
    mb.clear();
    m.reply(&[
        &format!("<think>PLAN-{token} then invoke</think>Sending it.\n{}", fantastic_e2e::ai::grammar::xml_open("send")),
        &format!("<think>KEEP-{token}</think>Done here."),
    ]);
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": "go C"})).await?;
    c.need(!truthy(&out["error"]), format!("C: the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, 2, B90).await;
    c.need(idle(hk, &[AI, BOSS], B90).await?, "C: the chain settles");
    let passes = m.passes();
    c.need(passes.len() == 2, format!("C: two requests: {}", passes.len()));
    c.need(reasked(&passes, 0, 2), "C: request 2 is the re-ask of request 1");
    if passes.len() > 1 {
        let msgs = passes[1].body.as_ref().map(|b| b["messages"].clone()).unwrap_or(json!([])).to_string();
        c.need(!msgs.contains(&token) && msgs.contains("Sending it."), "C: request 2 holds the failed attempt, not its thought");
    }
    let new_c: Vec<Value> = history(hk).await?.into_iter().filter(|r| !seen_b.contains(&r["id"])).collect();
    c.need(new_c.iter().any(|r| r["role"] == "assistant" && truthy(&r["has_thinking"]) && pys(&r["head"]).contains("Done here.")),
           "C: the stored assistant row is the accepted attempt's, with its thinking");
    c.need(new_c.iter().any(|r| pys(&r["head"]).contains("Sending it.")) && new_c.iter().any(|r| pys(&r["head"]).contains(REPORT)),
           "C: the failed attempt and its report are kept");

    // ── D · an inquiry answered in plain text: no reminder, the asker gets nothing (#1359) ──
    m.clear();
    mb.clear();
    let plain = format!("PLAIN-{token}: yes, ship it.");
    let ask_d = send_text(AI, &json!({"type": "inquiry", "text": "go D"}));
    m.reply(&[&plain, DONE]);
    mb.reply(&[&ask_d, DONE, DONE]);
    let out = hk.send(BOSS, json!({"type": "send", "client_id": "cli", "text": "ask D"})).await?;
    c.need(!truthy(&out["error"]), format!("D: the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, 1, B90).await;
    c.need(idle(hk, &[AI, BOSS], B90).await?, "D: the chains settle");
    tokio::time::sleep(Duration::from_secs(1)).await; // an ABSENCE window: no event says nothing more came, so a short beat is the check
    let passes = m.passes();
    c.need(passes.first().is_some_and(|t| { let u = last_user(t); u.contains("[inquiry from boss") && u.contains("go D") }),
           "D: the AI's request carries the inquiry and how it is answered");
    c.need(passes.len() == 1, format!("D: the plain answer ended the AI's work, with no reminder asked: {} requests", passes.len()));
    let newest = history(hk).await?.last().cloned().unwrap_or(Value::Null);
    c.need(newest["role"] == "assistant" && newest["kind"] != "attempt" && pys(&newest["head"]) == plain,
           format!("D: the plain answer is the AI's stored answer: {}", short(&newest, 200)));
    c.need(!mb.passes().iter().any(|t| t.body.as_ref().is_some_and(|b| b.to_string().contains(&format!("PLAIN-{token}")))),
           "D: the asker was sent nothing of the plain answer");
    Ok(())
}
