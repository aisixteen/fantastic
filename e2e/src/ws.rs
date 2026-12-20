//! The kernel's ws face, as a client: an agent's EVENTS ([`WsWatcher`],
//! [`collect`]), the kernel's STATE stream ([`StateWatcher`]), and the REST leg's
//! SETTLES ([`SettleFollower`]).
//!
//! EVERYTHING IS ASYNC (#795). A REST POST answers only its ACK
//! (`{pid, status: "accepted"}`); the call's result arrives later on the leg's own
//! watch stream as `{type: "settle", re: <pid>, status, data}`. A result carrying
//! raw bytes rides a BINARY frame `[4B BE head length | head JSON | body]`, the head
//! naming the body's slot in `_binary_path` — never base64.
//!
//! READY BEFORE USE. A connection's frames take effect in order, so an `emit` to the
//! watched agent sent after the `watch` comes back on that watch only once it is
//! live: that echo is the ready signal, never a sleep.

use futures_util::stream::{SplitSink, StreamExt};
use futures_util::SinkExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// One call's result as the REST leg settles it: the `data` (with `null` in a
/// bytes slot) and the raw bytes, when the result carried any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reply {
    /// The result.
    pub data: Value,
    /// The raw bytes of the result's one bytes field, when it has one.
    pub bytes: Option<Vec<u8>>,
}

impl std::ops::Deref for Reply {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.data
    }
}

impl Reply {
    /// A reply with no bytes.
    #[must_use]
    pub fn json(data: Value) -> Self {
        Self { data, bytes: None }
    }
}

static TOKEN: AtomicU64 = AtomicU64::new(0);

/// A marker no other frame carries.
#[must_use]
pub fn token(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{prefix}-{:x}{nanos:x}{}",
        std::process::id(),
        TOKEN.fetch_add(1, Ordering::Relaxed)
    )
}

/// A decoded binary frame: the head (`_binary_path` popped, `null` in the slot),
/// the slot's steps, the body.
#[derive(Debug, Clone, PartialEq)]
pub struct Binary {
    /// The envelope.
    pub head: Value,
    /// Where the body sits, from the envelope root.
    pub path: Vec<Value>,
    /// The raw body.
    pub body: Vec<u8>,
}

/// Decode `[4B BE head length | head JSON | body]`.
///
/// # Errors
/// A frame shorter than its head, or a head that is not JSON.
pub fn decode_binary(buf: &[u8]) -> crate::Result<Binary> {
    let n = u32::from_be_bytes(
        buf.get(..4)
            .ok_or("a binary frame under 4 bytes")?
            .try_into()?,
    ) as usize;
    let head_raw = buf
        .get(4..4 + n)
        .ok_or("a binary frame shorter than its head")?;
    let mut head: Value = serde_json::from_slice(head_raw)?;
    let path = match head
        .as_object_mut()
        .and_then(|m| m.shift_remove("_binary_path"))
    {
        Some(Value::Array(p)) => p,
        _ => Vec::new(),
    };
    let body = buf[4 + n..].to_vec();
    if let Some(slot) = slot_mut(&mut head, &path) {
        *slot = Value::Null;
    }
    Ok(Binary { head, path, body })
}

fn slot_mut<'a>(v: &'a mut Value, path: &[Value]) -> Option<&'a mut Value> {
    let mut node = v;
    for step in path {
        node = match step {
            Value::String(k) => node
                .as_object_mut()?
                .entry(k.clone())
                .or_insert(Value::Null),
            Value::Number(i) => node
                .as_array_mut()?
                .get_mut(usize::try_from(i.as_u64()?).ok()?)?,
            _ => return None,
        };
    }
    Some(node)
}

async fn open(port: u16, web_id: &str) -> crate::Result<Ws> {
    let url = format!("ws://127.0.0.1:{port}/{web_id}/ws");
    // a finite 1 GiB cap: a `dump` of a store of 100k calls rides one frame, past the default 64 MiB
    let cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(1 << 30),
        max_frame_size: Some(1 << 30),
        ..Default::default()
    };
    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(30),
        tokio_tungstenite::connect_async_with_config(url, Some(cfg), false),
    )
    .await
    .map_err(|_| format!("ws :{port}/{web_id}: no upgrade in 30 s"))??;
    Ok(ws)
}

fn text(v: &Value) -> Message {
    Message::Text(v.to_string())
}

/// One frame, decoded: a text frame's JSON, or a binary frame's head with its body.
/// `None` for frames that carry nothing to read (ping, pong, a non-JSON text).
fn decoded(m: &Message) -> Option<(Value, Option<Binary>)> {
    match m {
        Message::Text(t) => serde_json::from_str(t).ok().map(|v| (v, None)),
        Message::Binary(b) => decode_binary(b)
            .ok()
            .map(|bin| (bin.head.clone(), Some(bin))),
        _ => None,
    }
}

