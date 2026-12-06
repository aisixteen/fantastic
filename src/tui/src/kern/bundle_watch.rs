//! The host's folder-bundle helpers: the starter bundles a new project bundle is
//! scaffolded from, and the instances' declared TUI `view` written again from a
//! bundle's `bundle.yaml` after a spawn. The dev watcher itself is the root
//! loader's own (`fantastic-core`'s `watch`): a change under `bundles/<name>/`
//! reloads that bundle, and the kernel's reload carries its record (`view`,
//! `renderer`) to the instances.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::kern::cps::Done;
use crate::kern::host::Host;

/// The `record` a bundle lays under its instances (`bundle.yaml`).
fn bundle_record(dir: &Path) -> Option<serde_json::Map<String, Value>> {
    let text = std::fs::read_to_string(dir.join("bundle.yaml")).ok()?;
    let doc: Value = serde_yaml::from_str(&text).ok()?;
    doc.get("record")?.as_object().cloned()
}

/// The view a bundle declares for its instances (`record.view` in `bundle.yaml`).
fn bundle_view(dir: &Path) -> Option<serde_json::Map<String, Value>> {
    bundle_record(dir)?.get("view")?.as_object().cloned()
}

/// The live instances of bundle `name`.
fn instances(h: &Host, name: &str) -> Vec<String> {
    h.kernel
        .agent_ids()
        .into_iter()
        .filter_map(|aid| h.kernel.resolve_target(aid.as_str()))
        .filter(|a| a.record().handler_module.as_deref() == Some(name))
        .map(|a| a.id.0.clone())
        .collect()
}

/// Write every instance of bundle `name`'s `view` again: the bundle's declared
/// fields over the instance's own.
///
/// Each instance's `update_agent` is sent when the one before settled (#795); `done`
/// gets the first refusal, or `Ok` when every instance was written.
pub async fn refresh_views(h: &Host, name: &str, dir: &Path, done: Done<Result<(), String>>) {
    match view_updates(h, name, dir) {
        Ok(updates) => send_updates(h.clone(), updates.into_iter().collect(), done).await,
        Err(e) => done(Err(e)).await,
    }
}

/// The `update_agent` of every instance of bundle `name`, with its id: nothing is sent
/// when the declaration is refused.
fn view_updates(h: &Host, name: &str, dir: &Path) -> Result<Vec<(String, Value)>, String> {
    let Some(declared) = bundle_view(dir) else {
        return Ok(Vec::new());
    };
    // the TUI part is checked BEFORE any instance is touched: a bad declaration
    // is refused with its sentence and every instance keeps the view it has
    if let Some(tui) = declared.get("tui") {
        crate::panel::declared::parse_tui(tui).map_err(|r| fantastic_kernel::error_text(&r).unwrap_or_default())?;
    }
    let mut updates = Vec::new();
    for id in instances(h, name) {
        // the instance's view, with the BUNDLE's declared fields over it: an edit
        // of bundle.yaml must reach every instance
        let own = h
            .kernel.resolve_target(id.as_str())
            .and_then(|a| {
                a
                    .record()
                    .meta
                    .get("view")
                    .and_then(Value::as_object)
                    .cloned()
            })
            .unwrap_or_default();
        let mut view = own;
        view.extend(declared.clone());
        updates.push((id.clone(), json!({"type": "update_agent", "id": id, "view": view})));
    }
    Ok(updates)
}

/// The instances' writes, in order: the next goes out when the one before settled.
fn send_updates(h: Host, mut updates: std::collections::VecDeque<(String, Value)>, done: Done<Result<(), String>>) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        let Some((id, payload)) = updates.pop_front() else {
            return done(Ok(())).await;
        };
        let host = h.clone();
        h.operator_then("kernel", payload, move |out| async move {
            if let Some(e) = out.result.get("error").and_then(Value::as_str) {
                return done(Err(format!("{id}: {e}"))).await;
            }
            send_updates(host, updates, done).await;
        })
        .await;
    })
}

/// The starter bundles the CLI ships (the double-click's "python agent"): files
/// copied into a NEW project bundle folder, the lib's reference helper beside them.
pub const STARTERS: &[(&str, &[(&str, &str)])] = &[(
    "python_agent",
    &[
        (
            "bundle.yaml",
            include_str!("../../starters/python_agent/bundle.yaml"),
        ),
        (
            "agent.py",
            include_str!("../../starters/python_agent/agent.py"),
        ),
        (
            "renderer.js",
            include_str!("../../starters/python_agent/renderer.js"),
        ),
        (
            "fantastic_agent.py",
            include_str!(
                "../../../lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py"
            ),
        ),
    ],
)];

