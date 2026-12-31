//! THE HOST'S CALL SURFACE (#932): how code on this process's kernel speaks to it.
//!
//! [`Host`] is the kernel plus who this terminal is when it speaks. Every call goes
//! through one of its continuations (#795, [`cps`]): [`Host::operator_then`] for the
//! shell's own code (the operator, ungated), [`Host::agent_then`] for the agent whose
//! handler runs here, [`Host::asker_then`] for whoever asked for the running verb. The
//! ack comes at once and the rest of the work runs in the continuation with the settle.
//!
//! A library, so a bundle crate (the canvas backend) calls the kernel
//! the same way the shell does without living in the shell. Booting the kernel (the
//! bundle registry, the blueprint's root fields, the web host) stays the shell's:
//! `fantastic_tui::kern::host::boot` builds a [`Host`] from these parts.

use std::sync::Arc;

use fantastic_kernel::{AgentId, Item, Kernel, Outcome};
use serde_json::{json, Value};

pub mod cps;
pub mod model;

use cps::Done;
use model::{AgentId as MyId, KernelErr, Record, Row, RowsAfter, Task, TreeNode};

/// This crate's refusal and error texts (`res/refusals.txt`, #760).
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// This crate's text `key` with its parameters filled.
fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// AGENTS FOUND BY WHAT THEY ARE (#920): the kernel's agents are flat peers, and what
/// makes one special is what it does, never an id this shell knows. Host code that needs
/// "a canvas", "the web host" or "a chat" finds it by its bundle (`handler_module`; picking
/// by bundle name is allowed, owner 2026-12-11) and by where it sits in the tree.
pub mod find {
    use fantastic_kernel::Kernel;
    use serde_json::Value;

    /// The canvas bundle.
    pub const CANVAS: &str = "canvas.tools";
    /// The chat bundle.
    pub const CHAT: &str = "ai_chat.tools";
    /// The user-home store.
    pub const HOME: &str = "user_store.tools";
    /// The web host.
    pub const WEB: &str = "web.tools";
    /// The canvas page a web host serves.
    pub const PAGE: &str = "canvas_page.tools";
    /// A web host's page connection (a page socket's leg).
    pub const LEG: &str = "web_ws.tools";
    /// A web host's coding-CLI connection.
    pub const MCP_LEG: &str = "web_mcp.tools";
    /// The field of a setup backend that names the MCP agent it put up.
    pub const MCP_SETUP: &str = "mcp_setup_id";
    /// An exec agent (a terminal, when it sits on a canvas).
    pub const EXEC: &str = "exec_bridge.tools";

    fn bundle_of(kernel: &Kernel, id: &str) -> Option<String> {
        kernel.resolve_target(id)?.record().handler_module
    }

    fn parent_of(kernel: &Kernel, id: &str) -> Option<String> {
        kernel.resolve_target(id)?.record().parent_id
    }

    /// Every agent of bundle `bundle`, in id order.
    #[must_use]
    pub fn by_bundle(kernel: &Kernel, bundle: &str) -> Vec<String> {
        let mut out: Vec<String> = kernel
            .agent_ids()
            .into_iter()
            .map(|a| a.0)
            .filter(|id| bundle_of(kernel, id).as_deref() == Some(bundle))
            .collect();
        out.sort();
        out
    }

    /// The agents of bundle `bundle` directly under `parent`, in id order.
    #[must_use]
    pub fn under(kernel: &Kernel, parent: &str, bundle: &str) -> Vec<String> {
        by_bundle(kernel, bundle)
            .into_iter()
            .filter(|id| parent_of(kernel, id).as_deref() == Some(parent))
            .collect()
    }

