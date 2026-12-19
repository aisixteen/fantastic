//! `fantastic [canvas] ai BACKEND …` (`recipe.rs`): points a chat at a backend. Nothing is
//! "root" about the chat (#920): it is the chat it is given, else the one it finds by its
//! bundle (`ai_chat.tools`) under the kernel's root, else one it makes there ([`NEW_CHAT`]),
//! from the canvas found by its bundle, on the project's memory store: the terminal UI
//! opens it; on a canvas, a chat cell shows it wherever one is placed (no main chat).
//!
//! - it is a chat on a PROVIDER (`<id>_provider`, the backend). On the SAME backend the provider
//!   is RE-POINTED (its endpoint, its own fields) and
//!   what the server decides is CLEARED, so the backend reads it from the server
//!   before its first pass (and writes it back);
//! - on a DIFFERENT backend the old provider is never deleted (#632): it stays as it is, for
//!   any other chat on it. The chat is pointed at a provider of the new backend, one of its
//!   own it had before (re-pointed) or a new one (`<id>_<backend>_provider`, under the chat);
//!   the chat itself stays, so its conversation and lines stay;
//! - none yet: made.
//!
//! Nothing here is guessed: the port and model are the caller's; the host is `127.0.0.1`, the Responses endpoint OpenAI's and the
//! Anthropic one its Messages API, unless named.

use serde_json::{json, Map, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

/// `ai responses` without `--endpoint`.
pub const RESPONSES_ENDPOINT: &str = "https://api.openai.com/v1/responses";
/// `ai anthropic` without `--endpoint` (the Messages API).
pub const ANTHROPIC_ENDPOINT: &str = "https://api.anthropic.com/v1/messages";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    Vllm {
        host: String,
        port: u16,
        kv_overflow: String,
    },
    Ollama {
        host: String,
        port: u16,
    },
    Responses {
        endpoint: String,
        model: String,
    },
    OpenAi {
        endpoint: String,
        model: String,
    },
    Anthropic {
        endpoint: String,
        model: String,
    },
}

impl Backend {
    pub fn handler(&self) -> &'static str {
        match self {
            Backend::Vllm { .. } => "vllm_backend.tools",
            Backend::Ollama { .. } => "ollama_backend.tools",
            Backend::Responses { .. } => "responses_backend.tools",
            Backend::OpenAi { .. } => "openai_backend.tools",
            Backend::Anthropic { .. } => "anthropic_backend.tools",
        }
    }

    /// The cargo feature that links it.
    fn feature(&self) -> &'static str {
        match self {
            Backend::Vllm { .. } => "vllm",
            Backend::Ollama { .. } => "ollama",
            Backend::Responses { .. } => "responses",
            Backend::OpenAi { .. } => "openai",
            Backend::Anthropic { .. } => "anthropic",
        }
    }

    pub fn endpoint(&self) -> String {
        match self {
            Backend::Vllm { host, port, .. } => format!("http://{host}:{port}/v1"),
            Backend::Ollama { host, port } => format!("http://{host}:{port}"),
            Backend::Responses { endpoint, .. }
            | Backend::OpenAi { endpoint, .. }
            | Backend::Anthropic { endpoint, .. } => endpoint.clone(),
        }
    }

    /// The record fields the caller names.
    fn fields(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("endpoint".into(), json!(self.endpoint()));
        match self {
            Backend::Vllm { kv_overflow, .. } => {
                m.insert("kv_overflow".into(), json!(kv_overflow));
            }
            Backend::Ollama { .. } => {}
            Backend::Responses { model, .. }
            | Backend::OpenAi { model, .. }
            | Backend::Anthropic { model, .. } => {
                m.insert("model".into(), json!(model));
            }
        }
        m
    }

    /// What the server decides — cleared on a re-point, so the new server is read.
    fn server_fields(&self) -> &'static [&'static str] {
        match self {
            Backend::Vllm { .. } => &["model", "context_window", "kv_slots", "metrics_url"],
            // only the model: ollama's loaded window is not in its API
            Backend::Ollama { .. } => &["model"],
            Backend::Responses { .. } | Backend::OpenAi { .. } => &[],
            Backend::Anthropic { .. } => &["context_window"],
        }
    }
}

/// A reply's refusal text, if it is one.
fn err_of(r: &Value) -> Option<String> {
    r.get("error").and_then(Value::as_str).map(str::to_string)
}

fn handler_of(h: &Host, id: &str) -> Option<String> {
    h.kernel.resolve_target(id)?.record().handler_module
}

/// The id of the chat `ai BACKEND` makes when it is given none and finds none.
pub const NEW_CHAT: &str = "ai";