/// Copy starter `kind` into `<store>/bundles/<name>/` (a NEW folder — refused if
/// it exists). Returns the folder.
pub fn scaffold(store: &Path, kind: &str, name: &str) -> Result<PathBuf, String> {
    let files = STARTERS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, f)| *f)
        .ok_or_else(|| {
            format!(
                "no starter `{kind}` — the starters are {}",
                STARTERS
                    .iter()
                    .map(|(k, _)| *k)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
    let dir = store.join("bundles").join(name);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (f, body) in files {
        std::fs::write(dir.join(f), body).map_err(|e| format!("{}/{f}: {e}", dir.display()))?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use async_trait::async_trait;
    use fantastic_kernel::bundle::{BundleError, Handler};
    use fantastic_kernel::{Agent, Kernel};

    struct Plain;

    fantastic_kernel::stand_in_verbs!(plain_verbs { Ping "ping" {} });

    #[async_trait]
    impl Handler for Plain {
        type Call = plain_verbs::Call;

        fn name(&self) -> &str {
            "board"
        }

        fn man(&self) -> &'static str {
            "A test stand-in bundle."
        }

        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            plain_verbs::VERBS
        }

        fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
            plain_verbs::dynamic_verbs(agent)
        }

        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }

        async fn handle(
            &self,
            _id: &fantastic_kernel::AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Option<Value>, BundleError> {
            Ok(match call {
                plain_verbs::Call::Ping(_) => Some(json!({"pong": true})),
                plain_verbs::Call::Reflect(_) => None,
            })
        }
    }

    /// A project dir with bundle `board` (its `bundle.yaml` = `record.view` as
    /// given, and `record.renderer: renderer.js`) and a host with one instance of
    /// it, `board_1`, holding `own` as its view.
    async fn world(name: &str, view: &Value, own: Option<Value>) -> (Host, PathBuf) {
        let dir = std::env::temp_dir().join(format!("fc-bw-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bundle = dir.join(".fantastic/bundles/board");
        std::fs::create_dir_all(&bundle).unwrap();
        write_bundle(&bundle, view);
        std::fs::write(bundle.join("renderer.js"), "export function mount(ctx) {}\n").unwrap();
        let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.to_path_buf(),
        });
        kernel.bundles.register(
            fantastic_core::HANDLER_MODULE,
            fantastic_core::KernelStateBundle::default(),
        );
        let kernel = Arc::new(kernel);
        kernel
            .bundles
            .register_folder("board", Arc::new(Plain), json!({}));
        let root = Agent::new(
            fantastic_kernel::AgentId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            serde_json::Map::new(),
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        let h = Host {
            kernel,
            cfg: crate::env::ClientCfg::here(),
            root: "kernel".to_string(),
        };
        let mut spec = json!({"type": "create_agent", "parent_id": "kernel", "id": "board_1", "handler_module": "board"});
        if let Some(v) = own {
            spec["view"] = v;
        }
        let r = crate::kern::cps::op(&h, "kernel", spec).await.result;
        assert!(r.get("error").is_none(), "{r}");
        (h, bundle)
    }

    fn write_bundle(dir: &Path, view: &Value) {
        let doc = json!({"base": "py_agent", "sentence": "s", "record": {"view": view, "renderer": "renderer.js"}});
        std::fs::write(
            dir.join("bundle.yaml"),
            serde_yaml::to_string(&doc).unwrap(),
        )
        .unwrap();
    }

    fn view_of(h: &Host) -> Value {
        h.kernel.resolve_target("board_1")
            .and_then(|a| a.record().meta.get("view").cloned())
            .unwrap_or(Value::Null)
    }

    fn tui(verb: &str) -> Value {
        json!([{"title": "S", "call": {"verb": verb}, "show": "kv"}])
    }

    #[tokio::test]
    async fn a_bundle_declaration_with_only_tui_reaches_its_instances() {
        let (h, dir) = world("only-tui", &json!({"tui": tui("status")}), None).await;
        crate::kern::cps::run(|d| refresh_views(&h, "board", &dir, d)).await.unwrap();
        assert_eq!(view_of(&h), json!({"tui": tui("status")}));
    }

    #[tokio::test]
    async fn editing_tui_in_bundle_yaml_reaches_a_live_instance() {
        let (h, dir) = world("edit", &json!({"tui": tui("status")}), None).await;
        crate::kern::cps::run(|d| refresh_views(&h, "board", &dir, d)).await.unwrap();
        write_bundle(&dir, &json!({"tui": tui("other")}));
        crate::kern::cps::run(|d| refresh_views(&h, "board", &dir, d)).await.unwrap();
        assert_eq!(view_of(&h)["tui"], tui("other"));
    }

    #[test]
    fn the_python_starter_loads_as_a_folder_bundle() {
        let dir = std::env::temp_dir().join(format!("fc-bw-{}-starter", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = scaffold(&dir, "python_agent", "py_starter").unwrap();
        let spec: Value = serde_yaml::from_str(&std::fs::read_to_string(folder.join("bundle.yaml")).unwrap()).unwrap();
        let b = Handler::folder_bundle(&fantastic_py_agent::PyAgentBundle, "py_starter", &folder, &spec)
            .unwrap_or_else(|e| panic!("the starter's bundle.yaml is refused: {e}"));
        assert_eq!(b.name(), "py_starter");
        // its view is the renderer its record names, read from the folder
        assert_eq!(spec["record"]["renderer"], "renderer.js");
        let record = spec["record"].as_object().cloned().unwrap();
        let source = b.renderer(&record).expect("the starter has a renderer");
        assert!(source.contains("export function mount(ctx)"), "{source}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_invalid_tui_in_bundle_yaml_is_refused_and_the_instance_keeps_its_view() {
        let own = json!({"tui": tui("kept")});
        let (h, dir) = world(
            "bad",
            &json!({"tui": [{"title": "S", "call": {"verb": "v"}, "show": "grid"}]}),
            Some(own.clone()),
        )
        .await;
        let e = crate::kern::cps::run(|d| refresh_views(&h, "board", &dir, d)).await.expect_err("refused");
        assert!(e.contains("view.tui[0]") && e.contains("show"), "{e}");
        assert_eq!(view_of(&h), own, "the instance keeps its view");
    }
}
