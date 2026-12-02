//! backends/provider_mocks — the reusable provider mocks (`mocks`), proven
//! against the kernel's own backends. NO MODEL.
//!
//! One mock per provider, and on the PACKAGED host of `RUNTIME` (rust), every call through
//! `web_rest`, one provider agent per provider (and an `ai_chat.tools` chat completing
//! through it) whose record names the mock's `url` and an env-backed credential ref pinned
//! to its host. The record leaves to the server what the backend reads from it (vllm:
//! model, context_window, kv_slots; ollama: model; anthropic: context_window, and the
//! pass's max_tokens the chat names none of), so each probe path is exercised. Per provider:
//!
//!   1. a pass answers the mock's text, and the server-read fields land on the record;
//!   2. the key arrives on EVERY request, in the provider's header;
//!   3. an HTTP 500 → the pass fails loud, naming the status; the next pass works;
//!   4. a refused key (the mock's 401) → the pass fails loud;
//!   5. the key never lands in the ledger, nor in any file of the state folder
//!      (records, store tables, the message log);
//!   6. the pass's `status` `done` carries the usage the mock reported —
//!      `prompt_tokens`, `completion_tokens` (not estimated), `gen_seconds`,
//!      `context_window` — watched over the ws face.
//!
//! Every line is the caller's own `can`: a provider holds `memory` and `creds: get`, a
//! chat `memory` and its provider line. A sibling with no line reaches neither the key
//! store nor a provider (the unknown answer).