/// What a bounded read off a watch gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// One event (its payload; a state stream's whole frame).
    Event(Value),
    /// The socket closed: nothing more will come.
    Closed,
    /// Nothing within the bound.
    Quiet,
}

/// One agent's event stream over `ws://host/<web_id>/ws`.
pub struct WsWatcher {
    ws: Ws,
    agent_id: String,
}

impl WsWatcher {
    /// Watch `agent_id`. `ready`: return only once the watch is live.
    ///
    /// # Errors
    /// A refused upgrade, or a watch that never came live.
    pub async fn connect(port: u16, agent_id: &str, ready: bool) -> crate::Result<Self> {
        let mut ws = open(port, "web").await?;
        ws.send(text(&json!({"type": "watch", "src": agent_id})))
            .await?;
        if ready {
            let marker = token("watch-ready");
            ws.send(text(
                &json!({"type": "emit", "target": agent_id, "payload": {"type": marker}}),
            ))
            .await?;
            let wait = async {
                while let Some(m) = ws.next().await {
                    if let Some((f, _)) = decoded(&m?) {
                        if f["type"] == "event" && f["payload"]["type"] == marker.as_str() {
                            return Ok(());
                        }
                    }
                }
                Err::<(), crate::Error>(
                    format!("the watch on {agent_id:?} closed before it came live").into(),
                )
            };
            tokio::time::timeout(Duration::from_secs(30), wait)
                .await
                .map_err(|_| format!("the watch on {agent_id:?} did not come live in 30 s"))??;
        }
        Ok(Self {
            ws,
            agent_id: agent_id.to_string(),
        })
    }

    /// The next `{type:"event"}` frame's PAYLOAD within `within`: `Event`, `Closed`
    /// when the socket closes, `Quiet` past the bound. A refused watch arrives as an
    /// error frame, and is printed: nothing else ever will, and skipping it left a
    /// watcher silent for a whole run.
    pub async fn next_event(&mut self, within: Duration) -> Next {
        let read = async {
            while let Some(m) = self.ws.next().await {
                let Ok(m) = m else { return Next::Closed };
                if matches!(m, Message::Close(_)) {
                    return Next::Closed;
                }
                let Message::Text(t) = &m else { continue };
                let Ok(f) = serde_json::from_str::<Value>(t) else {
                    continue;
                };
                if f["type"] == "event" {
                    return Next::Event(if f["payload"].is_null() {
                        json!({})
                    } else {
                        f["payload"].clone()
                    });
                }
                if f["type"] == "error" {
                    println!("  ** ws watch {}: {} **", self.agent_id, f["error"]);
                }
            }
            Next::Closed
        };
        tokio::time::timeout(within, read)
            .await
            .unwrap_or(Next::Quiet)
    }

    /// Close the socket.
    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}

/// Every event of `aid`, collected in the background for as long as this lives.
pub struct EventLog {
    seen: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
}

/// Start collecting `aid`'s events (the watch comes up async: a caller polls).
#[must_use]
pub fn collect(port: u16, aid: &str) -> EventLog {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (s, aid) = (seen.clone(), aid.to_string());
    let task = tokio::spawn(async move {
        match WsWatcher::connect(port, &aid, false).await {
            Ok(mut w) => {
                // for as long as the log lives: a quiet second is not the end
                loop {
                    match w.next_event(Duration::from_secs(1)).await {
                        Next::Event(ev) => s.lock().expect("event log").push(ev),
                        Next::Quiet => {}
                        Next::Closed => break,
                    }
                }
            }
            Err(e) => println!("  ** ws watch {aid}: {e} **"),
        }
    });
    EventLog { seen, task }
}

impl EventLog {
    /// The events so far.
    #[must_use]
    pub fn snapshot(&self) -> Vec<Value> {
        self.seen.lock().expect("event log").clone()
    }
}

impl Drop for EventLog {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The kernel's STATE STREAM: every send's `sender`, target and payload for the
/// agents under `node`. Forensics only — it needs `ws`'s `watch` on `node`.
pub struct StateWatcher {
    ws: Ws,
}

impl StateWatcher {
    /// Subscribe to the state under `node`.
    ///
    /// # Errors
    /// A refused upgrade.
    pub async fn connect(port: u16, node: &str) -> crate::Result<Self> {
        let mut ws = open(port, "web").await?;
        ws.send(text(
            &json!({"type": "state_subscribe", "id": "state", "src": node}),
        ))
        .await?;
        Ok(Self { ws })
    }

