//! THE CANVAS'S AGENTS — the blueprint's records (grant model v9, `initial-tree.md`):
//!
//! ```text
//! <root>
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
//! responsibility). `web`, its parent, holds the same reach (its cap). The blueprint
//! seeds the lines. A canvas `new_canvas` makes (`fantastic_canvas::tree`) holds one: the
//! line follows `web_id`, `reflect` on the web host it names (its URL); whoever makes it
//! writes the rest.
//!
//! `port`: the first boot picks a free port, or takes `--port N`, and records it on
//! `web`; later runs read it from the record, and a different `--port` overwrites it
//! (only when no kernel runs here — a running one refuses every argument, `run.rs`).
//!
//! `web` is the core listener: it listens in every mode (`kern::host::boot`); `fantastic
//! canvas` only checks the canvas's agents are here and names its URL.

use serde_json::{json, Map, Value};

use fantastic_host::cps::Done;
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
/// What `ensure` serves: the canvas's page.
#[derive(Debug, Clone)]
pub struct Urls {
    pub canvas: String,
}

/// The canvas's URL, from the canvas itself (#1271): the canvas ([`fantastic_host::find::canvas`])
/// names the web host that serves it (`web_id`); check the `--port`/`--host` asked for are what
/// that host holds (`kern::host::boot` set them before the listener booted) and that it holds a
/// canvas page, then ask the canvas: its `reflect` carries the URL it got from that host
/// (`fantastic_canvas::link::url`). Creates no agent and writes no line: they are the
/// blueprint's records. Run once the web boot SETTLED (`kern::host::boot_all`'s `served`,
/// #920): by then the record holds the port the listener bound. Nothing waits: `done` runs
/// once, from the canvas's settle, or at once with why there is no URL.
pub async fn ensure(
    h: &Host,
    port: Option<u16>,
    bind: Option<&str>,
    done: Done<Result<Urls, String>>,
) {
    match checked(&h.kernel, port, bind) {
        Ok(canvas) => {
            let asked = canvas.clone();
            h.operator_then(&asked, json!({"type": "reflect"}), move |out| async move {
                done(match Host::read(out) {
                    Ok(r) => r
                        .get("url")
                        .and_then(Value::as_str)
                        .map(|u| Urls {
                            canvas: u.to_string(),
                        })
                        .ok_or_else(|| {
                            crate::text("web.no_url", &[("canvas", &canvas.to_string())])
                        }),
                    Err(e) => Err(crate::text(
                        "web.canvas",
                        &[("canvas", &canvas.to_string()), ("why", &e.to_string())],
                    )),
                })
                .await;
            })
            .await;
        }
        Err(e) => done(Err(e)).await,
    }
}

/// [`ensure`]'s checks: the canvas, the web host it names holding the `--port`/`--host` asked
/// for, and a canvas page under that host. The canvas's id, or why it has no URL.
fn checked(
    k: &fantastic_kernel::Kernel,
    port: Option<u16>,
    bind: Option<&str>,
) -> Result<String, String> {
    let canvas = fantastic_host::find::canvas(k)?;
    let web_id = fantastic_canvas::link::web_of(k, &canvas)?;
    let web = record_of(k, &web_id);
    let recorded = web
        .get("port")
        .and_then(Value::as_u64)
        .filter(|p| *p > 0)
        .map(|p| p as u16);
    // the address the `web` listens on (its `bind`, else its `host`)
    let bound = fantastic_web::listen_host(&web);
    if let Some(b) = bind {
        if bound != b {
            return Err(crate::text(
                "web.host_kept",
                &[("b", &b.to_string()), ("bound", &bound.to_string())],
            ));
        }
    }
    match (recorded, port) {
        // Repeating the recorded port changes nothing, so it is not a conflict.
        (Some(r), Some(p)) if r == p => {}
        // `kern::host::boot` already set a new --port on the record before the
        // listener booted; a mismatch here means that write was refused.
        (r, Some(p)) => {
            return Err(crate::text(
                "web.port_kept",
                &[
                    ("p", &p.to_string()),
                    (
                        "port",
                        &r.map_or_else(|| "?".to_string(), |r| r.to_string()),
                    ),
                ],
            ))
        }
        (Some(_), None) => {}
        (None, None) => return Err(crate::text("web.no_port", &[])),
    }
    fantastic_canvas::link::served_by(k, &canvas)?;
    Ok(canvas)
}

