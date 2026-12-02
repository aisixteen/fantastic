//! kernel/fold_cache — the fold cycle under `caching` (#556, #571) against a SCRIPTED model. NO MODEL.
//!
//! PART B, `caching: provider_cache`: the whole cycle. Autofold (`Caching::folds`,
//! caching.rs:85-88; Rust history_view.rs:522-603):
//!
//!   {tag line}
//!   <folded id="{row id}" verb="{verb}" from="{agent}" tokens="{x}" head="{line}"/> unfold: <call …recall {row id}…>
//!   <folded id="{row id}" verb="recall" from="{agent}" recalled="id {N}" tokens="{x}"/> unfold: …
//!
//! (the default type's markers, `res/default/marker_folded_*.txt`, map-once)
//!
//! over AUTOFOLD_AT = 16000 tokens (64,000 chars); only an ANSWERED row folds. `recall` by
//! id: Rust verbs.rs:741. `grep` (query required, optional ids/limit/width): Rust
//! verbs.rs:60 + retrieval.rs:83-238; it returns {matches:[{id,line,text}], total,
//! truncated}. The cache mark (#571): `mark()` Rust caching.rs:182-219, set only when
//! `caching.marks()` (Rust agent_loop.rs:252-256), carried by `render_for_model`
//! (Rust agent_loop.rs:120-134). The anthropic plug forwards it (Rust
//! fantastic-anthropic-backend lib.rs): a marked row's last block carries
//! cache_control {"type":"ephemeral"}, a marked system message becomes `system: [{…, cache_control}]`.
//! The vllm and ollama plugs strip the flag from the wire (#669), so Part B runs the marked chat
//! (`ai_chat.tools`) on an `anthropic_backend` provider and the Anthropic mock (the key is a mock
//! key in the creds store's env backend; only that provider holds a `get` line on `creds`).
//!
//! A test-only folder bundle `bigdoc` (written at runtime, as E117) supplies one verb doc over
//! 64,000 chars, read by `reflect bigdoc_1 part=docs tier=detailed` on an instance (no stock docs
//! reply is that large). A `reflect` reply never folds (history_view.rs `block_folds`: whole
//! state, superseded instead): it stays whole in every later request, while the read reply and
//! the recall reply fold.
//!
//! The AIs reach `files`, `memory` and `bigdoc_1` by their own `can` lines; an AI with no
//! line on `creds` gets the unknown answer from it.

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::{idle, passes_at_least};
use fantastic_e2e::lines::{all, call as line_call};
use fantastic_e2e::fixtures::{get, provider};
use fantastic_e2e::mocks::{Mock, Request, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "fold_cache", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const HELPER: &str = "src/lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py";
const AI_A: &str = "ai_a";
const AI_B: &str = "ai_b";
const FILES: &str = "files";
const PROV_A: &str = "prov_a";
const PROV_B: &str = "prov_b";
const MODEL: &str = "mock-scripted";
const BUNDLE: &str = "bigdoc";
const VERB: &str = "survey";
const BIGDOC: &str = "bigdoc_1"; // the instance whose docs the AIs reflect
const KEY_VAR: &str = "E2E_MOCK_KEY";
const B90: Duration = Duration::from_secs(90);

fn doc(docword: &str) -> String {
    let body: String = (1..=90).map(|n| format!("S{n:03} {}\n", "y".repeat(775))).collect();
    format!("args: none ({docword}). Returns the survey.\n\n{body}")
}

fn write_bundle(repo: &Path, work: &Path, docword: &str) -> Result<()> {
    let folder = work.join(".fantastic/bundles").join(BUNDLE);
    std::fs::create_dir_all(&folder)?;
    std::fs::copy(repo.join(HELPER), folder.join("fantastic_agent.py"))?;
    std::fs::write(
        folder.join("agent.py"),
        "import fantastic_agent as fa\n\ndef survey(p):\n    return {'ok': True}\n\nfa.serve({'survey': survey})\n",
    )?;
    let y = json!({"base": "py_agent", "sentence": "The big-doc test agent.", "command": [fantastic_e2e::kernel_fx::pyexec::python()?, "agent.py"],
                   "verbs": {VERB: {"doc": doc(docword), "schema": {"type": "object", "properties": {}}}}});
    std::fs::write(folder.join("bundle.yaml"), serde_yaml::to_string(&y)?)?;
    Ok(())
}

// ── wire readers: one per plug ────────────────────────────────────────────────
fn msgs(p: &Request) -> Vec<Value> {
    p.body.as_ref().and_then(|b| b["messages"].as_array().cloned()).unwrap_or_default()
}

fn content_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(bs) => bs.iter().filter(|b| b.is_object()).map(|b| b["text"].as_str().unwrap_or("").to_string()).collect(),
        _ => String::new(),
    }
}

