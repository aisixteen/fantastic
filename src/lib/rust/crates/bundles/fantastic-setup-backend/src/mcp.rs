//! THE MCP AGENT OF A SETUP (`Expose MCP`, #1479): while a chat is in setup, a person's own AI
//! agent may do it over MCP. The script puts ONE `web_mcp.tools` agent under this backend and
//! names it in the record's [`FIELD`]; `fantastic mcp` connects to it while it is there, and to
//! the everyday one otherwise. What it may do is forced by the backend's own `create` line.
//!
//! IT GOES WITH THE LAST SETUP, however that ends. The chat says every end itself, by one row
//! ([`fantastic_ai::setup::END`]); this backend hears the rows of the chats it answers as any
//! watcher of a chat does, and the kernel tells it that an agent was deleted. A failed test and a
//! restart write no such row.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fantastic_ai::{helpers, setup};
use fantastic_kernel::{AgentId, Item, Kernel, SubscriberToken};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

/// The record's field that names it; not set: there is none.
pub const FIELD: &str = "mcp_setup_id";
/// The bundle it runs.
pub(crate) const BUNDLE: &str = "web_mcp.tools";
/// How many agents its client is told by name.
const NAMED: usize = 60;

/// The agent `backend`'s record names in [`FIELD`], there or not.
pub(crate) fn named(kernel: &Kernel, backend: &AgentId) -> Option<String> {
    let meta = helpers::record_meta(backend, kernel);
    let id = meta.get(FIELD)?.as_str()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// Whether a chat other than `but` is in setup with `backend`.
pub(crate) fn others(kernel: &Kernel, backend: &AgentId, but: Option<&AgentId>) -> bool {
    setup::chats_of(kernel, backend)
        .iter()
        .any(|c| Some(c) != but && setup::may_run(kernel, c))
}

/// What a client of `backend`'s MCP agent is told when it connects: what this program is, the
/// chats in setup, how to make a provider, and the agents there are.
#[must_use]
pub fn told(kernel: &Kernel, backend: &AgentId) -> String {
    let meta = helpers::record_meta(backend, kernel);
    let chats: Vec<String> = setup::chats_of(kernel, backend)
        .into_iter()
        .filter(|c| setup::runs(kernel, c))
        .map(|c| c.as_str().to_string())
        .collect();
    let mut agents: Vec<String> = kernel
        .agent_ids()
        .iter()
        .filter_map(|id| {
            let a = kernel.resolve_target(id.as_str())?;
            let bundle = crate::script::bundle_name(a.handler_module.as_deref()?);
            Some(format!("{} ({bundle})", id.as_str()))
        })
        .collect();
    agents.sort();
    let more = agents.len().saturating_sub(NAMED);
    agents.truncate(NAMED);
    let mut agents = agents.join(", ");
    if more > 0 {
        agents.push_str(&crate::TEXTS.render("mcp.more", &[("n", &more.to_string())]));
    }
    crate::script::filled(
        "mcp.text",
        &[
            ("chats", &chats.join(", ")),
            ("setup", backend.as_str()),
            ("bundles", &crate::makes(backend, &meta).join(", ")),
            (
                "store",
                meta.get("credential_store_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
            (
                "entry",
                &crate::script::entry_name("<chat>", &crate::project(kernel)),
            ),
            ("agents", &agents),
        ],
    )
}

/// What tells a follower to look again: an agent was deleted, or a chat finished its boot.
type Look = mpsc::UnboundedSender<()>;

/// The follower of each setup backend of one kernel, kept on that kernel.
#[derive(Default)]
struct Follows(Mutex<HashMap<String, (SubscriberToken, Look)>>);

fn follows(kernel: &Kernel) -> Arc<Follows> {
    kernel.extension::<Follows>("setup_backend.follows")
}

/// The reader the rows of the chats come to.
fn reader(me: &AgentId) -> AgentId {
    AgentId::from(format!("{}/chats", me.as_str()))
}

/// Start following, as `me`; a second call is a no-op. It ends with [`stop`].
pub(crate) fn start(kernel: &Arc<Kernel>, me: &AgentId) -> Look {
    let f = follows(kernel);
    let mut all = f.0.lock().expect("follows poisoned");
    if let Some((_, look)) = all.get(me.as_str()) {
        return look.clone();
    }
    let (look, mut looks) = mpsc::unbounded_channel::<()>();
    let gone = look.clone();
    let token = kernel.add_lifecycle_subscriber(Arc::new(move |ev: &Value, _body| {
        if ev["kind"] == "removed" {
            let _ = gone.send(());
        }
    }));
    all.insert(me.as_str().to_string(), (token, look.clone()));
    let mut rows = kernel.ensure_inbox(&reader(me));
    let (me, weak) = (me.clone(), Arc::downgrade(kernel));
    fantastic_kernel::spawn_inherit(async move {
        loop {
            // the chat whose setup is over: cleared, it may have begun a new one already
            let over = tokio::select! {
                row = rows.recv() => match row {
                    Some(r) if r.payload["row"]["kind"] == setup::END => {
                        r.payload["source"].as_str().map(AgentId::from)
                    }
                    Some(_) => continue,
                    None => return,
                },
                look = looks.recv() => match look {
                    Some(()) => None,
                    None => return,
                },
            };
            let Some(k) = weak.upgrade() else { return };
            unused(&k, &me, over.as_ref()).await;
        }
    });
    look
}

/// `chat` is answered by `me`: its rows are heard from here on.
pub(crate) fn hear(kernel: &Arc<Kernel>, me: &AgentId, chat: &AgentId) {
    start(kernel, me);
    fantastic_ai::memory::add_watcher(chat, kernel, reader(me).as_str(), false);
}

/// Stop following: the backend is deleted, or the kernel stops.
pub(crate) fn stop(kernel: &Arc<Kernel>, me: &AgentId) {
    let token = follows(kernel)
        .0
        .lock()
        .expect("follows poisoned")
        .remove(me.as_str());
    if let Some((token, _)) = token {
        kernel.remove_state_subscriber(token);
        kernel.remove_inbox(&reader(me));
    }
}

/// AT BOOT: an MCP agent a stopped process left behind goes, once every chat said that its setup
/// does not go on.
pub(crate) async fn booted(kernel: &Arc<Kernel>, me: &AgentId) {
    let look = start(kernel, me);
    if named(kernel, me).is_none() {
        return;
    }
    for chat in setup::chats_of(kernel, me) {
        hear(kernel, me, &chat);
        let look = look.clone();
        setup::known(&chat, kernel, move || async move {
            let _ = look.send(());
        })
        .await;
    }
    // a chat that is gone says nothing
    let _ = look.send(());
}

/// The MCP agent goes, with its clients, unless a chat other than `but` is still in setup.
async fn unused(kernel: &Arc<Kernel>, me: &AgentId, but: Option<&AgentId>) {
    let Some(id) = named(kernel, me).filter(|_| !others(kernel, me, but)) else {
        return;
    };
    let (me, k) = (me.clone(), Arc::clone(kernel));
    let gone = Item::new(
        AgentId::from("kernel"),
        json!({"type": "delete_agent", "id": id}),
    );
    kernel
        .call_then(gone, move |out| async move {
            if k.exists(&id) {
                fantastic_kernel::elog!("  [setup] {id} is not removed: {}", out.result);
                return;
            }
            let empty = Map::from_iter([(FIELD.to_string(), Value::Null)]);
            k.write_own(&me, empty, |_| async {}).await;
        })
        .await;
}
