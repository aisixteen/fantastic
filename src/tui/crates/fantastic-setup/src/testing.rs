//! TEST SUPPORT: the stand-in handlers and the host a flow's test runs on.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use fantastic_host::cps;
use fantastic_host::{ClientCfg, Host};
use fantastic_kernel::bundle::{BundleError, Handler};
use fantastic_kernel::{Agent, AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::ai::STORE_VERBS;

/// The person the test root names (`person_id`), as the blueprint seeds it.
pub const PERSON: &str = "user";
/// The main canvas the test root names (`canvas_id`).
pub const CANVAS: &str = "canvas_root";
/// The user-home store the test root names (`home_id`).
pub const HOME: &str = "home";
/// The root AI the test root names (`ai_id`).
pub const AI: &str = "ai";
/// The terminal the test root names (`term_id`).
pub const TERM: &str = "term";

/// The root's id fields (#1125) a test host's root carries, the blueprint's defaults.
pub fn root_ids() -> Map<String, Value> {
    use fantastic_host::ids;
    Map::from_iter([
        (ids::PERSON.to_string(), json!(PERSON)),
        (ids::CANVAS.to_string(), json!(CANVAS)),
        (ids::HOME.to_string(), json!(HOME)),
        (ids::AI.to_string(), json!(AI)),
        (ids::TERM.to_string(), json!(TERM)),
    ])
}

/// A registered AI handler, registered under the name it carries.
pub struct FakeAi(pub &'static str);

fantastic_kernel::stand_in_verbs!(fake_ai_verbs { Ping "ping" {}, Complete "complete" {} });

#[async_trait]
impl Handler for FakeAi {
    type Call = fake_ai_verbs::Call;

    fn name(&self) -> &str {
        self.0
    }

    fn man(&self) -> &'static str {
        "A test stand-in AI handler."
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fake_ai_verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }

    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Option<Value>, BundleError> {
        Ok(match call {
            fake_ai_verbs::Call::Ping(_) => Some(json!({"pong": true})),
            fake_ai_verbs::Call::Complete(_) => Some(json!({"done": true})),
            fake_ai_verbs::Call::Reflect(_) => None,
        })
    }
}

/// The record of a backend that needs a field no saved spec here carries.
mod needs_field {
    /// The one field its record requires.
    #[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
    #[allow(dead_code)]
    pub struct NeedsField {
        /// A field the specs of these tests do not carry.
        pub needed: String,
    }

    fantastic_kernel::record!(texts: fantastic_kernel::test_support::NO_TEXTS; NeedsField);
}

/// A backend whose record is refused at the write (a required field is missing): the make of a pair on it fails.
struct RefusingAi;

fantastic_kernel::stand_in_verbs!(refusing_ai_verbs { Ping "ping" {} });

#[async_trait]
impl Handler for RefusingAi {
    type Call = refusing_ai_verbs::Call;

    fn name(&self) -> &str {
        "ollama_backend.tools"
    }

    fn man(&self) -> &'static str {
        "A test stand-in backend whose record needs a field."
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        refusing_ai_verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &needs_field::RECORD
    }

    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Option<Value>, BundleError> {
        Ok(match call {
            refusing_ai_verbs::Call::Ping(_) => Some(json!({"pong": true})),
            refusing_ai_verbs::Call::Reflect(_) => None,
        })
    }
}

fantastic_kernel::stand_in_verbs!(store_verbs {
    Append "append" { rows: Vec<serde_json::Value> },
    Read "read" { kinds: Option<Vec<String>> },
});

/// A memory store that keeps the rows appended to it and answers a read with all of them.
#[derive(Default)]
struct FakeStore(std::sync::Mutex<Vec<Value>>);

#[async_trait]
impl Handler for FakeStore {
    type Call = store_verbs::Call;

    fn name(&self) -> &str {
        "fake_store.tools"
    }

    fn man(&self) -> &'static str {
        "A test stand-in memory store."
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        store_verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }

    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Option<Value>, BundleError> {
        let mut rows = self.0.lock().unwrap();
        Ok(Some(match call {
            store_verbs::Call::Append(a) => {
                rows.extend(a.rows);
                json!({"ok": true})
            }
            store_verbs::Call::Read(_) => json!({"rows": *rows}),
            store_verbs::Call::Reflect(_) => json!({"id": id.as_str(), "sentence": "a store"}),
        }))
    }
}

/// A host on a kernel whose root is `kernel`, the human `user`, a canvas `canvas_root`
/// (handler `canvas_handler`, which `register` has put on the kernel's catalog) and the
/// memory store `memory`. The test drives it as the operator.
pub async fn host_on(
    name: &str,
    canvas_handler: &str,
    register: impl FnOnce(&mut Kernel),
) -> (Host, PathBuf) {
    let dir = std::env::temp_dir().join(format!("fc-create-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: dir.join(".fantastic"),
        work_dir: dir.clone(),
    });
    kernel.bundles.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    register(&mut kernel);
    kernel
        .bundles
        .register("vllm_backend.tools", FakeAi("vllm_backend.tools"));
    kernel
        .bundles
        .register("ai_chat.tools", FakeAi("ai_chat.tools"));
    kernel.bundles.register("ollama_backend.tools", RefusingAi);
    kernel
        .bundles
        .register("fake_store.tools", FakeStore::default());
    kernel
        .bundles
        .register("file_bridge.tools", fantastic_file::FileBundle::default());
    kernel
        .bundles
        .register(fantastic_user::HANDLER_MODULE, fantastic_user::UserBundle);
    kernel.bundles.register(
        fantastic_user_home_store::user_store::HANDLER_MODULE,
        fantastic_user_home_store::user_store::UserStore::new(
            Ok(dir.join("home")),
            dir.join("project"),
        ),
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel"),
        Some(fantastic_core::HANDLER_MODULE.to_string()),
        None,
        root_ids(),
        dir.join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    let h = Host {
        kernel,
        cfg: ClientCfg::here(),
        root: "kernel".to_string(),
    };
    for spec in [
        json!({"parent_id": "kernel", "id": "memory", "handler_module": fantastic_core::HANDLER_MODULE}),
        // the key store each trust area names (#918)
        json!({"parent_id": "kernel", "id": "creds", "handler_module": fantastic_core::HANDLER_MODULE}),
        json!({"parent_id": "kernel", "id": PERSON, "handler_module": "user.tools",
               "credential_store_id": "creds"}),
        // the canvas holds the lines its agents are given, as the blueprint's does:
        // a line over its cap is trimmed at the write (#918)
        json!({"parent_id": "kernel", "id": CANVAS, "handler_module": canvas_handler,
               "credential_store_id": "creds", "memory_store_id": "memory", "person_id": PERSON,
               "can": {"memory": {"call": STORE_VERBS}, PERSON: {"call": ["inquiry", "inquiries"]}}}),
    ] {
        let mut payload = spec.as_object().unwrap().clone();
        payload.insert("type".into(), json!("create_agent"));
        let out = cps::op(&h, "kernel", Value::Object(payload)).await;
        assert!(out.result.get("error").is_none(), "{:?}", out.result);
    }
    (h, dir)
}

/// The record of agent `id` on `h`.
pub fn record_of(h: &Host, id: &str) -> Map<String, Value> {
    h.kernel
        .resolve_target(id)
        .map(|a| a.record().meta.clone())
        .unwrap_or_default()
}

/// `host_on` with a plain agent (the core's own bundle) as the canvas node.
pub async fn host(name: &str) -> (Host, PathBuf) {
    host_on(name, fantastic_core::HANDLER_MODULE, |_| {}).await
}