/// Every text the request carries.
fn full(p: &Request) -> String {
    let mut out = vec![content_text(&p.body.as_ref().map(|b| b["system"].clone()).unwrap_or(Value::Null))];
    out.extend(msgs(p).iter().map(|m| content_text(&m["content"])));
    out.join("\n")
}

fn last_user(p: &Request) -> String {
    msgs(p).iter().rev().find(|m| m["role"] == "user").map(|m| content_text(&m["content"])).unwrap_or_default()
}

fn eph(b: &Value) -> bool {
    b.is_object() && b["cache_control"] == json!({"type": "ephemeral"})
}

fn marked(m: &Value) -> bool {
    m["content"].as_array().is_some_and(|c| c.iter().any(eph))
}

fn system_marked(p: &Request) -> bool {
    p.body.as_ref().and_then(|b| b["system"].as_array().cloned()).is_some_and(|s| s.iter().any(eph))
}

fn bytes_of(r: &Value) -> f64 {
    r["bytes"].as_f64().unwrap_or(0.0)
}

async fn history(hk: &HostKernel, aid: &str) -> Result<Vec<Value>> {
    let h = hk.send(aid, json!({"type": "history", "limit": 500})).await?;
    for k in ["rows", "history", "messages"] {
        if truthy(&h[k]) {
            return Ok(h[k].as_array().cloned().unwrap_or_default());
        }
    }
    Ok(Vec::new())
}

async fn run(hk: &HostKernel, m: &Mock, c: &mut Checks, aid: &str, label: &str, text: &str, want: usize) -> Result<Vec<Request>> {
    let out = hk.send(aid, json!({"type": "send", "text": text})).await?;
    c.need(!truthy(&out["error"]), format!("{label}: the send is accepted: {}", short(&out, 200)));
    passes_at_least(m, want, B90).await;
    c.need(idle(hk, &[aid], B90).await?, format!("{label}: the chain settles"));
    // an ABSENCE window: no event says nothing more came, so a short beat is the check
    tokio::time::sleep(Duration::from_millis(500)).await;
    let passes = m.passes();
    c.need(passes.len() == want, format!("{label}: {want} requests: {}", passes.len()));
    Ok(passes)
}

async fn big_rows(hk: &HostKernel, aid: &str) -> Result<Vec<Value>> {
    Ok(history(hk, aid).await?.into_iter().filter(|r| r["role"] == "user" && bytes_of(r) > 64000.0).collect())
}

fn call(target: &str, payload: &str) -> String {
    format!("<call name=\"send\"><routing><target_id>{target}</target_id></routing><payload>{payload}</payload></call>")
}

