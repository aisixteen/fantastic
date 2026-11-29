//! kernel/secret_marks — SECRET MARKS on a send item, over the wire. NO MODEL.
//!
//! A send item may carry `secret: ["<dotted path>", …]` (paths into its payload).
//! The HANDLER gets the payload as sent; everything the kernel keeps or shows of the
//! call carries it AS SHOWN — each marked value `[secret]`. On the PACKAGED host of
//! `RUNTIME` (rust), every call through the wire faces:
//!
//!   1. REST `X-Fantastic-Secret: bytes` on a `file_bridge` write → the file on disk
//!      and a read-back hold the CLEAR value (the handler got it);
//!   2. a ws `call` frame's `secret` → the same, through the other face;
//!   3. a NESTED mark (`env.x`) on `update_agent` → the record holds `env.x` clear,
//!      its sibling `env.y` untouched;
//!   4. the CALL ROWS in the memory store show `[secret]` at each marked path and
//!      record the marks (`row.secret`); the leg's own `inbound_call` row is marked
//!      under `item.payload.`; the clear value appears NOWHERE in the store;
//!   5. the STATE STREAM (`payload`, `summary`) and the INBOX MIRROR to a watcher of
//!      the target show `[secret]`, never the clear value;
//!   6. a mark naming nothing is skipped (the call runs);
//!   7. a malformed field is `bad_arg` `secret` (header `a..b`, a ws frame whose
//!      `secret` is not a list); marking `type` is refused — and the refused write
//!      never ran.