/// The chat `ai BACKEND` works on (#920): `given`, else the first chat (`ai_chat.tools`) the
/// kernel's root holds, else [`NEW_CHAT`] (made by [`run`]).
#[must_use]
pub fn chat_of(h: &Host, given: Option<&str>) -> String {
    given
        .map(str::to_string)
        .or_else(|| {
            fantastic_host::find::under(&h.kernel, &h.root, fantastic_host::find::CHAT)
                .into_iter()
                .next()
        })
        .unwrap_or_else(|| NEW_CHAT.to_string())
}

/// Make, re-point or switch a chat on `b` ([`chat_of`] `chat`); `done` gets what it did. The
/// chat and its provider (the chat's `provider_id`, a backend): a re-point changes the
/// provider's record, a switch points the chat at another provider and deletes nothing.
/// Every call is sent when the one before settled (#795).
pub async fn run(h: &Host, b: &Backend, chat: Option<&str>, done: Done<Result<String, String>>) {
    // a build without the backend would skip the record at the next boot
    if h.kernel.bundles.get(b.handler()).is_none() {
        return done(Err(format!(
            "this build has no {} backend — build with `--features {}`",
            b.handler(),
            b.feature()
        )))
        .await;
    }
    // the chat and the canvas it is made from (found by its bundle); it is made under the root
    let ids = match fantastic_host::find::canvas(&h.kernel) {
        Ok(canvas) => Ids {
            ai: chat_of(h, chat),
            canvas,
        },
        Err(e) => return done(Err(e)).await,
    };
    let root_ai = ids.ai.clone();
    let had_chat = handler_of(h, &root_ai);
    let provider = crate::ai::provider_of(h, &root_ai);
    let had = provider.as_deref().and_then(|p| handler_of(h, p));
    let (handler, endpoint) = (b.handler(), b.endpoint());
    let said = {
        let root_ai = root_ai.clone();
        move |did: &str| format!("the chat `{root_ai}` ({did}, {handler}) speaks to {endpoint}")
    };
    if let (Some(p), true) = (&provider, had.as_deref() == Some(b.handler())) {
        let mut up = b.fields();
        for f in b.server_fields() {
            up.entry(f.to_string()).or_insert(Value::Null);
        }
        // the model and the window are on the chat too: cleared with the provider's, the new
        // server is read
        let chat_up = crate::ai::chat_part(&up);
        up.insert("type".into(), json!("update_agent"));
        up.insert("id".into(), json!(p));
        let (host, p) = (h.clone(), p.clone());
        h.operator_then("kernel", Value::Object(up), move |out| async move {
            if let Some(e) = err_of(&out.result) {
                return done(Err(format!("re-pointing `{p}`: {e}"))).await;
            }
            if chat_up.is_empty() {
                return done(Ok(said("re-pointed"))).await;
            }
            let mut up = chat_up;
            up.insert("type".into(), json!("update_agent"));
            up.insert("id".into(), json!(root_ai));
            host.operator_then("kernel", Value::Object(up), move |out| async move {
                done(match err_of(&out.result) {
                    Some(e) => Err(format!("re-pointing `{root_ai}`: {e}")),
                    None => Ok(said("re-pointed")),
                })
                .await;
            })
            .await;
        })
        .await;
        return;
    }
    if had_chat.is_none() {
        return make(h, b, &ids, Box::new(move || said("made")), done).await;
    }
    // ANOTHER BACKEND (#632): the old provider is never deleted; it stays as it is, for any
    // other chat on it. The chat is pointed at a provider of the new backend: one of its
    // own it had before (re-pointed), else a new one, made under the chat.
    let fresh = backend_provider_id(&root_ai, b);
    let reused = [crate::ai::provider_id(&root_ai), fresh.clone()]
        .into_iter()
        .find(|p| handler_of(h, p).as_deref() == Some(b.handler()));
    if let Some(p) = reused {
        let mut up = b.fields();
        for f in b.server_fields() {
            up.entry(f.to_string()).or_insert(Value::Null);
        }
        let chat_up = crate::ai::chat_part(&up);
        up.insert("type".into(), json!("update_agent"));
        up.insert("id".into(), json!(p));
        let host = h.clone();
        h.operator_then("kernel", Value::Object(up), move |out| async move {
            if let Some(e) = err_of(&out.result) {
                return done(Err(format!("re-pointing `{p}`: {e}"))).await;
            }
            point_chat(&host, &root_ai, &p, chat_up, said("switched"), done).await;
        })
        .await;
        return;
    }
    if h.kernel.exists(&fresh) {
        return done(Err(format!(
            "`{fresh}` is here on another backend: the chat cannot make its {} provider",
            b.handler()
        )))
        .await;
    }
    let provider = match new_provider(h, b, &ids, &fresh) {
        Ok(p) => p,
        Err(e) => return done(Err(e)).await,
    };
    let chat_up = crate::ai::chat_part(&b.fields());
    let host = h.clone();
    h.operator_then("kernel", Value::Object(provider), move |out| async move {
        if let Some(e) = err_of(&out.result) {
            return done(Err(format!("making `{fresh}`: {e}"))).await;
        }
        point_chat(&host, &root_ai, &fresh, chat_up, said("switched"), done).await;
    })
    .await;
}

