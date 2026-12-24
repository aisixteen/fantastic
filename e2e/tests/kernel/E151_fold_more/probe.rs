//! kernel/fold_more — the rest of the fold cycle (#556, #532) under the context machine (#868)
//! against a SCRIPTED model. NO MODEL.
//!
//! Why whole product: four chats against scripted model servers fold files, a folder of 350 files and exec output through the packaged host, and the requests are read at the servers.
//!
//! Rust lane only. Scripted vllm plugs play the model for four `ai_chat.tools` chats (each names
//! its own `vllm_backend` provider) on the PACKAGED host, next to a `file_bridge` agent (`files`,
//! an 80 kB file and a folder of 350 files) and an `exec_bridge` agent (`ex`). Every fold check
//! asserts the machine's cycle: the body folded, with its summary, in the first request that
//! carries it, its marker in the next, the store row whole; a recall arrives as a new row,
//! whole, and is never refolded. `context_window` is 262144, so every body below (over 64,000
//! chars = AUTOFOLD_AT 16000 tokens, under the inline cap of about 127,000) is delivered inline.
//!
//!   T  `provider_cache`, a thinking model, on the anthropic wire (the Anthropic mock, a mock key in
//!      the creds store): vllm strips the cache mark from its wire (#669), anthropic shows it as
//!      `cache_control` on a block.
//!      T1  the model thinks, reads, thinks, answers: request 2 carries the read reply folded,
//!          with its summary; two assistant rows hold a thought; T2 the model recalls its FIRST
//!          thought by id: request 1 shows the read reply as its marker and the thought as the
//!          marker `<thought id="P" tokens="N"/> unfold: …` on a user-side message (never an
//!          assistant one), with none of its text, request 2 carries the recall reply with the
//!          thought WHOLE; T3 after the next answer the recall reply is never refolded: it still
//!          carries the thought whole, and the store still holds it.
//!      T4  across all those requests: the messages up to the LAST cache mark of a request are
//!          byte-equal in the next request, and a request never has fewer messages than the one
//!          before it (the property that makes the provider's cache hit, through a pass that
//!          produces a thought and the passes after it).
//!   V  `provider_cache` (the default), other verbs: the reply of an `exec_bridge` `run` (500 lines,
//!      the verb's own cap) and of a `file_bridge` `list` (350 entries) each go through the same
//!      cycle as the `read` reply of E141: folded, with its summary, from its first send, its
//!      `<folded id="ID" verb="{verb}" from="{agent}" …/>` marker in the next with the body
//!      gone, the store row whole, `recall` by id gives it whole and the recall reply is never
//!      refolded.
//!      `history` is NOT covered here: its reply is a digest paged to what fits inline (the
//!      `fit_reply` cap, about 25,000 tokens), so reaching 16,000 tokens takes about 450 rows,
//!      over 200 scripted exchanges; the rule is verb-blind, held by the `fantastic-ai` units
//!      (`tests_autofold.rs`, `tests_machine.rs`).
//!   N  `caching: none`, the raw mode: no fold, no anchor, no cache mark. The large read reply,
//!      and a recall reply after it, stay whole in every later request, no summary of them is
//!      asked for, and the store is as it was.
//!   U  a person's fold, the free twin of E72_user_fold: after three passes the person (the test,
//!      over `web_rest`) sends `context_fold` for the two rows of the second pass with a given
//!      summary. A fold row lands (`[fold ID · 2 refs · L1] "title"`), the next request has it in
//!      place of those rows, a large read reply is folded from its first send (summarised before it
//!      is sent, #868) and stays so while the fold line stays, and the folded rows are still in the store (`recall`,
//!      `history {fold}`).

