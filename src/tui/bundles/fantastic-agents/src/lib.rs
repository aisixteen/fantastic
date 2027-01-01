//! THE AGENT LIST's agent (`agents`, #871): the agent tree with each chat's state, what waits
//! for the person, and the project's files — one of the sidebar's two children (`kernels` |
//! `agents`), drawn on the web by ONE renderer (`agents_renderer.js`, compiled in, no record
//! field) and in the TUI by the renderer for its `handler_module` (`src/tui/src/ui/left/agents/`).
//! THE AGENT IS THE MODEL: from its `boot` it follows the kernel and publishes every
//! change its tree shows on its own inbox ([`follow`]); its renderer hears it alone. The
//! renderer reads the agent list's own state with its plain `reflect` (`ctx.agent.reflect`);
//! its other reads are the agent list's own verbs ([`read_target`]), each sent on AS
//! ITSELF, under its own lines: the kernel's reflect and the project's files (`files`). The
//! questions the chats asked the person are the chats' own (#1260): `inquiries` gathers
//! what each chat holds. Seeded under `sidebar` by `blueprint.yaml`.

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal::{refusal_hint, BAD_ARG, NOT_FOUND};
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "agents.tools";

pub mod follow;
pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text; how to call it is rendered from its
/// declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

/// This bundle's refusal and error texts (`res/refusals.txt`, #760).
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// This bundle's text `key` with its parameters filled.
fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// THE RENDERER: the ES module the page mounts in the agent list's frame.
const RENDERER: &str = include_str!("agents_renderer.js");

/// The refusal of a read whose agent the list's record does not name (`field`).
fn unnamed(me: &AgentId, verb: &str, field: &str) -> Value {
    refusal_hint(
        NOT_FOUND,
        text(
            "unnamed",
            &[("verb", verb), ("me", me.as_str()), ("field", field)],
        ),
        text("unnamed.hint", &[("field", field), ("me", me.as_str())]),
    )
}

/// Where one of the renderer's reads goes on, as the agent list: `(target, payload)`
/// (`root`: the kernel's own root, which `tree` and `chats` read). `tree` is the kernel's
/// `reflect {detail: full}`, `chats` the kernel's `reflect` of its AI chats' ids, and `list`, `watch_path`,
/// `unwatch_path {path}` the project's files (`files_id`, which holds one watch per
/// folder shown). `Err` is the refusal of an agent the record does not name. Its own
/// state (each chat's last phase and latest line, the files' root) is its plain
/// `reflect`. The renderer reads again only on what the agent list publishes, never on
/// a timer.
fn read_target(
    me: &AgentId,
    root: &AgentId,
    ids: &follow::Named,
    read: &verbs::Call,
) -> Result<(AgentId, Value), Value> {
    let files = |verb: &str, path: &str| -> Result<(AgentId, Value), Value> {
        let to = ids
            .files
            .as_deref()
            .ok_or_else(|| unnamed(me, verb, "files_id"))?;
        Ok((AgentId::from(to), json!({"type": verb, "path": path})))
    };
    match read {
        verbs::Call::Tree(_) => Ok((root.clone(), json!({"type": "reflect", "detail": "full"}))),
        verbs::Call::Chats(_) => Ok((
            root.clone(),
            json!({"type": "reflect", "handler_modules": ["ai_chat.tools"], "tree": "ids"}),
        )),
        verbs::Call::List(a) => files("list", &a.path),
        verbs::Call::WatchPath(a) => files("watch_path", &a.path),
        verbs::Call::UnwatchPath(a) => files("unwatch_path", &a.path),
        verbs::Call::Boot(_) | verbs::Call::Reflect(_) | verbs::Call::Inquiries(_) => {
            Err(refusal_hint(
                BAD_ARG,
                text("not_a_read", &[]),
                "tree, chats, list, watch_path, unwatch_path",
            ))
        }
    }
}

/// The root the files agent serves (its own `reflect`, asked by the agent list agent), "" when
/// there is no files agent: the view names the project from it. The reflect is a call (#795):
/// `then` gets the root when it settles.
async fn files_root<F, Fut>(kernel: &Arc<Kernel>, me: &AgentId, then: F)
where
    F: FnOnce(String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let Some(files) = follow::named(kernel, me)
        .files
        .map(|f| AgentId::from(f.as_str()))
    else {
        return then(String::new()).await;
    };
    let served = kernel
        .resolve_target(files.as_str())
        .is_some_and(|a| a.handler_module.is_some());
    if !served {
        return then(String::new()).await;
    }
    kernel
        .call_then(
            Item::new(files, json!({"type": "reflect"})),
            move |out| async move {
                then(
                    out.result
                        .get("root")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                )
                .await;
            },
        )
        .await;
}