    /// The next `state_event` frame within `within` (`Event`, `Closed`, `Quiet`).
    ///
    /// # Errors
    /// The subscription's own refusal (an `error` frame with id `state`; the
    /// socket's connect-time auto-watch refusal carries no id and is not it).
    pub async fn next_state_event(&mut self, within: Duration) -> crate::Result<Next> {
        let read = async {
            while let Some(m) = self.ws.next().await {
                let Some((f, _)) = decoded(&m?) else { continue };
                if f["type"] == "error" && f["id"] == "state" {
                    return Err(format!("state_subscribe refused: {f}").into());
                }
                if f["type"] == "state_event" {
                    return Ok(Next::Event(f));
                }
            }
            Ok::<Next, crate::Error>(Next::Closed)
        };
        tokio::time::timeout(within, read)
            .await
            .unwrap_or(Ok(Next::Quiet))
    }
}

#[derive(Default)]
struct Filed {
    settles: HashMap<String, Reply>,
    closed: bool,
}

/// THE REST LEG'S SETTLES, followed over the ws face. One socket per kernel: a
/// task watches the leg and files every settle by `re`; [`SettleFollower::wait`]
/// takes it, whether it came before or after the ask.
pub struct SettleFollower {
    filed: Arc<(Mutex<Filed>, Notify)>,
    sink: tokio::sync::Mutex<SplitSink<Ws, Message>>,
    task: tokio::task::JoinHandle<()>,
}

impl SettleFollower {
    /// Watch `leg` on the kernel at `port`; returns once the watch is live.
    ///
    /// # Errors
    /// A refused upgrade, or a watch that did not come live in 30 s.
    pub async fn connect(port: u16, leg: &str) -> crate::Result<Self> {
        let ws = open(port, "web").await?;
        let (mut sink, mut stream) = ws.split();
        let filed: Arc<(Mutex<Filed>, Notify)> = Arc::default();
        let marker = token("settle-follower");
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();
        let (f2, leg2, marker2) = (filed.clone(), leg.to_string(), marker.clone());
        let task = tokio::spawn(async move {
            let mut ready = Some(ready_tx);
            while let Some(Ok(m)) = stream.next().await {
                if matches!(m, Message::Close(_)) {
                    break;
                }
                let Some((frame, bin)) = decoded(&m) else {
                    continue;
                };
                if frame["type"] != "event" || frame["src"] != leg2.as_str() {
                    continue;
                }
                let p = &frame["payload"];
                if p["type"] == marker2.as_str() {
                    if let Some(tx) = ready.take() {
                        let _ = tx.send(());
                    }
                } else if p["type"] == "settle" {
                    let bytes = bin.and_then(|b| {
                        (b.path.len() >= 2 && b.path[0] == "payload" && b.path[1] == "data")
                            .then_some(b.body)
                    });
                    let reply = Reply {
                        data: p["data"].clone(),
                        bytes,
                    };
                    f2.0.lock()
                        .expect("settles")
                        .settles
                        .insert(p["re"].to_string(), reply);
                    f2.1.notify_waiters();
                }
            }
            f2.0.lock().expect("settles").closed = true;
            f2.1.notify_waiters();
        });
        sink.send(text(&json!({"type": "watch", "src": leg})))
            .await?;
        sink.send(text(
            &json!({"type": "emit", "target": leg, "payload": {"type": marker}}),
        ))
        .await?;
        if tokio::time::timeout(Duration::from_secs(30), ready_rx)
            .await
            .ok()
            .and_then(Result::ok)
            .is_none()
        {
            task.abort();
            return Err(format!("the watch on {leg:?} did not come live in 30 s").into());
        }
        Ok(Self {
            filed,
            sink: tokio::sync::Mutex::new(sink),
            task,
        })
    }

    /// The settle of the call `pid`. A HANG GUARD, not a pass: past `timeout`, or
    /// with the socket gone, it is an error.
    ///
    /// # Errors
    /// No settle in time, or the ws face closed first.
    pub async fn wait(&self, pid: &Value, timeout: Duration) -> crate::Result<Reply> {
        let key = pid.to_string();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.filed.1.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut f = self.filed.0.lock().expect("settles");
                if let Some(r) = f.settles.remove(&key) {
                    return Ok(r);
                }
                if f.closed {
                    return Err(format!("the ws face closed before call {key} settled").into());
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Err(format!("no settle for call {key} in {}s", timeout.as_secs()).into());
            }
        }
    }

    /// Close the socket.
    pub async fn close(&self) {
        let _ = self.sink.lock().await.close().await;
        self.task.abort();
    }
}