use fantastic_e2e::ai::toolparse::send_text;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::kernel_fx::pyexec::allowed_dash_c;
use fantastic_e2e::kernel_fx::{idle, passes_at_least};
use fantastic_e2e::lines::{all};
use fantastic_e2e::fixtures::{get, provider};
use fantastic_e2e::mocks::{Kind, Mock, Request, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "fold_more", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const FILES: &str = "files";
const EXEC: &str = "ex";
const AI_T: &str = "ai_t";
const AI_V: &str = "ai_v";
const AI_N: &str = "ai_n";
const AI_U: &str = "ai_u";
const AIS: [&str; 4] = [AI_T, AI_V, AI_N, AI_U];
const MODEL: &str = "mock-scripted";
const KEY_VAR: &str = "E2E_MOCK_KEY";
// 350 files, 130-char names: the stored `list` row is about 68,000 bytes (600 files made
// 117,000), past the 64,000 fold line, and the body stays under the inline cap (600 files
// made a 204,000-char body, which is held, not inlined).
const MANY: &str = "many";
const MANY_N: usize = 350;
const LAST_NAME: &str = "n0349-";
// 500 lines of 170 chars (85,000): `run` keeps the last 500 (the cap of `tail`), past the
// 64,000 fold line with margin.
const RUN_PROGRAM: &str = "for i in range(500): print('X%04d ' % i + 'x' * 164)";
const LAST_LINE: &str = "X0499 ";
/// a quote of the default type's marker notation, as the JSON of a request writes it
const Q: &str = r#"\\?""#;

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

fn last_user(p: &Request) -> String {
    msgs(p).iter().rev().find(|m| m["role"] == "user").map(|m| content_text(&m["content"])).unwrap_or_default()
}

fn blob(p: &Request) -> String {
    Value::Array(msgs(p)).to_string()
}

/// The default type's marker of a folded `verb` reply of `agent`, row `row` (map-once).
fn fold_re(verb: &str, agent: &str, row: i64) -> Regex {
    // a fold carries its summary (#868), so the marker has no head preview
    Regex::new(&format!(r#"<folded id={Q}{row}{Q} verb={Q}{verb}{Q} from={Q}{agent}{Q} tokens={Q}\d+{Q}/>"#)).expect("regex")
}

/// The default type's marker of a folded recall reply that recalled row `of`.
fn recall_fold_re(agent: &str, of: i64) -> Regex {
    Regex::new(&format!(r#"verb={Q}recall{Q} from={Q}{agent}{Q} recalled={Q}id {of}{Q} tokens={Q}\d+{Q}/>"#)).expect("regex")
}

/// The roles of the messages of `p` whose text matches `pattern`.
fn roles_with(p: &Request, pattern: &str) -> HashSet<String> {
    let re = Regex::new(pattern).expect("regex");
    msgs(p).iter().filter(|m| re.is_match(&content_text(&m["content"]))).map(|m| m["role"].as_str().unwrap_or("").to_string()).collect()
}

/// The messages as the model reads them, without the mark: `cache_control` off the
/// blocks, and a pass of text blocks as the one string (the API's own shorthand).
fn unmarked(ms: &[Value]) -> Vec<Value> {
    ms.iter()
        .map(|m| {
            let mut m = m.clone();
            if let Some(bs) = m["content"].as_array() {
                let bs: Vec<Value> = bs
                    .iter()
                    .map(|b| match b.as_object() {
                        Some(o) => Value::Object(o.iter().filter(|(k, _)| *k != "cache_control").map(|(k, v)| (k.clone(), v.clone())).collect()),
                        None => b.clone(),
                    })
                    .collect();
                m["content"] = if bs.iter().all(|b| b.is_object() && b["type"] == "text") {
                    Value::String(bs.iter().map(|b| b["text"].as_str().unwrap_or("")).collect())
                } else {
                    Value::Array(bs)
                };
            }
            m
        })
        .collect()
}

/// The anthropic wire's mark: an ephemeral `cache_control` on a block (vllm sends none, #669).
fn marked(m: &Value) -> bool {
    m["content"].as_array().is_some_and(|bs| bs.iter().any(|b| b.is_object() && b["cache_control"] == json!({"type": "ephemeral"})))
}

fn last_mark(ms: &[Value]) -> i64 {
    ms.iter().rposition(marked).map_or(-1, |i| i as i64)
}

/// On a failed check: the size, head and tail of the text that was searched.
fn peek(what: &str, text: &str) {
    let n = text.chars().count();
    let head: String = text.chars().take(240).collect();
    let tail: String = text.chars().skip(n.saturating_sub(240)).collect();
    println!("     [{what}] {n} chars · head {head:?} · tail {tail:?}");
}

fn call(target: &str, payload: Value) -> String {
    send_text(target, &payload)
}

/// A `recall` of row `id`.
fn recall(target: &str, id: &dyn std::fmt::Display) -> String {
    let text = id.to_string();
    let id = text.parse::<i64>().map_or_else(|_| json!(text), |n| json!(n));
    call(target, json!({"type": "recall", "id": id}))
}

fn bytes_of(r: &Value) -> i64 {
    match &r["bytes"] {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

struct Rig<'a> {
    hk: &'a HostKernel,
    mocks: &'a HashMap<&'static str, Mock>,
}

impl Rig<'_> {
    async fn history(&self, aid: &str) -> Result<Vec<Value>> {
        let h = self.hk.send(aid, json!({"type": "history", "limit": 500})).await?;
        for k in ["rows", "history", "messages"] {
            if truthy(&h[k]) {
                return Ok(h[k].as_array().cloned().unwrap_or_default());
            }
        }
        Ok(Vec::new())
    }

    /// One send of `text` to `aid`, its mock scripted with `replies`; `want` requests.
    async fn run(&self, c: &mut Checks, aid: &str, label: &str, text: &str, want: usize, replies: &[String]) -> Result<Vec<Request>> {
        let m = &self.mocks[aid];
        m.clear();
        m.reply_all(replies.iter().cloned());
        let out = self.hk.send(aid, json!({"type": "send", "client_id": "cli", "text": text})).await?;
        c.need(!truthy(&out["error"]), format!("{label}: the send is accepted: {}", cut(&out.to_string(), 200)));
        passes_at_least(m, want, Duration::from_secs(90)).await;
        c.need(idle(self.hk, &[aid], Duration::from_secs(90)).await?, format!("{label}: the chain settles"));
        // an ABSENCE window: no event says nothing more came, so a short beat is the check
        tokio::time::sleep(Duration::from_millis(500)).await;
        let passes = m.passes();
        c.need(passes.len() == want, format!("{label}: {want} requests: {}", passes.len()));
        Ok(passes)
    }

    async fn big_rows(&self, aid: &str) -> Result<Vec<Value>> {
        Ok(self.history(aid).await?.into_iter().filter(|r| r["role"] == "user" && bytes_of(r) > 64000).collect())
    }

    /// The one new large user row's id; `None` (a bail) when there is none.
    async fn new_big(&self, c: &mut Checks, aid: &str, known: &mut HashSet<i64>, label: &str) -> Result<Option<i64>> {
        let fresh: Vec<Value> = self.big_rows(aid).await?.into_iter().filter(|r| !known.contains(&r["id"].as_i64().unwrap_or(-1))).collect();
        let sizes: Vec<Value> = self.history(aid).await?.iter().map(|r| r["bytes"].clone()).collect();
        c.need(fresh.len() == 1, format!("{label}: one new large user row: {sizes:?}"));
        let Some(r) = fresh.first() else { return Ok(None) };
        let id = r["id"].as_i64().unwrap_or(-1);
        known.insert(id);
        Ok(Some(id))
    }

    async fn recall_row_whole(&self, aid: &str, id: i64) -> Result<bool> {
        Ok(self.history(aid).await?.iter().any(|r| r["id"].as_i64() == Some(id) && bytes_of(r) > 64000))
    }
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-fold-more-")?;
    std::fs::create_dir_all(work.join("files").join(MANY))?;
    std::fs::create_dir_all(work.join("run"))?;
    // 100 lines of 800 characters (80 kB): the `read` reply is over 64,000.
    let big: String = (1..=100).map(|n| format!("L{n:03} {}\n", "x".repeat(795))).collect();
    std::fs::write(work.join("files/big.txt"), big)?;
    for n in 0..MANY_N {
        std::fs::write(work.join("files").join(MANY).join(format!("n{n:04}-{}", "a".repeat(124))), "")?;
    }
    let token = format!("E151-{}", fantastic_e2e::ws::token("t"));
    let key = format!("mock-e2e-{}", fantastic_e2e::ws::token("k"));
    spec.env.push((KEY_VAR.to_string(), key.clone())); // the creds store reads it at boot (env backend)
    let mut hk = HostKernel::boot(&spec, &work).await?;
    // AI_T is the marked chat: it runs on the anthropic wire, where a cache mark shows
    let mut mocks: HashMap<&'static str, Mock> = HashMap::new();
    for a in AIS {
        mocks.insert(a, if a == AI_T { Mock::anthropic(MODEL).await? } else { Mock::thinking(MODEL).await? });
    }
    mocks[AI_T].require_key(Some(&key));
    let mut c = Checks::new();
    let out = steps(&hk, &mocks, &work, &token, &mut c).await;
    hk.close().await;
    for m in mocks.values() {
        m.stop();
    }
    let _ = std::fs::remove_dir_all(&work);
    if let Some(note) = out? {
        return Ok(Outcome::of(false, format!("{}: {note}", ctx.runtime)));
    }
    Ok(c.outcome(&ctx.runtime))
}

#[allow(clippy::too_many_lines)]
async fn steps(hk: &HostKernel, mocks: &HashMap<&'static str, Mock>, work: &std::path::Path, token: &str, c: &mut Checks) -> Result<Option<String>> {
    let rig = Rig { hk, mocks };
    let root = hk.root_id.clone();
    let py = fantastic_e2e::pyexec::python()?.display().to_string();
    let done = DONE.to_string();
    let read = call(FILES, json!({"type": "read", "path": "big.txt"}));
    let mut allt: Vec<Request> = Vec::new();

    // ── wiring ────────────────────────────────────────────────────────────
    // every line is the caller's own: the chats', and each provider's
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FILES, "root": "files", "allow": ["."]})).await?;
    c.need(rec["id"] == FILES, format!("create {FILES}: {}", cut(&rec.to_string(), 200)));
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": EXEC, "cwd": work.join("run").display().to_string(),
                       "env": {}, "allowed": [allowed_dash_c(&py)]}))
        .await?;
    c.need(rec["id"] == EXEC, format!("create {EXEC}: {}", cut(&rec.to_string(), 200)));
    for (aid, caching) in [(AI_T, Some("provider_cache")), (AI_V, None), (AI_N, Some("none")), (AI_U, None)] {
        let prov = format!("prov_{aid}");
        // a provider (the vllm_backend; the anthropic_backend for AI_T) and the chat naming it
        let rec = if aid == AI_T {
            let r = hk
                .send(&root, json!({"type": "update_agent", "id": "creds",
                                    "refs": {"anthropic": {"host": mocks[aid].host(), "env": {"api_key": KEY_VAR}}}}))
                .await?;
            c.need(r["updated"] == true, format!("creds: the ref: {}", cut(&r.to_string(), 200)));
            hk.create(json!({"parent_id": "rest", "handler_module": "anthropic_backend.tools", "id": prov, "endpoint": mocks[aid].url(),
                             "credentials": {"store": "creds", "ref": "anthropic"}, "model": MODEL, "context_window": 262144,
                             "memory_store_id": "memory", "can": {"memory": all(), "creds": get()}}))
                .await?
        } else {
            hk.create(json!({"parent_id": "rest", "handler_module": "vllm_backend.tools", "max_tokens": 8192, "id": prov, "endpoint": mocks[aid].url(),
                             "model": MODEL, "context_window": 262144, "kv_slots": 4, "kv_overflow": "evict",
                             "memory_store_id": "memory", "can": {"memory": all()}}))
                .await?
        };
        c.need(rec["id"] == prov.as_str(), format!("create {prov}: {}", cut(&rec.to_string(), 200)));
        let mut meta = json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": aid, "provider_id": prov, "model": MODEL,
                              "context_window": 262144, "memory_store_id": "memory",
                              "can": {"memory": all(), FILES: all(), EXEC: all(), prov.as_str(): provider()}});
        if let Some(cache) = caching {
            meta["caching"] = json!(cache);
        }
        let rec = hk.create(meta).await?;
        c.need(rec["id"] == aid, format!("create {aid}: {}", cut(&rec.to_string(), 200)));
    }

    // ══ T · provider_cache, a thinking model: a thought by id ═════════════
    // T1 · two thoughts; the read reply is folded, with its summary, from its first send
    let passes = rig
        .run(c, AI_T, "T1", "read big.txt", 2,
             &[format!("<think>PLAN-{token}</think>Reading.\n{read}"), format!("<think>SEEN-{token}</think>Got it.\n{done}")])
        .await?;
    allt.extend(passes.iter().cloned());
    c.need(passes.len() > 1 && last_user(&passes[1]).contains("<folded id=") && last_user(&passes[1]).contains(fantastic_e2e::mocks::TASK_SUMMARY) && !last_user(&passes[1]).contains("L100 "),
           "T1: request 2 carries the read reply folded, with its summary (#868)");
    let mut thoughts: Vec<i64> = rig.history(AI_T).await?.iter().filter(|r| r["role"] == "assistant" && truthy(&r["has_thinking"])).filter_map(|r| r["id"].as_i64()).collect();
    thoughts.sort_unstable();
    c.need(thoughts.len() >= 2, format!("T1: two assistant rows hold a thought: {thoughts:?}"));
    let Some(&p) = thoughts.first() else { return Ok(Some("no thought row to recall".into())) };

    // T2 · the thought is an anchor; recall by id gives it whole
    let passes = rig.run(c, AI_T, "T2", "next", 2, &[recall(AI_T, &p), format!("Noted.\n{done}")]).await?;
    allt.extend(passes.iter().cloned());
    let seen = passes.first().map(blob).unwrap_or_default();
    let Some(bt) = rig.new_big(c, AI_T, &mut HashSet::new(), "T2").await? else { return Ok(Some("T2: no large row to fold".into())) };
    c.need(fold_re("read", FILES, bt).is_match(&seen) && !seen.contains("L100 "), "T2: request 1 shows the read reply as its marker, body gone");
    c.need(passes.first().is_some_and(|ps| roles_with(ps, &format!(r#"<thought id="{p}" tokens="\d+"/>"#)) == HashSet::from(["user".to_string()])),
           "T2: request 1 shows the thought as its marker, on a user-side message only");
    c.need(!seen.contains(&format!("PLAN-{token}")) && !seen.contains(&format!("SEEN-{token}")), "T2: request 1 holds no thought text");
    let last = passes.get(1).map(last_user).unwrap_or_default();
    c.need(last.contains(&format!(" {AI_T} recall")) && last.contains(&format!("PLAN-{token}")),
           format!("T2: request 2 carries the recall reply with the thought whole: {:?}", cut(&last, 300)));

    // T3 · the recall reply stays whole after the next answer (#868); the thought is stored
    let passes = rig.run(c, AI_T, "T3", "again", 1, std::slice::from_ref(&done)).await?;
    allt.extend(passes.iter().cloned());
    let seen = passes.first().map(blob).unwrap_or_default();
    c.need(!recall_fold_re(AI_T, p).is_match(&seen), "T3: the recall reply is never refolded");
    c.need(seen.contains(&format!("PLAN-{token}")), "T3: the recall reply still carries the thought whole");
    let got = hk.send(AI_T, json!({"type": "recall", "id": p})).await?;
    let rows = got["messages"].as_array().cloned().unwrap_or_default();
    c.need(rows.first().is_some_and(|r| r["thinking"].to_string().contains(&format!("PLAN-{token}"))),
           format!("T3: the store row still holds the thought: {}", cut(&got.to_string(), 200)));

    // T4 · the bytes before the cache mark never change, and the history only grows
    c.need(allt.len() == 5, format!("T4: five requests were collected: {}", allt.len()));
    let marks: Vec<i64> = allt.iter().map(|t| last_mark(&msgs(t))).collect();
    c.need(marks.iter().all(|m| *m >= 0), format!("T4: every request carries a cache mark: {marks:?}"));
    for (k, w) in allt.windows(2).enumerate() {
        let (a, b) = (msgs(&w[0]), msgs(&w[1]));
        let i = last_mark(&a);
        let n = usize::try_from(i + 1).unwrap_or(0);
        let (ua, ub) = (unmarked(&a), unmarked(&b));
        c.need(i >= 0 && ua[..n.min(ua.len())] == ub[..n.min(ub.len())],
               format!("T4: request {}: the {} messages up to its last mark are byte-equal in request {}", k + 1, i + 1, k + 2));
        c.need(b.len() >= a.len(), format!("T4: request {} has no fewer messages than request {}: {} then {}", k + 2, k + 1, a.len(), b.len()));
    }

    // ══ V · provider_cache, the large replies of other verbs ═════════════════════
    let mut known: HashSet<i64> = HashSet::new();
    let run_call = call(EXEC, json!({"type": "run", "command": py, "args": ["-c", RUN_PROGRAM], "tail": 500}));
    for (label, send_text, the_call, whole, verb, agent) in [
        ("V1", "run the program", run_call, LAST_LINE, "run", EXEC),
        ("V2", "list the folder", call(FILES, json!({"type": "list", "path": MANY})), LAST_NAME, "list", FILES),
    ] {
        // whole, anchor, store, recall by id, refold: for the reply of `verb`.
        let passes = rig.run(c, AI_V, &format!("{label}a"), send_text, 2, &[the_call, format!("Noted.\n{done}")]).await?;
        if passes.len() > 1 && !last_user(&passes[1]).contains(whole) {
            peek(&format!("{label}a request 2 last user"), &last_user(&passes[1]));
        }
        c.need(passes.len() > 1 && last_user(&passes[1]).contains("<folded id=") && last_user(&passes[1]).contains(fantastic_e2e::mocks::TASK_SUMMARY) && !last_user(&passes[1]).contains(whole),
               format!("{label}a: request 2 carries the {verb} reply folded, with its summary (#868)"));
        let Some(b) = rig.new_big(c, AI_V, &mut known, &format!("{label}a")).await? else { return Ok(Some(format!("{label}a: no large row to fold"))) };
        let passes = rig.run(c, AI_V, &format!("{label}b"), "next", 2, &[recall(AI_V, &b), format!("Noted.\n{done}")]).await?;
        let seen = passes.first().map(blob).unwrap_or_default();
        c.need(fold_re(verb, agent, b).is_match(&seen), format!("{label}b: request 1 shows the {verb} reply as its marker"));
        c.need(!seen.contains(whole), format!("{label}b: request 1 holds no {verb} body"));
        let last = passes.get(1).map(last_user).unwrap_or_default();
        c.need(last.contains(&format!(" {AI_V} recall")) && last.contains(whole), format!("{label}b: request 2 carries the recalled row whole"));
        let passes = rig.run(c, AI_V, &format!("{label}c"), "again", 1, std::slice::from_ref(&done)).await?;
        let seen = passes.first().map(blob).unwrap_or_default();
        c.need(!recall_fold_re(AI_V, b).is_match(&seen), format!("{label}c: the recall reply is never refolded"));
        c.need(seen.contains(whole), format!("{label}c: the recalled {verb} body is still whole in the request"));
        c.need(rig.recall_row_whole(AI_V, b).await?, format!("{label}c: the store row is still whole"));
        // the recall reply of this cycle is a large row too: not the next cycle's reply
        known.extend(rig.big_rows(AI_V).await?.iter().filter_map(|r| r["id"].as_i64()));
    }

    // ══ N · caching none: nothing folds, nothing is marked ════════════════
    let mut allnone: Vec<Request> = Vec::new();
    let mut known_n: HashSet<i64> = HashSet::new();
    let passes = rig
        .run(c, AI_N, "N1", "read big.txt", 2,
             &[format!("<think>PLAN-{token}</think>Reading.\n{read}"), format!("<think>SEEN-{token}</think>Got it.\n{done}")])
        .await?;
    allnone.extend(passes.iter().cloned());
    c.need(passes.len() > 1 && last_user(&passes[1]).contains("L100 "), "N1: request 2 carries the whole read reply");
    let asked = rig.mocks[AI_N].requests().iter().filter(|r| r.kind == Kind::Task).count();
    c.need(asked == 0, format!("N1: nothing folds, so no summary of it is asked for: {asked} asked"));
    let Some(b) = rig.new_big(c, AI_N, &mut known_n, "N1").await? else { return Ok(Some("N1: no large row to fold".into())) };
    let passes = rig.run(c, AI_N, "N2", "next", 2, &[recall(AI_N, &b), format!("Noted.\n{done}")]).await?;
    allnone.extend(passes.iter().cloned());
    let seen = passes.first().map(blob).unwrap_or_default();
    c.need(seen.contains("L100 ") && !seen.contains("<folded id="), "N2: request 1 holds the read reply whole, no fold marker");
    c.need(!seen.contains("<thought id=") && !seen.contains("unfold: {"), "N2: request 1 shows no thought marker and no unfold call");
    let last = passes.get(1).map(last_user).unwrap_or_default();
    c.need(last.contains(&format!(" {AI_N} recall")) && last.contains("L100 "), "N2: request 2 carries the recalled row whole");
    let passes = rig.run(c, AI_N, "N3", "again", 1, std::slice::from_ref(&done)).await?;
    allnone.extend(passes.iter().cloned());
    let seen = passes.first().map(blob).unwrap_or_default();
    c.need(seen.matches("L100 ").count() >= 2 && !seen.contains("<folded id=") && !seen.contains("<thought id=") && !seen.contains("unfold: {"),
           format!("N3: the read reply and the recall reply are both whole: {} bodies, no anchor", seen.matches("L100 ").count()));
    c.need(!allnone.iter().any(|t| msgs(t).iter().any(marked)), format!("N3: none of the {} requests carries a cache mark", allnone.len()));
    c.need(rig.recall_row_whole(AI_N, b).await?, "N3: the store row is whole");
    println!("  info N: thought text in the last request: {}", seen.contains(&format!("PLAN-{token}")));

    // ══ U · a person's fold ═══════════════════════════════════════════════
    for k in 0..3 {
        rig.run(c, AI_U, &format!("U{k}"), &format!("task step {k}"), 1, &[format!("step {k} noted.\n{done}")]).await?;
    }
    let rows = rig.history(AI_U).await?;
    let users_k: Vec<&Value> = rows.iter().filter(|r| r["role"] == "user" && r["head"].to_string().contains("task step 1")).collect();
    c.need(users_k.len() == 1, format!("U: the row of step 1 is found: {}", users_k.len()));
    let Some(first_row) = users_k.first() else { return Ok(Some("no row to fold".into())) };
    let first = first_row["id"].as_i64().unwrap_or(-1);
    let last_id = rows.iter().find(|r| r["id"].as_i64().unwrap_or(-1) > first && r["role"] == "assistant").map_or(first, |r| r["id"].as_i64().unwrap_or(first));
    let title = format!("TITLE-{token}");
    let out = hk.send(AI_U, json!({"type": "context_fold", "from": first, "to": last_id, "summary": format!("{title}\n\nbody of the span")})).await?;
    let fold = out["folded"].as_i64();
    c.need(fold.is_some() && out["rows"].as_i64().unwrap_or(0) >= 2 && out["summarized"] == true, format!("U: the person's fold lands: {}", cut(&out.to_string(), 200)));
    let fold = fold.unwrap_or(-1);
    let passes = rig.run(c, AI_U, "U-read", "read big.txt", 2, &[read.clone(), format!("Got it.\n{done}")]).await?;
    let seen = passes.first().map(blob).unwrap_or_default();
    c.need(seen.contains(&fantastic_e2e::ai::header::fold_mark(fold, 2, 1)) && seen.contains(&title),
           format!("U: request 1 has the fold line in place of its rows: {:?}", cut(&seen, 300)));
    c.need(!seen.contains("task step 1") && !seen.contains("step 1 noted") && seen.contains("task step 0") && seen.contains("task step 2"),
           "U: request 1 holds the rows around the range and none of the folded ones");
    c.need(passes.len() > 1 && last_user(&passes[1]).contains("<folded id=") && last_user(&passes[1]).contains(fantastic_e2e::mocks::TASK_SUMMARY) && !last_user(&passes[1]).contains("L100 "),
           "U: request 2 carries the read reply folded, with its summary (#868)");
    let Some(b) = rig.new_big(c, AI_U, &mut HashSet::new(), "U-read").await? else { return Ok(Some("U-read: no large row to fold".into())) };
    let passes = rig.run(c, AI_U, "U-next", "next", 1, std::slice::from_ref(&done)).await?;
    let seen = passes.first().map(blob).unwrap_or_default();
    c.need(fold_re("read", FILES, b).is_match(&seen) && !seen.contains("L100 "), "U: request 1 shows the read reply as its marker");
    c.need(seen.contains(&fantastic_e2e::ai::header::fold_mark(fold, 2, 1)) && !seen.contains("task step 1"), "U: the fold line still stands in place of its rows");
    let got = hk.send(AI_U, json!({"type": "recall", "id": first})).await?;
    c.need(got["messages"].to_string().contains("task step 1"), format!("U: the folded row is still in the store: {}", cut(&got.to_string(), 200)));
    let got = hk.send(AI_U, json!({"type": "history", "fold": fold})).await?;
    c.need(got["rows"].as_array().is_some_and(|rs| rs.iter().any(|r| r["id"].as_i64() == Some(first))),
           format!("U: history {{fold}} lists its members: {}", cut(&got.to_string(), 200)));
    Ok(None)
}
