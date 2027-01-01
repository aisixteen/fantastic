//! A PROVIDER THAT IS A SCRIPT, not a model: it sets up the chat it answers, in that chat's own
//! conversation. One of it serves every chat whose record names it (`setup_aibackend_id`,
//! [`fantastic_ai::setup`]).
//!
//! Its `complete` reads the conversation since the setup began and writes the next answer
//! ([`script`]): a question with buttons, or a text, in the form every model writes them. What it
//! reads and changes it does itself, under its OWN lines: the chat holds none of them, so the
//! model that answers it afterwards holds none either. What it may make (the bundles, the values
//! they are forced to) is its record's `create` line on itself.
//!
//! It costs nothing and reaches no server.

#![deny(missing_docs)]

mod draft;
pub mod mcp;
mod read;
mod script;

use async_trait::async_trait;
use fantastic_ai::credentials::KeySource;
use fantastic_ai::declared::provider;
use fantastic_ai::provider::{Provider, ProviderError, ProviderEvent, ProviderStream};
use fantastic_ai::{helpers, verbs};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Item, Kernel, TaskId};
use futures_util::future::{BoxFuture, FutureExt};
use schemars::JsonSchema;
use serde_json::{json, Map, Value};
use std::sync::Arc;
use tokio::sync::oneshot;

use script::{Cfg, Got, Next, Store, There};

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "setup_backend.tools";

const BACKEND: &str = "setup_backend";
/// What the script answers as: no model runs.
const MODEL: &str = fantastic_ai::setup::MODEL;

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// The fields a setup_backend record carries.
#[derive(Debug, JsonSchema)]
pub struct SetupRecord {
    /// The credential store that holds the keys of the providers it makes.
    #[schemars(length(min = 1))]
    pub credential_store_id: String,
    /// The address leg another AI agent does the setup through (a web_rest agent). Left out, that way is not offered.
    pub web_rest_id: Option<String>,
    /// The MCP agent `fantastic mcp` connects to while a chat is set up through it. Empty, unless a person picked that way; it goes, and this with it, when the last such setup is over.
    pub mcp_setup_id: Option<String>,
    /// The memory store agent that keeps this agent's settings.
    pub memory_store_id: String,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; SetupRecord);

/// The setup backend bundle.
pub struct SetupBackendBundle;

#[async_trait]
impl Handler for SetupBackendBundle {
    type Call = provider::Call;

    fn name(&self) -> &str {
        BACKEND
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        provider::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &RECORD
    }

    /// Drawn by the view every provider ships ([`fantastic_ai::provider_renderer`]).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(fantastic_ai::provider_renderer(&["model"]))
    }

    /// The default model and the listed models (`fantastic_ai::PROVIDER_RATATUI`).
    fn ratatui(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(fantastic_ai::PROVIDER_RATATUI.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        // the chat that asks is the one it sets up
        let chat = fantastic_kernel::current_origin().filter(|c| c != agent_id);
        match (&call, &chat) {
            (provider::Call::Boot(_), _) => mcp::booted(kernel, agent_id).await,
            (provider::Call::Complete(_), Some(c)) => mcp::hear(kernel, agent_id, c),
            _ => {}
        }
        let script = Script {
            cfg: chat.map(|c| cfg_of(agent_id, &c, kernel)),
            kernel: Arc::clone(kernel),
        };
        fantastic_ai::remote_provider::handle(
            agent_id,
            call,
            kernel,
            None,
            None,
            move |_meta, _key: Arc<dyn KeySource>, _usage| Arc::new(script),
            fantastic_ai::remote_provider::NO_LIVE,
            || reflect_reply(agent_id, kernel),
        )
        .await
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        mcp::stop(kernel, agent_id);
        verbs::on_delete(agent_id, kernel).await;
        Ok(())
    }

    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        mcp::stop(kernel, agent_id);
        Ok(())
    }

    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }
}

