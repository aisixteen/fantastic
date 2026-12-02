//! THE DEV WATCHER (owner, 2026-10-08): a change under a host bundle's folder
//! (`.fantastic/bundles/<name>/`, `tmp/folder_bundles.md`) takes effect AT ONCE.
//!
//! - any file of the bundle but its renderer → the kernel's `reload_bundle {name}`:
//!   `bundle.yaml` re-read and every live instance stopped ABRUPTLY and restarted
//!   (in-flight calls settle `reloaded`) — the owner's rule for a code change —
//!   then each instance's declared TUI `view` written again from `bundle.yaml`;
//! - its RENDERER file (the `record.renderer` its `bundle.yaml` names) → each
//!   instance gets `update_agent {id, renderer: <its same path>}`: no restart, the
//!   parent canvas sees `renderer` in the event's `changed` and its tabs swap the
//!   frame's module in place. The page reads the renderer through the canvas.
//!
//! EVENT-DRIVEN (owner 2026-10-08: no idle loops): the lib's `watch_path` on the
//! root loader's DISCOVERED store (a file_bridge rooted at the state folder)
//! pushes `changed {path, kind}` from the disk's own events (FSEvents /
//! inotify). It is not recursive: `bundles` is watched (a folder added or
//! removed) and so is each bundle's own folder. A burst (an editor's save) is
//! taken together: after the first event, what else arrives in [`SETTLE`].
//! Nothing runs while nothing changes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::kern::cps::Done;
use crate::kern::host::Host;

/// The host's bundle folders, under the store's root (the state folder).
const BUNDLES: &str = "bundles";
/// A burst of events (one save) is taken together within this.
const SETTLE: Duration = Duration::from_millis(150);
/// The watcher's own inbox (the store's events land here).
const INBOX: &str = "bundle_watch";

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

/// The renderer a bundle names (`record.renderer`, relative to its folder).
pub fn renderer_file(dir: &Path) -> Option<PathBuf> {
    let f = bundle_record(dir)?.get("renderer")?.as_str()?.to_string();
    Some(dir.join(f))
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

/// Tell every instance of bundle `name` its renderer changed: `update_agent {id,
/// renderer}` with the path it already holds (the bundle's when it holds none), so
/// the parent canvas redraws the frame. Sent one after another, as [`refresh_views`].
pub async fn redraw_renderers(h: &Host, name: &str, dir: &Path, done: Done<Result<(), String>>) {
    send_updates(h.clone(), renderer_updates(h, name, dir).into_iter().collect(), done).await;
}

/// The `update_agent {id, renderer}` of every instance of bundle `name` that has a
/// renderer.
fn renderer_updates(h: &Host, name: &str, dir: &Path) -> Vec<(String, Value)> {
    let declared = bundle_record(dir).and_then(|r| r.get("renderer").cloned());
    instances(h, name)
        .into_iter()
        .filter_map(|id| {
            let own = h
                .kernel
                .resolve_target(id.as_str())
                .and_then(|a| a.record().meta.get("renderer").cloned());
            let path = own
                .filter(Value::is_string)
                .or_else(|| declared.clone().filter(Value::is_string))?;
            Some((id.clone(), json!({"type": "update_agent", "id": id, "renderer": path})))
        })
        .collect()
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

fn err_of(r: &Value) -> Option<String> {
    r.get("error").and_then(Value::as_str).map(str::to_string)
}

/// The new folders whose files were watched BEFORE their bundle loaded (a
/// spawn arms its folder, then loads it): their own `added` event, however late
/// it comes (Windows), has nothing left to load — reloading then restarted the
/// instance made since, mid-call.
static ARMED: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());

/// Watch new bundle folder `name`'s files before it is loaded: an edit from now
/// on is an event, and the folder's own `added` event reloads nothing.
/// `done` runs when the watch call settled: the folder is loaded after that.
pub async fn arm(h: &Host, name: &str, done: Done<()>) {
    // marked first: the folder's event may be handled while the watch is armed
    ARMED
        .lock()
        .expect("armed folders")
        .insert(name.to_string());
    match store_of(h) {
        // THE SHELL'S OWN WATCH (its bundle watcher, as at boot), never the asker's: a
        // spawn asked through a canvas runs inside the canvas's dispatch, whose lines
        // do not reach the store. Only the watch runs as the operator, in a task of its
        // own; `done` runs back under the caller's captured identity.
        Some(store) => {
            let back = fantastic_kernel::Inherited::capture();
            let done = crate::kern::cps::done(move |()| async move { back.scope(done(())).await });
            let (h, path) = (h.clone(), format!("{BUNDLES}/{name}"));
            tokio::spawn(fantastic_kernel::send::as_operator(async move { watch_path(&h, &store, &path, done).await }));
        }
        None => done(()).await,
    }
}

/// The root loader's discovered store: the one that reports the bundle folders.
fn store_of(h: &Host) -> Option<fantastic_kernel::AgentId> {
    fantastic_kernel::persistence::find_store(&h.kernel)
}

/// Watch `path` on the store; a refusal is logged when the call settles, then `done` runs.
async fn watch_path(h: &Host, store: &fantastic_kernel::AgentId, path: &str, done: Done<()>) {
    let path = path.to_string();
    h.operator_then(&store.0, json!({"type": "watch_path", "path": path}), move |out| async move {
        if let Some(e) = err_of(&out.result) {
            tracing::warn!("bundle watch {path}: {e}");
        }
        done(()).await;
    })
    .await;
}

/// [`watch_path`] with nothing to do after it.
async fn watch_only(h: &Host, store: &fantastic_kernel::AgentId, path: &str) {
    watch_path(h, store, path, crate::kern::cps::done(|()| async {})).await;
}

/// The bundle a changed path belongs to, and whether it is the bundle's folder
/// itself (added / removed) rather than a file in it.
fn bundle_of(path: &str) -> Option<(String, bool)> {
    let rest = path
        .trim_start_matches("./")
        .strip_prefix(BUNDLES)?
        .trim_start_matches('/');
    let mut parts = rest.split('/');
    let name = parts.next().filter(|n| !n.is_empty())?.to_string();
    Some((name, parts.next().is_none()))
}

/// Watch `<state>/bundles/` for the life of the process — on the disk's events,
/// through the root loader's discovered store.
pub fn spawn(h: Arc<Host>, store_dir: PathBuf) {
    let root = store_dir.join("bundles");
    tokio::spawn(async move {
        if let Err(e) = std::fs::create_dir_all(&root) {
            tracing::warn!("{}: {e}", root.display());
            return;
        }
        let Some(store) = store_of(&h) else {
            tracing::warn!("bundle watch: the root loader has no store");
            return;
        };
        let inbox = fantastic_kernel::AgentId::from(INBOX);
        let rx = h.kernel.ensure_inbox(&inbox);
        // the shell is the in-process operator
        if let Some(denial) = fantastic_kernel::send::as_operator(h.kernel.watch(&store, inbox.clone())).await {
            tracing::warn!("bundle watch: {denial}");
            return;
        }
        watch_only(&h, &store, BUNDLES).await;
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                if let Some(n) = e.file_name().to_str() {
                    watch_only(&h, &store, &format!("{BUNDLES}/{n}")).await;
                }
            }
        }
        Pump { h: (*h).clone(), root, store, rx }.run().await;
    });
}

