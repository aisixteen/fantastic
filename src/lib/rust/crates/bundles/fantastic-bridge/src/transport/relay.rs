//! Relay-kernel router transport — `tokio-tungstenite` to a relay.
//!
//! The relay is itself a kernel: we dial `ws://<host>/<guid>` (subprotocol
//! `fantastic.relay.v1`, header `X-Fantastic-Auth: <group password>` checked once
//! at the WS upgrade) and reach a fixed `partner` GUID. The password is a SECRET
//! and lives only in a credential_store: the
//! transport is handed a [`PasswordReader`] and reads it before EVERY dial — one
//! call to the store, a STEP (#795): its settle runs the dial, nothing waits for the
//! store; nothing cached, a rotated password is used by the next dial. The relay routes by
//! `target` and delivers peer→peer ONE-WAY as `{type:"event", source, payload}`.
//!
//! So this transport TUNNELS the shared bridge frames: `send` wraps each frame in
//! a relay envelope `{type:"send", target:<partner>, payload:<frame>}`; `recv`
//! accepts only `{type:"event", source==partner}` and returns the inner frame.
//! PURE STREAMS via the shared codec: a control frame is a TEXT WS frame, a
//! `read_stream` chunk a BINARY WS frame `[4B len|header|body]` — raw bytes, NO
//! base64. For a binary frame the `_binary_path` is lifted one step, under the
//! envelope's `payload` (`["data", "bytes"]` → `["payload", "data", "bytes"]`).
//!
//! Resilience: the connection is SELF-HEALING. A supervisor task owns the socket
//! — on a drop it re-dials after `reconnect` seconds (default 10; `0` = one-shot)
//! and swaps in the new sink, transparently to the engine's read loop. The
//! initial dial is eager; if it fails with reconnect on, the leg still boots and
//! connects in the background. A keepalive task sends the relay's `keepalive`
//! verb to stay `green`.

use super::ws::{self, LastHeard};
use super::{BridgeTransport, Frame, TransportError};
use async_trait::async_trait;
use fantastic_io_bridge::codec::{decode_binary_frame, encode_binary_frame, BinaryFrame};
use fantastic_kernel::Blob;
use fantastic_kernel::{AgentId, Kernel};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

type WsStream = WebSocketStream<ws::Dialled>;
type WsSink = SplitSink<WsStream, Message>;
/// The one live writer, behind a lock. Generic in the sink so the bounded-write
/// path can be driven by a test sink that never completes — the stalled-peer
/// case, which must not hold this lock forever.
type SharedSinkOf<S> = Arc<Mutex<Option<S>>>;
type SharedSink = SharedSinkOf<WsSink>;
/// Whether a socket is up, told to whoever waits on it: the supervisor's pump (a failed
/// write ends the socket) and a held frame (the next socket is there).
type Up = watch::Sender<bool>;
/// The directory attributes we advertise to the relay (an opaque blob — the relay
/// stores + reflects it, never interprets it). Shared + mutable so `set_identity`
/// updates it and every reconnect re-announces the LATEST value. `Null`/`{}` ⇒ a
/// plain peer, no announce sent.
type SharedIdentity = Arc<std::sync::Mutex<Value>>;
/// Outstanding relay-LEVEL requests (the directory `call`/`watch target:relay`),
/// keyed by minted id. Distinct from the engine's partner bridge-frame correlation.
type RelayPending = Arc<std::sync::Mutex<HashMap<String, oneshot::Sender<Value>>>>;

/// The WS subprotocol the relay pairs + authenticates on.
pub const SUBPROTOCOL: &str = "fantastic.relay.v1";

/// The relay's own directory agent: a directory request is addressed `target` to
/// it, and a directory event reaches the engine as an `event` frame from `src` it
/// — so `watch_directory` subscribes the leg to it like any watched agent.
pub const DIRECTORY_SRC: &str = "relay";

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// THE LEG PINGS THE RELAY this often. The relay sends nothing by itself and answers the
/// leg's `keepalive` with nothing, so a quiet living socket and one whose relay vanished
/// without a close would look the same; the relay answers a WebSocket Ping with a Pong,
/// and that Pong is the arrival the silence limit ([`ws::SILENCE_LIMIT`]) waits for. It
/// tells that the relay is there, not that the partner is.
const PING_EVERY: Duration = Duration::from_secs(30);

/// The write DEADLINE on the relay sink.
///
/// Every write took the sink `Mutex` and then awaited `s.send(...)` with no bound.
/// When the TCP send buffer to the relay fills (the host stopped reading — a
/// partition, a wedged process), that await never returns and the lock is held
/// forever: every other forward, the keepalive, AND `close()` park behind it, so
/// the bridge agent can never be torn down. A deadline turns an unbounded stall
/// into one refusal plus a re-dial.
#[cfg(not(test))]
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// Short under test so the stalled-peer case is exercised in milliseconds.
#[cfg(test)]
const SEND_TIMEOUT: Duration = Duration::from_millis(300);

/// Write one message to the live sink under [`SEND_TIMEOUT`].
///
/// A write that fails or expires DROPS the sink (the lock is released for good, nothing
/// else parks behind the dead write) and marks the leg disconnected, which ends the
/// supervisor's pump: it re-dials instead of the whole transport wedging.
async fn send_bounded<S>(
    sink: &SharedSinkOf<S>,
    connected: &Up,
    msg: Message,
) -> Result<(), SendFail>
where
    S: SinkExt<Message> + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Display,
{
    let mut guard = sink.lock().await;
    // a socket seen to drop is none, also before its writer is taken away
    let s = match guard.as_mut() {
        Some(s) if *connected.borrow() => s,
        _ => return Err(SendFail::NotConnected),
    };
    let failed = match tokio::time::timeout(SEND_TIMEOUT, s.send(msg)).await {
        Ok(Ok(())) => return Ok(()),
        // The library's text, with no prefix of ours.
        Ok(Err(e)) => e.to_string(),
        Err(_elapsed) => {
            crate::REFUSALS.render("send_timeout", &[("timeout", &format!("{SEND_TIMEOUT:?}"))])
        }
    };
    guard.take();
    connected.send_replace(false);
    Err(SendFail::Failed(failed))
}

/// Why a bounded write did not land. The directory surface answers
/// `not_connected` and `transport_error` as DIFFERENT codes, so "no socket" and
/// "the socket refused/stalled" must not collapse into one string.
enum SendFail {
    /// There is no live sink right now (pre-boot, or mid-reconnect).
    NotConnected,
    /// A socket existed and the write failed or outran [`SEND_TIMEOUT`].
    Failed(String),
}

impl From<SendFail> for TransportError {
    fn from(f: SendFail) -> Self {
        match f {
            // `ConnectionClosed("relay_connector: not connected")`.
            SendFail::NotConnected => {
                Self::ConnectionClosed(crate::REFUSALS.text("rc_not_connected_plain").into())
            }
            SendFail::Failed(m) => Self::ConnectionClosed(m),
        }
    }
}

/// The heartbeat is the connector's OWN registered work, so it has a `ps` row
/// and a `cancel` that reaches it.
#[derive(Clone)]
pub struct RelaySpawn {
    kernel: Arc<Kernel>,
    agent_id: AgentId,
}