/// The id of the provider the root AI `ai` gets for backend `b` when it switches to it
/// (#632): `<ai>_<backend>_provider`, apart from the first one's [`crate::ai::provider_id`].
fn backend_provider_id(ai: &str, b: &Backend) -> String {
    format!("{ai}_{}_provider", b.feature())
}

/// The `create_agent` of a new provider `id` on backend `b` for the root AI, under its chat:
/// the provider's share of the spec, its key and its lines, as [`crate::ai::make_ai`] makes
/// them.
fn new_provider(h: &Host, b: &Backend, ids: &Ids, id: &str) -> Result<Map<String, Value>, String> {
    let root = fantastic_kernel::AgentId::from(h.root.as_str());
    let fields = crate::ai::ChatFields::of(h, &ids.canvas)?;
    let keys = crate::ai::key_store(h, &crate::ai::By::Operator, &root)?;
    let mut spec = b.fields();
    spec.insert("handler_module".into(), json!(b.handler()));
    crate::keys::attach(h, &keys, b.handler(), &mut spec)?;
    let (provider, _, _) = crate::ai::pair_specs(&root, &ids.ai, &fields, spec, Map::new());
    let mut provider = provider.ok_or_else(|| format!("{} is not a backend", b.handler()))?;
    provider.insert("id".into(), json!(id));
    provider.insert("parent_id".into(), json!(ids.ai));
    Ok(provider)
}

/// The chat `ai` names provider `p` (its `provider_id`, its line on `p`'s verbs added to its
/// own) and takes `chat_up`, its share of the backend's fields.
async fn point_chat(
    h: &Host,
    ai: &str,
    p: &str,
    chat_up: Map<String, Value>,
    said: String,
    done: Done<Result<String, String>>,
) {
    let mut can = h
        .kernel
        .resolve_target(ai)
        .and_then(|a| {
            a.record()
                .meta
                .get("can")
                .and_then(Value::as_object)
                .cloned()
        })
        .unwrap_or_default();
    can.insert(p.to_string(), json!({"call": crate::ai::PROVIDER_VERBS}));
    let mut up = chat_up;
    up.insert("type".into(), json!("update_agent"));
    up.insert("id".into(), json!(ai));
    up.insert(
        fantastic_ai::remote_provider::PROVIDER_FIELD.into(),
        json!(p),
    );
    up.insert("can".into(), Value::Object(can));
    let (ai, p) = (ai.to_string(), p.to_string());
    h.operator_then("kernel", Value::Object(up), move |out| async move {
        done(match err_of(&out.result) {
            Some(e) => Err(format!("pointing `{ai}` at `{p}`: {e}")),
            None => Ok(said),
        })
        .await;
    })
    .await;
}

/// The chat `ai BACKEND` works on and the canvas it is made from.
struct Ids {
    ai: String,
    canvas: String,
}

