//! WHO A CANVAS VERB'S CALLS GO AS ([`By`]), and the canvas's create of one child
//! ([`create_child`]), checked as the asker first.

use std::collections::HashSet;

use fantastic_host::Host;
use fantastic_kernel::AgentId;
use serde_json::{json, Map, Value};

/// The bundle of an AI chat.
const CHAT: &str = "ai_chat.tools";

/// Who a canvas verb's kernel calls (`create_agent`, `update_agent`, `delete_agent`) go
/// as. The shell's own calls are the operator's. A verb that acts for an asker — the
/// page's leg among them, judged by its own lines like any other — is checked as the
/// asker, rule 5 included (gm rule 7, Q39):
///
/// - its CREATES are the canvas node's own, checked as the asker too
///   ([`create_child`]): the asker's lines must allow the child as asked, and the canvas
///   node sends the create as itself, so its own create line writes the child (its forced
///   values, the garage's forced `can` among them) and its own lines are what it hands
///   out. The child is what both allow;
/// - its deletes and updates go as the asker ([`Host::asker_then`]).
///
/// An asker's flow is a chain of continuations (#795), and a continuation runs with no
/// identity of its own: [`By::here`] CAPTURES the identity of the verb's dispatch (its
/// asker, and the agent's own sender and origin), and each call of the chain is made
/// under it.
#[derive(Debug, Clone)]
pub enum By {
    /// The in-process shell: [`Host::operator_then`].
    Operator,
    /// The asker of the running dispatch, inside the canvas node's handler.
    Asker {
        asker: Option<fantastic_kernel::Asker>,
        agent: fantastic_kernel::Inherited,
    },
}

impl By {
    /// The identity of the dispatch running here: its asker and the agent's own.
    pub fn here() -> Self {
        By::Asker {
            asker: fantastic_kernel::Asker::current(),
            agent: fantastic_kernel::Inherited::capture(),
        }
    }

    /// The asking agent when it is an AI chat: it can make an agent itself (`subagent`).
    fn asking_chat(&self, host: &Host) -> Option<AgentId> {
        let By::Asker { asker, .. } = self else {
            return None;
        };
        let id = asker.as_ref()?.id()?;
        let hm = host.kernel.resolve_target(id.as_str())?.handler_module.clone()?;
        (host.kernel.bundles.base_of(&hm) == CHAT).then(|| id.clone())
    }

    pub fn is_asker(&self) -> bool {
        matches!(self, By::Asker { .. })
    }

    /// `work` under the running agent's own identity (nothing for the operator).
    pub async fn within<R>(&self, work: impl std::future::Future<Output = R>) -> R {
        match self {
            By::Operator => work.await,
            By::Asker { agent, .. } => agent.clone().scope(work).await,
        }
    }

    /// THE AGENT'S OWN CALL (the operator's for the shell): `then` runs once, with the settle
    /// or the launch's refusal.
    pub async fn own<F, Fut>(&self, host: &Host, target: &str, payload: Value, then: F)
    where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => host.operator_then(target, payload, then).await,
            By::Asker { agent, .. } => {
                agent
                    .clone()
                    .scope(host.agent_then(target, payload, then))
                    .await
            }
        }
    }

    /// [`Self::own`] of a whole item (one that carries a binary body): the agent's own
    /// call, the operator's for the shell.
    pub async fn own_item<F, Fut>(&self, host: &Host, item: fantastic_kernel::Item, then: F)
    where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => {
                fantastic_kernel::send::as_operator(host.kernel.call_then(item, then)).await
            }
            By::Asker { agent, .. } => agent.clone().scope(host.kernel.call_then(item, then)).await,
        }
    }

    /// THE ASKER'S CALL (the operator's for the shell).
    pub async fn asker<F, Fut>(&self, host: &Host, target: &str, payload: Value, then: F)
    where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => host.operator_then(target, payload, then).await,
            By::Asker { asker, .. } => host.asker_then(asker, target, payload, then).await,
        }
    }
}