impl Drop for SettleFollower {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A KERNEL DIALING IN, as a `ws_bridge` leg does (`fantastic-bridge`): its `hello {guid, leg}`
/// on the host's ws face makes it a peer of the host kernel, listed by the host's kernels list,
/// for as long as the socket is open. It serves nothing: what the host sends it is read and
/// dropped.
pub struct PeerKernel {
    sink: SplitSink<Ws, Message>,
    task: tokio::task::JoinHandle<()>,
}

impl PeerKernel {
    /// Say `hello {guid, leg}` on the ws face of the kernel at `port`.
    ///
    /// # Errors
    /// A refused upgrade, or the hello could not be sent.
    pub async fn hello(port: u16, guid: &str, leg: &str) -> crate::Result<Self> {
        let (mut sink, mut stream) = open(port, "web").await?.split();
        let task = tokio::spawn(async move { while let Some(Ok(_)) = stream.next().await {} });
        sink.send(text(
            &json!({"type": "hello", "guid": guid, "leg": leg, "id": token("hello")}),
        ))
        .await?;
        Ok(Self { sink, task })
    }

    /// Close the socket: the host drops the peer.
    pub async fn close(mut self) {
        let _ = self.sink.close().await;
        self.task.abort();
    }
}

/// One frame read on a socket where the `call` `fid` is open: `Some(answer)` when
/// this frame answers it. The `reply` carries the ACK and answers only when it is a
/// refusal at launch (or an `error` frame); the answer is the `settle` that follows.
#[must_use]
pub fn call_answer(frame: &Value, fid: &Value) -> Option<Value> {
    let p = &frame["payload"];
    if frame["type"] == "event" && p["type"] == "settle" && &p["re"] == fid {
        return Some(p["data"].clone());
    }
    if (frame["type"] == "reply" || frame["type"] == "error") && &frame["id"] == fid {
        let d = frame.get("data").unwrap_or(frame);
        if frame["type"] == "reply" && d["status"] == "accepted" && d.get("error").is_none() {
            return None;
        }
        return Some(d.clone());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(head: &Value, body: &[u8]) -> Vec<u8> {
        let h = head.to_string().into_bytes();
        let mut out = (h.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(&h);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn a_binary_frame_places_its_body() {
        let head = json!({"type": "event", "payload": {"type": "settle", "data": {"bytes": null, "eof": true}},
                          "_binary_path": ["payload", "data", "bytes"]});
        let b = decode_binary(&frame(&head, &[0, 255, 7])).unwrap();
        assert_eq!(b.body, [0, 255, 7]);
        assert_eq!(b.path, [json!("payload"), json!("data"), json!("bytes")]);
        assert!(b.head.get("_binary_path").is_none());
        assert_eq!(b.head["payload"]["data"]["eof"], json!(true));
        assert!(decode_binary(&[0, 0]).is_err());
    }

    #[test]
    fn call_answers() {
        let fid = json!(7);
        assert_eq!(
            call_answer(
                &json!({"type": "reply", "id": 7, "data": {"status": "accepted", "pid": 3}}),
                &fid
            ),
            None
        );
        assert_eq!(
            call_answer(
                &json!({"type": "reply", "id": 7, "data": {"error": "no"}}),
                &fid
            ),
            Some(json!({"error": "no"}))
        );
        assert_eq!(
            call_answer(
                &json!({"type": "event", "payload": {"type": "settle", "re": 7, "data": 1}}),
                &fid
            ),
            Some(json!(1))
        );
        assert_eq!(
            call_answer(
                &json!({"type": "event", "payload": {"type": "settle", "re": 8}}),
                &fid
            ),
            None
        );
    }

    #[tokio::test]
    async fn a_read_is_bounded() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
        let srv = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            let _watch = ws.next().await;
            ws.send(Message::Text(
                json!({"type": "event", "payload": {"type": "changed"}}).to_string(),
            ))
            .await
            .unwrap();
            let _ = go_rx.await;
            let _ = ws.close(None).await;
        });
        let mut w = WsWatcher::connect(port, "fb", false).await.unwrap();
        assert_eq!(
            w.next_event(Duration::from_secs(5)).await,
            Next::Event(json!({"type": "changed"}))
        );
        assert_eq!(w.next_event(Duration::from_millis(100)).await, Next::Quiet);
        go_tx.send(()).unwrap();
        assert_eq!(w.next_event(Duration::from_secs(5)).await, Next::Closed);
        srv.await.unwrap();
    }

    #[test]
    fn a_reply_reads_as_its_data() {
        let r = Reply::json(json!({"id": "a"}));
        assert_eq!(r["id"], "a");
        assert!(r["missing"].is_null());
    }
}