impl RelaySpawn {
    /// Bind the seam to one connector agent.
    #[must_use]
    pub fn new(kernel: &Arc<Kernel>, agent_id: &AgentId) -> Self {
        Self {
            kernel: Arc::clone(kernel),
            agent_id: agent_id.clone(),
        }
    }

    fn spawn<F>(&self, verb: &str, work: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.kernel.spawn_task(&self.agent_id, verb, work);
    }
}

/// Relay router transport with a self-healing connection. `send` writes to the
/// current sink (errors while mid-reconnect); `recv` pulls frames the supervisor
/// pumps across reconnects.
pub struct RelayTransport {
    partner: String,
    sink: SharedSink,
    rx: Mutex<mpsc::Receiver<Result<Frame, TransportError>>>,
    closed: Arc<AtomicBool>,
    connected: Arc<Up>,
    /// Whether a drop is dialled again (`reconnect` > 0), not the end.
    heals: bool,
    /// The supervisor's current step (it pumps the socket, then re-dials as a step).
    supervisor: Running,
    /// Fired by `close` so the registered heartbeat task ends at once.
    stop_heartbeat: Arc<tokio::sync::Notify>,
    relay_pending: RelayPending,
    relay_next_id: AtomicU64,
    identity: SharedIdentity,
    directory_watched: Arc<AtomicBool>,
}

/// What runs with the relay password once it is read: the password, or why not
/// (`Err` names the store and the ref).
pub type PasswordNext =
    Box<dyn FnOnce(Result<String, String>) -> futures_util::future::BoxFuture<'static, ()> + Send>;

/// The relay password, read at dial time, as
/// a STEP (#795): the reader sends its read and returns; the read's settle runs the
/// [`PasswordNext`] it was handed.
pub type PasswordReader =
    Arc<dyn Fn(PasswordNext) -> futures_util::future::BoxFuture<'static, ()> + Send + Sync>;

/// What runs with a dial's socket, or why there is none.
type DialNext = Box<
    dyn FnOnce(Result<WsStream, TransportError>) -> futures_util::future::BoxFuture<'static, ()>
        + Send,
>;

/// One dial: the password read at USE time, every (re)dial — a rotated password
/// reaches the relay on the next connect, and no copy outlives this call — then the
/// socket opened (the transport's own I/O); `next` gets it.
async fn dial(url: String, password: &PasswordReader, next: DialNext) {
    password(Box::new(move |token| {
        Box::pin(async move {
            let r = match token {
                Ok(t) => open_ws(&url, &t).await,
                Err(e) => Err(TransportError::Other(e)),
            };
            next(r).await;
        })
    }))
    .await;
}

/// What runs with a connect's transport, or why the eager dial of a one-shot leg
/// failed ([`RelayTransport::connect`]).
pub type ConnectNext = Box<
    dyn FnOnce(
            Result<Arc<RelayTransport>, TransportError>,
        ) -> futures_util::future::BoxFuture<'static, ()>
        + Send,
>;

/// THE network dial — the one place a relay socket opens:
/// the WS upgrade request (path GUID + subprotocol + auth header).
async fn open_ws(url: &str, token: &str) -> Result<WsStream, TransportError> {
    let mut req = url.into_client_request().map_err(|e| {
        TransportError::Other(
            crate::REFUSALS.render("relay_url", &[("url", url), ("e", &e.to_string())]),
        )
    })?;
    {
        let h = req.headers_mut();
        h.append(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_static(SUBPROTOCOL),
        );
        h.append(
            "X-Fantastic-Auth",
            HeaderValue::from_str(token).map_err(|e| {
                TransportError::Other(
                    crate::REFUSALS.render("relay_auth", &[("e", &e.to_string())]),
                )
            })?,
        );
    }
    // tokio-tungstenite's `connect_async_with_config`, over a socket that notes its arrivals
    let dial = async {
        let socket = ws::dial_heard(&req, LastHeard::new()).await?;
        tokio_tungstenite::client_async_with_config(req, socket, Some(super::ws_config())).await
    };
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, dial).await {
        Ok(Ok((stream, _resp))) => Ok(stream),
        Ok(Err(e)) => Err(TransportError::Other(
            crate::REFUSALS.render("relay_connect", &[("url", url), ("e", &e.to_string())]),
        )),
        Err(_) => Err(TransportError::Other(
            crate::REFUSALS.render("relay_connect_timeout", &[("url", url)]),
        )),
    }
}

impl RelayTransport {
    /// Dial the relay as `guid` and tunnel to `partner_guid`. `reconnect_secs` is
    /// the backoff before each re-dial (0 = one-shot: the initial dial must
    /// succeed, and a later drop is terminal). The initial dial is eager: `next` gets
    /// the transport once it was tried (its password read is a step).
    #[allow(clippy::too_many_arguments)]
    pub async fn connect(
        relay_url: &str,
        guid: &str,
        password: PasswordReader,
        partner_guid: &str,
        reconnect_secs: f64,
        heartbeat_secs: f64,
        identity: Value,
        spawn: RelaySpawn,
        next: ConnectNext,
    ) {
        let url = format!("{}/{}", relay_url.trim_end_matches('/'), guid);
        let partner = partner_guid.to_string();
        let (tx, rx) = mpsc::channel::<Result<Frame, TransportError>>(64);
        let sup = Arc::new(Sup {
            url: url.clone(),
            password: Arc::clone(&password),
            partner: partner.clone(),
            sink: Arc::new(Mutex::new(None)),
            tx,
            closed: Arc::new(AtomicBool::new(false)),
            connected: Arc::new(watch::channel(false).0),
            relay_pending: Arc::new(std::sync::Mutex::new(HashMap::new())),
            identity: Arc::new(std::sync::Mutex::new(identity)),
            directory_watched: Arc::new(AtomicBool::new(false)),
            reconnect_secs,
            spawn,
            stop: Arc::new(tokio::sync::Notify::new()),
            heartbeat_secs,
            running: Running::default(),
        });
        let t = Arc::new(Self {
            partner,
            sink: Arc::clone(&sup.sink),
            rx: Mutex::new(rx),
            closed: Arc::clone(&sup.closed),
            connected: Arc::clone(&sup.connected),
            heals: reconnect_secs > 0.0,
            supervisor: sup.running.clone(),
            stop_heartbeat: Arc::clone(&sup.stop),
            relay_pending: Arc::clone(&sup.relay_pending),
            relay_next_id: AtomicU64::new(0),
            identity: Arc::clone(&sup.identity),
            directory_watched: Arc::clone(&sup.directory_watched),
        });
        // Eager first dial. On success seed the initial source; on failure with
        // reconnect off, fail the boot; otherwise heal in the background.
        dial(
            url,
            &password,
            Box::new(move |dialed| {
                Box::pin(async move {
                    let initial = match dialed {
                        Ok(stream) => {
                            let heard = stream.get_ref().last();
                            let (s, source) = stream.split();
                            sup.up(s).await;
                            Some((source, heard))
                        }
                        Err(e) => {
                            if sup.reconnect_secs <= 0.0 {
                                return next(Err(e)).await;
                            }
                            None
                        }
                    };
                    // On socket open: the beat, then the announce — BOTH only
                    // where a socket came up. Each later reconnect repeats the pair (in
                    // `supervise`).
                    if initial.is_some() {
                        sup.beat();
                    }
                    send_announce(&sup.sink, &sup.connected, &sup.identity).await;
                    // THE CONNECTOR'S OWN WORK: the supervisor carries the connector's
                    // identity (`spawn_inherit`) — every re-dial's password read is the
                    // connector's call, gated as it. A failed eager dial re-dials AT ONCE.
                    let dial_now = initial.is_none();
                    supervise(sup, initial, dial_now);
                    next(Ok(t)).await;
                })
            }),
        )
        .await;
    }

