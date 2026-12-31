//! A `model` the record leaves out is READ FROM THE SERVER.

use super::server::{self, served_model};
use super::*;
use fantastic_ai::credentials::CredentialError;
use fantastic_kernel::{Agent, Item};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn tags(names: &[&str]) -> String {
    let models: Vec<Value> = names
        .iter()
        .map(|n| json!({"name": n, "model": n, "size": 1}))
        .collect();
    json!({ "models": models }).to_string()
}

async fn ollama(body: String, status: u16) -> MockServer {
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body))
        .mount(&srv)
        .await;
    srv
}

async fn seen(srv: &MockServer) -> Vec<(String, Option<String>)> {
    srv.received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| {
            (
                r.url.path().to_string(),
                r.headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string),
            )
        })
        .collect()
}

pub(crate) struct NoKey;
#[async_trait]
impl KeySource for NoKey {
    async fn key(&self, _e: &str) -> Result<Option<String>, CredentialError> {
        Ok(None)
    }
}

struct Key;
#[async_trait]
impl KeySource for Key {
    async fn key(&self, _e: &str) -> Result<Option<String>, CredentialError> {
        Ok(Some("sekret".into()))
    }
}

#[tokio::test]
async fn the_one_served_model_is_read() {
    let srv = ollama(tags(&["qwen3:8b"]), 200).await;
    assert_eq!(
        server::read_model(&srv.uri(), &NoKey).await,
        Ok("qwen3:8b".to_string())
    );
    assert_eq!(seen(&srv).await, vec![("/api/tags".to_string(), None)]);
}

#[test]
fn a_server_without_one_model_refuses_naming_what_it_serves() {
    for (body, words) in [
        (
            tags(&["a:1", "b:2"]),
            "serves a:1, b:2 — not one model; set model on the record",
        ),
        (
            tags(&[]),
            "serves nothing — not one model; set model on the record",
        ),
        ("<html>".to_string(), "is not a model list"),
    ] {
        let e = served_model(&body, "u").unwrap_err();
        assert!(e.contains(words), "{e}");
    }
}

#[tokio::test]
async fn a_server_that_does_not_answer_refuses_naming_the_url() {
    let srv = ollama("nope".into(), 404).await;
    assert_eq!(
        server::read_model(&srv.uri(), &NoKey).await,
        Err(format!(
            "model: GET {}/api/tags answered HTTP 404 — the server (or a door in front of it) \
             does not serve it; set model on the record",
            srv.uri()
        ))
    );
    assert_eq!(
        server::read_model("http://127.0.0.1:1", &NoKey).await,
        Err(
            "model: GET http://127.0.0.1:1/api/tags failed — the server is not reachable \
             there; set model on the record"
                .to_string()
        )
    );
}

#[tokio::test]
async fn the_key_rides_the_model_list_when_the_record_names_one() {
    let srv = ollama(tags(&["m"]), 200).await;
    server::read_model(&srv.uri(), &Key).await.expect("read");
    assert_eq!(seen(&srv).await[0].1.as_deref(), Some("Bearer sekret"));
}

/// What a write of `meta` to an ollama_backend record answers: the engine's refusal
/// (by field name), `None` when it is taken.
fn at_the_write(meta: &Value) -> Option<Value> {
    fantastic_kernel::verbs::check_record(
        "update_agent",
        "ollama_backend",
        meta.as_object().unwrap(),
        &fantastic_kernel::declared::record::RECORD,
        &RECORD,
    )
    .err()
}

#[test]
fn a_record_with_only_endpoint_and_a_store_is_accepted() {
    let ok = json!({"endpoint": "http://o.test", "memory_store_id": "memory"});
    assert_eq!(at_the_write(&ok), None);
    let declared = fantastic_kernel::verbs::record_fields(&RECORD);
    let fields = declared["fields"].as_array().unwrap();
    let model = fields.iter().find(|f| f["name"] == "model").unwrap();
    assert_eq!(model["required"], json!(false));
    let cred = fields.iter().find(|f| f["name"] == "credentials").unwrap();
    assert_eq!(cred["required"], json!(false));
}

#[test]
fn caching_takes_the_two_modes_and_refuses_anything_else() {
    // the same two modes as every backend; ollama sends no cache marks on the wire
    for mode in ["none", "provider_cache"] {
        assert_eq!(at_the_write(&json!({"caching": mode})), None, "{mode}");
    }
    for mode in ["cleanup", "always"] {
        let refused = at_the_write(&json!({"caching": mode})).expect("refused");
        assert_eq!(refused["arg"], json!("caching"), "{refused}");
    }
}

// ─── through the kernel ─────────────────────────────────────────────────────

