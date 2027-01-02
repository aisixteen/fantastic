//! SETUP INSIDE A CHAT, on the first-run tree (#1474): the chat `lead` has no provider, so its
//! setup backend (a script, no model) speaks first in it, makes a provider that answers and
//! puts the chat on it. `setup`, called on the chat, brings it back to change one part. The
//! person is the TUI's channel, answering each question; the model's server is a stand-in on
//! this computer that checks the key and the model.
//!
//! Its own integration binary: the bundles clamp against the process cwd and the user home
//! is an env var, both process-global (see `boot_kernel_public.rs`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fantastic_kernel::{AgentId, Item, Kernel};
use fantastic_tui::{boot_kernel, seed_dir_with, stop_kernel};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The stand-in server: an OpenAI-form one. `key`: the one it takes (none: any request).
#[derive(Default)]
struct Served {
    key: Option<String>,
    models: Vec<String>,
    /// Every request: its path, its authorization, its body.
    seen: Vec<(String, String, Value)>,
}

type Server = Arc<Mutex<Served>>;

async fn server(key: Option<&str>, models: &[&str]) -> (Server, String) {
    let state: Server = Arc::new(Mutex::new(Served {
        key: key.map(str::to_string),
        models: models.iter().map(|m| (*m).to_string()).collect(),
        seen: Vec::new(),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let s = Arc::clone(&state);
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(answer(sock, Arc::clone(&s)));
        }
    });
    (state, url)
}

async fn answer(mut sock: tokio::net::TcpStream, state: Server) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let (head, mut body) = loop {
        let Ok(n) = sock.read(&mut buf).await else {
            return;
        };
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break (
                String::from_utf8_lossy(&raw[..at]).to_string(),
                raw[at + 4..].to_vec(),
            );
        }
    };
    let header = |name: &str| {
        head.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_default()
    };
    let length: usize = header("content-length").parse().unwrap_or(0);
    while body.len() < length {
        let Ok(n) = sock.read(&mut buf).await else {
            return;
        };
        if n == 0 {
            return;
        }
        body.extend_from_slice(&buf[..n]);
    }
    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let auth = header("authorization");
    let (status, kind, text) = {
        let mut s = state.lock().unwrap();
        s.seen.push((path.clone(), auth.clone(), body.clone()));
        let allowed = s.key.as_ref().is_none_or(|k| auth == format!("Bearer {k}"));
        let model = body["model"].as_str().unwrap_or("");
        if !allowed {
            (
                "401 Unauthorized",
                "application/json",
                json!({"error": {"message": "wrong key"}}).to_string(),
            )
        } else if path.ends_with("/models") {
            let data: Vec<Value> = s.models.iter().map(|m| json!({"id": m})).collect();
            (
                "200 OK",
                "application/json",
                json!({"data": data}).to_string(),
            )
        } else if !s.models.iter().any(|m| m == model) {
            (
                "404 Not Found",
                "application/json",
                json!({"error": {"message": "no such model"}}).to_string(),
            )
        } else {
            let part = json!({"model": model, "choices": [{"index": 0, "delta": {"content": "ready"}, "finish_reason": "stop"}],
                              "usage": {"prompt_tokens": 5, "completion_tokens": 1}});
            (
                "200 OK",
                "text/event-stream",
                format!("data: {part}\n\ndata: [DONE]\n\n"),
            )
        }
    };
    let out = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = sock.write_all(out.as_bytes()).await;
}

/// A product's provider with no address yet, which the chat and the setup backend may call: no
/// choice of the setup before somebody fills it in.
const BY_HAND: &str = "agents:
  - id: '@root'
    agents:
      - {id: by_hand, handler_module: anthropic_backend.tools, memory_store_id: memory, can: {memory: {call: [append, read, search]}}}
  - {bundle: canvas.tools, can: {by_hand: {call: [complete]}}}
  - {bundle: ai_chat.tools, can: {by_hand: {call: [complete]}}}
  - {bundle: setup_backend.tools, can: {by_hand: {call: [complete]}}}
";

fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("fc-setup-chat-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn booted(dir: &std::path::Path) -> Arc<Kernel> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(move |r: Result<Arc<Kernel>, String>| async move {
        let _ = tx.send(r);
    });
    let served = fantastic_tui::done(|_| async {});
    boot_kernel(
        &dir.join(".fantastic"),
        dir,
        &[],
        None,
        None,
        started,
        served,
    )
    .await;
    tokio::time::timeout(Duration::from_secs(120), rx)
        .await
        .expect("started (hang guard)")
        .expect("started once")
        .expect("boots")
}

/// The person and what they see.
struct Person {
    k: Arc<Kernel>,
    /// The chat they write to.
    chat: &'static str,
    /// The number of the last question answered.
    last: i64,
}

/// A question the chat shows.
#[derive(Debug, Clone)]
struct Question {
    re: i64,
    text: String,
    options: Vec<String>,
}

