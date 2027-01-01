//! fantastic-bridge — cross-kernel comms. TWO io_bridge derivations:
//! `ws_bridge` (ws/memory) + `relay_connector` (relay-kernel router),
//! sharing one engine.
//!
//! Pairs of bridge agents forward `send` envelopes between kernels
//! over a pluggable transport. Weak binding: remote agents are
//! addressed by URL + path only; no shared Rust types across kernels.
//!
//! WS-only; the dialer owns the link. Transports:
//! - `memory`  — in-process paired channels (tests only)
//! - `ws`      — `tokio-tungstenite` client against a remote `web_ws` surface
//!   (`host` explicit). The bridge spawns nothing: an ssh tunnel is an
//!   `exec_bridge` job or devops, and the bridge dials its local end.
//!
//! (The HTTP/`web_rest` transport was removed — WS subsumes its
//! request/reply semantic and adds streaming via watch/event.)
//!
//! # Verbs
//!
//! | verb | payload | reply |
//! |---|---|---|
//! | `reflect` | none | `{id, sentence, transport, connected, host?, port?, peer_id?, pending_count, verbs, emits}` |
//! | `boot` | none | `{booted, transport}` or `{error, already}` |
//! | `shutdown` | none | `{stopped:true}` (runs the `on_delete` cascade) |
//! | `reconnect` | none | shutdown + boot (the manual redial; a dropped `ws` link redials by itself) |
//! | `forward` | `{target, payload}` | the unwrapped reply from the remote, as the call's deferred settle |
//! | `watch_remote` | `{target}` | `{ok, watching}` — stream a remote agent's emits onto this bridge's inbox |
//! | `unwatch_remote` | `{target}` | `{ok, unwatched}` |
//!
//! # Frame protocol (the dialer owns the link; calls and watches go both ways)
//!
//! Ships **raw** call frames to the remote's `web_ws`, which dispatches
//! `kernel.send` exactly like a browser frame. No peer bridge needed.
//! The frames, as the fantastic-web WS server reads them:
//!
//! ```text
//! outbound  {type:"hello", guid, leg}   — `ws_bridge` only, first, at every boot
//!                                        (`reconnect` included), when this kernel
//!                                        has a guid: the remote then reaches this
//!                                        kernel's agents as `<guid>|<agent>`
//! outbound  {type:"call",  id:corr, target, payload}
//!                                        — the far kernel judges it as the leg
//!                                        that serves it there
//! outbound  {type:"watch", src:target}  / {type:"unwatch", src:target}
//! inbound   {type:"reply", id, data}     — the far side's ACK (`{pid, status:
//!                                        "accepted"}`): the forward stays pending; a
//!                                        refusal at launch settles it
//! inbound   {type:"event", payload:{type:"settle", re, status, data, secret?}}
//!                                        — the forward's result (#795): settles the
//!                                        pending forward `re` (`secret`: dotted
//!                                        paths into `data`, noted as its reply marks)
//! inbound   {type:"event", payload:{type:"events_dropped"}}
//!                                        — the far side dropped live events of this
//!                                        connection: re-emitted on this bridge's
//!                                        inbox, so its watchers read the state again
//! inbound   {type:"error", id, error}    — read loop settles the pending forward with it
//! inbound   {type:"event", src, payload} — re-emitted (payload + `src`) on this bridge's
//!                                        inbox ONLY for a subscribed `src`, else dropped
//! inbound   {type:"call", id, target, payload} — served AS THE LEG, answered
//!                                        with the ack `{type:"reply", id, data}`,
//!                                        then the settle event, as `web_ws` answers
//! inbound   {type:"watch"|"unwatch", src} — the remote watching a local agent: the
//!                                        leg's own `watch` grant on `src`; each event of
//!                                        `src` goes back `{type:"event", src,
//!                                        payload}` until `unwatch` or the link
//!                                        drops (a refusal is `{type:"error", src, …}`)
//! ```
//!
//! Reply correlation: a frame id is `<bridge id>-<boot nonce>-<counter>` — the
//! bridge id keeps bridges apart, the nonce (minted at every boot) keeps BOOTS
//! apart. The frame id NAMES the execution on the receiver, so an id reused by a
//! restarted sender would join a settled execution there and never run.
//!
//! IDENTITY: an inbound `call` frame is served by the read loop — a task this
//! leg's own `boot` spawned — so it is sent AS THE LEG and gated as the leg (its
//! own `can` lines; the target keeps no list of callers). Whoever called on the
//! other kernel is that kernel's business; here the caller is the leg.

#![deny(missing_docs)]

use async_trait::async_trait;
use fantastic_bundle::quote_str;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::refusal::{refusal_hint, NOT_CONNECTED};
use fantastic_kernel::{AgentId, Blob, Item, Kernel};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;

pub mod record;
pub mod transport;
pub mod verbs;

#[cfg(any(test, feature = "test-support"))]
use transport::memory::MemoryTransport;
use transport::relay::{RelaySpawn, RelayTransport};
use transport::ws::WsTransport;
use transport::{BridgeTransport, TransportError};
use verbs::{CallFrame, FrameId, WatchFrame};

/// `handler_module` of the WS derivation (ws / memory transports).
pub const WS_HANDLER_MODULE: &str = "ws_bridge.tools";
/// `handler_module` of the RELAY derivation (the relay-kernel router transport).
pub const RELAY_HANDLER_MODULE: &str = "relay_connector.tools";

/// Which transport family a bundle admits — the only behavioural difference
/// between the two derivations (they share one engine, mirroring py's
/// io_bridge engine + thin ws_bridge / relay_connector derivations).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// ws / memory (the `ws_bridge` derivation).
    Ws,
    /// the relay-kernel router (`relay_connector` derivation).
    Relay,
}

impl Family {
    /// What this derivation is for — its one man text.
    fn sentence(self) -> &'static str {
        match self {
            Family::Ws => ws_man(),
            Family::Relay => relay_man(),
        }
    }
}

/// The directory watch timeout is fixed at 10 s.
const DIRECTORY_WATCH_TIMEOUT_SECS: f64 = 10.0;

/// The live bridge state of every bridge agent of one kernel, keyed by agent id: kept ON
/// that kernel ([`Kernel::extension`]), so one kernel's bridges are never another's.
#[derive(Default)]
struct Bridges(Mutex<HashMap<AgentId, Arc<BridgeState>>>);

impl Bridges {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<AgentId, Arc<BridgeState>>> {
        self.0.lock().expect("bridges poisoned")
    }
}

fn bridges(kernel: &Kernel) -> Arc<Bridges> {
    kernel.extension::<Bridges>("bridge.states")
}

/// A pending forward (#795): the `forward` execution that DEFERRED its settle. The
/// matching reply frame settles it — the reply, its raw chunk AT ITS SLOT of the
/// reply (`["bytes"]` for a `read_stream` forward, `["x.y"]` for a peer that
/// answered at the key `"x.y"`; none for a text reply) and the frame's `secret`
/// marks. Nothing waits for it: the forward's handler has returned, and the call's
/// own deadline (its `ps` row, `cancel`) bounds it.
type PendingReply = fantastic_kernel::Deferred;

/// Settle one pending forward with the far side's answer, as a handler's reply
/// would settle: a refusal-shaped answer is `errored`. A forward that already ended
/// (its deadline, a cancel) takes nothing.
fn settle_forward(
    kernel: &Kernel,
    d: PendingReply,
    reply: Value,
    body: Option<Blob>,
    marks: Vec<String>,
) {
    let status = if fantastic_kernel::is_refused(&reply) {
        fantastic_kernel::Status::Errored
    } else {
        fantastic_kernel::Status::Completed
    };
    let out = fantastic_kernel::Outcome::new(Some(d.pid()), status, reply)
        .with_body(body)
        .with_secret(marks);
    kernel.settle_deferred(d.pid(), out);
}

/// Settle every pending forward of `state` with the link's end (`why`).
fn fail_pending(kernel: &Kernel, state: &BridgeState, why: &str) {
    let drained: Vec<PendingReply> = {
        let mut p = state.pending.lock().expect("pending poisoned");
        p.drain().map(|(_k, v)| v).collect()
    };
    for d in drained {
        settle_forward(
            kernel,
            d,
            json!({ "error": format!("bridge.forward: {why}") }),
            None,
            Vec::new(),
        );
    }
}

/// Per-agent bridge runtime. Cloneable through an `Arc` so the read
/// loop can hold one reference and the verb handlers can hold
/// another without lifetime gymnastics.
///
/// The fields are intentionally `pub(crate)` — outside callers
/// interact exclusively via verbs.
pub(crate) struct BridgeState {
    pub(crate) transport: Arc<dyn BridgeTransport>,
    pub(crate) transport_kind: String,
    pub(crate) read_task: AsyncMutex<Option<fantastic_kernel::TaskId>>,
    pub(crate) pending: Mutex<HashMap<String, PendingReply>>,
    /// `<bridge id>-<nonce>`, minted at every boot ([`new_corr_prefix`]), and the
    /// count under it: the frame ids of this boot's forwards.
    pub(crate) corr_prefix: String,
    pub(crate) corr_counter: AtomicU64,
    /// One `bridge_down` per boot: whoever tears the leg down first (the read
    /// loop's own exit, or a teardown that cancels it) emits it.
    pub(crate) down_emitted: std::sync::atomic::AtomicBool,
    /// The remote agents this leg SUBSCRIBED to (`watch_remote`). An inbound
    /// `event` frame is re-emitted only when its `src` is here — nothing flows
    /// until subscribed, and nothing after an unwatch.
    pub(crate) watching: Mutex<HashSet<String>>,
    /// The LOCAL agents the far side watches through this leg (an inbound
    /// `watch` frame), by the `src` it named — each with its reader and the
    /// drain that streams its events back. Dropped on `unwatch` and with the
    /// link.
    pub(crate) served: Mutex<HashMap<String, Served>>,
}