async fn mk(tmp: &TempDir, endpoint: &str) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, OllamaBackendBundle);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": "o1", "endpoint": endpoint, "memory_store_id": "memory"}),
    )
    .await;
    assert_eq!(r["id"], json!("o1"), "{r}");
    kernel
}

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload)],
    )
    .await
    .remove(0)
    .result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_reads_the_model_first() {
    let tmp = TempDir::new().unwrap();
    let srv = ollama(tags(&["qwen3:8b"]), 200).await;
    let kernel = mk(&tmp, &srv.uri()).await;
    call(
        &kernel,
        "o1",
        json!({"type": "complete", "rid": "r1", "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    let rec = helpers::agent_meta(&AgentId::from("o1"), &kernel);
    assert_eq!(rec["model"], json!("qwen3:8b"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_the_server_cannot_answer_is_refused() {
    let tmp = TempDir::new().unwrap();
    let srv = ollama("nope".into(), 404).await;
    let kernel = mk(&tmp, &srv.uri()).await;
    let r = call(
        &kernel,
        "o1",
        json!({"type": "complete", "rid": "r1", "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    // a 404 is permanent through the shared classifier (`provider::read_reason`): the
    // chain gives up at once instead of re-reading every pass; the field is still named
    assert_eq!(
        (&r["reason"], &r["arg"]),
        (&json!("not_found"), &json!("model")),
        "{r}"
    );
    let rec = helpers::agent_meta(&AgentId::from("o1"), &kernel);
    assert!(rec.get("model").is_none_or(Value::is_null));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verb_that_runs_no_pass_reads_nothing() {
    let tmp = TempDir::new().unwrap();
    let srv = ollama(tags(&["m"]), 200).await;
    let kernel = mk(&tmp, &srv.uri()).await;
    call(&kernel, "o1", json!({"type": "reflect"})).await;
    assert!(seen(&srv).await.is_empty());
}

#[tokio::test]
async fn the_key_rides_the_chat_only_when_set() {
    let srv = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("{\"message\":{\"content\":\"ok\"},\"done\":true}\n"),
        )
        .mount(&srv)
        .await;
    for (key, want) in [
        (Arc::new(Key) as Arc<dyn KeySource>, Some("Bearer sekret")),
        (Arc::new(NoKey) as Arc<dyn KeySource>, None),
    ] {
        let p = OllamaProvider {
            endpoint: srv.uri(),
            model: "m".into(),
            temperature: None,
            sampling: Default::default(),
            num_ctx: None,
            num_predict: None,
            effort: None,
            key,
            report: Default::default(),
            usage: Default::default(),
            stream_idle: fantastic_ai::provider::stream_idle_of(&serde_json::Map::new()),
        };
        let mut stream = p
            .chat(&[json!({"role": "user", "content": "hi"})], None)
            .await
            .expect("chat");
        while futures_util::StreamExt::next(&mut stream).await.is_some() {}
        let last = seen(&srv).await.pop().expect("a request");
        assert_eq!(last.1.as_deref(), want);
    }
}

/// A key the server refuses (401) on the pre-pass `/api/tags` read is PERMANENT through the
/// shared classifier (`provider::read_reason`).
#[tokio::test]
async fn a_refused_key_on_the_model_read_is_permanent() {
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&srv)
        .await;
    let (reason, _) = server::read_model_at(&srv.uri(), &NoKey).await.unwrap_err();
    assert_eq!(reason, fantastic_kernel::refusal::UNAUTHORIZED);
    // a server that cannot be reached is the link (#1320)
    let (reason, _) = server::read_model_at("http://127.0.0.1:1", &NoKey)
        .await
        .unwrap_err();
    assert_eq!(reason, fantastic_kernel::refusal::TRANSPORT_ERROR);
}

/// IMAGES (#622) on ollama's wire: a message whose image parts carry their bytes is sent
/// with ollama's `images`, each its base64 bytes, its text staying `content`; a message
/// with no image has no `images`, and one whose image went as alt text stays plain text.
#[test]
fn an_image_is_sent_as_ollama_s_images_field_beside_the_text() {
    let m = json!({"role": "user", "content": "look", "cache_mark": true, "images": [
        {"type": "image", "ref": 5, "media_type": "image/png", "data": "/wAQ"},
        {"type": "image", "ref": 6, "media_type": "image/jpeg", "data": "AAEC"},
    ]});
    assert_eq!(
        ollama_message(&m),
        json!({"role": "user", "content": "look", "images": ["/wAQ", "AAEC"]})
    );
    let plain = json!({"role": "user", "content": "[image 6: a red door]"});
    assert_eq!(ollama_message(&plain), plain);
}

/// The binary path end to end (#622): the image's bytes arrive as a `complete` with
/// `image` and the body at `data` (answered `{rid, image, bytes}`, no call to the
/// server); the request's `complete` then sends them in `images`; a second `complete`
/// naming the same image finds none (taken once) and is refused naming the ref.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_bytes_on_the_binary_path_reach_the_wire_as_base64() {
    let tmp = TempDir::new().unwrap();
    let srv = ollama(tags(&["m"]), 200).await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("{\"message\":{\"content\":\"ok\"},\"done\":true}\n"),
        )
        .mount(&srv)
        .await;
    let kernel = mk(&tmp, &srv.uri()).await;
    let item = Item::new(
        AgentId::from("o1"),
        json!({"type": "complete", "rid": "c~1", "image": {"ref": "5", "media_type": "image/png"}}),
    )
    .with_binary_key("data", vec![0xff, 0x00, 0x10]);
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![item])
        .await
        .remove(0)
        .result;
    assert_eq!(r, json!({"rid": "c~1", "image": "5", "bytes": 3}));
    assert!(
        seen(&srv).await.is_empty(),
        "the bytes call reaches no server"
    );
    let r = call(
        &kernel,
        "o1",
        json!({"type": "complete", "rid": "c~1", "model": "m", "messages": [
            {"role": "user", "content": "what", "images": [{"type": "image", "ref": 5}]}]}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let reqs = srv.received_requests().await.unwrap();
    let chat = reqs
        .iter()
        .find(|q| q.url.path() == "/api/chat")
        .expect("a chat");
    let body: Value = serde_json::from_slice(&chat.body).unwrap();
    assert_eq!(
        body["messages"],
        json!([{"role": "user", "content": "what", "images": ["/wAQ"]}])
    );
    let r = call(
        &kernel,
        "o1",
        json!({"type": "complete", "rid": "c~1", "model": "m", "messages": [
            {"role": "user", "content": "again", "images": [{"type": "image", "ref": 5}]}]}),
    )
    .await;
    assert!(
        r["error"]
            .as_str()
            .unwrap_or_default()
            .contains("image ref 5"),
        "{r}"
    );
}

/// A kernel with an ollama provider `o1` whose memory store is a real (RAM) one.
async fn mk_with_store(tmp: &TempDir, endpoint: &str) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, OllamaBackendBundle);
    kernel.bundles.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let mut payload = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
        "id": "o1", "endpoint": endpoint, "model": "vis", "models": ["vis", "txt"]});
    for (k, v) in fantastic_ram_store::test_support::memory_meta(&kernel, "o1", json!({})).await {
        payload[k] = v;
    }
    let r = call(&kernel, "kernel_state", payload).await;
    assert_eq!(r["id"], json!("o1"), "{r}");
    kernel
}

/// IMAGE SUPPORT (#622) is set in the provider's config, never detected: with no
/// `capabilities` setting every model it names has no images, and the `capabilities`
/// verb answers `reflect`'s map with the record's model; the setting turns one model on
/// (its limits as written), another stays off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_support_comes_from_the_capabilities_setting_not_detection() {
    let tmp = TempDir::new().unwrap();
    let srv = ollama(tags(&["vis", "txt"]), 200).await;
    let kernel = mk_with_store(&tmp, &srv.uri()).await;
    let r = call(&kernel, "o1", json!({"type": "reflect"})).await;
    assert_eq!(
        r["capabilities"],
        json!({"vis": {"images": false}, "txt": {"images": false}}),
        "{r}"
    );
    let c = call(&kernel, "o1", json!({"type": "capabilities"})).await;
    assert_eq!(c["capabilities"], r["capabilities"], "{c}");
    assert_eq!(c["model"], json!("vis"), "{c}");
    assert!(
        seen(&srv).await.is_empty(),
        "nothing is asked of the server"
    );

    let store = fantastic_ai::helpers::agent_meta(&AgentId::from("o1"), &kernel)["memory_store_id"]
        .as_str()
        .expect("store")
        .to_string();
    let kept =
        json!({"vis": {"images": true, "max_images": 4, "max_bytes": 1000, "max_pixels": 2000}});
    let w = fantastic_kernel::test_support::as_agent(AgentId::from("o1"), async {
        fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from(store.as_str()),
            json!({"type": "append", "rows": [{"kind": "setting", "name": "capabilities", "value": kept}]}),
        )])
        .await
        .remove(0)
        .result
    })
    .await;
    assert!(w.get("error").is_none(), "{w}");
    let r = call(&kernel, "o1", json!({"type": "reflect"})).await;
    assert_eq!(r["capabilities"]["vis"], kept["vis"], "{r}");
    assert_eq!(r["capabilities"]["txt"], json!({"images": false}), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_models_verb_lists_every_model_of_the_server() {
    let tmp = TempDir::new().unwrap();
    let srv = ollama(tags(&["qwen3:8b", "gemma3:4b"]), 200).await;
    let kernel = mk(&tmp, &srv.uri()).await;
    let r = call(&kernel, "o1", json!({"type": "models"})).await;
    assert_eq!(r["models"], json!(["qwen3:8b", "gemma3:4b"]), "{r}");
    // the record still names none: a list is no choice
    let rec = helpers::agent_meta(&AgentId::from("o1"), &kernel);
    assert!(rec.get("model").is_none(), "{rec:?}");
}