impl Person {
    async fn call(&self, target: &str, payload: Value) -> Value {
        let item = Item::new(AgentId::from(target), payload);
        fantastic_kernel::test_support::send_settled(&self.k, vec![item])
            .await
            .remove(0)
            .result
    }

    /// The rows of the chat, for a failure.
    async fn talk(&self) -> String {
        let r = self
            .call(self.chat, json!({"type": "rows", "limit": 1000}))
            .await;
        let rows = r["rows"].as_array().cloned().unwrap_or_default();
        let line = |r: &Value| {
            let text: String = r["content"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(700)
                .collect();
            format!("{}: {text}\n", r["role"].as_str().unwrap_or(""))
        };
        rows.iter().map(line).collect()
    }

    /// The next question: the newest one after the last answered, once the chat rests on it.
    async fn question(&mut self) -> Question {
        for _ in 0..300 {
            let r = self.call(self.chat, json!({"type": "inquiries"})).await;
            let open = r["open"].as_array().or(r["inquiries"].as_array()).cloned();
            let newest = open
                .unwrap_or_default()
                .into_iter()
                .max_by_key(|q| q["re"].as_i64());
            if let Some(q) = newest.filter(|q| q["re"].as_i64() > Some(self.last)) {
                let options = q["options"].as_array().cloned().unwrap_or_default();
                return Question {
                    re: q["re"].as_i64().unwrap(),
                    text: q["text"].as_str().unwrap_or("").to_string(),
                    options: options
                        .iter()
                        .filter_map(|o| Some(o.as_str()?.to_string()))
                        .collect(),
                };
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no new question:\n{}", self.talk().await);
    }

    /// The person writes `text`, as the answer to `re` or as a plain message.
    async fn write(&mut self, text: &str, re: Option<i64>) -> Value {
        let mut say = json!({"type": "send", "text": text, "client_id": "tui"});
        if let Some(re) = re {
            say["re"] = json!(re);
            self.last = re;
        }
        self.call(
            "tui",
            json!({"type": "inbound_call", "item": {"target": self.chat, "payload": say}}),
        )
        .await
    }

    /// The question now shown starts with `text`; it is answered with `with`.
    async fn answers(&mut self, text: &str, with: &str) -> Question {
        let q = self.question().await;
        if !q.text.contains(text) {
            panic!("asked {q:?}, not {text:?}:\n{}", self.talk().await);
        }
        self.write(with, Some(q.re)).await;
        q
    }

    /// The chat's last answer without a question, once it holds `text`.
    async fn told(&self, text: &str) -> String {
        for _ in 0..300 {
            let talk = self.talk().await;
            if talk.contains(text) {
                return talk;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let talk = self.talk().await;
        let tail: Vec<&str> = talk.lines().rev().take(12).collect();
        panic!(
            "never said {text:?}, the newest first:\n{}",
            tail.join("\n")
        );
    }

    async fn record(&self, id: &str) -> Value {
        self.call(id, json!({"type": "reflect"})).await
    }

    /// The entry of the chat's key: it carries the start of the project's own id.
    async fn entry(&self) -> String {
        format!("{}_key_{}", self.chat, self.project().await)
    }

    async fn project(&self) -> String {
        let root = self.record("kernel").await;
        root["guid"].as_str().expect("the root has a guid")[..8].to_string()
    }
}

/// A plain request to the address leg, as an AI agent of the person's makes it.
async fn http(url: &str, method: &str, body: &Value) -> Value {
    let (host, path) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let body = if method == "GET" {
        String::new()
    } else {
        body.to_string()
    };
    let mut sock = tokio::net::TcpStream::connect(host).await.unwrap();
    let head = format!("{method} /{path} HTTP/1.1\r\nhost: {host}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
    sock.write_all(head.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).await.unwrap();
    let raw = String::from_utf8_lossy(&raw).to_string();
    let json = raw
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    let (from, to) = (
        json.find('{').unwrap_or(0),
        json.rfind('}').map_or(0, |i| i + 1),
    );
    serde_json::from_str(&json[from..to]).unwrap_or(Value::String(raw))
}

impl Person {
    /// The new key is to be kept in `store`, in a file.
    async fn kept_in(&mut self, store: &str) -> Question {
        let place = format!("In a file ({store})");
        self.answers("Where is the key to be kept?", &place).await
    }

    /// `setup` is called on the chat: it asks what to change.
    async fn comes_back(&mut self, with: &str) -> Question {
        let r = self.call(self.chat, json!({"type": "setup"})).await;
        assert_eq!(r, json!({"setup": true, "backend": "setup"}));
        self.answers("uses ", with).await
    }

    /// What `target` answers when agent `who` calls it.
    async fn as_agent(&self, who: &str, target: &str, payload: Value) -> Value {
        let item = Item::new(AgentId::from(target), payload);
        let sent = fantastic_kernel::test_support::settled(&self.k, vec![item]);
        fantastic_kernel::test_support::as_agent(who, sent)
            .await
            .remove(0)
            .result
    }

    /// The ids of the whole tree.
    /// What the chat's `status` says of a model for its next pass.
    async fn no_model(&self) -> Value {
        self.call(self.chat, json!({"type": "status"})).await["no_model"].clone()
    }

    async fn ids(&self) -> Vec<String> {
        let r = self
            .call("kernel", json!({"type": "reflect", "tree": "ids"}))
            .await;
        let ids = r["tree"].as_array().cloned().unwrap_or_default();
        ids.iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect()
    }

    /// The chat's words that hold `text`, counted.
    async fn count(&self, text: &str) -> usize {
        self.talk()
            .await
            .lines()
            .filter(|l| l.starts_with("assistant: ") && l.contains(text))
            .count()
    }

    /// `text` is said once more than `before`.
    async fn told_again(&self, text: &str, before: usize) {
        for _ in 0..300 {
            if self.count(text).await > before {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.told("\u{0}never").await;
    }
}

/// FIRST TIME, nothing there: each stage, then one `Apply` that makes and tests it.
async fn first_time(me: &mut Person, server: &Server, url: &str) {
    me.question().await;
    assert_eq!(me.no_model().await, json!(true), "no model reads here yet");
    let q = me.answers("This chat has no AI yet", "3").await;
    assert_eq!(
        q.options,
        ["My AI agent does it", "Expose MCP", "I do it here"]
    );
    // an answer that is none of them: the same question again, and nothing is guessed
    let q = me.answers("Which provider?", "what is this").await;
    assert_eq!(
        q.options,
        [
            "Anthropic",
            "OpenAI",
            "OpenAI-compatible server",
            "Ollama",
            "vLLM"
        ]
    );
    me.answers(
        "\"what is this\" is none of the answers.\nWhich provider?",
        "3",
    )
    .await;
    me.answers("address of the server", "localhost").await;
    me.answers("starts with http", url).await;
    let q = me.question().await;
    // a message in the composer answers nothing; the question stands
    me.write("hm", None).await;
    me.told("The question below takes the answer").await;
    me.write("no key", Some(q.re)).await;
    me.answers("Which model?", "small").await;
    me.answers("Settings?", "Keep as they are").await;
    let q = me.question().await;
    assert!(
        q.text.contains(url) && q.text.contains("model small"),
        "{q:?}"
    );
    assert!(
        !me.ids().await.contains(&"lead_provider".to_string()),
        "nothing is made before Apply"
    );
    assert_eq!(me.record("lead").await["backend"], Value::Null);
    assert!(server.lock().unwrap().seen.is_empty());
    me.write("Apply", Some(q.re)).await;
    me.told("Done: `lead` runs on OpenAI-compatible server, model small")
        .await;
    let again = me.write("Apply", Some(q.re)).await;
    assert!(
        again.get("error").is_some(),
        "one answer per question: {again}"
    );
    assert_eq!(server.lock().unwrap().seen.len(), 1);
    let lead = me.record("lead").await;
    assert_eq!(
        (&lead["model"], &lead["provider_id"], &lead["backend"]),
        (
            &json!("small"),
            &json!("lead_provider"),
            &json!("openai_backend")
        )
    );
    // THE SAME CHAT GOES ON with the model, which reads what was said and holds no line on a key
    me.write("who are you?", None).await;
    me.told("assistant: ready").await;
    let asked = server.lock().unwrap().seen.last().unwrap().2.to_string();
    assert!(asked.contains("who are you?"), "{asked}");
    // one message: its request, and the question about its answer with no call (#1527). No more: a chat that held
    // nothing before its setup has nothing to choose a view of (#1495)
    assert_eq!(server.lock().unwrap().seen.len(), 3);
    let read = me
        .as_agent("lead", "cli_credentials", json!({"type": "list"}))
        .await;
    assert!(read.get("error").is_some(), "{read}");
}

/// THE MODEL from the server's own list; a wrong one, and the old values back.
async fn another_model(me: &mut Person) {
    me.comes_back("Model").await;
    me.answers("Which model?", "Show its models").await;
    let q = me.answers("Which model?", "big").await;
    assert_eq!(q.options, ["small", "big"]);
    me.answers("model big", "Apply").await;
    me.told("Done: `lead` runs on OpenAI-compatible server, model big")
        .await;
    assert_eq!(me.record("lead").await["model"], "big");

    me.comes_back("Model").await;
    me.answers("Which model?", "nope").await;
    me.answers("model nope", "Apply").await;
    let q = me
        .answers("does not work yet", "Put the old values back")
        .await;
    assert_eq!(q.options[0], "Model", "{q:?}");
    me.told("The old values are back").await;
    assert_eq!(me.record("lead_provider").await["model"], "big");
    assert_eq!(me.record("lead").await["model"], "big");
}

/// THE KEY: the server wants one now. The person saves it from a terminal; no key is in the chat.
async fn a_key(me: &mut Person, server: &Server) {
    server.lock().unwrap().key = Some("k-good".into());
    let q = me.comes_back("Test").await;
    assert!(q.options.contains(&"Test".to_string()));
    let q = me.answers("does not work yet", "1").await;
    assert_eq!(q.options[0], "Key", "{q:?}");
    me.answers("need a key", "It needs a key").await;
    // the keychain is offered where the system has one, and nothing is asked where it has none
    if fantastic_credential_store::keychain::HERE {
        let q = me.kept_in("cli_credentials").await;
        assert_eq!(
            q.options[1],
            "In the keychain of this computer (keychain_credentials)"
        );
    }
    let q = me.question().await;
    assert_eq!(q.options, ["Key is saved"]);
    me.told("read -rs FANTASTIC_KEY").await;
    let set = json!({"type": "set", "ref": me.entry().await, "fields": {"api_key": "k-good"}});
    let saved = me.call("cli_credentials", set).await;
    assert!(saved.get("error").is_none(), "{saved}");
    me.write("Key is saved", Some(q.re)).await;
    let before = me.count("Done: `lead` runs").await;
    me.answers("key saved in cli_credentials", "Apply").await;
    me.told_again("Done: `lead` runs", before).await;
    assert_eq!(
        server.lock().unwrap().seen.last().unwrap().1,
        "Bearer k-good"
    );
    assert!(!me.talk().await.contains("k-good"), "a key is in the chat");

    // no test uses the keychain of the computer it runs on
    let file = json!({"type": "update_agent", "id": "keychain_credentials", "backend": "file"});
    let r = me.call("kernel", file).await;
    assert!(r.get("error").is_none(), "{r}");

    // another key takes an entry of its own; the old one is forgotten once the new one works
    let entry = me.entry().await;
    me.comes_back("Key").await;
    me.kept_in("cli_credentials").await;
    let q = me.question().await;
    server.lock().unwrap().key = Some("k-new".into());
    let set = json!({"type": "set", "ref": format!("{entry}_2"), "fields": {"api_key": "k-new"}});
    let saved = me.call("cli_credentials", set).await;
    assert!(saved.get("error").is_none(), "{saved}");
    me.write("1", Some(q.re)).await;
    let before = me.count("Done: `lead` runs").await;
    me.answers("key saved in cli_credentials", "Apply").await;
    me.told_again("Done: `lead` runs", before).await;
    assert_eq!(
        server.lock().unwrap().seen.last().unwrap().1,
        "Bearer k-new"
    );
    let old = me.call("cli_credentials", json!({"type": "list"})).await;
    let old = old["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["ref"] == entry.as_str())
        .cloned();
    assert_eq!(
        old.unwrap_or_default()["fields"],
        json!([]),
        "the old key is gone"
    );
}

/// ANOTHER PLACE for the key: a wrong one is saved in the first store, the right one in the
/// second. The first store is left with no key at all, the one the chat ran on included.
async fn another_store(me: &mut Person, server: &Server) {
    server.lock().unwrap().key = Some("k-moved".into());
    let entry = me.entry().await;
    let set = |key: &str| json!({"type": "set", "ref": entry, "fields": {"api_key": key}});
    me.comes_back("Key").await;
    me.kept_in("cli_credentials").await;
    let q = me.question().await;
    let saved = me.call("cli_credentials", set("k-wrong")).await;
    assert!(saved.get("error").is_none(), "{saved}");
    me.write("Key is saved", Some(q.re)).await;
    me.answers("key saved in cli_credentials", "Apply").await;
    me.answers("does not work yet", "Key").await;
    me.kept_in("keychain_credentials").await;
    let q = me.question().await;
    let saved = me.call("keychain_credentials", set("k-moved")).await;
    assert!(saved.get("error").is_none(), "{saved}");
    me.write("Key is saved", Some(q.re)).await;
    let before = me.count("Done: `lead` runs").await;
    me.answers("key saved in keychain_credentials", "Apply")
        .await;
    me.told_again("Done: `lead` runs", before).await;
    assert_eq!(
        server.lock().unwrap().seen.last().unwrap().1,
        "Bearer k-moved"
    );
    let left = me.call("cli_credentials", json!({"type": "list"})).await;
    let left = left["refs"].as_array().cloned().unwrap_or_default();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.iter().all(|r| r["fields"] == json!([])), "{left:?}");
}

/// THE SETTINGS, each once; a value that does not fit is asked for again.
async fn settings(me: &mut Person) {
    me.comes_back("Settings").await;
    me.answers("Settings?", "Temperature").await;
    me.answers("Temperature?", "7").await;
    me.answers("\"7\" does not fit here.", "0.5").await;
    me.answers("Settings?", "Thinking effort").await;
    me.answers("How much may the model think?", "high").await;
    me.answers("Settings?", "Context length").await;
    me.answers("How many tokens does the model's context hold?", "64000")
        .await;
    me.answers("Settings?", "Keep as they are").await;
    let before = me.count("Done: `lead` runs").await;
    me.answers(
        "thinking effort high, temperature 0.5, longest answer 4096, context length 64000",
        "Apply",
    )
    .await;
    me.told_again("Done: `lead` runs", before).await;
    let p = me.record("lead_provider").await;
    assert_eq!(
        (&p["temperature"], &p["effort"]),
        (&json!(0.5), &json!("high")),
        "{p}"
    );
    assert_eq!(me.record("lead").await["context_window"], 64000);
}

/// ANOTHER PROVIDER beside the one that runs: a failed one leaves nothing, a good one replaces it.
async fn another_provider(me: &mut Person) {
    let (_, url) = server(None, &["other"]).await;
    let ids = me.ids().await.len();
    for (model, works) in [("nope", false), ("other", true)] {
        me.comes_back("Other provider").await;
        me.answers("Which provider?", "OpenAI-compatible server")
            .await;
        me.answers("address of the server", &url).await;
        me.answers("need a key", "1").await;
        me.answers("Which model?", model).await;
        me.answers("Settings?", "1").await;
        me.answers(&format!("model {model}"), "Apply").await;
        if works {
            me.told("Done: `lead` runs on OpenAI-compatible server, model other")
                .await;
        } else {
            let q = me.question().await;
            assert_eq!(me.record("lead").await["provider_id"], "lead_provider");
            let before = me.count("The old values are back").await;
            me.write("Put the old values back", Some(q.re)).await;
            me.told_again("The old values are back", before).await;
        }
        assert_eq!(me.ids().await.len(), ids, "{:?}", me.ids().await);
    }
    assert_eq!(me.record("lead").await["provider_id"], "lead_provider_2");
    // `Test` changes nothing, however often
    for _ in 0..2 {
        let before = me.count("It works: the model of `lead` answered").await;
        me.comes_back("Test").await;
        me.told_again("It works: the model of `lead` answered", before)
            .await;
    }
    assert_eq!(me.ids().await.len(), ids);
}

/// AN AI AGENT OF THE PERSON'S, by the address and the calls the chat shows it, in a second
/// chat with no provider: the same setup backend serves it.
async fn by_agent(me: &mut Person) {
    let (server, address) = server(Some("k-mine"), &["mine"]).await;
    let line = json!({"call": ["complete", "watch", "capabilities"]});
    let store = json!({"call": ["append", "read", "copy", "search", "put_bytes", "get_bytes"]});
    let chat = json!({"type": "create_agent", "parent_id": "canvas_root", "id": "other", "handler_module": "ai_chat.tools",
                      "setup_aibackend_id": "setup", "memory_store_id": "memory", "can": {"setup": line, "memory": store}});
    let r = me.call("kernel", chat).await;
    assert!(r.get("error").is_none(), "{r}");
    me.chat = "other";
    me.answers("This chat has no AI yet", "My AI agent does it")
        .await;
    let q = me.question().await;
    let talk = me
        .told("Make the provider of the AI chat `other` in my running Fantastic")
        .await;
    let from = talk.find("on this computer at ").unwrap() + "on this computer at ".len();
    let url = talk[from..]
        .split(|c: char| c.is_whitespace() || c == '\\')
        .next()
        .unwrap()
        .to_string();
    me.write("Check", Some(q.re)).await;
    let q = me.question().await;
    assert!(
        q.text.contains("There is no agent \"other_provider\" yet."),
        "{q:?}"
    );
    let r = http(
        &format!("{url}/_reflect/setup?tree=none&bundles=all"),
        "GET",
        &Value::Null,
    )
    .await;
    let bundles = r["bundles"].as_array().cloned().unwrap_or_default();
    assert!(bundles.iter().any(|b| b["name"] == "openai_backend"), "{r}");
    let provider = json!({"type": "create_agent", "parent_id": "setup", "id": "other_provider", "handler_module": "openai_backend.tools",
                          "endpoint": address, "model": "mine"});
    // it may make that and nothing more
    let far = json!({"type": "delete_agent", "id": "files"});
    let lead = json!({"type": "update_agent", "id": "lead", "model": "mine"});
    for body in [far, lead, provider] {
        let r = http(&format!("{url}/kernel"), "POST", &body).await;
        assert_eq!(r["status"], "accepted", "{r}");
    }
    let mut made = Value::Null;
    for _ in 0..200 {
        made = http(
            &format!("{url}/_reflect/other_provider"),
            "GET",
            &Value::Null,
        )
        .await;
        if made["model"] == "mine" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(made["model"], "mine", "{made}");
    assert!(me.ids().await.contains(&"files".to_string()));
    assert_eq!(me.record("lead").await["model"], "other");

    // `Check` finds what is missing: this server wants a key, and the person is asked for it
    me.write("Check", Some(q.re)).await;
    let q = me.answers("does not work yet", "Key").await;
    assert_eq!(q.options[0], "Key", "{q:?}");
    me.answers("need a key", "It needs a key").await;
    me.kept_in("cli_credentials").await;
    let q = me.question().await;
    let set = json!({"type": "set", "ref": format!("other_key_{}", me.project().await), "fields": {"api_key": "k-mine"}});
    let saved = me.call("cli_credentials", set).await;
    assert!(saved.get("error").is_none(), "{saved}");
    me.write("Key is saved", Some(q.re)).await;
    me.answers("model mine", "Apply").await;
    me.told("Done: `other` runs on OpenAI-compatible server, model mine")
        .await;
    assert_eq!(
        server.lock().unwrap().seen.last().unwrap().1,
        "Bearer k-mine"
    );
}

/// CONFIGURED FROM OUTSIDE: a chat made with its provider never sees a setup; one that gets its
/// provider while its setup asks is answered by the model from the next message on, and the
/// question closes. `setup` still brings it back, and leaving changes nothing.
async fn from_outside(me: &mut Person) {
    let line = json!({"call": ["complete", "watch", "capabilities"]});
    let store = json!({"call": ["append", "read", "copy", "search", "put_bytes", "get_bytes"]});
    let mut chat = json!({"type": "create_agent", "parent_id": "canvas_root", "id": "made", "handler_module": "ai_chat.tools",
                          "setup_aibackend_id": "setup", "provider_id": "other_provider", "model": "mine",
                          "memory_store_id": "memory", "can": {"setup": line, "memory": store}});
    me.call("kernel", chat.clone()).await;
    me.chat = "made";
    me.write("hello", None).await;
    me.told("assistant: ready").await;
    assert!(!me.talk().await.contains("This chat has no AI yet"));
    let open = me.call("made", json!({"type": "inquiries"})).await;
    assert_eq!(open["inquiries"], json!([]), "{open}");

    let on = chat.as_object_mut().unwrap();
    on.remove("provider_id");
    on.remove("model");
    on.insert("id".into(), json!("late"));
    me.call("kernel", chat).await;
    me.chat = "late";
    // cleared in the middle, it begins again: the question of the old thread is closed
    let first = me.question().await;
    let r = me.call("late", json!({"type": "context_clear"})).await;
    assert!(r.get("error").is_none(), "{r}");
    me.last = first.re;
    let q = me.question().await;
    assert!(q.text.contains("This chat has no AI yet"), "{q:?}");
    let old = me.write("1", Some(first.re)).await;
    assert!(old.get("error").is_some(), "{old}");
    me.last = first.re;
    let set = json!({"type": "update_agent", "id": "late", "provider_id": "other_provider", "model": "mine"});
    me.call("kernel", set).await;
    me.write("hello", None).await;
    me.told("assistant: ready").await;
    let open = me.call("late", json!({"type": "inquiries"})).await;
    assert_eq!(open["inquiries"], json!([]), "{open}");
    let late = me.write("1", Some(q.re)).await;
    assert!(late.get("error").is_some(), "{late}");

    let before = me.record("late").await;
    let r = me.call("late", json!({"type": "setup"})).await;
    assert_eq!(r["setup"], json!(true), "{r}");
    let q = me.question().await;
    // a copy made meanwhile is a copy of the chat, not of its setup
    let r = me
        .call("late", json!({"type": "subagent", "id": "copy"}))
        .await;
    assert!(r.get("error").is_none(), "{r}");
    let copy = me.record("copy").await;
    for k in ["provider_id", "model", "backend", "setup_aibackend_id"] {
        assert_eq!(copy[k], before[k], "{k}");
    }
    me.write("Go back", Some(q.re)).await;
    me.told("Nothing changed.").await;
    let after = me.record("late").await;
    assert_eq!(after["backend"], "openai_backend");
    assert_eq!(after["provider_id"], before["provider_id"]);
    let n = me.count("ready").await;
    me.write("still there?", None).await;
    me.told_again("ready", n).await;
}

/// A PROVIDER THAT IS THERE is offered and wired, nothing is made; and one that other chats run on
/// stays, with its key, when the chat it was made for goes to another.
async fn shared(me: &mut Person) {
    let line = json!({"call": ["complete", "watch", "capabilities"]});
    let store = json!({"call": ["append", "read", "copy", "search", "put_bytes", "get_bytes"]});
    let chat = json!({"type": "create_agent", "parent_id": "canvas_root", "id": "third", "handler_module": "ai_chat.tools",
                      "setup_aibackend_id": "setup", "memory_store_id": "memory", "can": {"setup": line, "memory": store}});
    me.call("kernel", chat).await;
    let ids = me.ids().await;
    me.chat = "third";
    me.answers("This chat has no AI yet", "I do it here").await;
    let of_other = "Use other_provider (OpenAI-compatible server, mine)";
    let q = me.answers("Which provider?", of_other).await;
    assert!(q.options[0].starts_with("Use lead_provider"), "{q:?}");
    let q = me.answers("third: provider", "Apply").await;
    assert!(
        q.text.contains("model mine") && q.text.contains("also used by copy, late, made, other"),
        "{q:?}"
    );
    me.told("Done: `third` runs on OpenAI-compatible server, model mine")
        .await;
    assert_eq!(me.record("third").await["provider_id"], "other_provider");
    assert_eq!(me.ids().await, ids, "nothing was made");

    me.chat = "other";
    me.comes_back("Other provider").await;
    let q = me.question().await;
    let of_lead = q.options.iter().find(|o| o.starts_with("Use lead_"));
    let of_lead = of_lead.cloned().unwrap_or_else(|| panic!("{q:?}"));
    assert!(!q.options.iter().any(|o| o.contains("other_provider")));
    me.write(&of_lead, Some(q.re)).await;
    me.answers("other: provider", "Apply").await;
    me.told("Done: `other` runs on OpenAI-compatible server, model other")
        .await;
    assert_eq!(me.record("other").await["provider_id"], "lead_provider_2");
    assert_eq!(me.ids().await, ids, "the others still run on it");
    let keys = me.call("cli_credentials", json!({"type": "list"})).await;
    assert!(keys.to_string().contains("other_key"), "{keys}");
    me.chat = "third";
    let n = me.count("ready").await;
    me.write("still there?", None).await;
    me.told_again("ready", n).await;
}

/// The MCP agent of a setup.
const MCP: &str = "setup_mcp";

impl Person {
    /// A chat with no provider, made and written to.
    async fn new_chat(&mut self, id: &'static str) {
        let line = json!({"call": ["complete", "watch", "capabilities"]});
        let store = json!({"call": ["append", "read", "copy", "search", "put_bytes", "get_bytes"]});
        let chat = json!({"type": "create_agent", "parent_id": "canvas_root", "id": id, "handler_module": "ai_chat.tools",
                          "setup_aibackend_id": "setup", "memory_store_id": "memory", "can": {"setup": line, "memory": store}});
        let r = self.call("kernel", chat).await;
        assert!(r.get("error").is_none(), "{r}");
        self.chat = id;
    }

    /// The agent the setup backend names, and whether there is one of that id.
    async fn exposed(&self) -> (Value, bool) {
        let setup = self.record("setup").await;
        let there = self.ids().await.contains(&MCP.to_string());
        (setup["mcp_setup_id"].clone(), there)
    }

    async fn is_exposed(&self, why: &str) {
        assert_eq!(self.exposed().await, (json!(MCP), true), "{why}");
    }

    async fn goes(&self, why: &str) {
        for _ in 0..200 {
            if self.exposed().await == (Value::Null, false) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{why}: {:?}", self.exposed().await);
    }
}

/// `Expose MCP` (#1479): the one MCP agent is there while a setup asks for it and no longer. Its
/// rights are those of the address; a failed test keeps it, `Done` ends it.
async fn over_mcp(me: &mut Person) {
    let (_, url) = server(None, &["good"]).await;
    assert_eq!(me.exposed().await, (Value::Null, false), "off by default");
    me.new_chat("m1").await;
    me.answers("This chat has no AI yet", "Expose MCP").await;
    let q = me.question().await;
    assert_eq!(q.options, ["Check", "I do it here"], "{q:?}");
    me.told("mcp --statedir '").await;
    me.is_exposed("picked").await;

    let provider = |id: &str| {
        json!({"type": "create_agent", "parent_id": "setup", "id": id, "handler_module": "openai_backend.tools",
               "endpoint": url, "model": "wrong"})
    };
    let mut another = provider("setup_mcp_3");
    another["handler_module"] = json!("web_mcp.tools");
    for (target, payload) in [
        ("cli_credentials", json!({"type": "list"})),
        (
            "kernel",
            json!({"type": "update_agent", "id": "lead", "model": "good"}),
        ),
        ("kernel", json!({"type": "delete_agent", "id": "files"})),
        ("kernel", another),
        ("m1", json!({"type": "history"})),
    ] {
        let r = me.as_agent(MCP, target, payload.clone()).await;
        assert!(r.get("error").is_some(), "{payload}: {r}");
    }
    let seen = me
        .as_agent(MCP, "m1", json!({"type": "reflect", "tree": "none"}))
        .await;
    assert_eq!(seen["id"], "m1", "{seen}");
    let made = me.as_agent(MCP, "kernel", provider("m1_provider")).await;
    assert!(made.get("error").is_none(), "{made}");

    me.write("Check", Some(q.re)).await;
    me.answers("does not work yet", "Model").await;
    me.is_exposed("a failed test is no end").await;
    me.answers("Which model?", "good").await;
    me.answers("model good", "Apply").await;
    me.told("Done: `m1` runs on").await;
    me.goes("done").await;
}

/// CHATS IN SETUP AT ONCE share it, and it goes with the last: each end counts, whoever made it.
async fn one_mcp_for_all(me: &mut Person) {
    me.new_chat("m2").await;
    me.answers("This chat has no AI yet", "Expose MCP").await;
    me.question().await;
    me.is_exposed("the first").await;
    me.new_chat("m3").await;
    me.answers("This chat has no AI yet", "Expose MCP").await;
    me.question().await;
    let ids = me.ids().await;
    let mcps = ids.iter().filter(|i| i.starts_with(MCP)).count();
    assert_eq!(mcps, 1, "{ids:?}");

    // one goes on by hand, then gets its provider from outside: the other still uses it
    me.chat = "m2";
    me.last = 0;
    me.answers("An MCP server for this setup is on", "I do it here")
        .await;
    me.question().await;
    me.is_exposed("the other chat uses it").await;
    let set =
        json!({"type": "update_agent", "id": "m2", "provider_id": "m1_provider", "model": "good"});
    me.call("kernel", set).await;
    me.write("hello", None).await;
    me.told("assistant: ready").await;
    me.is_exposed("the other chat uses it still").await;
    // the last one is cleared: it begins again, without it
    me.chat = "m3";
    let r = me.call("m3", json!({"type": "context_clear"})).await;
    assert!(r.get("error").is_none(), "{r}");
    me.goes("cleared").await;

    // by hand after all, with nobody else in setup
    me.last = me.question().await.re - 1;
    me.answers("This chat has no AI yet", "Expose MCP").await;
    me.answers("An MCP server for this setup is on", "I do it here")
        .await;
    me.answers("Which provider?", "Ollama").await;
    me.goes("by hand").await;
}

/// A deleted chat and `Go back` are ends too; the agent stands while the other one is not over.
async fn other_ends(me: &mut Person) {
    let r = me.call("m2", json!({"type": "setup"})).await;
    assert_eq!(r["setup"], json!(true), "{r}");
    let r = me
        .call("kernel", json!({"type": "delete_agent", "id": "m3"}))
        .await;
    assert!(r.get("error").is_none(), "{r}");
    me.new_chat("m4").await;
    me.answers("This chat has no AI yet", "Expose MCP").await;
    me.question().await;
    me.call("kernel", json!({"type": "delete_agent", "id": "m4"}))
        .await;
    // nothing to wait for: it is still there once the delete is long over
    tokio::time::sleep(Duration::from_millis(300)).await;
    me.is_exposed("another chat is in setup").await;
    me.chat = "m2";
    me.last = 0;
    me.answers("m2 is already set up", "Go back").await;
    me.goes("gone back").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_is_set_up_and_changed_in_its_own_conversation() {
    let home = folder("home");
    std::env::set_var("FANTASTIC_HOME", &home);
    let dir = folder("dir");
    assert_eq!(seed_dir_with(&dir.join(".fantastic"), &[BY_HAND]), Ok(true));
    std::env::set_current_dir(&dir).unwrap();
    let k = booted(&dir).await;
    let (served, url) = server(None, &["small", "big"]).await;
    let mut me = Person {
        k: Arc::clone(&k),
        chat: "lead",
        last: 0,
    };
    first_time(&mut me, &served, &url).await;
    for _ in 0..200 {
        if me.no_model().await.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(me.no_model().await, Value::Null, "its own model reads now");
    another_model(&mut me).await;
    a_key(&mut me, &served).await;
    another_store(&mut me, &served).await;

    // A RESTART in the middle: the same question stands, and its answer goes on from there
    let q = me.comes_back("Settings").await;
    assert_eq!(
        q.options,
        [
            "Go back",
            "Model",
            "Key",
            "Address",
            "Settings",
            "Other provider",
            "Test"
        ]
    );
    me.answers("Settings?", "Longest answer").await;
    let q = me.question().await;
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
    drop(k);
    let k = booted(&dir).await;
    me.k = Arc::clone(&k);
    me.last = q.re - 1;
    assert_eq!(me.question().await.re, q.re);
    me.write("4096", Some(q.re)).await;
    me.answers("Settings?", "1").await;
    let before = me.count("Done: `lead` runs").await;
    me.answers("longest answer 4096", "Apply").await;
    me.told_again("Done: `lead` runs", before).await;
    assert_eq!(me.record("lead_provider").await["max_tokens"], 4096);

    settings(&mut me).await;
    another_provider(&mut me).await;
    by_agent(&mut me).await;
    from_outside(&mut me).await;
    shared(&mut me).await;
    over_mcp(&mut me).await;
    one_mcp_for_all(&mut me).await;
    other_ends(&mut me).await;

    // A RESTART is no end: the MCP agent and its question stand. The chat deleted, it goes
    me.new_chat("m5").await;
    me.answers("This chat has no AI yet", "Expose MCP").await;
    let q = me.question().await;
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
    drop(k);
    let k = booted(&dir).await;
    me.k = Arc::clone(&k);
    me.last = q.re - 1;
    assert_eq!(me.question().await.re, q.re);
    tokio::time::sleep(Duration::from_millis(300)).await;
    me.is_exposed("after a restart").await;
    me.call("kernel", json!({"type": "delete_agent", "id": "m5"}))
        .await;
    me.goes("its chat is deleted").await;

    // one a stopped process left behind goes at the start
    let name = json!({"type": "update_agent", "id": "setup", "mcp_setup_id": MCP});
    let left = json!({"type": "create_agent", "parent_id": "setup", "id": MCP, "handler_module": "web_mcp.tools"});
    for made in [name, left] {
        let r = me.call("kernel", made).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    me.is_exposed("left behind").await;
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
    drop(k);
    let k = booted(&dir).await;
    me.k = Arc::clone(&k);
    me.goes("left behind").await;

    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    for p in [&dir, &home] {
        let _ = std::fs::remove_dir_all(p);
    }
}