/// One local agent the far side watches through the leg.
pub(crate) struct Served {
    /// The agent watched.
    target: AgentId,
    /// The watch's own reader (`<leg>><agent>`).
    reader: AgentId,
    /// The reader's receive half: the drain forwards under its lock, and a reply
    /// flushes it first (see [`serve_inbound_call`]).
    rx: Arc<AsyncMutex<fantastic_kernel::inbox::InboxReceiver>>,
    /// The drain task, a `ps` row of the leg.
    task: fantastic_kernel::TaskId,
}

impl BridgeState {
    fn new(
        agent_id: &AgentId,
        transport: Arc<dyn BridgeTransport>,
        transport_kind: String,
        watching: HashSet<String>,
    ) -> Self {
        Self {
            transport,
            transport_kind,
            read_task: AsyncMutex::new(None),
            pending: Mutex::new(HashMap::new()),
            // this boot's correlator nonce; the count restarts under it
            corr_prefix: new_corr_prefix(agent_id),
            corr_counter: AtomicU64::new(0),
            down_emitted: std::sync::atomic::AtomicBool::new(false),
            watching: Mutex::new(watching),
            served: Mutex::new(HashMap::new()),
        }
    }

    fn pending_count(&self) -> usize {
        self.pending.lock().expect("pending poisoned").len()
    }
}

// ── bundle impl ─────────────────────────────────────────────────────

/// The WS derivation of io_bridge — ws / memory transports. Registered
/// under `ws_bridge.tools`. (Was the combined `kernel_bridge`; cloud split out.)
pub struct WsBridgeBundle;
/// The RELAY derivation of io_bridge — the relay-kernel router transport.
/// Registered under `relay_connector.tools`. Shares the engine with `WsBridgeBundle`.
pub struct RelayConnectorBundle;

/// The relay directory verbs (`relay_connector` only) — addressed to the relay's
/// own `relay` agent (`target:"relay"`), not the partner. `list_peers` is a
/// one-shot snapshot; `watch_directory` subscribes so `peer_*` events re-emit on
/// this connector's inbox; `unwatch_directory` stops it.
enum DirectoryOp {
    /// `list_peers`, with the seconds to wait for the relay's answer.
    ListPeers(f64),
    Watch,
    Unwatch,
}

impl DirectoryOp {
    fn name(&self) -> &'static str {
        match self {
            DirectoryOp::ListPeers(_) => "list_peers",
            DirectoryOp::Watch => "watch_directory",
            DirectoryOp::Unwatch => "unwatch_directory",
        }
    }
}

async fn directory_reply(
    agent_id: &AgentId,
    op: DirectoryOp,
    kernel: &Kernel,
) -> Result<Value, BundleError> {
    let state = bridges(kernel).lock().get(agent_id).cloned();
    let live = state.as_ref().filter(|s| !s.transport.closed());
    let Some(state) = live else {
        // `unwatch_directory` on a leg with no transport is simply `ok`.
        if let DirectoryOp::Unwatch = op {
            return Ok(json!({"ok": true}));
        }
        return Ok(refusal_hint(
            NOT_CONNECTED,
            REFUSALS.render("rc_not_connected", &[("op", op.name())]),
            REFUSALS.text("boot_first"),
        ));
    };
    Ok(match op {
        DirectoryOp::ListPeers(timeout) => state.transport.list_peers(timeout).await,
        // No timeout is passed here — the transport's own 10 s stands.
        DirectoryOp::Watch => {
            // The leg SUBSCRIBES to the directory as `watch_remote` does to a
            // remote agent — before asking: the read loop may hand the engine an
            // event that follows the relay's ack before this verb resumes. A
            // refusal withdraws it.
            let src = transport::relay::DIRECTORY_SRC;
            state
                .watching
                .lock()
                .expect("watching poisoned")
                .insert(src.to_string());
            let out = state
                .transport
                .watch_directory(DIRECTORY_WATCH_TIMEOUT_SECS)
                .await;
            if fantastic_kernel::refusal::error_text(&out).is_some() {
                state
                    .watching
                    .lock()
                    .expect("watching poisoned")
                    .remove(src);
            }
            out
        }
        DirectoryOp::Unwatch => {
            state
                .watching
                .lock()
                .expect("watching poisoned")
                .remove(transport::relay::DIRECTORY_SRC);
            state.transport.unwatch_directory().await
        }
    })
}

/// `set_identity` (`relay_connector` only): advertise/update this peer's directory
/// typing — `role`/`exposes` (all optional, merged over the record).
/// Persists the change so it re-announces on the next boot, then pushes it to the
/// relay live (→ `peer_updated`). Mirrors py `_set_identity`.
async fn set_identity_reply(
    agent_id: &AgentId,
    a: verbs::SetIdentity,
    kernel: &Arc<Kernel>,
) -> Value {
    let Some(state) = bridges(kernel)
        .lock()
        .get(agent_id)
        .cloned()
        .filter(|s| !s.transport.closed())
    else {
        return refusal_hint(
            NOT_CONNECTED,
            REFUSALS.text("set_identity_not_connected"),
            REFUSALS.text("boot_first"),
        );
    };
    // Merge only the provided well-known keys into the record + persist (explicit
    // null retracts a field, e.g. role:null = a plain kernel again).
    // The leg's own fields, written with `update_agent` as itself — the `updated`
    // state event is what the root loader's writer persists.
    let mut patch = serde_json::Map::new();
    if let Some(role) = a.role {
        patch.insert("role".into(), json!(role));
    }
    if let Some(exposes) = a.exposes {
        patch.insert("exposes".into(), json!(exposes));
    }
    if patch.is_empty() {
        let attrs = identity_from_meta(agent_id, kernel);
        return state.transport.set_identity(attrs).await;
    }
    // the write is a call (#795): the verb defers, and its settle pushes the identity
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    kernel
        .write_own(agent_id, patch, move |written| async move {
            let reply = if fantastic_kernel::is_refused(&written) {
                written
            } else {
                let attrs = identity_from_meta(&me, &k);
                state.transport.set_identity(attrs).await
            };
            k.settle_deferred(
                d.pid(),
                fantastic_kernel::Outcome::of_reply(Some(d.pid()), reply),
            );
        })
        .await;
    Value::Null
}

/// `forward` — the one verb that carries bytes either way: the local caller sends
/// `{type:forward, target, payload}`, a request body (if any)
/// inside the INNER payload (`Item::with_binary(["payload", …], …)` — the
/// forward payload holds the bytes there); the bridge ships a `call` frame (binary
/// when it carries that body, text otherwise) and returns `(reply, reply_body)` —
/// the reply body at its slot of the reply (`["bytes"]` for a `read_stream`
/// forward, the peer's own key otherwise), whenever the peer answered one,
/// whatever verb it was. A body anywhere else is not part of the forwarded call,
/// exactly as the inner payload would not hold it. `None`: the call frame went
/// out and the reply frame settles the call later.
async fn forward_call(
    agent_id: &AgentId,
    a: verbs::Forward,
    body: Option<Blob>,
    kernel: &Arc<Kernel>,
) -> Option<(Value, Option<Blob>)> {
    // A body INSIDE the forwarded `payload` — its path below the step `payload`.
    // One bound to the literal top-level key `payload.x` (the REST octet leg) is
    // a different key, never inside it: it sits
    // beside `payload`, not in it.
    let carried = body.and_then(|b| b.under("payload"));
    forward_core(
        kernel,
        agent_id,
        &a.target,
        Value::Object(a.payload),
        carried,
    )
    .await
}

/// The secret paths of a FORWARDED call: the forwarded payload is read through
/// the credential store's declared `set` (the only call that carries secret
/// fields), and each mark is placed under `payload.`. The caller cannot know the
/// far bundle before sending, so this is deliberate over-redaction in the
/// CALLER's records for every forwarded call that reads as a store `set`: the far
/// kernel's own record is exact. A `get`'s reply marks come back on the reply
/// frame instead. The call itself is read through the bridge's own declared
/// `forward`.
fn forward_marks(f: &verbs::Forward) -> Vec<String> {
    fantastic_credential_store::set_marks(&Value::Object(f.payload.clone()))
        .into_iter()
        .map(|m| format!("payload.{m}"))
        .collect()
}

/// What the bundle is for — its one short man text (ws_bridge).
fn ws_man() -> &'static str {
    REFUSALS.text("ws_man")
}

/// What the bundle is for — its one short man text (relay_connector).
fn relay_man() -> &'static str {
    REFUSALS.text("relay_man")
}

