//! THE SIDEBAR's agent (`sidebar`): the canvas's left column — the kernels, the agent
//! tree with each chat's state, what waits for the person, and the project's files — drawn
//! by ONE renderer (`sidebar_renderer.js`, compiled in, no record field).
//! THE AGENT IS THE MODEL: from its `boot` it follows the kernel and publishes every
//! change its tree shows on its own inbox ([`follow`]); its renderer hears it alone. The
//! renderer's reads go through the sidebar's `web_call` ([`WEB_TYPES`]), which the sidebar
//! sends on AS ITSELF, under its own lines: the kernel's reflect, the person's open
//! questions (`user`), the project's files (`files`). Made under the root by the first-run
//! seed (`blueprint.yaml`).

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::declared::web::unknown_web;
use fantastic_kernel::refusal::{refusal_hint, with, BAD_ARG, MISSING_ARG};
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "sidebar.tools";

pub mod follow;
pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text; how to call it is rendered from its
/// declared verbs (`docs`, `reflect`).
const MAN: &str = "The canvas's left column, drawn by its renderer: the kernels, the agent tree with each chat's state, what waits for the person, and the project's files. It follows the kernel and publishes each change on its own inbox: tree_changed, status_changed {agent, phase}, line_summary_changed {agent, text, ts}, inquiries_changed {open}, files_changed {path, change}.";

/// THE RENDERER: the ES module the page mounts in the sidebar's frame.
const RENDERER: &str = include_str!("sidebar_renderer.js");

/// What the renderer asks through `web_call`, each answered AS THE SIDEBAR: `reflect` (its
/// own: each chat's last phase and latest line, the files' root), `tree` (the kernel's
/// `reflect {detail: full}`), `chats` (the kernel's `reflect` of its AI chats' ids),
/// `inquiries` (the person's open questions, `user`), and `list`, `watch_path`,
/// `unwatch_path {path}` (the project's files, `files`, which holds one watch per folder
/// shown). The renderer reads again only on what the sidebar publishes, never on a timer.
pub const WEB_TYPES: [&str; 7] = ["reflect", "tree", "chats", "inquiries", "list", "watch_path", "unwatch_path"];

/// Where a renderer's `web_call` of type `ty` goes on, as the sidebar: `(target, payload)`;
/// `Err` is the refusal (an unknown type, a field the type does not take, a missing `path`).
/// `reflect` is the sidebar's own and never goes on.
fn web_target(me: &AgentId, ty: &str, args: &Map<String, Value>) -> Result<(AgentId, Value), Value> {
    let takes: &[&str] = match ty {
        "list" | "watch_path" | "unwatch_path" => &["path"],
        "tree" | "chats" | "inquiries" => &[],
        _ => return Err(unknown_web(me.as_str(), ty, &WEB_TYPES)),
    };
    if let Some(k) = args.keys().find(|k| !takes.contains(&k.as_str())) {
        let mut r = refusal_hint(BAD_ARG, format!("web_call {ty}: unknown field {k:?}"), format!("{ty} takes: {}", takes.join(", ")));
        with(&mut r, "arg", json!(k));
        return Err(r);
    }
    Ok(match ty {
        "tree" => (AgentId::from("kernel"), json!({"type": "reflect", "detail": "full"})),
        "chats" => (AgentId::from("kernel"), json!({"type": "reflect", "handler_modules": ["ai_chat.tools"], "tree": "ids"})),
        "inquiries" => (AgentId::from(follow::PERSON), json!({"type": "inquiries"})),
        _ => {
            let Some(path) = args.get("path").and_then(Value::as_str) else {
                let mut r = refusal_hint(MISSING_ARG, format!("web_call {ty}: path is required"), format!("send {{type:'{ty}', path}}"));
                with(&mut r, "arg", json!("path"));
                return Err(r);
            };
            (AgentId::from(follow::FILES), json!({"type": ty, "path": path}))
        }
    })
}

/// The root the files agent serves (its own `reflect`, asked by the sidebar agent), "" when
/// there is no files agent: the view names the project from it. The reflect is a call (#795):
/// `then` gets the root when it settles.
async fn files_root<F, Fut>(kernel: &Arc<Kernel>, then: F)
where
    F: FnOnce(String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let files = AgentId::from(follow::FILES);
    let served = kernel.resolve_target(files.as_str()).is_some_and(|a| a.handler_module.is_some());
    if !served {
        return then(String::new()).await;
    }
    kernel
        .call_then(Item::new(files, json!({"type": "reflect"})), move |out| async move {
            then(out.result.get("root").and_then(Value::as_str).unwrap_or_default().to_string()).await;
        })
        .await;
}