    /// The canvases no other canvas holds (the outermost ones), a `main` one first, then in
    /// id order.
    #[must_use]
    pub fn top_canvases(kernel: &Kernel) -> Vec<String> {
        let mut out: Vec<String> = by_bundle(kernel, CANVAS)
            .into_iter()
            .filter(|id| {
                parent_of(kernel, id)
                    .and_then(|p| bundle_of(kernel, &p))
                    .as_deref()
                    != Some(CANVAS)
            })
            .collect();
        let main = |id: &String| {
            kernel
                .resolve_target(id)
                .is_some_and(|a| a.record().meta.get("main").and_then(Value::as_bool) == Some(true))
        };
        out.sort_by_key(|id| !main(id));
        out
    }

    /// The canvas host code places things on when nobody named one: the first of
    /// [`top_canvases`].
    pub fn canvas(kernel: &Kernel) -> Result<String, String> {
        top_canvases(kernel)
            .into_iter()
            .next()
            .ok_or_else(|| crate::text("find.no_canvas", &[("bundle", CANVAS)]))
    }

    /// The one agent of bundle `bundle`, or why there is none (or several).
    pub fn one(kernel: &Kernel, bundle: &str) -> Result<String, String> {
        only(&by_bundle(kernel, bundle), bundle)
    }

    /// The coding CLI's own leg, there every day, or why there is none (or several): the one MCP
    /// agent no setup put up ([`setup_leg`]).
    pub fn mcp_leg(kernel: &Kernel) -> Result<String, String> {
        let mut legs = by_bundle(kernel, MCP_LEG);
        legs.retain(|id| !of_setup(kernel, id));
        only(&legs, MCP_LEG)
    }

    /// The MCP agent a setup put up and what holds it, while it is there (#1479).
    #[must_use]
    pub fn setup_leg(kernel: &Kernel) -> Option<(String, String)> {
        let mut legs = by_bundle(kernel, MCP_LEG).into_iter();
        let leg = legs.find(|id| of_setup(kernel, id))?;
        let of = parent_of(kernel, &leg)?;
        Some((leg, of))
    }

    /// Whether MCP agent `id` is a setup's: the agent it stands under names it as that.
    fn of_setup(kernel: &Kernel, id: &str) -> bool {
        parent_of(kernel, id)
            .and_then(|p| kernel.resolve_target(&p))
            .is_some_and(|p| p.record().meta.get(MCP_SETUP).and_then(Value::as_str) == Some(id))
    }

    fn only(found: &[String], bundle: &str) -> Result<String, String> {
        match found {
            [one] => Ok(one.clone()),
            [] => Err(crate::text("find.none", &[("bundle", bundle)])),
            many => {
                let count = many.len().to_string();
                let agents = many.join(", ");
                Err(crate::text(
                    "find.several",
                    &[("count", &count), ("bundle", bundle), ("agents", &agents)],
                ))
            }
        }
    }
}

/// WHO THIS TERMINAL IS when it acts in the kernel.
///
/// No host, no port and no leg id: this shell does not dial anything, and the
/// wire between it and the kernel is not its decision to make. The person it acts for
/// is outside the kernel (#1270): this terminal speaks as the operator, and hands the
/// person's own acts to its channel agent, which sends them as itself (#1260).
#[derive(Debug, Clone)]
pub struct ClientCfg {
    /// `tui-<hex6>`: this terminal's own client, named by every message it sends
    /// (#920: no call takes a default client).
    pub client_id: String,
}

impl ClientCfg {
    pub fn here() -> Self {
        Self {
            client_id: mint_client_id(),
        }
    }
}

/// `tui-<hex6>`, distinct per process. Derived from the pid and the clock, which
/// is enough: it separates two terminals in one directory, and that is all a
/// `client_id` is for.
pub fn mint_client_id() -> String {
    let pid = std::process::id() as u64;
    let ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 + d.as_secs())
        .unwrap_or(0);
    // A cheap mix — this is an identifier, not a secret.
    let mut h = pid.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ns.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 31;
    format!("tui-{:06x}", h & 0xFF_FFFF)
}