/// The ONE handler both derivations share: the verbs every leg answers are written
/// once here; a derivation adds only its own arms (`|agent, kernel| { arms }`), and
/// names its verb module (`ws` / `relay`), its bundle name and man text, and its family.
macro_rules! bridge_handler {
    ($ty:ident, $m:ident, $name:literal, $man:expr, $family:expr, |$agent:ident, $kern:ident| { $($extra:tt)* }) => {
        #[async_trait]
        impl Handler for $ty {
            type Call = verbs::$m::Call;

            fn name(&self) -> &str {
                $name
            }

            fn man(&self) -> &'static str {
                $man
            }

            fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
                verbs::$m::VERBS
            }

            fn record(&self) -> &'static fantastic_kernel::RecordDecl {
                &record::$m::RECORD
            }

            /// [`forward_marks`] of a `forward` call; every other verb carries none.
            fn payload_secret(&self, payload: &Value) -> Vec<String> {
                use fantastic_kernel::verbs::Parse;
                match verbs::$m::Call::parse($name, payload, &[]) {
                    Ok(verbs::$m::Call::Forward(f)) => forward_marks(&f),
                    _ => Vec::new(),
                }
            }

            /// The JSON half of [`Self::handle_binary`] — a `forward` reply body is not carried.
            async fn handle(
                &self,
                agent_id: &AgentId,
                call: Self::Call,
                kernel: &Arc<Kernel>,
            ) -> Result<Reply, BundleError> {
                Ok(self.handle_binary(agent_id, call, None, kernel).await?.0)
            }

            async fn handle_binary(
                &self,
                $agent: &AgentId,
                call: Self::Call,
                body: Option<Blob>,
                $kern: &Arc<Kernel>,
            ) -> Result<(Reply, Option<Blob>), BundleError> {
                let family = $family;
                let reply = match call {
                    verbs::$m::Call::Reflect(_) => reflect_reply(family, $agent, $kern),
                    verbs::$m::Call::Boot(_) => match boot_call(family, $agent, $kern, false).await {
                        Some(v) => v,
                        // deferred: the dial's steps settle the call
                        None => return Ok((None, None)),
                    },
                    verbs::$m::Call::Shutdown(_) => Value::Null,
                    verbs::$m::Call::Reconnect(_) => match boot_call(family, $agent, $kern, true).await {
                        Some(v) => v,
                        None => return Ok((None, None)),
                    },
                    verbs::$m::Call::Forward(a) => {
                        return Ok(match forward_call($agent, a, body, $kern).await {
                            Some((v, b)) => (Some(v), b),
                            // deferred: the reply frame settles the call
                            None => (Some(Value::Null), None),
                        });
                    }
                    verbs::$m::Call::WatchRemote(a) => {
                        watch_remote_reply($agent, &a.target, "watch", $kern).await
                    }
                    verbs::$m::Call::UnwatchRemote(a) => {
                        watch_remote_reply($agent, &a.target, "unwatch", $kern).await
                    }
                    $($extra)*
                };
                Ok((Some(reply), None))
            }

            async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
                let _ = shutdown_reply(agent_id, kernel).await;
                kernel
                    .extension::<WsDialing>("bridge.ws_dialing")
                    .0
                    .lock()
                    .expect("ws dialing poisoned")
                    .remove(agent_id);
                Ok(())
            }

            /// A forward that ended before its reply came (its deadline, a
            /// `cancel`) leaves the pending table: a reply frame for it then is
            /// late and settles nothing.
            async fn on_cancel(
                &self,
                agent_id: &AgentId,
                task_id: &fantastic_kernel::TaskId,
                kernel: &Arc<Kernel>,
            ) -> Result<(), BundleError> {
                if let Some(state) = bridges(kernel).lock().get(agent_id).cloned() {
                    state
                        .pending
                        .lock()
                        .expect("pending poisoned")
                        .retain(|_, d| d.pid() != *task_id);
                }
                Ok(())
            }

            /// Shutdown frees what delete frees — declared, never a fallback.
            async fn on_shutdown(
                &self,
                agent_id: &AgentId,
                kernel: &Arc<Kernel>,
            ) -> Result<(), BundleError> {
                self.on_delete(agent_id, kernel).await
            }
        }
    };
}

bridge_handler!(
    WsBridgeBundle,
    ws,
    "ws_bridge",
    ws_man(),
    Family::Ws,
    |agent_id, kernel| {}
);

bridge_handler!(
    RelayConnectorBundle,
    relay,
    "relay_connector",
    relay_man(),
    Family::Relay,
    |agent_id, kernel| {
        verbs::relay::Call::ListPeers(a) => {
            directory_reply(agent_id, DirectoryOp::ListPeers(a.list_timeout), kernel).await?
        }
        verbs::relay::Call::WatchDirectory(_) => {
            directory_reply(agent_id, DirectoryOp::Watch, kernel).await?
        }
        verbs::relay::Call::UnwatchDirectory(_) => {
            directory_reply(agent_id, DirectoryOp::Unwatch, kernel).await?
        }
        verbs::relay::Call::SetIdentity(a) => set_identity_reply(agent_id, a, kernel).await,
    }
);

// ── the relay password (a credential_store ref, never a record field) ──

/// The credential field that holds the relay group password.
pub const RELAY_PASSWORD_FIELD: &str = "password";

/// The `read() -> password` a dial runs first — every dial, nothing cached — as a
/// STEP (#795): one `get` to the store named by the record's `credentials` for the
/// ref's `password`, pinned to the relay URL's host (the store refuses a ref bound
/// elsewhere); its settle runs the dial. The read is the connector's own call (its
/// `boot`, or the reconnect supervisor carrying its identity), gated as it. `Err`
/// names the store and the ref on any refusal or a missing field.
fn password_reader(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    relay_url: &str,
) -> transport::relay::PasswordReader {
    // The shared read: the store read, its host pin and its texts live in ai_core.
    let reader = fantastic_ai::credentials::key_reader(self_id, kernel, "relay_connector", true);
    let url = relay_url.to_string();
    Arc::new(move |next: transport::relay::PasswordNext| {
        let (reader, url) = (reader.clone(), url.clone());
        Box::pin(async move {
            reader
                .read_fields(
                    &url,
                    &[RELAY_PASSWORD_FIELD],
                    next,
                    |next, values| async move {
                        let password = values.map_err(|e| e.0).and_then(|values| {
                            values
                                .and_then(|mut v| (!v.is_empty()).then(|| v.remove(0)))
                                .ok_or_else(|| "relay_connector: no `credentials`".to_string())
                        });
                        next(password).await;
                    },
                )
                .await;
        })
    })
}

// ── meta helpers ────────────────────────────────────────────────────

fn meta_string(agent_id: &AgentId, kernel: &Kernel, key: &str) -> Option<String> {
    let agent = kernel.resolve_target(agent_id.as_str())?;
    let meta = agent.record().meta;
    meta.get(key).and_then(Value::as_str).map(str::to_string)
}

/// `<bridge id>-<12 hex>`: a fresh nonce per BOOT (6 random bytes,
/// as wide as ts's `mintPrefix`). The counter under it
/// restarts at every boot, so without the nonce a restarted sender's `<leg>-1`
/// would name an execution the receiver had already settled — the new call
/// joined to it and never run. A failure is FATAL — no second source.
pub(crate) fn new_corr_prefix(id: &AgentId) -> String {
    let mut b = [0u8; 6];
    fantastic_kernel::lifecycle::fill_random(&mut b);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{id}-{hex}")
}

/// Mint an opaque relay GUID (32 hex):
/// 16 bytes from the OS CSPRNG carrying uuid4's version
/// nibble and the RFC-4122 variant bits. A failure is FATAL — there is no
/// second source (the time+pid+counter mixer this replaced was not random).
fn mint_guid() -> String {
    let mut b = [0u8; 16];
    fantastic_kernel::lifecycle::fill_random(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Assemble the directory-attributes blob to advertise from the record's well-known
/// keys (`role`/`exposes`). Defaults are OMITTED (role=kernel / exposes=[]) so a
/// plain peer advertises nothing — the relay's own defaults stand. Opaque to the
/// relay; mirrors py `_identity_from_record`.
fn identity_from_meta(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let mut attrs = serde_json::Map::new();
    if let Some(role) = meta_string(agent_id, kernel, "role") {
        if role != "kernel" {
            attrs.insert("role".into(), Value::String(role));
        }
    }
    if let Some(exposes) = meta_value(agent_id, kernel, "exposes") {
        if exposes.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
            attrs.insert("exposes".into(), exposes);
        }
    }
    Value::Object(attrs)
}

fn meta_f64(agent_id: &AgentId, kernel: &Kernel, key: &str) -> Option<f64> {
    meta_value(agent_id, kernel, key).and_then(|v| v.as_f64())
}

fn meta_value(agent_id: &AgentId, kernel: &Kernel, key: &str) -> Option<Value> {
    let agent = kernel.resolve_target(agent_id.as_str())?;
    let meta = agent.record().meta;
    meta.get(key).cloned()
}

// ── verb implementations ────────────────────────────────────────────

fn reflect_reply(family: Family, agent_id: &AgentId, kernel: &Kernel) -> Value {
    let bridge = bridges(kernel).lock().get(agent_id).cloned();
    // the live transport's kind, else the record's `transport` as stored
    let transport_kind = match bridge.as_ref() {
        Some(b) => json!(b.transport_kind),
        None => meta_value(agent_id, kernel, "transport").unwrap_or(Value::Null),
    };
    // The transport EXISTS and is not closed. The relay leg
    // overrides it in `reflect_fields` with the LIVE socket state.
    let connected = match bridge.as_ref() {
        None => false,
        Some(b) => match family {
            Family::Relay => b.transport.is_live(),
            Family::Ws => !b.transport.closed(),
        },
    };
    let pending = bridge.as_ref().map(|b| b.pending_count()).unwrap_or(0);
    let mut out = serde_json::Map::new();
    out.insert("id".into(), json!(agent_id.as_str()));
    out.insert("sentence".into(), json!(family.sentence()));
    out.insert("transport".into(), json!(transport_kind));
    out.insert("connected".into(), json!(connected));
    out.insert("pending_count".into(), json!(pending));
    // The family's own `reflect_fields` — so these
    // land after the shared block, in their own order.
    match family {
        Family::Ws => {
            for key in ["host", "peer_id", "port"] {
                out.insert(
                    key.into(),
                    meta_value(agent_id, kernel, key).unwrap_or(Value::Null),
                );
            }
        }
        Family::Relay => {
            for key in [
                "relay_url",
                "guid",
                "partner_guid",
                "reconnect",
                "role",
                "exposes",
            ] {
                out.insert(
                    key.into(),
                    meta_value(agent_id, kernel, key).unwrap_or(Value::Null),
                );
            }
        }
    }
    Value::Object(out)
}

/// What runs with a boot's reply ([`boot_relay`]).
type BootDone = Box<dyn FnOnce(Value) -> futures_util::future::BoxFuture<'static, ()> + Send>;

/// ONE DIAL AT A TIME PER `ws` LEG (#1329), held from the check for a live link until the
/// new one is published: a `boot` that meets the leg's own redial finds that link instead
/// of making another. The far side keeps one connection per calling kernel and ends the
/// other for good. Kept ON the kernel.
#[derive(Default)]
struct WsDialing(Mutex<HashMap<AgentId, Arc<AsyncMutex<()>>>>);

fn ws_dialing(kernel: &Kernel, agent_id: &AgentId) -> Arc<AsyncMutex<()>> {
    let on_kernel = kernel.extension::<WsDialing>("bridge.ws_dialing");
    let mut legs = on_kernel.0.lock().expect("ws dialing poisoned");
    Arc::clone(legs.entry(agent_id.clone()).or_default())
}

/// `boot` / `reconnect` as a CALL: a `ws` leg's dial is its own I/O and answers now; a
/// relay leg's dial reads its password first, a STEP (#795), so the call defers and
/// its steps settle it (nothing settles in a kernel bookkeeping run: the steps run).
/// `None`: deferred.
async fn boot_call(
    family: Family,
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    reconnect: bool,
) -> Option<Value> {
    if reconnect {
        let _ = shutdown_reply(agent_id, kernel).await;
    }
    match family {
        Family::Ws => {
            let dialing = ws_dialing(kernel, agent_id);
            let _one = dialing.lock().await;
            let v = boot_ws(agent_id, kernel, HashSet::new()).await;
            // a record that names an address: the dial failed, not the leg
            if v.get("error").is_some()
                && meta_string(agent_id, kernel, "transport").as_deref() == Some("ws")
                && ws_url(agent_id, kernel).is_ok()
            {
                redial_first(agent_id, kernel).await;
            }
            Some(v)
        }
        Family::Relay => {
            let settle = fantastic_ai::steps::deferred(kernel);
            boot_relay(
                agent_id,
                kernel,
                Box::new(move |v| Box::pin(async move { settle.reply(v) })),
            )
            .await;
            None
        }
    }
}

/// What a boot is before its transport: the record's `transport` kind, or the answer
/// now (an open leg is `already`; no kind is refused).
fn boot_kind(agent_id: &AgentId, kernel: &Kernel) -> Result<String, Value> {
    // Idempotent only while the transport is OPEN — a closed leg is
    // rebuilt in place.
    if let Some(existing) = bridges(kernel).lock().get(agent_id).cloned() {
        if !existing.transport.closed() {
            return Err(json!({"already": true, "transport": existing.transport_kind}));
        }
    }
    // The record declares its `transport` (required); the builder is chosen by
    // the derivation, not by the kind.
    meta_string(agent_id, kernel, "transport")
        .ok_or_else(|| json!({"error": REFUSALS.text("no_transport")}))
}

/// A `ws` leg's `boot`, with the remote agents a dropped link was watching: the new
/// link asks the far side for each of them again, so a watcher of this leg keeps
/// receiving without subscribing anew. A plain `boot` carries none. The caller holds the
/// leg's [`ws_dialing`].
///
/// Boxed: the read loop `boot` spawns redials through this very function, and a
/// boxed `Send` future breaks the cycle the compiler would otherwise chase.
fn boot_ws<'a>(
    agent_id: &'a AgentId,
    kernel: &'a Arc<Kernel>,
    carried: HashSet<String>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
    Box::pin(async move {
        let kind = match boot_kind(agent_id, kernel) {
            Ok(k) => k,
            Err(v) => return v,
        };
        let transport: Arc<dyn BridgeTransport> = match injected_for(&kind, agent_id) {
            Some(Ok(t)) => t,
            Some(Err(refusal)) => return refusal,
            None => match build_ws_transport(agent_id, kernel).await {
                Ok(t) => t,
                Err(e) => {
                    return json!({"error": REFUSALS.render("boot_failed", &[("kind", &kind.to_string()), ("e", &e.to_string())])})
                }
            },
        };
        booted(Family::Ws, agent_id, kernel, kind, transport, carried).await
    })
}

