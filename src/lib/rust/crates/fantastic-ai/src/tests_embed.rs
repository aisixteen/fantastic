//! Inline agent views in a chat (#339): `embed {id}` / `unembed {id}` store a card
//! row in the chat's conversation; history replays it; the prompt never sees it.
//! A child of `tests`, so it drives the same harness.

use super::*;

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload)],
    )
    .await
    .remove(0)
    .result
}

/// The bundle of the agents a card shows: a stand-in that its renderer draws.
const DRAWN: &str = "drawn.tools";

/// A stand-in bundle with a renderer: what `embed` takes. It answers every call with `{}`.
struct Drawn;

#[async_trait]
impl Handler for Drawn {
    chat_decls!();
    fn name(&self) -> &str {
        "drawn"
    }
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some("export function mount(ctx) {}\n".to_string())
    }
    async fn handle(
        &self,
        _agent_id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({})))
    }
}

/// A bundle with no renderer: an agent of it is drawn as its name only.
const BARE: &str = "bare.tools";

/// The stand-in with no renderer.
struct Bare;

#[async_trait]
impl Handler for Bare {
    chat_decls!();
    fn name(&self) -> &str {
        "bare"
    }
    async fn handle(
        &self,
        _agent_id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({})))
    }
}

/// [`mk_kernel`] with the [`Drawn`] and [`Bare`] bundles registered.
async fn embed_kernel(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId) {
    let kernel = base_kernel(tmp, |k| {
        k.bundles.register(DRAWN, Drawn);
        k.bundles.register(BARE, Bare);
    })
    .await;
    let backend_id = id_for(tmp, tag);
    let file_id = format!("ff_{backend_id}");
    add_file_bridge(&kernel, &file_id, &tmp.path().join(".fantastic")).await;
    let backend = add_backend(&kernel, &backend_id, &file_id).await;
    (kernel, backend)
}

/// An agent its bundle's renderer draws. It keeps no list of callers.
async fn panel(kernel: &Arc<Kernel>, id: &str) -> Value {
    call(
        kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel", "id": id, "handler_module": DRAWN}),
    )
    .await
}

async fn digests(kernel: &Arc<Kernel>, backend: &AgentId) -> Vec<Value> {
    let h = call(kernel, backend.as_str(), json!({"type": "history"})).await;
    h["rows"].as_array().cloned().unwrap_or_default()
}

fn rec_of(kernel: &Arc<Kernel>, id: &str) -> Value {
    let a = kernel.resolve_target(id);
    serde_json::to_value(a.expect("a live agent").record()).unwrap()
}

fn card_ids(rows: &[Value]) -> Vec<String> {
    crate::embed::cards(rows)
}

#[test]
fn the_chat_card_cap_is_1200() {
    assert_eq!(crate::CHAT_CARD_MAX_HEIGHT, 1200);
}

#[tokio::test]
async fn embed_stores_a_row_and_history_replays_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = embed_kernel(&tmp, "emb_row").await;
    let id = id_for(&tmp, "panel");
    let made = panel(&kernel, &id).await;
    assert!(made.get("error").is_none(), "{made}");

    let r = call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": id}),
    )
    .await;
    assert_eq!(r["embedded"], json!(id), "{r}");
    assert_eq!(r["card"]["max_height"], json!(1200), "{r}");
    assert_eq!(r["card"]["width"], json!("100%"), "{r}");

    let rows = digests(&kernel, &backend).await;
    let embed = rows
        .iter()
        .find(|d| d["kind"] == "embed")
        .expect("an embed row");
    assert_eq!(embed["head"], json!(id));
    assert_eq!(card_ids(&rows), vec![id.clone()]);

    // a restart: the head cache is dropped, the store still has it
    crate::memory::forget_head(&backend, &kernel);
    let rows = digests(&kernel, &backend).await;
    assert_eq!(card_ids(&rows), vec![id.clone()]);

    // embedding it again is idempotent: no second row
    let again = call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": id}),
    )
    .await;
    assert_eq!(again["already"], json!(true), "{again}");
    assert_eq!(digests(&kernel, &backend).await.len(), rows.len());
}

#[tokio::test]
async fn embed_refuses_no_renderer_missing_agent_and_self() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = embed_kernel(&tmp, "emb_refuse").await;
    let before = call(&kernel, backend.as_str(), json!({"type": "history"})).await["total"].clone();

    let gone = call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": "nobody_here"}),
    )
    .await;
    assert_eq!(gone["reason"], json!("not_found"), "{gone}");

    // an agent whose bundle has no renderer
    let bare = id_for(&tmp, "bare");
    call(
        &kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel", "id": bare, "handler_module": BARE}),
    )
    .await;
    let nv = call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": bare}),
    )
    .await;
    assert_eq!(nv["reason"], json!("bad_arg"), "{nv}");
    assert_eq!(
        nv["hint"],
        json!("create_agent an agent whose bundle has a renderer, then embed it by id"),
        "{nv}"
    );

    let me = call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": backend.as_str()}),
    )
    .await;
    assert!(me.get("error").is_some(), "self-embed refused: {me}");

    let after = call(&kernel, backend.as_str(), json!({"type": "history"})).await["total"].clone();
    assert_eq!(before, after, "nothing appended");
}

#[tokio::test]
async fn unembed_removes_card_live_and_deleted_and_leaves_agent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = embed_kernel(&tmp, "emb_un").await;
    let id = id_for(&tmp, "panel");
    panel(&kernel, &id).await;
    call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": id}),
    )
    .await;

    let rec_before = rec_of(&kernel, &id);
    let r = call(
        &kernel,
        backend.as_str(),
        json!({"type": "unembed", "id": id}),
    )
    .await;
    assert_eq!(r["unembedded"], json!(id), "{r}");
    let rows = digests(&kernel, &backend).await;
    assert!(card_ids(&rows).is_empty(), "{rows:?}");
    let rec_after = rec_of(&kernel, &id);
    assert_eq!(rec_before, rec_after, "the agent is untouched");

    // embed again shows it again
    call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": id}),
    )
    .await;
    assert_eq!(
        card_ids(&digests(&kernel, &backend).await),
        vec![id.clone()]
    );

    // a deleted agent's card is cleared by unembed too
    let del = call(
        &kernel,
        "kernel_state",
        json!({"type": "delete_agent", "id": id}),
    )
    .await;
    assert!(del.get("error").is_none(), "{del}");
    let r = call(
        &kernel,
        backend.as_str(),
        json!({"type": "unembed", "id": id}),
    )
    .await;
    assert_eq!(r["unembedded"], json!(id), "{r}");
    assert!(card_ids(&digests(&kernel, &backend).await).is_empty());
}

#[tokio::test]
async fn embed_rows_never_reach_the_prompt() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = embed_kernel(&tmp, "emb_prompt").await;
    let id = id_for(&tmp, "panel");
    panel(&kernel, &id).await;
    let state = crate::state::state_for(&kernel, &backend);
    let assemble = || async {
        fantastic_kernel::test_support::as_agent(
            backend.clone(),
            crate::assembly::assemble_messages(
                &backend,
                &state,
                &kernel,
                "probe",
                crate::caching::Caching::ProviderCache,
            ),
        )
        .await
        .expect("store read")
    };
    let before = assemble().await;
    call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": id}),
    )
    .await;
    call(
        &kernel,
        backend.as_str(),
        json!({"type": "unembed", "id": id}),
    )
    .await;
    call(
        &kernel,
        backend.as_str(),
        json!({"type": "embed", "id": id}),
    )
    .await;
    assert_eq!(before, assemble().await);
}
