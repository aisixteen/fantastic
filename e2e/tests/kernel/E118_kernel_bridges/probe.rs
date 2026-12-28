//! kernel/kernel_bridges — two kernels wired kernel-to-kernel. NO MODEL.
//!
//! Why whole product: two packaged kernels dial each other's web_ws leg over real sockets, and files cross in both directions.
//!
//! The PACKAGED host of `RUNTIME` and a PEER (the same runtime: the former runtime is
//! gone, #779), each spawned and driven over `web_rest`. Each kernel holds a
//! `ws_bridge` (`br`) dialing the OTHER kernel's `web_ws` leg
//! (`ws://127.0.0.1:<port>/ws/ws`) and a `file_bridge` (`fb`, root `data/`). So both
//! directions run: RUNTIME's bridge against the peer's web_ws, and the peer's bridge
//! against RUNTIME's web_ws.
//!
//! Per direction (X's bridge → Y):
//!   1. the bridge is up on create; `reflect` says `connected`, transport `ws`;
//!   2. reflect of the remote: `forward kernel_state reflect` = Y's own root (its guid);
//!   3. send: `forward fb write` lands the file on Y's disk;
//!   4. bytes Y→X: `read_stream` pulled chunk by chunk to `eof` across the bridge,
//!      every byte equal (raw, the REST octet leg on X — no base64 anywhere);
//!   5. bytes X→Y: a BINARY ws frame `[len|header|body]` to X's `web_ws` calling
//!      `br forward fb write_stream` — the raw body lands on Y's disk byte-equal;
//!   6. stream: `forward fb watch_path`, `watch_remote fb`, a write on Y → a
//!      `changed` event re-emitted on X's bridge inbox with `src: fb`; `unwatch_remote`;
//!   7. the gate is Y's: `forward` to an agent Y's ws leg holds no grant for is
//!      refused `unauthorized` there, while Y's own operator reaches it.
//!
//! Then, RUNTIME's bridge only:
//!   8. a bridge to a dead port: `boot` fails with an error, bounded (no hang);
//!      `forward` is refused `not_connected`;
//!   9. the peer dies: `connected:false` (bounded poll), `forward` is refused promptly;
//!      the peer comes back on the same port: the bridge redials it by itself (bounded
//!      poll, no `reconnect` sent) and `forward` reaches it again; `reconnect` → booted.
//!
//! relay_connector, against a stub relay (the relay's routing):
//!  10. both kernels' connectors dial it with the password from their credential
//!      store (`X-Fantastic-Auth`) and the `fantastic.relay.v1` subprotocol;
//!  11. `forward` both ways through the relay; a `read_stream` chunk rides it as a
//!      BINARY relay frame, byte-equal;
//!      last, the relay goes SILENT without closing (#1329): the call in flight ends with
//!      the transport error once the leg's 45 s silence limit passes, both legs dial again
//!      by themselves and the next call works;
//!  12. the serving connector without its `fb` line refuses the tunneled call
//!      `unknown_agent`, live; with the line back it serves again.

