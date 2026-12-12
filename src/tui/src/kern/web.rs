//! THE CANVAS'S AGENTS — the blueprint's records (grant model v9, `initial-tree.md`):
//!
//! ```text
//! user
//! ├── files
//! │   └── static_files    file_bridge view   THE files every view's cells load:
//! │                                          GET /static_files/file/<path>
//! ├── web                 web.tools          the HTTP host, loopback, `port` picked once
//! │   ├── canvas_ws       web_ws.tools       the page's leg: web_call, reflect, watch on canvas_root
//! │   ├── canvas_page     canvas_page.tools  THE CANVAS PAGE, embedded in the binary
//! │   └── mcp             web_mcp.tools      the coding CLI's leg
//! └── canvas_root         canvas.tools       THE USER SPACE: the main canvas (`main: true`)
//!     ├── canvas_garage   canvas.tools       the garage, an open sub-canvas
//!     └── canvas_<name>   canvas.tools       a CHILD canvas (`new_canvas` sent to a canvas)
//!         └── canvas_<sub>  …                 a canvas it spawned, the same way
//! ```
//!
//! A canvas's CHILDREN are its cells, the canvases it spawned among them: deleting a
//! canvas deletes its whole subtree. Each canvas keeps its own state (places, flags,
//! order, background) in the memory store (`kern/backend/state`). The page opens ONE
//! canvas: `/canvas_page/file/index.html?canvas=<id>`, and its socket
//! (`/<canvas id>/ws`) runs as the page's leg, `canvas_ws`.
//!
//! THE PAGE'S LEG HOLDS ONE LINE: `web_call`, `reflect` and `watch` on the `canvas_root`
//! subtree (no canvas isolation: any page may `web_call` any agent in any canvas, the
//! user's responsibility). `web`, its parent, holds the same reach (its cap). No code
//! writes a line: the blueprint seeds them, and a canvas [`new_canvas`] makes holds its
//! parent's create line, on itself ([`child_canvas_lines`]), and nothing else.
//!
//! `port`: the first boot picks a free port, or takes `--port N`, and records it on
//! `web`; later runs read it from the record, and a different `--port` overwrites it
//! (only when no kernel runs here — a running one refuses every argument, `run.rs`).
//!
//! `web` is the core listener: it listens in every mode (`Host::boot`); `fantastic
//! canvas` only checks the canvas's agents are here and names its URL.

use serde_json::{json, Map, Value};

use crate::kern::cps::Done;
use crate::kern::host::Host;

pub const WEB_ID: &str = "web";
pub const CANVAS_PAGE_ID: &str = "canvas_page";
pub const CANVAS_WS_ID: &str = "canvas_ws";
/// The main canvas, under `user`: the one the page opens with no `?canvas`.
pub const CANVAS_NODE_ID: &str = "canvas_root";
/// The canvas's one file view, under `files`: every view's cells load
/// `GET /static_files/file/<path>` from it.
pub const STATIC_FILES_ID: &str = "static_files";

fn meta(h: &Host, id: &str) -> Map<String, Value> {
    h.kernel.resolve_target(id)
        .map(|a| a.record().meta.clone())
        .unwrap_or_default()
}

#[cfg(test)]
async fn create(h: &Host, spec: Value, done: Done<Result<(), String>>) {
    let id = spec["id"].as_str().unwrap_or("?").to_string();
    h.operator_then("kernel", fantastic_kernel::verbs::call("create_agent", spec), move |out| async move {
        done(fantastic_kernel::refusal::error_text(&out.result).map_or(Ok(()), |e| Err(format!("could not create `{id}`: {e}")))).await;
    })
    .await;
}

/// THE LINES A CHILD CANVAS `node` OF `parent` HOLDS, written by its creator in the create
/// spec: the parent's own CREATE line, keyed to `node` (its own subtree), and nothing
/// else. No other line of the parent is copied.
#[must_use]
pub fn child_canvas_lines(parent_can: &Value, parent: &str, node: &str) -> Value {
    let mut out = Map::new();
    if let Some(create) = parent_can.get(parent).and_then(|l| l.get("create")) {
        out.insert(node.to_string(), json!({"create": create}));
    }
    Value::Object(out)
}

/// Every canvas: the main canvas under `user`, and each canvas nested under a canvas
/// (`new_canvas` on it), at any depth. Sorted.
pub fn canvases(h: &Host) -> Vec<String> {
    let mut out = Vec::new();
    let mut parents = vec![crate::env::HUMAN.to_string()];
    while let Some(parent) = parents.pop() {
        for a in h.kernel.agent_ids().into_iter().filter_map(|aid| h.kernel.resolve_target(aid.as_str())) {
            let r = a.record();
            if r.parent_id.as_deref() != Some(parent.as_str())
                || r.handler_module.as_deref() != Some(crate::kern::backend::HANDLER_MODULE)
            {
                continue;
            }
            out.push(a.id.0.clone());
            parents.push(a.id.0.clone());
        }
    }
    out.sort();
    out
}

