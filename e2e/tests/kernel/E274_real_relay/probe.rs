//! kernel/real_relay — the relay MATRIX against the real relay kernel, not a stub. NO MODEL.
//!
//! Why whole product: the real `relayd` binary routes between two packaged kernels over a real socket under the group password; a stub would hide what the relay does.
//!
//! `relayd` (our relay: a kernel router) is named by `RELAYD`; without it, or without the file, the
//! test skips by name. It listens on loopback with the group password as its connection secret
//! (`FANTASTIC_GROUP_TOKEN`, `RELAY_INGRESS_RULE=password_ingress`); a connector dials `ws://<host>/<guid>`
//! with the password in `X-Fantastic-Auth` and the `fantastic.relay.v1` subprotocol, and the relay routes
//! by `target`. Two packaged kernels each hold a `relay_connector` leg `rly` (the password read from
//! their `creds` store, never on the leg's record) and a `file_bridge` `fb`:
//!
//!   1. ANY TO ANY: both legs come up, and a `forward` of a `reflect` to `fb` round-trips the other
//!      kernel's agent, both ways;
//!   2. THE OUTSIDER: a dial with a DIFFERENT password is refused at the websocket upgrade (the
//!      connection password is checked once, there); the right password dials;
//!   3. THE SERVING LEG'S LINES: P's leg without its `fb` line refuses K's tunneled call
//!      `unknown_agent` while P's own call to K still answers; with the line back, K's call serves again;
//!   4. RECONNECT AFTER A RELAY RESTART: the relay is killed (both legs go `connected: false`) and
//!      started again on the same port; both legs come back by themselves and a `forward` answers.
//!
//! The stub-relay half (binary frames, the dial recorded) is `kernel_bridges`.

use fantastic_e2e::host::{ensure_runtime, free_port, runtime, Faces, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::relay;
use fantastic_e2e::probe::{knob, Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::ws::token;
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

pub const PROBE: Probe = Probe { id: "real_relay", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PW_VAR: &str = "E2E_REAL_RELAY_PASSWORD";
const REACH: [&str; 3] = ["fb", "rly", "creds"];
const SUBPROTOCOL: &str = "fantastic.relay.v1";

/// The relay kernel as a child, killed with its group when dropped or [`Relayd::stop`]ped.
struct Relayd {
    bin: PathBuf,
    port: u16,
    password: String,
    child: Option<std::process::Child>,
}

impl Relayd {
    async fn start(bin: &Path, port: u16, password: &str) -> Result<Self> {
        let mut cmd = std::process::Command::new(bin);
        cmd.env("RELAY_LISTEN_ADDR", format!("127.0.0.1:{port}"))
            .env("FANTASTIC_GROUP_TOKEN", password)
            .env("RELAY_INGRESS_RULE", "password_ingress")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = oslayer::group_std(&mut cmd).spawn()?;
        let mut r = Self { bin: bin.to_path_buf(), port, password: password.to_string(), child: Some(child) };
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                return Ok(r);
            }
            if r.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(Some(_)))) {
                return Err("relayd exited before it listened".into());
            }
            // NO EVENT: relayd's port opens with no notice to the run
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("relayd did not listen on :{port}").into())
    }

    /// Kill it and wait for the port to free.
    async fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            oslayer::kill_group(child.id());
            let _ = child.wait();
        }
    }

    async fn restart(&mut self) -> Result<()> {
        self.stop().await;
        *self = Self::start(&self.bin.clone(), self.port, &self.password.clone()).await?;
        Ok(())
    }
}

impl Drop for Relayd {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            oslayer::kill_group(child.id());
            let _ = child.wait();
        }
    }
}

/// A raw dial of the relay as guid `guid` with `password`: whether the upgrade was accepted.
async fn dial(port: u16, guid: &str, password: &str) -> bool {
    let Ok(mut req) = format!("ws://127.0.0.1:{port}/{guid}").into_client_request() else { return false };
    let (Ok(auth), Ok(proto)) = (HeaderValue::from_str(password), HeaderValue::from_str(SUBPROTOCOL)) else { return false };
    req.headers_mut().insert("X-Fantastic-Auth", auth);
    req.headers_mut().insert("Sec-WebSocket-Protocol", proto);
    tokio_tungstenite::connect_async(req).await.is_ok()
}

async fn send(k: &HostKernel, target: &str, payload: Value) -> Result<Value> {
    Ok(k.send_timeout(target, payload, Duration::from_secs(60)).await?.data)
}

async fn fwd(k: &HostKernel) -> Result<Value> {
    send(k, "rly", json!({"type": "forward", "target": "fb", "payload": {"type": "reflect"}})).await
}