use fantastic_e2e::host::{ensure_runtime, runtime, Call, Faces, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::stores::MEMORY;
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::ws::{call_answer, collect, token, EventLog, Next, StateWatcher};
use fantastic_e2e::{oslayer, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

pub const PROBE: Probe = Probe { id: "secret_marks", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const SHOWN: &str = "[secret]";
const FB: &str = "fb";
const EB: &str = "eb"; // an exec_bridge: its declared `env` map is where a nested secret path is meaningful

fn dig(v: &Value, path: &str) -> Value {
    let mut d = v;
    for k in path.split('.') {
        match d.get(k) {
            Some(n) => d = n,
            None => return Value::Null,
        }
    }
    d.clone()
}

/// One REST call carrying extra headers: the ACK, then the call's result off the
/// leg's settle stream (#795).
async fn post(hk: &HostKernel, target: &str, payload: Value, headers: &[(&str, &str)]) -> Result<Value> {
    let opts = Call {
        timeout: Some(Duration::from_secs(60)),
        headers: headers.iter().map(|(a, b)| (*a, (*b).to_string())).collect(),
        ..Call::default()
    };
    Ok(hk.call(target, payload, &opts).await?.data)
}

/// One ws connection that sends a `call` frame and reads its result: the `reply` is
/// the ACK (a refusal at launch is the answer then), and the result is the `settle`.
async fn ws_call(port: u16, frame: Value) -> Result<Value> {
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(30),
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/web/ws")),
    )
    .await
    .map_err(|_| "ws: no upgrade in 30 s")??;
    ws.send(Message::Text(frame.to_string())).await?;
    let fid = frame["id"].clone();
    let read = async {
        while let Some(m) = ws.next().await {
            let Message::Text(t) = m? else { continue };
            let Ok(f) = serde_json::from_str::<Value>(&t) else { continue };
            if let Some(a) = call_answer(&f, &fid) {
                return Ok::<Value, fantastic_e2e::Error>(a);
            }
        }
        Ok(json!({"error": "ws closed before the reply"}))
    };
    let out = tokio::time::timeout(Duration::from_secs(30), read).await.map_err(|_| "ws call: no answer in 30 s")?;
    let _ = ws.close(None).await;
    out
}

/// The state stream, collected in the background.
struct StateLog {
    seen: Arc<Mutex<Vec<Value>>>,
    errors: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl StateLog {
    fn start(port: u16, node: &str) -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let errors = Arc::new(Mutex::new(Vec::new()));
        let (s, e, node) = (seen.clone(), errors.clone(), node.to_string());
        let task = tokio::spawn(async move {
            match StateWatcher::connect(port, &node).await {
                Ok(mut w) => loop {
                    match w.next_state_event(Duration::from_secs(1)).await {
                        Ok(Next::Event(f)) => s.lock().expect("state").push(f),
                        Ok(Next::Quiet) => {}
                        Ok(Next::Closed) => break,
                        Err(err) => {
                            e.lock().expect("errors").push(format!("state: {err}"));
                            break;
                        }
                    }
                },
                Err(err) => e.lock().expect("errors").push(format!("state: {err}")),
            }
        });
        Self { seen, errors, task }
    }

    fn snapshot(&self) -> Vec<Value> {
        self.seen.lock().expect("state").clone()
    }
}

impl Drop for StateLog {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn store_rows(hk: &HostKernel) -> Result<Vec<Value>> {
    let d = hk.send(MEMORY, json!({"type": "dump"})).await?;
    Ok(d["tables"]["rows"].as_array().into_iter().flatten().map(|r| r["row"].clone()).collect())
}

async fn call_rows(hk: &HostKernel, verb: &str, agent: &str, caller: &str) -> Result<Vec<Value>> {
    Ok(store_rows(hk).await?.into_iter()
        .filter(|r| r["kind"] == "call" && r["verb"] == verb && r["agent"] == agent && r["caller"] == caller)
        .collect())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-secret-marks-")?;
    let served = work.join("served");
    std::fs::create_dir_all(&served)?;
    let mut c = Checks::new();
    let out = steps(&spec, &work, &served, &mut c).await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

#[allow(clippy::too_many_lines)]
async fn steps(spec: &KernelSpec, work: &Path, served: &Path, c: &mut Checks) -> Result<()> {
    let hex = || token("s").replace('-', "");
    // One clear value per channel, so a hit names the channel that leaked it.
    let s_rest = format!("rest-{}", hex());
    let s_ws = format!("ws-{}", hex());
    let s_nest = format!("nest-{}", hex());
    let s_bad = format!("bad-{}", hex());
    // FB and EB live under `rest` (position); `ws` reaches them by its seeded `rest`
    // line. The state stream is watched on the root, so `ws` holds `watch` there.
    let mut hk = HostKernel::boot_with(spec, work, Faces { watch_root: true, ..Faces::default() }).await?;
    let root = hk.root_id.clone();
    let port = hk.port;

    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FB,
                               "root": served.to_string_lossy(), "allow": ["."]})).await?;
    c.need(rec["id"] == FB, format!("create {FB}: {}", short(&rec, 200)));
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": EB})).await?;
    c.need(rec["id"] == EB, format!("create {EB}: {}", short(&rec, 200)));
    let state = StateLog::start(port, &root);
    let inbox: EventLog = collect(port, FB);
    // Both taps are live once a probe call shows up on each (no sleep-as-sync).
    let warm = poll(Duration::from_secs(20), Duration::from_millis(100), || async {
        hk.send(FB, json!({"type": "list", "path": ""})).await?;
        let st = state.snapshot().iter().any(|f| f["payload"]["agent_id"] == FB || f["agent_id"] == FB);
        let ib = inbox.snapshot().iter().any(|p| p["type"] == "list");
        Ok((st && ib).then_some(()))
    })
    .await?
    .is_some();
    c.need(warm, format!("state stream + inbox watch of {FB} are live (errors: {:?})", state.errors.lock().expect("errors")));

    // 1 · REST header — the handler gets the clear value
    let r = post(&hk, FB, json!({"type": "write", "path": "rest.txt", "bytes": s_rest}), &[("X-Fantastic-Secret", "bytes")]).await?;
    c.need(r.get("error").is_none(), format!("REST marked write accepted: {}", short(&r, 200)));
    c.need(std::fs::read_to_string(served.join("rest.txt")).ok().as_deref() == Some(s_rest.as_str()), "the file on disk holds the CLEAR value (REST)");

    // 2 · ws call frame — the same through the other face
    let r = ws_call(port, json!({"type": "call", "id": "e113-ws-1", "target": FB,
                                 "payload": {"type": "write", "path": "ws.txt", "bytes": s_ws}, "secret": ["bytes"]})).await?;
    c.need(r.get("error").is_none(), format!("ws marked write accepted: {}", short(&r, 200)));
    c.need(std::fs::read_to_string(served.join("ws.txt")).ok().as_deref() == Some(s_ws.as_str()), "the file on disk holds the CLEAR value (ws)");

    // 3 · a NESTED mark on update_agent — stored clear, sibling untouched
    let r = post(&hk, &root, json!({"type": "update_agent", "id": EB, "env": {"x": s_nest, "y": "plain"}}), &[("X-Fantastic-Secret", "env.x")]).await?;
    c.need(r.get("error").is_none(), format!("marked update_agent accepted: {}", short(&r, 200)));
    // THE RECORD: read where the kernel keeps it (the state folder, harness-owned),
    // once the write has landed.
    let eb_yaml = work.join(".fantastic/agents/web/agents/rest/agents").join(EB).join("agent.yaml");
    let ebrec = poll(Duration::from_secs(15), Duration::from_millis(100), || async {
        let d: Value = std::fs::read_to_string(&eb_yaml).ok().and_then(|t| serde_yaml::from_str(&t).ok()).unwrap_or(json!({}));
        Ok(fantastic_e2e::value::truthy(&d["env"]["x"]).then_some(d))
    })
    .await?
    .unwrap_or(json!({}));
    c.need(ebrec["env"] == json!({"x": s_nest, "y": "plain"}), format!("the record holds env.x CLEAR, env.y as sent: {}", ebrec["env"]));

    // 4 · the call rows in the memory store (each face's leg is the caller of its onward call;
    // every row this step reads has landed: the kernel flushes its rows on its own beat)
    poll(Duration::from_secs(15), Duration::from_millis(100), || async {
        let ok = !call_rows(&hk, "write", FB, "rest").await?.is_empty()
            && !call_rows(&hk, "write", FB, "ws").await?.is_empty()
            && call_rows(&hk, "update_agent", &root, "rest").await?.iter().any(|r| dig(r, "payload.env").is_object());
        Ok(ok.then_some(()))
    })
    .await?;
    let mut writes = call_rows(&hk, "write", FB, "rest").await?;
    writes.extend(call_rows(&hk, "write", FB, "ws").await?);
    let by_path = |p: &str| writes.iter().rev().find(|r| dig(r, "payload.path") == p).cloned().unwrap_or(json!({}));
    let (rw, ww) = (by_path("rest.txt"), by_path("ws.txt"));
    c.need(dig(&rw, "payload.bytes") == SHOWN, format!("REST write's call row shows bytes={}", dig(&rw, "payload.bytes")));
    c.need(rw["secret"] == json!(["bytes"]), format!("REST write's row records the marks: {}", rw["secret"]));
    c.need(dig(&ww, "payload.bytes") == SHOWN, format!("ws write's call row shows bytes={}", dig(&ww, "payload.bytes")));
    c.need(ww["secret"] == json!(["bytes"]), format!("ws write's row records the marks: {}", ww["secret"]));
    let rows = store_rows(&hk).await?;
    let legs: Vec<&Value> = rows.iter()
        .filter(|r| r["kind"] == "call" && r["verb"] == "inbound_call" && dig(r, "payload.item.target") == FB && dig(r, "payload.item.payload.type") == "write")
        .collect();
    c.need(
        legs.len() >= 2 && legs.iter().all(|r| dig(r, "payload.item.payload.bytes") == SHOWN),
        format!("the legs' inbound_call rows show {:?}", legs.iter().map(|r| dig(r, "payload.item.payload.bytes")).collect::<Vec<_>>()),
    );
    c.need(
        !legs.is_empty() && legs.iter().all(|r| r["secret"] == json!(["item.payload.bytes"])),
        format!("the legs' rows are marked under item.payload.: {:?}", legs.iter().map(|r| r["secret"].clone()).collect::<Vec<_>>()),
    );
    let ups: Vec<Value> = call_rows(&hk, "update_agent", &root, "rest").await?.into_iter()
        .filter(|r| dig(r, "payload.id") == EB && dig(r, "payload.env").is_object()).collect();
    let u = ups.last().cloned().unwrap_or(json!({}));
    c.need(
        dig(&u, "payload.env.x") == SHOWN && dig(&u, "payload.env.y") == "plain",
        format!("update_agent's row shows env={}", dig(&u, "payload.env")),
    );
    c.need(u["secret"] == json!(["env.x"]), format!("update_agent's row records the marks: {}", u["secret"]));
    let blob = Value::Array(store_rows(&hk).await?).to_string();
    c.need(!blob.contains(&s_rest) && !blob.contains(&s_ws), "the clear file values appear NOWHERE in the memory store");

    // 5 · the state stream and the inbox mirror
    let sent_events = || -> Vec<Value> {
        state.snapshot().into_iter()
            .filter(|f| f["kind"] == "send" && f["agent_id"] == FB && f["payload"]["type"] == "write").collect()
    };
    let evs = poll(Duration::from_secs(15), Duration::from_millis(100), || async {
        let e = sent_events();
        Ok((e.len() >= 2).then_some(e))
    })
    .await?;
    c.need(
        evs.as_ref().is_some_and(|e| e.iter().all(|f| dig(f, "payload.bytes") == SHOWN)),
        format!("state stream: {FB}'s write events show {:?}", evs.iter().flatten().map(|f| dig(f, "payload.bytes")).collect::<Vec<_>>()),
    );
    let snap = state.snapshot();
    let sblob = Value::Array(snap.clone()).to_string();
    c.need(!sblob.contains(&s_rest) && !sblob.contains(&s_ws), "the clear file values appear NOWHERE on the state stream (payload, summary)");
    let upd: Vec<&Value> = snap.iter().filter(|f| f["kind"] == "send" && f["payload"]["type"] == "update_agent").collect();
    c.need(
        !upd.is_empty() && upd.iter().all(|f| dig(f, "payload.env.x") == SHOWN),
        format!("state stream: update_agent's send event shows env.x={:?}", upd.iter().map(|f| dig(f, "payload.env.x")).collect::<Vec<_>>()),
    );
    c.need(
        upd.iter().all(|f| !json!({"payload": f["payload"], "summary": f["summary"]}).to_string().contains(&s_nest)),
        "state stream: update_agent's payload/summary never carry env.x clear",
    );
    let mir = poll(Duration::from_secs(15), Duration::from_millis(100), || async {
        let m: Vec<Value> = inbox.snapshot().into_iter().filter(|p| p["type"] == "write").collect();
        Ok((m.len() >= 2).then_some(m))
    })
    .await?;
    c.need(
        mir.as_ref().is_some_and(|m| m.iter().all(|p| p["bytes"] == SHOWN)),
        format!("inbox mirror to the watcher shows {:?}", mir.iter().flatten().map(|p| p["bytes"].clone()).collect::<Vec<_>>()),
    );
    let iblob = Value::Array(inbox.snapshot()).to_string();
    c.need(!iblob.contains(&s_rest) && !iblob.contains(&s_ws), "the clear file values appear NOWHERE in the inbox mirror");

    // read back AFTER the leak checks (a read's reply is the handler's answer)
    let rb = hk.send(FB, json!({"type": "read", "path": "rest.txt"})).await?;
    c.need(rb.data.to_string().contains(&s_rest), format!("read-back returns the CLEAR value: {}", short(&rb, 160)));

    // 6 · a mark naming nothing is skipped
    let r = post(&hk, FB, json!({"type": "write", "path": "skip.txt", "bytes": "x"}), &[("X-Fantastic-Secret", "nosuch.path")]).await?;
    c.need(r.get("error").is_none() && served.join("skip.txt").exists(), format!("a mark naming nothing is skipped, the call runs: {}", short(&r, 160)));

    // 7 · malformed / `type` — bad_arg secret, and the write never ran
    let bad_arg = |r: &Value| r["reason"] == "bad_arg" && r["arg"] == "secret";
    let r = post(&hk, FB, json!({"type": "write", "path": "bad1.txt", "bytes": s_bad}), &[("X-Fantastic-Secret", "a..b")]).await?;
    c.need(bad_arg(&r), format!("header `a..b` → bad_arg secret: {}", short(&r, 200)));
    let r = ws_call(port, json!({"type": "call", "id": "e113-ws-bad", "target": FB,
                                 "payload": {"type": "write", "path": "bad2.txt", "bytes": s_bad}, "secret": "bytes"})).await?;
    c.need(bad_arg(&r), format!("ws `secret` not a list → bad_arg secret: {}", short(&r, 200)));
    let r = post(&hk, FB, json!({"type": "write", "path": "bad3.txt", "bytes": s_bad}), &[("X-Fantastic-Secret", "type")]).await?;
    c.need(bad_arg(&r), format!("marking `type` → bad_arg secret: {}", short(&r, 200)));
    let r = ws_call(port, json!({"type": "call", "id": "e113-ws-type", "target": FB,
                                 "payload": {"type": "write", "path": "bad4.txt", "bytes": s_bad}, "secret": ["type"]})).await?;
    c.need(bad_arg(&r), format!("ws marking `type` → bad_arg secret: {}", short(&r, 200)));
    c.need(!(1..=4).any(|i| served.join(format!("bad{i}.txt")).exists()), "no refused write ran");

    drop(state);
    hk.close().await;
    Ok(())
}