/// The memory store canvas `me` keeps its kept dialogs and its document in: the
/// `memory_store_id` its record names. A record naming none is the refusal.
pub fn store_of(host: &Host, me: &AgentId) -> Result<String, String> {
    host.kernel
        .resolve_target(me.as_str())
        .and_then(|a| {
            a.record()
                .meta
                .get("memory_store_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .ok_or_else(|| crate::text("no_store", &[("canvas", me.as_str())]))
}

/// THE ASKER'S CHECK of a create under `parent` ([`Kernel::check_asker_create`]) for a
/// create the canvas node then sends as itself; the operator's passes. `Ok` carries the
/// id to make.
///
/// [`Kernel::check_asker_create`]: fantastic_kernel::Kernel::check_asker_create
pub async fn asker_may_create(
    host: &Host,
    by: &By,
    parent: &AgentId,
    record: &Map<String, Value>,
) -> Result<String, Value> {
    if !by.is_asker() {
        return Ok(record
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string());
    }
    by.within(async { host.kernel.check_asker_create(parent, record) })
        .await
        .map(|ok| ok.id)
}

/// Send `payload` to the root as `by`; `then` gets the reply. For [`By::Asker`]: as the asker.
pub async fn to_kernel<F, Fut>(host: &Host, by: &By, payload: Value, then: F)
where
    F: FnOnce(Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    by.asker(host, "kernel", payload, move |out| then(out.result))
        .await;
}

/// THE CANVAS'S CREATE of one child, `spec` a `create_agent` payload naming its
/// parent. For [`By::Asker`] (rule 7: "also checked as the asker"):
///
/// 1. the asker's check ([`Kernel::check_asker_create`]) on the child as asked: its
///    bundle, id and fields, and `asked` — the `can` lines the ASKER supplied (`None`:
///    none);
/// 2. the id it answers and the values the asker's lines force go into the spec;
/// 3. the canvas node sends the create AS ITSELF ([`By::own`]): its create line and its
///    cap must allow the child, force their values over it, and hold every line of its
///    `can` (the asker's included).
///
/// The agents the canvas makes with the child in the same call (`agents`: a starter's) are
/// checked as the asker too, each as a create of its own ([`asker_may_nest`]).
///
/// For [`By::Operator`]: the operator's create. A `meta` in `spec` is carried to the
/// parent (the canvas places the cell by it). `then` gets the reply.
///
/// [`Kernel::check_asker_create`]: fantastic_kernel::Kernel::check_asker_create
pub async fn create_child<F, Fut>(
    host: &Host,
    by: &By,
    mut spec: Map<String, Value>,
    asked: Option<Value>,
    then: F,
) where
    F: FnOnce(Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    if !by.is_asker() {
        return by
            .own(host, "kernel", Value::Object(spec), move |out| {
                then(out.result)
            })
            .await;
    }
    let parent = AgentId::from(spec.get("parent_id").and_then(Value::as_str).unwrap_or(""));
    // `meta` is the parent's to read, never a record field
    let mut record: Map<String, Value> = spec
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "type" | "parent_id" | "can" | "meta" | "agents"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Some(can) = asked.filter(|c| c.as_object().is_none_or(|m| !m.is_empty())) {
        record.insert("can".into(), can);
    }
    // the check reads the identity of the running dispatch: the captured one
    let checked = by
        .within(async { host.kernel.check_asker_create(&parent, &record) })
        .await;
    match checked {
        Err(refused) => then(refused).await,
        Ok(ok) => {
            if let Some(Value::Array(with_it)) = spec.get_mut("agents") {
                let mut made = HashSet::from([ok.id.clone()]);
                let ids = with_it.iter().filter_map(|a| a["id"].as_str());
                made.extend(ids.map(str::to_string));
                let nested = by
                    .within(async { asker_may_nest(host, &parent, with_it, &made) })
                    .await;
                if let Err(refused) = nested {
                    return then(refused).await;
                }
            }
            spec.insert("id".into(), json!(ok.id));
            spec.extend(ok.forced);
            let itself = by.asking_chat(host).map(|chat| {
                crate::text(
                    "create.line_hint",
                    &[("asker", chat.as_str()), ("canvas", parent.as_str())],
                )
            });
            by.own(host, "kernel", Value::Object(spec), move |out| {
                let mut r = out.result;
                // the asker's own check passed above: a line only this canvas may not hand out
                let line = r["reason"] == fantastic_kernel::refusal::NOT_ALLOWED && r["arg"] == "can";
                if let Some(hint) = itself.filter(|_| line) {
                    r["hint"] = json!(hint);
                }
                then(r)
            })
            .await;
        }
    }
}

/// THE ASKER'S CHECK of the agents made with a child (a starter's exec agent and file
/// agent): each as a create of its own under the canvas `parent` (their own parent, the
/// child, is not there yet; a line on the canvas reaches its whole tree), and the values
/// the asker's lines force go into it. A `can` line on an agent the same call makes (`made`)
/// hands out nothing the asker would have to hold, as in `create_agent` itself; every other
/// line is checked.
fn asker_may_nest(
    host: &Host,
    parent: &AgentId,
    agents: &mut [Value],
    made: &HashSet<String>,
) -> Result<(), Value> {
    for entry in agents.iter_mut().filter_map(Value::as_object_mut) {
        let mut record = entry.clone();
        if let Some(Value::Object(can)) = record.get_mut("can") {
            can.retain(|target, _| !made.contains(target));
        }
        let ok = host.kernel.check_asker_create(parent, &record)?;
        entry.extend(ok.forced);
    }
    Ok(())
}
