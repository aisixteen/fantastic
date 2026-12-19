//! THE AI A SET-UP MAKES: a chat and its provider (#632, #918), who makes them
//! ([`By`]) and the key store the make writes to.
//!
//! The shell's flows (the root AI, the set-up page, the saved set-ups) and the canvas
//! backend's verbs make an AI through the same code: [`make_ai`].

use fantastic_ai::remote_provider::PROVIDER_FIELD;
use fantastic_ai_core::chat_bundle::HANDLER_MODULE as CHAT_HANDLER;
use fantastic_host::cps::{self, Done};
use fantastic_host::Host;
use fantastic_kernel::AgentId;
use serde_json::{json, Map, Value};

/// What [`pair_specs`] makes of a spec: the provider's spec (none for a spec
/// that is already a chat), the chat's, and the lines the asker supplied.
pub type PairSpecs = (
    Option<Map<String, Value>>,
    Map<String, Value>,
    Map<String, Value>,
);

/// WHAT A CANVAS NAMES FOR THE CHATS IT MAKES, read off its record (#920): their store
/// (`memory_store_id`), the system block's view and file (`file_bridge_id`,
/// `system_prompt_file`, copied to each chat), and the person whose questions they ask
/// (`person_id`). The shell's own set-up flows read the main canvas's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatFields {
    /// The chats' memory store.
    pub store: String,
    /// The system block's file view and the file in it, when the view is in the tree.
    pub prompt: Option<(String, String)>,
    /// The person a chat asks its questions of.
    pub person: Option<String>,
}

impl ChatFields {
    /// `from`'s record's fields. A record naming no store is the refusal.
    pub fn of(host: &Host, from: &str) -> Result<Self, String> {
        let meta = host
            .kernel
            .resolve_target(from)
            .map(|a| a.record().meta)
            .unwrap_or_default();
        let s = |k: &str| {
            meta.get(k)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let store = s("memory_store_id").ok_or_else(|| {
            format!("`{from}` names no `memory_store_id`: its chats have no store")
        })?;
        let prompt = match (s("file_bridge_id"), s("system_prompt_file")) {
            (Some(b), Some(f)) if host.kernel.exists(&b) => Some((b, f)),
            _ => None,
        };
        Ok(Self {
            store,
            prompt,
            person: s("person_id"),
        })
    }
}

/// TEST SUPPORT: what the blueprint's main canvas names, the system block's view in the tree or not.
#[cfg(any(test, feature = "test-support"))]
pub fn chat_fields(prompt: bool) -> ChatFields {
    ChatFields {
        store: "memory".into(),
        prompt: prompt.then(|| ("prompt_file".into(), "prompt.md".into())),
        person: Some("user".into()),
    }
}

/// The memory store canvas `me` keeps its chats, its kept dialogs and its document in.
pub fn chat_store(host: &Host, me: &AgentId) -> Result<String, String> {
    ChatFields::of(host, me.as_str()).map(|f| f.store)
}

/// What a chat may call on its provider: its line on it.
pub const PROVIDER_VERBS: [&str; 3] = ["complete", "watch", "capabilities"];

/// The spec fields BOTH records carry: the model the chat runs (the provider's default), and
/// the window it fits the conversation to.
pub const BOTH: [&str; 2] = ["model", "context_window"];

/// Who a canvas verb's kernel calls (`create_agent`, `update_agent`, `delete_agent`) go
/// as. The shell's own calls (the root AI, the saved set-ups) are the operator's. A verb
/// that acts for an asker — the page's leg among them, judged by its own lines like any
/// other — is checked as the asker, rule 5 included (gm rule 7, Q39):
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