    /// Send a relay-LEVEL frame to the directory (`target:"relay"` + a minted id)
    /// and await the correlated `{type:"reply", id, data}`. Bypasses the partner
    /// tunnel. Returns an error object if disconnected / timed out.
    async fn relay_request(&self, mut frame: Value, timeout_s: f64) -> Value {
        // No socket ⇒ `not_connected` BEFORE an id is spent; then the id
        // counter is bumped and the id is `dir_{n}` — the first id is `dir_1`.
        if self.sink.lock().await.is_none() {
            return json!({"error": crate::REFUSALS.text("rc_not_connected_plain"),"reason":"not_connected"});
        }
        let id = format!(
            "dir_{}",
            self.relay_next_id.fetch_add(1, Ordering::SeqCst) + 1
        );
        frame["id"] = json!(id);
        frame["target"] = json!("relay");
        let (tx, rx) = oneshot::channel::<Value>();
        self.relay_pending
            .lock()
            .expect("relay_pending poisoned")
            .insert(id.clone(), tx);
        if let Err(fail) = send_bounded(
            &self.sink,
            &self.connected,
            Message::Text(fantastic_io_bridge::codec::encode_frame(&frame)),
        )
        .await
        {
            self.relay_pending.lock().unwrap().remove(&id);
            return match fail {
                SendFail::NotConnected => {
                    json!({"error": crate::REFUSALS.text("rc_not_connected_plain"),"reason":"not_connected"})
                }
                SendFail::Failed(m) => {
                    json!({"error": crate::REFUSALS.render("directory_send_failed", &[("m", &m)]),
                           "reason":"transport_error"})
                }
            };
        }
        match tokio::time::timeout(Duration::from_secs_f64(timeout_s), rx).await {
            Ok(Ok(v)) => v,
            _ => {
                self.relay_pending.lock().unwrap().remove(&id);
                json!({
                    "error": crate::REFUSALS.render(
                        "directory_timeout",
                        &[("secs", &fantastic_bundle::py_float_repr(timeout_s))],
                    ),
                    "reason": "timeout"
                })
            }
        }
    }

    /// A usable socket exists right now.
    pub fn is_live(&self) -> bool {
        !self.closed.load(Ordering::SeqCst) && *self.connected.borrow()
    }

    /// One bridge frame as it goes to `partner`: the relay envelope `{type:"send",
    /// target:<partner>, payload:<frame>}`, TEXT, or BINARY with the body's slot one
    /// step down under `payload`.
    fn tunnel(&self, frame: Frame) -> Message {
        let env = |payload: Value| json!({"type":"send","target":self.partner,"payload":payload});
        match frame {
            // The text half of `encode_frame`.
            Frame::Text(v) => Message::Text(fantastic_io_bridge::codec::encode_frame(&env(v))),
            Frame::Binary(h, body) => Message::Binary(encode_binary_frame(
                &env(h),
                &body.nested_in("payload"),
                &body.bytes,
            )),
        }
    }
}

/// Pump one WS source until it ends, until a failed write ended the socket (`connected`
/// false), or until the relay was silent for the limit: the pump pings it every
/// [`PING_EVERY`] and its pongs are heard, so only a relay that is gone is that silent.
/// Classifies each frame: a relay-level
/// `reply` resolves a pending directory request; a `source:"relay"` event is
/// surfaced as a bridge `event` (the engine re-emits it on the connector inbox);
/// a `source:partner` delivery is unwrapped to the inner bridge frame.
async fn pump(mut source: SplitStream<WsStream>, heard: &LastHeard, sup: &Sup) {
    let (partner, relay_pending, tx, connected) =
        (&sup.partner, &sup.relay_pending, &sup.tx, &*sup.connected);
    let mut up = connected.subscribe();
    // under a test's short limit the pings keep their place inside it
    let limit = ws::silence_limit(&sup.url);
    let every = PING_EVERY.mul_f64(limit.as_secs_f64() / ws::SILENCE_LIMIT.as_secs_f64());
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // the ping being written: reading goes on beside it
    let mut pinging: Option<futures_util::future::BoxFuture<'_, ()>> = None;
    loop {
        let msg = tokio::select! {
            // what has arrived is read before the silence is judged
            biased;
            () = async { let _ = up.wait_for(|up| !*up).await; } => break,
            msg = source.next() => msg,
            // the relay went silent: the socket is lost, as on a drop
            () = heard.silent_for(limit) => break,
            () = async { if let Some(w) = pinging.as_mut() { w.await } }, if pinging.is_some() => {
                pinging = None;
                continue;
            }
            _ = ping.tick(), if pinging.is_none() => {
                pinging = Some(Box::pin(async {
                    let _ = send_bounded(&sup.sink, connected, Message::Ping(Vec::new())).await;
                }));
                continue;
            }
        };
        let Some(msg) = msg else { break };
        let frame = match msg {
            // STRICT: `decode_frame` → `io_bridge.loads`.
            Ok(Message::Text(t)) => match fantastic_io_bridge::codec::loads(&t) {
                Ok(env) if says_absent(&env, partner) => {
                    if tx.send(Err(TransportError::PartnerAbsent)).await.is_err() {
                        return;
                    }
                    None
                }
                Ok(env) => classify_text(env, partner, relay_pending),
                Err(_) => None,
            },
            // Binary frames are partner stream chunks only (directory events are text).
            Ok(Message::Binary(b)) => match decode_binary_frame(&b) {
                Ok(f) => unwrap_binary(f, partner),
                Err(_) => None,
            },
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => continue, // ping/pong handled by tungstenite
        };
        if let Some(f) = frame {
            if tx.send(Ok(f)).await.is_err() {
                return;
            }
            // while the engine took its time no ping went out: that was not the relay's silence
            heard.now();
        }
    }
}

/// Whether the relay says that `partner` is not connected to it, or no more: what was sent to
/// it gets no answer.
fn says_absent(env: &Value, partner: &str) -> bool {
    env["type"] == "error" && env["reason"] == "no_connection" && env["target"] == partner
}

/// A relay envelope, typed once: the two kinds the connector reads.
#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RelayEnv {
    Reply {
        id: Option<String>,
        data: Option<Value>,
    },
    Event {
        source: Option<String>,
        payload: Option<Value>,
    },
}