/// The sidebar's `reflect` (and its renderer's `web_call reflect`): the files agent's root
/// comes from its own reflect, so this answers when that settles (it defers its settle). The
/// kernel's own roster read of this agent is a bookkeeping run with no settle to defer: it is
/// answered at once, with no root (it takes the sentence only).
async fn reflect(agent_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
    let (k, me) = (Arc::clone(kernel), agent_id.clone());
    let answer = |k: &Arc<Kernel>, me: &AgentId, root: String| {
        json!({
            "id": me.as_str(),
            "handler_module": HANDLER_MODULE,
            "sentence": MAN,
            "phases": follow::phases(k, me),
            "line_summaries": follow::lines(k, me),
            "open": follow::open_questions(k),
            "files_root": root,
        })
    };
    let (k2, me2) = (Arc::clone(&k), me.clone());
    let reply = crate::kern::cps::reply_later(kernel, |done| async move {
        files_root(&k.clone(), move |root| async move { done(answer(&k2, &me2, root)).await }).await;
    })
    .await;
    if fantastic_kernel::is_refused(&reply) {
        answer(kernel, agent_id, String::new())
    } else {
        reply
    }
}

/// The bundle.
pub struct SidebarBundle;

#[async_trait]
impl Handler for SidebarBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        verbs::dynamic_verbs(agent)
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// Drawn by its renderer, compiled in.
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            verbs::Call::Boot(_) => {
                follow::start(kernel, agent_id);
                Ok(Some(json!({"following": true})))
            }
            verbs::Call::Reflect(_) => Ok(Some(reflect(agent_id, kernel).await)),
            // THE WEB SIDE: the renderer's reads, its own reflect or sent on as the sidebar;
            // the onward call's settle answers (#795)
            verbs::Call::WebCall(w) => {
                let ty = w.payload.r#type;
                if ty == "reflect" {
                    if let Some(k) = w.payload.rest.keys().next() {
                        let mut r = refusal_hint(BAD_ARG, format!("web_call reflect: unknown field {k:?}"), "reflect takes no field");
                        with(&mut r, "arg", json!(k));
                        return Ok(Some(r));
                    }
                    return Ok(Some(reflect(agent_id, kernel).await));
                }
                let (target, payload) = match web_target(agent_id, &ty, &w.payload.rest) {
                    Ok(t) => t,
                    Err(refused) => return Ok(Some(refused)),
                };
                let k = Arc::clone(kernel);
                Ok(Some(
                    crate::kern::cps::reply_later(kernel, |done| async move {
                        k.call_then(Item::new(target, payload), move |out| async move { done(out.result).await }).await;
                    })
                    .await,
                ))
            }
        }
    }

    /// Deleted: it follows the kernel no more.
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }

    /// The kernel stops: so does the tap.
    async fn on_shutdown(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kern::host::Host;

    /// A kernel whose agent `sidebar` runs this bundle: its `reflect` defers its settle (#795),
    /// so it is asked through a dispatch, as the operator, and its settle is the answer.
    fn world() -> (Arc<Kernel>, Host) {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, SidebarBundle);
        let kernel = Arc::new(kernel);
        // a root above it: an agent with no parent is the kernel's own, and its reflect is the kernel's
        let root = fantastic_kernel::Agent::new(AgentId::from("root"), None, None, Default::default(), std::path::PathBuf::new(), false);
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        let host = Host { kernel: Arc::clone(&kernel), cfg: crate::env::ClientCfg::here(), root: "root".to_string() };
        (kernel, host)
    }

    async fn reflect(host: &Host) -> Value {
        crate::kern::cps::op(host, "sidebar", json!({"type": "reflect"})).await.result
    }

    #[tokio::test]
    async fn the_sidebar_answers_reflect_and_refuses_the_rest_by_declaration() {
        let (kernel, host) = world();
        fantastic_kernel::test_support::register(&kernel, fantastic_kernel::Agent::new(
            AgentId::from("sidebar"),
            Some(HANDLER_MODULE.to_string()),
            Some(AgentId::from("root")),
            Default::default(),
            std::path::PathBuf::new(),
            false,
        ));
        let ask = |payload: Value| {
            let kernel = Arc::clone(&kernel);
            async move {
                fantastic_kernel::Bundle::handle_binary(&SidebarBundle, &AgentId::from("sidebar"), payload, None, &kernel)
                    .await
                    .unwrap()
                    .0
            }
        };
        let r = ask(json!({"type": "launch"})).await.unwrap();
        assert_eq!(r["reason"], "unhandled", "{r}");
        assert!(r["error"].as_str().unwrap().contains("reflect"), "{r}");
        assert!(r["error"].as_str().unwrap().contains("boot"), "{r}");
        for v in ["reflect", "boot"] {
            let r = ask(json!({"type": v, "zzz_unknown": 1})).await.unwrap();
            assert_eq!((r["reason"].as_str(), r["arg"].as_str()), (Some("bad_arg"), Some("zzz_unknown")), "{v}: {r}");
        }
        let r = reflect(&host).await;
        assert_eq!(r["sentence"], MAN, "{r}");
    }

    /// The kernel's own roster read of the sidebar (a bookkeeping run, nothing to defer) still
    /// gets its sentence.
    #[tokio::test]
    async fn the_roster_of_the_tree_still_lists_the_sidebars_sentence() {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, SidebarBundle);
        kernel.bundles.register(fantastic_core::HANDLER_MODULE, fantastic_core::KernelStateBundle::default());
        let kernel = Arc::new(kernel);
        let root = fantastic_kernel::Agent::new(
            AgentId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            Default::default(),
            std::path::PathBuf::new(),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        let host = Host { kernel: Arc::clone(&kernel), cfg: crate::env::ClientCfg::here(), root: "kernel".to_string() };
        let made = crate::kern::cps::op(&host, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "sidebar", "handler_module": HANDLER_MODULE})).await.result;
        assert!(made.get("error").is_none(), "{made}");
        let r = crate::kern::cps::op(&host, "kernel", json!({"type": "reflect", "tree": "all"})).await.result;
        let found = r["tree"]["children"].as_array().and_then(|c| c.iter().find(|n| n["id"] == "sidebar")).cloned();
        assert_eq!(found.and_then(|n| n["sentence"].as_str().map(str::to_string)).as_deref(), Some(MAN), "{r}");
    }

    #[tokio::test]
    async fn reflect_has_no_view() {
        let (kernel, host) = world();
        fantastic_kernel::test_support::register(&kernel, fantastic_kernel::Agent::new(
            AgentId::from("sidebar"),
            Some(HANDLER_MODULE.to_string()),
            Some(AgentId::from("root")),
            Default::default(),
            std::path::PathBuf::new(),
            false,
        ));
        let r = reflect(&host).await;
        assert!(r.get("view").is_none(), "the sidebar is drawn by its renderer: {r}");
        assert_eq!(r["phases"], json!({}), "no chat has moved");
        assert_eq!(r["line_summaries"], json!({}), "no chat has written a line");
        assert_eq!(r["open"], json!(0));
        assert_eq!(r["files_root"], "", "no files agent: no root");
    }

    /// The sidebar's renderer: an ES module the page mounts, keeping the DOM the twins read.
    #[test]
    fn renderer_is_declared() {
        let source = Handler::renderer(&SidebarBundle, &Map::new()).expect("the sidebar has a renderer");
        assert!(source.contains("export function mount(ctx)"), "an ES module with mount");
        for kept in ["id=\"tree\"", "id=\"strip\"", "id=\"wait\"", "id=\"pins\"", "id=\"filter\"", "ctx.agent.call", "ctx.agent.on", "ctx.bus.post"] {
            assert!(source.contains(kept), "the renderer keeps {kept}");
        }
        assert!(!source.contains("fantastic."), "no page global: only ctx");
        assert!(source.contains("// pure\n") && source.contains("// end pure"), "the pure block the logic tests read");
        // every type the renderer asks is one the sidebar answers
        for ty in WEB_TYPES {
            assert!(source.contains(&format!("type: \"{ty}\"")), "the renderer asks {ty}");
        }
    }

    /// A kernel whose `sidebar` holds the lines its renderer's reads go on under: the root's
    /// reflect, the person's questions, the files agent's listing and watches.
    fn web_world() -> (Arc<Kernel>, Host) {
        let (kernel, host) = world();
        for id in ["files", "user"] {
            agent(&kernel, id);
        }
        let can = json!({
            "$parent": {"call": ["reflect"]},
            "user": {"call": ["inquiries"]},
            "files": {"call": ["list", "watch_path", "unwatch_path"]},
        });
        let mut meta = Map::new();
        meta.insert("can".to_string(), can);
        fantastic_kernel::test_support::register(&kernel, fantastic_kernel::Agent::new(
            AgentId::from("sidebar"),
            Some(HANDLER_MODULE.to_string()),
            Some(AgentId::from("root")),
            meta,
            std::path::PathBuf::new(),
            false,
        ));
        (kernel, host)
    }

    async fn web(host: &Host, payload: Value) -> Value {
        crate::kern::cps::op(host, "sidebar", json!({"type": "web_call", "payload": payload})).await.result
    }

    #[tokio::test]
    async fn web_call_unknown_type_is_refused() {
        let (_kernel, host) = web_world();
        let r = web(&host, json!({"type": "launch"})).await;
        assert_eq!(r["reason"], "unhandled", "{r}");
        for ty in WEB_TYPES {
            assert!(r["hint"].as_str().unwrap_or_default().contains(ty), "the hint lists {ty}: {r}");
        }
        // a field a type does not take, a listing with no path
        let r = web(&host, json!({"type": "tree", "detail": "ids"})).await;
        assert_eq!((r["reason"].as_str(), r["arg"].as_str()), (Some("bad_arg"), Some("detail")), "{r}");
        let r = web(&host, json!({"type": "reflect", "x": 1})).await;
        assert_eq!((r["reason"].as_str(), r["arg"].as_str()), (Some("bad_arg"), Some("x")), "{r}");
        let r = web(&host, json!({"type": "list"})).await;
        assert_eq!((r["reason"].as_str(), r["arg"].as_str()), (Some("missing_arg"), Some("path")), "{r}");
    }

    #[tokio::test]
    async fn web_call_reflect_answers_like_reflect() {
        let (_kernel, host) = web_world();
        assert_eq!(web(&host, json!({"type": "reflect"})).await, reflect(&host).await);
    }

    /// The sidebar's own call `payload` to `target`, as the sidebar: what its web_call forwards.
    async fn as_sidebar(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
        let (tx, rx) = tokio::sync::oneshot::channel();
        fantastic_kernel::test_support::as_agent(
            "sidebar",
            kernel.call_then(Item::new(AgentId::from(target), payload), move |out| async move {
                let _ = tx.send(out.result);
            }),
        )
        .await;
        rx.await.expect("the call settled")
    }

    #[tokio::test]
    async fn web_call_tree_and_chats_answer_like_the_kernels_reflect() {
        let (kernel, host) = web_world();
        let tree = web(&host, json!({"type": "tree"})).await;
        assert_eq!(tree, as_sidebar(&kernel, "kernel", json!({"type": "reflect", "detail": "full"})).await);
        let chats = web(&host, json!({"type": "chats"})).await;
        assert_eq!(
            chats,
            as_sidebar(&kernel, "kernel", json!({"type": "reflect", "handler_modules": ["ai_chat.tools"], "tree": "ids"})).await
        );
    }

    #[tokio::test]
    async fn web_call_inquiries_answers_like_users_inquiries() {
        let (kernel, host) = web_world();
        assert_eq!(
            web(&host, json!({"type": "inquiries"})).await,
            as_sidebar(&kernel, "user", json!({"type": "inquiries"})).await
        );
    }

    #[tokio::test]
    async fn web_call_list_watch_path_unwatch_path_answer_like_the_files_verbs() {
        let (kernel, host) = web_world();
        for ty in ["list", "watch_path", "unwatch_path"] {
            assert_eq!(
                web(&host, json!({"type": ty, "path": "."})).await,
                as_sidebar(&kernel, "files", json!({"type": ty, "path": "."})).await,
                "{ty}"
            );
        }
    }

    fn agent(kernel: &Arc<Kernel>, id: &str) {
        let handler = (id == "sidebar").then(|| HANDLER_MODULE.to_string());
        fantastic_kernel::test_support::register(kernel, fantastic_kernel::Agent::new(AgentId::from(id), handler, Some(AgentId::from("root")), Default::default(), std::path::PathBuf::new(), false));
    }

    /// The next event the sidebar published on its own inbox: `(type, the whole event)`.
    /// The `reflect` calls the test makes arrive on that inbox as messages too: they are not events.
    async fn next(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Value {
        loop {
            let p = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .expect("the sidebar published")
                .expect("its inbox is open")
                .payload;
            if p["type"] != "reflect" {
                return p;
            }
        }
    }

    /// Nothing but the test's own `reflect` calls is waiting on the inbox.
    fn quiet(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> bool {
        while let Some(m) = rx.try_recv() {
            if m.payload["type"] != "reflect" {
                return false;
            }
        }
        true
    }

    #[tokio::test]
    async fn from_its_boot_the_sidebar_publishes_what_its_tree_shows_on_its_own_inbox() {
        let (kernel, host) = world();
        for id in ["sidebar", "c1", "files", "user", "web"] {
            agent(&kernel, id);
        }
        let me = AgentId::from("sidebar");
        let mut rx = kernel.ensure_inbox(&me);
        let ask = |payload: Value| {
            let kernel = Arc::clone(&kernel);
            async move {
                fantastic_kernel::Bundle::handle_binary(&SidebarBundle, &AgentId::from("sidebar"), payload, None, &kernel)
                    .await
                    .unwrap()
                    .0
                    .unwrap()
            }
        };
        assert_eq!(ask(json!({"type": "boot"})).await, json!({"following": true}));
        assert_eq!(ask(json!({"type": "boot"})).await, json!({"following": true}), "a second boot: still one tap");
        let emit = |at: &str, p: Value| {
            let kernel = Arc::clone(&kernel);
            let at = AgentId::from(at);
            async move { fantastic_kernel::send::as_operator(kernel.emit(&at, p)).await }
        };

        // a chat's call moved: its phase, kept for the view's first read
        emit("c1", json!({"type": "status", "source": "c1", "phase": "thinking"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "status_changed", "agent": "c1", "phase": "thinking"}));
        assert_eq!(reflect(&host).await["phases"], json!({"c1": "thinking"}));

        // a chat wrote a line: passed on with the tree state, kept for the view's first read
        emit("c1", json!({"type": "line_summary_changed", "source": "c1", "text": "reading the spec", "ts": 12.5})).await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "line_summary_changed", "agent": "c1", "text": "reading the spec", "ts": 12.5})
        );
        assert_eq!(
            reflect(&host).await["line_summaries"],
            json!({"c1": {"text": "reading the spec", "ts": 12.5}})
        );

        // an agent came (the kernel's lifecycle), a kernel connected (a leg's event)
        kernel.publish_state(&json!({"agent_id": "c2", "kind": "added", "parent_id": "kernel"}));
        assert_eq!(next(&mut rx).await, json!({"type": "tree_changed"}));
        emit("web", json!({"type": "peer_connected", "guid": "g2"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "tree_changed"}));

        // a question to the person
        emit("user", json!({"type": "inquiry_opened", "re": 4, "asker": "c1", "holder": "user"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "inquiries_changed", "open": 0}));

        // the files: a log written in place is nothing; an entry that came or went is
        emit("files", json!({"type": "changed", "path": "team.log", "kind": "modified"})).await;
        emit("files", json!({"type": "changed", "path": "src/a.rs", "kind": "added"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "files_changed", "path": "src/a.rs", "change": "added"}), "the write in place published nothing");
        emit("files", json!({"type": "changed", "path": "src/a.rs", "kind": "deleted"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "files_changed", "path": "src/a.rs", "change": "removed"}));

        // the call ended: its end is the chat's last phase, kept until the next call
        emit("c1", json!({"type": "status", "source": "c1", "phase": "failed"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "status_changed", "agent": "c1", "phase": "failed"}));
        assert_eq!(reflect(&host).await["phases"], json!({"c1": "failed"}));
        emit("c1", json!({"type": "status", "source": "c1", "phase": "paused"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "status_changed", "agent": "c1", "phase": "paused"}));
        assert_eq!(reflect(&host).await["phases"], json!({"c1": "paused"}));
        // resumed with nothing held: the chat is at rest
        emit("c1", json!({"type": "status", "source": "c1", "phase": "idle"})).await;
        assert_eq!(next(&mut rx).await, json!({"type": "status_changed", "agent": "c1", "phase": "idle"}));
        assert_eq!(reflect(&host).await["phases"], json!({}));
        assert!(quiet(&mut rx), "nothing else was published");

        // deleted: it follows no more
        fantastic_kernel::Bundle::on_delete(&SidebarBundle, &me, &kernel).await.unwrap();
        emit("c1", json!({"type": "status", "source": "c1", "phase": "thinking"})).await;
        kernel.publish_state(&json!({"agent_id": "c3", "kind": "added", "parent_id": "kernel"}));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(quiet(&mut rx), "a deleted sidebar publishes nothing");
    }
}