/// What the script works with: the record, the chat it answers, the address leg's host, and the
/// program and state folder a terminal names.
fn cfg_of(agent_id: &AgentId, chat: &AgentId, kernel: &Kernel) -> Cfg {
    let meta = helpers::agent_meta(agent_id, kernel);
    let text = |k: &str| {
        meta.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let rest = Some(text("web_rest_id")).filter(|r| kernel.exists(r));
    let web = rest
        .as_ref()
        .and_then(|r| kernel.resolve_target(r)?.parent_id.clone());
    let exe = std::env::current_exe().ok();
    let program = exe
        .as_ref()
        .and_then(|p| Some(p.file_name()?.to_string_lossy().to_string()));
    let state = kernel.state_dir().map(|p| p.to_string_lossy().to_string());
    let makes = makes(agent_id, &meta);
    let there = providers(agent_id, chat, &makes, kernel);
    let mcp = mcp::named(kernel, agent_id);
    Cfg {
        exposes: created(agent_id, &meta).any(|m| m == mcp::BUNDLE)
            && kernel.bundles.get(mcp::BUNDLE).is_some(),
        up: mcp.as_ref().is_some_and(|id| kernel.exists(id)),
        mcp,
        shared: mcp::others(kernel, agent_id, Some(chat)),
        exe: exe.map_or_else(String::new, |p| p.to_string_lossy().to_string()),
        makes,
        there,
        me: agent_id.as_str().to_string(),
        chat: chat.as_str().to_string(),
        entry: script::entry_name(chat.as_str(), &project(kernel)),
        stores: stores(&meta, kernel),
        rest,
        web: web.map(|w| w.as_str().to_string()),
        program: program.unwrap_or_default(),
        state: state.unwrap_or_default(),
    }
}

/// The bundles the record's `create` line on itself names.
fn created<'a>(
    me: &AgentId,
    meta: &'a Map<String, Value>,
) -> impl Iterator<Item = &'a String> + use<'a> {
    meta.get("can")
        .and_then(|c| c.get(me.as_str())?.get("create")?.get("what")?.as_object())
        .into_iter()
        .flat_map(Map::keys)
}

/// The names of the provider bundles it may make.
fn makes(me: &AgentId, meta: &Map<String, Value>) -> Vec<String> {
    created(me, meta)
        .filter(|m| *m != mcp::BUNDLE)
        .map(|m| script::bundle_name(m).to_string())
        .collect()
}

/// The project's own id: its root's `guid`.
fn project(kernel: &Kernel) -> String {
    let root = kernel.root().map(|r| r.record().meta).unwrap_or_default();
    let guid = root.get("guid").and_then(Value::as_str);
    guid.unwrap_or_default().to_string()
}

/// THE KEY STORES a new key may go to: the one its record names, then each other one whose entries
/// (`refs`) its record's own lines let it change. A store that takes no key here (the
/// environment's, a keychain where there is none) is no choice.
fn stores(meta: &Map<String, Value>, kernel: &Kernel) -> Vec<Store> {
    let first = meta.get("credential_store_id").and_then(Value::as_str);
    let backend = |id: &str| {
        let record = helpers::record_meta(&AgentId::from(id), kernel);
        let named = record.get("backend").and_then(Value::as_str);
        named.unwrap_or("file").to_string()
    };
    let is_store = |id: &str| {
        let agent = kernel.resolve_target(id);
        agent.is_some_and(|a| {
            a.handler_module.as_deref() == Some(fantastic_credential_store::HANDLER_MODULE)
        })
    };
    let lines = meta.get("can").and_then(Value::as_object);
    let declares = |id: &str| {
        let fields = lines.and_then(|l| l.get(id)?.get("update")?.as_array());
        fields.is_some_and(|f| f.iter().any(|f| f == "refs" || f == "*"))
    };
    let takes =
        |b: &str| b == "file" || (b == "keychain" && fantastic_credential_store::keychain::HERE);
    let mut others: Vec<&str> = lines
        .into_iter()
        .flat_map(Map::keys)
        .map(String::as_str)
        .filter(|id| Some(*id) != first && is_store(id) && declares(id) && takes(&backend(id)))
        .collect();
    others.sort_unstable();
    first
        .into_iter()
        .chain(others)
        .map(|id| Store {
            id: id.to_string(),
            backend: backend(id),
        })
        .collect()
}

