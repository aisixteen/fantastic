//! THE CANVAS'S AGENTS — the blueprint's records (grant model v9, `initial-tree.md`):
//!
//! ```text
//! user
//! ├── files
//! │   └── static_files    file_bridge view   THE files every view's cells load:
//! │                                          GET /static_files/file/<path>
//! ├── web                 web.tools          the HTTP host, loopback, `port` picked once
//! │   ├── canvas_ws       web_ws.tools       the page's leg: any verb (`*`) on canvas_root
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
//! order, background) in the memory store (`fantastic-canvas`, `state.rs`). The page opens ONE
//! canvas: `/canvas_page/file/index.html?canvas=<id>`, and its socket
//! (`/<canvas id>/ws`) runs as the page's leg, `canvas_ws`.
//!
//! THE PAGE'S LEG HOLDS ONE LINE: any verb (`*`) on the `canvas_root` subtree (no canvas
//! isolation: any page may call any verb of any agent in any canvas, the user's
//! responsibility). `web`, its parent, holds the same reach (its cap). No code
//! writes a line: the blueprint seeds them, and a canvas `new_canvas` makes (`fantastic_canvas::tree`) holds no
//! line: whoever makes it writes the lines it should hold.
//!
//! `port`: the first boot picks a free port, or takes `--port N`, and records it on
//! `web`; later runs read it from the record, and a different `--port` overwrites it
//! (only when no kernel runs here — a running one refuses every argument, `run.rs`).
//!
//! `web` is the core listener: it listens in every mode (`kern::host::boot`); `fantastic
//! canvas` only checks the canvas's agents are here and names its URL.

use serde_json::{json, Map, Value};

#[cfg(test)]
use fantastic_host::cps::Done;
#[cfg(test)]
use fantastic_host::Host;

#[cfg(test)]
fn meta(h: &Host, id: &str) -> Map<String, Value> {
    record_of(&h.kernel, id)
}

fn record_of(k: &fantastic_kernel::Kernel, id: &str) -> Map<String, Value> {
    k.resolve_target(id)
        .map(|a| a.record().meta.clone())
        .unwrap_or_default()
}

#[cfg(test)]
async fn create(h: &Host, spec: Value, done: Done<Result<(), String>>) {
    let id = spec["id"].as_str().unwrap_or("?").to_string();
    h.operator_then(
        "kernel",
        fantastic_kernel::verbs::call("create_agent", spec),
        move |out| async move {
            done(
                fantastic_kernel::refusal::error_text(&out.result)
                    .map_or(Ok(()), |e| Err(format!("could not create `{id}`: {e}"))),
            )
            .await;
        },
    )
    .await;
}
/// The page of canvas `canvas` at `authority`, served by the canvas page `page`: one canvas
/// per tab, by `?canvas` (the page has no default: the URL names it).
#[must_use]
pub fn page_url(authority: &str, page: &str, canvas: &str) -> String {
    format!("http://{authority}/{page}/file/index.html?canvas={canvas}")
}