/// The agent list's `reflect`: the files agent's root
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
            "robots": follow::robots(k),
            "files_root": root,
            // the files agent the record names (`files_id`): the renderer nests the file tree under it
            "files_id": follow::named(k, me).files,
        })
    };
    let (k2, me2) = (Arc::clone(&k), me.clone());
    let reply = reply_later(kernel, |done| async move {
        files_root(&k.clone(), &me.clone(), move |root| async move {
            done(answer(&k2, &me2, root)).await
        })
        .await;
    })
    .await;
    if fantastic_kernel::is_refused(&reply) {
        answer(kernel, agent_id, String::new())
    } else {
        reply
    }
}

/// A handler's answer from a flow: it DEFERS its settle, starts `flow` with the `done` that
/// settles it, and returns at once. Outside a dispatch there is nothing to defer: the
/// refusal is the answer.
async fn reply_later<F, Fut>(kernel: &Arc<Kernel>, flow: F) -> Value
where
    F: FnOnce(Box<dyn FnOnce(Value) -> futures_util::future::BoxFuture<'static, ()> + Send>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let k = Arc::clone(kernel);
    flow(Box::new(move |reply: Value| {
        Box::pin(async move {
            k.settle_deferred(
                d.pid(),
                fantastic_kernel::Outcome::of_reply(Some(d.pid()), reply),
            );
        })
    }))
    .await;
    Value::Null
}

/// The bundle.
pub struct AgentsBundle;