/// The relay legs of one kernel whose boot is reading its password: what each later boot of the
/// same leg runs with the first one's answer (one dial per leg, never two). Kept ON the kernel.
#[derive(Default)]
struct RelayBooting(Mutex<HashMap<AgentId, Vec<BootDone>>>);

fn relay_booting(kernel: &Kernel) -> Arc<RelayBooting> {
    kernel.extension::<RelayBooting>("bridge.relay_booting")
}

/// A relay leg's `boot`, as STEPS (#795): the transport's eager dial reads the
/// password first (a step), and its settle builds the leg; `done` gets the reply. A
/// boot of the same leg while one is dialing gets that boot's answer (`already` when
/// it came up) once it is in.
async fn boot_relay(agent_id: &AgentId, kernel: &Arc<Kernel>, done: BootDone) {
    let kind = match boot_kind(agent_id, kernel) {
        Ok(k) => k,
        Err(v) => return done(v).await,
    };
    match injected_for(&kind, agent_id) {
        Some(Ok(t)) => {
            let v = booted(Family::Relay, agent_id, kernel, kind, t, HashSet::new()).await;
            return done(v).await;
        }
        Some(Err(refusal)) => return done(refusal).await,
        None => {}
    }
    {
        let on_kernel = relay_booting(kernel);
        let mut booting = on_kernel.0.lock().expect("relay booting poisoned");
        if let Some(joiners) = booting.get_mut(agent_id) {
            joiners.push(done);
            return;
        }
        booting.insert(agent_id.clone(), Vec::new());
    }
    let (id, k) = (agent_id.clone(), Arc::clone(kernel));
    build_relay_transport(
        agent_id,
        kernel,
        Box::new(move |built| {
            Box::pin(async move {
                let v = match built {
                    Ok(t) => booted(Family::Relay, &id, &k, kind.clone(), t, HashSet::new()).await,
                    Err(e) => json!({"error": REFUSALS.render("boot_failed", &[("kind", &kind.to_string()), ("e", &e.to_string())])}),
                };
                let joiners = relay_booting(&k)
                    .0
                    .lock()
                    .expect("relay booting poisoned")
                    .remove(&id)
                    .unwrap_or_default();
                for j in joiners {
                    let again = if v.get("error").is_none() {
                        json!({"already": true, "transport": kind})
                    } else {
                        v.clone()
                    };
                    j(again).await;
                }
                done(v).await;
            })
        }),
    )
    .await;
}

/// The leg built over its `transport`: the state published, the read loop spawned,
/// the carried watches asked again, `bridge_up` said.
fn booted<'a>(
    family: Family,
    agent_id: &'a AgentId,
    kernel: &'a Arc<Kernel>,
    kind: String,
    transport: Arc<dyn BridgeTransport>,
    carried: HashSet<String>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
    Box::pin(async move {
        let state = Arc::new(BridgeState::new(
            agent_id,
            Arc::clone(&transport),
            kind.clone(),
            carried.clone(),
        ));

        // HELLO FIRST: the far `web_ws` registers this connection as this kernel's
        // leg, so its agents reach ours as `<guid>|<agent>` — at every boot, so a
        // redial (`reconnect`) replaces the dropped connection there. A kernel with
        // no guid yet has no address to give and says nothing.
        if family == Family::Ws {
            if let Some(guid) = own_guid(kernel) {
                let hello = json!({"type": "hello", "guid": guid, "leg": agent_id.as_str()});
                if let Err(e) = transport.send_frame(hello).await {
                    transport.close().await;
                    return json!({"error": REFUSALS.render("boot_failed_hello", &[("kind", &kind.to_string()), ("e", &transport_error_text(&e))])});
                }
            }
        }

        // Spawn the read loop BEFORE we publish the state so the
        // very first inbound frame can land.
        let read_state = Arc::clone(&state);
        let read_agent = agent_id.clone();
        let read_kernel = Arc::clone(kernel);
        let read_family = family;
        // REGISTERED, AND UNDER THE LEG'S OWN IDENTITY. The read loop outlives the
        // `boot` dispatch and issues a send per inbound frame, so it is real work:
        // `spawn_task` gives it a `ps` row and a `cancel` that reaches it, and
        // carries this dispatch's sender into the fork — without it an inbound `call`
        // would reach `Kernel::launch` with `current_sender() == None`, the OPERATOR,
        // and the two-sided gate would be skipped for every frame a peer sends.
        let task_id = kernel.spawn_task(&agent_id.clone(), "read_loop", async move {
            read_loop(read_agent, read_state, read_kernel, read_family).await;
        });
        *state.read_task.lock().await = Some(task_id);

        bridges(kernel)
            .lock()
            .insert(agent_id.clone(), Arc::clone(&state));

        // The watches the dropped link held, asked for again on this one. A failed
        // send is the link dropping already: the read loop sees it and redials.
        for src in &carried {
            let _ = transport
                .send_frame(json!({"type": "watch", "src": src}))
                .await;
        }

        kernel.emit(agent_id, json!({"type": "bridge_up"})).await;
        json!({"booted": true, "transport": kind})
    })
}

/// The address a ws leg's record names — `host` explicit, nothing guessed.
fn ws_url(agent_id: &AgentId, kernel: &Kernel) -> Result<String, String> {
    let peer_id = meta_string(agent_id, kernel, "peer_id")
        .ok_or_else(|| REFUSALS.text("peer_id_required").to_string())?;
    let port = meta_value(agent_id, kernel, "port")
        .and_then(|p| p.as_u64())
        .ok_or_else(|| REFUSALS.text("port_required").to_string())?;
    let host = meta_string(agent_id, kernel, "host")
        .ok_or_else(|| REFUSALS.text("host_required").to_string())?;
    Ok(format!("ws://{host}:{port}/{peer_id}/ws"))
}

/// Build the ws transport: dial the record's address.
async fn build_ws_transport(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
) -> Result<Arc<dyn BridgeTransport>, String> {
    let url = ws_url(agent_id, kernel)?;
    WsTransport::connect(&url)
        .await
        .map(|t| t as Arc<dyn BridgeTransport>)
        .map_err(|e| transport_error_text(&e))
}