/// Classify a text relay frame. Resolves a directory `reply` (side effect, no
/// frame); surfaces a `source:"relay"` event as `{type:"event", src:"relay",
/// payload}`; unwraps a `source:partner` delivery. Returns None for anything else.
fn classify_text(env: Value, partner: &str, relay_pending: &RelayPending) -> Option<Frame> {
    match serde_json::from_value::<RelayEnv>(env).ok()? {
        RelayEnv::Reply { id, data } => {
            if let Some(id) = id {
                if let Some(tx) = relay_pending
                    .lock()
                    .expect("relay_pending poisoned")
                    .remove(&id)
                {
                    let data = data.filter(|v| !v.is_null()).unwrap_or_else(|| json!({}));
                    let _ = tx.send(data);
                }
            }
            None
        }
        // ANY event is skipped whose payload is not a dict, directory included.
        RelayEnv::Event { payload, .. } if !payload.as_ref().is_some_and(Value::is_object) => None,
        // Directory event → an `event` from the directory, which the engine
        // re-emits on the connector inbox while `watch_directory` holds it in
        // the leg's `watching`.
        RelayEnv::Event {
            source: Some(s),
            payload,
        } if s == DIRECTORY_SRC => Some(Frame::Text(json!({
            "type": "event",
            "src": DIRECTORY_SRC,
            "payload": payload.unwrap_or(Value::Null),
        }))),
        // Partner tunnel delivery → the inner bridge frame.
        RelayEnv::Event {
            source: Some(s),
            payload,
        } if s == partner => Some(Frame::Text(payload.unwrap_or(Value::Null))),
        _ => None,
    }
}

/// The supervisor's current step: what `close` aborts.
#[derive(Clone, Default)]
struct Running(Arc<std::sync::Mutex<Option<JoinHandle<()>>>>);

impl Running {
    /// The step `h` runs now.
    fn set(&self, h: JoinHandle<()>) {
        *self.0.lock().expect("supervisor poisoned") = Some(h);
    }

    /// The running step, taken (to abort it).
    fn take(&self) -> Option<JoinHandle<()>> {
        self.0.lock().expect("supervisor poisoned").take()
    }

    /// Whether no step runs (it was taken by `close`).
    #[cfg(test)]
    fn is_none(&self) -> bool {
        self.0.lock().expect("supervisor poisoned").is_none()
    }
}

/// What the supervisor's steps share.
struct Sup {
    url: String,
    password: PasswordReader,
    partner: String,
    sink: SharedSink,
    tx: mpsc::Sender<Result<Frame, TransportError>>,
    closed: Arc<AtomicBool>,
    connected: Arc<Up>,
    relay_pending: RelayPending,
    identity: SharedIdentity,
    /// Whether the leg watches the relay's directory: asked for again on every redial.
    directory_watched: Arc<AtomicBool>,
    reconnect_secs: f64,
    spawn: RelaySpawn,
    stop: Arc<tokio::sync::Notify>,
    heartbeat_secs: f64,
    running: Running,
}

impl Sup {
    /// A socket came up: its writer in place and said so under the one lock, so a write
    /// that fails on it is never overwritten by an older "up".
    async fn up(&self, s: WsSink) {
        let mut sink = self.sink.lock().await;
        *sink = Some(s);
        self.connected.send_replace(true);
    }

    /// The beat of a socket that came up.
    fn beat(&self) {
        start_heartbeat(
            &self.spawn,
            &self.sink,
            &self.closed,
            &self.connected,
            &self.stop,
            self.heartbeat_secs,
        );
    }

    /// Terminal: the engine's read loop is told the connection closed.
    async fn finish(&self) {
        self.connected.send_replace(false);
        *self.sink.lock().await = None;
        let _ = self
            .tx
            .send(Err(TransportError::ConnectionClosed(
                crate::REFUSALS.text("relay_closed").into(),
            )))
            .await;
    }
}

/// THE CONNECTION SUPERVISOR, as STEPS (#795): pump the current source; on a drop,
/// re-dial after the backoff — the dial's password read is a step, and its socket
/// starts the next pump. Terminal on explicit close (or one-shot drop) — pushes
/// ConnectionClosed so `recv_frame` (the engine read loop) ends. `dial_now`: a failed
/// EAGER dial re-dials AT ONCE (`recv()` finds no socket and
/// the reconnect dials before any sleep) — the backoff only follows a failure or a
/// drop.
fn supervise(
    sup: Arc<Sup>,
    source: Option<(SplitStream<WsStream>, Arc<LastHeard>)>,
    dial_now: bool,
) {
    let running = sup.running.clone();
    // the step is known as the running one before it does anything
    let (go, gate) = oneshot::channel::<()>();
    let h = fantastic_kernel::spawn_inherit(async move {
        let _ = gate.await;
        if let Some((source, heard)) = source {
            pump(source, &heard, &sup).await;
            sup.connected.send_replace(false);
            *sup.sink.lock().await = None;
            if sup.reconnect_secs <= 0.0 {
                return sup.finish().await; // one-shot: a drop is terminal.
            }
            // the engine settles what it sent on this socket: the answers may be lost
            let _ = sup.tx.send(Err(TransportError::Dropped)).await;
        }
        if sup.closed.load(Ordering::SeqCst) {
            return sup.finish().await;
        }
        if !dial_now {
            tokio::time::sleep(Duration::from_secs_f64(sup.reconnect_secs.max(0.0))).await;
        }
        if sup.closed.load(Ordering::SeqCst) {
            return sup.finish().await;
        }
        let (url, password) = (sup.url.clone(), Arc::clone(&sup.password));
        dial(
            url,
            &password,
            Box::new(move |dialed| {
                Box::pin(async move {
                    if sup.closed.load(Ordering::SeqCst) {
                        return sup.finish().await;
                    }
                    match dialed {
                        Ok(stream) => {
                            let heard = stream.get_ref().last();
                            let (s, source) = stream.split();
                            sup.up(s).await;
                            // On socket open again: re-beat, then re-advertise and
                            // watch the directory again (the relay drops our state on
                            // disconnect).
                            sup.beat();
                            send_announce(&sup.sink, &sup.connected, &sup.identity).await;
                            if sup.directory_watched.load(Ordering::SeqCst) {
                                let watch = fantastic_io_bridge::codec::encode_frame(
                                    &json!({"type": "watch", "target": DIRECTORY_SRC}),
                                );
                                let _ =
                                    send_bounded(&sup.sink, &sup.connected, Message::Text(watch))
                                        .await;
                            }
                            supervise(sup, Some((source, heard)), false);
                        }
                        Err(_) if sup.reconnect_secs <= 0.0 => sup.finish().await,
                        Err(_) => supervise(sup, None, false),
                    }
                })
            }),
        )
        .await;
    });
    running.set(h);
    let _ = go.send(());
}

/// Advertise our directory attributes to the relay (`{type:"announce", attrs,
/// target:"relay"}`, fire-and-forget). No-op when the blob is empty (a plain peer)
/// or when no socket is live (the next reconnect re-announces).
async fn send_announce(sink: &SharedSink, connected: &Up, identity: &SharedIdentity) {
    let attrs = identity.lock().expect("identity poisoned").clone();
    let empty = match &attrs {
        Value::Object(m) => m.is_empty(),
        _ => true,
    };
    if empty {
        return;
    }
    let text = fantastic_io_bridge::codec::encode_frame(
        &json!({"type": "announce", "attrs": attrs, "target": "relay"}),
    );
    let _ = send_bounded(sink, connected, Message::Text(text)).await;
}