#[async_trait]
impl Handler for AgentsBundle {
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
            // the questions the chats asked the person, as each chat holds them (#1260)
            verbs::Call::Inquiries(_) => Ok(Some(json!({"inquiries": follow::asked(kernel)}))),
            // THE RENDERER'S READS, sent on as the agent list; the onward call's settle
            // answers (#795)
            read => {
                // the kernel's own root, by its id (a real kernel's is not `kernel`)
                let root = kernel
                    .root()
                    .map_or_else(|| AgentId::from("kernel"), |r| r.id.clone());
                let (target, payload) =
                    match read_target(agent_id, &root, &follow::named(kernel, agent_id), &read) {
                        Ok(t) => t,
                        Err(refused) => return Ok(Some(refused)),
                    };
                let k = Arc::clone(kernel);
                Ok(Some(
                    reply_later(kernel, |done| async move {
                        k.call_then(Item::new(target, payload), move |out| async move {
                            done(out.result).await
                        })
                        .await;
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
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        follow::stop(kernel, agent_id);
        Ok(())
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests {
    use super::*;

    /// The bundle's resource file loads, and every call names a key it holds with exactly its
    /// parameters (#760).
    #[test]
    fn the_texts_match_their_calls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// A test call as the operator: the settle's reply.
    async fn op(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
        fantastic_kernel::send::as_operator(fantastic_kernel::test_support::settled(
            kernel,
            vec![Item::new(AgentId::from(target), payload)],
        ))
        .await
        .remove(0)
        .result
    }

    /// A kernel whose agent `agents` runs this bundle: its `reflect` defers its settle (#795),
    /// so it is asked through a dispatch, as the operator, and its settle is the answer.
    fn world() -> Arc<Kernel> {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, AgentsBundle);
        let kernel = Arc::new(kernel);
        // a root above it: an agent with no parent is the kernel's own, and its reflect is the kernel's
        let root = fantastic_kernel::Agent::new(
            AgentId::from("root"),
            None,
            None,
            Default::default(),
            std::path::PathBuf::new(),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        kernel
    }

    async fn reflect(host: &Arc<Kernel>) -> Value {
        op(host, "agents", json!({"type": "reflect"})).await
    }

    #[tokio::test]
    async fn the_agent_list_answers_reflect_and_refuses_the_rest_by_declaration() {
        let kernel = world();
        fantastic_kernel::test_support::register(
            &kernel,
            fantastic_kernel::Agent::new(
                AgentId::from("agents"),
                Some(HANDLER_MODULE.to_string()),
                Some(AgentId::from("root")),
                Default::default(),
                std::path::PathBuf::new(),
                false,
            ),
        );
        let ask = |payload: Value| {
            let kernel = Arc::clone(&kernel);
            async move {
                fantastic_kernel::Bundle::handle_binary(
                    &AgentsBundle,
                    &AgentId::from("agents"),
                    Arc::new(payload),
                    None,
                    &kernel,
                )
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
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some("bad_arg"), Some("zzz_unknown")),
                "{v}: {r}"
            );
        }
        let r = reflect(&kernel).await;
        assert_eq!(r["sentence"], MAN, "{r}");
    }

    /// The kernel's own roster read of the agent list (a bookkeeping run, nothing to defer) still
    /// gets its sentence.
    #[tokio::test]
    async fn the_roster_of_the_tree_still_lists_the_agent_lists_sentence() {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, AgentsBundle);
        kernel.bundles.register(
            fantastic_core::HANDLER_MODULE,
            fantastic_core::KernelStateBundle::default(),
        );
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
        let made = op(&kernel, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "agents", "handler_module": HANDLER_MODULE})).await;
        assert!(made.get("error").is_none(), "{made}");
        let r = op(&kernel, "kernel", json!({"type": "reflect", "tree": "all"})).await;
        let found = r["tree"]["children"]
            .as_array()
            .and_then(|c| c.iter().find(|n| n["id"] == "agents"))
            .cloned();
        assert_eq!(
            found
                .and_then(|n| n["sentence"].as_str().map(str::to_string))
                .as_deref(),
            Some(MAN),
            "{r}"
        );
    }

    #[tokio::test]
    async fn reflect_has_no_view() {
        let kernel = world();
        fantastic_kernel::test_support::register(
            &kernel,
            fantastic_kernel::Agent::new(
                AgentId::from("agents"),
                Some(HANDLER_MODULE.to_string()),
                Some(AgentId::from("root")),
                Default::default(),
                std::path::PathBuf::new(),
                false,
            ),
        );
        let r = reflect(&kernel).await;
        assert!(
            r.get("view").is_none(),
            "the agent list is drawn by its renderer: {r}"
        );
        assert_eq!(r["phases"], json!({}), "no chat has moved");
        assert_eq!(r["line_summaries"], json!({}), "no chat has written a line");
        assert_eq!(r["open"], json!(0));
        assert_eq!(r["files_root"], "", "no files agent: no root");
        assert_eq!(
            r["files_id"],
            Value::Null,
            "the record names no files agent"
        );
    }

    /// #1125: the renderer is handed the files agent the record names (`files_id`), whatever
    /// its id: it nests the file tree under that agent, never under a fixed `files`.
    #[tokio::test]
    async fn reflect_hands_the_renderer_the_files_agent_the_record_names() {
        let kernel = world();
        let mut meta = Map::new();
        meta.insert("files_id".to_string(), json!("docs"));
        fantastic_kernel::test_support::register(
            &kernel,
            fantastic_kernel::Agent::new(
                AgentId::from("agents"),
                Some(HANDLER_MODULE.to_string()),
                Some(AgentId::from("root")),
                meta,
                std::path::PathBuf::new(),
                false,
            ),
        );
        let r = reflect(&kernel).await;
        assert_eq!(r["files_id"], "docs", "{r}");
    }

    /// The renderer is handed the colour of each AI chat's robot whose record names one (`ui.robot`); a chat that names none, and
    /// an agent that is no chat, are not there.
    #[tokio::test]
    async fn reflect_hands_the_renderer_the_robots_the_chats_records_name() {
        let kernel = world();
        let mut add = |id: &str, handler: &str, ui: Value| {
            let mut meta = Map::new();
            meta.insert("ui".to_string(), ui);
            fantastic_kernel::test_support::register(
                &kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some(handler.to_string()),
                    Some(AgentId::from("root")),
                    meta,
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        };
        add("agents", HANDLER_MODULE, json!({}));
        add("boss", "ai_chat.tools", json!({"robot": "lead"}));
        add("plain", "ai_chat.tools", json!({}));
        add("tool", "exec_bridge.tools", json!({"robot": "guard"}));
        let r = reflect(&kernel).await;
        assert_eq!(r["robots"], json!({"boss": "lead"}), "{r}");
    }

    /// A chat of a product's own bundle, a folder over `ai_chat.tools`, is an AI chat of the list: its colour, its line,
    /// its pause and its open questions are read like any other's (#1494).
    #[tokio::test]
    async fn a_chat_of_a_bundle_over_the_ai_chat_is_a_chat_of_the_list() {
        let mut kernel = Kernel::new();
        kernel.bundles.register(HANDLER_MODULE, AgentsBundle);
        // a stand-in for the AI chat's own program
        kernel.bundles.register("ai_chat.tools", AgentsBundle);
        kernel
            .bundles
            .register_meta_yaml(
                "boss",
                "base: ai_chat.tools\nsentence: A chat of a product.\n",
            )
            .expect("a bundle over the chat");
        let kernel = Arc::new(kernel);
        for (id, handler) in [
            ("one", "boss"),
            ("two", "ai_chat.tools"),
            ("list", HANDLER_MODULE),
        ] {
            let mut meta = Map::new();
            meta.insert("ui".to_string(), json!({"robot": "lead"}));
            fantastic_kernel::test_support::register(
                &kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some(handler.to_string()),
                    None,
                    meta,
                    std::path::PathBuf::new(),
                    false,
                ),
            );
        }
        assert_eq!(
            Value::Object(follow::robots(&kernel)),
            json!({"one": "lead", "two": "lead"})
        );
    }

    /// The agent list's renderer: an ES module the page mounts, keeping the DOM the twins read.
    #[test]
    fn renderer_is_declared() {
        let source =
            Handler::renderer(&AgentsBundle, &Map::new()).expect("the agent list has a renderer");
        assert!(
            source.contains("export function mount(ctx)"),
            "an ES module with mount"
        );
        for kept in ["id=\"tree\"", "id=\"wait\"", "id=\"pins\"", "id=\"filter\""] {
            assert!(source.contains(kept), "the renderer keeps {kept}");
        }
        assert!(!source.contains("fantastic."), "no page global: only ctx");
        // every read the agent list declares is one the renderer asks
        for v in verbs::VERBS.iter().filter(|v| v.name != "boot") {
            assert!(
                source.contains(&format!("type: \"{}\"", v.name)),
                "the renderer asks {}",
                v.name
            );
        }
    }

    /// A kernel whose `agents` holds the lines its renderer's reads go on under: the root's
    /// reflect, the files agent's listing and watches.
    fn web_world() -> Arc<Kernel> {
        let kernel = world();
        agent(&kernel, "files");
        let can = json!({
            "$parent": {"call": ["reflect"]},
            "files": {"call": ["list", "watch_path", "unwatch_path"]},
        });
        let mut meta = Map::new();
        meta.insert("can".to_string(), can);
        meta.insert("files_id".to_string(), json!("files"));
        fantastic_kernel::test_support::register(
            &kernel,
            fantastic_kernel::Agent::new(
                AgentId::from("agents"),
                Some(HANDLER_MODULE.to_string()),
                Some(AgentId::from("root")),
                meta,
                std::path::PathBuf::new(),
                false,
            ),
        );
        kernel
    }

    /// The files agent is the one the record names; a record naming none has no file rows
    /// to read.
    #[test]
    fn the_reads_go_to_the_agents_the_record_names() {
        let (me, root) = (AgentId::from("agents"), AgentId::from("root"));
        let ids = follow::Named {
            files: Some("docs".into()),
        };
        let list = verbs::Call::List(verbs::List { path: "src".into() });
        let (to, p) = read_target(&me, &root, &ids, &list).unwrap();
        assert_eq!(
            (to, p),
            (
                AgentId::from("docs"),
                json!({"type": "list", "path": "src"})
            )
        );
        let none = follow::Named::default();
        assert_eq!(
            read_target(&me, &root, &none, &list).unwrap_err()["reason"],
            json!("not_found")
        );
    }

    async fn web(host: &Arc<Kernel>, payload: Value) -> Value {
        op(host, "agents", payload).await
    }

    #[tokio::test]
    async fn a_read_is_judged_by_its_own_declaration() {
        let kernel = web_world();
        let r = web(&kernel, json!({"type": "launch"})).await;
        assert_eq!(r["reason"], "unhandled", "{r}");
        // a field a read does not take, a listing with no path
        let r = web(&kernel, json!({"type": "tree", "detail": "ids"})).await;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("bad_arg"), Some("detail")),
            "{r}"
        );
        let r = web(&kernel, json!({"type": "list"})).await;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("missing_arg"), Some("path")),
            "{r}"
        );
    }

    /// A read asked outside a dispatch has no settle to defer: the caller gets that refusal at
    /// once, and nothing is sent on.
    #[tokio::test]
    async fn a_read_outside_a_dispatch_is_refused_at_once() {
        let kernel = web_world();
        let r = fantastic_kernel::Bundle::handle_binary(
            &AgentsBundle,
            &AgentId::from("agents"),
            Arc::new(json!({"type": "tree"})),
            None,
            &kernel,
        )
        .await
        .unwrap()
        .0
        .unwrap();
        assert!(fantastic_kernel::is_refused(&r), "{r}");
        assert_eq!(r["reason"], BAD_ARG, "{r}");
        assert_eq!(
            r["error"], "defer: only a running dispatch can defer its settle",
            "{r}"
        );
    }

    /// The agent list's own call `payload` to `target`, as the agent list: what its read sends on.
    async fn as_agents(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
        let (tx, rx) = tokio::sync::oneshot::channel();
        fantastic_kernel::test_support::as_agent(
            "agents",
            kernel.call_then(
                Item::new(AgentId::from(target), payload),
                move |out| async move {
                    let _ = tx.send(out.result);
                },
            ),
        )
        .await;
        rx.await.expect("the call settled")
    }

    #[tokio::test]
    async fn tree_and_chats_answer_like_the_kernels_reflect() {
        let kernel = web_world();
        let tree = web(&kernel, json!({"type": "tree"})).await;
        assert_eq!(
            tree,
            as_agents(
                &kernel,
                "kernel",
                json!({"type": "reflect", "detail": "full"})
            )
            .await
        );
        let chats = web(&kernel, json!({"type": "chats"})).await;
        assert_eq!(
            chats,
            as_agents(
                &kernel,
                "kernel",
                json!({"type": "reflect", "handler_modules": ["ai_chat.tools"], "tree": "ids"})
            )
            .await
        );
    }

    /// #1260: `inquiries` lists the questions each AI chat holds open, oldest first; an
    /// agent that is no chat holds none.
    #[tokio::test]
    async fn inquiries_lists_the_questions_each_chat_holds() {
        let kernel = web_world();
        for (id, re, ts) in [("c1", 7, 20.0), ("c2", 9, 10.0)] {
            chat(&kernel, id, false);
            fantastic_ai::state::state_for(&kernel, &AgentId::from(id))
                .asked
                .lock()
                .unwrap()
                .insert(
                    re,
                    json!({"re": re, "asker": id, "text": "which?", "ts": ts}),
                );
        }
        let r = web(&kernel, json!({"type": "inquiries"})).await;
        let askers: Vec<&str> = r["inquiries"]
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|q| q["asker"].as_str())
            .collect();
        assert_eq!(askers, vec!["c2", "c1"], "{r}");
    }

    #[tokio::test]
    async fn list_watch_path_unwatch_path_answer_like_the_files_verbs() {
        let kernel = web_world();
        for ty in ["list", "watch_path", "unwatch_path"] {
            assert_eq!(
                web(&kernel, json!({"type": ty, "path": "."})).await,
                as_agents(&kernel, "files", json!({"type": ty, "path": "."})).await,
                "{ty}"
            );
        }
    }

    fn agent(kernel: &Arc<Kernel>, id: &str) {
        let handler = (id == "agents").then(|| HANDLER_MODULE.to_string());
        // the agent list names the blueprint's files agent
        let meta = if id == "agents" {
            Map::from_iter([("files_id".to_string(), json!("files"))])
        } else {
            Map::new()
        };
        fantastic_kernel::test_support::register(
            kernel,
            fantastic_kernel::Agent::new(
                AgentId::from(id),
                handler,
                Some(AgentId::from("root")),
                meta,
                std::path::PathBuf::new(),
                false,
            ),
        );
    }

    /// An AI chat `id` (no bundle runs it here: its line is set through the library),
    /// offering `line_summary` when `offered`.
    fn chat(kernel: &Arc<Kernel>, id: &str, offered: bool) {
        let meta = Map::from_iter([(
            fantastic_ai::line_summary::FIELD.to_string(),
            json!(offered),
        )]);
        fantastic_kernel::test_support::register(
            kernel,
            fantastic_kernel::Agent::new(
                AgentId::from(id),
                Some("ai_chat.tools".to_string()),
                Some(AgentId::from("root")),
                meta,
                std::path::PathBuf::new(),
                false,
            ),
        );
    }

    /// After a restart a chat can restore its line before the agent list listens (#709): the
    /// list reads it when it starts, and the tap's later lines replace it only when newer.
    #[tokio::test]
    async fn a_line_a_chat_restored_before_the_agent_list_booted_is_in_its_reflect() {
        let kernel = world();
        for id in ["agents", "files"] {
            agent(&kernel, id);
        }
        chat(&kernel, "c1", true);
        chat(&kernel, "c2", true);
        let c1 = AgentId::from("c1");
        // c1 writes its line before the agent list boots: nobody hears the event
        let call = fantastic_ai::tool_parse::ToolCall::new(
            fantastic_ai::line_summary::CALL,
            Map::from_iter([("text".to_string(), json!("reading the spec"))]),
        );
        assert_eq!(
            fantastic_kernel::send::as_operator(fantastic_ai::line_summary::take(
                &kernel, &c1, &call
            ))
            .await,
            None
        );
        let (text, ts) = fantastic_ai::line_summary::held(&kernel, &c1).expect("c1 holds its line");
        assert_eq!(text, "reading the spec");
        assert_eq!(
            fantastic_ai::line_summary::held(&kernel, &AgentId::from("c2")),
            None,
            "c2 has no state: none is made"
        );
        assert!(!fantastic_ai::pause::held(&kernel, &c1));

        let me = AgentId::from("agents");
        let mut rx = kernel.ensure_inbox(&me);
        let boot = fantastic_kernel::Bundle::handle_binary(
            &AgentsBundle,
            &me,
            Arc::new(json!({"type": "boot"})),
            None,
            &kernel,
        )
        .await
        .unwrap()
        .0
        .unwrap();
        assert_eq!(boot, json!({"following": true}));
        assert_eq!(
            reflect(&kernel).await["line_summaries"],
            json!({"c1": {"text": "reading the spec", "ts": ts}})
        );
        assert_eq!(
            reflect(&kernel).await["phases"],
            json!({}),
            "no chat is paused"
        );
        assert!(
            quiet(&mut rx),
            "what the list read at its start is not published"
        );

        // an older line arriving through the tap is not kept nor published; a newer one is
        let emit = |p: Value| {
            let kernel = Arc::clone(&kernel);
            async move {
                fantastic_kernel::send::as_operator(kernel.emit(&AgentId::from("c1"), p)).await
            }
        };
        emit(json!({"type": "line_summary_changed", "source": "c1", "text": "older", "ts": ts - 1.0})).await;
        emit(json!({"type": "line_summary_changed", "source": "c1", "text": "writing the fix", "ts": ts + 1.0})).await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "line_summary_changed", "agent": "c1", "text": "writing the fix", "ts": ts + 1.0}),
            "the older line was not published"
        );
        assert_eq!(
            reflect(&kernel).await["line_summaries"],
            json!({"c1": {"text": "writing the fix", "ts": ts + 1.0}})
        );
    }

    /// The next event the agent list published on its own inbox: `(type, the whole event)`.
    /// The `reflect` calls the test makes arrive on that inbox as messages too: they are not events.
    /// The event is waited for; the timeout only ends a test that would hang.
    async fn next(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Value {
        loop {
            let p = tokio::time::timeout(std::time::Duration::from_secs(60), rx.recv())
                .await
                .expect("the agent list published")
                .expect("its inbox is open")
                .into_payload();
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
    async fn from_its_boot_the_agent_list_publishes_what_its_tree_shows_on_its_own_inbox() {
        let kernel = world();
        for id in ["agents", "c1", "files", "web"] {
            agent(&kernel, id);
        }
        let me = AgentId::from("agents");
        let mut rx = kernel.ensure_inbox(&me);
        let ask = |payload: Value| {
            let kernel = Arc::clone(&kernel);
            async move {
                fantastic_kernel::Bundle::handle_binary(
                    &AgentsBundle,
                    &AgentId::from("agents"),
                    Arc::new(payload),
                    None,
                    &kernel,
                )
                .await
                .unwrap()
                .0
                .unwrap()
            }
        };
        assert_eq!(
            ask(json!({"type": "boot"})).await,
            json!({"following": true})
        );
        assert_eq!(
            ask(json!({"type": "boot"})).await,
            json!({"following": true}),
            "a second boot: still one tap"
        );
        let emit = |at: &str, p: Value| {
            let kernel = Arc::clone(&kernel);
            let at = AgentId::from(at);
            async move { fantastic_kernel::send::as_operator(kernel.emit(&at, p)).await }
        };

        // a chat's call moved: its phase, kept for the view's first read
        emit(
            "c1",
            json!({"type": "status", "source": "c1", "phase": "thinking"}),
        )
        .await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "status_changed", "agent": "c1", "phase": "thinking"})
        );
        assert_eq!(reflect(&kernel).await["phases"], json!({"c1": "thinking"}));

        // a chat wrote a line: passed on with the tree state, kept for the view's first read
        emit("c1", json!({"type": "line_summary_changed", "source": "c1", "text": "reading the spec", "ts": 12.5})).await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "line_summary_changed", "agent": "c1", "text": "reading the spec", "ts": 12.5})
        );
        assert_eq!(
            reflect(&kernel).await["line_summaries"],
            json!({"c1": {"text": "reading the spec", "ts": 12.5}})
        );

        // an agent came (the kernel's lifecycle); a kernel that connected is the kernels agent's
        kernel.publish_state(json!({"agent_id": "c2", "kind": "added", "parent_id": "kernel"}));
        assert_eq!(next(&mut rx).await, json!({"type": "tree_changed"}));
        emit("web", json!({"type": "peer_connected", "guid": "g2"})).await;

        // a chat asked the person a question (#1260)
        emit(
            "c1",
            json!({"type": "inquiry_opened", "re": 4, "asker": "c1", "holder": "c1", "source": "c1", "open": 1}),
        )
        .await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "inquiries_changed", "agent": "c1", "open": 1})
        );

        // the files: a log written in place is nothing; an entry that came or went is
        emit(
            "files",
            json!({"type": "changed", "path": "team.log", "kind": "modified"}),
        )
        .await;
        emit(
            "files",
            json!({"type": "changed", "path": "src/a.rs", "kind": "added"}),
        )
        .await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "files_changed", "path": "src/a.rs", "change": "added"}),
            "the write in place published nothing"
        );
        emit(
            "files",
            json!({"type": "changed", "path": "src/a.rs", "kind": "deleted"}),
        )
        .await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "files_changed", "path": "src/a.rs", "change": "removed"})
        );

        // the call ended: its end is the chat's last phase, kept until the next call
        emit(
            "c1",
            json!({"type": "status", "source": "c1", "phase": "failed"}),
        )
        .await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "status_changed", "agent": "c1", "phase": "failed"})
        );
        assert_eq!(reflect(&kernel).await["phases"], json!({"c1": "failed"}));
        emit(
            "c1",
            json!({"type": "status", "source": "c1", "phase": "paused"}),
        )
        .await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "status_changed", "agent": "c1", "phase": "paused"})
        );
        assert_eq!(reflect(&kernel).await["phases"], json!({"c1": "paused"}));
        // resumed with nothing held: the chat is at rest
        emit(
            "c1",
            json!({"type": "status", "source": "c1", "phase": "idle"}),
        )
        .await;
        assert_eq!(
            next(&mut rx).await,
            json!({"type": "status_changed", "agent": "c1", "phase": "idle"})
        );
        assert_eq!(reflect(&kernel).await["phases"], json!({}));
        assert!(quiet(&mut rx), "nothing else was published");

        // deleted: it follows no more
        fantastic_kernel::Bundle::on_delete(&AgentsBundle, &me, &kernel)
            .await
            .unwrap();
        emit(
            "c1",
            json!({"type": "status", "source": "c1", "phase": "thinking"}),
        )
        .await;
        kernel.publish_state(json!({"agent_id": "c3", "kind": "added", "parent_id": "kernel"}));
        // the tap is gone; let its task run what it could still hold
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert!(quiet(&mut rx), "a deleted agent list publishes nothing");
    }
}