/// The watcher's loop, one burst at a time: the next burst is waited for (an inbox
/// event) only after this one's reloads and view writes settled, so two saves never
/// reorder. Nothing waits for a settle: each step is the continuation of the one before.
struct Pump {
    h: Host,
    root: PathBuf,
    store: fantastic_kernel::AgentId,
    rx: fantastic_kernel::inbox::InboxReceiver,
}

impl Pump {
    fn run(self) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let mut me = self;
            let Some(first) = me.rx.recv().await else { return };
            let (h, root, store) = (me.h.clone(), me.root.clone(), me.store.clone());
            // the burst: this event and every one within SETTLE
            let mut items = vec![first];
            tokio::time::sleep(SETTLE).await;
            while let Some(more) = me.rx.try_recv() {
                items.push(more);
            }
            let mut code: BTreeSet<String> = BTreeSet::new();
            let mut drawn: BTreeSet<String> = BTreeSet::new();
            for it in &items {
                let p = &it.payload;
                if p.get("type").and_then(Value::as_str) != Some("changed") {
                    continue;
                }
                let Some((name, is_folder)) =
                    p.get("path").and_then(Value::as_str).and_then(bundle_of)
                else {
                    continue;
                };
                let dir = root.join(&name);
                if !dir.is_dir() {
                    if is_folder {
                        // made again later, it is a new folder
                        ARMED.lock().expect("armed folders").remove(&name);
                    }
                    continue; // removed: nothing to load
                }
                if is_folder {
                    // a NEW bundle: watch its files too, and load it — unless it
                    // was armed before its load (`arm`)
                    if !ARMED.lock().expect("armed folders").contains(&name) {
                        watch_only(&h, &store, &format!("{BUNDLES}/{name}")).await;
                        code.insert(name);
                    }
                    continue;
                }
                let file = p.get("path").and_then(Value::as_str).unwrap_or("");
                // python's own bytecode cache, written when an instance FIRST runs
                // its code: not an edit — taken as one, it restarted every instance
                // right after placing (and dropped the frame's first click)
                if Path::new(file)
                    .file_name()
                    .is_some_and(|f| f == "__pycache__")
                {
                    continue;
                }
                let is_renderer = renderer_file(&dir)
                    .is_some_and(|v| v.file_name() == Path::new(file).file_name());
                if is_renderer {
                    drawn.insert(name)
                } else {
                    code.insert(name)
                };
            }
            // a folder with no `bundle.yaml` yet is one being written, not a
            // bundle: nothing to load (its `bundle.yaml` arriving is the event)
            code.retain(|name| root.join(name).join("bundle.yaml").is_file());
            drawn.retain(|name| root.join(name).join("bundle.yaml").is_file());
            let reloads: std::collections::VecDeque<String> = code.iter().cloned().collect();
            me.reload(reloads, drawn.into_iter().collect()).await;
        })
    }

    /// Every changed bundle is reloaded and its instances get its declared view
    /// again, then — a save that touches the code AND the renderer at once (an agent
    /// rewriting the bundle) reloads the code and THEN redraws — each bundle whose
    /// renderer changed has its frames redrawn.
    fn reload(self, mut names: std::collections::VecDeque<String>, redraws: std::collections::VecDeque<String>) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let Some(name) = names.pop_front() else {
                return self.redraw(redraws).await;
            };
            let h = self.h.clone();
            h.operator_then("kernel", json!({"type": "reload_bundle", "name": name}), move |out| async move {
                if let Some(e) = err_of(&out.result) {
                    tracing::warn!("bundle {name}: reload: {e}");
                }
                let (h, dir) = (self.h.clone(), self.root.join(&name));
                refresh_views(
                    &h,
                    &name.clone(),
                    &dir,
                    crate::kern::cps::done(move |r: Result<(), String>| async move {
                        if let Err(e) = r {
                            tracing::warn!("bundle {name}: its view: {e}");
                        }
                        self.reload(names, redraws).await;
                    }),
                )
                .await;
            })
            .await;
        })
    }

    fn redraw(self, mut names: std::collections::VecDeque<String>) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let Some(name) = names.pop_front() else {
                return self.run().await;
            };
            let h = self.h.clone();
            let dir = self.root.join(&name);
            redraw_renderers(
                &h,
                &name.clone(),
                &dir,
                crate::kern::cps::done(move |r: Result<(), String>| async move {
                    if let Err(e) = r {
                        tracing::warn!("bundle {name}: its renderer: {e}");
                    }
                    self.redraw(names).await;
                }),
            )
            .await;
        })
    }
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

    #[tokio::test]
    async fn a_renderer_edit_tells_each_instance_its_renderer() {
        let (h, dir) = world("renderer", &json!({}), None).await;
        assert_eq!(
            renderer_updates(&h, "board", &dir),
            vec![(
                "board_1".to_string(),
                json!({"type": "update_agent", "id": "board_1", "renderer": "renderer.js"})
            )]
        );
        crate::kern::cps::run(|d| redraw_renderers(&h, "board", &dir, d)).await.unwrap();
        let rec = h.kernel.resolve_target("board_1").unwrap().record().meta.clone();
        assert_eq!(rec["renderer"], "renderer.js", "{rec:?}");
    }

    #[tokio::test]
    async fn an_instance_keeps_its_own_renderer_path_on_a_redraw() {
        let (h, dir) = world("own-renderer", &json!({}), None).await;
        let r = crate::kern::cps::op(
            &h,
            "kernel",
            json!({"type": "update_agent", "id": "board_1", "renderer": "alt.js"}),
        )
        .await
        .result;
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(renderer_updates(&h, "board", &dir)[0].1["renderer"], "alt.js");
        // a bundle that names no renderer, and an instance that holds none: nothing sent
        std::fs::write(dir.join("bundle.yaml"), "base: py_agent\nsentence: s\n").unwrap();
        let r = crate::kern::cps::op(
            &h,
            "kernel",
            json!({"type": "update_agent", "id": "board_1", "renderer": null}),
        )
        .await
        .result;
        assert!(r.get("error").is_none(), "{r}");
        assert!(renderer_updates(&h, "board", &dir).is_empty());
    }

    #[test]
    fn renderer_file_is_the_bundles_record_renderer() {
        let dir = std::env::temp_dir().join(format!("fc-bw-{}-rfile", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_bundle(&dir, &json!({}));
        assert_eq!(renderer_file(&dir), Some(dir.join("renderer.js")));
        std::fs::write(dir.join("bundle.yaml"), "base: py_agent\nsentence: s\n").unwrap();
        assert_eq!(renderer_file(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn bundle_of_reads_paths_relative_to_the_store() {
        assert_eq!(
            bundle_of("bundles/board/renderer.js"),
            Some(("board".to_string(), false))
        );
        assert_eq!(
            bundle_of("bundles/board"),
            Some(("board".to_string(), true))
        );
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