/// The kernel, plus who this terminal is when it speaks. Cheap to clone: a flow's
/// continuations each hold one.
#[derive(Clone)]
pub struct Host {
    pub kernel: Arc<Kernel>,
    pub cfg: ClientCfg,
    /// The root's id as the kernel reports it — `core` on rust, and DISCOVERED
    /// rather than assumed, because the same shell should not lie on a runtime
    /// whose root is named something else.
    pub root: MyId,
}

/// The kernel's execution rows about one agent being read ([`Host::rows`]).
struct RowsRead {
    host: Host,
    agent: String,
    after: RowsAfter,
    store: String,
    next: RowsAfter,
}

/// What [`Host::rows`] delivers: the rows and the cursor the next read of the agent goes
/// on from.
pub type RowsGot = (Vec<Row>, RowsAfter);

impl RowsRead {
    /// The kernel's execution rows about the agent: the store's, then the RAM ones.
    fn store(self, done: Done<RowsGot>) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let mut q = json!({"type": "read", "match": {"agent": self.agent}});
            if let Some(a) = self.after.exec {
                q["after"] = json!(a);
            }
            let host = self.host.clone();
            let store = self.store.clone();
            host.operator_then(&store, q, move |out| async move {
                let mut st = self;
                let exec = out.result;
                let ram = st.host.kernel.rows.all().into_iter().map(Value::Object);
                let mut by = std::collections::BTreeMap::new();
                for r in exec["rows"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .chain(ram)
                {
                    if r.get("agent").and_then(Value::as_str) != Some(st.agent.as_str()) {
                        continue;
                    }
                    if let Some(id) = r.get("id").and_then(Value::as_i64) {
                        if st.after.exec.is_some_and(|a| id <= a) {
                            continue;
                        }
                        st.next.exec = st.next.exec.max(Some(id));
                        by.insert(id, r);
                    }
                }
                let rows = by
                    .into_values()
                    .filter_map(|v| serde_json::from_value(v).ok())
                    .collect();
                done((rows, st.next)).await;
            })
            .await;
        })
    }
}

impl Host {
    /// The KERNEL'S store — the one the root names in `memory_store_id` (a
    /// sqlite_store): its execution rows live there.
    pub fn kernel_store(&self) -> Result<String, String> {
        self.kernel
            .root()
            .and_then(|r| {
                r.record()
                    .meta
                    .get("memory_store_id")?
                    .as_str()
                    .map(str::to_string)
            })
            .ok_or_else(|| text("kernel_store.unnamed", &[]))
    }

    /// The call an agent's ratatui view makes when this shell shows it (`subscribe`): the
    /// agent's own `watch` of its rows, for the chat. Asked of the kernel's gated `renderer`
    /// verb as the operator, like the page does; `then` runs once with `None` when the agent
    /// ships no view, the view does not parse, or it subscribes to nothing.
    pub async fn subscribe_then<F, Fut>(&self, agent: &str, then: F)
    where
        F: FnOnce(Option<fantastic_ratatui::Call>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let root = self.root.clone();
        self.operator_then(
            &root,
            json!({"type": "renderer", "id": agent}),
            move |out| async move {
                let call = Host::read(out)
                    .ok()
                    .and_then(|r| {
                        r.get("ratatui")
                            .and_then(Value::as_str)
                            .and_then(|s| fantastic_ratatui::parse(s).ok())
                    })
                    .and_then(|v| v.subscribe);
                then(call).await;
            },
        )
        .await;
    }

    // ── acting ───────────────────────────────────────────────────────────