/// Build the relay transport — validates BEFORE minting
/// the guid, so a refused boot leaves no identity behind. A guid minted now is written
/// to the leg's own record first (a step, #795), and the dial follows its settle.
async fn build_relay_transport(agent_id: &AgentId, kernel: &Arc<Kernel>, next: BuiltNext) {
    let args = match relay_args(agent_id, kernel) {
        Ok(a) => a,
        Err(e) => return next(Err(e)).await,
    };
    if !args.minted {
        return dial_relay(agent_id.clone(), Arc::clone(kernel), args, next).await;
    }
    // its own field, written with `update_agent` as itself — persisted by the root
    // loader's writer off the `updated` event
    let mut patch = serde_json::Map::new();
    patch.insert("guid".to_string(), Value::String(args.guid.clone()));
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    kernel
        .write_own(agent_id, patch, move |written| async move {
            if fantastic_kernel::is_refused(&written) {
                return next(Err(
                    REFUSALS.render("guid_not_written", &[("written", &written.to_string())])
                ))
                .await;
            }
            dial_relay(me, k, args, next).await;
        })
        .await;
}

/// Dial the relay with a leg's arguments.
async fn dial_relay(agent_id: AgentId, kernel: Arc<Kernel>, a: RelayArgs, next: BuiltNext) {
    let identity = identity_from_meta(&agent_id, &kernel);
    RelayTransport::connect(
        &a.relay_url,
        &a.guid,
        password_reader(&agent_id, &kernel, &a.relay_url),
        &a.partner,
        a.reconnect,
        a.heartbeat,
        identity,
        RelaySpawn::new(&kernel, &agent_id),
        Box::new(move |t| {
            Box::pin(async move {
                next(
                    t.map(|t| t as Arc<dyn BridgeTransport>)
                        .map_err(|e| transport_error_text(&e)),
                )
                .await;
            })
        }),
    )
    .await;
}

/// What runs with a built relay transport, or why it was not built.
type BuiltNext = Box<
    dyn FnOnce(
            Result<Arc<dyn BridgeTransport>, String>,
        ) -> futures_util::future::BoxFuture<'static, ()>
        + Send,
>;

/// A relay leg's dial arguments off its record.
struct RelayArgs {
    relay_url: String,
    guid: String,
    partner: String,
    reconnect: f64,
    heartbeat: f64,
    /// The guid was minted now: it is not on the record yet.
    minted: bool,
}

/// A relay leg's dial arguments off its record, a guid minted on its first boot (not
/// written: [`build_relay_transport`] writes it).
fn relay_args(agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<RelayArgs, String> {
    let relay_url = meta_string(agent_id, kernel, "relay_url");
    let partner = meta_string(agent_id, kernel, "partner_guid");
    let (Some(relay_url), Some(partner)) = (relay_url, partner) else {
        return Err(REFUSALS.text("relay_requires").to_string());
    };
    let heartbeat =
        meta_f64(agent_id, kernel, "heartbeat").unwrap_or(crate::record::DEFAULT_HEARTBEAT_SECS);
    let reconnect =
        meta_f64(agent_id, kernel, "reconnect").unwrap_or(crate::record::DEFAULT_RECONNECT_SECS);
    // The relay password lives in a credential_store, named by `credentials`:
    // no field ⇒ the boot fails loud, before any identity is minted or anything
    // dialed.
    if meta_value(agent_id, kernel, "credentials").is_none_or(|v| v.is_null()) {
        return Err(REFUSALS.render("no_credentials", &[("agent_id", &agent_id.to_string())]));
    }
    // `guid` (our WS path) is auto-minted ONCE on first boot if absent and
    // persisted into the record, so every later hydration re-dials the SAME path;
    // an explicit guid always wins, and a minted one is never regenerated.
    let (guid, minted) = match meta_string(agent_id, kernel, "guid") {
        Some(guid) => (guid, false),
        None => (mint_guid(), true),
    };
    Ok(RelayArgs {
        relay_url,
        guid,
        partner,
        reconnect,
        heartbeat,
        minted,
    })
}

/// The bare message a transport error carries — `Display`
/// would prefix the variant; this is only the text.
fn transport_error_text(e: &TransportError) -> String {
    match e {
        TransportError::ConnectionClosed(m) | TransportError::Other(m) => m.clone(),
        TransportError::Dropped | TransportError::PartnerAbsent => e.to_string(),
    }
}

/// The read loop's tail: ONE `bridge_down` per boot, whether the loop
/// ended by itself or a teardown cancelled it.
async fn emit_bridge_down(agent_id: &AgentId, state: &Arc<BridgeState>, kernel: &Arc<Kernel>) {
    if state
        .down_emitted
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    kernel.emit(agent_id, json!({"type": "bridge_down"})).await;
}

/// This kernel's guid (the root record's), when its loader minted one.
fn own_guid(kernel: &Kernel) -> Option<String> {
    let root = kernel.root()?;
    let meta = root.record().meta;
    meta.get("guid")
        .and_then(Value::as_str)
        .filter(|g| !g.is_empty())
        .map(str::to_string)
}

async fn shutdown_reply(agent_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
    let removed = bridges(kernel).lock().remove(agent_id);
    let Some(state) = removed else {
        return json!({"stopped": true, "reason": REFUSALS.text("not_running")});
    };
    // Tear down the read task — cancelled first so the close below doesn't race
    // a frame mid-parse. Through the TABLE, not a raw abort: the task is a `ps`
    // row now, and cancelling it runs the same path an operator's `cancel`
    // would.
    if let Some(tid) = state.read_task.lock().await.take() {
        kernel.cancel_task(&tid).await;
    }
    // the cancelled loop never reaches its tail: the far side's watches go here
    drop_served(&state, kernel).await;
    state.transport.close().await;
    // The cancelled read loop never reaches its own tail —
    // this call does, so the leg still announces exactly one `bridge_down`.
    emit_bridge_down(agent_id, &state, kernel).await;
    // Reject every in-flight forward:
    // callers see a ConnectionError flavour.
    fail_pending(kernel, &state, REFUSALS.text("shut_down"));
    json!({"stopped": true})
}

/// The shared forward engine — ships a raw `call` frame (text, or binary when
/// `body` carries a request body at its path inside `inner`) to the remote's
/// web_ws, and DEFERS the call's settle (#795): the correlated reply frame settles
/// it ([`settle_forward`]), as a message to the caller; nothing waits for it here.
/// `None` once the frame is out; `Some` for an answer now (not connected, the send
/// failed). A reply body rides at its slot of the reply; errors are `{error}`.
async fn forward_core(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    target: &str,
    mut inner: Value,
    body: Option<Blob>,
) -> Option<(Value, Option<Blob>)> {
    let state = match bridges(kernel)
        .lock()
        .get(agent_id)
        .cloned()
        .filter(|s| !s.transport.closed())
    {
        Some(s) => s,
        None => {
            return Some((
                refusal_hint(
                    NOT_CONNECTED,
                    REFUSALS.text("forward_not_connected"),
                    REFUSALS.text("boot_first"),
                ),
                None,
            ))
        }
    };
    let n = state.corr_counter.fetch_add(1, Ordering::SeqCst) + 1;
    // DASH, not colon: `<agent>:<hex>` is the kernel's minted-pid namespace, and
    // a bridge correlator that borrowed it would read as a REFERENCE to an
    // execution this kernel never minted. Same reason a caller-chosen id may not
    // contain one. Fresh per forward AND per boot (the prefix's nonce), so each
    // forward is its own intent.
    let corr = format!("{}-{}", state.corr_prefix, n);
    let deferred = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return Some((refused, None)),
    };
    state
        .pending
        .lock()
        .expect("pending poisoned")
        .insert(corr.clone(), deferred);

    // The body's slot in the inner payload is `null` on the wire, in its original
    // position (`encode_frame` nulls the bytes where they sat); the kernel
    // admitted the path at launch.
    if let Some(b) = &body {
        let _ = b.place(&mut inner, Value::Null);
    }
    // Raw call frame straight to the remote's web_ws — no `forward`
    // envelope, no peer_id addressing (asymmetric).
    // The far kernel judges it as the leg that serves it there.
    let frame = json!({
        "type": "call",
        "id": corr,
        "target": target,
        "payload": inner,
    });
    let send_res = match body {
        // The request body rides raw at `["payload", …its path]` (a peer
        // reinserts it there; the inner payload's slot stays null on the wire).
        Some(b) => {
            let at = Blob::new(b.nested_in("payload"), b.bytes);
            state.transport.send_binary(frame, at).await
        }
        None => state.transport.send_frame(frame).await,
    };
    if let Err(e) = send_res {
        let d = state
            .pending
            .lock()
            .expect("pending poisoned")
            .remove(&corr);
        if let Some(d) = d {
            settle_forward(
                kernel,
                d,
                json!({"error": REFUSALS.render("forward_send_failed", &[("e", &transport_error_text(&e))])}),
                None,
                Vec::new(),
            );
        }
    }
    None
}

/// `watch_remote` / `unwatch_remote`: send `{type:"watch"|"unwatch",
/// src:target}` over the transport. Inbound `event` frames arrive via
/// the read loop and are re-emitted on this bridge agent's inbox.
async fn watch_remote_reply(
    agent_id: &AgentId,
    target: &str,
    kind: &str,
    kernel: &Kernel,
) -> Value {
    let state = match bridges(kernel)
        .lock()
        .get(agent_id)
        .cloned()
        .filter(|s| !s.transport.closed())
    {
        Some(s) => s,
        None => {
            return refusal_hint(
                NOT_CONNECTED,
                REFUSALS.render("remote_not_connected", &[("kind", &kind.to_string())]),
                REFUSALS.text("boot_first"),
            )
        }
    };
    // Held before asking: the read loop may get the far side's refusal, or an event,
    // before this verb resumes.
    let added = {
        let mut watching = state.watching.lock().expect("watching poisoned");
        if kind == "watch" {
            watching.insert(target.to_string())
        } else {
            watching.remove(target);
            false
        }
    };
    let frame = json!({ "type": kind, "src": target });
    if let Err(e) = state.transport.send_frame(frame).await {
        if added {
            state
                .watching
                .lock()
                .expect("watching poisoned")
                .remove(target);
        }
        return json!({
            "error": REFUSALS.render("remote_send_failed", &[("kind", &kind.to_string()), ("e", &transport_error_text(&e))])
        });
    }
    let key = if kind == "watch" {
        "watching"
    } else {
        "unwatched"
    };
    json!({ "ok": true, key: target })
}