/// `new_canvas {name}` (`canvas.tools`, sent to the canvas `parent`): a CHILD
/// canvas `canvas_<name>` of `parent`, holding [`child_canvas_lines`]. The PARENT
/// sends the create AS ITSELF (`by`'s own call): its create line and its cap judge the
/// child and every line it hands out, so a canvas whose create line does not name
/// `canvas.tools` makes none. Returns its node id. A name taken anywhere is refused.
pub(crate) async fn new_canvas(h: &Host, by: &crate::kern::backend::By, parent: &str, name: &str, done: Done<Result<String, String>>) {
    let canvas_parent = h
        .kernel
        .resolve_target(parent)
        .is_some_and(|a| a.record().handler_module.as_deref() == Some(crate::kern::backend::HANDLER_MODULE));
    if !canvas_parent {
        return done(Err(format!("new_canvas: `{parent}` is not a canvas"))).await;
    }
    let node = format!("canvas_{name}");
    if h.kernel.exists(&node) {
        return done(Err(format!("a canvas `{node}` already exists"))).await;
    }
    // an asker's new canvas is checked as the asker first: its lines must create a
    // `canvas.tools` here; then the parent makes it as itself
    let asked: Map<String, Value> = [
        ("id".to_string(), json!(node)),
        ("handler_module".to_string(), json!(crate::kern::backend::HANDLER_MODULE)),
        ("main".to_string(), json!(false)),
    ]
    .into_iter()
    .collect();
    if let Err(refused) = crate::kern::backend::asker_may_create(h, by, &fantastic_kernel::AgentId::from(parent), &asked).await {
        return done(Err(fantastic_kernel::refusal::error_text(&refused).unwrap_or_else(|| "refused".into()))).await;
    }
    // a line on the new canvas itself names an id that is not there yet, so no writer holds
    // it at the create (non-elevating: the writer must hold every line it hands out): the
    // create is made bare, and its one line is written when the parent's create line
    // selects the new canvas.
    let can = child_canvas_lines(meta(h, parent).get("can").unwrap_or(&Value::Null), parent, &node);
    let mut spec = json!({"type": "create_agent", "parent_id": parent, "id": node,
        "handler_module": crate::kern::backend::HANDLER_MODULE, "main": false});
    // what its chats are given, as its parent names it: their store, system block and person
    let pm = meta(h, parent);
    for k in ["memory_store_id", "file_bridge_id", "system_prompt_file", "person_id"] {
        if let Some(v) = pm.get(k) {
            spec[k] = v.clone();
        }
    }
    let (h2, by2) = (h.clone(), by.clone());
    by.own(h, "kernel", spec, move |out| async move {
        if let Some(e) = fantastic_kernel::refusal::error_text(&out.result) {
            return done(Err(format!("could not create `{node}`: {e}"))).await;
        }
        let lines = json!({"type": "update_agent", "id": node, "can": can});
        let (h3, by3) = (h2.clone(), by2.clone());
        by2.own(&h2, "kernel", lines, move |out| async move {
            let Some(e) = fantastic_kernel::refusal::error_text(&out.result) else {
                return done(Ok(node)).await;
            };
            // ALL OR NOTHING: a canvas without its line is not left standing (a retry
            // would hit "already exists"); the parent made it, the parent deletes it
            let refused = format!("could not give `{node}` its line: {e}");
            let gone = json!({"type": "delete_agent", "id": node});
            by3.own(&h3, "kernel", gone, move |out| async move {
                done(Err(match fantastic_kernel::refusal::error_text(&out.result) {
                    Some(d) => format!("{refused}; and it could not be deleted: {d}"),
                    None => refused,
                }))
                .await;
            })
            .await;
        })
        .await;
    })
    .await;
}

/// The page of canvas `canvas` at `authority`: one canvas per tab, by `?canvas`.
#[must_use]
pub fn page_url(authority: &str, canvas: &str) -> String {
    format!("http://{authority}/{CANVAS_PAGE_ID}/file/index.html?canvas={canvas}")
}

/// What `ensure` serves: the canvas's page, on its port.
pub struct Urls {
    pub canvas: String,
    pub port: u16,
}

/// A wildcard listener address (`0.0.0.0`, `::`): it listens on every address, and a
/// browser cannot dial it.
pub fn is_wildcard(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::")
}