use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::{all, is_unknown};
use fantastic_e2e::mocks::{Kind, Mock, Provider, DONE};
use fantastic_e2e::fixtures::passes::run_pass;
use fantastic_e2e::fixtures::{get, provider as provider_line, sleep_ms, text_of, token_hex};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{same, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

pub const PROBE: Probe = Probe { id: "provider_mocks", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const KEY_VAR: &str = "E2E_MOCK_KEY";
/// A sibling of the providers and chats under `rest`, holding no line: what it relays
/// (`send`) is gated as itself.
const KEYLESS: &str = "keyless";

/// provider → (kind, handler module, record fields beyond endpoint/credentials, fields the
/// backend reads from the server)
fn providers() -> Vec<(&'static str, Provider, &'static str, Value, Value)> {
    vec![
        ("vllm", Provider::Vllm, "vllm_backend.tools", json!({"kv_overflow": "evict"}),
         json!({"model": "mock-vllm", "context_window": 262_144, "kv_slots": 4})),
        ("ollama", Provider::Ollama, "ollama_backend.tools", json!({"context_window": 32768}), json!({"model": "mock-ollama"})),
        ("responses", Provider::Responses, "responses_backend.tools",
         json!({"model": "mock-responses", "context_window": 32768}), json!({})),
        ("anthropic", Provider::Anthropic, "anthropic_backend.tools", json!({"model": "mock-anthropic"}),
         json!({"context_window": 262_144})),
    ]
}

/// `src` sends `payload` to `target` AS ITSELF; the onward result.
async fn via(hk: &HostKernel, src: &str, target: &str, payload: Value) -> Result<Value> {
    let r = hk.send(src, json!({"type": "send", "target": target, "payload": payload})).await?;
    if r.get("sent").is_none() {
        return Ok(json!({"error": format!("relay {src} refused: {}", short(&r, 200)), "relay": true}));
    }
    Ok(fantastic_e2e::value::or_empty(&r["result"]))
}

async fn idle(hk: &HostKernel, who: &str, bound: f64) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(bound);
    while Instant::now() < end {
        if hk.quiet(&[who]).await.unwrap_or(false) {
            return true;
        }
        // NO EVENT: `ps` pushes nothing; quiet is read on this grain
        sleep_ms(50).await;
    }
    false
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let key = format!("mock-e2e-{}", token_hex(12));
    // the kernel's STORE reads it (env backend), never a record: handed to the kernel, not set here
    spec.env.push((KEY_VAR.to_string(), key.clone()));
    let mut mocks: Vec<(&'static str, Mock)> = Vec::new();
    for (p, kind, ..) in providers() {
        mocks.push((p, Mock::start(kind, &format!("mock-{p}")).await?));
    }
    let work = oslayer::mkdtemp("e2e-provider-mocks-")?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&mut hk, &mocks, &key, &work, &mut c).await;
    hk.close().await;
    for (_, m) in &mocks {
        m.stop();
    }
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &mut HostKernel, mocks: &[(&'static str, Mock)], key: &str, work: &std::path::Path, c: &mut Checks) -> Result<()> {
    let root = hk.root_id.clone();
    let mock_of = |p: &str| &mocks.iter().find(|(n, _)| *n == p).expect("a mock per provider").1;
    let refs: Map<String, Value> = mocks
        .iter()
        .map(|(p, m)| ((*p).to_string(), json!({"host": m.host(), "env": {"api_key": KEY_VAR}})))
        .collect();
    let r = hk.send(&root, json!({"type": "update_agent", "id": "creds", "refs": refs})).await?;
    c.need(r["updated"] == true, format!("creds: one ref per mock: {}", short(&r, 200)));
    // the sibling with no line: the unknown answer
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "user_probe.tools", "id": KEYLESS})).await?;
    let kr = hk.send(KEYLESS, json!({"type": "reflect"})).await?;
    c.need(rec["id"] == KEYLESS && !fantastic_e2e::value::truthy(&kr["can"]),
           format!("create {KEYLESS} (no line): {}", short(&rec, 200)));
    let got = via(hk, KEYLESS, "creds", json!({"type": "get", "ref": "vllm"})).await?;
    c.need(is_unknown(&got, "creds") && !got.to_string().contains(key),
           format!("{KEYLESS} holds no `creds` line: the store answers it unknown: {}", short(&got, 200)));

    for (p, _kind, module, fields, read) in providers() {
        let m = mock_of(p);
        let (pid, aid) = (format!("ai_{p}"), format!("chat_{p}"));
        println!("── {p}  {}", m.url());
        m.require_key(Some(key));
        // the provider holds endpoint, key and the probes; the chat holds the
        // conversation and completes through it (`ai_chat.tools` + `provider_id`)
        let mut prec = json!({"parent_id": "rest", "handler_module": module, "id": pid,
                              "endpoint": m.url(), "credentials": {"store": "creds", "ref": p},
                              "memory_store_id": "memory", "can": {"memory": all(), "creds": get()}});
        prec.as_object_mut().expect("a map").extend(fields.as_object().cloned().unwrap_or_default());
        let rec = hk.create(prec).await?;
        c.need(rec["id"] == pid.as_str(), format!("{p}: create provider: {}", short(&rec, 200)));
        let got = via(hk, KEYLESS, &pid, json!({"type": "complete", "messages": [{"role": "user", "content": "hi"}]})).await?;
        c.need(is_unknown(&got, &pid), format!("{p}: {KEYLESS} holds no line on the provider: unknown: {}", short(&got, 200)));
        let cw = read.get("context_window").or_else(|| fields.get("context_window")).cloned();
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": aid,
                           "provider_id": pid, "model": format!("mock-{p}"),
                           "context_window": cw.clone().unwrap_or(json!(32768)),
                           "memory_store_id": "memory", "can": {"memory": all(), pid.as_str(): provider_line()}}))
            .await?;
        c.need(rec["id"] == aid.as_str(), format!("{p}: create chat: {}", short(&rec, 200)));

        // 1 · a pass answers the mock's text; the server-read fields land
        let word = format!("MOCK-{}-{}", p.to_uppercase(), token_hex(3));
        m.reply(&[&format!("{word}{DONE}")]);
        m.set_prompt_tokens(1234);
        m.set_completion_tokens(Some(56));
        // a browser-style client: its events reach the agent's watchers; the send is
        // acked, and the pass is followed to its `done` (#795)
        let out = run_pass(hk, &aid, json!({"type": "send", "text": "say the word", "client_id": "tab1"}), 60.0).await?;
        c.need(out.response.as_deref().unwrap_or("None").contains(&word) && !out.failed(),
               format!("{p}: the pass answers the mock's text: {}", out.note(200)));
        // THE RECORD as stored: a backend's own reflect reply does not carry every
        // record field (kv_slots), and the read fields land on the record's next save
        let end = Instant::now() + Duration::from_secs(10);
        let landed = |got: &Value| read.as_object().is_some_and(|r| r.iter().all(|(k, v)| got.get(k).is_some_and(|g| same(g, v))));
        let mut got = hk.stored(&pid)?;
        while Instant::now() < end && !landed(&got) {
            // NO EVENT: the record lands on disk with no notice to the run
            sleep_ms(100).await;
            got = hk.stored(&pid)?;
        }
        let have: Map<String, Value> = read.as_object().into_iter().flatten().map(|(k, _)| (k.clone(), got[k].clone())).collect();
        c.need(landed(&got), format!("{p}: read from the server: {}", Value::Object(have)));
        let done: Vec<Value> = out
            .events
            .iter()
            .filter(|e| e["type"] == "status" && e["phase"] == "done")
            .map(|e| fantastic_e2e::value::or_empty(&e["detail"]))
            .collect();
        let d = done.iter().find(|x| x["reason"] == "ok").cloned().unwrap_or(json!({}));
        let cw_ok = match (d.get("context_window"), cw.as_ref()) {
            (Some(a), Some(b)) => same(a, b),
            (None, None) => true,
            _ => false,
        };
        c.need(
            d["prompt_tokens"] == 1234
                && d["completion_tokens"] == 56
                && d.get("prompt_tokens_estimated").is_none()
                && d.get("completion_tokens_estimated").is_none()
                && d["gen_seconds"].is_number()
                && cw_ok,
            format!("{p}: the done status carries the reported usage: {d}{}", if fantastic_e2e::value::truthy(&d) {
                String::new()
            } else {
                format!(" — every done seen: {} · {} events", Value::Array(done.clone()), out.events.len())
            }),
        );
        let mut probes: Vec<String> = m.requests().iter().filter(|r| r.kind == Kind::Probe).map(|r| r.path.clone()).collect();
        probes.sort();
        probes.dedup();
        println!("     probes: {probes:?}  passes: {}", m.passes().len());

        // 2 · the key on every request
        let reqs = m.requests();
        c.need(!reqs.is_empty() && m.keys().iter().all(|k| k.as_deref() == Some(key)),
               format!("{p}: the key on every one of {} requests", reqs.len()));
        let other: Vec<&str> = reqs.iter().filter(|r| r.kind == Kind::Other).map(|r| r.path.as_str()).collect();
        c.need(other.is_empty(), format!("{p}: no request to a path the mock does not serve: {other:?}"));

        // 3 · an HTTP 500 on every try fails the pass loud (a backend may retry a 5xx:
        //     the tries are counted, not assumed); the next pass works. A failed pass is
        //     retried on its own (#533): the error stays until the retried failures run
        //     out (gave_up), so the next pass is a fresh chain.
        let before = m.passes().len();
        m.error(500, None, None);
        let out = run_pass(hk, &aid, json!({"type": "send", "text": "again"}), 60.0).await?;
        idle(hk, &aid, 60.0).await;
        m.clear_error();
        c.need(out.failed() && out.dump().contains("500"),
               format!("{p}: HTTP 500 → the pass fails naming it ({} tries): {}", m.passes().len() - before, out.note(240)));
        m.reply(&[&format!("BACK{DONE}")]);
        let out = run_pass(hk, &aid, json!({"type": "send", "text": "again"}), 60.0).await?;
        c.need(out.response.as_deref().unwrap_or("None").contains("BACK") && !out.failed(),
               format!("{p}: the next pass works: {}", out.note(160)));

        // 4 · a refused key fails the pass loud
        m.require_key(Some(&format!("not-{key}")));
        let out = run_pass(hk, &aid, json!({"type": "send", "text": "again"}), 60.0).await?;
        c.need(out.failed() && out.dump().contains("401"), format!("{p}: a refused key (401) → the pass fails: {}", out.note(240)));
        m.require_key(Some(key));
    }

    // 5 · the key never in the ledger (`rest`'s own executions), nor in any file of the
    //     state folder — that covers the providers' own `get` rows, which `rest`'s ledger
    //     does not show
    let ledger = hk.send("kernel", json!({"type": "ledger"})).await?;
    c.need(!text_of(&ledger.data).contains(key), "the key never lands in the ledger");
    let code = hk.stop().await?;
    println!("     kernel stopped (exit {code})");
    let files: Vec<std::path::PathBuf> = oslayer::walk(&work.join(".fantastic")).into_iter().filter(|f| f.is_file()).collect();
    let held: Vec<String> = files
        .iter()
        .filter(|f| std::fs::read(f).map_or(true, |b| b.windows(key.len()).any(|w| w == key.as_bytes())))
        .map(|f| f.strip_prefix(work).unwrap_or(f).display().to_string())
        .collect();
    c.need(!files.is_empty() && held.is_empty(), format!("the key is in no file of the state folder (an unreadable file counts as holding it) ({} files): {held:?}", files.len()));
    Ok(())
}