/// Send the relay's no-reply `keepalive` verb every `HEARTBEAT_SECS` while
/// connected, refreshing the peer's `last_seen` so it stays `green`.
/// Cancel whatever beat is running, then spawn a new
/// one — and `heartbeat <= 0` means OFF. Called from the socket-open path ONLY:
/// it starts on socket open, so a leg whose dial failed carries no
/// heartbeat task and no `relay_heartbeat` row in `ps`.
fn start_heartbeat(
    spawn: &RelaySpawn,
    sink: &SharedSink,
    closed: &Arc<AtomicBool>,
    connected: &Arc<Up>,
    stop: &Arc<tokio::sync::Notify>,
    every_secs: f64,
) {
    if every_secs <= 0.0 {
        return;
    }
    // The running beat is cancelled before it is replaced — one beat per transport.
    stop.notify_waiters();
    spawn.spawn(
        "relay_heartbeat",
        heartbeat_loop(
            Arc::clone(sink),
            Arc::clone(closed),
            Arc::clone(connected),
            Arc::clone(stop),
            every_secs,
        ),
    );
}

async fn heartbeat_loop(
    sink: SharedSink,
    closed: Arc<AtomicBool>,
    connected: Arc<Up>,
    stop: Arc<tokio::sync::Notify>,
    every_secs: f64,
) {
    // The keepalive frame carries a space after the colon.
    let beat = fantastic_io_bridge::codec::encode_frame(&json!({"type": "keepalive"}));
    let period = Duration::from_secs_f64(every_secs);
    loop {
        tokio::select! {
            () = tokio::time::sleep(period) => {}
            () = stop.notified() => return,
        }
        if closed.load(Ordering::SeqCst) {
            return;
        }
        if !*connected.borrow() {
            continue;
        }
        let _ = send_bounded(&sink, &connected, Message::Text(beat.clone())).await;
    }
}

/// A binary relay event from our partner → the inner bridge frame: its body one
/// step down, the envelope's `["payload", …p]` becoming the inner frame's `p`.
/// A delivery whose `payload` is not an object is skipped; a body that did not sit inside it is not part of
/// the inner frame, which is then a plain envelope.
fn unwrap_binary(f: BinaryFrame, partner: &str) -> Option<Frame> {
    let BinaryFrame { head, path, body } = f;
    let Ok(RelayEnv::Event {
        source: Some(source),
        payload: Some(inner),
    }) = serde_json::from_value::<RelayEnv>(head)
    else {
        return None;
    };
    if source != partner || !inner.is_object() {
        return None;
    }
    Some(
        match path.and_then(|p| Blob::new(p, body).under("payload")) {
            Some(b) => Frame::Binary(inner, b),
            None => Frame::Text(inner),
        },
    )
}

#[async_trait]
impl BridgeTransport for RelayTransport {
    async fn send_frame(&self, frame: Value) -> Result<(), TransportError> {
        let msg = self.tunnel(Frame::Text(frame));
        send_bounded(&self.sink, &self.connected, msg)
            .await
            .map_err(TransportError::from)
    }

    async fn send_binary(&self, header: Value, body: Blob) -> Result<(), TransportError> {
        let msg = self.tunnel(Frame::Binary(header, body));
        send_bounded(&self.sink, &self.connected, msg)
            .await
            .map_err(TransportError::from)
    }

    /// Waits for a socket, then writes once: a frame whose own write ended the socket (the
    /// relay does not take it, or too slowly) would end every next one too. `close` ends
    /// the wait.
    async fn send_held(&self, frame: Frame) -> Result<(), TransportError> {
        let msg = self.tunnel(frame);
        let mut up = self.connected.subscribe();
        loop {
            let fail = match send_bounded(&self.sink, &self.connected, msg.clone()).await {
                Ok(()) => return Ok(()),
                Err(fail) => fail,
            };
            let closed = || self.closed.load(Ordering::SeqCst);
            if matches!(fail, SendFail::Failed(_))
                || !self.heals
                || closed()
                || up.wait_for(|up| *up || closed()).await.is_err()
            {
                return Err(fail.into());
            }
        }
    }

    async fn recv_frame(&self) -> Result<Frame, TransportError> {
        let mut rx = self.rx.lock().await;
        match rx.recv().await {
            Some(r) => r,
            None => Err(TransportError::ConnectionClosed(
                crate::REFUSALS.text("relay_reader_ended").into(),
            )),
        }
    }

    /// EXPLICIT close only; a transient drop is
    /// healed by `recv` (reconnect), so the leg stays alive across blips.
    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Whether the transport is live.
    fn is_live(&self) -> bool {
        RelayTransport::is_live(self)
    }

    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // ABORT FIRST, then reach for the sink. The supervisor and the heartbeat
        // both take the sink lock; with a write stalled on an unreadable peer,
        // taking it here first meant `close()` — and therefore `delete_agent` on
        // the bridge — could never return. Aborting the two owners leaves only
        // this one bounded wait.
        if let Some(h) = self.supervisor.take() {
            h.abort();
        }
        // `notify_one` (not `notify_waiters`): it STORES a permit, so a heartbeat
        // that has not parked yet still ends at its first await.
        self.stop_heartbeat.notify_one();
        {
            let mut guard = self.sink.lock().await;
            if let Some(mut s) = guard.take() {
                let _ = tokio::time::timeout(SEND_TIMEOUT, s.close()).await;
            }
        }
        // a frame held for the next socket: there is none
        self.connected.send_replace(false);
        for (_id, tx) in self.relay_pending.lock().unwrap().drain() {
            let _ = tx.send(json!({"error":"relay_connector: closed","reason":"transport_closed"}));
        }
    }

    // ── directory surface (relay-specific) ─────────────────────────

    async fn list_peers(&self, timeout_s: f64) -> Value {
        self.relay_request(
            json!({"type":"call","payload":{"type":"list_peers"}}),
            timeout_s,
        )
        .await
    }

    async fn watch_directory(&self, timeout_s: f64) -> Value {
        // held before asking, as the engine holds its side; a refusal withdraws it
        self.directory_watched.store(true, Ordering::SeqCst);
        let out = self.relay_request(json!({"type":"watch"}), timeout_s).await;
        if fantastic_kernel::refusal::error_text(&out).is_some() {
            self.directory_watched.store(false, Ordering::SeqCst);
        }
        out
    }

    async fn unwatch_directory(&self) -> Value {
        self.directory_watched.store(false, Ordering::SeqCst);
        let _ = send_bounded(
            &self.sink,
            &self.connected,
            Message::Text(fantastic_io_bridge::codec::encode_frame(
                &json!({"type":"unwatch","target":"relay"}),
            )),
        )
        .await;
        json!({"ok": true, "unwatched": "relay"})
    }

    async fn set_identity(&self, attrs: Value) -> Value {
        *self.identity.lock().expect("identity poisoned") = attrs.clone();
        send_announce(&self.sink, &self.connected, &self.identity).await;
        json!({"ok": true, "attrs": attrs})
    }
}