/// The authority a browser dials for a `web` listening at `host` on `port`. A wildcard
/// is reached at `localhost`, which the Host guard admits on the loopback identity
/// (`fantastic_web`'s `origin.rs`); an IPv6 literal is bracketed, as a URL spells it;
/// any other address is itself.
pub fn canvas_authority(host: &str, port: u16) -> String {
    match host {
        h if is_wildcard(h) => format!("localhost:{port}"),
        h if h.contains(':') => format!("[{h}]:{port}"),
        h => format!("{h}:{port}"),
    }
}

/// THE RUN FILE (owner 2026-10-16, for a local manager of fantastics): while this
/// process serves the canvas, `{pid, port, url}` — written once it serves,
/// removed at a clean exit. In the state folder (`<state>/cli/canvas.yaml`). A killed process leaves it
/// behind: the lock (`<state>/lock.yaml`, flocked while the kernel runs) says
/// whether it is live.
pub const RUN_FILE: &str = fantastic_home::RUN_FILE;

/// Write `state`'s [`RUN_FILE`] for this process.
pub fn write_run_file(state: &std::path::Path, urls: &Urls) -> Result<(), String> {
    crate::atomic::write_yaml(
        &state.join(RUN_FILE),
        &json!({"pid": std::process::id(), "port": urls.port, "url": urls.canvas}),
    )
}

/// Remove `state`'s [`RUN_FILE`] at a clean exit (none written: nothing to remove).
pub fn remove_run_file(state: &std::path::Path) {
    let _ = std::fs::remove_file(state.join(RUN_FILE));
}