/// The root AI made, none being here: the chat and its provider in one create.
async fn make(
    h: &Host,
    b: &Backend,
    ids: &Ids,
    said: Box<dyn FnOnce() -> String + Send>,
    done: Done<Result<String, String>>,
) {
    let mut spec = b.fields();
    spec.insert("handler_module".into(), json!(b.handler()));
    let root = fantastic_kernel::AgentId::from(h.root.as_str());
    let canvas = fantastic_kernel::AgentId::from(ids.canvas.as_str());
    crate::ai::make_ai(
        h,
        &crate::ai::By::Operator,
        &root,
        &canvas,
        &ids.ai,
        spec,
        Map::new(),
        fantastic_host::cps::done(move |r: Result<(), String>| async move {
            done(r.map(|()| said())).await;
        }),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{host, record_of, AI as ROOT_AI};

    fn vllm(port: u16) -> Backend {
        Backend::Vllm {
            host: "box.example".into(),
            port,
            kv_overflow: "evict".into(),
        }
    }

    #[tokio::test]
    async fn a_repoint_updates_the_provider_and_a_refused_switch_changes_nothing() {
        let (h, dir) = host("root-ai").await;
        assert_eq!(
            {
                let b = vllm(8000);
                fantastic_host::cps::run(|d| run(&h, &b, None, d))
                    .await
                    .unwrap()
            },
            "the chat `ai` (made, vllm_backend.tools) speaks to http://box.example:8000/v1"
        );
        // the same backend: the provider found through the chat is re-pointed, the chat keeps its provider
        let b = vllm(8001);
        let out = fantastic_host::cps::run(|d| run(&h, &b, None, d))
            .await
            .unwrap();
        assert!(out.contains("re-pointed"), "{out}");
        let (chat, prov) = (record_of(&h, ROOT_AI), record_of(&h, "ai_provider"));
        assert_eq!(prov["endpoint"], json!("http://box.example:8001/v1"));
        assert_eq!(chat["provider_id"], json!("ai_provider"));
        assert!(
            chat.get("endpoint").is_none(),
            "the endpoint is the provider's alone"
        );
        // another backend whose record is refused: nothing is made, the chat keeps its provider
        let ollama = Backend::Ollama {
            host: "box.example".into(),
            port: 11434,
        };
        let err = fantastic_host::cps::run(|d| run(&h, &ollama, None, d))
            .await
            .unwrap_err();
        assert!(err.contains("making `ai_ollama_provider`"), "{err}");
        assert!(!h.kernel.exists("ai_ollama_provider"));
        assert_eq!(
            record_of(&h, "ai_provider")["endpoint"],
            json!("http://box.example:8001/v1"),
            "the provider is as it was"
        );
        assert_eq!(record_of(&h, ROOT_AI)["provider_id"], json!("ai_provider"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #632: switching the backend never deletes the old provider. The chat is pointed at a
    /// new provider for the new backend, and back at the old one, re-pointed, on a switch back.
    #[tokio::test]
    async fn a_switch_keeps_the_old_provider_and_a_switch_back_reuses_it() {
        let (h, dir) = host("root-ai-switch").await;
        let b = vllm(8000);
        fantastic_host::cps::run(|d| run(&h, &b, None, d))
            .await
            .unwrap();
        let openai = Backend::OpenAi {
            endpoint: "http://box.example:9000/v1".into(),
            model: "m1".into(),
        };
        let out = fantastic_host::cps::run(|d| run(&h, &openai, None, d))
            .await
            .unwrap();
        assert!(out.contains("switched"), "{out}");
        let handler = |id: &str| h.kernel.resolve_target(id).unwrap().record().handler_module;
        let chat = record_of(&h, ROOT_AI);
        assert_eq!(chat["provider_id"], json!("ai_openai_provider"));
        assert!(chat["can"].get("ai_openai_provider").is_some(), "{chat:?}");
        assert_eq!(
            handler("ai_openai_provider").as_deref(),
            Some("openai_backend.tools")
        );
        assert_eq!(
            handler("ai_provider").as_deref(),
            Some("vllm_backend.tools"),
            "the old provider stays"
        );
        let back = vllm(8002);
        let out = fantastic_host::cps::run(|d| run(&h, &back, None, d))
            .await
            .unwrap();
        assert!(out.contains("switched"), "{out}");
        assert_eq!(record_of(&h, ROOT_AI)["provider_id"], json!("ai_provider"));
        assert_eq!(
            record_of(&h, "ai_provider")["endpoint"],
            json!("http://box.example:8002/v1")
        );
        assert!(
            h.kernel.exists("ai_openai_provider"),
            "and so does the other"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #920: the chat is the one given, else the chat the root holds, found by its bundle;
    /// a given one is made under the root (#1270) when it is not here.
    #[tokio::test]
    async fn the_chat_is_the_one_given_else_the_one_found_under_the_root() {
        let (h, dir) = host("root-ai-named").await;
        let b = vllm(8000);
        let out = fantastic_host::cps::run(|d| run(&h, &b, Some("helper"), d))
            .await
            .unwrap();
        assert!(out.starts_with("the chat `helper` (made"), "{out}");
        assert!(!h.kernel.exists(ROOT_AI), "the default id is not made");
        let parent = h
            .kernel
            .resolve_target("helper")
            .unwrap()
            .record()
            .parent_id;
        assert_eq!(parent.as_deref(), Some("kernel"));
        assert_eq!(
            record_of(&h, "helper")["provider_id"],
            json!("helper_provider")
        );
        // given none, the chat the root holds is found and re-pointed
        assert_eq!(chat_of(&h, None), "helper");
        let again = vllm(8001);
        let out = fantastic_host::cps::run(|d| run(&h, &again, None, d))
            .await
            .unwrap();
        assert!(out.starts_with("the chat `helper` (re-pointed"), "{out}");
        assert!(!h.kernel.exists(ROOT_AI));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