fn pys(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let token = format!("E149-{}", fantastic_e2e::ws::token("t"));
    let needle = format!("NEEDLE-{token}");
    let docword = format!("DOCWORD-{token}");
    let work = oslayer::mkdtemp("e2e-fold-cache-")?;
    std::fs::create_dir_all(work.join("files"))?;
    // 100 lines of 800 chars (80 kB): the `read` reply is over 64,000. Line 50 holds NEEDLE.
    let mut text = String::new();
    for n in 1..=100 {
        let head = format!("L{n:03} {}", if n == 50 { format!("{needle} ") } else { String::new() });
        text.push_str(&format!("{head}{}\n", "x".repeat(800 - head.chars().count())));
    }
    std::fs::write(work.join("files/big.txt"), text)?;
    write_bundle(&ctx.repo, &work, &docword)?;
    let key = format!("mock-e2e-{}", fantastic_e2e::ws::token("k"));
    std::env::set_var(KEY_VAR, &key); // the creds store reads it at boot (env backend)
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let m_a = Mock::vllm(MODEL).await?;
    let m_b = Mock::anthropic(MODEL).await?; // the marked chat: the anthropic wire shows cache_control
    let mut c = Checks::new();
    let out = steps(&hk, &m_a, &m_b, &mut c, &needle, &key).await;
    hk.close().await;
    m_a.stop();
    m_b.stop();
    let _ = std::fs::remove_dir_all(&work);
    if let Some(msg) = out? {
        return Ok(Outcome::of(false, format!("{}: {msg}", ctx.runtime)));
    }
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, m_a: &Mock, m_b: &Mock, c: &mut Checks, needle: &str, key: &str) -> Result<Option<&'static str>> {
    let root = hk.root_id.clone();
    // the TEXT of the docs (`part` docs) of the bigdoc instance; the default `all` also
    // carries every verb's schema (#719)
    let docs_detailed = call(BIGDOC, "<type>reflect</type><tier>detailed</tier><part>docs</part>");
    let read = call(FILES, "<type>read</type><path>big.txt</path>");
    let mut allb: Vec<Request> = Vec::new();
    let mut anchors: Vec<(String, String, usize)> = Vec::new(); // (label, anchor, index in allb of first sight)

    // ── wiring ────────────────────────────────────────────────────────────
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FILES, "root": "files", "allow": ["."]})).await?;
    c.need(rec["id"] == FILES, format!("create {FILES}: {}", short(&rec, 200)));
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": BUNDLE, "id": BIGDOC})).await?;
    c.need(rec["id"] == BIGDOC, format!("create {BIGDOC} (the bigdoc bundle): {}", short(&rec, 200)));
    // a call line on `survey`: a reflect documents only the verbs its caller holds,
    // and `reflect` passes on any hold
    let can = json!({"memory": all(), FILES: all(), BIGDOC: line_call(&[VERB])});
    m_b.require_key(Some(key));
    let r = hk
        .send(&root, json!({"type": "update_agent", "id": "creds",
                            "refs": {"anthropic": {"host": m_b.host(), "env": {"api_key": KEY_VAR}}}}))
        .await?;
    c.need(r["updated"] == true, format!("creds: the ref: {}", short(&r, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "id": PROV_A,
                       "endpoint": m_a.url(), "model": MODEL, "context_window": 262144, "kv_slots": 4,
                       "kv_overflow": "evict", "memory_store_id": "memory", "can": {"memory": all()}}))
        .await?;
    c.need(rec["id"] == PROV_A, format!("create {PROV_A}: {}", short(&rec, 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "anthropic_backend.tools", "id": PROV_B,
                       "endpoint": m_b.url(), "credentials": {"store": "creds", "ref": "anthropic"},
                       "model": MODEL, "context_window": 262144, "memory_store_id": "memory",
                       "can": {"memory": all(), "creds": get()}}))
        .await?;
    c.need(rec["id"] == PROV_B, format!("create {PROV_B}: {}", short(&rec, 200)));
    for (aid, prov, mode) in [(AI_A, PROV_A, "none"), (AI_B, PROV_B, "provider_cache")] {
        let mut lines = can.as_object().cloned().unwrap_or_default();
        lines.insert(prov.into(), provider());
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": aid,
                           "provider_id": prov, "model": MODEL, "max_tokens": 8192, "context_window": 262144,
                           "memory_store_id": "memory", "caching": mode, "can": lines}))
            .await?;
        c.need(rec["id"] == aid, format!("create {aid}: {}", short(&rec, 200)));
    }

    // ══ A0 · a key read with no line on the store: the unknown answer ═══════
    m_a.reply(&[&call("creds", "<type>get</type><ref>anthropic</ref>"), &format!("Noted.\n{DONE}")]);
    let passes = run(hk, m_a, c, AI_A, "A0", "read the key", 2).await?;
    let reply = passes.get(1).map(last_user).unwrap_or_default();
    // the reply as the model reads it: one tag per field (tool_parse/render.rs)
    c.need(reply.contains(" creds get") && reply.contains("<error>no agent 'creds'</error>")
               && reply.contains("<reason>unknown_agent</reason>")
               && !["side", "hint", "ids"].iter().any(|k| reply.contains(&format!("<{k}>")))
               && !reply.contains(key),
           format!("A0: {AI_A} (no line on creds) gets the unknown answer, never the key: {:?}", reply.chars().take(300).collect::<String>()));

    // ══ PART B · caching: provider_cache ══════════════════════════════════
    let first_seen = |c: &mut Checks, label: &str, pattern: &str, passes: &[Request], base: usize, anchors: &mut Vec<(String, String, usize)>| -> String {
        let found = passes.first().and_then(|p| Regex::new(pattern).ok().and_then(|re| re.find(&full(p)).map(|m| m.as_str().to_string())));
        c.need(found.is_some(), format!("{label}: request 1 shows the anchor /{}…/", pattern.chars().take(60).collect::<String>()));
        match found {
            Some(a) => {
                anchors.push((label.to_string(), a.clone(), base));
                a
            }
            None => String::new(),
        }
    };

    // B1a · the read reply is whole the pass it arrives
    m_b.reply(&[&read, &format!("Got it.\n{DONE}")]);
    let passes = run(hk, m_b, c, AI_B, "B1a", "read big.txt", 2).await?;
    let base = allb.len();
    allb.extend(passes.iter().cloned());
    c.need(passes.len() > 1 && last_user(&passes[1]).contains("L100 ") && last_user(&passes[1]).contains(needle),
           "B1a: request 2 carries the whole read reply");
    let big = big_rows(hk, AI_B).await?;
    c.need(big.len() == 1, format!("B1a: one large user row: {:?}", history(hk, AI_B).await?.iter().map(|r| r["bytes"].to_string()).collect::<Vec<_>>()));
    if big.is_empty() {
        return Ok(Some("no large row to fold"));
    }
    let b = pys(&big[0]["id"]);
    let mut whole_marks: Vec<(String, usize)> = Vec::new();
    if passes.len() > 1 {
        whole_marks.push(("B1a req2".into(), base + 1));
    }
    let mut plain_marks: Vec<(String, usize)> = vec![("B1a req1".into(), base)];

    // B1b · the read reply is its anchor; a large docs reply is whole in its pass
    m_b.clear();
    m_b.reply(&[&docs_detailed, &format!("Noted.\n{DONE}")]);
    let passes = run(hk, m_b, c, AI_B, "B1b", "docs", 2).await?;
    let base = allb.len();
    allb.extend(passes.iter().cloned());
    let anchor_read = first_seen(c, "B1b", &format!(r#"<folded id="{b}" verb="read" from="files" tokens="\d+" head="[^"]*"/>[^\n]*"#), &passes, base, &mut anchors);
    c.need(passes.first().is_some_and(|p| !full(p).contains("L100 ")), "B1b: the read reply is folded");
    let last = passes.get(1).map(last_user).unwrap_or_default();
    c.need(last.contains(&format!(" {BIGDOC} reflect")) && last.contains("<tier>detailed</tier>") && last.contains("S090 "),
           format!("B1b: request 2 carries the whole reflect part=docs reply of {BIGDOC}: {:?}", last.chars().take(200).collect::<String>()));
    let big: Vec<Value> = big_rows(hk, AI_B).await?.into_iter().filter(|r| pys(&r["id"]) != b).collect();
    c.need(big.len() == 1, format!("B1b: one new large user row: {:?}", history(hk, AI_B).await?.iter().map(|r| r["bytes"].to_string()).collect::<Vec<_>>()));
    if big.is_empty() {
        return Ok(Some("no docs row to fold"));
    }
    let d = pys(&big[0]["id"]);
    // a reflect never folds, so nothing in this request will fold: the last is marked
    plain_marks.push(("B1b req2".into(), base + 1));

    // B2 · recall by row id gives the docs body back
    m_b.clear();
    m_b.reply(&[&call(AI_B, &format!("<type>recall</type><id>{d}</id>")), &format!("Noted.\n{DONE}")]);
    let passes = run(hk, m_b, c, AI_B, "B2", "recall", 2).await?;
    let base = allb.len();
    allb.extend(passes.iter().cloned());
    c.need(passes.first().is_some_and(|p| full(p).contains("S090 ") && !full(p).contains(&format!("<folded id=\"{d}\""))),
           "B2: the reflect reply stays whole (a reflect never folds)");
    let last = passes.get(1).map(last_user).unwrap_or_default();
    c.need(last.contains(&format!(" {AI_B} recall")) && last.contains("S090 "),
           format!("B2: request 2 carries the recalled row whole: {:?}", last.chars().take(200).collect::<String>()));
    whole_marks.push(("B2 req2".into(), base + 1));

    // B3 · grep finds a word inside a folded body; the body stays folded
    m_b.clear();
    m_b.reply(&[&call(AI_B, &format!("<type>grep</type><query>{needle}</query>")), &format!("Noted.\n{DONE}")]);
    let passes = run(hk, m_b, c, AI_B, "B3", "grep", 2).await?;
    let base = allb.len();
    allb.extend(passes.iter().cloned());
    first_seen(c, "B3", &format!(r#"<folded id="\d+" verb="recall" from="{AI_B}" recalled="id {d}" tokens="\d+"/>[^\n]*"#), &passes, base, &mut anchors);
    c.need(passes.first().is_some_and(|p| full(p).matches("S090 ").count() == 1),
           "B3: the recall reply refolds (only the whole reflect reply still carries the body)");
    c.need(history(hk, AI_B).await?.iter().any(|r| pys(&r["id"]) == d && bytes_of(r) > 64000.0), "B3: the store row is still whole");
    let last = passes.get(1).map(last_user).unwrap_or_default();
    c.need(last.contains(&format!(" {AI_B} grep")) && last.contains(&format!("L050 {needle}")),
           format!("B3: the grep hit is inside the folded body: {:?}", last.chars().take(300).collect::<String>()));
    c.need(passes.get(1).is_some_and(|p| full(p).contains(&anchor_read) && !full(p).contains("L100 ")),
           "B3: the read body is still folded in the view");
    plain_marks.push(("B3 req2".into(), base + 1));

    // B4 · the cache holds
    m_b.clear();
    m_b.reply(&[DONE]);
    let passes = run(hk, m_b, c, AI_B, "B4", "again", 1).await?;
    let base = allb.len();
    allb.extend(passes.iter().cloned());
    plain_marks.push(("B4 req1".into(), base));
    for (label, anchor, at) in &anchors {
        if anchor.is_empty() {
            continue;
        }
        let later = allb.get(at + 1..).unwrap_or(&[]);
        let miss: Vec<usize> = later.iter().enumerate().filter(|(_, t)| !full(t).contains(anchor.as_str())).map(|(i, _)| i).collect();
        c.need(miss.is_empty() && !later.is_empty(),
               format!("B4: the {label} anchor is byte-identical in the {} later requests (missing in {miss:?})", later.len()));
    }
    c.need(allb.iter().all(|t| msgs(t).iter().any(marked)),
           format!("B4(a): every one of {} requests carries a cache mark: {:?}", allb.len(),
                   allb.iter().map(|t| msgs(t).iter().filter(|m| marked(m)).count()).collect::<Vec<_>>()));
    c.need(allb.iter().all(system_marked),
           format!("B4(a): every request marks the system block: {:?}", allb.iter().map(system_marked).collect::<Vec<_>>()));
    for (label, i) in &whole_marks {
        let ms = msgs(&allb[*i]);
        let tail: Vec<bool> = ms.iter().map(marked).rev().take(4).rev().collect();
        c.need(ms.len() >= 2 && !marked(&ms[ms.len() - 1]) && marked(&ms[ms.len() - 2]),
               format!("B4(b): {label}: the mark sits before the whole body: {tail:?}"));
    }
    for (label, i) in &plain_marks {
        let ms = msgs(&allb[*i]);
        let tail: Vec<bool> = ms.iter().map(marked).rev().take(4).rev().collect();
        c.need(ms.last().is_some_and(marked), format!("B4(c): {label}: the last message is marked: {tail:?}"));
    }
    Ok(None)
}
