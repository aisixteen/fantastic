//! kernel/autofold — autofold (#556) under the context machine (#868) against a SCRIPTED model. NO MODEL.
//!
//! Why whole product: the fold cycle is checked on the bytes of the requests a live HTTP model server receives, with a real file_bridge reply folding through the packaged host.
//!
//! A local OpenAI-compatible server plays the model; the kernel's own AI agent (an
//! `ai_chat.tools` chat naming a `vllm_backend` provider) on
//! the PACKAGED rust host runs the chains, driven through `web_rest`,
//! next to a `file_bridge` agent (`files`) holding an 80 kB file. No byte of a sent request
//! changes (#868): a large reply is folded, with its summary, from the first request that
//! carries it, and the store keeps it whole; a recall arrives as a new row, whole, and is
//! never refolded.
//!
//!   P1. the AI reads the file (thought, then a `read` call): request 2 carries the read reply
//!       folded, with its summary, and no body; the store holds it whole; the AI answers `done`;
//!   P2. the next send: the read reply is its tag line and the default type's `<folded …/>`
//!       marker with its summary (no head preview), and both thoughts are `<thought …/>` markers on user-side messages (none of
//!       their text, no assistant message holds one); the AI then recalls row B by id and the
//!       recall reply carries the body whole;
//!   P2b. map-once: the read reply's marker in that request is the type's template
//!       (`res/texts/marker_folded_reply_kept.txt`) filled with the stored row's facts, byte for
//!       byte, its unfold call naming row B;
//!   P3. after the next answer the recall reply is never refolded: the recalled body is still
//!       whole in the request, and the store row B is still whole;
//!   P4. a malformed answer after thinking (a call in a foreign form, its call tag, and 50 closers) is
//!       re-asked inside its pass (#766): request 2 is request 1's messages unchanged, then the
//!       attempt as written, without its thought, and the report; the store keeps the attempt
//!       and its report;
//!   P5. the next request holds what the failed attempt said, not its call, report or thought
//!       (#1333).

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, passes_at_least};
use fantastic_e2e::lines::{all};
use fantastic_e2e::fixtures::{provider};
use fantastic_e2e::mocks::{Mock, Request, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "autofold", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const AI: &str = "ai";
const FILES: &str = "files";
const PROV: &str = "ai_prov";
const MODEL: &str = "mock-scripted";
const B90: Duration = Duration::from_secs(90);

/// the default type's marker templates (map-once)
const TEMPLATES: &str = "src/lib/rust/crates/fantastic-ai/src/model_format/res/texts";

/// A value as one quoted attribute of the default type's notation.
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;"))
}

/// A marker template filled as the map fills it: `{self}`, every fact as `{k}` and,
/// quoted, as `{k_q}`, one pass; its trailing newline dropped.
fn fill(repo: &Path, name: &str, own: &str, facts: &[(&str, String)]) -> Result<String> {
    let raw = std::fs::read_to_string(repo.join(TEMPLATES).join(name))?;
    let text = raw.strip_suffix('\n').unwrap_or(&raw);
    let mut vals: HashMap<String, String> = HashMap::new();
    vals.insert("self".into(), own.to_string());
    vals.insert("self_q".into(), quote(own));
    for (k, v) in facts {
        vals.insert((*k).to_string(), v.clone());
        vals.insert(format!("{k}_q"), quote(v));
    }
    let (mut out, mut i) = (String::new(), 0);
    while let Some(off) = text[i..].find('{') {
        let j = i + off;
        out.push_str(&text[i..j]);
        let key = text[j + 1..].find('}').map(|e| &text[j + 1..j + 1 + e]);
        match key.and_then(|k| vals.get(k).map(|v| (k, v))) {
            Some((k, v)) => {
                out.push_str(v);
                i = j + 1 + k.len() + 1;
            }
            None => {
                out.push('{');
                i = j + 1;
            }
        }
    }
    out.push_str(&text[i..]);
    Ok(out)
}

fn messages_of(p: &Request) -> Vec<Value> {
    p.body.as_ref().and_then(|b| b["messages"].as_array().cloned()).unwrap_or_default()
}

fn blob(p: &Request) -> String {
    Value::Array(messages_of(p)).to_string()
}

fn pys(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        other => other.to_string(),
    }
}

fn user_texts(p: &Request) -> Vec<String> {
    messages_of(p).iter().filter(|m| m["role"] == "user").map(|m| pys(&m["content"])).collect()
}

