//! foundation_models_backend against a fake engine (no model, no macOS 26): the
//! record it takes, what it refuses at the write, what reflect shows, how ai-core's
//! messages become one FMCore request, whole passes through a kernel, and
//! cancellation. The FMCore texts are pinned here AND checked against the swift
//! `FMCore.swift` in this crate ([`the_pinned_texts_are_fmcores_words`]).

use super::*;
use crate::engine::{FmAvailability, FmReason, FM_CANCELLED};
use crate::tests_fake::{FakeEngine, Step};
use fantastic_kernel::{Agent, Item};
use std::time::Duration;
use tempfile::TempDir;

/// [`fantastic_ai_core::pair_chat`], plus the chat's line on the
/// test memory store: in a seeded tree the chat's bundle defaults give it
/// (`memory: {call: [append, read]}`); a test kernel loads no defaults.
async fn pair_chat(
    kernel: &std::sync::Arc<fantastic_kernel::Kernel>,
    provider: &fantastic_kernel::AgentId,
) -> fantastic_kernel::AgentId {
    let chat = fantastic_ai_core::pair_chat(kernel, provider).await;
    fantastic_kernel::test_support::grant(
        kernel,
        chat.as_str(),
        fantastic_ram_store::test_support::MEMORY,
        serde_json::json!({"call": ["*"]}),
    );
    // the chat runs the one model its provider serves (a record names none, and the engine's
    // `models` names no default): a pass with no model id sends nothing
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![fantastic_kernel::Item::new(
            fantastic_kernel::AgentId::from("kernel_state"),
            serde_json::json!({"type": "update_agent", "id": chat.as_str(), "model": crate::MODEL}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    chat
}

const TOO_BIG_4096: &str = "context_window must be a positive int no larger than the on-device model's window (4096 tokens)";
const NOT_A_USER_MESSAGE: &str = "RuntimeError: foundation_models_backend: the last message is not a user message (role {role}) — the on-device session answers a prompt";

fn bundle(engine: FakeEngine) -> FoundationModelsBackendBundle {
    FoundationModelsBackendBundle::new(Arc::new(engine))
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("an object")
}

fn content(role: &str, text: &str) -> Value {
    json!({"role": role, "content": text})
}

fn raised(e: &ProviderError) -> String {
    format!("{}: {}", e.kind, e.message)
}

/// A kernel with the FM bundle on `engine`, a ram_store `memory`, and an FM
/// agent that may call its store and the cli sink.
///
/// EACH FIXTURE ITS OWN AGENT ID: ai-core keeps per-agent state in a
/// process-global table keyed by id (the FIFO lock, the in-flight entry, the
/// calibration), and the tests run in parallel in one process.
struct Fx {
    k: Arc<Kernel>,
    id: String,
    created: Value,
    _tmp: TempDir,
}

impl Fx {
    async fn call(&self, payload: Value) -> Value {
        call(&self.k, &self.id, payload).await
    }

    /// Set the paired chat's request knobs (#632: they are the chat's, sent with each pass).
    async fn chat_knobs(&self, knobs: Value) {
        let chat = pair_chat(&self.k, &AgentId::from(self.id.as_str())).await;
        let mut payload = json!({"type": "update_agent", "id": chat.as_str()});
        for (key, v) in obj(knobs) {
            payload[key] = v;
        }
        let r = call(&self.k, "kernel_state", payload).await;
        assert!(r.get("error").is_none(), "{r}");
    }

    /// A send's ack, at once: the pass runs after it.
    async fn send_ack(&self, text: &str, extra: Value) -> Value {
        let mut payload = json!({"type": "send", "client_id": "cli", "text": text});
        for (key, v) in obj(extra) {
            payload[key] = v;
        }
        let ack = self.call(payload).await;
        assert_eq!(ack["accepted"], json!(true), "{ack}");
        ack
    }

    /// A send, then every agent quiet: its ack.
    async fn send(&self, text: &str, extra: Value) -> Value {
        let ack = self.send_ack(text, extra).await;
        assert!(
            fantastic_ai::state::settle(&self.k, Duration::from_secs(20)).await,
            "the agents never went quiet"
        );
        ack
    }

    /// The chat's conversation rows, as it holds them.
    async fn chat_rows(&self) -> Vec<Value> {
        self.call(json!({"type": "rows"})).await["rows"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The content of the chat's newest assistant row: its last pass's answer.
    async fn last_answer(&self) -> String {
        self.chat_rows()
            .await
            .iter()
            .rev()
            .find(|r| r["role"] == "assistant")
            .and_then(|r| r["content"].as_str())
            .unwrap_or_default()
            .to_string()
    }

    /// The contents of the chat's error rows: each failed pass's.
    async fn error_rows(&self) -> Vec<String> {
        self.chat_rows()
            .await
            .iter()
            .filter(|r| r["kind"] == "error")
            .filter_map(|r| r["content"].as_str().map(str::to_string))
            .collect()
    }
}

async fn kernel(engine: &Arc<FakeEngine>, meta: Value) -> Fx {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let id = format!(
        "fm_{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    );
    let tmp = TempDir::new().unwrap();
    let mut k = Kernel::new();

    k.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    k.bundles.register(
        HANDLER_MODULE,
        FoundationModelsBackendBundle::new(Arc::clone(engine) as Arc<dyn FmEngine>),
    );
    k.bundles.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    let k = Arc::new(k);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    let memory =
        fantastic_ram_store::test_support::memory_meta(&k, &id, json!({"cli": {"call": ["*"]}}))
            .await;
    let mut create = json!({
        "type": "create_agent",
        "parent_id": "kernel_state",
        "handler_module": HANDLER_MODULE,
        "id": id,
    });
    for (key, v) in memory.into_iter().chain(obj(meta)) {
        create[key] = v;
    }
    let created = call(&k, "kernel_state", create).await;
    Fx {
        k,
        id,
        created,
        _tmp: tmp,
    }
}

async fn call(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    // a chat verb goes to an ai_chat completing through this provider
    let verb = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // a verb the provider does not declare is a chat's: it goes to an ai_chat completing here
    let to = if verb != "boot"
        && fantastic_ai::declared::chat::VERBS
            .iter()
            .any(|v| v.name == verb)
    {
        pair_chat(k, &AgentId::from(target)).await
    } else {
        AgentId::from(target)
    };
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(to, payload)])
        .await
        .remove(0)
        .result
}

// ── the record schema ───────────────────────────────────────────────

#[test]
fn the_record_is_a_store_and_the_window() {
    let declared = fantastic_kernel::verbs::record_fields(&RECORD);
    let fields = declared["fields"].as_array().unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["caching", "memory_store_id", "context_window", "prices"]
    );
}

/// #970: `prices` has Anthropic's shape; an entry missing a base price, or a negative
/// price, is refused at the write, naming it.
#[test]
fn prices_take_anthropics_shape_and_a_bad_entry_is_refused() {
    let b = bundle(FakeEngine::new());
    let check =
        |prices: Value| at_the_write(&b, json!({"memory_store_id": "memory", "prices": prices}));
    assert_eq!(
        check(
            json!({"m": {"input": 0.1, "output": 0.2, "cache_read": 0.01, "cache_write_5m": 0.125}})
        ),
        None
    );
    assert_eq!(check(json!({"m": {"input": 0, "output": 0}})), None);
    assert!(check(json!({"m": {"input": 0.1}})).is_some_and(|e| e.contains("prices.m.output")));
    assert!(check(json!({"m": {"input": -1, "output": 0.2}}))
        .is_some_and(|e| e.contains("prices.m.input")));
    assert!(check(json!({"m": {"input": 0.1, "output": 0.2, "extra": 1}})).is_some());
}

/// What a write of `meta` to this bundle's record answers: the engine's refusal of a
/// field, else the bundle's own check. `None`: taken.
fn at_the_write(b: &FoundationModelsBackendBundle, meta: Value) -> Option<String> {
    let m = obj(meta);
    match fantastic_kernel::verbs::check_record(
        "update_agent",
        NAME,
        &m,
        &fantastic_kernel::declared::record::RECORD,
        &RECORD,
    ) {
        Err(r) => Some(fantastic_kernel::refusal::error_text(&r).unwrap_or_default()),
        Ok(()) => b.validate_meta(&m, &Map::new()),
    }
}

#[tokio::test]
async fn the_catalog_carries_the_schema_with_no_agent_existing() {
    let engine = Arc::new(FakeEngine::new().context_size(4096));
    let mut k = Kernel::new();

    k.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    k.bundles.register(
        HANDLER_MODULE,
        FoundationModelsBackendBundle::new(Arc::clone(&engine) as Arc<dyn FmEngine>),
    );
    let k = Arc::new(k);
    let tmp = TempDir::new().unwrap();
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    let r = call(
        &k,
        "kernel_state",
        json!({"type": "reflect", "bundles": "all"}),
    )
    .await;
    let bundles = r["bundles"].as_array().cloned().unwrap_or_default();
    let fm = bundles
        .iter()
        .find(|b| b["name"] == json!(NAME))
        .unwrap_or_else(|| panic!("no {NAME} in {r}"));
    assert!(fm["schema"]["fields"].is_array(), "{fm}");
}

// ── validate_meta ───────────────────────────────────────────────────

#[test]
fn an_off_device_field_is_refused_at_the_write() {
    let b = bundle(FakeEngine::new());
    // the record declares no endpoint, model or credentials: the engine refuses them by name
    for key in ["endpoint", "model", "credentials"] {
        let refused = at_the_write(&b, json!({key: "x", "memory_store_id": "memory"}));
        assert!(refused.is_some_and(|e| e.contains(key)), "{key}");
    }
    // a null clears nothing that was never there — still no such field
    assert!(at_the_write(&b, json!({"model": null, "memory_store_id": "memory"})).is_some());
}

#[test]
fn the_window_is_refused_outside_its_shape_and_the_knobs_are_the_chats() {
    let b = bundle(FakeEngine::new().context_size(4096));
    let check = |extra: Value| {
        let mut m = json!({"memory_store_id": "memory"});
        m.as_object_mut().unwrap().extend(obj(extra));
        at_the_write(&b, m)
    };
    // the request knobs are the chat's (#632): the provider's record has no such field
    for knob in [json!({"temperature": 0.7}), json!({"max_tokens": 256})] {
        assert!(
            check(knob.clone()).is_some_and(|e| e.contains("no record field")),
            "{knob}"
        );
    }
    let too_big = Some(TOO_BIG_4096.to_string());
    assert_eq!(check(json!({"context_window": 8192})), too_big);
    assert!(check(json!({"context_window": 0})).is_some_and(|e| e.contains("context_window")));
    assert_eq!(check(json!({"context_window": 2048})), None);
    assert_eq!(check(json!({"context_window": 4096})), None);
}

#[tokio::test]
async fn a_record_without_a_store_is_refused_at_create_naming_it() {
    let engine = Arc::new(FakeEngine::new());
    let fx = kernel(&engine, json!({"memory_store_id": null})).await;
    assert!(
        fx.created["error"]
            .as_str()
            .is_some_and(|e| e.contains("memory_store_id")),
        "{}",
        fx.created
    );
}

#[tokio::test]
async fn create_agent_refuses_an_off_device_field() {
    let engine = Arc::new(FakeEngine::new());
    let fx = kernel(&engine, json!({"model": "gpt"})).await;
    assert!(
        fx.created["error"]
            .as_str()
            .is_some_and(|e| e.contains("model")),
        "{}",
        fx.created
    );
}

// ── reflect ─────────────────────────────────────────────────────────

#[tokio::test]
async fn reflect_shows_availability_the_window_and_the_knobs() {
    let engine = Arc::new(FakeEngine::new().context_size(4096));
    let fx = kernel(&engine, json!({})).await;
    assert_eq!(fx.created["id"], json!(fx.id), "{}", fx.created);
    let r = fx.call(json!({"type": "reflect"})).await;
    assert_eq!(r["sentence"], json!(MAN));
    assert!(
        r["model"].is_null() && r["endpoint"].is_null(),
        "nothing off-device on the record"
    );
    assert_eq!(
        r["context_window"],
        json!(4096),
        "the model's window, not 128k"
    );
    assert_eq!(r["available"], json!(true));
    assert!(r["unavailable_reason"].is_null());
    assert_eq!(r["context_size"], json!(4096));
    // the extras ride AFTER the shared base, in this order
    // (the substrate's own keys — grants, tree — follow the bundle's reply)
    let keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
    let i = keys
        .iter()
        .position(|k| *k == "available")
        .expect("available");
    assert_eq!(
        keys[i..i + 3],
        ["available", "unavailable_reason", "context_size"]
    );
    assert!(keys.iter().position(|k| *k == "generating").unwrap() < i);
    // the verb list is rendered by the kernel from the declarations, not carried by the bundle
    assert!(!keys.contains(&"concurrency"));

    engine.set_availability(FmAvailability::Unavailable(
        FmReason::model_not_ready().to_string(),
    ));
    let r = fx.call(json!({"type": "reflect"})).await;
    assert_eq!(r["available"], json!(false));
    assert_eq!(r["unavailable_reason"], json!(FmReason::model_not_ready()));
}

/// THE EFFORT (#965): the on-device model has no reasoning control, so a chat's effort is
/// ignored: the pass is sent and answers, and `reflect` says so.
#[tokio::test]
async fn an_effort_is_ignored_and_reflect_says_so() {
    let engine = Arc::new(
        FakeEngine::new()
            .context_size(32768)
            .script(vec![vec![Step::Text(
                "ok {\"name\":\"done\",\"arguments\":{}}",
            )]]),
    );
    let fx = kernel(&engine, json!({})).await;
    fx.chat_knobs(json!({"effort": "max"})).await;
    fx.send("hi", json!({})).await;
    assert!(
        fx.last_answer().await.starts_with("ok"),
        "the pass answered"
    );
    assert_eq!(engine.requests().len(), 1);
    let r = fx.call(json!({"type": "reflect"})).await;
    assert_eq!(r["effort"], json!(effort_ignored()));
}

#[tokio::test]
async fn a_smaller_record_window_wins() {
    let engine = Arc::new(FakeEngine::new().context_size(4096));
    let fx = kernel(&engine, json!({"context_window": 3000})).await;
    let r = fx.call(json!({"type": "reflect"})).await;
    assert_eq!(r["context_window"], json!(3000));
    let s = fx.call(json!({"type": "context_status"})).await;
    assert_eq!(s["context_window"], json!(3000), "{s}");
    assert_eq!(s["budget"], json!(3000 - 1024), "{s}");
}

#[tokio::test]
async fn context_status_budgets_against_the_models_window() {
    let engine = Arc::new(FakeEngine::new().context_size(4096));
    let fx = kernel(&engine, json!({})).await;
    let s = fx.call(json!({"type": "context_status"})).await;
    assert_eq!(s["context_window"], json!(4096), "{s}");
    assert_eq!(s["budget"], json!(4096 - 1024), "{s}");
}

// ── messages -> one request ─────────────────────────────────────────

#[test]
fn system_text_becomes_instructions_and_the_last_user_message_the_prompt() {
    let r = FoundationModelsProvider::request(
        &[
            content("system", "you are fm"),
            content("user", "hi"),
            content("assistant", "hello"),
            content("system", "late note"),
            content("user", "again"),
        ],
        Some(0.2),
        Some(64),
    )
    .unwrap();
    assert_eq!(
        r,
        FmRequest {
            instructions: "you are fm\n\nlate note".to_string(),
            messages: vec![
                FmMessage {
                    role: "user".to_string(),
                    content: "hi".to_string()
                },
                FmMessage {
                    role: "assistant".to_string(),
                    content: "hello".to_string()
                },
            ],
            prompt: "again".to_string(),
            temperature: Some(0.2),
            max_tokens: Some(64),
        }
    );
}

#[test]
fn a_list_not_ending_in_a_user_message_is_refused() {
    let refusal =
        |m: &[Value]| raised(&FoundationModelsProvider::request(m, None, None).unwrap_err());
    assert_eq!(
        refusal(&[content("user", "a"), content("assistant", "b")]),
        NOT_A_USER_MESSAGE.replace("{role}", "assistant")
    );
    assert_eq!(
        refusal(&[content("system", "s")]),
        NOT_A_USER_MESSAGE.replace("{role}", "none")
    );
}

#[test]
fn the_request_json_is_the_headers_shape() {
    let r = FmRequest {
        instructions: "be \"terse\"".to_string(),
        messages: vec![FmMessage {
            role: "user".to_string(),
            content: "é\n".to_string(),
        }],
        prompt: "p".to_string(),
        temperature: Some(0.5),
        max_tokens: None,
    };
    assert_eq!(
        r.to_json(),
        r#"{"instructions":"be \"terse\"","messages":[{"role":"user","content":"é\n"}],"prompt":"p","temperature":0.5,"max_tokens":null}"#
    );
}

async fn drain(stream: ProviderStream) -> (String, Option<ProviderError>) {
    use futures_util::StreamExt;
    let mut stream = stream;
    let mut text = String::new();
    while let Some(ev) = stream.next().await {
        match ev {
            Ok(ProviderEvent::Token(t)) => text.push_str(&t),
            Err(e) => return (text, Some(e)),
        }
    }
    (text, None)
}

fn provider(engine: &Arc<FakeEngine>, max_tokens: Option<i64>) -> FoundationModelsProvider {
    FoundationModelsProvider {
        engine: Arc::clone(engine) as Arc<dyn FmEngine>,
        temperature: None,
        max_tokens,
        refusal: None,
        report: ReportCell::default(),
    }
}

#[tokio::test]
async fn a_side_calls_bound_overrides_the_records_and_the_prompt_count_is_reported() {
    let engine = Arc::new(FakeEngine::new().script(vec![vec![
        Step::Text("sum"),
        Step::Text("mary"),
        Step::PromptTokens(321),
    ]]));
    let p = provider(&engine, Some(900));
    let (text, err) = drain(p.chat(&[content("user", "x")], Some(50)).await.unwrap()).await;
    assert!(err.is_none());
    assert_eq!(text, "summary");
    assert_eq!(engine.requests()[0].max_tokens, Some(50));
    assert_eq!(p.report().prompt_tokens, Some(321));
    assert_eq!(
        p.report().stop_reason,
        None,
        "FM reports no stop reason; none is claimed"
    );
    // the record's bound when no side bound is given
    let _ = drain(p.chat(&[content("user", "x")], None).await.unwrap()).await;
    assert_eq!(engine.requests()[1].max_tokens, Some(900));
}

#[tokio::test]
async fn a_generation_failure_is_raised_under_the_bundles_name() {
    let engine = Arc::new(
        FakeEngine::new()
            .script(vec![vec![Step::Text("par")]])
            .failure("the on-device model failed: The session's transcript exceeded the model's context size."),
    );
    let p = provider(&engine, None);
    let (text, err) = drain(p.chat(&[content("user", "x")], None).await.unwrap()).await;
    assert_eq!(
        raised(&err.expect("must fail")),
        "RuntimeError: foundation_models_backend: the on-device model failed: The session's \
         transcript exceeded the model's context size."
    );
    assert_eq!(text, "par");
    assert_eq!(
        p.report().prompt_tokens,
        None,
        "a failed pass reports no count"
    );
}

// ── the stream's lifetime ───────────────────────────────────────────

#[tokio::test]
async fn dropping_a_live_stream_cancels_it_once_and_a_finished_one_not_at_all() {
    let engine = FakeEngine::new().hang();
    let req = FmRequest {
        instructions: String::new(),
        messages: vec![],
        prompt: "p".to_string(),
        temperature: None,
        max_tokens: None,
    };
    let mut s = engine.stream(&req);
    assert_eq!(s.next().await, Some(FmEvent::Text("ok ".to_string())));
    drop(s);
    assert_eq!(engine.cancels(), 1, "a live stream is cancelled on drop");

    let done = FakeEngine::new();
    let mut s = done.stream(&req);
    while let Some(ev) = s.next().await {
        if matches!(ev, FmEvent::Done { .. }) {
            break;
        }
    }
    drop(s);
    assert_eq!(done.cancels(), 0, "a finished stream has nothing to cancel");

    // an explicit cancel keeps the stream readable: `cancelled` follows
    let mut s = engine.stream(&req);
    s.cancel();
    let mut last = None;
    while let Some(ev) = s.next().await {
        last = Some(ev);
    }
    assert_eq!(
        last,
        Some(FmEvent::Done {
            error: Some(FM_CANCELLED.to_string()),
            prompt_tokens: -1
        })
    );
    drop(s);
    assert_eq!(engine.cancels(), 2, "one cancel, not a second on drop");
}

#[tokio::test]
async fn a_broken_bridge_delta_is_an_error_and_still_cancels_on_drop() {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n2 = Arc::clone(&n);
    let s = FmStream::new(rx, move || {
        n2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    tx.send(FmEvent::Broken("not UTF-8".to_string())).unwrap();
    let (_, err) = drain(events(s, ReportCell::default())).await;
    assert_eq!(
        err.map(|e| e.message),
        Some("foundation_models_backend: not UTF-8".to_string())
    );
    assert_eq!(
        n.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the generation is still running — it is cancelled"
    );
}

// ── whole passes through the kernel ──────────────────────────────────

/// The `max_tokens` the engine was asked for on one pass of a chat whose knobs are `knobs`.
async fn asked_max_tokens(window: i64, knobs: Value) -> Option<i64> {
    let engine = Arc::new(
        FakeEngine::new()
            .context_size(window)
            .script(vec![vec![Step::Text(
                "{\"name\":\"done\",\"arguments\":{}}",
            )]]),
    );
    let fx = kernel(&engine, json!({})).await;
    fx.chat_knobs(knobs).await;
    fx.send("hi", json!({})).await;
    engine.requests()[0].max_tokens
}

#[tokio::test]
async fn a_chat_with_no_max_tokens_asks_for_the_bounded_default() {
    // no `max_tokens` on the chat (#495): bounded, never above the model's window
    assert_eq!(asked_max_tokens(32768, json!({})).await, Some(32768));
    assert_eq!(asked_max_tokens(8192, json!({})).await, Some(8192));
    // the chat's own wins, even above the default
    assert_eq!(
        asked_max_tokens(32768, json!({"max_tokens": 20000})).await,
        Some(20000)
    );
}

#[tokio::test]
async fn a_send_streams_the_engines_text_and_replays_the_conversation_next_pass() {
    let engine = Arc::new(FakeEngine::new().context_size(32768).script(vec![
        vec![
            Step::Text("first "),
            Step::Text("{\"name\":\"done\",\"arguments\":{}}"),
            Step::PromptTokens(1200),
        ],
        vec![Step::Text("second {\"name\":\"done\",\"arguments\":{}}")],
    ]));
    let fx = kernel(&engine, json!({})).await;
    assert_eq!(fx.created["id"], json!(fx.id), "{}", fx.created);
    fx.chat_knobs(json!({"temperature": 0.1, "max_tokens": 300}))
        .await;
    fx.send("hi", json!({})).await;
    let one = fx.last_answer().await;
    assert!(one.starts_with("first "), "{one}");
    let req0 = engine.requests()[0].clone();
    assert!(
        !req0.instructions.is_empty(),
        "the system block is the instructions"
    );
    assert!(req0.messages.is_empty());
    // each message is its stored text: no time head (the date is the system block's)
    let body = |text: &str| -> String { text.to_string() };
    assert_eq!(body(&req0.prompt), "hi");
    assert_eq!((req0.temperature, req0.max_tokens), (Some(0.1), Some(300)));
    let status = fx.call(json!({"type": "context_status"})).await;
    assert_eq!(status["reported_prompt_tokens"], json!(1200), "{status}");

    fx.send("again", json!({})).await;
    let two = fx.last_answer().await;
    assert!(two.starts_with("second"), "{two}");
    let reqs = engine.requests();
    assert_eq!(reqs.len(), 2, "{reqs:?}");
    let roles: Vec<&str> = reqs[1].messages.iter().map(|t| t.role.as_str()).collect();
    assert_eq!(roles, ["user", "assistant"]);
    assert_eq!(
        reqs[1].messages[0].content, req0.prompt,
        "the stored row renders as it was sent"
    );
    assert!(body(&reqs[1].messages[1].content).starts_with("first "));
    assert!(!req0.instructions.is_empty() && req0.instructions.contains("This thread began on "));
    assert_eq!(body(&reqs[1].prompt), "again");
}

#[tokio::test]
async fn a_lean_system_prompt_pass_runs_in_the_real_on_device_window() {
    // 4096 tokens, the window the SDK reports on macOS 27.0: a caller's own
    // short system block is the instructions, verbatim, and the pass runs.
    let engine = Arc::new(FakeEngine::new().context_size(4096));
    let fx = kernel(&engine, json!({})).await;
    // the chat's record holds the prompt: a send carries none
    let chat = pair_chat(&fx.k, &AgentId::from(fx.id.as_str())).await;
    let up = call(
        &fx.k,
        "kernel_state",
        json!({"type": "update_agent", "id": chat.as_str(), "system_prompt": "Be terse."}),
    )
    .await;
    assert!(up.get("error").is_none(), "{up}");
    fx.send("hi", json!({})).await;
    let r = fx.last_answer().await;
    assert!(r.starts_with("ok "), "{r}");
    let instructions: Vec<String> = engine
        .requests()
        .into_iter()
        .map(|r| r.instructions)
        .collect();
    assert_eq!(instructions, ["Be terse."]);
}

#[tokio::test]
async fn the_default_system_block_fits_the_on_device_window() {
    // With the verb docs out of the reflects and the howto tight, the kernel's
    // default system block fits the 4096-token on-device window — the pass runs
    // with no `system_prompt`.
    let engine = Arc::new(FakeEngine::new().context_size(4096));
    let fx = kernel(&engine, json!({})).await;
    fx.send("hi", json!({})).await;
    let r = fx.last_answer().await;
    assert!(r.starts_with("ok "), "{r}");
    assert!(!engine.requests().is_empty(), "the model is called");
}

#[tokio::test]
async fn a_send_on_an_unavailable_model_fails_loud_naming_the_reason() {
    let engine =
        Arc::new(FakeEngine::new().unavailable(FmReason::apple_intelligence_not_enabled()));
    let fx = kernel(&engine, json!({})).await;
    assert_eq!(
        fx.created["id"],
        json!(fx.id),
        "creating the agent needs no model"
    );
    fx.send("hi", json!({})).await;
    let errs = fx.error_rows().await;
    let want = format!(
        "foundation_models_backend: the on-device model is unavailable: {}",
        FmReason::apple_intelligence_not_enabled()
    );
    assert!(errs.iter().any(|e| e.contains(&want)), "{errs:?}");
    assert!(
        engine.requests().is_empty(),
        "nothing reached the engine — and nothing else either"
    );
}

/// AN UNAVAILABLE MODEL IS PERMANENT: the provider's `complete` reply names it
/// `disabled`, so the chat gives up at once instead of asking again.
#[tokio::test]
async fn an_unavailable_model_is_a_failure_no_retry_mends() {
    let engine = Arc::new(FakeEngine::new().unavailable(FmReason::device_not_eligible()));
    let fx = kernel(&engine, json!({})).await;
    let r = fx
        .call(json!({"type": "complete", "rid": "c~1",
                     "messages": [{"role": "user", "content": "hi"}]}))
        .await;
    assert_eq!(
        r["reason"],
        json!(fantastic_kernel::refusal::DISABLED),
        "{r}"
    );
    assert!(engine.requests().is_empty());
}

#[tokio::test]
async fn unavailability_is_named_before_the_window_is_judged() {
    // The real window (4096) AND the default system block, which cannot fit: the
    // caller still reads WHY the model cannot answer, not `context_insufficient`
    // — the availability refusal comes first in the pass (swift `makeProvider`).
    let engine = Arc::new(
        FakeEngine::new()
            .context_size(4096)
            .unavailable(FmReason::device_not_eligible()),
    );
    let fx = kernel(&engine, json!({})).await;
    fx.send("hi", json!({})).await;
    let errs = fx.error_rows().await;
    let want = format!(
        "foundation_models_backend: the on-device model is unavailable: {}",
        FmReason::device_not_eligible()
    );
    assert!(errs.iter().any(|e| e.contains(&want)), "{errs:?}");
    assert!(engine.requests().is_empty());
}

#[tokio::test]
async fn a_kernel_cancel_of_the_send_cancels_the_on_device_stream() {
    let engine = Arc::new(FakeEngine::new().hang());
    let fx = Arc::new(kernel(&engine, json!({})).await);
    fx.send_ack("hi", json!({})).await;
    // wait for the generation to be in flight: the chat's pass (its provider completes it)
    let mut task_id = None;
    for _ in 0..200 {
        let table = call(&fx.k, "kernel", json!({"type": "ps"})).await;
        task_id = table["tasks"].as_array().and_then(|ts| {
            ts.iter()
                .find(|t| t["agent"] == json!(fx.id.as_str()) && t["verb"] == json!("complete"))
                .and_then(|t| t["id"].as_i64())
        });
        if task_id.is_some() && !engine.requests().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let task_id = task_id.expect("the in-flight request must be in `ps`");
    let r = call(
        &fx.k,
        "kernel",
        json!({"type": "cancel", "task_id": task_id}),
    )
    .await;
    assert_eq!(r["cancelled"], json!(true), "{r}");
    assert!(
        fantastic_ai::state::settle(&fx.k, Duration::from_secs(5)).await,
        "the pass must end once its request is cancelled"
    );
    assert!(
        fx.chat_rows().await.iter().any(|r| r["kind"] == "stopped"),
        "the cancelled pass ends as stopped: {:?}",
        fx.chat_rows().await
    );
    assert_eq!(engine.cancels(), 1, "the on-device stream was cancelled");
    let st = fx.call(json!({"type": "status"})).await;
    assert_eq!(st["generating"], json!(false));
}

#[tokio::test]
async fn an_unknown_type_names_the_bundle() {
    let engine = Arc::new(FakeEngine::new());
    let fx = kernel(&engine, json!({})).await;
    let r = fx.call(json!({"type": "nope"})).await;
    assert_eq!(r["reason"], json!("unhandled"), "{r}");
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("unknown verb 'nope'; ")),
        "{r}"
    );
}

// ── the readme, and the texts FMCore publishes ──────────────────────

fn swift_file(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("swift")
        .join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A swift source with its split string literals joined — `"a " + "b"` (across
/// lines too) reads `"a b"` — so a sentence can be found whole.
fn joined(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            // `"` ws* `+` ws* `"` → nothing
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && b[j] == b'+' {
                let mut k = j + 1;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < b.len() && b[k] == b'"' {
                    i = k + 1;
                    continue;
                }
            }
        }
        // copy one UTF-8 character
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The FMCore texts this crate spells itself, found verbatim in `FMCore.swift`
/// — so a rewording on either side fails here, not in production.
#[test]
fn the_pinned_texts_are_fmcores_words() {
    let core_src = joined(&swift_file("Sources/FantasticFMCore/FMCore.swift"));
    let has = |src: &str, what: &str, text: &str| {
        assert!(src.contains(text), "swift {what} does not say: {text}");
    };
    // FMCore's reason sentences and refusals — the ones this crate spells itself
    for reason in [
        FmReason::device_not_eligible(),
        FmReason::apple_intelligence_not_enabled(),
        FmReason::model_not_ready(),
    ] {
        has(&core_src, "FMCore", &format!("\"{reason}\""));
    }
    has(&core_src, "FMCore", &FmReason::platform("\\(what)"));
    has(&core_src, "FMCore", &unavailable_message("\\(reason)"));
    has(&core_src, "FMCore", &format!("\"{FM_CANCELLED}\""));
    has(
        &core_src,
        "FMCore",
        &format!(
            "FM_DOCUMENTED_CONTEXT_SIZE = {}",
            crate::engine::FM_DOCUMENTED_CONTEXT_SIZE
        ),
    );
}

#[test]
fn the_platform_refusal_is_fmcores_sentence() {
    assert_eq!(
        FmReason::platform("Linux"),
        "platform not macOS 26+ — this is Linux"
    );
    assert_eq!(
        FmAvailability::from_bridge_json(r#"{"available":true,"reason":null}"#),
        FmAvailability::Available
    );
    assert_eq!(
        FmAvailability::from_bridge_json(r#"{"available":false,"reason":"model not ready — x"}"#),
        FmAvailability::Unavailable("model not ready — x".to_string())
    );
    assert_eq!(
        FmAvailability::from_bridge_json("nope"),
        FmAvailability::Unavailable(
            "fm_availability answered something that is not {available, reason}: nope".to_string()
        ),
        "a broken bridge is never read as available"
    );
}

/// The engine every non-macOS build runs: it refuses, naming the platform, and
/// starts nothing.
#[tokio::test]
async fn off_macos_the_engine_refuses_naming_the_platform() {
    #[cfg(not(target_os = "macos"))]
    use crate::system::SystemEngine as Refusing;
    #[cfg(target_os = "macos")]
    use crate::system::{platform_name, ElsewhereEngine as Refusing};
    #[cfg(target_os = "macos")]
    {
        assert_eq!(platform_name("linux"), "Linux");
        assert_eq!(platform_name("ios"), "iOS");
        assert_eq!(platform_name("visionos"), "visionOS");
        assert_eq!(platform_name("freebsd"), "freebsd");
    }
    let e = Refusing::new();
    let reason = e
        .availability()
        .reason()
        .map(str::to_string)
        .expect("refused");
    assert!(
        reason.starts_with("platform not macOS 26+ — this is "),
        "{reason}"
    );
    assert_eq!(e.context_size(), crate::engine::FM_DOCUMENTED_CONTEXT_SIZE);
    let req = FmRequest {
        instructions: String::new(),
        messages: vec![],
        prompt: "p".to_string(),
        temperature: None,
        max_tokens: None,
    };
    let mut s = e.stream(&req);
    assert_eq!(
        s.next().await,
        Some(FmEvent::Done {
            error: Some(unavailable_message(&reason)),
            prompt_tokens: -1
        })
    );
    // and a bundle over it fails a send loud, before anything is assembled
    let p = FoundationModelsBackendBundle::new(Arc::new(Refusing::new()));
    let refusal = p
        .engine
        .availability()
        .reason()
        .map(|r| format!("{NAME}: {}", unavailable_message(r)));
    assert_eq!(
        refusal,
        Some(format!(
            "foundation_models_backend: the on-device model is unavailable: {reason}"
        ))
    );
}

/// The provider's ratatui view draws its default model and the models it lists, one read each.
#[test]
fn provider_ratatui_view_draws_default_and_models() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &bundle(FakeEngine::new()),
        &serde_json::Map::new(),
    )
    .expect("a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    assert!(view.subscribe.is_none(), "a provider holds no rows");
    let reads: Vec<&str> = view
        .blocks
        .iter()
        .filter_map(|b| b.read.as_ref().map(|r| r.verb.as_str()))
        .collect();
    assert_eq!(reads, ["capabilities", "models"]);
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert(
        "capabilities".into(),
        serde_json::json!({"model": "model_a", "capabilities": {}}),
    );
    replies.insert(
        "models".into(),
        serde_json::json!({"models": ["model_a", "model_b"], "default": "model_a"}),
    );
    let text = fantastic_ratatui::render_lines(&view, &replies, 40, 10).join("\n");
    for want in ["Default model", "default", "model_a", "model_b"] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
}
