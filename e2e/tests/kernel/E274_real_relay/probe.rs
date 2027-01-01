//! kernel/real_relay — the relay MATRIX against the real relay kernel, not a stub. NO MODEL.
//!
//! Why whole product: the real relay program carries frames between two packaged kernels over a real socket under the group password; a stub would hide what the relay does.
//!
//! The relay is a program of its own on this base, named by `RELAY`; without it, or without the
//! file, the test skips by name. It is a kernel with one more bundle, `relay.tools`: the test boots
//! it as it boots the other two and makes the relay's agent, its password in that kernel's own
//! `creds` store. A connector dials `ws://<host>/<guid>` with the password in `X-Fantastic-Auth`
//! and the `fantastic.relay.v1` subprotocol, and the relay carries by `target`. Two packaged
//! kernels each hold a `relay_connector` leg `rly` (the password read from their `creds` store,
//! never on the leg's record) and a `file_bridge` `fb`:
//!
//!   1. ANY TO ANY: both legs come up, and a `forward` of a `reflect` to `fb` round-trips the other
//!      kernel's agent, both ways;
//!   2. THE OUTSIDER: a dial with a DIFFERENT password is refused at the websocket upgrade (the
//!      connection password is checked once, there); the right password dials;
//!   3. THE SERVING LEG'S LINES: P's leg without its `fb` line refuses K's tunneled call
//!      `unknown_agent` while P's own call to K still answers; with the line back, K's call serves again;
//!   4. A KERNEL THAT IS NOT THERE: with P gone, K's call to it ends at once, naming why, and
//!      not at its deadline;
//!   5. RECONNECT AFTER A RELAY RESTART: the relay is ended (both legs go `connected: false`) and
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
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