/// Check the canvas's agents are in the tree and the `--port`/`--host` asked for are
/// what `web` holds (`Host::boot` set them before the listener booted), and return the
/// page's URL: the main canvas. Creates no agent and writes no line: they are the
/// blueprint's records.
pub async fn ensure(h: &Host, port: Option<u16>, bind: Option<&str>) -> Result<Urls, String> {
    let recorded = meta(h, WEB_ID)
        .get("port")
        .and_then(Value::as_u64)
        .map(|p| p as u16);
    // the address the `web` listens on (its `bind`, else its `host`)
    let bound = fantastic_web::listen_host(&meta(h, WEB_ID));
    if let Some(b) = bind {
        if bound != b {
            return Err(format!("--host {b}: the `web` leg still binds {bound}"));
        }
    }
    let port = match (recorded, port) {
        // Repeating the recorded port changes nothing, so it is not a conflict.
        (Some(r), Some(p)) if r == p => p,
        // `Host::boot` already set a new --port on the record before the
        // listener booted; a mismatch here means that write was refused.
        (r, Some(p)) => {
            return Err(format!(
                "--port {p}: the `web` leg still serves port {} (its record refused the new port)",
                r.map_or("?".into(), |r| r.to_string())
            ))
        }
        (Some(r), None) => r,
        (None, None) => return Err("the `web` record has no port".into()),
    };
    for id in [WEB_ID, CANVAS_PAGE_ID, CANVAS_WS_ID, CANVAS_NODE_ID, STATIC_FILES_ID] {
        if !h.kernel.exists(id) {
            return Err(format!("the canvas's `{id}` is not in the tree (the blueprint seeds it)"));
        }
    }
    Ok(Urls { canvas: page_url(&canvas_authority(&bound, port), CANVAS_NODE_ID), port })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_url_opens_one_canvas_by_its_query() {
        assert_eq!(
            page_url("127.0.0.1:8123", CANVAS_NODE_ID),
            "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_root"
        );
        assert_eq!(
            page_url("localhost:8088", "canvas_garage"),
            "http://localhost:8088/canvas_page/file/index.html?canvas=canvas_garage"
        );
    }

    #[test]
    fn a_wildcard_bind_is_reached_at_localhost_and_other_addresses_are_themselves() {
        // a browser cannot dial a wildcard: the guard admits `localhost` for it
        assert_eq!(canvas_authority("0.0.0.0", 8088), "localhost:8088");
        assert_eq!(canvas_authority("::", 8088), "localhost:8088");
        // a loopback bind keeps the address it names
        assert_eq!(canvas_authority("127.0.0.1", 8123), "127.0.0.1:8123");
        assert_eq!(canvas_authority("localhost", 8123), "localhost:8123");
        // a LAN address answers itself; an IPv6 literal is bracketed as a URL spells it
        assert_eq!(canvas_authority("192.168.1.5", 8088), "192.168.1.5:8088");
        assert_eq!(canvas_authority("::1", 8088), "[::1]:8088");
    }

    #[test]
    fn the_run_file_names_this_process_its_port_and_url_until_a_clean_exit() {
        let d = std::env::temp_dir().join(format!("fc-runfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let urls = Urls {
            canvas: page_url("127.0.0.1:8123", CANVAS_NODE_ID),
            port: 8123,
        };
        write_run_file(&d, &urls).unwrap();
        let v = crate::atomic::read_yaml(&d.join(RUN_FILE)).unwrap();
        assert_eq!(
            v,
            json!({"pid": std::process::id(), "port": 8123, "url": urls.canvas})
        );
        remove_run_file(&d);
        assert!(!d.join(RUN_FILE).exists());
        remove_run_file(&d); // nothing left: still fine
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The canvas tree on a real kernel: `new_canvas` nests a child canvas under the canvas
/// that calls it, holding its own lines, a taken name is refused anywhere, deleting a
/// canvas deletes the canvases it spawned, and the listing reaches nested canvases.
#[cfg(test)]
pub(crate) mod canvas_tree_tests {
    use super::*;
    use crate::env::ClientCfg;
    use fantastic_kernel::{Agent, AgentId as KernelId, Kernel};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    /// A scratch project dir for one test.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fc-canvas-tree-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A host whose root is `kernel` (the kernel-state root the canvas tree is made under).
    pub(crate) fn harness(dir: &Path) -> Host {
        let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.to_path_buf(),
        });
        kernel.bundles.register(
            fantastic_core::HANDLER_MODULE,
            fantastic_core::KernelStateBundle::default(),
        );
        kernel.bundles.register(
            crate::kern::backend::HANDLER_MODULE,
            crate::kern::backend::BackendBundle,
        );
        // the agents the canvas world creates (`create_agent` refuses a handler that is not installed)
        kernel.bundles.register(
            fantastic_user::HANDLER_MODULE,
            fantastic_user::UserBundle,
        );
        kernel.bundles.register(
            fantastic_canvas_page::HANDLER_MODULE,
            fantastic_canvas_page::CanvasPageBundle,
        );
        let kernel = Arc::new(kernel);
        let root = Agent::new(
            KernelId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            Map::new(),
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        Host {
            kernel,
            cfg: ClientCfg::here(),
            root: "kernel".to_string(),
        }
    }

    /// The main canvas as the blueprint seeds it, under `user`.
    async fn canvas_world(dir: &Path) -> Host {
        let h = harness(dir);
        for spec in [
            json!({"parent_id": "kernel", "id": crate::env::HUMAN, "handler_module": "user.tools"}),
            json!({"parent_id": "kernel", "id": CANVAS_PAGE_ID, "handler_module": "canvas_page.tools"}),
        ] {
            crate::kern::cps::run(|d| create(&h, spec, d)).await.unwrap();
        }
        let main = json!({"parent_id": crate::env::HUMAN, "id": CANVAS_NODE_ID,
            "handler_module": crate::kern::backend::HANDLER_MODULE, "main": true, "can": blueprint_lines()});
        crate::kern::cps::run(|d| create(&h, main, d)).await.unwrap();
        h
    }

    /// The main canvas's lines, as the blueprint seeds them.
    fn blueprint_lines() -> Value {
        json!({
            CANVAS_NODE_ID: {"create": {"who": ["*"], "what": "*"}},
            "memory": {"call": ["append", "read", "copy", "put_bytes", "get_bytes"]},
        })
    }

    async fn new_canvas(h: &Host, parent: &str, name: &str, done: Done<Result<String, String>>) {
        super::new_canvas(h, &crate::kern::backend::By::Operator, parent, name, done).await;
    }

    fn parent_of(h: &Host, id: &str) -> Option<String> {
        h.kernel.resolve_target(KernelId::from(id).as_str())
            .and_then(|a| a.record().parent_id.clone())
    }

    #[tokio::test]
    async fn a_canvas_makes_its_new_canvas_as_its_child_holding_its_own_lines() {
        let dir = scratch("nested");
        let h = canvas_world(&dir).await;
        let node = crate::kern::cps::run(|d| new_canvas(&h, CANVAS_NODE_ID, "research", d)).await.unwrap();
        assert_eq!(node, "canvas_research");
        assert_eq!(parent_of(&h, &node).as_deref(), Some(CANVAS_NODE_ID), "a CHILD of the calling canvas");
        let rec = h.kernel.resolve_target(node.as_str()).unwrap().record();
        assert_eq!(rec.handler_module.as_deref(), Some(crate::kern::backend::HANDLER_MODULE));
        // its PARENT's create line, keyed to itself, and nothing else
        assert_eq!(rec.meta["can"], json!({"canvas_research": {"create": {"who": ["*"], "what": "*"}}}));
        let deeper_lines = child_canvas_lines(&rec.meta["can"], "canvas_research", "canvas_deeper");
        assert_eq!(deeper_lines["canvas_deeper"], json!({"create": {"who": ["*"], "what": "*"}}));
        // a canvas made by that child nests one level deeper
        let deeper = crate::kern::cps::run(|d| new_canvas(&h, &node, "deeper", d)).await.unwrap();
        assert_eq!(parent_of(&h, &deeper).as_deref(), Some("canvas_research"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new canvas names what its parent names for its chats: store, system block, person.
    #[tokio::test]
    async fn a_new_canvas_names_its_parents_chat_store_block_and_person() {
        let dir = scratch("fields");
        let h = canvas_world(&dir).await;
        let fields = json!({"memory_store_id": "memory", "file_bridge_id": "prompt_file", "system_prompt_file": "prompt.md", "person_id": crate::env::HUMAN});
        let mut p = fields.as_object().unwrap().clone();
        p.insert("type".into(), json!("update_agent"));
        p.insert("id".into(), json!(CANVAS_NODE_ID));
        let r = crate::kern::cps::op(&h, "kernel", Value::Object(p)).await;
        assert!(r.result.get("error").is_none(), "{:?}", r.result);
        let node = crate::kern::cps::run(|d| new_canvas(&h, CANVAS_NODE_ID, "named", d)).await.unwrap();
        let m = meta(&h, &node);
        for (k, v) in fields.as_object().unwrap() {
            assert_eq!(m.get(k), Some(v), "{k}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_name_taken_anywhere_in_the_tree_is_refused_and_nothing_is_made() {
        let dir = scratch("clash");
        let h = canvas_world(&dir).await;
        crate::kern::cps::run(|d| new_canvas(&h, CANVAS_NODE_ID, "research", d)).await.unwrap();
        // the same name under the same canvas
        let err = crate::kern::cps::run(|d| new_canvas(&h, CANVAS_NODE_ID, "research", d)).await
            .unwrap_err();
        assert!(
            err.contains("canvas_research") && err.contains("already exists"),
            "{err}"
        );
        // a name the main canvas already holds, asked from a nested canvas
        let err = crate::kern::cps::run(|d| new_canvas(&h, "canvas_research", "root", d)).await.unwrap_err();
        assert!(
            err.contains("canvas_root") && err.contains("already exists"),
            "{err}"
        );
        // sorted
        assert_eq!(canvases(&h), vec!["canvas_research".to_string(), CANVAS_NODE_ID.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `web` record as a recorded run left it: its port, and its `bind` (or `host`) when `--host` named one.
    /// Kernel-state handled, so the tree boots no listener here.
    async fn recorded_web(h: &Host, extra: Value) {
        let mut spec = json!({"parent_id": "kernel", "id": WEB_ID, "handler_module": fantastic_core::HANDLER_MODULE, "port": 8088});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            spec[k] = v;
        }
        crate::kern::cps::run(|d| create(h, spec, d)).await.unwrap();
    }

    #[tokio::test]
    async fn a_recorded_web_refuses_a_bind_it_does_not_hold() {
        let dir = scratch("bind-refused");
        let h = harness(&dir);
        recorded_web(&h, json!({"bind": "0.0.0.0"})).await;
        // another bind than the record's: refused before anything is created or booted
        let Err(err) = ensure(&h, None, Some("127.0.0.1")).await else {
            panic!("a bind the record does not hold is refused")
        };
        assert!(
            err.contains("--host 127.0.0.1") && err.contains("still binds 0.0.0.0"),
            "{err}"
        );
        // a recorded web with no host binds the default: `--host 0.0.0.0` is refused against it
        let plain = scratch("bind-refused-default");
        let h2 = harness(&plain);
        recorded_web(&h2, json!({})).await;
        let Err(err) = ensure(&h2, None, Some("0.0.0.0")).await else {
            panic!("refused")
        };
        assert!(
            err.contains("--host 0.0.0.0") && err.contains("still binds 127.0.0.1"),
            "{err}"
        );
        // a record from before `bind` names its listener in `host`, and that is the bind it holds
        let legacy = scratch("bind-refused-legacy");
        let h3 = harness(&legacy);
        recorded_web(&h3, json!({"host": "0.0.0.0"})).await;
        let Err(err) = ensure(&h3, None, Some("127.0.0.1")).await else {
            panic!("refused")
        };
        assert!(err.contains("still binds 0.0.0.0"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&plain);
        let _ = std::fs::remove_dir_all(&legacy);
    }

    #[tokio::test]
    async fn only_a_canvas_spawns_a_canvas_and_a_name_is_required() {
        let dir = scratch("refuse");
        let h = canvas_world(&dir).await;
        let err = crate::kern::cps::run(|d| new_canvas(&h, CANVAS_PAGE_ID, "x", d)).await.unwrap_err();
        assert!(err.contains("is not a canvas"), "{err}");
        assert!(!h.kernel.exists(KernelId::from("canvas_x").as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn deleting_a_canvas_deletes_the_canvases_it_spawned() {
        let dir = scratch("cascade");
        let h = canvas_world(&dir).await;
        let node = crate::kern::cps::run(|d| new_canvas(&h, CANVAS_NODE_ID, "research", d)).await.unwrap();
        let deeper = crate::kern::cps::run(|d| new_canvas(&h, &node, "deeper", d)).await.unwrap();
        let out = crate::kern::cps::op(&h, "kernel", json!({"type": "delete_agent", "id": node})).await;
        assert!(out.result.get("error").is_none(), "{:?}", out.result);
        for gone in [&node, &deeper] {
            assert!(!h.kernel.exists(KernelId::from(gone.as_str()).as_str()), "{gone} is gone");
        }
        assert!(h.kernel.exists(KernelId::from(CANVAS_NODE_ID).as_str()), "the main canvas stays");
        assert_eq!(canvases(&h), vec![CANVAS_NODE_ID.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_listing_reaches_the_main_canvas_and_every_nested_one() {
        let dir = scratch("listing");
        let h = canvas_world(&dir).await;
        let nested = crate::kern::cps::run(|d| new_canvas(&h, CANVAS_NODE_ID, "research", d)).await.unwrap();
        let nested_deeper = crate::kern::cps::run(|d| new_canvas(&h, &nested, "deeper", d)).await.unwrap();
        let mut expect = vec![CANVAS_NODE_ID.to_string(), nested, nested_deeper];
        expect.sort();
        assert_eq!(canvases(&h), expect);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_canvas_that_is_not_under_user_is_not_listed() {
        let dir = scratch("unlisted");
        let h = canvas_world(&dir).await;
        // a canvas.tools node under the root, not under `user` or any canvas
        crate::kern::cps::run(|d| create(&h, json!({"parent_id": "kernel", "id": "stray", "handler_module": crate::kern::backend::HANDLER_MODULE}), d)).await.unwrap();
        assert!(!canvases(&h).iter().any(|n| n == "stray"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// THE BLUEPRINT'S GRANTS, judged by the kernel's own gate: the tree and every `can` line
/// of `blueprint.yaml` stood up on a bare kernel (`@root` is the kernel's root, as the
/// seed writes it), then `Kernel::may_call` for the page's leg, the coding CLI's leg and
/// the main canvas.
#[cfg(test)]
mod blueprint_grant_tests {
    use fantastic_kernel::{AgentId, Kernel};
    use serde_json::{Map, Value};

    const ROOT: &str = fantastic_kernel::bootstrap::DEFAULT_ROOT_ID;

    fn stand_up(kernel: &Kernel, list: &[Value], parent: &str) {
        for e in list {
            let mut rec: Map<String, Value> = e.as_object().cloned().expect("an entry is a map");
            let kids = rec.remove("agents");
            let id = rec["id"].as_str().expect("an id").to_string();
            let hm = rec.get("handler_module").and_then(Value::as_str).map(str::to_string);
            if let Some(Value::Object(can)) = rec.get_mut("can") {
                if let Some(v) = can.remove(crate::boot::seed::ROOT_PLACEHOLDER) {
                    can.insert(ROOT.to_string(), v);
                }
            }
            fantastic_kernel::test_support::adopt(kernel, fantastic_kernel::Agent::new(
                AgentId::from(id.as_str()),
                hm,
                Some(AgentId::from(parent)),
                rec,
                std::path::PathBuf::new(),
                true,
            ));
            if let Some(Value::Array(k)) = kids {
                stand_up(kernel, &k, &id);
            }
        }
    }

    /// The blueprint's tree on a kernel, with a chat cell `cell_1` under the main canvas.
    fn blueprint_kernel() -> Kernel {
        let kernel = Kernel::new();
        let root = fantastic_kernel::Agent::new(
            AgentId::from(ROOT),
            Some("kernel_state.tools".to_string()),
            None,
            Map::new(),
            std::path::PathBuf::new(),
            true,
        );
        fantastic_kernel::test_support::register(&kernel, std::sync::Arc::clone(&root));
        kernel.set_root(root);
        let doc: Value = serde_yaml::from_str(crate::boot::seed::BLUEPRINT).expect("the blueprint parses");
        stand_up(&kernel, doc["agents"].as_array().expect("agents"), ROOT);
        stand_up(&kernel, &[serde_json::json!({"id": "cell_1", "handler_module": "ai_chat.tools"})], "canvas_root");
        kernel
    }

    fn may(k: &Kernel, caller: &str, verb: &str, target: &str) -> bool {
        k.may_call(&AgentId::from(caller), verb, &AgentId::from(target))
    }

    /// The coding agents' finder: the page leg and the main canvas may `run` on it and
    /// nothing else, and it runs exactly the popup's line (`PROGRAMS_LINE`), no other.
    #[test]
    fn the_programs_finder_runs_the_one_line_the_page_asks() {
        let k = blueprint_kernel();
        for caller in ["canvas_ws", "canvas_root"] {
            assert!(may(&k, caller, "run", "programs"), "{caller}");
            for verb in ["start", "write", "stop"] {
                assert!(!may(&k, caller, verb, "programs"), "{caller}: no {verb}");
            }
        }
        let meta = k.resolve_target("programs").unwrap().record().meta;
        let line = |argv: &[&str]| fantastic_exec_bridge::shlex_join(&argv.iter().map(|a| (*a).to_string()).collect::<Vec<_>>());
        let ours = ["sh", "-c", "exec \"$SHELL\" -l -c \"command -v fantastic claude codex aider opencode\""];
        assert_eq!(fantastic_exec_bridge::command_permitted(&meta, &line(&ours)), None, "the popup's line runs");
        for other in [
            &["sh", "-c", "exec \"$SHELL\" -l -c \"command -v fantastic claude codex aider opencode; rm -rf ~\""][..],
            &["sh", "-c", "id"][..],
            &["sh"][..],
        ] {
            assert!(fantastic_exec_bridge::command_permitted(&meta, &line(other)).is_some(), "{other:?}");
        }
        assert_eq!(meta.get("shell"), Some(&Value::Bool(false)), "no shell line beside it");
    }

    /// The page's leg reads the exec agents the agent list shows (`status`, `watch`: the job
    /// counts and the exec head, #1002), the schedulers (`list`) and the cells of the main
    /// canvas (`status`, `list`), and does not start, write or stop a job on the seeded exec agents;
    /// the coding CLI's leg gets none of it.
    #[test]
    fn the_page_reads_exec_status_and_scheduler_lists_and_follows_their_events() {
        let k = blueprint_kernel();
        for target in ["exec", "programs"] {
            for verb in ["status", "watch"] {
                assert!(may(&k, "canvas_ws", verb, target), "canvas_ws: {verb} on {target}");
            }
            for verb in ["start", "write", "stop"] {
                assert!(!may(&k, "canvas_ws", verb, target), "canvas_ws: no {verb} on {target}");
            }
        }
        assert!(!may(&k, "canvas_ws", "web_call", "exec"), "no web_call on user/exec");
        // a scheduler or an exec agent the canvas holds, by the canvas's line
        stand_up(&k, &[serde_json::json!({"id": "sched_1", "handler_module": "scheduler.tools"}), serde_json::json!({"id": "term_1", "handler_module": "exec_bridge.tools"})], "canvas_root");
        assert!(may(&k, "canvas_ws", "list", "sched_1"));
        assert!(may(&k, "canvas_ws", "status", "term_1"));
        for verb in ["run", "write", "stop", "send"] {
            assert!(!may(&k, "canvas_ws", verb, "term_1"), "no {verb} on a cell");
        }
        eprintln!("START {}", may(&k, "canvas_ws", "start", "term_1"));
        assert!(!may(&k, "mcp", "status", "exec") && !may(&k, "mcp", "list", "canvas_root"), "the coding leg reads none of it");
    }

    /// The coding CLI's leg holds one create line on the main canvas, naming file bridges
    /// and MCP servers and nothing else: no command runner, no chat, no `*` (#917). The
    /// refusal of a command runner through the product's own path is E15.
    #[test]
    fn the_coding_leg_names_two_bundles_and_no_command_runner() {
        let k = blueprint_kernel();
        let can = k.resolve_target("mcp").unwrap().record().meta["can"].clone();
        let line = &can["canvas_root"];
        assert_eq!(line.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()), Some(vec!["create".to_string()]), "{can}");
        let what = line["create"]["what"].as_object().expect("named bundles");
        let mut names: Vec<&str> = what.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["file_bridge.tools", "mcp_client.tools"], "{can}");
        for (bundle, fields) in what {
            assert!(!fields.as_object().unwrap().contains_key("*"), "{bundle} names its fields");
        }
        assert!(!may(&k, "mcp", "run", "exec"), "no command runner by position either");
    }

    /// The main canvas's create line names bundles (#917), never `*`: every bundle the page's
    /// leg or the coding CLI's leg creates on it is named there, and each field those legs
    /// name is a field of that bundle in the canvas's line.
    #[test]
    fn the_main_canvas_creates_only_the_bundles_its_legs_name() {
        let k = blueprint_kernel();
        let line = |id: &str| k.resolve_target(id).unwrap().record().meta["can"]["canvas_root"]["create"]["what"].clone();
        let own = line("canvas_root");
        let own = own.as_object().expect("the main canvas names its bundles");
        assert!(!own.contains_key("*"), "no `*` bundle");
        for leg in ["canvas_ws", "mcp"] {
            for (bundle, fields) in line(leg).as_object().expect("named bundles") {
                let held = own.get(bundle).and_then(Value::as_object).unwrap_or_else(|| panic!("{leg}: {bundle} is not in the main canvas's line"));
                for f in fields.as_object().unwrap().keys() {
                    assert!(held.contains_key(f), "{leg}: {bundle}.{f} is not in the main canvas's line");
                }
            }
        }
    }

    #[test]
    fn the_main_canvas_loads_a_tree_from_home() {
        let k = blueprint_kernel();
        assert!(may(&k, "canvas_root", "load_tree", "home"));
        assert!(!may(&k, "canvas_root", "list", "home"), "only load_tree");
    }

    #[test]
    fn the_main_canvas_holds_only_reflect_on_the_root() {
        let k = blueprint_kernel();
        // the line is the canvas's own, held to hand down to a team instantiated in it
        // (non-elevating). The root is outside `user`'s tree, so `user` (its parent) holds
        // the line as the cap too: the gate lets the reflect through.
        let can = k.resolve_target("canvas_root").unwrap().record().meta["can"].clone();
        assert_eq!(can[ROOT], serde_json::json!({"call": ["reflect"]}), "{can}");
        assert!(may(&k, "canvas_root", "reflect", ROOT), "the line is live: the gate passes the reflect");
        for verb in ["kernel_stop", "create_agent", "update_agent", "delete_agent", "list", "send"] {
            assert!(!may(&k, "canvas_root", verb, ROOT), "no {verb}");
        }
    }

    #[test]
    fn the_main_canvas_reaches_the_project_files_for_its_file_views() {
        let k = blueprint_kernel();
        for verb in ["list", "read", "watch_path", "unwatch_path", "watch"] {
            assert!(may(&k, "canvas_root", verb, "files"), "{verb}");
        }
        for verb in ["read_stream", "write", "edit", "undo", "delete"] {
            assert!(!may(&k, "canvas_root", verb, "files"), "no {verb}");
        }
    }

    #[test]
    fn the_main_canvas_hands_its_chats_the_persons_questions_and_only_the_page_answers() {
        let k = blueprint_kernel();
        for verb in ["inquiry", "inquiries"] {
            assert!(may(&k, "canvas_root", verb, "user"), "{verb}");
        }
        for verb in ["answer_inquiry", "send"] {
            assert!(!may(&k, "canvas_root", verb, "user"), "no {verb}");
        }
        // the person answers through the page's leg (#918), nothing else on `user`
        assert!(may(&k, "canvas_ws", "answer_inquiry", "user"));
        for verb in ["inquiry", "inquiries", "web_call", "reflect"] {
            assert!(!may(&k, "canvas_ws", verb, "user"), "no {verb}");
        }
    }

    #[test]
    fn the_pages_leg_calls_web_call_and_reflect_on_the_canvas_root_subtree() {
        let k = blueprint_kernel();
        for target in ["canvas_root", "canvas_garage", "cell_1"] {
            for verb in ["web_call", "reflect", "watch"] {
                assert!(may(&k, "canvas_ws", verb, target), "{verb} on {target}");
            }
        }
        // the canvas itself: its calls only
        assert!(!may(&k, "canvas_ws", "send", "canvas_root"), "nothing else on the canvas");
        // the sidebar and its lists, beside the canvas: drawn by their own renderers (#904)
        for target in ["sidebar", "kernels", "agents"] {
            for verb in ["web_call", "reflect", "watch"] {
                assert!(may(&k, "canvas_ws", verb, target), "{verb} on {target}");
            }
            assert!(!may(&k, "canvas_ws", "send", target), "nothing else on {target}");
            assert!(!may(&k, "canvas_ws", "delete_agent", target), "no CRUD on {target}");
        }
        // nothing outside the canvases
        for target in ["user", "page_credentials", "cli_credentials", "memory", "exec", "home", "files", ROOT] {
            assert!(!may(&k, "canvas_ws", "send", target), "send on {target}");
            assert!(!may(&k, "canvas_ws", "web_call", target), "web_call on {target}");
            assert!(!may(&k, "canvas_ws", "reflect", target), "reflect on {target}");
            // `exec` is read and followed for its job count (#1002)
            assert_eq!(may(&k, "canvas_ws", "watch", target), target == "exec", "watch on {target}");
        }
    }
}