/// The providers in the tree: every agent of a bundle in `makes` or of the script's own list,
/// with the chats (not `chat`) whose records name it.
fn providers(me: &AgentId, chat: &AgentId, makes: &[String], kernel: &Kernel) -> Vec<There> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or("").to_string();
    let mut all: Vec<(AgentId, serde_json::Map<String, Value>)> = kernel
        .agent_ids()
        .into_iter()
        .map(|id| (id.clone(), helpers::record_meta(&id, kernel)))
        .collect();
    all.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    let named = |id: &AgentId| {
        let agent = kernel.resolve_target(id.as_str())?;
        let module = agent.handler_module.as_ref()?.to_string();
        Some(module.strip_suffix(".tools").unwrap_or(&module).to_string())
    };
    let on = |id: &AgentId| {
        let runs = |(c, m): &&(AgentId, serde_json::Map<String, Value>)| {
            c != chat && m.get("provider_id").and_then(Value::as_str) == Some(id.as_str())
        };
        let chats = all.iter().filter(runs);
        chats.map(|(c, _)| c.as_str().to_string()).collect()
    };
    // one that lacks a field its bundle requires (its address) answers nobody yet
    let whole = |id: &AgentId, meta: &Map<String, Value>| {
        let agent = kernel.resolve_target(id.as_str());
        let bundle = agent.and_then(|a| kernel.bundles.get(a.handler_module.as_deref()?));
        let schema = bundle.map(|b| b.record().schema().clone());
        let wants = schema.as_ref().and_then(|s| s.get("required")?.as_array());
        wants
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .all(|k| meta.get(k).is_some_and(|v| !v.is_null() && v != ""))
    };
    all.iter()
        .filter_map(|(id, meta)| Some((id, meta, named(id)?)))
        .filter(|(_, _, name)| makes.contains(name) || script::listed(name))
        .map(|(id, meta, name)| There {
            id: id.as_str().to_string(),
            model: text(meta.get("model")),
            credentials: meta.get("credentials").cloned().unwrap_or(Value::Null),
            serves: on(id),
            open: whole(id, meta)
                && [chat, me]
                    .iter()
                    .all(|who| kernel.may_call(who, "complete", id)),
            name,
        })
        .collect()
}

fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let window = fantastic_ai::constants::DEFAULT_CONTEXT_WINDOW;
    let mut out = verbs::reflect_base(agent_id, kernel, MAN, window);
    out.insert("model".into(), json!(MODEL));
    let meta = helpers::agent_meta(agent_id, kernel);
    for k in ["credential_store_id", "web_rest_id", mcp::FIELD] {
        out.insert(k.to_string(), meta.get(k).cloned().unwrap_or(Value::Null));
    }
    Value::Object(out)
}

/// The script as a provider: one answer per request, written at once.
struct Script {
    /// `None`: no chat asks.
    cfg: Option<Cfg>,
    kernel: Arc<Kernel>,
}

/// AN ANSWER IN THE MAKING: the calls it needs are made one after the other, as this backend,
/// each reply starting the next step; the text goes to `tell`. Nothing waits: a step ends with
/// its call sent. An answer nobody waits for any more (the chat was stopped) makes no further
/// call.
fn step(
    kernel: Arc<Kernel>,
    messages: Vec<Value>,
    mut got: Got,
    cfg: Cfg,
    tell: oneshot::Sender<String>,
) -> BoxFuture<'static, ()> {
    Box::pin(async move {
        if tell.is_closed() {
            return;
        }
        match script::next(&messages, &got, &cfg) {
            Next::Text(answer) => {
                let _ = tell.send(answer);
            }
            Next::Call(c) => {
                let k = Arc::clone(&kernel);
                let item = Item::new(AgentId::from(c.target.as_str()), c.payload);
                kernel
                    .call_then(item, move |out| {
                        got.push((c.title, out.result));
                        step(k, messages, got, cfg, tell)
                    })
                    .await;
            }
        }
    })
}

#[async_trait]
impl Provider for Script {
    async fn chat(
        &self,
        messages: &[Value],
        _max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        let Some(cfg) = self.cfg.clone() else {
            return Err(ProviderError::value_error(REFUSALS.text("no_chat")));
        };
        let (tell, told) = oneshot::channel();
        let k = Arc::clone(&self.kernel);
        step(k, messages.to_vec(), Got::new(), cfg, tell).await;
        let answer = told.map(|r| {
            r.map(ProviderEvent::Token)
                .map_err(|_| ProviderError::raised(REFUSALS.text("ended")))
        });
        Ok(Box::pin(futures_util::stream::once(answer)))
    }

    fn model(&self) -> String {
        MODEL.to_string()
    }
}

/// What the script says, by key.
pub(crate) static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/texts.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// The descriptions of this crate's record schema, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests;