pub const PROBE: Probe = Probe { id: "real_relay", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const PW_VAR: &str = "E2E_REAL_RELAY_PASSWORD";
const REACH: [&str; 3] = ["fb", "rly", "creds"];
const SUBPROTOCOL: &str = "fantastic.relay.v1";

/// The relay: its program booted on `work`, and its agent listening on `port`.
struct Relay {
    spec: KernelSpec,
    work: PathBuf,
    port: u16,
    password: String,
    kernel: Option<HostKernel>,
}

impl Relay {
    async fn boot(&mut self) -> Result<()> {
        let faces = Faces { reach: vec!["creds".into(), "relay".into()], ..Faces::default() };
        self.kernel = Some(HostKernel::boot_with(&self.spec, &self.work, faces).await?);
        Ok(())
    }

    /// Its agent, made once; a later boot of the same folder starts it by itself.
    async fn make(&self, c: &mut Checks) -> Result<()> {
        let k = self.kernel.as_ref().ok_or("the relay does not run")?;
        let refs = json!({"relay": {"host": "127.0.0.1", "env": {"password": PW_VAR}}});
        send(k, &k.root_id.clone(), json!({"type": "update_agent", "id": "creds", "refs": refs})).await?;
        let made = k
            .create(json!({"parent_id": "rest", "handler_module": "relay.tools", "id": "relay", "port": self.port,
                "credentials": {"store": "creds", "ref": "relay"}, "can": {"creds": {"call": ["get"]}}}))
            .await?;
        c.need(made["id"] == "relay", format!("the relay's agent: {}", short(&made.data, 200)));
        let up = send(k, "relay", json!({"type": "boot"})).await?;
        c.need(up["running"] == true, format!("the relay listens: {}", short(&up, 200)));
        Ok(())
    }

    async fn stop(&mut self) {
        if let Some(mut k) = self.kernel.take() {
            k.close().await;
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

fn reach() -> Faces {
    Faces { reach: REACH.iter().map(|s| (*s).to_string()).collect(), ..Faces::default() }
}

async fn boot_kernel(spec: &KernelSpec, work: &Path) -> Result<HostKernel> {
    let k = HostKernel::boot_with(spec, work, reach()).await?;
    let rec = k
        .create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "fb", "root": "data", "allow": ["."]}))
        .await?;
    if rec["id"] != "fb" {
        return Err(format!("create fb: {}", short(&rec.data, 200)).into());
    }
    Ok(k)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let Some(program) = knob("RELAY").map(PathBuf::from).filter(|p| p.is_file()) else {
        return Ok(Outcome::Skip("RELAY does not name the relay's program".into()));
    };
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let pw = format!("relay-e2e-{}", &token("pw")[..16]);
    std::env::set_var(PW_VAR, &pw); // the creds STORE reads it (env backend); before boot
    let (kwork, pwork) = (oslayer::mkdtemp("e2e-real-relay-k-")?, oslayer::mkdtemp("e2e-real-relay-p-")?);
    let rwork = oslayer::mkdtemp("e2e-real-relay-r-")?;
    for w in [&kwork, &pwork] {
        std::fs::create_dir_all(w.join("data"))?;
    }
    let mut c = Checks::new();
    let mut own = spec.clone();
    own.cmd = vec![program, "--headless".into()]; // a program with a screen of its own
    let mut rl = Relay { spec: own, work: rwork.clone(), port: free_port()?, password: pw, kernel: None };
    let r = steps(&spec, &mut rl, &kwork, &pwork, &mut c).await;
    rl.stop().await;
    let _ = std::fs::remove_dir_all(&rwork);
    let _ = std::fs::remove_dir_all(&kwork);
    let _ = std::fs::remove_dir_all(&pwork);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &KernelSpec, rl: &mut Relay, kwork: &Path, pwork: &Path, c: &mut Checks) -> Result<()> {
    rl.boot().await?;
    rl.make(c).await?;
    let mut k = boot_kernel(spec, kwork).await?;
    let mut p = boot_kernel(spec, pwork).await?;
    let r = body(&k, &mut p, (spec, pwork), rl, c).await;
    k.close().await;
    p.close().await;
    r
}

async fn body(k: &HostKernel, p: &mut HostKernel, p_is: (&KernelSpec, &Path), rl: &mut Relay, c: &mut Checks) -> Result<()> {
    // 1 · any to any
    relay::attach_leg(k, rl.port, "g-k", "g-p", PW_VAR, c).await?;
    relay::attach_leg(p, rl.port, "g-p", "g-k", PW_VAR, c).await?;
    for (x, who) in [(k, "K"), (&*p, "P")] {
        let (up, rf) = relay::leg_is(x, true, Duration::from_secs(20)).await?;
        c.need(up, format!("{who}'s leg is connected to the real relay: {}", short(&rf, 200)));
    }
    for (x, who) in [(k, "K→P"), (&*p, "P→K")] {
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

    // 4 · a kernel that is not there
    p.close().await;
    let asked = Instant::now();
    let r = fwd(k).await?;
    c.need(
        r["error"] == "bridge.forward: the other kernel is not connected to the relay" && asked.elapsed() < Duration::from_secs(20),
        format!("K's call to a kernel that left the relay ends at once: {}", short(&r, 200)),
    );
    *p = HostKernel::boot_with(p_is.0, p_is.1, reach()).await?;
    let (up, rf) = relay::leg_is(p, true, Duration::from_secs(20)).await?;
    c.need(up, format!("P started again connects by itself: {}", short(&rf, 160)));
    let r = fwd(k).await?;
    c.need(r["id"] == "fb", format!("K→P answers again: {}", short(&r, 200)));

    // 5 · reconnect after the relay restarts
    rl.stop().await;
    for (x, who) in [(k, "K"), (&*p, "P")] {
        let (down, _) = relay::leg_is(x, false, Duration::from_secs(30)).await?;
        c.need(down, format!("{who}'s leg reflects connected:false once the relay is gone"));
    }
    rl.boot().await?;
    for (x, who) in [(k, "K"), (&*p, "P")] {
        let (up, rf) = relay::leg_is(x, true, Duration::from_secs(60)).await?;
        c.need(up, format!("{who}'s leg is back after the relay restart, by itself: {}", short(&rf, 200)));
    }
    let r = fwd(k).await?;
    c.need(r["id"] == "fb", format!("K→P answers through the restarted relay: {}", short(&r, 200)));
    Ok(())
}