#[cfg(test)]
/// TESTS: [`RelayTransport::connect`] driven to its transport.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn connected(
    relay_url: &str,
    guid: &str,
    password: PasswordReader,
    partner_guid: &str,
    reconnect_secs: f64,
    heartbeat_secs: f64,
    identity: Value,
    spawn: RelaySpawn,
) -> Result<Arc<RelayTransport>, TransportError> {
    let (tx, rx) = oneshot::channel();
    RelayTransport::connect(
        relay_url,
        guid,
        password,
        partner_guid,
        reconnect_secs,
        heartbeat_secs,
        identity,
        spawn,
        Box::new(move |t| {
            Box::pin(async move {
                let _ = tx.send(t);
            })
        }),
    )
    .await;
    rx.await.expect("the connect ran its next step")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader for a relay that checks no password (the fake ones here).
    fn no_password() -> PasswordReader {
        Arc::new(|next| Box::pin(async move { next(Ok(String::new())).await }))
    }

    /// The beat starts on socket open, so a leg whose eager dial
    /// FAILED has no `relay_heartbeat` task at all — and no `ps` row for one.
    /// An unreachable relay must not carry a row
    /// (caught by the `kernel ps` wire probe).
    #[tokio::test]
    async fn a_failed_dial_starts_no_heartbeat() {
        let kernel = Arc::new(Kernel::new());
        let t = connected(
            "ws://127.0.0.1:1",
            "A",
            no_password(),
            "B",
            60.0,
            1.0,
            json!({}),
            RelaySpawn::new(&kernel, &AgentId::from("relay")),
        )
        .await
        .expect("reconnect > 0 swallows the first dial failure");
        let rows = kernel.tasks.rows();
        assert!(
            rows.iter().all(|r| r["verb"] != "relay_heartbeat"),
            "a beat was spawned with no socket: {rows:?}"
        );
        assert!(!t.is_live());
    }

    /// A failed EAGER dial is retried AT ONCE (`recv()` reconnects
    /// before any sleep), and the first directory request id is `dir_1`. The fake relay refuses the first TCP
    /// connection and serves the second; with a 60 s backoff only an immediate
    /// re-dial can come up within the test's window.
    #[tokio::test]
    async fn a_failed_eager_dial_redials_at_once_and_directory_ids_start_at_one() {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen_tx, seen_rx) = oneshot::channel::<Value>();
        let server = tokio::spawn(async move {
            let (first, _) = listener.accept().await.unwrap();
            drop(first); // the eager dial fails
            let (stream, _) = listener.accept().await.unwrap();
            #[allow(clippy::result_large_err)]
            let cb = |_req: &Request, mut resp: Response| {
                resp.headers_mut().insert(
                    "Sec-WebSocket-Protocol",
                    HeaderValue::from_static(SUBPROTOCOL),
                );
                Ok(resp)
            };
            let mut ws = tokio_tungstenite::accept_hdr_async(stream, cb)
                .await
                .unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(t) = msg {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["target"] == "relay" && v["type"] == "call" {
                        let reply = json!({"type":"reply","id":v["id"],"data":{"peers":[]}});
                        ws.send(Message::Text(reply.to_string())).await.unwrap();
                        let _ = seen_tx.send(v);
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        let kernel = Arc::new(Kernel::new());
        let t = connected(
            &format!("ws://127.0.0.1:{port}"),
            "A",
            no_password(),
            "B",
            60.0,
            0.0,
            json!({}),
            RelaySpawn::new(&kernel, &AgentId::from("relay")),
        )
        .await
        .expect("reconnect > 0 swallows the first dial failure");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while !t.is_live() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            t.is_live(),
            "the leg waited out its backoff before re-dialling"
        );
        let peers = t.list_peers(5.0).await;
        assert_eq!(peers, json!({"peers": []}), "{peers}");
        let req = seen_rx.await.expect("the directory call reached the relay");
        assert_eq!(req["id"], "dir_1");
        t.close().await;
        server.abort();
    }

    /// `send()`: no socket raises `ConnectionClosed("relay_connector: not
    /// connected")`; a failed write raises `ConnectionClosed` with the
    /// library's text and no prefix.
    #[tokio::test]
    async fn send_failure_texts_are_exact() {
        let sink: SharedSinkOf<StalledSink> = Arc::new(Mutex::new(None));
        let connected = watch::channel(false).0;
        let err = send_bounded(&sink, &connected, Message::Text("x".into()))
            .await
            .expect_err("no socket");
        match TransportError::from(err) {
            TransportError::ConnectionClosed(m) => {
                assert_eq!(m, "relay_connector: not connected");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn classify_text_routes_partner_directory_and_replies() {
        let pending: RelayPending = Arc::new(std::sync::Mutex::new(HashMap::new()));
        // partner event → the inner bridge frame.
        let bridge = json!({"type":"call","id":"A:1","target":"x","payload":{"type":"reflect"}});
        let event = json!({"type":"event","source":"B","payload": bridge.clone()});
        assert_eq!(
            classify_text(event, "B", &pending).unwrap().into_value(),
            bridge
        );
        // directory event (source:"relay") → a bridge `event` frame from the
        // directory, for the inbox.
        let dir = json!({"type":"event","source":"relay","payload":{"type":"peer_status","guid":"C","status":"yellow"}});
        let f = classify_text(dir, "B", &pending).unwrap().into_value();
        assert_eq!(
            f,
            json!({"type":"event","src":"relay","payload":{"type":"peer_status","guid":"C","status":"yellow"}})
        );
        // a foreign peer → skipped.
        assert!(classify_text(
            json!({"type":"event","source":"X","payload":{}}),
            "B",
            &pending
        )
        .is_none());
        // a relay reply → resolves the matching pending request, no frame.
        let (tx, mut rx) = oneshot::channel::<Value>();
        pending.lock().unwrap().insert("dir_0".into(), tx);
        assert!(classify_text(
            json!({"type":"reply","id":"dir_0","data":{"peers":[]}}),
            "B",
            &pending
        )
        .is_none());
        assert_eq!(rx.try_recv().unwrap(), json!({"peers":[]}));
    }

    #[test]
    fn binary_round_trips_raw_body_through_relay_envelope() {
        use fantastic_kernel::Step;
        let inner = json!({"type":"reply","id":"A:7","data":{"bytes":null}});
        let env = json!({"type":"event","source":"B","payload": inner});
        let body: Vec<u8> = (0u8..=255).collect();
        let path = vec![
            Step::from("payload"),
            Step::from("data"),
            Step::from("bytes"),
        ];
        let wire = encode_binary_frame(&env, &path, &body);
        let frame = unwrap_binary(decode_binary_frame(&wire).unwrap(), "B").unwrap();
        match frame {
            Frame::Binary(header, got) => {
                assert_eq!(got.bytes, body);
                assert_eq!(got.path, vec![Step::from("data"), Step::from("bytes")]);
                assert_eq!(header, inner);
            }
            Frame::Text(_) => panic!("expected a binary frame"),
        }
        // a LITERAL dotted key stays one step through the tunnel
        let inner = json!({"type":"call","id":"A:8","payload":{"a":{"b":"kept"},"a.b":null}});
        let env = json!({"type":"event","source":"B","payload": inner});
        let path = vec![
            Step::from("payload"),
            Step::from("payload"),
            Step::from("a.b"),
        ];
        let wire = encode_binary_frame(&env, &path, b"x");
        match unwrap_binary(decode_binary_frame(&wire).unwrap(), "B").unwrap() {
            Frame::Binary(header, got) => {
                assert_eq!(got.path, vec![Step::from("payload"), Step::from("a.b")]);
                assert_eq!(header, inner);
            }
            Frame::Text(_) => panic!("expected a binary frame"),
        }
        let foreign = BinaryFrame {
            head: json!({"type":"event","source":"C","payload":{}}),
            path: None,
            body: vec![],
        };
        assert!(unwrap_binary(foreign, "B").is_none());
    }
    // ── the stalled peer (#88) ──────────────────────────────────────

    /// A sink whose `poll_ready` never completes — the network partition where
    /// the relay stopped reading and our kernel send buffer filled. Before the
    /// deadline this parked the sink `Mutex` forever, so every other forward, the
    /// keepalive and `close()` (hence `delete_agent` on the bridge) hung on it.
    struct StalledSink;

    impl futures_util::Sink<Message> for StalledSink {
        type Error = std::io::Error;
        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Pending
        }
        fn start_send(self: std::pin::Pin<&mut Self>, _item: Message) -> Result<(), Self::Error> {
            Ok(())
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Pending
        }
        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test]
    async fn a_stalled_sink_times_out_drops_the_sink_and_marks_disconnected() {
        let sink: SharedSinkOf<StalledSink> = Arc::new(Mutex::new(Some(StalledSink)));
        let connected = watch::channel(true).0;
        let started = std::time::Instant::now();
        let err = send_bounded(&sink, &connected, Message::Text("x".into()))
            .await
            .expect_err("a stalled peer must not park the writer forever");
        assert!(
            matches!(err, SendFail::Failed(ref m) if m.contains("timed out")),
            "expected a timeout failure"
        );
        // Bounded, and by the DEADLINE — not by luck.
        assert!(
            started.elapsed() < SEND_TIMEOUT * 4,
            "{:?}",
            started.elapsed()
        );
        // The sink is DROPPED, so the lock is free for good and the supervisor
        // re-dials instead of the whole transport wedging behind one write.
        assert!(sink.lock().await.is_none(), "the dead sink was kept");
        assert!(!*connected.borrow(), "the leg still claims connected");
        // And the lock really is free: the next writer gets it immediately.
        assert!(matches!(
            send_bounded(&sink, &connected, Message::Text("y".into())).await,
            Err(SendFail::NotConnected)
        ));
    }

    /// A STALLED WRITE IS A DROP (#1329): the relay stops reading but keeps the socket
    /// open, so nothing ever ends the reading half. The write's deadline ends the
    /// connection and the supervisor dials again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stalled_write_is_redialled_while_the_old_socket_stays_open() {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        async fn accept(l: &tokio::net::TcpListener) -> WebSocketStream<tokio::net::TcpStream> {
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), l.accept())
                .await
                .expect("the leg dialled in time")
                .unwrap();
            #[allow(clippy::result_large_err)]
            let cb = |_: &Request, mut resp: Response| {
                resp.headers_mut().insert(
                    "Sec-WebSocket-Protocol",
                    HeaderValue::from_static(SUBPROTOCOL),
                );
                Ok(resp)
            };
            tokio_tungstenite::accept_hdr_async(stream, cb)
                .await
                .unwrap()
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let kernel = Arc::new(Kernel::new());
        let (t, stalled) = tokio::join!(
            connected(
                &url,
                "A",
                no_password(),
                "B",
                0.05,
                0.0,
                json!({}),
                RelaySpawn::new(&kernel, &AgentId::from("relay")),
            ),
            accept(&listener)
        );
        let t = t.expect("the eager dial");
        // `stalled` is never read: the socket's buffers fill and the write outruns its
        // deadline
        let pad = "x".repeat(8 * 1024 * 1024);
        let mut failed = false;
        for _ in 0..8 {
            if t.send_frame(json!({"pad": pad})).await.is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed, "the writes never stalled");
        let mut next = accept(&listener).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !t.is_live() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        t.send_frame(json!({"n": 1})).await.expect("it sends again");
        let got = next.next().await.unwrap().unwrap();
        assert!(got.to_text().unwrap().contains("\"n\""), "{got:?}");
        drop(stalled);
        t.close().await;
    }

    #[tokio::test]
    async fn close_returns_and_aborts_the_owners_of_the_sink_lock() {
        // `close()` aborts the supervisor and the heartbeat BEFORE taking the sink
        // lock — both take that same lock to write, so with a write stalled it
        // could otherwise never return and the bridge agent could not be deleted.
        // It then settles the directory waiters.
        let supervisor = tokio::spawn(async { std::future::pending::<()>().await });
        let stop = Arc::new(tokio::sync::Notify::new());
        let beat_stop = Arc::clone(&stop);
        let heartbeat = tokio::spawn(async move { beat_stop.notified().await });
        let (_tx, rx) = mpsc::channel::<Result<Frame, TransportError>>(1);
        let relay_pending: RelayPending = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let (dir_tx, dir_rx) = oneshot::channel::<Value>();
        relay_pending
            .lock()
            .unwrap()
            .insert("dir_1".to_string(), dir_tx);
        let t = RelayTransport {
            partner: "B".to_string(),
            sink: Arc::new(Mutex::new(None)),
            rx: Mutex::new(rx),
            closed: Arc::new(AtomicBool::new(false)),
            connected: Arc::new(watch::channel(true).0),
            heals: true,
            supervisor: {
                let r = Running::default();
                r.set(supervisor);
                r
            },
            stop_heartbeat: Arc::clone(&stop),
            relay_pending,
            relay_next_id: AtomicU64::new(0),
            identity: Arc::new(std::sync::Mutex::new(json!({}))),
            directory_watched: Arc::new(AtomicBool::new(false)),
        };
        tokio::time::timeout(Duration::from_secs(2), t.close())
            .await
            .expect("close() must return");
        assert!(t.closed.load(Ordering::SeqCst));
        assert!(t.supervisor.is_none(), "supervisor not aborted");
        assert!(
            tokio::time::timeout(Duration::from_secs(2), heartbeat)
                .await
                .is_ok(),
            "the heartbeat task must end on close"
        );
        let settled = dir_rx
            .await
            .expect("a pending directory request must settle");
        assert_eq!(settled["reason"], "transport_closed");
    }

    /// The relay's end of one accepted dial, the pairing header answered.
    async fn accepted(
        listener: &tokio::net::TcpListener,
    ) -> WebSocketStream<tokio::net::TcpStream> {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("the leg dialled in time")
            .unwrap();
        #[allow(clippy::result_large_err)]
        let cb = |_: &Request, mut resp: Response| {
            resp.headers_mut().insert(
                "Sec-WebSocket-Protocol",
                HeaderValue::from_static(SUBPROTOCOL),
            );
            Ok(resp)
        };
        tokio_tungstenite::accept_hdr_async(stream, cb)
            .await
            .unwrap()
    }

    /// A one-shot leg `A` paired with `B`, and the relay's end of its socket.
    async fn linked() -> (Arc<RelayTransport>, WebSocketStream<tokio::net::TcpStream>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let kernel = Arc::new(Kernel::new());
        let (t, relay) = tokio::join!(
            connected(
                &url,
                "A",
                no_password(),
                "B",
                0.0,
                0.0,
                json!({}),
                RelaySpawn::new(&kernel, &AgentId::from("relay")),
            ),
            accepted(&listener)
        );
        (t.expect("the eager dial"), relay)
    }

    /// A write the library refuses ends the socket: the failure is the library's own
    /// text, the writer is given up and the leg is down.
    #[tokio::test]
    async fn a_failed_write_gives_up_the_socket_with_the_librarys_text() {
        let (t, _relay) = linked().await;
        // a socket closed under the leg takes no more frames
        t.sink.lock().await.as_mut().unwrap().close().await.unwrap();
        let e = t.send_frame(json!({"n": 1})).await.unwrap_err();
        let TransportError::ConnectionClosed(e) = e else {
            panic!("{e:?}");
        };
        assert_eq!(
            e,
            "WebSocket protocol error: Sending after closing is not allowed"
        );
        assert!(!t.is_live());
        assert!(t.sink.lock().await.is_none(), "the dead writer was kept");
    }

    /// A relay that takes the connection and never answers the upgrade fails the dial at
    /// the handshake's deadline.
    #[tokio::test(start_paused = true)]
    async fn a_relay_that_never_answers_the_upgrade_times_the_dial_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/A", listener.local_addr().unwrap());
        let began = tokio::time::Instant::now();
        let e = open_ws(&url, "").await.map(drop).unwrap_err();
        let TransportError::Other(e) = e else {
            panic!("{e:?}");
        };
        assert_eq!(e, format!("relay connect {url}: timeout"));
        assert!(began.elapsed() >= HANDSHAKE_TIMEOUT);
    }

    /// A directory request with no socket is `not_connected`: before an id is spent when
    /// there is no writer, and with nothing left waiting when the drop came in between.
    #[tokio::test]
    async fn a_directory_request_without_a_socket_is_not_connected() {
        let refused = json!({"error": "relay_connector: not connected", "reason": "not_connected"});
        let (t, _relay) = linked().await;
        // the socket was seen to drop, its writer not taken away yet
        t.connected.send_replace(false);
        assert_eq!(t.list_peers(5.0).await, refused);
        assert!(t.relay_pending.lock().unwrap().is_empty());
        assert_eq!(t.relay_next_id.load(Ordering::SeqCst), 1);

        *t.sink.lock().await = None;
        assert_eq!(t.list_peers(5.0).await, refused);
        assert_eq!(t.relay_next_id.load(Ordering::SeqCst), 1, "no id was spent");
    }

    /// A directory request whose write fails is a `transport_error` naming why; nothing
    /// waits for its answer, and a watch asked for so is not held for the next socket.
    #[tokio::test]
    async fn a_directory_request_that_is_not_written_is_a_transport_error() {
        let (t, _relay) = linked().await;
        t.sink.lock().await.as_mut().unwrap().close().await.unwrap();
        assert_eq!(
            t.watch_directory(5.0).await,
            json!({"error": "relay_connector: directory send failed: WebSocket protocol \
                             error: Sending after closing is not allowed",
                   "reason": "transport_error"})
        );
        assert!(t.relay_pending.lock().unwrap().is_empty());
        assert!(!t.directory_watched.load(Ordering::SeqCst));
    }

    /// A directory request the relay does not answer ends at its own deadline; the
    /// answer that comes later belongs to nobody, and the next request gets its own.
    #[tokio::test]
    async fn an_unanswered_directory_request_times_out_and_its_late_answer_is_dropped() {
        let (t, mut relay) = linked().await;
        assert_eq!(
            t.watch_directory(0.05).await,
            json!({"error": "relay_connector: directory timeout after 0.05s",
                   "reason": "timeout"})
        );
        assert!(t.relay_pending.lock().unwrap().is_empty());
        assert!(!t.directory_watched.load(Ordering::SeqCst));
        let serve = async {
            for peers in ["late", "own"] {
                let asked = relay.next().await.unwrap().unwrap();
                let asked: Value = serde_json::from_str(asked.to_text().unwrap()).unwrap();
                let reply = json!({"type": "reply", "id": asked["id"], "data": {"for": peers}});
                relay.send(Message::Text(reply.to_string())).await.unwrap();
            }
        };
        let (peers, ()) = tokio::join!(t.list_peers(5.0), serve);
        assert_eq!(peers, json!({"for": "own"}));
        t.close().await;
    }

    /// A frame off the relay that does not decode, text or binary, is passed over and the
    /// next good one is delivered.
    #[tokio::test]
    async fn an_undecodable_frame_is_passed_over() {
        let (t, mut relay) = linked().await;
        let good = json!({"type": "event", "source": "B", "payload": {"type": "x", "n": 1}});
        for msg in [
            Message::Text("{not json".into()),
            // a number no runtime holds
            Message::Text(
                r#"{"type":"event","source":"B","payload":{"n":99999999999999999999}}"#.into(),
            ),
            // a length prefix past the end of the frame
            Message::Binary(vec![0, 0, 0, 200, 1, 2, 3]),
            Message::Text(good.to_string()),
        ] {
            relay.send(msg).await.unwrap();
        }
        let got = tokio::time::timeout(Duration::from_secs(5), t.recv_frame())
            .await
            .expect("a frame in time")
            .expect("the socket is up");
        assert_eq!(got.into_value(), json!({"type": "x", "n": 1}));
        t.close().await;
    }

    /// A redial that fails is no end: the leg dials again after its backoff until a relay
    /// answers.
    #[tokio::test]
    async fn a_failed_redial_is_followed_by_another() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let kernel = Arc::new(Kernel::new());
        let relay = async {
            // the eager dial, the one at once after it, and one after the backoff
            for dial in 0..3 {
                let dialled = tokio::time::timeout(Duration::from_secs(5), listener.accept());
                drop(dialled.await.unwrap_or_else(|_| panic!("no dial {dial}")));
            }
            accepted(&listener).await
        };
        let (t, mut relay) = tokio::join!(
            connected(
                &url,
                "A",
                no_password(),
                "B",
                0.01,
                0.0,
                json!({"role": "manager"}),
                RelaySpawn::new(&kernel, &AgentId::from("relay")),
            ),
            relay
        );
        let t = t.expect("reconnect > 0 swallows the first dial failure");
        // the leg is up and says what it is
        let said = tokio::time::timeout(Duration::from_secs(5), relay.next())
            .await
            .expect("the announce in time")
            .unwrap()
            .unwrap();
        let said: Value = serde_json::from_str(said.to_text().unwrap()).unwrap();
        assert_eq!(
            said,
            json!({"type": "announce", "attrs": {"role": "manager"}, "target": "relay"})
        );
        assert!(t.is_live());
        t.close().await;
    }
}
