//! TEST SUPPORT (feature `test-support`): a chat paired with a provider, for a
//! provider backend's own tests.

use std::sync::Arc;

use fantastic_ai::remote_provider::PROVIDER_FIELD;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};

/// TESTS: an `ai_chat` agent completing through `provider` — `<provider>_ai`,
/// under the same parent, on the provider's memory store (its `memory_store_id`),
/// made by the operator. Its `can` is one line, `{<provider>: {call: [complete, watch,
/// capabilities]}}`: the provider's own lines (its key line among them) are never copied
/// into the chat; the chat's other lines come from its bundle's defaults. The chat
/// holds the conversation (running the provider's `model`, else its default); the provider keeps answering `complete`. Returns the
/// chat's id. A provider's own tests drive a whole pass through it. Test support
/// only (feature `test-support`): nothing shipped creates as the operator here.
pub async fn pair_chat(kernel: &Arc<Kernel>, provider: &AgentId) -> AgentId {
    let chat = AgentId::from(format!("{}_ai", provider.as_str()));
    if kernel.exists(chat.as_str()) {
        return chat;
    }
    let pm = fantastic_ai::helpers::agent_meta(provider, kernel);
    let parent = kernel
        .resolve_target(provider.as_str())
        .and_then(|a| a.parent_id.clone())
        .map_or_else(|| "kernel".to_string(), |p| p.as_str().to_string());
    let can = json!({provider.as_str(): {"call": ["complete", "watch", "capabilities"]}});
    let mut create = json!({"type": "create_agent", "parent_id": parent, "handler_module": crate::chat_bundle::HANDLER_MODULE,
                            "id": chat.as_str(), PROVIDER_FIELD: provider.as_str(), "can": can});
    // the chat names its model (a pass with none sends nothing): the provider record's own
    // `model` (a test's), else the provider's default
    let named = pm
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let model = match named {
        Some(m) => Some(m),
        None => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            fantastic_ai::remote_provider::default_model(
                provider,
                kernel,
                tx,
                |tx, d| async move {
                    let _ = tx.send(d);
                },
            )
            .await;
            rx.await.ok().flatten()
        }
    };
    if let Some(m) = model {
        create["model"] = json!(m);
    }
    for k in [
        "memory_store_id",
        "file_bridge_id",
        "context_window",
        "context_strategy",
        "caching",
    ] {
        if let Some(v) = pm.get(k) {
            create[k] = v.clone();
        }
    }
    if create.get("context_window").is_none() {
        // the model's own window, as the provider reports it
        let r = fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(provider.clone(), json!({"type": "reflect"}))],
        )
        .await;
        if let Some(w) = r
            .first()
            .and_then(|o| o.result.get("context_window"))
            .filter(|w| w.is_number())
        {
            create["context_window"] = w.clone();
        }
    }
    let root = kernel
        .root()
        .map_or_else(|| AgentId::from("kernel"), |r| r.id.clone());
    let _ =
        fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(root, create)]).await;
    chat
}

/// TESTS: the chat made by [`pair_chat`] is never asked again (`empty_retries: 0`), nor about an
/// answer that holds no call: one message is one request, for a test that counts requests or tokens.
pub async fn never_ask_again(kernel: &Arc<Kernel>, chat: &AgentId) {
    let root = kernel
        .root()
        .map_or_else(|| AgentId::from("kernel"), |r| r.id.clone());
    let item = Item::new(
        root,
        json!({"type": "update_agent", "id": chat.as_str(), "empty_retries": 0}),
    );
    let r = fantastic_kernel::test_support::send_settled(kernel, vec![item])
        .await
        .remove(0)
        .result;
    assert!(r.get("error").is_none(), "{r}");
}