// ── read loop ───────────────────────────────────────────────────────

/// Serve ONE inbound `call` frame — `{type:'call', id, target, payload}` — and
/// ship its reply `{type:'reply', id, data}`. Sent AS THE LEG: this runs in a task
/// the leg's own read loop spawned, so the kernel's `can` check judges the leg.
///
/// NOTHING WAITS (#795): the local call goes out through [`Kernel::call`] and its
/// settle — a message to the leg — ships the reply frame. `open` holds the frame
/// ids whose settle has not shipped yet, so the read loop's end can cancel them.
///
/// Over WS the remote's `web_ws` calls this kernel's agents once the leg said
/// `hello` (`<guid>|<agent>` there); the memory-paired tests and the symmetric
/// relay legs reach the same path (each read loop plays the `web_ws._on_call`
/// role).
///
/// The reply goes out AFTER every event the far side watches through this leg
/// that is already queued (the served readers are flushed under their drains'
/// locks first): a watcher never sees a call's reply overtake the events the
/// call produced.
async fn serve_inbound_call(
    state: Arc<BridgeState>,
    kernel: Arc<Kernel>,
    mut frame: Value,
    body: Option<Blob>,
    open: Arc<Mutex<HashSet<String>>>,
) {
    // a call written as its JSON text is that call
    if let Some(call) = frame.get_mut("payload") {
        fantastic_kernel::typing::object_from_text(call);
    }
    // The frame is typed once: its id, target and the call's verb come from the
    // declaration, not from reads of the raw value. A frame that is not a call of
    // that shape is answered with the refusal.
    let CallFrame {
        id: corr_id,
        target,
        payload,
    } = match serde_json::from_value::<CallFrame>(frame.clone()) {
        Ok(f) => f,
        Err(e) => {
            let id = FrameId::deserialize(&frame)
                .unwrap_or_default()
                .id
                .unwrap_or(Value::Null);
            let _ = state
                .transport
                .send_frame(json!({
                    "type": "reply",
                    "id": id,
                    "data": fantastic_kernel::verbs::unparsed("call", &e.to_string()),
                }))
                .await;
            return;
        }
    };
    let inner = payload.into_value();
    {
        // THE FRAME ID IS THE EXECUTION ID. The correlator a peer already sends
        // NAMES the execution, so a reconnect that replays its queue joins the
        // original instead of running the side effect twice. No second `execution_id`
        // field exists. A BINARY frame is the same call: its body sits at
        // `["payload", …path]` (the frame's `_binary_path`) and rides the SAME
        // batch item — pid, call/settle rows, `ps` row, dedup — on the binary
        // channel, at that path of the payload. A body the frame put anywhere else
        // is not in the payload the decoder hands the kernel.
        let mut item = Item::from_frame(
            AgentId::from(target.as_str()),
            inner,
            Some(corr_id.as_str()),
        );
        // Whatever frame asked — text or binary — the reply carries a body
        // whenever the verb answered one: the reply holds bytes at a
        // key, and the frame kind follows from that alone.
        if let Some(b) = body.and_then(|b| b.under("payload")) {
            item = item.with_binary(b.path, b.bytes);
        }
        open.lock()
            .expect("open calls poisoned")
            .insert(corr_id.clone());
        // ACK THEN SETTLE (#795), as `web_ws` answers a call frame: the `reply`
        // frame carries the ack, the settle follows as an event. A settle that
        // lands before the ack went out waits in the gate, never on the wire first.
        let gate: Arc<Mutex<(bool, Option<fantastic_kernel::Outcome>)>> = Arc::default();
        let (st, id, gone, g) = (
            Arc::clone(&state),
            corr_id.clone(),
            Arc::clone(&open),
            Arc::clone(&gate),
        );
        let ack = kernel
            .call(item, move |out| async move {
                let now = {
                    let mut g = g.lock().expect("ack gate poisoned");
                    if g.0 {
                        Some(out)
                    } else {
                        g.1 = Some(out);
                        None
                    }
                };
                if let Some(out) = now {
                    ship_settle(&st, &id, out).await;
                    gone.lock().expect("open calls poisoned").remove(&id);
                }
            })
            .await;
        let data = fantastic_io_bridge::inbound::ack_value(&ack);
        let sent = state
            .transport
            .send_held(transport::Frame::Text(
                json!({"type": "reply", "id": corr_id, "data": data}),
            ))
            .await;
        if ack.status != fantastic_kernel::Status::Accepted {
            // refused at launch: the refusal is the whole answer
            if let Err(e) = sent {
                answer_not_sent(&state, &corr_id, ack.status, &e).await;
            }
            open.lock().expect("open calls poisoned").remove(&corr_id);
            return;
        }
        let early = {
            let mut g = gate.lock().expect("ack gate poisoned");
            g.0 = true;
            g.1.take()
        };
        if let Some(out) = early {
            ship_settle(&state, &corr_id, out).await;
            open.lock().expect("open calls poisoned").remove(&corr_id);
        }
    }
}

/// Ship one served call's SETTLE — `{type: "event", payload: {type: "settle", re:
/// <frame id>, status, data, secret?}}` — after every event the far side watches
/// through this leg that is already queued.
async fn ship_settle(state: &Arc<BridgeState>, corr_id: &str, out: fantastic_kernel::Outcome) {
    let _held = flush_served(state).await;
    let mut payload = fantastic_io_bridge::inbound::settle_payload(json!(corr_id), &out);
    // the reply's own secret paths ride the settle (absent when none), as
    // `web_ws` sends them
    if !out.secret.is_empty() {
        payload["secret"] = json!(out.secret);
    }
    let mut env = json!({"type": "event", "payload": payload});
    let frame = match out.body {
        None => transport::Frame::Text(env),
        Some(reply_body) => {
            // Binary settle frame — the body rides raw at `["payload", "data", …its
            // slot]` (`…, "bytes"]` for a `read_stream` chunk), `null` there on the
            // head in its position (appended when the reply did not name the
            // slot).
            let at = Blob::new(
                Blob::new(reply_body.nested_in("data"), Vec::new()).nested_in("payload"),
                reply_body.bytes,
            );
            let _ = fantastic_bundle::path::place(&mut env, &at.path, Value::Null);
            transport::Frame::Binary(env, at)
        }
    };
    if let Err(e) = state.transport.send_held(frame).await {
        answer_not_sent(state, corr_id, out.status, &e).await;
    }
}

/// An answer whose own write failed is not sent again (the peer may never take it): the
/// caller is told so in its place, once.
async fn answer_not_sent(
    state: &Arc<BridgeState>,
    corr_id: &str,
    status: fantastic_kernel::Status,
    e: &TransportError,
) {
    let text = REFUSALS.render(
        "answer_not_sent",
        &[("status", status.as_str()), ("e", &transport_error_text(e))],
    );
    let out = fantastic_kernel::Outcome::new(
        None,
        fantastic_kernel::Status::Errored,
        fantastic_kernel::refusal(fantastic_kernel::refusal::TRANSPORT_ERROR, text),
    );
    let payload = fantastic_io_bridge::inbound::settle_payload(json!(corr_id), &out);
    let _ = state
        .transport
        .send_held(transport::Frame::Text(
            json!({"type": "event", "payload": payload}),
        ))
        .await;
}

/// Every event already queued for a watch the far side holds through this leg,
/// sent now — and the readers' locks HELD, so no drain sends after them until
/// the caller (a reply about to go out) drops the guards.
async fn flush_served(
    state: &Arc<BridgeState>,
) -> Vec<tokio::sync::OwnedMutexGuard<fantastic_kernel::inbox::InboxReceiver>> {
    let mut readers: Vec<(
        String,
        Arc<AsyncMutex<fantastic_kernel::inbox::InboxReceiver>>,
    )> = state
        .served
        .lock()
        .expect("served poisoned")
        .iter()
        .map(|(src, s)| (src.clone(), Arc::clone(&s.rx)))
        .collect();
    // one order for every settle: two that hold queues in two orders wait for each other
    readers.sort_by(|a, b| a.0.cmp(&b.0));
    let mut held = Vec::with_capacity(readers.len());
    for (src, rx) in readers {
        let mut g = rx.lock_owned().await;
        while let Some(item) = g.try_recv() {
            let _ = send_event(&state.transport, &src, item).await;
        }
        held.push(g);
    }
    held
}

/// One event of a watched local agent → `{type:"event", src, payload}` over the
/// transport; binary when it carries a body (at its path inside `payload`).
async fn send_event(
    transport: &Arc<dyn BridgeTransport>,
    src: &str,
    item: fantastic_kernel::inbox::InboxItem,
) -> Result<(), TransportError> {
    let mut env = json!({"type": "event", "src": src, "payload": item.payload});
    match item.body {
        None => transport.send_held(transport::Frame::Text(env)).await,
        Some(b) => {
            let at = Blob::new(b.nested_in("payload"), b.bytes);
            let _ = fantastic_bundle::path::place(&mut env, &at.path, Value::Null);
            transport.send_held(transport::Frame::Binary(env, at)).await
        }
    }
}

/// `{type:"error", id, src, …refusal}` — the answer to an inbound `watch` that
/// did not register (its keys flattened, as `web_ws` answers a refused watch).
async fn refuse_watch(state: &Arc<BridgeState>, id: Option<Value>, src: &str, r: &Value) {
    let mut out = Map::new();
    out.insert("type".into(), json!("error"));
    out.insert("id".into(), id.unwrap_or_else(|| json!("")));
    out.insert("src".into(), json!(src));
    if let Value::Object(m) = r {
        for (k, v) in m {
            out.insert(k.clone(), v.clone());
        }
    }
    let _ = state.transport.send_frame(Value::Object(out)).await;
}