async fn boot_kernel(spec: &KernelSpec, work: &Path) -> Result<HostKernel> {
    let k = HostKernel::boot_with(spec, work, Faces { reach: REACH.iter().map(|s| (*s).to_string()).collect(), ..Faces::default() }).await?;
    let rec = k
        .create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "fb", "root": "data", "allow": ["."]}))
        .await?;
    if rec["id"] != "fb" {
        return Err(format!("create fb: {}", short(&rec.data, 200)).into());
    }
    Ok(k)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let Some(relayd) = knob("RELAYD").map(PathBuf::from).filter(|p| p.is_file()) else {
        return Ok(Outcome::Skip("RELAYD does not name a relay (relayd) binary".into()));
    };
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let pw = format!("relay-e2e-{}", &token("pw")[..16]);
    std::env::set_var(PW_VAR, &pw); // the creds STORE reads it (env backend); before boot
    let (kwork, pwork) = (oslayer::mkdtemp("e2e-real-relay-k-")?, oslayer::mkdtemp("e2e-real-relay-p-")?);
    for w in [&kwork, &pwork] {
        std::fs::create_dir_all(w.join("data"))?;
    }
    let mut c = Checks::new();
    let r = steps(&spec, &relayd, &pw, &kwork, &pwork, &mut c).await;
    let _ = std::fs::remove_dir_all(&kwork);
    let _ = std::fs::remove_dir_all(&pwork);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &KernelSpec, relayd: &Path, pw: &str, kwork: &Path, pwork: &Path, c: &mut Checks) -> Result<()> {
    let port = free_port()?;
    let mut rl = Relayd::start(relayd, port, pw).await?;
    let mut k = boot_kernel(spec, kwork).await?;
    let mut p = boot_kernel(spec, pwork).await?;
    let r = body(&k, &p, &mut rl, c).await;
    k.close().await;
    p.close().await;
    r
}

async fn body(k: &HostKernel, p: &HostKernel, rl: &mut Relayd, c: &mut Checks) -> Result<()> {
    // 1 · any to any
    relay::attach_leg(k, rl.port, "g-k", "g-p", PW_VAR, c).await?;
    relay::attach_leg(p, rl.port, "g-p", "g-k", PW_VAR, c).await?;
    for (x, who) in [(k, "K"), (p, "P")] {
        let (up, rf) = relay::leg_is(x, true, Duration::from_secs(20)).await?;
        c.need(up, format!("{who}'s leg is connected to the real relay: {}", short(&rf, 200)));
    }
    for (x, who) in [(k, "K→P"), (p, "P→K")] {
        let r = fwd(x).await?;
        c.need(r["id"] == "fb", format!("{who} · a forwarded reflect round-trips through the relay: {}", short(&r, 200)));
    }

    // 2 · the outsider
    let wrong = dial(rl.port, "g-out", "not-the-group-password").await;
    c.need(!wrong, "a dial with a different password is refused at the upgrade");
    let right = dial(rl.port, "g-in", &rl.password).await;
    c.need(right, "a dial with the group password is accepted");

    // 3 · the serving leg's lines
    let u = send(p, &p.root_id.clone(), json!({"type": "update_agent", "id": "rly", "can": relay::lines(false)})).await?;
    c.need(u["updated"] == true, format!("P's serving leg loses its fb line: {}", short(&u, 160)));
    let r = fwd(k).await?;
    c.need(r["reason"] == "unknown_agent", format!("K→P is refused by the leg's lines: {}", short(&r, 200)));
    let r = fwd(p).await?;
    c.need(r["id"] == "fb", format!("P→K still answers (K's leg holds its line): {}", short(&r, 200)));
    send(p, &p.root_id.clone(), json!({"type": "update_agent", "id": "rly", "can": relay::lines(true)})).await?;
    let r = fwd(k).await?;
    c.need(r["id"] == "fb", format!("K→P serves again once the line is back: {}", short(&r, 200)));

    // 4 · reconnect after the relay restarts
    rl.stop().await;
    for (x, who) in [(k, "K"), (p, "P")] {
        let (down, _) = relay::leg_is(x, false, Duration::from_secs(30)).await?;
        c.need(down, format!("{who}'s leg reflects connected:false once the relay is gone"));
    }
    rl.restart().await?;
    for (x, who) in [(k, "K"), (p, "P")] {
        let (up, rf) = relay::leg_is(x, true, Duration::from_secs(60)).await?;
        c.need(up, format!("{who}'s leg is back after the relay restart, by itself: {}", short(&rf, 200)));
    }
    let r = fwd(k).await?;
    c.need(r["id"] == "fb", format!("K→P answers through the restarted relay: {}", short(&r, 200)));
    Ok(())
}