use fantastic_e2e::host::{ensure_runtime, excluded, free_port, runtime, Faces, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::{poll, relay};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{short as vshort, truthy};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::ws::{decode_binary, token};
use fantastic_e2e::{oslayer, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

pub const PROBE: Probe = Probe { id: "kernel_bridges", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PW_VAR: &str = "E2E_RELAY_PASSWORD";
const REACH: [&str; 5] = ["br", "fb", "dead", "rly", "creds"];
const SUBPROTOCOL: &str = "fantastic.relay.v1";

fn short(v: &Value) -> String {
    vshort(v, 240)
}

fn rand_bytes(n: usize) -> Vec<u8> {
    let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

async fn send(k: &HostKernel, target: &str, payload: Value) -> Result<Value> {
    Ok(k.send_timeout(target, payload, Duration::from_secs(60)).await?.data)
}

/// create_agent, the reply as the kernel gave it (a refusal is a failed check, not an error).
async fn create_raw(k: &HostKernel, meta: Value) -> Result<Value> {
    let mut p = json!({"type": "create_agent"});
    p.as_object_mut().expect("a map").extend(meta.as_object().cloned().unwrap_or_default());
    send(k, &k.root_id.clone(), p).await
}

// ─── a ws client on a kernel's web_ws leg (raw frames, binary included) ───

/// One binary frame `[4B BE len | JSON header | raw body]` to `ws://127.0.0.1:<port>/ws/ws`;
/// its answer: the `settle` event after the ack (#795), or a refusal.
async fn ws_binary_call(port: u16, envelope: Value, path: &[&str], body: &[u8]) -> Result<Value> {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws/ws")).await?;
    let mut env = envelope.clone();
    env["_binary_path"] = json!(path);
    let header = env.to_string().into_bytes();
    let mut frame = (header.len() as u32).to_be_bytes().to_vec();
    frame.extend(header);
    frame.extend_from_slice(body);
    ws.send(Message::Binary(frame)).await?;
    let id = envelope["id"].clone();
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    let out = loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        let m = match tokio::time::timeout(left, ws.next()).await {
            Err(_) => break json!({"error": "no settle within 60s"}),
            Ok(None) | Ok(Some(Err(_))) => break json!({"error": "socket closed before the reply"}),
            Ok(Some(Ok(m))) => m,
        };
        let f: Value = match m {
            Message::Text(t) => serde_json::from_str(&t).unwrap_or(Value::Null),
            Message::Binary(b) => decode_binary(&b).map(|x| x.head).unwrap_or(Value::Null),
            _ => continue,
        };
        if f["type"] == "error" && f["id"].is_null() {
            break f;
        }
        let p = &f["payload"];
        if f["type"] == "event" && p["type"] == "settle" && p["re"] == id {
            break p.clone();
        }
        if f["id"] == id && (f["type"] == "reply" || f["type"] == "error") {
            if f["type"] == "reply" && fantastic_e2e::host::is_ack(&f["data"]) {
                continue;
            }
            break f;
        }
    };
    let _ = ws.close(None).await;
    Ok(out)
}

/// Watch one agent's events on a kernel's ws leg from a task; collect them.
struct EventTap {
    events: Arc<Mutex<Vec<Value>>>,
    ready: Arc<std::sync::atomic::AtomicBool>,
    readied: Arc<tokio::sync::Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl EventTap {
    fn start(port: u16, agent: &str) -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let readied = Arc::new(tokio::sync::Notify::new());
        let (ev, rd, rn, agent) = (events.clone(), ready.clone(), readied.clone(), agent.to_string());
        let task = tokio::spawn(async move {
            let Ok((mut ws, _)) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws/ws")).await else { return };
            if ws.send(Message::Text(json!({"type": "watch", "src": agent}).to_string())).await.is_err() {
                return;
            }
            rd.store(true, std::sync::atomic::Ordering::SeqCst);
            rn.notify_waiters();
            while let Some(Ok(m)) = ws.next().await {
                if let Message::Text(t) = m {
                    if let Ok(f) = serde_json::from_str::<Value>(&t) {
                        if f["type"] == "event" {
                            ev.lock().expect("tap").push(f["payload"].clone());
                        }
                    }
                }
            }
        });
        Self { events, ready, readied, task }
    }

    async fn wait_ready(&self, bound: Duration) -> bool {
        // the tap's task flips `ready` and says so on `readied`: the wait moves on it
        let end = tokio::time::Instant::now() + bound;
        loop {
            let woke = self.readied.notified();
            tokio::pin!(woke);
            woke.as_mut().enable();
            if self.ready.load(std::sync::atomic::Ordering::SeqCst) {
                return true;
            }
            if tokio::time::timeout_at(end, woke).await.is_err() {
                return self.ready.load(std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    fn snapshot(&self) -> Vec<Value> {
        self.events.lock().expect("tap").clone()
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ─── the stub relay: the relay kernel's peer routing, nothing else ───

/// A peer dials `ws://127.0.0.1:<port>/<guid>` with the group password in
/// `X-Fantastic-Auth` and the `fantastic.relay.v1` subprotocol (refused 401 without
/// the password). `{type:"send", target:<guid>, payload}` is delivered to that guid's
/// socket as `{type:"event", source:<sender guid>, payload}` — a TEXT frame stays text,
/// a BINARY frame `[4B BE len | JSON header | raw body]` stays binary with the same
/// body. It records every dial for the probe.
struct StubRelay {
    port: u16,
    /// While set the relay is MUTE: a socket whose next frame arrives is held open and
    /// nothing is read from it or written to it again (no route, no Pong); cleared, the
    /// held sockets are closed.
    mute: Arc<std::sync::atomic::AtomicBool>,
    dials: Arc<Mutex<Vec<Value>>>,
    binary_routed: Arc<std::sync::atomic::AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

type Socks = Arc<Mutex<HashMap<String, tokio::sync::mpsc::UnboundedSender<Message>>>>;

impl StubRelay {
    async fn start(password: &str) -> Result<Self> {
        let l = TcpListener::bind("127.0.0.1:0").await?;
        let port = l.local_addr()?.port();
        let dials: Arc<Mutex<Vec<Value>>> = Arc::default();
        let binary_routed: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
        let socks: Socks = Arc::default();
        let mute: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let m2 = mute.clone();
        let (d2, b2, pw) = (dials.clone(), binary_routed.clone(), password.to_string());
        let task = tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = l.accept().await else { break };
                let (dials, bin, socks, pw, mute) = (d2.clone(), b2.clone(), socks.clone(), pw.clone(), m2.clone());
                tokio::spawn(async move {
                    let guid_cell: Arc<Mutex<String>> = Arc::default();
                    let gc = guid_cell.clone();
                    #[allow(clippy::result_large_err)]
                    let cb = move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                                   mut resp: tokio_tungstenite::tungstenite::handshake::server::Response|
                          -> std::result::Result<
                        tokio_tungstenite::tungstenite::handshake::server::Response,
                        tokio_tungstenite::tungstenite::handshake::server::ErrorResponse,
                    > {
                        let guid = req.uri().path().trim_matches('/').to_string();
                        let ok = req.headers().get("X-Fantastic-Auth").and_then(|v| v.to_str().ok()) == Some(pw.as_str());
                        let offered = req.headers().get("Sec-WebSocket-Protocol").and_then(|v| v.to_str().ok()).unwrap_or("");
                        let sub = offered.split(',').any(|p| p.trim() == SUBPROTOCOL);
                        dials.lock().expect("dials").push(json!({
                            "guid": guid, "auth_ok": ok, "subprotocol": if sub && ok { json!(SUBPROTOCOL) } else { Value::Null }}));
                        *gc.lock().expect("guid") = guid;
                        if !ok {
                            let mut r = tokio_tungstenite::tungstenite::handshake::server::ErrorResponse::new(Some("bad password\n".into()));
                            *r.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED;
                            return Err(r);
                        }
                        if sub {
                            resp.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static(SUBPROTOCOL));
                        }
                        Ok(resp)
                    };
                    let Ok(ws) = tokio_tungstenite::accept_hdr_async(sock, cb).await else { return };
                    let guid = guid_cell.lock().expect("guid").clone();
                    let (mut sink, mut stream) = ws.split();
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
                    socks.lock().expect("socks").insert(guid.clone(), tx.clone());
                    let writer = tokio::spawn(async move {
                        while let Some(m) = rx.recv().await {
                            if sink.send(m).await.is_err() {
                                break;
                            }
                        }
                    });
                    while let Some(Ok(m)) = stream.next().await {
                        if mute.load(std::sync::atomic::Ordering::SeqCst) {
                            // the frame is taken and nothing follows: no route, and the Pong
                            // a Ping is owed goes out only with a next read, which never comes
                            while mute.load(std::sync::atomic::Ordering::SeqCst) {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                            break;
                        }
                        route(&socks, &bin, &guid, m);
                    }
                    let mut g = socks.lock().expect("socks");
                    if g.get(&guid).is_some_and(|t| t.same_channel(&tx)) {
                        g.remove(&guid);
                    }
                    drop(g);
                    writer.abort();
                });
            }
        });
        Ok(Self { port, mute, dials, binary_routed, task })
    }

    fn mute(&self, on: bool) {
        self.mute.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    fn dials(&self) -> Vec<Value> {
        self.dials.lock().expect("dials").clone()
    }

    fn binary_routed(&self) -> usize {
        self.binary_routed.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for StubRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn route(socks: &Socks, bin: &std::sync::atomic::AtomicUsize, sender: &str, m: Message) {
    match m {
        Message::Binary(raw) => {
            if raw.len() < 4 {
                return;
            }
            let n = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
            let Some(head_raw) = raw.get(4..4 + n) else { return };
            let Ok(head) = serde_json::from_slice::<Value>(head_raw) else { return };
            if head["type"] != "send" {
                return;
            }
            let out = json!({"type": "event", "source": sender, "payload": head["payload"], "_binary_path": head["_binary_path"]})
                .to_string()
                .into_bytes();
            let dest = head["target"].as_str().and_then(|t| socks.lock().expect("socks").get(t).cloned());
            if let Some(d) = dest {
                bin.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut f = (out.len() as u32).to_be_bytes().to_vec();
                f.extend(out);
                f.extend_from_slice(&raw[4 + n..]);
                let _ = d.send(Message::Binary(f));
            }
        }
        Message::Text(t) => {
            let Ok(msg) = serde_json::from_str::<Value>(&t) else { return };
            if msg["type"] != "send" {
                return;
            }
            let dest = msg["target"].as_str().and_then(|t| socks.lock().expect("socks").get(t).cloned());
            if let Some(d) = dest {
                let _ = d.send(Message::Text(json!({"type": "event", "source": sender, "payload": msg["payload"]}).to_string()));
            }
        }
        _ => {}
    }
}

// ─── one direction: X's bridge `br` → Y ─────────────────────────────

#[allow(clippy::too_many_lines)]
async fn bridge_checks(tag: &str, x: &HostKernel, y: &HostKernel, ywork: &Path, yblob: &[u8], c: &mut Checks) -> Result<()> {
    println!("\n── {tag} ──");
    let r = send(x, "br", json!({"type": "reflect"})).await?;
    c.need(r["connected"] == true && r["transport"] == "ws", format!("{tag} · bridge up on create: {}", short(&r)));
    let b = send(x, "br", json!({"type": "boot"})).await?;
    c.need(b["already"] == true || b["booted"] == true, format!("{tag} · boot idempotent: {}", short(&b)));

    // 2 · reflect of the remote
    let y_root = send(y, &y.root_id.clone(), json!({"type": "reflect"})).await?;
    let rr = send(x, "br", json!({"type": "forward", "target": "kernel_state", "payload": {"type": "reflect"}})).await?;
    // the guid is the operator's frame, never on a reflect over rest: the remote root is its id
    c.need(rr["id"] == "kernel_state" && rr["id"] == y_root["id"] && !truthy(&rr["error"]),
           format!("{tag} · forward reflect = the remote root (guid is not on a rest reflect; id {} vs {})", rr["id"], y_root["id"]));

    // 3 · send
    let note = format!("hello from {tag} {}", &token("n")[..8]);
    let w = send(x, "br", json!({"type": "forward", "target": "fb", "payload": {"type": "write", "path": "note.txt", "bytes": note}})).await?;
    let landed = std::fs::read_to_string(ywork.join("data/note.txt")).ok();
    c.need(landed.as_deref() == Some(note.as_str()) && !truthy(&w["error"]), format!("{tag} · forward write lands on the remote disk: {}", short(&w)));

    // 4 · bytes Y→X, pulled as a stream to eof
    let (mut got, mut off, mut chunks, mut last) = (Vec::<u8>::new(), 0u64, 0, json!({}));
    for _ in 0..32 {
        let r = x.send_timeout("br", json!({"type": "forward", "target": "fb",
                                            "payload": {"type": "read_stream", "path": "blob.bin", "offset": off}}),
                               Duration::from_secs(60)).await?;
        last = r.data.clone();
        let Some(bytes) = r.bytes.clone() else { break };
        got.extend_from_slice(&bytes);
        chunks += 1;
        off = last["next_offset"].as_u64().unwrap_or(off + bytes.len() as u64);
        if last["eof"] == true {
            break;
        }
    }
    c.need(got == yblob && chunks >= 3 && last["eof"] == true,
           format!("{tag} · read_stream across the bridge: {}/{} bytes in {chunks} chunks, byte-equal={}; last {}", got.len(), yblob.len(), got == yblob, short(&last)));

    // 5 · bytes X→Y in a binary ws frame
    let mut up: Vec<u8> = (0..4).flat_map(|_| 0u8..=255).collect();
    up.extend_from_slice(b"\xff\xfe\x00\xc3(");
    up.extend(rand_bytes(3000));
    let env = json!({"type": "call", "id": format!("up-{}", &token("u")[..8]), "target": "br",
                     "payload": {"type": "forward", "target": "fb",
                                 "payload": {"type": "write_stream", "path": "up.bin", "bytes": null, "truncate": true}}});
    let rep = ws_binary_call(x.port, env, &["payload", "payload", "bytes"], &up).await?;
    let on_disk = std::fs::read(ywork.join("data/up.bin")).unwrap_or_default();
    c.need(on_disk == up, format!("{tag} · raw bytes X→Y (binary frame → forward write_stream): {}/{} byte-equal={}; reply {}", on_disk.len(), up.len(), on_disk == up, short(&rep)));

    // 6 · a stream of remote events: watch_remote → re-emitted on X's bridge inbox
    let wp = send(x, "br", json!({"type": "forward", "target": "fb", "payload": {"type": "watch_path", "path": "."}})).await?;
    c.need(!truthy(&wp["error"]), format!("{tag} · forward watch_path on the remote fb: {}", short(&wp)));
    let tap = EventTap::start(x.port, "br");
    c.need(tap.wait_ready(Duration::from_secs(10)).await, format!("{tag} · ws tap on X's bridge connected"));
    let wr = send(x, "br", json!({"type": "watch_remote", "target": "fb"})).await?;
    c.need(wr["ok"] == true && wr["watching"] == "fb", format!("{tag} · watch_remote: {}", short(&wr)));
    send(x, "br", json!({"type": "forward", "target": "fb", "payload": {"type": "write", "path": "w1.txt", "bytes": "x"}})).await?;
    let seen = || -> Vec<Value> {
        tap.snapshot().into_iter()
            .filter(|e| e["src"] == "fb" && e["type"] == "changed" && e["path"].to_string().contains("w1.txt"))
            .collect()
    };
    let ev = poll(Duration::from_secs(20), Duration::from_millis(200), || async { Ok((!seen().is_empty()).then(seen)) }).await?;
    let all = tap.snapshot();
    c.need(ev.is_some(), format!("{tag} · remote `changed` event re-emitted on X's bridge with src fb: {}",
                                ev.as_ref().map_or_else(|| short(&json!(all[all.len().saturating_sub(3)..])), |e| short(&e[0]))));
    let uw = send(x, "br", json!({"type": "unwatch_remote", "target": "fb"})).await?;
    c.need(uw["ok"] == true, format!("{tag} · unwatch_remote: {}", short(&uw)));
    drop(tap);

    // 7 · the gate is the remote's
    let direct = send(y, "fb_closed", json!({"type": "reflect"})).await?;
    let via = send(x, "br", json!({"type": "forward", "target": "fb_closed", "payload": {"type": "reflect"}})).await?;
    c.need(direct["id"] == "fb_closed", format!("{tag} · reachable by Y's operator ({})", direct["id"]));
    c.known_bug(763, via["reason"] == "unauthorized",
                format!("{tag} · an agent Y's ws leg holds no grant for: refused across the bridge, judged by Y's own leg lines: {}", vshort(&via, 160)));
    Ok(())
}

// ─── the run ────────────────────────────────────────────────────────

async fn setup(k: &HostKernel, peer_port: u16, c: &mut Checks) -> Result<()> {
    for aid in ["fb", "fb_closed"] {
        let rec = create_raw(k, json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": aid,
                                       "root": "data", "allow": ["."]})).await?;
        c.need(rec["id"] == aid, format!(":{} create {aid}: {}", k.port, short(&rec)));
    }
    let rec = create_raw(k, json!({"parent_id": "rest", "handler_module": "ws_bridge.tools", "id": "br", "transport": "ws",
                                   "host": "127.0.0.1", "port": peer_port, "peer_id": "ws"})).await?;
    c.need(rec["id"] == "br", format!(":{} create br → :{peer_port}: {}", k.port, short(&rec)));
    Ok(())
}

async fn boot_kernel(spec: &KernelSpec, work: &Path, port: Option<u16>) -> Result<HostKernel> {
    HostKernel::boot_with(spec, work, Faces { reach: REACH.iter().map(|s| (*s).to_string()).collect(), port, ..Faces::default() }).await
}

async fn relay_checks(k: &HostKernel, p: &HostKernel, pblob: &[u8], rt: &str, pw: &str, c: &mut Checks) -> Result<()> {
    println!("\n── relay_connector via a stub relay ──");
    let relay = StubRelay::start(pw).await?;
    let r = relay_body(k, p, pblob, rt, pw, &relay, c).await;
    for kk in [k, p] {
        let _ = send(kk, &kk.root_id.clone(), json!({"type": "delete_agent", "id": "rly"})).await;
    }
    r
}

#[allow(clippy::too_many_lines)]
async fn relay_body(k: &HostKernel, p: &HostKernel, pblob: &[u8], rt: &str, _pw: &str, relay: &StubRelay, c: &mut Checks) -> Result<()> {
    for (kk, me, other) in [(k, "g-rt", "g-peer"), (p, "g-peer", "g-rt")] {
        relay::attach_leg(kk, relay.port, me, other, PW_VAR, c).await?;
    }
    for (kk, tag) in [(k, rt), (p, rt)] {
        let (up, rf) = relay::leg_is(kk, true, Duration::from_secs(15)).await?;
        c.need(up, format!("{tag} · relay connector connected: {}", short(&rf)));
    }
    let dials = relay.dials();
    for g in ["g-rt", "g-peer"] {
        let d: Vec<&Value> = dials.iter().filter(|x| x["guid"] == g).collect();
        c.need(!d.is_empty() && d.iter().all(|x| x["auth_ok"] == true && x["subprotocol"] == SUBPROTOCOL),
               format!("relay saw {g} dial with the store's password + subprotocol: {d:?}"));
    }
    for (x, tag) in [(k, format!("{rt}→{rt}")), (p, format!("{rt}→{rt} (back)"))] {
        let r = send(x, "rly", json!({"type": "forward", "target": "fb", "payload": {"type": "reflect"}})).await?;
        c.need(r["id"] == "fb", format!("relay {tag} · forward reflect: {}", short(&r)));
    }
    let n0 = relay.binary_routed();
    let rs = k.send_timeout("rly", json!({"type": "forward", "target": "fb", "payload": {"type": "read_stream", "path": "blob.bin", "offset": 0}}), Duration::from_secs(60)).await?;
    let chunk = rs.bytes.clone();
    c.need(chunk.as_ref().is_some_and(|ch| !ch.is_empty() && ch.len() <= pblob.len() && ch[..] == pblob[..ch.len()]),
           format!("relay {rt}→{rt} · read_stream chunk byte-equal: {}", short(&rs.data)));
    c.need(relay.binary_routed() > n0, format!("relay · the chunk rode a BINARY relay frame ({} routed)", relay.binary_routed() - n0));

    let u = send(p, &p.root_id.clone(), json!({"type": "update_agent", "id": "rly", "can": relay::lines(false)})).await?;
    c.need(u["updated"] == true, format!("{rt} rly loses its fb line: {}", short(&u)));
    let r = send(k, "rly", json!({"type": "forward", "target": "fb", "payload": {"type": "reflect"}})).await?;
    c.need(r["reason"] == "unknown_agent", format!("relay {rt}→{rt} · the serving leg's lines refuse the tunneled call: {}", short(&r)));
    send(p, &p.root_id.clone(), json!({"type": "update_agent", "id": "rly", "can": relay::lines(true)})).await?;
    let r = send(k, "rly", json!({"type": "forward", "target": "fb", "payload": {"type": "reflect"}})).await?;
    c.need(r["id"] == "fb", format!("relay {rt}→{rt} · with the line back, served again: {}", short(&r)));

    // THE RELAY GOES SILENT WITHOUT CLOSING (#1329): the sockets stay open and nothing comes
    // back, not even the Pong of the leg's Ping. The leg counts 45 s of silence as a lost
    // link: the call in flight ends with the transport error, the leg dials again, and the
    // next call works. (The limit is the product's own: the packaged program has no shorter one.)
    println!("   the relay goes mute; the leg's silence limit is 45 s …");
    relay.mute(true);
    let t = Instant::now();
    let lost = k.send_timeout("rly", json!({"type": "forward", "target": "fb", "payload": {"type": "reflect"}}), Duration::from_secs(75)).await;
    let took = t.elapsed();
    relay.mute(false);
    let told = lost.as_ref().map_or_else(|e| format!("no result: {e}"), |r| short(&r.data));
    c.need(lost.as_ref().is_ok_and(|r| r.data["error"].as_str().is_some_and(|e| e.contains("bridge transport closed"))) && took < Duration::from_secs(60),
           format!("relay mute · the call in flight ends with the transport error after {:.0} s: {told}", took.as_secs_f64()));
    for (kk, tag) in [(k, "dialing side"), (p, "serving side")] {
        let (up, rf) = relay::leg_is(kk, true, Duration::from_secs(30)).await?;
        c.need(up, format!("relay mute · {tag}: the leg dialled again by itself: {}", short(&rf)));
    }
    let r = send(k, "rly", json!({"type": "forward", "target": "fb", "payload": {"type": "reflect"}})).await?;
    c.need(r["id"] == "fb", format!("relay mute · the next call works: {}", short(&r)));
    Ok(())
}

async fn dead_peer_checks(k: &HostKernel, mut p: HostKernel, pspec: &KernelSpec, pwork: &Path, rt: &str, c: &mut Checks) -> Result<HostKernel> {
    println!("\n── dead peer ──");
    let dead_port = free_port()?;
    let made = create_raw(k, json!({"parent_id": "rest", "handler_module": "ws_bridge.tools", "id": "dead", "transport": "ws", "host": "127.0.0.1",
                         "port": dead_port, "peer_id": "ws"})).await?;
    c.need(made["id"] == "dead" && !truthy(&made["error"]), format!("create the bridge to a dead port: {}", short(&made)));
    let t = Instant::now();
    let b = send(k, "dead", json!({"type": "boot"})).await?;
    let dt = t.elapsed().as_secs_f64();
    c.need(truthy(&b["error"]) && dt < 15.0, format!("boot to a dead port fails in {dt:.1}s: {}", short(&b)));
    let f = send(k, "dead", json!({"type": "forward", "target": "kernel_state", "payload": {"type": "reflect"}})).await?;
    c.need(f["reason"] == "not_connected", format!("forward on a never-connected bridge: {}", short(&f)));

    let port = p.port;
    p.close().await;
    drop(p);
    let down = poll(Duration::from_secs(15), Duration::from_millis(200), || async {
        Ok((send(k, "br", json!({"type": "reflect"})).await?["connected"] == false).then_some(()))
    }).await?;
    c.need(down.is_some(), format!("peer killed → {rt} bridge reflects connected:false"));
    let t = Instant::now();
    let f = send(k, "br", json!({"type": "forward", "target": "kernel_state", "payload": {"type": "reflect"}})).await?;
    let dt = t.elapsed().as_secs_f64();
    c.need(truthy(&f["error"]) && dt < 5.0, format!("forward to the dead peer refused in {dt:.1}s: {}", short(&f)));

    let p2 = boot_kernel(pspec, pwork, Some(port)).await?;
    // the bridge's own redial: its longest wait between two dials is 30 s
    let up = poll(Duration::from_secs(45), Duration::from_millis(200), || async {
        Ok((send(k, "br", json!({"type": "reflect"})).await?["connected"] == true).then_some(()))
    }).await?;
    c.need(up.is_some(), format!("peer back on :{port} → {rt} bridge redials it by itself"));
    let root = send(&p2, &p2.root_id.clone(), json!({"type": "reflect"})).await?["id"].clone();
    let rr = send(k, "br", json!({"type": "forward", "target": "kernel_state", "payload": {"type": "reflect"}})).await?;
    c.need(rr["id"] == root && truthy(&root), format!("forward reaches the revived peer (guid is not on a rest reflect; root {} vs {root})", rr["id"]));
    let rc = send(k, "br", json!({"type": "reconnect"})).await?;
    c.need(rc["booted"] == true, format!("reconnect: {}", short(&rc)));
    Ok(p2)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let peer = name.clone();
    if excluded(&peer) {
        return Ok(Outcome::Skip(format!("the {peer} peer is excluded from this run")));
    }
    let kspec = ensure_runtime(&ctx.repo, &name)?;
    let pspec = ensure_runtime(&ctx.repo, &peer)?;
    let pw = format!("relay-e2e-{}", &token("pw")[..16]);
    std::env::set_var(PW_VAR, &pw); // the creds STORE reads it (env backend); before boot
    let kwork = oslayer::mkdtemp("e2e-bridges-rt-")?;
    let pwork = oslayer::mkdtemp("e2e-bridges-peer-")?;
    let (kblob, pblob) = (rand_bytes(150_000), rand_bytes(170_000));
    for (w, blob) in [(&kwork, &kblob), (&pwork, &pblob)] {
        std::fs::create_dir_all(w.join("data"))?;
        std::fs::write(w.join("data/blob.bin"), blob)?;
    }
    println!("RUNTIME={name} PEER={peer}");
    let mut c = Checks::new();
    let k = boot_kernel(&kspec, &kwork, None).await?;
    let p = boot_kernel(&pspec, &pwork, None).await?;
    let mut k = k;
    let r = steps(&k, p, &pspec, &kwork, &pwork, &kblob, &pblob, &name, &peer, &pw, &mut c).await;
    k.close().await;
    let _ = std::fs::remove_dir_all(&kwork);
    let _ = std::fs::remove_dir_all(&pwork);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

#[allow(clippy::too_many_arguments)]
async fn steps(k: &HostKernel, p: HostKernel, pspec: &KernelSpec, kwork: &Path, pwork: &Path, kblob: &[u8], pblob: &[u8],
               name: &str, peer: &str, pw: &str, c: &mut Checks) -> Result<()> {
    let mut p = p;
    let r = async {
        setup(k, p.port, c).await?;
        setup(&p, k.port, c).await?;
        bridge_checks(&format!("{name} bridge → {peer} web_ws"), k, &p, pwork, pblob, c).await?;
        bridge_checks(&format!("{peer} bridge → {name} web_ws"), &p, k, kwork, kblob, c).await?;
        relay_checks(k, &p, pblob, name, pw, c).await?;
        Ok::<(), fantastic_e2e::Error>(())
    }
    .await;
    if let Err(e) = r {
        p.close().await;
        return Err(e);
    }
    let mut p2 = dead_peer_checks(k, p, pspec, pwork, name, c).await?;
    p2.close().await;
    Ok(())
}
