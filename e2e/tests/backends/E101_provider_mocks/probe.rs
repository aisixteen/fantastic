//! backends/provider_mocks — the reusable provider mocks (`mocks`), proven
//! against the kernel's own backends. NO MODEL.
//!
//! Why it stays whole-product: the key's absence from the kernel ledger and from every
//! file of the `.fantastic` state folder after the kernel stops, and the unknown answer a
//! sibling with no line gets, need the packaged host; no crate unit reaches them. The
//! per-provider pass, probe fields, key header, HTTP 500 and 401 steps are unit tests in
//! the backend crates.
//!
//! One mock per provider, one provider agent per provider with an `ai_chat.tools` chat
//! through it, on the PACKAGED host of `RUNTIME` (rust) over `web_rest`; each chat runs one
//! pass so the key is read through `creds`. Then:
//!
//!   1. the key never lands in the ledger, nor in any file of the state folder
//!      (records, store tables, the message log) once the kernel has stopped;
//!   2. a sibling with no line gets the unknown answer from `creds` and from each provider.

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

        // a pass reads the key through `creds`
        let word = format!("MOCK-{}-{}", p.to_uppercase(), token_hex(3));
        m.reply(&[&format!("{word}{DONE}")]);
        // a browser-style client: its events reach the agent's watchers; the send is
        // acked, and the pass is followed to its `done` (#795)
        let out = run_pass(hk, &aid, json!({"type": "send", "text": "say the word", "client_id": "tab1"}), 60.0).await?;
        c.need(out.response.as_deref().unwrap_or("None").contains(&word) && !out.failed(),
               format!("{p}: the pass answers the mock's text: {}", out.note(200)));
    }

    // the key never in the ledger (`rest`'s own executions), nor in any file of the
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