/// Serve ONE inbound `{type:"watch", src}`: the far side asks to watch the
/// local agent `src` through this leg. The kernel's own gate AS
/// THE LEG — this runs in the leg's read loop, so the leg must hold `watch` on `src`
/// (by a line, or by position). Registered, the
/// agent's events stream back as `{type:"event", src, payload}` until `unwatch`
/// or the link drops. A refusal, or a name that is no agent, is answered with an
/// `error` frame and nothing is registered. Inline in the read loop, so a call
/// frame that follows it is served after the watch is in place.
async fn serve_watch(leg: &AgentId, state: &Arc<BridgeState>, kernel: &Arc<Kernel>, frame: &Value) {
    let WatchFrame { id, src } = WatchFrame::deserialize(frame).unwrap_or_default();
    let src = src.as_deref().unwrap_or("");
    if src.is_empty()
        || state
            .served
            .lock()
            .expect("served poisoned")
            .contains_key(src)
    {
        return;
    }
    let Some(target) = kernel.resolve_target(src) else {
        let r = fantastic_kernel::refusal(
            fantastic_kernel::refusal::UNKNOWN_AGENT,
            REFUSALS.render("watch_no_agent", &[("agent", &quote_str(src))]),
        );
        refuse_watch(state, id.clone(), src, &r).await;
        return;
    };
    // THIS WATCH'S OWN READER — registered before the watch asks for one.
    let reader = AgentId::from(format!("{leg}>{}", target.id).as_str());
    let rx = Arc::new(AsyncMutex::new(kernel.ensure_inbox(&reader)));
    let ready = kernel.ensure_inbox(&reader);
    if let Some(denial) = kernel.watch(&target.id, reader.clone()).await {
        kernel.remove_inbox(&reader);
        refuse_watch(state, id.clone(), src, &denial).await;
        return;
    }
    let task = kernel.spawn_task(leg, "watch_drain", {
        let (rx, transport, tag) = (
            Arc::clone(&rx),
            Arc::clone(&state.transport),
            src.to_string(),
        );
        async move {
            loop {
                {
                    let mut g = rx.lock().await;
                    while let Some(item) = g.try_recv() {
                        // one that did not go out is lost; the end of the link ends
                        // this task ([`drop_served`])
                        let _ = send_event(&transport, &tag, item).await;
                    }
                }
                ready.ready().await;
            }
        }
    });
    state.served.lock().expect("served poisoned").insert(
        src.to_string(),
        Served {
            target: target.id.clone(),
            reader,
            rx,
            task,
        },
    );
}

/// Give one served watch back: unwatch as the leg's reader, stop its drain,
/// drop its inbox.
async fn drop_watch(kernel: &Arc<Kernel>, served: Served) {
    kernel.unwatch(&served.target, &served.reader).await;
    kernel.cancel_task(&served.task).await;
    kernel.remove_inbox(&served.reader);
}

/// Every watch the far side held through this leg, given back — the link is
/// gone (or going).
async fn drop_served(state: &Arc<BridgeState>, kernel: &Arc<Kernel>) {
    let all: Vec<Served> = state
        .served
        .lock()
        .expect("served poisoned")
        .drain()
        .map(|(_, s)| s)
        .collect();
    for s in all {
        drop_watch(kernel, s).await;
    }
}

/// A `settle` told to this connection (`{type: "settle", re, status, data,
/// secret?}`): the result of the forward whose frame id is `re`.
#[derive(Deserialize)]
struct SettleFrame {
    #[serde(rename = "type")]
    ty: String,
    re: String,
    data: Option<Value>,
    secret: Option<Value>,
}

/// The kinds of frame a bridge's read loop serves, decoded from the frame's `type`.
/// A frame of any other kind, or one that lacks a field its kind needs, does not
/// decode and is dropped, so the loop stays robust.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Wire {
    /// A call for this leg to serve (its frame is typed when it is served).
    Call,
    /// An event for an agent this leg watches on the far side (`src`), or — with
    /// no `src` — one told to this connection: a forwarded call's `settle`, or
    /// `events_dropped`.
    Event {
        src: Option<String>,
        payload: Map<String, Value>,
    },
    /// The reply to a call this leg forwarded.
    Reply {
        id: String,
        data: Option<Value>,
        secret: Option<Value>,
    },
    /// The far side's refusal of a call this leg forwarded, or — naming the agent
    /// (`src`) — of a watch it asked for.
    Error {
        id: String,
        src: Option<String>,
        error: Option<Value>,
    },
    /// The far side asks to watch one of this leg's agents.
    Watch,
    /// The far side gives a watch back.
    Unwatch { src: String },
}

async fn read_loop(
    agent_id: AgentId,
    state: Arc<BridgeState>,
    kernel: Arc<Kernel>,
    family: Family,
) {
    // Inbound calls — one short task per `call` frame (it launches the call), and
    // the frame ids (each names its execution) whose settle has not shipped yet:
    // ended together when the loop exits so nothing keeps running into a dead
    // transport.
    let mut calls: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let open: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
    loop {
        let frame = match state.transport.recv_frame().await {
            Ok(f) => f,
            // The socket dropped under a transport that dials again by itself: the loop
            // goes on, but the answers to the forwards in flight may be lost.
            Err(TransportError::Dropped) => {
                fail_pending(&kernel, &state, REFUSALS.text("transport_closed"));
                continue;
            }
            // The relay's word that the other kernel is not there: a call to it ends now,
            // not at its deadline.
            Err(e @ TransportError::PartnerAbsent) => {
                fail_pending(&kernel, &state, &e.to_string());
                continue;
            }
            Err(_) => break,
        };
        // Normalize text/binary into (envelope, body). For a binary frame the
        // envelope holds null at the body's slot; the raw body travels here, at
        // its steps from the envelope root.
        let (frame, body) = match frame {
            transport::Frame::Text(v) => (v, None),
            transport::Frame::Binary(h, b) => (h, Some(b)),
        };
        // The frame's kind is its typed decode; a frame that is not one of the
        // known kinds, or lacks a field its kind needs, is dropped.
        let Ok(kind) = Wire::deserialize(&frame) else {
            continue;
        };
        match kind {
            Wire::Call => {
                // A TASK per call, carrying THIS loop's identity — the leg's, since
                // its own `boot` spawned the loop (`spawn_inherit`). It launches the
                // call and ends; the settle ships the reply.
                let call_state = Arc::clone(&state);
                let call_kernel = Arc::clone(&kernel);
                calls.retain(|h| !h.is_finished());
                calls.push(fantastic_kernel::spawn_inherit(serve_inbound_call(
                    call_state,
                    call_kernel,
                    frame,
                    body,
                    Arc::clone(&open),
                )));
            }
            Wire::Event { src: None, payload } => {
                // The far side dropped live events: whoever watches through this leg
                // is told where those events come.
                if payload.get("type").and_then(Value::as_str) == Some("events_dropped") {
                    kernel.emit(&agent_id, Value::Object(payload)).await;
                    continue;
                }
                // A FORWARD'S SETTLE (#795): the far side acked the call frame, and
                // its result comes as `{type: settle, re: <frame id>, status, data,
                // secret?}` on this connection; it settles the pending forward.
                let Ok(settle) = serde_json::from_value::<SettleFrame>(Value::Object(payload))
                else {
                    continue;
                };
                if settle.ty != "settle" {
                    continue;
                }
                let marks = settle
                    .secret
                    .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
                    .and_then(|m| fantastic_kernel::secret::check(&m).ok())
                    .unwrap_or_default();
                let d = state
                    .pending
                    .lock()
                    .expect("pending poisoned")
                    .remove(&settle.re);
                if let Some(d) = d {
                    // the result's body rides at `["payload", "data", …p]`: `p` in `data`
                    let at = body
                        .and_then(|b| b.under("payload"))
                        .and_then(|b| b.under("data"));
                    settle_forward(&kernel, d, settle.data.unwrap_or(Value::Null), at, marks);
                }
            }
            Wire::Event {
                src: Some(src),
                payload,
            } => {
                // The `watch_remote` RETURN half: re-emitted on the bridge's OWN
                // inbox for local watchers ONLY when its `src` is a remote agent
                // this leg subscribed to. An event nobody asked for is dropped.
                if !state
                    .watching
                    .lock()
                    .expect("watching poisoned")
                    .contains(&src)
                {
                    continue;
                }
                let mut payload = Value::Object(payload);
                payload["src"] = json!(src);
                // A BINARY event re-emits WHOLE. The envelope's `_binary_path` is
                // `["payload", …p]`; the inbox carrier wants `p`, the steps inside
                // the payload, so the body reaches a local watcher as the frame
                // the remote sent rather than a head with a hole in it.
                let item = match body.and_then(|b| b.under("payload")) {
                    Some(b) => fantastic_kernel::inbox::InboxItem::binary(payload, b),
                    None => fantastic_kernel::inbox::InboxItem::text(payload),
                };
                kernel.emit_item(&agent_id, item).await;
            }
            Wire::Reply { id, data, secret } => {
                let data = data.unwrap_or(Value::Null);
                // THE ACK (#795): the far side launched the call; its settle comes
                // later as an event. Only a refusal at launch answers here.
                if fantastic_io_bridge::inbound::is_ack(&data) {
                    continue;
                }
                // optional `secret`: dotted paths into `data` the far reply's
                // bundle marked. Malformed ⇒ none (the reply is still delivered).
                let marks = secret
                    .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
                    .and_then(|m| fantastic_kernel::secret::check(&m).ok())
                    .unwrap_or_default();
                let d = state.pending.lock().expect("pending poisoned").remove(&id);
                if let Some(d) = d {
                    // Carry the reply body alongside, at its slot of the reply
                    // (`["data", …p]` on the frame is `p` in `data`). A TEXT reply
                    // frame carried no chunk at all (`None`); a binary one carries
                    // `Some`, even when the chunk is empty. A body the frame
                    // put outside `data` is not part of the reply. The far
                    // store's reply marks are rooted at this reply: the calling
                    // kernel records it as `[secret]` there, the caller gets it
                    // whole.
                    settle_forward(&kernel, d, data, body.and_then(|b| b.under("data")), marks);
                }
            }
            Wire::Error { id, src, error } => {
                // A REFUSED `watch_remote`: forgotten, so no redial asks for it again,
                // and told on the bridge's own inbox, where its events would have come.
                let refused = src.is_some_and(|s| {
                    let mut watching = state.watching.lock().expect("watching poisoned");
                    watching.remove(&s)
                });
                if refused {
                    let mut refusal = frame;
                    if let Some(m) = refusal.as_object_mut() {
                        m.remove("id");
                    }
                    kernel.emit(&agent_id, refusal).await;
                    continue;
                }
                // The pending future RESOLVES with this value — the
                // forward returns it verbatim, with no `bridge.forward:` prefix.
                let err = fantastic_kernel::refusal::error_text(&json!({ "error": error }))
                    .unwrap_or_default();
                let d = state.pending.lock().expect("pending poisoned").remove(&id);
                if let Some(d) = d {
                    settle_forward(
                        &kernel,
                        d,
                        json!({ "error": REFUSALS.render("remote_error", &[("err", &err.to_string())]) }),
                        None,
                        Vec::new(),
                    );
                }
            }
            Wire::Watch => serve_watch(&agent_id, &state, &kernel, &frame).await,
            Wire::Unwatch { src } => {
                // NO GATE — giving a watch back (as `web_ws` leaves it ungated).
                let served = state.served.lock().expect("served poisoned").remove(&src);
                if let Some(s) = served {
                    drop_watch(&kernel, s).await;
                }
            }
        }
    }

    // Read loop exit — the transport is gone, so every in-flight inbound dispatch
    // has nowhere to send its reply. End them, then emit bridge_down + fail
    // every pending forward.
    //
    // THROUGH THE TABLE, not a raw abort: the frame id IS the execution id (the
    // pid), and a dropped dispatch frees none of what its handler holds — an AI
    // agent's pass stays `generating` for good and every later send to it hangs.
    // `cancel_task` runs the bundle's `on_cancel` (the pass is released) before it
    // stops the task, exactly as an operator's `cancel` would. The abort then
    // catches the serving task itself (its reply has nowhere to go) and a call
    // still before its dispatch (no execution yet).
    let unshipped: Vec<String> = open.lock().expect("open calls poisoned").drain().collect();
    for frame_id in &unshipped {
        if let Some(exec) = kernel.ledger.resolve_name(frame_id) {
            kernel.cancel_task(&fantastic_kernel::TaskId(exec)).await;
        }
    }
    for h in &calls {
        h.abort();
    }
    drop_served(&state, &kernel).await;
    emit_bridge_down(&agent_id, &state, &kernel).await;
    fail_pending(&kernel, &state, REFUSALS.text("transport_closed"));
    // A dialled `ws` link that dropped is dialled again. Any other end of this
    // loop is not a drop to heal: the memory transport is a test pair, and the
    // relay transport heals its own socket.
    if family == Family::Ws && state.transport_kind == "ws" {
        // A link the far side ENDED (a newer connection of this kernel replaced it) is
        // no drop: dialled again it would replace that one, and that one this, without
        // end. The leg is as before its boot.
        if state.transport.retired() {
            let on_kernel = bridges(&kernel);
            let mut live = on_kernel.lock();
            if live.get(&agent_id).is_some_and(|c| Arc::ptr_eq(c, &state)) {
                live.remove(&agent_id);
            }
            return;
        }
        redial(&agent_id, &state, &kernel).await;
    }
}