    /// [`Self::asker`] of a payload carrying a secret at `secret` (a key): the operator's
    /// for the shell, else checked as the asker.
    pub async fn asker_secret<F, Fut>(
        &self,
        host: &Host,
        target: &str,
        payload: Value,
        secret: &[&str],
        then: F,
    ) where
        F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        match self {
            By::Operator => {
                host.operator_secret_then(target, payload, secret, then)
                    .await
            }
            By::Asker { asker, .. } => {
                host.asker_secret_then(asker, target, payload, secret, then)
                    .await
            }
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

/// The key a canvas verb was given (`add_mcp`, `configure_mcp` `key`), stored in `store`
/// ([`key_store`]). The `set` is checked as the asker (#917): it lands only when the asker
/// holds the store's `set` line; the shell stores as the operator. No asker holds a line
/// on a key's read, so none can read a key back.
pub async fn store_key(
    host: &Host,
    by: &By,
    store: &str,
    module: &str,
    endpoint: &str,
    key: &str,
    done: Done<Result<String, String>>,
) {
    let by2 = by.clone();
    let done = cps::done(move |r: Result<String, String>| async move { by2.within(done(r)).await });
    crate::keys::store(host, by, store, module, endpoint, key, done).await;
}

/// THE KEY STORE OF A FLOW AT canvas node `me` (#918): the one its asker names
/// (`credential_store_id`, its own or its nearest ancestor's: the page leg's web host,
/// the coding CLI's leg), else, for the operator, the one the canvas names.
pub fn key_store(host: &Host, by: &By, me: &AgentId) -> Result<String, String> {
    match by {
        By::Asker { asker: Some(a), .. } if a.id().is_some() => {
            crate::keys::store_for(host, a.id().expect("an asking agent").as_str())
        }
        _ => crate::keys::store_for(host, me.as_str()),
    }
}

/// THE ASKER'S CHECK of a create under `parent` ([`Kernel::check_asker_create`]) for a
/// create the canvas node then sends as itself; the operator's passes. `Ok` carries the
/// id to make.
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
///    none). The lines the canvas adds itself (the store, the provider, `$parent`, the
///    key) are the canvas node's own hand-outs;
/// 2. the id it answers and the values the asker's lines force go into the spec;
/// 3. the canvas node sends the create AS ITSELF ([`By::own`]): its create line and its
///    cap must allow the child, force their values over it, and hold every line of its
///    `can` (the asker's included).
///
/// For [`By::Operator`]: the operator's create. A `meta` in `spec` is carried to the
/// parent (the canvas places the cell by it). `then` gets the reply.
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
    // the entries of `agents` (#918) are the asker's creates too: each checked as the asker
    // under the same parent (the new agent's subtree is under it), its id and forced
    // values written into the entry
    let mut entries = match spec.remove("agents") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    for entry in &mut entries {
        let Some(e) = entry.as_object_mut() else {
            continue;
        };
        let record: Map<String, Value> = e
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "can" | "meta" | "agents"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        match by
            .within(async { host.kernel.check_asker_create(&parent, &record) })
            .await
        {
            Err(refused) => return then(refused).await,
            Ok(ok) => {
                e.insert("id".into(), json!(ok.id));
                e.extend(ok.forced);
            }
        }
    }
    if !entries.is_empty() {
        spec.insert("agents".into(), Value::Array(entries));
    }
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
            spec.insert("id".into(), json!(ok.id));
            spec.extend(ok.forced);
            by.own(host, "kernel", Value::Object(spec), move |out| {
                then(out.result)
            })
            .await;
        }
    }
}

/// The provider's id of the AI `ai` that [`make_ai`] makes.
pub fn provider_id(ai: &str) -> String {
    format!("{ai}_provider")
}

/// A spec field the provider's record does not carry: one the CHAT's record declares (its
/// conversation's settings, its prompt, its request knobs, #632) but [`BOTH`].
fn chat_only(k: &str) -> bool {
    !BOTH.contains(&k)
        && fantastic_ai::chat::RECORD.schema()["properties"]
            .get(k)
            .is_some()
}

