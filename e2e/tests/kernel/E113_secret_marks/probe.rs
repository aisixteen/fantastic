//! kernel/secret_marks — SECRET MARKS on a send item, through the two wire faces. NO MODEL.
//!
//! Why whole product: the REST header `X-Fantastic-Secret` and the packaged host's state folder and ledger are checked for the secret on disk; only the host turns a request into a marked send item.
//!
//! A send item may carry `secret: ["<dotted path>", …]` (paths into its payload).
//! The HANDLER gets the payload as sent; the kernel keeps and shows each marked
//! value as `[secret]`. What the kernel does with a mark (its rows, the state
//! stream, a watcher's mirror, a mark naming nothing, `type` or a malformed mark)
//! is checked in `fantastic-kernel`'s unit tests (`send/wire_tests.rs`). This probe
//! keeps what only the packaged host shows: the faces that turn a request into a
//! marked send item. On the PACKAGED host of `RUNTIME` (rust):
//!
//!   1. REST `X-Fantastic-Secret: bytes` on a `file_bridge` write → the file on disk
//!      holds the CLEAR value (the handler got it);
//!   2. a ws `call` frame's `secret` → the same, through the other face;
//!   3. a NESTED mark (`env.x`) on `update_agent` over REST → the record holds `env.x`
//!      clear, its sibling `env.y` untouched;
//!   4. the call rows in the memory store show `[secret]` at each marked path and the
//!      leg's own `inbound_call` row is marked under `item.payload.`; the clear value
//!      appears NOWHERE in the store;
//!   5. a malformed field is `bad_arg` `secret` (header `a..b`, a ws frame whose
//!      `secret` is not a list) and the refused write never ran.

use fantastic_e2e::host::{ensure_runtime, runtime, Call, Faces, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::stores::MEMORY;
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::ws::{call_answer, token};
use fantastic_e2e::{oslayer, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::Path;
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
    // FB and EB live under `rest` (position); `ws` reaches them by its seeded `rest` line.
    let mut hk = HostKernel::boot_with(spec, work, Faces::default()).await?;
    let root = hk.root_id.clone();
    let port = hk.port;

    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": FB,
                               "root": served.to_string_lossy(), "allow": ["."]})).await?;
    c.need(rec["id"] == FB, format!("create {FB}: {}", short(&rec, 200)));
    let rec = hk.create(json!({"parent_id": "rest", "handler_module": "exec_bridge.tools", "id": EB})).await?;
    c.need(rec["id"] == EB, format!("create {EB}: {}", short(&rec, 200)));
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

    // read back (a read's reply is the handler's answer)
    let rb = hk.send(FB, json!({"type": "read", "path": "rest.txt"})).await?;
    c.need(rb.data.to_string().contains(&s_rest), format!("read-back returns the CLEAR value: {}", short(&rb, 160)));

    // 5 · malformed — bad_arg secret, and the write never ran
    let bad_arg = |r: &Value| r["reason"] == "bad_arg" && r["arg"] == "secret";
    let r = post(&hk, FB, json!({"type": "write", "path": "bad1.txt", "bytes": s_bad}), &[("X-Fantastic-Secret", "a..b")]).await?;
    c.need(bad_arg(&r), format!("header `a..b` → bad_arg secret: {}", short(&r, 200)));
    let r = ws_call(port, json!({"type": "call", "id": "e113-ws-bad", "target": FB,
                                 "payload": {"type": "write", "path": "bad2.txt", "bytes": s_bad}, "secret": "bytes"})).await?;
    c.need(bad_arg(&r), format!("ws `secret` not a list → bad_arg secret: {}", short(&r, 200)));
    c.need(!(1..=2).any(|i| served.join(format!("bad{i}.txt")).exists()), "no refused write ran");

    hk.close().await;
    Ok(())
}