    /// THE OPERATOR'S CALL (#795; the shell is the operator, ungated): the ack comes at
    /// once and `then` runs EXACTLY ONCE — with the settle, or at once with the launch's
    /// refusal. Nothing waits for it. For the shell's own code only: inside a bundle's
    /// handler the sender stays that agent, so code there says whose call it makes with
    /// [`Host::agent_then`] (the agent's own) or [`Host::asker_then`] (its asker's).
    pub async fn operator_then<F, Fut>(&self, target: &str, payload: Value, then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload);
        fantastic_kernel::send::as_operator(self.kernel.call_then(item, then)).await;
    }

    /// [`Host::operator_then`] with SECRET MARKS (`secret`, paths into `payload`): the
    /// values reach the target's handler and show as `[secret]` in every row,
    /// event and mirror.
    pub async fn operator_secret_then<F, Fut>(
        &self,
        target: &str,
        payload: Value,
        secret: &[&str],
        then: F,
    ) where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload)
            .with_secret(secret.iter().map(|m| (*m).to_string()));
        fantastic_kernel::send::as_operator(self.kernel.call_then(item, then)).await;
    }

    /// THE CALL OF THE AGENT WHOSE CODE RUNS HERE: inside a bundle's handler (or a
    /// continuation run under the handler's captured identity, `Inherited::scope`) that
    /// agent's own call, checked against its own lines like every call made there. With
    /// no origin scope at all (a bare spawn) it is nobody's, and refused as
    /// [`Kernel::call`] refuses it: lost identity is never the operator. `then` runs
    /// exactly once, as for [`Host::operator_then`].
    pub async fn agent_then<F, Fut>(&self, target: &str, payload: Value, then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload);
        self.kernel.call_then(item, then).await;
    }

    /// THE ASKER'S CALL, for a handler acting for whoever asked for the running verb
    /// (`asker` is [`fantastic_kernel::Asker::current`], taken when the verb began):
    /// checked as that asker (the operator when the asker is the operator). With no
    /// asker at all the launch is refused: `then` runs at once with the refusal.
    pub async fn asker_then<F, Fut>(
        &self,
        asker: &Option<fantastic_kernel::Asker>,
        target: &str,
        payload: Value,
        then: F,
    ) where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload);
        match asker {
            Some(a) => self.kernel.call_for_then(a, item, then).await,
            None => then(Outcome::refused(fantastic_kernel::unknown_agent(target))).await,
        }
    }

    /// [`Self::asker_then`] of a payload whose values at `secret` are secret: recorded as
    /// `[secret]`, handed to the handler as sent.
    pub async fn asker_secret_then<F, Fut>(
        &self,
        asker: &Option<fantastic_kernel::Asker>,
        target: &str,
        payload: Value,
        secret: &[&str],
        then: F,
    ) where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload)
            .with_secret(secret.iter().map(|m| (*m).to_string()));
        match asker {
            Some(a) => self.kernel.call_for_then(a, item, then).await,
            None => then(Outcome::refused(fantastic_kernel::unknown_agent(target))).await,
        }
    }

    /// An outcome as this shell reads it: the reply, or the refusal as data.
    pub fn read(out: Outcome) -> Result<Value, KernelErr> {
        if let Some(obj) = out.result.as_object() {
            if obj.get("error").and_then(Value::as_str).is_some() {
                let r = serde_json::from_value(out.result.clone())
                    .map_err(|e| KernelErr::Decode(e.to_string()))?;
                return Err(KernelErr::Refused(Box::new(r)));
            }
        }
        Ok(out.result)
    }

    // ── reading ──────────────────────────────────────────────────────────

    /// The kernel's execution rows ABOUT an agent, oldest id first: flushed ones read back
    /// from the store under the operator's own key, the rest still in RAM. An agent's own
    /// conversation is not read here: its ratatui view reads it through the agent's verbs.
    /// `after`: where the caller's last read ended ([`RowsAfter`]); `None` = all. `done` gets
    /// the cursor the next read goes on from.
    ///
    /// ONE CONTINUATION (#795): the store's `read` goes out, and `done` gets the rows from
    /// its settle. Nothing waits.
    pub async fn rows(&self, agent: &str, after: Option<RowsAfter>, done: Done<RowsGot>) {
        let after = after.unwrap_or_default();
        let Ok(store) = self.kernel_store() else {
            return done((Vec::new(), after)).await;
        };
        let st = RowsRead {
            host: self.clone(),
            agent: agent.to_string(),
            after,
            store,
            next: after,
        };
        RowsRead::store(st, done).await;
    }

    /// What is running right now.
    pub fn tasks(&self) -> Vec<Task> {
        self.kernel
            .tasks
            .rows()
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect()
    }

    /// The persistence bridge: the agent the root's `store_id` names (the blueprint's
    /// file_bridge over the state folder), if any.
    #[must_use]
    pub fn store_id(&self) -> Option<String> {
        self.kernel
            .root()?
            .record()
            .meta
            .get("store_id")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The whole tree, built from the kernel's own agent index. `handler_module`
    /// is what selects a panel, and it is right here on the record — there is no
    /// reflect round-trip to make.
    pub fn tree(&self) -> Option<TreeNode> {
        let root = self.kernel.root()?;
        Some(self.node(&root))
    }

    fn node(&self, agent: &Arc<fantastic_kernel::Agent>) -> TreeNode {
        let mut children: Vec<TreeNode> = agent
            .child_ids()
            .into_iter()
            .filter_map(|id| {
                self.kernel
                    .resolve_target(id.as_str())
                    .map(|e| self.node(&e))
            })
            .collect();
        // Deterministic order, so the tree pane never reshuffles under the cursor.
        children.sort_by(|a, b| a.id.cmp(&b.id));
        TreeNode {
            id: agent.id.0.clone(),
            parent_id: agent.parent_id.as_ref().map(|p| p.0.clone()),
            handler_module: agent.handler_module.clone(),
            display_name: None,
            description: None,
            children,
        }
    }

    /// Every agent's record, for the grant maps a pane shows.
    pub fn records(&self) -> Vec<Record> {
        let mut out: Vec<Record> = self
            .kernel
            .agent_ids()
            .into_iter()
            .filter_map(|aid| self.kernel.resolve_target(aid.as_str()))
            .filter_map(|a| {
                let mut m = a.record().meta.clone();
                m.insert("id".into(), json!(a.id.0));
                if let Some(h) = &a.handler_module {
                    m.insert("handler_module".into(), json!(h));
                }
                if let Some(p) = &a.parent_id {
                    m.insert("parent_id".into(), json!(p.0));
                }
                serde_json::from_value(Value::Object(m)).ok()
            })
            .collect();
        out.sort_by(|a: &Record, b: &Record| a.id.cmp(&b.id));
        out
    }

    /// TRUE when the records have nowhere durable to go. `find_store` looks for
    /// a file surface rooted at `.fantastic`; without one every record stays in
    /// RAM, and the statusline must say so rather than implying the tree survives
    /// a restart.
    pub fn volatile(&self) -> bool {
        fantastic_kernel::persistence::find_store(&self.kernel).is_none()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fantastic_kernel::Agent;
    use serde_json::Map;
    use std::path::PathBuf;

    /// A kernel on a scratch state folder with its root (`kernel`, a kernel-state
    /// loader), and the host that speaks to it.
    pub(crate) fn host(name: &str) -> (Host, PathBuf) {
        let dir = std::env::temp_dir().join(format!("fc-host-{}-{name}", std::process::id()));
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
        let kernel = Arc::new(kernel);
        let root = Agent::new(
            AgentId::from("kernel"),
            Some(fantastic_core::HANDLER_MODULE.to_string()),
            None,
            Map::new(),
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        (
            Host {
                kernel,
                cfg: ClientCfg::here(),
                root: "kernel".to_string(),
            },
            dir,
        )
    }

    #[test]
    fn the_client_id_is_never_the_reserved_one() {
        let id = mint_client_id();
        assert!(id.starts_with("tui-"));
        assert_ne!(id, "cli", "`cli` is ai_core's own internal caller id");
        assert_eq!(id.len(), 10);
    }

    /// #920: host code finds agents by what they are: their bundle, and where they sit. A
    /// canvas inside a canvas is not a top one, a `main` canvas comes first, a terminal is an
    /// exec agent a canvas holds, and `one` says when there is none or several.
    #[test]
    fn agents_are_found_by_bundle_and_place() {
        let (h, dir) = host("find");
        let add = |id: &str, hm: &str, parent: &str, meta: Map<String, Value>| {
            fantastic_kernel::test_support::register(
                &h.kernel,
                Agent::new(
                    AgentId::from(id),
                    Some(hm.to_string()),
                    Some(AgentId::from(parent)),
                    meta,
                    dir.join(".fantastic"),
                    false,
                ),
            );
        };
        let main = Map::from_iter([("main".to_string(), json!(true))]);
        add("a_board", find::CANVAS, "kernel", Map::new());
        add("z_main", find::CANVAS, "kernel", main);
        add("inner", find::CANVAS, "z_main", Map::new());
        add("shell", find::EXEC, "inner", Map::new());
        add("exec", find::EXEC, "kernel", Map::new());
        add("web", find::WEB, "kernel", Map::new());
        add("page", find::PAGE, "web", Map::new());
        let k = &h.kernel;
        assert_eq!(
            find::by_bundle(k, find::CANVAS),
            ["a_board", "inner", "z_main"]
        );
        assert_eq!(find::top_canvases(k), ["z_main", "a_board"]);
        assert_eq!(find::canvas(k).as_deref(), Ok("z_main"));
        assert_eq!(find::under(k, "web", find::PAGE), ["page"]);
        assert_eq!(find::one(k, find::WEB).as_deref(), Ok("web"));
        assert!(find::one(k, find::HOME)
            .unwrap_err()
            .contains("no `user_store.tools`"));
        assert!(find::one(k, find::EXEC)
            .unwrap_err()
            .contains("2 `exec_bridge.tools`"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The words of a lookup that finds none, or several (#760).
    #[test]
    fn a_failed_lookup_says_what_the_tree_holds() {
        let (h, dir) = host("find-texts");
        let k = &h.kernel;
        assert_eq!(
            find::canvas(k).unwrap_err(),
            "the tree holds no canvas (`canvas.tools`)"
        );
        assert_eq!(
            find::one(k, find::WEB).unwrap_err(),
            "the tree holds no `web.tools` agent"
        );
        for id in ["b", "a"] {
            fantastic_kernel::test_support::register(
                k,
                Agent::new(
                    AgentId::from(id),
                    Some(find::WEB.to_string()),
                    Some(AgentId::from("kernel")),
                    Map::new(),
                    dir.join(".fantastic"),
                    false,
                ),
            );
        }
        assert_eq!(
            find::one(k, find::WEB).unwrap_err(),
            "the tree holds 2 `web.tools` agents (a, b): name one"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The crate's resource file loads, and every call names a key it holds with exactly its
    /// parameters (#760).
    #[test]
    fn the_texts_match_their_calls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn a_refusal_reads_back_as_a_refusal_not_a_reply() {
        let out = Outcome::refused(json!({
            "error": "user -> exec: not permitted",
            "reason": "unauthorized",
            "side": "egress",
            "hint": "name exec in a can line",
        }));
        match Host::read(out) {
            Err(KernelErr::Refused(r)) => {
                assert_eq!(r.side.as_deref(), Some("egress"));
                assert!(r.line().contains("name exec in a can line"));
            }
            other => panic!("a refusal must not read as a reply: {other:?}"),
        }
    }

    #[test]
    fn an_ordinary_reply_reads_through_verbatim() {
        let mut out = Outcome::refused(json!({"lines": [], "total": 0}));
        out.result = json!({"lines": [], "total": 0});
        assert_eq!(Host::read(out).unwrap(), json!({"lines": [], "total": 0}));
    }

    #[tokio::test]
    async fn the_operators_call_settles_in_its_continuation_and_the_tree_shows_it() {
        let (h, dir) = host("operator");
        let out = cps::op(&h, "kernel", json!({"type": "create_agent", "parent_id": "kernel", "id": "child", "handler_module": fantastic_core::HANDLER_MODULE})).await;
        assert!(Host::read(out).is_ok());
        let tree = h.tree().expect("the root");
        assert_eq!(tree.id, "kernel");
        assert_eq!(
            tree.children
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["child"]
        );
        assert!(h.records().iter().any(|r| r.id == "child"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_askers_call_with_no_asker_is_refused_at_once() {
        let (h, dir) = host("asker");
        let out = cps::asker_op(&h, &None, "kernel", json!({"type": "reflect"})).await;
        assert!(matches!(Host::read(out), Err(KernelErr::Refused(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The kernel's store is the one the root's `memory_store_id` names; none named is said.
    #[test]
    fn the_kernel_store_is_the_one_the_root_names() {
        let (h, dir) = host("kernel-store");
        assert_eq!(
            h.kernel_store().unwrap_err(),
            "the root names no `memory_store_id`"
        );
        let mut m = Map::new();
        m.insert("memory_store_id".into(), json!("mem"));
        fantastic_kernel::test_support::update(&h.kernel, &AgentId::from("kernel"), m);
        assert_eq!(h.kernel_store().as_deref(), Ok("mem"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The persistence bridge is the agent the root's `store_id` names, if any.
    #[test]
    fn the_store_id_is_the_one_the_root_names() {
        let (h, dir) = host("store-id");
        assert_eq!(h.store_id(), None);
        let mut m = Map::new();
        m.insert("store_id".into(), json!("files"));
        fantastic_kernel::test_support::update(&h.kernel, &AgentId::from("kernel"), m);
        assert_eq!(h.store_id().as_deref(), Some("files"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With no file surface rooted at the state folder, records stay in RAM and the host says so.
    #[test]
    fn a_kernel_with_no_file_store_is_volatile() {
        let (h, dir) = host("volatile");
        assert!(h.volatile());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nothing is running on an idle kernel.
    #[test]
    fn an_idle_kernel_runs_no_tasks() {
        let (h, dir) = host("tasks");
        assert!(h.tasks().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With no `memory_store_id` there is nowhere to read: no rows, and the cursor is
    /// handed back as it came.
    #[tokio::test]
    async fn rows_with_no_kernel_store_are_none_and_keep_the_cursor() {
        let (h, dir) = host("rows");
        let (rows, next) = cps::run(|d| h.rows("anyone", None, d)).await;
        assert!(rows.is_empty());
        assert_eq!(next, RowsAfter::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent that ships no ratatui view subscribes to nothing: `then` runs once with `None`.
    #[tokio::test]
    async fn subscribing_to_an_agent_with_no_view_gives_none() {
        let (h, dir) = host("subscribe");
        let got =
            cps::run(|d| h.subscribe_then("kernel", move |c| async move { d(c.is_some()).await }))
                .await;
        assert!(!got);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A secret-marked operator call reaches its target and settles in the continuation.
    #[tokio::test]
    async fn the_operators_secret_call_settles_in_its_continuation() {
        let (h, dir) = host("operator-secret");
        let out = cps::run(|d| {
            h.operator_secret_then(
                "kernel",
                json!({"type": "reflect"}),
                &["token"],
                move |o| async move { d(o).await },
            )
        })
        .await;
        assert!(Host::read(out.clone()).is_ok(), "{out:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With no origin scope (a bare spawn) the agent's own call is nobody's and is refused.
    #[tokio::test]
    async fn an_agents_call_with_no_origin_scope_is_refused() {
        let (h, dir) = host("agent-then");
        let out = cps::agent_op(&h, "kernel", json!({"type": "reflect"})).await;
        assert!(matches!(Host::read(out), Err(KernelErr::Refused(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A secret-marked asker call with no asker is refused at once, like the plain one.
    #[tokio::test]
    async fn an_askers_secret_call_with_no_asker_is_refused_at_once() {
        let (h, dir) = host("asker-secret");
        let out = cps::run(|d| {
            h.asker_secret_then(
                &None,
                "kernel",
                json!({"type": "reflect", "token": "s3cret"}),
                &["token"],
                move |o| async move { d(o).await },
            )
        })
        .await;
        assert!(matches!(Host::read(out), Err(KernelErr::Refused(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