/// The share of `spec` that sits on the CHAT's record: its own fields, its knobs and the
/// shared ones.
pub fn chat_part(spec: &Map<String, Value>) -> Map<String, Value> {
    spec.iter()
        .filter(|(k, _)| chat_only(k) || BOTH.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// ONE AI spec split onto the pair's two records (#632): the PROVIDER's share (every field
/// the chat's record does not own) and the CHAT's ([`chat_part`]). The one split
/// [`pair_specs`] makes and a saved set-up is judged by
/// ([`crate::saved::save`]).
pub fn split(spec: &Map<String, Value>) -> (Map<String, Value>, Map<String, Value>) {
    let provider = spec
        .iter()
        .filter(|(k, _)| !chat_only(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    (provider, chat_part(spec))
}

/// The provider agent the chat `ai` names, when it is an agent here.
pub fn provider_of(host: &Host, ai: &str) -> Option<String> {
    let p = host.kernel.resolve_target(ai).and_then(|a| {
        a.record()
            .meta
            .get(PROVIDER_FIELD)
            .and_then(Value::as_str)
            .map(str::to_string)
    })?;
    host.kernel.exists(p.as_str()).then_some(p)
}

/// What an AI's line on the memory store calls (the tree's chat line): its rows, `copy`
/// of its own rows to a fork it makes, and `search` (its `grep` searches its rows there).
pub const STORE_VERBS: [&str; 4] = ["append", "read", "copy", "search"];

/// What a chat calls on `user`: the questions it asks the person. The canvas hands them out
/// from its own line on `user` (round 3, owner); the answers are the person's alone, sent
/// by the page's leg (#918).
pub const USER_VERBS: [&str; 2] = ["inquiry", "inquiries"];

/// What a chat calls on the project's system block (the `prompt_file` view): the
/// verbs the lib's prompt loader sends it — its text (`read`) and its changes (`watch`).
pub const PROMPT_VERBS: [&str; 2] = ["read", "watch"];

/// Make AI `ai` under `me`: the CHAT `ai` (`ai_chat.tools`, `provider_id` naming the
/// provider) and its PROVIDER (`<ai>_provider`: the spec's backend handler, endpoint,
/// models, key, prices) as the chat's child, in ONE create (#918 rule C), both on the
/// project's memory store from the first pass (owner D4).
/// The chat's record holds its lines on the store and on the provider's `complete` / `watch`;
/// the provider's its line on the store (and its key's `get`). A spec whose handler is
/// `ai_chat.tools` makes the chat alone, on the provider it names (#632: the caller names the
/// provider; a new one is made only when none is named). A refused create makes neither.
/// Its create goes as `by` ([`create_child`]: for an asker, checked as the asker with the
/// lines the asker supplied, then made by the canvas node `me`).
/// `from` is the record naming the chats' store, system block and person ([`ChatFields`]):
/// a canvas's own, or the main canvas's for the shell's flows.
#[allow(clippy::too_many_arguments)]
pub async fn make_ai(
    host: &Host,
    by: &By,
    me: &AgentId,
    from: &AgentId,
    ai: &str,
    spec: Map<String, Value>,
    peer: Map<String, Value>,
    done: Done<Result<(), String>>,
) {
    make_ai_placed(host, by, me, from, ai, spec, peer, None, done).await;
}

/// [`Self::make_ai`], the chat's create carrying `meta` to `me` (a canvas places the
/// chat's cell by it; the provider is placed in free space).
#[allow(clippy::too_many_arguments)]
pub async fn make_ai_placed(
    host: &Host,
    by: &By,
    me: &AgentId,
    from: &AgentId,
    ai: &str,
    mut spec: Map<String, Value>,
    peer: Map<String, Value>,
    meta: Option<Map<String, Value>>,
    done: Done<Result<(), String>>,
) {
    let handler = spec
        .get("handler_module")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let alone = handler == CHAT_HANDLER;
    // the store the spec names, else the one `from` names
    let named = spec
        .get("memory_store_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut fields = match ChatFields::of(host, from.as_str()) {
        Ok(f) => f,
        Err(e) if named.is_none() => return done(Err(e)).await,
        Err(_) => ChatFields::default(),
    };
    if let Some(s) = named {
        fields.store = s;
    }
    if !alone {
        let keys = match key_store(host, by, me) {
            Ok(k) => k,
            Err(e) => return done(Err(e)).await,
        };
        if let Err(e) = crate::keys::attach(host, &keys, &handler, &mut spec) {
            return done(Err(e)).await;
        }
    }
    let (provider, mut chat, asked) = pair_specs(me, ai, &fields, spec, peer);
    if let Some(m) = meta {
        chat.insert("meta".into(), Value::Object(m));
    }
    if provider.is_none() {
        if let Some(p) = chat.get(PROVIDER_FIELD).and_then(Value::as_str) {
            if let Err(e) = is_provider(host, p, ai) {
                return done(Err(e)).await;
            }
        }
    }
    // ONE create (#918, rule C): the chat with its provider under `agents`, so the
    // chat's line on the provider names an agent the same call makes; a refusal of
    // either makes neither
    if let Some(mut provider) = provider {
        provider.remove("type");
        provider.remove("parent_id");
        chat.insert("agents".into(), json!([provider]));
    }
    create_child(
        host,
        by,
        chat,
        Some(Value::Object(asked)),
        move |r| async move {
            match r.get("error").and_then(Value::as_str) {
                Some(e) => done(Err(e.to_string())).await,
                None => done(Ok(())).await,
            }
        },
    )
    .await;
}

/// A chat names a provider: an agent here that is not one (its handler is no
/// `*_backend.tools`) is refused by name. A provider on another kernel (`<guid>|<id>`), or
/// one not here, is not judged.
fn is_provider(host: &Host, provider: &str, ai: &str) -> Result<(), String> {
    let Some(handler) = host
        .kernel
        .resolve_target(provider)
        .map(|a| a.record().handler_module)
    else {
        return Ok(());
    };
    if !handler
        .as_deref()
        .is_some_and(|m| m.ends_with("_backend.tools"))
    {
        return Err(format!(
            "`{provider}` is not a provider (a `*_backend.tools` agent): `{ai}` cannot name it"
        ));
    }
    Ok(())
}

/// The `create_agent` specs (pure) of the PROVIDER of AI `ai` and of the CHAT `ai`, under `me`,
/// on memory `store`. The provider takes the spec but the chat's own fields (`chat_only`:
/// those the chat's record declares, its request knobs among them): its line on the store and
/// its key's `get`. The chat takes those and [`BOTH`]: the lines a new chat cell gets
/// (`initial-tree.md`) — the person's questions on `user`, the store (`copy` included, for its forks), the
/// system block `prompt` when that view is here, and its provider's verbs — and the caller's
/// own lines MERGED over them (the caller's win on a clash). A spec that is already a chat has
/// no provider (`None`): its `provider_id` is its own. The third part is the lines the ASKER
/// supplied (the peer's and the caller's): the asker's check holds the asker to them.
pub fn pair_specs(
    me: &AgentId,
    ai: &str,
    fields: &ChatFields,
    mut spec: Map<String, Value>,
    peer: Map<String, Value>,
) -> PairSpecs {
    let store = fields.store.as_str();
    let taken = |spec: &mut Map<String, Value>, f: &str| match spec.remove(f) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let caller_can = taken(&mut spec, "can");
    let alone = spec.get("handler_module").and_then(Value::as_str) == Some(CHAT_HANDLER);
    let prov = provider_id(ai);
    let (mut provider, mut chat) = split(&spec);
    if alone {
        chat = spec;
    }
    for (m, id) in [(&mut chat, ai), (&mut provider, prov.as_str())] {
        m.insert("type".into(), json!("create_agent"));
        m.insert("parent_id".into(), json!(me.0));
        m.insert("id".into(), json!(id));
        m.insert("memory_store_id".into(), json!(store));
    }
    chat.insert("handler_module".into(), json!(CHAT_HANDLER));
    // the chat's own lines: the store, its provider's verbs, the peer's and the
    // caller's (the caller's win on a clash); the provider's: the store and,
    // when its record names a key here, `get` on the key store
    let mut can = Map::new();
    if let Some(person) = &fields.person {
        can.insert(person.clone(), json!({"call": USER_VERBS}));
    }
    can.insert(store.to_string(), json!({"call": STORE_VERBS}));
    if let Some((bridge, file)) = &fields.prompt {
        can.insert(bridge.clone(), json!({"call": PROMPT_VERBS}));
        // the project's system block, named as it is made (`kern/prompt`: stamped on
        // every chat that names neither a file nor a bridge of its own)
        if !names_own(&chat) {
            chat.insert("file_bridge_id".into(), json!(bridge));
            chat.insert("system_prompt_file".into(), json!(file));
        }
    }
    let provider_spec = if alone {
        if let Some(p) = chat.get(PROVIDER_FIELD).and_then(Value::as_str) {
            can.insert(p.to_string(), json!({"call": PROVIDER_VERBS}));
        }
        None
    } else {
        chat.insert(PROVIDER_FIELD.into(), json!(prov));
        can.insert(prov.clone(), json!({"call": PROVIDER_VERBS}));
        let mut prov_can = Map::new();
        prov_can.insert(store.to_string(), json!({"call": STORE_VERBS}));
        // the key line is written here, by the creator, on the store the provider's
        // `credentials` names
        if let Some(keys) = provider
            .get("credentials")
            .and_then(|c| c.get("store"))
            .and_then(Value::as_str)
        {
            prov_can.insert(keys.into(), json!({"call": ["get"]}));
        }
        provider.insert("can".into(), Value::Object(prov_can));
        Some(provider)
    };
    let mut asked = peer;
    asked.extend(caller_can);
    can.extend(asked.clone());
    chat.insert("can".into(), Value::Object(can));
    (provider_spec, chat, asked)
}

/// Does a chat's record name a file, or a bridge, of its own (left as it is)?
#[must_use]
pub fn names_own(record: &Map<String, Value>) -> bool {
    ["system_prompt_file", "file_bridge_id"]
        .iter()
        .any(|k| record.get(*k).is_some_and(|v| !v.is_null()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_that_names_a_file_or_a_bridge_keeps_its_own() {
        let rec = |v: Value| v.as_object().cloned().unwrap();
        assert!(!names_own(&rec(json!({}))));
        assert!(!names_own(&rec(json!({"system_prompt_file": null}))));
        assert!(names_own(&rec(json!({"system_prompt_file": "mine.md"}))));
        assert!(names_own(&rec(json!({"file_bridge_id": "elsewhere"}))));
    }
}
