//! THE HOST'S CALL SURFACE (#932): how code on this process's kernel speaks to it.
//!
//! [`Host`] is the kernel plus who this terminal is when it speaks. Every call goes
//! through one of its continuations (#795, [`cps`]): [`Host::operator_then`] for the
//! shell's own code (the operator, ungated), [`Host::agent_then`] for the agent whose
//! handler runs here, [`Host::asker_then`] for whoever asked for the running verb. The
//! ack comes at once and the rest of the work runs in the continuation with the settle.
//!
//! A library, so a bundle crate (the canvas backend, the set-up flows) calls the kernel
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

/// The human's own agent id. ONE copy: `ClientCfg::user` is set from it, and a
/// pane that has no `ClientCfg` names the human through it.
pub const HUMAN: &str = "user";

/// WHO THIS TERMINAL IS when it acts in the kernel.
///
/// No host, no port and no leg id: this shell does not dial anything, and the
/// wire between it and the kernel is not its decision to make.
#[derive(Debug, Clone)]
pub struct ClientCfg {
    /// The human's own agent — the terminal's face in the kernel. Reads and acts
    /// both go out as this, because the terminal IS an agent on the spine, not a
    /// client of a server.
    pub user: MyId,
    /// `tui-<hex6>`. NEVER `cli`: `ai_core` treats that id as its own internal
    /// caller and would route this terminal's tokens nowhere.
    pub client_id: String,
}

impl ClientCfg {
    pub fn here() -> Self {
        Self {
            user: HUMAN.to_string(),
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
                for r in exec["rows"].as_array().cloned().unwrap_or_default().into_iter().chain(ram) {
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
                let rows = by.into_values().filter_map(|v| serde_json::from_value(v).ok()).collect();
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
            .and_then(|r| r.record().meta.get("memory_store_id")?.as_str().map(str::to_string))
            .ok_or_else(|| "the root names no `memory_store_id`".to_string())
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
        self.operator_then(&root, json!({"type": "renderer", "id": agent}), move |out| async move {
            let call = Host::read(out)
                .ok()
                .and_then(|r| r.get("ratatui").and_then(Value::as_str).and_then(|s| fantastic_ratatui::parse(s).ok()))
                .and_then(|v| v.subscribe);
            then(call).await;
        })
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
    pub async fn operator_secret_then<F, Fut>(&self, target: &str, payload: Value, secret: &[&str], then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload).with_secret(secret.iter().map(|m| (*m).to_string()));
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
    pub async fn asker_then<F, Fut>(&self, asker: &Option<fantastic_kernel::Asker>, target: &str, payload: Value, then: F)
    where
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
    pub async fn asker_secret_then<F, Fut>(&self, asker: &Option<fantastic_kernel::Asker>, target: &str, payload: Value, secret: &[&str], then: F)
    where
        F: FnOnce(Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let item = Item::new(AgentId::from(target), payload).with_secret(secret.iter().map(|m| (*m).to_string()));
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
        let st = RowsRead { host: self.clone(), agent: agent.to_string(), after, store, next: after };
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
        self.kernel.root()?.record().meta.get("store_id").and_then(Value::as_str).map(str::to_string)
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
            .filter_map(|id| self.kernel.resolve_target(id.as_str()).map(|e| self.node(&e)))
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
        kernel.bundles.register(fantastic_core::HANDLER_MODULE, fantastic_core::KernelStateBundle::default());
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
        (Host { kernel, cfg: ClientCfg::here(), root: "kernel".to_string() }, dir)
    }

    #[test]
    fn the_client_id_is_never_the_reserved_one() {
        let id = mint_client_id();
        assert!(id.starts_with("tui-"));
        assert_ne!(id, "cli", "`cli` is ai_core's own internal caller id");
        assert_eq!(id.len(), 10);
        assert_eq!(ClientCfg::here().user, HUMAN);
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
        assert_eq!(tree.children.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["child"]);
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
}