/// The canvas tree on a real kernel: `new_canvas` nests a child canvas under the canvas
/// that calls it, holding no line but `reflect` on the web host it names until its maker writes one, a taken name is refused anywhere, deleting a
/// canvas deletes the canvases it spawned, and the listing reaches nested canvases.
#[cfg(test)]
pub(crate) mod canvas_tree_tests {
    use super::*;
    use fantastic_canvas::tree::canvases;
    use fantastic_host::ClientCfg;
    use fantastic_kernel::{Agent, AgentId as KernelId, Kernel};
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    // the blueprint's ids (host code finds each by its bundle, #920)
    const MAIN: &str = "canvas_root";
    const WEB: &str = "web";
    const PAGE: &str = "canvas_page";

    /// Put a record of bundle `hm` in the tree under `parent`, unbooted (no listener runs).
    fn put(h: &Host, id: &str, hm: &str, parent: &str, meta: Value) {
        fantastic_kernel::test_support::register(
            &h.kernel,
            Agent::new(
                KernelId::from(id),
                Some(hm.to_string()),
                Some(KernelId::from(parent)),
                meta.as_object().cloned().unwrap_or_default(),
                std::path::PathBuf::new(),
                false,
            ),
        );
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
        kernel.bundles.register(
            fantastic_canvas_page::HANDLER_MODULE,
            fantastic_canvas_page::CanvasPageBundle,
        );
        // the web host a canvas asks for its URL (`ensure`)
        kernel
            .bundles
            .register(fantastic_web::HANDLER_MODULE, fantastic_web::WebBundle);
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

    /// The main canvas as the blueprint seeds it, under the root.
    async fn canvas_world(dir: &Path) -> Host {
        let h = harness(dir);
        let page =
            json!({"parent_id": "kernel", "id": PAGE, "handler_module": "canvas_page.tools"});
        fantastic_host::cps::run(|d| create(&h, page, d))
            .await
            .unwrap();
        let main = json!({"parent_id": "kernel", "id": MAIN,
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
        fantastic_canvas::tree::new_canvas(h, &fantastic_canvas::By::Operator, parent, name, done)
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

    /// A new canvas names the memory store its parent names (its kept dialogs and document);
    /// and the web host that serves its parent serves it (`web_id`, #1271).
    #[tokio::test]
    async fn a_new_canvas_names_its_parents_memory_store_and_web_host() {
        let dir = scratch("fields");
        let h = canvas_world(&dir).await;
        let fields = json!({"memory_store_id": "memory", "web_id": WEB});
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

    /// A `web` record as a recorded run left it: its port, and its `bind` (or `host`) when `--host` named one;
    /// and the main canvas naming it (`web_id`). Put in the tree unbooted, so no listener runs here.
    async fn recorded_web(h: &Host, extra: Value) {
        let mut spec = json!({"port": 8088});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            spec[k] = v;
        }
        put(h, WEB, fantastic_web::HANDLER_MODULE, "kernel", spec);
        put(
            h,
            MAIN,
            fantastic_canvas::HANDLER_MODULE,
            "kernel",
            json!({"main": true, "web_id": WEB}),
        );
    }

    /// [`ensure`] run as a flow, its answer handed to the test.
    async fn ensured(h: &Host, port: Option<u16>, bind: Option<&str>) -> Result<Urls, String> {
        fantastic_host::cps::run(|d| ensure(h, port, bind, d)).await
    }

    #[tokio::test]
    async fn a_recorded_web_refuses_a_bind_it_does_not_hold() {
        let dir = scratch("bind-refused");
        let h = harness(&dir);
        recorded_web(&h, json!({"bind": "0.0.0.0"})).await;
        // another bind than the record's: refused before anything is created or booted
        let Err(err) = ensured(&h, None, Some("127.0.0.1")).await else {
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
        let Err(err) = ensured(&h2, None, Some("0.0.0.0")).await else {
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
        let Err(err) = ensured(&h3, None, Some("127.0.0.1")).await else {
            panic!("refused")
        };
        assert!(err.contains("still binds 0.0.0.0"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&plain);
        let _ = std::fs::remove_dir_all(&legacy);
    }

    /// A `--port` the web host's record did not take names no URL, whether the record holds
    /// another port or none; the recorded one passes.
    #[tokio::test]
    async fn a_recorded_web_refuses_a_port_it_does_not_hold() {
        for (tag, recorded, holds) in [
            ("other", json!({}), "still serves port 8088"),
            ("none", json!({"port": 0}), "still serves port ?"),
        ] {
            let dir = scratch(&format!("port-{tag}"));
            let h = harness(&dir);
            recorded_web(&h, recorded).await;
            let err = ensured(&h, Some(9001), None).await.unwrap_err();
            assert!(err.contains("--port 9001") && err.contains(holds), "{err}");
            if tag == "other" {
                let err = ensured(&h, Some(8088), None).await.unwrap_err();
                assert!(err.contains("holds no canvas page"), "past the port: {err}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// The canvas's own answer is the URL: one that may not ask its web host reports none.
    #[tokio::test]
    async fn a_canvas_with_no_line_on_its_web_host_has_no_url() {
        let dir = scratch("no-line");
        let h = harness(&dir);
        recorded_web(&h, json!({})).await;
        put(
            &h,
            PAGE,
            fantastic_canvas_page::HANDLER_MODULE,
            WEB,
            json!({}),
        );
        let err = ensured(&h, None, None).await.unwrap_err();
        assert_eq!(err, format!("the canvas `{MAIN}` reports no URL"));
        let _ = std::fs::remove_dir_all(&dir);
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
        let Err(err) = ensured(&h, None, None).await else {
            panic!("no port yet")
        };
        assert!(err.contains("has no port"), "{err}");
        let mut m = Map::new();
        m.insert("port".into(), json!(8123));
        fantastic_kernel::test_support::update(&h.kernel, &KernelId::from(WEB), m);
        let Err(err) = ensured(&h, None, None).await else {
            panic!("the harness seeds no canvas page")
        };
        assert!(!err.contains("port"), "the recorded port passes: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1271: `ensure` names the URL the canvas reports: the canvas (a `main` one first) names
    /// the web host that serves it (`web_id`), whatever other web hosts the tree holds, and the
    /// URL is on that host's page; #920: the canvas asks that host for it, on its own line.
    #[tokio::test]
    async fn ensure_names_the_canvas_url_on_the_web_host_its_record_names() {
        let dir = scratch("by-web-id");
        let h = harness(&dir);
        // a web host holding a page of its own, which the canvas does not name
        put(
            &h,
            "a_web",
            fantastic_web::HANDLER_MODULE,
            "kernel",
            json!({"port": 9000}),
        );
        put(
            &h,
            "a_page",
            fantastic_canvas_page::HANDLER_MODULE,
            "a_web",
            json!({}),
        );
        put(
            &h,
            "front",
            fantastic_web::HANDLER_MODULE,
            "kernel",
            json!({"port": 8123}),
        );
        let Err(err) = ensured(&h, None, None).await else {
            panic!("no canvas yet")
        };
        assert!(err.contains("no canvas"), "{err}");
        put(
            &h,
            "a_board",
            fantastic_canvas::HANDLER_MODULE,
            "kernel",
            json!({"web_id": "a_web"}),
        );
        put(
            &h,
            "canvas_two",
            fantastic_canvas::HANDLER_MODULE,
            "kernel",
            json!({"main": true, "web_id": "front", "can": {"front": {"call": ["reflect"]}}}),
        );
        let Err(err) = ensured(&h, None, None).await else {
            panic!("no page yet")
        };
        assert!(err.contains("holds no canvas page"), "{err}");
        put(
            &h,
            "page2",
            fantastic_canvas_page::HANDLER_MODULE,
            "front",
            json!({}),
        );
        let urls = ensured(&h, None, None).await.unwrap();
        assert_eq!(
            urls.canvas,
            "http://127.0.0.1:8123/page2/file/index.html?canvas=canvas_two"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The blueprint's record `id`: its bundle and its fields (`can` included), as seeded.
    fn seeded(id: &str) -> (String, Value) {
        fn find(list: &Value, id: &str) -> Option<Value> {
            list.as_array().into_iter().flatten().find_map(|e| {
                (e["id"] == id)
                    .then(|| e.clone())
                    .or_else(|| find(&e["agents"], id))
            })
        }
        let doc: Value = serde_yaml::from_str(crate::boot::seed::BLUEPRINT).unwrap();
        let mut rec = find(&doc["agents"], id).unwrap_or_else(|| panic!("no `{id}` seeded"));
        let m = rec.as_object_mut().unwrap();
        let hm = m.remove("handler_module").unwrap();
        for k in ["id", "agents"] {
            m.remove(k);
        }
        (hm.as_str().unwrap().to_string(), rec)
    }

    /// The web host and its canvas page, unbooted: port 8123.
    fn web_and_page(h: &Host) {
        put(
            h,
            WEB,
            fantastic_web::HANDLER_MODULE,
            "kernel",
            json!({"port": 8123}),
        );
        put(
            h,
            PAGE,
            fantastic_canvas_page::HANDLER_MODULE,
            WEB,
            json!({}),
        );
    }

    /// `id`'s `reflect`, asked by the operator.
    async fn reflected(h: &Host, id: &str) -> Value {
        fantastic_host::cps::op(h, id, json!({"type": "reflect"}))
            .await
            .result
    }

    /// "The line follows `web_id`": the garage, as the blueprint seeds it, holds `reflect` on
    /// the web host it names, so its own call on that host gets the reply and its `reflect`
    /// reports its URL.
    #[tokio::test]
    async fn the_seeded_garage_reports_its_url() {
        let dir = scratch("garage-url");
        let h = harness(&dir);
        web_and_page(&h);
        let (hm, rec) = seeded("canvas_garage");
        assert_eq!(rec["web_id"], WEB, "{rec}");
        put(&h, "canvas_garage", &hm, "kernel", rec);
        let r = reflected(&h, "canvas_garage").await;
        assert_eq!(
            r["url"], "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_garage",
            "{r}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "The line follows `web_id`": `new_canvas`, sent to a canvas that names a web host, makes
    /// the child as that canvas (its cap judges the line) holding `reflect` on the same host,
    /// so the child reports its URL.
    #[tokio::test]
    async fn a_new_canvas_holds_reflect_on_its_web_host_and_reports_its_url() {
        let dir = scratch("child-url");
        let h = harness(&dir);
        web_and_page(&h);
        let main = json!({"parent_id": "kernel", "id": MAIN,
            "handler_module": fantastic_canvas::HANDLER_MODULE, "main": true, "web_id": WEB,
            "can": {MAIN: {"create": {"who": ["*"], "what": "*"}}, WEB: {"call": ["reflect"]}}});
        fantastic_host::cps::run(|d| create(&h, main, d))
            .await
            .unwrap();
        let out = fantastic_host::cps::op(&h, MAIN, json!({"type": "new_canvas", "name": "notes"}))
            .await
            .result;
        assert_eq!(out["id"], "canvas_notes", "{out}");
        let m = meta(&h, "canvas_notes");
        assert_eq!(m.get("web_id"), Some(&json!(WEB)));
        assert_eq!(m.get("can"), Some(&json!({WEB: {"call": ["reflect"]}})));
        let r = reflected(&h, "canvas_notes").await;
        assert_eq!(
            r["url"], "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_notes",
            "{r}"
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
    async fn a_canvas_no_canvas_holds_is_listed_as_a_top_one_after_the_main_one() {
        let dir = scratch("unlisted");
        let h = canvas_world(&dir).await;
        // #920: a canvas.tools node under the root is found by its bundle: a top canvas
        fantastic_host::cps::run(|d| create(&h, json!({"parent_id": "kernel", "id": "stray", "handler_module": fantastic_canvas::HANDLER_MODULE}), d)).await.unwrap();
        assert!(canvases(&h).iter().any(|n| n == "stray"));
        assert_eq!(
            fantastic_host::find::top_canvases(&h.kernel),
            vec![MAIN.to_string(), "stray".to_string()],
            "the main canvas first"
        );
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

    /// #756, #917, #918: WHO READS A KEY. The key stores answer `get` to these agents of the
    /// seeded tree and to no other. No leg reads one (the page's, the coding CLI's, the address
    /// `rest`): the first two only ever set one, each on its own store. The web host holds the
    /// line as the cap of the provider `rest` makes, and the setup backend, a script with no
    /// model, declares the entries of the coding CLI's store (`refs`, which covers every verb).
    /// The chat it sets up holds none.
    #[test]
    fn the_key_stores_answer_get_to_a_fixed_list_and_never_to_a_leg() {
        let k = blueprint_kernel();
        let who = |verb: &str, store: &str| {
            let mut ids: Vec<String> = k
                .agent_ids()
                .iter()
                .filter(|id| id.as_str() != store && k.may_call(id, verb, &AgentId::from(store)))
                .map(|id| id.as_str().to_string())
                .collect();
            ids.sort();
            ids
        };
        assert_eq!(
            who("get", "page_credentials"),
            ["canvas_garage", "canvas_root", ROOT]
        );
        assert_eq!(
            who("get", "cli_credentials"),
            ["canvas_root", ROOT, "setup", "web"]
        );
        assert_eq!(who("set", "page_credentials"), ["canvas_ws", ROOT, "web"]);
        assert_eq!(who("set", "cli_credentials"), [ROOT, "mcp", "setup", "web"]);
        // the names of its keys, for its view on the page (#1469)
        assert_eq!(who("list", "page_credentials"), ["canvas_ws", ROOT, "web"]);
        assert_eq!(
            who("list", "cli_credentials"),
            ["canvas_ws", ROOT, "setup", "web"]
        );
        // the second place of the coding CLI's keys: the providers a setup makes read it, no cell
        let chain = "keychain_credentials";
        assert_eq!(who("get", chain), [ROOT, "setup", "web"]);
        assert_eq!(who("set", chain), [ROOT, "mcp", "setup", "web"]);
        assert_eq!(who("list", chain), ["canvas_ws", ROOT, "setup", "web"]);
    }

    /// #1469, #1505: the person opens any agent on the page: the page's leg reads (`reflect`) and
    /// follows (`watch`) every agent of the tree, one made later too, and holds the reads the stock
    /// views ask beside them, on the root and so on each. Outside the canvases, the sidebar and its own tree it holds no verb that changes one.
    #[test]
    fn the_page_opens_every_agent_and_changes_none_by_it() {
        let k = blueprint_kernel();
        let ids = k.agent_ids();
        assert!(ids.len() > 20, "the walk saw the tree: {}", ids.len());
        for id in &ids {
            for verb in [
                "reflect",
                "watch",
                "status",
                "monitors",
                "list",
                "read",
                "history",
                "rows",
                "inquiries",
                "search",
                "dump",
                "watch_path",
                "unwatch_path",
                "get_routes",
            ] {
                assert!(may(&k, "canvas_ws", verb, id.as_str()), "{verb} on {id:?}");
            }
        }
        for target in [
            "store",
            "files",
            "prompt_file",
            "mcp_config",
            "home",
            "memory",
            "kernel_memory",
        ] {
            for verb in [
                "write",
                "edit",
                "delete",
                "append",
                "put_bytes",
                "set",
                "update_agent",
            ] {
                assert!(!may(&k, "canvas_ws", verb, target), "no {verb} on {target}");
            }
        }
        for verb in [
            "update_agent",
            "delete_agent",
            "create_agent",
            "kernel_stop",
        ] {
            assert!(!may(&k, "canvas_ws", verb, ROOT), "no {verb} on the root");
        }
        assert!(
            !may(&k, "mcp", "reflect", ROOT),
            "the coding leg gets none of it"
        );
    }

    /// The page's leg reads the exec agents the agent list shows (`status`, `watch`: the job
    /// counts and the exec head, #1002; `monitors`: what a chat's own calls filed there, #1290),
    /// the schedulers (`list`) and the cells of the main canvas (`status`, `list`) and no other
    /// verb on `exec`; the coding CLI's leg gets none of it.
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
        assert!(!may(&k, "canvas_ws", "run", "exec"), "no run on exec");
        // a chat's view reads the monitors its own calls filed on the exec agent (#1290); it files none
        assert!(
            may(&k, "canvas_ws", "monitors", "exec"),
            "canvas_ws: monitors on exec"
        );
        assert!(
            !may(&k, "canvas_ws", "monitor", "exec"),
            "canvas_ws: no monitor on exec"
        );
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
    fn the_main_canvas_holds_only_reflect_on_the_root() {
        let k = blueprint_kernel();
        // the line is the canvas's own, held to hand down to a team instantiated in it
        // (non-elevating). Its parent is the root, whose cap covers it: the gate lets the
        // reflect through.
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
        for verb in [
            "list",
            "read",
            "watch_path",
            "unwatch_path",
            "watch",
            "read_stream",
        ] {
            assert!(may(&k, "canvas_root", verb, "files"), "{verb}");
        }
        for verb in ["write", "edit", "undo", "delete"] {
            assert!(!may(&k, "canvas_root", verb, "files"), "no {verb}");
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
            "page_credentials",
            "cli_credentials",
            "keychain_credentials",
            "memory",
            "exec",
            "home",
            "files",
            ROOT,
        ] {
            assert!(!may(&k, "canvas_ws", "send", target), "send on {target}");
            assert!(!may(&k, "canvas_ws", "state", target), "state on {target}");
        }
    }
}