/// The first wait of the redial backoff.
const REDIAL_FIRST_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
/// The longest wait of the redial backoff.
const REDIAL_MAX_DELAY: std::time::Duration = std::time::Duration::from_secs(30);

/// The wait before redial attempt `attempt` (0 = the first, which is at once):
/// one second, doubling, up to thirty.
fn redial_delay(attempt: u32) -> std::time::Duration {
    match attempt {
        0 => std::time::Duration::ZERO,
        n => REDIAL_FIRST_DELAY
            .saturating_mul(1u32 << (n - 1).min(16))
            .min(REDIAL_MAX_DELAY),
    }
}

/// The dialing side redials the known address after a drop — the record's
/// `host`/`port`/`peer_id`, as `boot` reads them — until a link is up, waiting
/// longer after each refusal. It runs as the dropped link's own read task, so
/// `shutdown` (the verb or the agent's deletion) cancels it with that task; a
/// `reconnect` or `boot` that got there first has replaced the state, and ends it.
async fn redial(agent_id: &AgentId, dropped: &Arc<BridgeState>, kernel: &Arc<Kernel>) {
    // The reader may report the drop a moment before the socket reads as closed;
    // closing settles it, so `boot` rebuilds instead of answering `already`.
    dropped.transport.close().await;
    let watched = dropped.watching.lock().expect("watching poisoned").clone();
    let dialing = ws_dialing(kernel, agent_id);
    let mut attempt = 0u32;
    loop {
        let wait = redial_delay(attempt);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        let _one = dialing.lock().await;
        let current = bridges(kernel).lock().get(agent_id).cloned();
        if !current.is_some_and(|c| Arc::ptr_eq(&c, dropped)) {
            return;
        }
        let r = boot_ws(agent_id, kernel, watched.clone()).await;
        if r.get("error").is_none() {
            return;
        }
        attempt = attempt.saturating_add(1);
    }
}

/// A leg whose first dial failed redials as one whose link dropped ([`redial`]): its
/// state holds no link yet, and a leg already redialling keeps its own.
async fn redial_first(agent_id: &AgentId, kernel: &Arc<Kernel>) {
    let state = Arc::new(BridgeState::new(
        agent_id,
        Arc::new(transport::NoLink),
        "ws".to_string(),
        HashSet::new(),
    ));
    // it was never up: no `bridge_down`
    state.down_emitted.store(true, Ordering::SeqCst);
    {
        let on_kernel = bridges(kernel);
        let mut live = on_kernel.lock();
        if live.contains_key(agent_id) {
            return;
        }
        live.insert(agent_id.clone(), Arc::clone(&state));
    }
    let (me, k, waiting) = (agent_id.clone(), Arc::clone(kernel), Arc::clone(&state));
    let task = kernel.spawn_task(agent_id, "read_loop", async move {
        redial(&me, &waiting, &k).await;
    });
    *state.read_task.lock().await = Some(task);
}

// ── memory transport test seam ──────────────────────────────────────

/// Pending memory-transport injections keyed by the agent id that
/// will pick them up at `boot` time. The memory transport carries
/// no record-level config (a Queue can't be serialized), so tests
/// stash a paired half here and the bridge's `boot` consumes it.
#[cfg(any(test, feature = "test-support"))]
static INJECTED: std::sync::OnceLock<Mutex<HashMap<AgentId, Arc<dyn BridgeTransport>>>> =
    std::sync::OnceLock::new();

#[cfg(any(test, feature = "test-support"))]
fn injected_map() -> std::sync::MutexGuard<'static, HashMap<AgentId, Arc<dyn BridgeTransport>>> {
    INJECTED
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .expect("INJECTED poisoned")
}

#[cfg(any(test, feature = "test-support"))]
fn take_injected(agent_id: &AgentId) -> Option<Arc<dyn BridgeTransport>> {
    injected_map().remove(agent_id)
}

/// Wire two agent ids together with a paired in-process
/// [`MemoryTransport`]. After calling this, `kernel.send(vec![Item::new(<id>, /// {type:"boot"})])` on either side will pick up its half from the
/// injection table.
///
/// Test-only helper; real WS / HTTP bridges build their transport
/// from agent.yaml fields at boot time.
#[cfg(any(test, feature = "test-support"))]
pub fn inject_pair(a_id: &AgentId, b_id: &AgentId) {
    let (a, b) = MemoryTransport::pair();
    let mut map = injected_map();
    map.insert(a_id.clone(), a);
    map.insert(b_id.clone(), b);
}

/// Test seam: inject one half for `agent_id` and return the peer half
/// so a test can drive the wire directly — read what the bridge sends
/// (`recv_frame`) and push synthetic inbound frames (`send_frame`).
/// One side of a memory transport pair, with single-side injection.
#[cfg(any(test, feature = "test-support"))]
pub fn inject_one(agent_id: &AgentId) -> Arc<dyn BridgeTransport> {
    let (a, b) = MemoryTransport::pair();
    injected_map().insert(agent_id.clone(), a);
    b
}

/// The test-injected transport a `memory` record boots on; `None` for every real kind
/// (and always in a production build, where no such kind exists).
fn injected_for(kind: &str, agent_id: &AgentId) -> Option<Result<Arc<dyn BridgeTransport>, Value>> {
    #[cfg(any(test, feature = "test-support"))]
    if kind == "memory" {
        return Some(
            take_injected(agent_id)
                .ok_or_else(|| json!({"error": REFUSALS.text("memory_needs_injection")})),
        );
    }
    let _ = (kind, agent_id);
    None
}

#[cfg(test)]
mod tests;

/// The ws transport on the wire, against a peer speaking as a stock
/// websocket server does (deflate negotiation, closing handshake text).
#[cfg(test)]
#[path = "tests_ws_wire.rs"]
mod tests_ws_wire;

/// A message on a dialled socket (ws_bridge,
/// relay_connector), fragmented or not, is bounded by the one frame cap.
#[cfg(test)]
#[path = "tests_ws_message_cap.rs"]
mod tests_ws_message_cap;

/// `_binary_path` as a list of steps across a bridge (the bridge half).
#[cfg(test)]
#[path = "tests_binary_steps.rs"]
mod binary_steps;

/// Relay directory events reach the connector's inbox (the engine half).
#[cfg(test)]
#[path = "tests_relay_directory.rs"]
mod relay_directory;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