fn bytes_of(r: &Value) -> f64 {
    r["bytes"].as_f64().unwrap_or(0.0)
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

async fn run(hk: &HostKernel, m: &Mock, c: &mut Checks, label: &str, text: &str, want: usize) -> Result<Vec<Request>> {
    let out = hk.send(AI, json!({"type": "send", "client_id": "cli", "text": text})).await?;
    c.need(!truthy(&out["error"]), format!("{label}: the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, want, B90).await;
    c.need(idle(hk, &[AI], B90).await?, format!("{label}: the chain settles"));
    // an ABSENCE window: no event says nothing more came, so a short beat is the check
    tokio::time::sleep(Duration::from_millis(500)).await;
    let passes = m.passes();
    c.need(passes.len() == want, format!("{label}: {want} requests: {}", passes.len()));
    Ok(passes)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let m = Mock::thinking(MODEL).await?;
    let work = oslayer::mkdtemp("e2e-autofold-")?;
    std::fs::create_dir_all(work.join("files"))?;
    // 100 lines of 800 characters: the `read` reply (default 200 lines) is over 64,000.
    let big: String = (1..=100).map(|n| format!("L{n:03} {}\n", "x".repeat(795))).collect();
    std::fs::write(work.join("files/big.txt"), big)?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let mut c = Checks::new();
    let out = steps(&ctx.repo, &hk, &m, &mut c).await;
    hk.close().await;
    m.stop();
    let _ = std::fs::remove_dir_all(&work);
    if let Some(msg) = out? {
        return Ok(Outcome::of(false, format!("{}: {msg}", ctx.runtime)));
    }
    Ok(c.outcome(&ctx.runtime))
}

/// `Some(note)` is an early failed verdict (nothing to go on with).
async fn steps(repo: &Path, hk: &HostKernel, m: &Mock, c: &mut Checks) -> Result<Option<&'static str>> {
    let token = format!("E141-{}", fantastic_e2e::ws::token("t"));
    let cut = format!("<think>CUT-{token}</think>Sending it.\n{}\n{}", fantastic_e2e::ai::grammar::xml_open("send"), "</call>\n".repeat(50));
    let read = send_text(FILES, &json!({"type": "read", "path": "big.txt"}));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FILES, "root": "files", "allow": ["."]}))
        .await?;
    c.need(rec["id"] == FILES, format!("create {FILES}: {}", short(&rec, 200)));
    // a provider (the vllm_backend) and the chat (ai_chat.tools) naming it:
    // a `send` to a provider is refused (#521)
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": PROV,
                       "endpoint": m.url(), "model": MODEL, "context_window": 262144, "kv_slots": 4,
                       "kv_overflow": "evict", "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV, format!("create {PROV}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": AI,
                       "provider_id": PROV, "model": MODEL, "context_window": 262144,
                       "memory_store_id": "memory", "can": {"memory": all(), FILES: all(), PROV: provider()}}))
        .await?;
    c.need(rec["id"] == AI, format!("create {AI}: {}", short(&rec, 200)));

    // ── P1 · the read reply is folded, with its summary, from its first send (#868) ──
    m.reply(&[&format!("<think>PLAN-{token}</think>Reading.\n{read}"), &format!("<think>SEEN-{token}</think>Got it.")]);
    let passes = run(hk, m, c, "P1", "read big.txt", 2).await?;
    c.need(passes.len() > 1 && user_texts(&passes[1]).last().is_some_and(|t| t.contains("<folded id=") && t.contains(fantastic_e2e::mocks::TASK_SUMMARY) && !t.contains("L100 ")),
           "P1: request 2 carries the read reply folded, with its summary, no body");
    let big: Vec<Value> = history(hk).await?.into_iter().filter(|r| r["role"] == "user" && bytes_of(r) > 64000.0).collect();
    c.need(big.len() == 1,
           format!("P1: the store holds the read reply whole: {:?}",
                   history(hk).await?.iter().map(|r| r["bytes"].to_string()).collect::<Vec<_>>()));
    if big.is_empty() {
        return Ok(Some("no large row to fold"));
    }
    let b = pys(&big[0]["id"]);

    // ── P2 · folded in the next request; recall by id gives it back ───────
    m.clear();
    m.reply(&[
        &send_text(AI, &json!({"type": "recall", "id": b.parse::<i64>().unwrap_or(0)})),
        "Noted.",
    ]);
    let passes = run(hk, m, c, "P2", "next", 2).await?;
    let seen = passes.first().map(blob).unwrap_or_default();
    let users = passes.first().map(user_texts).unwrap_or_default();
    c.need(users.iter().any(|t| t.contains(&format!("<folded id=\"{b}\" verb=\"read\" from=\"{FILES}\""))),
           "P2: request 1 shows the read reply as its marker");
    c.need(users.iter().map(|t| t.matches("<thought id=").count()).sum::<usize>() == 2,
           "P2: request 1 shows both thoughts as markers on user-side messages");
    c.need(passes.first().map(messages_of).unwrap_or_default().iter()
               .filter(|x| x["role"] == "assistant").all(|x| !pys(&x["content"]).contains("<thought id=")),
           "P2: no assistant message holds a marker");
    c.need(!seen.contains(&format!("PLAN-{token}")) && !seen.contains(&format!("SEEN-{token}")) && !seen.contains("L100 "),
           "P2: request 1 holds no thought text and no body");
    let last = passes.get(1).map(user_texts).and_then(|u| u.last().cloned()).unwrap_or_default();
    c.need(last.contains(" ai recall") && last.contains("L100 "), "P2: request 2 carries the recalled row whole");

    // ── P2b · the marker is the type's template (map-once) ────────────────
    let held = hk.send(AI, json!({"type": "rows", "limit": 500})).await?;
    let held = held["rows"].as_array().cloned().unwrap_or_default();
    let row = held.iter().find(|r| pys(&r["id"]) == b).cloned().unwrap_or(json!({}));
    let content = if truthy(&row["content"]) { pys(&row["content"]) } else { String::new() };
    let (tag_line, rest) = content.split_once('\n').unwrap_or((&content, ""));
    let head: String = rest.split('\n').next().unwrap_or("").trim().chars().take(120).collect();
    let want = fill(repo, "marker_folded_reply_kept.txt", AI, &[
        ("tag_line", tag_line.to_string()),
        ("id", b.clone()),
        ("agent", FILES.to_string()),
        ("verb", "read".to_string()),
        ("tokens", rest.chars().count().div_ceil(4).to_string()),
        ("head", head),
        ("what", String::new()),
        ("kept", fantastic_e2e::mocks::TASK_SUMMARY.to_string()),
    ])?;
    c.need(!content.is_empty() && users.iter().any(|t| t.contains(&want)),
           format!("P2b: the read reply's marker is the template, byte for byte: {:?}", want.chars().take(160).collect::<String>()));
    c.need(want.contains(&(format!("\"id\":{b}") + "}}")), "P2b: its unfold call is `recall` with row B's id");

    // ── P3 · the recall reply stays whole after the next answer (#868) ────
    m.clear();
    m.reply(&[DONE]);
    let passes = run(hk, m, c, "P3", "again", 1).await?;
    let seen = passes.first().map(blob).unwrap_or_default();
    c.need(!passes.first().map(user_texts).unwrap_or_default().iter()
               .any(|t| t.contains(&format!("verb=\"recall\" from=\"{AI}\""))),
           "P3: the recall reply is never refolded");
    c.need(seen.contains("L100 "), "P3: the recalled body is still whole in the request");
    c.need(history(hk).await?.iter().any(|r| pys(&r["id"]) == b && bytes_of(r) > 64000.0), "P3: the store row is still whole");

    // ── P4 · a malformed answer is re-asked inside its pass (#766) ────────
    m.clear();
    m.reply(&[&cut, DONE]);
    let passes = run(hk, m, c, "P4", "cut it", 2).await?;
    let pairs: Vec<Vec<(Value, Value)>> = passes.iter()
        .map(|t| messages_of(t).iter().map(|x| (x["role"].clone(), x["content"].clone())).collect()).collect();
    let empty: Vec<(Value, Value)> = Vec::new();
    let (p0, p1) = (pairs.first().unwrap_or(&empty), pairs.get(1).unwrap_or(&empty));
    c.need(p1.len() == p0.len() + 2 && p1[..p1.len().saturating_sub(2)] == p0[..],
           "P4: request 2 is the re-ask: request 1's messages unchanged, then one pair");
    let att = if p1.len() >= 2 { pys(&p1[p1.len() - 2].1) } else { String::new() };
    let rpt = if p1.len() >= 2 { pys(&p1[p1.len() - 1].1) } else { String::new() };
    c.need(p1.len() >= 2 && p1[p1.len() - 2].0 == "assistant" && att.starts_with(&format!("Sending it.\n{}", fantastic_e2e::ai::grammar::xml_open("send"))),
           format!("P4: the re-ask pair holds the attempt as written: {:?}", att.chars().take(120).collect::<String>()));
    c.need(p1.last().is_some_and(|p| p.0 == "user") && rpt.starts_with("[malformed call — nothing ran]"),
           format!("P4: the re-ask's last user message is the report: {:?}", rpt.chars().take(120).collect::<String>()));
    c.need(!passes.get(1).map(blob).unwrap_or_default().contains(&format!("CUT-{token}")),
           "P4: the failed attempt's thought is not in the re-ask");
    let hist = history(hk).await?;
    let heads_bad = hist.iter().filter(|r| r["role"] == "assistant").any(|r| { let h = pys(&r["head"]); h.contains("Sending it.") })
        && hist.iter().any(|r| pys(&r["head"]).contains("[malformed call"));
    c.need(heads_bad, "P4: the store keeps the failed attempt and its report");

    // ── P5 · the next request holds what the failed attempt said and no more ──
    m.clear();
    m.reply(&[DONE]);
    let passes = run(hk, m, c, "P5", "after", 1).await?;
    let seen = Value::Array(passes.first().map(messages_of).unwrap_or_default().into_iter().filter(|x| x["role"] != "system").collect()).to_string();
    // CORRECTED (#1333): a right answer followed, so the wrong call and its report are out and
    // what the attempt said stays; its thought was never sent
    let call = json!(fantastic_e2e::ai::grammar::xml_open("send")).to_string();
    c.need(seen.contains("Sending it.") && !seen.contains(call.trim_matches('"')) && !seen.contains("[malformed call") && !seen.contains(&format!("CUT-{token}")),
           "P5: the next request holds what the failed attempt said, not its call, its report or its thought");
    Ok(None)
}