/// What `ensure` serves: the canvas's page, on its port.
#[derive(Debug, Clone)]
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
/// what `web` holds (`kern::host::boot` set them before the listener booted), and return the
/// page's URL: the main canvas. Creates no agent and writes no line: they are the
/// blueprint's records. Read once the `web` boot SETTLED (`kern::host::boot_all`'s
/// `served`, #920): by then the record holds the port the listener bound; nothing waits here.
pub fn ensure(
    k: &fantastic_kernel::Kernel,
    port: Option<u16>,
    bind: Option<&str>,
) -> Result<Urls, String> {
    use fantastic_host::{ids, root_id};
    // the canvas's agents, each the one the root names (#1125)
    let mut named = Vec::new();
    for field in [
        ids::WEB,
        ids::CANVAS_PAGE,
        ids::CANVAS_WS,
        ids::CANVAS,
        ids::STATIC_FILES,
    ] {
        named.push(root_id(k, field)?);
    }
    let web = record_of(k, &named[0]);
    let recorded = web
        .get("port")
        .and_then(Value::as_u64)
        .filter(|p| *p > 0)
        .map(|p| p as u16);
    // the address the `web` listens on (its `bind`, else its `host`)
    let bound = fantastic_web::listen_host(&web);
    if let Some(b) = bind {
        if bound != b {
            return Err(format!("--host {b}: the `web` leg still binds {bound}"));
        }
    }
    let port = match (recorded, port) {
        // Repeating the recorded port changes nothing, so it is not a conflict.
        (Some(r), Some(p)) if r == p => p,
        // `kern::host::boot` already set a new --port on the record before the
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
    for id in &named {
        if !k.exists(id) {
            return Err(format!(
                "the canvas's `{id}` is not in the tree (the blueprint seeds it)"
            ));
        }
    }
    Ok(Urls {
        canvas: page_url(&canvas_authority(&bound, port), &named[1], &named[3]),
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_url_opens_one_canvas_by_its_query() {
        assert_eq!(
            page_url("127.0.0.1:8123", "canvas_page", "canvas_root"),
            "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_root"
        );
        assert_eq!(
            page_url("localhost:8088", "canvas_page", "canvas_garage"),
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
            canvas: page_url("127.0.0.1:8123", "canvas_page", "canvas_root"),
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
/// that calls it, holding no line until its maker writes one, a taken name is refused anywhere, deleting a
/// canvas deletes the canvases it spawned, and the listing reaches nested canvases.
#[cfg(test)]
pub(crate) mod canvas_tree_tests {
    use super::*;
    use fantastic_canvas::tree::canvases;
    use fantastic_host::ClientCfg;
    use fantastic_kernel::{Agent, AgentId as KernelId, Kernel};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    // the ids the harness root names (#1125), as the blueprint seeds them
    const PERSON: &str = "user";
    const MAIN: &str = "canvas_root";
    const WEB: &str = "web";
    const PAGE: &str = "canvas_page";

    /// The root's id fields the canvas tree reads, as the blueprint seeds them.
    fn root_ids() -> Map<String, Value> {
        use fantastic_host::ids;
        Map::from_iter([
            (ids::PERSON.to_string(), json!(PERSON)),
            (ids::CANVAS.to_string(), json!(MAIN)),
            (ids::WEB.to_string(), json!(WEB)),
            (ids::CANVAS_PAGE.to_string(), json!(PAGE)),
            (ids::CANVAS_WS.to_string(), json!("canvas_ws")),
            (ids::STATIC_FILES.to_string(), json!("static_files")),
        ])
    }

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
            fantastic_canvas::HANDLER_MODULE,
            fantastic_canvas::CanvasBundle,
        );
        // the agents the canvas world creates (`create_agent` refuses a handler that is not installed)
        kernel
            .bundles
            .register(fantastic_user::HANDLER_MODULE, fantastic_user::UserBundle);
        kernel.bundles.register(
            fantastic_canvas_page::HANDLER_MODULE,
            fantastic_canvas_page::CanvasPageBundle,
        );
        let kernel = Arc::new(kernel);
        let root = Agent::new(
            KernelId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            root_ids(),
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
            json!({"parent_id": "kernel", "id": PERSON, "handler_module": "user.tools"}),
            json!({"parent_id": "kernel", "id": PAGE, "handler_module": "canvas_page.tools"}),
        ] {
            fantastic_host::cps::run(|d| create(&h, spec, d))
                .await
                .unwrap();
        }
        let main = json!({"parent_id": PERSON, "id": MAIN,
            "handler_module": fantastic_canvas::HANDLER_MODULE, "main": true, "can": blueprint_lines()});
        fantastic_host::cps::run(|d| create(&h, main, d))
            .await
            .unwrap();
        h
    }

    /// The main canvas's lines, as the blueprint seeds them.
    fn blueprint_lines() -> Value {
        json!({
            MAIN: {"create": {"who": ["*"], "what": "*"}},
            "memory": {"call": ["append", "read", "copy", "put_bytes", "get_bytes"]},
        })
    }

    async fn new_canvas(h: &Host, parent: &str, name: &str, done: Done<Result<String, String>>) {
        fantastic_canvas::tree::new_canvas(
            h,
            &fantastic_setup::ai::By::Operator,
            parent,
            name,
            done,
        )
        .await;
    }

    fn parent_of(h: &Host, id: &str) -> Option<String> {
        h.kernel
            .resolve_target(KernelId::from(id).as_str())
            .and_then(|a| a.record().parent_id.clone())
    }

    #[tokio::test]
    async fn a_canvas_makes_its_new_canvas_as_its_child_holding_no_line() {
        let dir = scratch("nested");
        let h = canvas_world(&dir).await;
        let node = fantastic_host::cps::run(|d| new_canvas(&h, MAIN, "research", d))
            .await
            .unwrap();
        assert_eq!(node, "canvas_research");
        assert_eq!(
            parent_of(&h, &node).as_deref(),
            Some(MAIN),
            "a CHILD of the calling canvas"
        );
        let rec = h.kernel.resolve_target(node.as_str()).unwrap().record();
        assert_eq!(
            rec.handler_module.as_deref(),
            Some(fantastic_canvas::HANDLER_MODULE)
        );
        // no line of its parent is copied: grants are explicit
        assert!(
            rec.meta.get("can").is_none_or(|c| c == &json!({})),
            "{:?}",
            rec.meta.get("can")
        );
        // a canvas made by that child nests one level deeper
        let deeper = fantastic_host::cps::run(|d| new_canvas(&h, &node, "deeper", d))
            .await
            .unwrap();
        assert_eq!(parent_of(&h, &deeper).as_deref(), Some("canvas_research"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new canvas names what its parent names for its chats: store, system block, person.
    #[tokio::test]
    async fn a_new_canvas_names_its_parents_chat_store_block_and_person() {
        let dir = scratch("fields");
        let h = canvas_world(&dir).await;
        let fields = json!({"memory_store_id": "memory", "file_bridge_id": "prompt_file", "system_prompt_file": "prompt.md", "person_id": PERSON});
        let mut p = fields.as_object().unwrap().clone();
        p.insert("type".into(), json!("update_agent"));
        p.insert("id".into(), json!(MAIN));
        let r = fantastic_host::cps::op(&h, "kernel", Value::Object(p)).await;
        assert!(r.result.get("error").is_none(), "{:?}", r.result);
        let node = fantastic_host::cps::run(|d| new_canvas(&h, MAIN, "named", d))
            .await
            .unwrap();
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
        fantastic_host::cps::run(|d| new_canvas(&h, MAIN, "research", d))
            .await
            .unwrap();
        // the same name under the same canvas
        let err = fantastic_host::cps::run(|d| new_canvas(&h, MAIN, "research", d))
            .await
            .unwrap_err();
        assert!(
            err.contains("canvas_research") && err.contains("already exists"),
            "{err}"
        );
        // a name the main canvas already holds, asked from a nested canvas
        let err = fantastic_host::cps::run(|d| new_canvas(&h, "canvas_research", "root", d))
            .await
            .unwrap_err();
        assert!(
            err.contains("canvas_root") && err.contains("already exists"),
            "{err}"
        );
        // sorted
        assert_eq!(
            canvases(&h),
            vec!["canvas_research".to_string(), MAIN.to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `web` record as a recorded run left it: its port, and its `bind` (or `host`) when `--host` named one.
    /// Kernel-state handled, so the tree boots no listener here.
    async fn recorded_web(h: &Host, extra: Value) {
        let mut spec = json!({"parent_id": "kernel", "id": WEB, "handler_module": fantastic_core::HANDLER_MODULE, "port": 8088});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            spec[k] = v;
        }
        fantastic_host::cps::run(|d| create(h, spec, d))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_recorded_web_refuses_a_bind_it_does_not_hold() {
        let dir = scratch("bind-refused");
        let h = harness(&dir);
        recorded_web(&h, json!({"bind": "0.0.0.0"})).await;
        // another bind than the record's: refused before anything is created or booted
        let Err(err) = ensure(&h.kernel, None, Some("127.0.0.1")) else {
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
        let Err(err) = ensure(&h2.kernel, None, Some("0.0.0.0")) else {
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
        let Err(err) = ensure(&h3.kernel, None, Some("127.0.0.1")) else {
            panic!("refused")
        };
        assert!(err.contains("still binds 0.0.0.0"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&plain);
        let _ = std::fs::remove_dir_all(&legacy);
    }

    /// #920: `ensure` waits for nothing; it reads the port the record holds when it runs,
    /// which is at the `web` boot's settle. A record still asking for port `0` (its
    /// listener has not recorded the bound port) names no URL; once the port is recorded,
    /// the port check passes.
    #[tokio::test]
    async fn ensure_reads_the_port_the_record_holds_and_none_while_it_asks_for_zero() {
        let dir = scratch("port-zero");
        let h = harness(&dir);
        recorded_web(&h, json!({"port": 0})).await;
        let Err(err) = ensure(&h.kernel, None, None) else {
            panic!("no port yet")
        };
        assert!(err.contains("has no port"), "{err}");
        let mut m = Map::new();
        m.insert("port".into(), json!(8123));
        fantastic_kernel::test_support::update(&h.kernel, &KernelId::from(WEB), m);
        let Err(err) = ensure(&h.kernel, None, None) else {
            panic!("the harness seeds no canvas page")
        };
        assert!(!err.contains("port"), "the recorded port passes: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1125: `ensure` reads the canvas's agents from the root's id fields: a root naming
    /// other ids is followed (the URL names its page and its canvas), and an agent it names
    /// that is not in the tree is refused by its id.
    #[tokio::test]
    async fn ensure_follows_the_ids_the_root_names() {
        use fantastic_host::ids;
        let dir = scratch("root-ids");
        let h = harness(&dir);
        let named = [
            (ids::WEB, "front"),
            (ids::CANVAS_PAGE, "page2"),
            (ids::CANVAS_WS, "ws2"),
            (ids::CANVAS, "canvas_two"),
            (ids::STATIC_FILES, "statics2"),
        ];
        fantastic_kernel::test_support::update(
            &h.kernel,
            &KernelId::from("kernel"),
            Map::from_iter(named.iter().map(|(f, id)| (f.to_string(), json!(id)))),
        );
        fantastic_host::cps::run(|d| create(&h, json!({"parent_id": "kernel", "id": "front", "handler_module": fantastic_core::HANDLER_MODULE, "port": 8123}), d)).await.unwrap();
        for id in ["page2", "ws2", "canvas_two"] {
            fantastic_host::cps::run(|d| create(&h, json!({"parent_id": "kernel", "id": id, "handler_module": fantastic_core::HANDLER_MODULE}), d)).await.unwrap();
        }
        let Err(err) = ensure(&h.kernel, None, None) else {
            panic!("`statics2` is not in the tree")
        };
        assert!(err.contains("`statics2`"), "{err}");
        fantastic_host::cps::run(|d| create(&h, json!({"parent_id": "kernel", "id": "statics2", "handler_module": fantastic_core::HANDLER_MODULE}), d)).await.unwrap();
        let urls = ensure(&h.kernel, None, None).unwrap();
        assert_eq!(
            urls.canvas,
            "http://127.0.0.1:8123/page2/file/index.html?canvas=canvas_two"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn only_a_canvas_spawns_a_canvas_and_a_name_is_required() {
        let dir = scratch("refuse");
        let h = canvas_world(&dir).await;
        let err = fantastic_host::cps::run(|d| new_canvas(&h, PAGE, "x", d))
            .await
            .unwrap_err();
        assert!(err.contains("is not a canvas"), "{err}");
        assert!(!h.kernel.exists(KernelId::from("canvas_x").as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn deleting_a_canvas_deletes_the_canvases_it_spawned() {
        let dir = scratch("cascade");
        let h = canvas_world(&dir).await;
        let node = fantastic_host::cps::run(|d| new_canvas(&h, MAIN, "research", d))
            .await
            .unwrap();
        let deeper = fantastic_host::cps::run(|d| new_canvas(&h, &node, "deeper", d))
            .await
            .unwrap();
        let out =
            fantastic_host::cps::op(&h, "kernel", json!({"type": "delete_agent", "id": node}))
                .await;
        assert!(out.result.get("error").is_none(), "{:?}", out.result);
        for gone in [&node, &deeper] {
            assert!(
                !h.kernel.exists(KernelId::from(gone.as_str()).as_str()),
                "{gone} is gone"
            );
        }
        assert!(
            h.kernel.exists(KernelId::from(MAIN).as_str()),
            "the main canvas stays"
        );
        assert_eq!(canvases(&h), vec![MAIN.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_listing_reaches_the_main_canvas_and_every_nested_one() {
        let dir = scratch("listing");
        let h = canvas_world(&dir).await;
        let nested = fantastic_host::cps::run(|d| new_canvas(&h, MAIN, "research", d))
            .await
            .unwrap();
        let nested_deeper = fantastic_host::cps::run(|d| new_canvas(&h, &nested, "deeper", d))
            .await
            .unwrap();
        let mut expect = vec![MAIN.to_string(), nested, nested_deeper];
        expect.sort();
        assert_eq!(canvases(&h), expect);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_canvas_that_is_not_under_user_is_not_listed() {
        let dir = scratch("unlisted");
        let h = canvas_world(&dir).await;
        // a canvas.tools node under the root, not under `user` or any canvas
        fantastic_host::cps::run(|d| create(&h, json!({"parent_id": "kernel", "id": "stray", "handler_module": fantastic_canvas::HANDLER_MODULE}), d)).await.unwrap();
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
            let hm = rec
                .get("handler_module")
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Some(Value::Object(can)) = rec.get_mut("can") {
                if let Some(v) = can.remove(crate::boot::seed::ROOT_PLACEHOLDER) {
                    can.insert(ROOT.to_string(), v);
                }
            }
            fantastic_kernel::test_support::adopt(
                kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id.as_str()),
                    hm,
                    Some(AgentId::from(parent)),
                    rec,
                    std::path::PathBuf::new(),
                    true,
                ),
            );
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
        let doc: Value =
            serde_yaml::from_str(crate::boot::seed::BLUEPRINT).expect("the blueprint parses");
        stand_up(&kernel, doc["agents"].as_array().expect("agents"), ROOT);
        stand_up(
            &kernel,
            &[serde_json::json!({"id": "cell_1", "handler_module": "ai_chat.tools"})],
            "canvas_root",
        );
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
        let line = |argv: &[&str]| {
            fantastic_exec_bridge::shlex_join(
                &argv.iter().map(|a| (*a).to_string()).collect::<Vec<_>>(),
            )
        };
        let ours = [
            "sh",
            "-c",
            "exec \"$SHELL\" -l -c \"command -v fantastic claude codex aider opencode\"",
        ];
        assert_eq!(
            fantastic_exec_bridge::command_permitted(&meta, &line(&ours)),
            None,
            "the popup's line runs"
        );
        for other in [
            &["sh", "-c", "exec \"$SHELL\" -l -c \"command -v fantastic claude codex aider opencode; rm -rf ~\""][..],
            &["sh", "-c", "id"][..],
            &["sh"][..],
        ] {
            assert!(fantastic_exec_bridge::command_permitted(&meta, &line(other)).is_some(), "{other:?}");
        }
        assert_eq!(
            meta.get("shell"),
            Some(&Value::Bool(false)),
            "no shell line beside it"
        );
    }

    /// The page's leg reads the exec agents the agent list shows (`status`, `watch`: the job
    /// counts and the exec head, #1002), the schedulers (`list`) and the cells of the main
    /// canvas (`status`, `list`) and no other verb on `exec`; the coding CLI's leg gets none of it.
    #[test]
    fn the_page_reads_exec_status_and_scheduler_lists_and_follows_their_events() {
        let k = blueprint_kernel();
        for target in ["exec", "programs"] {
            for verb in ["status", "watch"] {
                assert!(
                    may(&k, "canvas_ws", verb, target),
                    "canvas_ws: {verb} on {target}"
                );
            }
            for verb in ["start", "write", "stop"] {
                assert!(
                    !may(&k, "canvas_ws", verb, target),
                    "canvas_ws: no {verb} on {target}"
                );
            }
        }
        assert!(!may(&k, "canvas_ws", "run", "exec"), "no run on user/exec");
        // a scheduler or an exec agent the canvas holds, by the canvas's line
        stand_up(
            &k,
            &[
                serde_json::json!({"id": "sched_1", "handler_module": "scheduler.tools"}),
                serde_json::json!({"id": "term_1", "handler_module": "exec_bridge.tools"}),
            ],
            "canvas_root",
        );
        assert!(may(&k, "canvas_ws", "list", "sched_1"));
        assert!(may(&k, "canvas_ws", "status", "term_1"));
        assert!(
            !may(&k, "mcp", "status", "exec") && !may(&k, "mcp", "list", "canvas_root"),
            "the coding leg reads none of it"
        );
    }

    /// The coding CLI's leg holds one create line on the main canvas, naming file bridges
    /// and MCP servers and nothing else: no command runner, no chat, no `*` (#917). The
    /// refusal of a command runner through the product's own path is E15.
    #[test]
    fn the_coding_leg_names_two_bundles_and_no_command_runner() {
        let k = blueprint_kernel();
        let can = k.resolve_target("mcp").unwrap().record().meta["can"].clone();
        let line = &can["canvas_root"];
        assert_eq!(
            line.as_object()
                .map(|m| m.keys().cloned().collect::<Vec<_>>()),
            Some(vec!["create".to_string()]),
            "{can}"
        );
        let what = line["create"]["what"].as_object().expect("named bundles");
        let mut names: Vec<&str> = what.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["file_bridge.tools", "mcp_client.tools"], "{can}");
        for (bundle, fields) in what {
            assert!(
                !fields.as_object().unwrap().contains_key("*"),
                "{bundle} names its fields"
            );
        }
        assert!(
            !may(&k, "mcp", "run", "exec"),
            "no command runner by position either"
        );
    }

    /// The coding CLI's leg asks the kernel to make a command runner on the main canvas
    /// with `allowed: [".*"]`: its create line names no such bundle, so nothing is made
    /// (#917). A file bridge, which the line names, is made.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_coding_leg_cannot_create_a_command_runner_with_any_allowed() {
        use fantastic_kernel::outcome::Item;
        let mut k = Kernel::new();
        k.bundles.register(
            fantastic_exec_bridge::HANDLER_MODULE,
            fantastic_exec_bridge::ExecBridgeBundle,
        );
        k.bundles.register(
            fantastic_file::HANDLER_MODULE,
            fantastic_file::FileBundle::default(),
        );
        let k = std::sync::Arc::new(k);
        let root = fantastic_kernel::Agent::new(
            AgentId::from(ROOT),
            Some("kernel_state.tools".to_string()),
            None,
            Map::new(),
            std::path::PathBuf::new(),
            true,
        );
        fantastic_kernel::test_support::register(&k, std::sync::Arc::clone(&root));
        k.set_root(root);
        let doc: Value =
            serde_yaml::from_str(crate::boot::seed::BLUEPRINT).expect("the blueprint parses");
        stand_up(&k, doc["agents"].as_array().expect("agents"), ROOT);
        let ask = |bundle: &str, id: &str, extra: Value| {
            let mut spec = serde_json::json!({"type": "create_agent", "parent_id": "canvas_root", "id": id, "handler_module": bundle});
            for (f, v) in extra.as_object().cloned().unwrap_or_default() {
                spec[f] = v;
            }
            let k = std::sync::Arc::clone(&k);
            async move {
                let item = Item::new(AgentId::from(ROOT), spec);
                fantastic_kernel::test_support::as_agent(
                    "mcp",
                    fantastic_kernel::test_support::settled(&k, vec![item]),
                )
                .await
                .remove(0)
                .result
            }
        };
        let r = ask(
            "exec_bridge.tools",
            "runner",
            serde_json::json!({"allowed": [".*"]}),
        )
        .await;
        assert!(r.get("error").is_some() && !k.exists("runner"), "{r}");
        let r = ask("exec_bridge.tools", "runner2", serde_json::json!({})).await;
        assert!(r.get("error").is_some() && !k.exists("runner2"), "{r}");
        let r = ask(
            "file_bridge.tools",
            "bridge",
            serde_json::json!({"root": "."}),
        )
        .await;
        assert_eq!(r.get("error"), None, "a bundle its line names is made: {r}");
        assert!(k.exists("bridge"));
    }

    /// The main canvas's create line names bundles (#917), never `*`: every bundle the page's
    /// leg or the coding CLI's leg creates on it is named there, and each field those legs
    /// name is a field of that bundle in the canvas's line.
    #[test]
    fn the_main_canvas_creates_only_the_bundles_its_legs_name() {
        let k = blueprint_kernel();
        let line = |id: &str| {
            k.resolve_target(id).unwrap().record().meta["can"]["canvas_root"]["create"]["what"]
                .clone()
        };
        let own = line("canvas_root");
        let own = own.as_object().expect("the main canvas names its bundles");
        assert!(!own.contains_key("*"), "no `*` bundle");
        for leg in ["canvas_ws", "mcp"] {
            for (bundle, fields) in line(leg).as_object().expect("named bundles") {
                let held = own
                    .get(bundle)
                    .and_then(Value::as_object)
                    .unwrap_or_else(|| panic!("{leg}: {bundle} is not in the main canvas's line"));
                for f in fields.as_object().unwrap().keys() {
                    assert!(
                        held.contains_key(f),
                        "{leg}: {bundle}.{f} is not in the main canvas's line"
                    );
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
        assert!(
            may(&k, "canvas_root", "reflect", ROOT),
            "the line is live: the gate passes the reflect"
        );
        for verb in [
            "kernel_stop",
            "create_agent",
            "update_agent",
            "delete_agent",
            "list",
            "send",
        ] {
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
        for verb in ["inquiry", "inquiries", "reflect"] {
            assert!(!may(&k, "canvas_ws", verb, "user"), "no {verb}");
        }
    }

    #[test]
    fn the_pages_leg_calls_any_verb_on_the_canvas_root_subtree_and_the_sidebar() {
        let k = blueprint_kernel();
        // a listed verb is callable on every agent under the line's target: `*` lists them all
        for target in [
            "canvas_root",
            "canvas_garage",
            "cell_1",
            "sidebar",
            "kernels",
            "agents",
        ] {
            for verb in ["state", "move", "start", "tree", "boot", "reflect", "watch"] {
                assert!(may(&k, "canvas_ws", verb, target), "{verb} on {target}");
            }
        }
        // nothing outside the canvases and the sidebar
        for target in [
            "user",
            "page_credentials",
            "cli_credentials",
            "memory",
            "exec",
            "home",
            "files",
            ROOT,
        ] {
            assert!(!may(&k, "canvas_ws", "send", target), "send on {target}");
            assert!(!may(&k, "canvas_ws", "state", target), "state on {target}");
            assert!(
                !may(&k, "canvas_ws", "reflect", target),
                "reflect on {target}"
            );
            // `exec` is read and followed for its job count (#1002)
            assert_eq!(
                may(&k, "canvas_ws", "watch", target),
                target == "exec",
                "watch on {target}"
            );
        }
    }
}
