//! kernel/container_bridge — the "each container is a unit at host:port" model, with NO shared or
//! user-defined network. NO MODEL.
//!
//! Why whole product: two containers of the shipped image are published on host ports and the ws_bridge dials across them through the host gateway; a real container runtime is the point.
//!
//! Two kernel CONTAINERS of the shipped image (A = client, B = server), each PUBLISHED on the host
//! (`-p port:port`, all interfaces). A's `ws_bridge` dials B through the built-in host-gateway name
//! `host.containers.internal:<port_b>`; the host forwards that to B's published port. That is how
//! one reaches a container on ANOTHER machine by its `ip:port`: the bridge is weak-binding by URL
//! and does not care whether the peer is a local container, a remote one or a bare host.
//!
//! It runs only where a container engine (`podman`, else `docker`) and the image
//! (`FANTASTIC_IMAGE`, default `fantastic:latest`, built by `sh container/build.sh`) exist; else it
//! skips by name. Both trees are seeded by the driver (`HostKernel::seed_tree`), each kernel binds
//! `0.0.0.0` in its container; B's web names the gateway as its `host` so its Host guard answers
//! the authority A dials. Then:
//!
//!   1. A's bridge `br` answers `reflect` connected, over A's REST on the published port;
//!   2. `forward` of a `reflect` to B's root through the bridge returns B's root (`id`, `tree`
//!      nesting B's own `web`): the reply crossed container to container.

use fantastic_e2e::host::{ensure_runtime, free_port, runtime, Faces, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::poll;
use fantastic_e2e::probe::{knob, Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "container_bridge", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The host as a container reaches it.
const GATEWAY: &str = "host.containers.internal";

fn engine() -> Option<PathBuf> {
    ["podman", "docker"].iter().find_map(|e| oslayer::which(e))
}

/// A container of `image`, running until [`Unit`] drops: the workdir bind-mounted at `/work`, the
/// port published on all interfaces.
struct Unit {
    engine: PathBuf,
    name: String,
}

impl Unit {
    fn start(engine: &Path, image: &str, work: &Path, port: u16, label: &str) -> Result<Self> {
        let name = format!("e2e-ctr-bridge-{label}-{port}");
        let _ = Command::new(engine).args(["rm", "-f", &name]).output();
        let out = Command::new(engine)
            .args(["run", "-d", "--name", &name, "-p", &format!("{port}:{port}"), "-v"])
            .arg(format!("{}:/work", oslayer::absolute(work).display()))
            .args(["-e", "FANTASTIC_RUNTIME=rust", "-e", &format!("FANTASTIC_PORT={port}"), image])
            .output()?;
        if !out.status.success() {
            return Err(format!("container {label} did not start: {}{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout)).into());
        }
        Ok(Self { engine: engine.to_path_buf(), name })
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        let _ = Command::new(&self.engine).args(["rm", "-f", &self.name]).output();
    }
}

/// Rewrite the seeded `web` record: bind every interface, and (optionally) name the host the
/// guard answers.
fn open_web(work: &Path, host: Option<&str>) -> Result<()> {
    let f = work.join(".fantastic/agents/web/agent.yaml");
    let mut rec: Value = serde_yaml::from_str(&std::fs::read_to_string(&f)?)?;
    rec["bind"] = json!("0.0.0.0");
    if let Some(h) = host {
        rec["host"] = json!(h);
    }
    std::fs::write(f, serde_yaml::to_string(&rec)?)?;
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let Some(engine) = engine() else { return Ok(Outcome::Skip("no podman or docker on the PATH".into())) };
    let image = knob("FANTASTIC_IMAGE").unwrap_or_else(|| "fantastic:latest".into());
    let present = Command::new(&engine).args(["image", "inspect", &image]).output().is_ok_and(|o| o.status.success());
    if !present {
        return Ok(Outcome::Skip(format!("image {image:?} is not built (sh container/build.sh)")));
    }
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let base = oslayer::mkdtemp("e2e-container-bridge-")?;
    let mut c = Checks::new();
    let r = steps(&spec, &engine, &image, &base, &mut c).await;
    let _ = std::fs::remove_dir_all(&base);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &KernelSpec, engine: &Path, image: &str, base: &Path, c: &mut Checks) -> Result<()> {
    let (wa, wb) = (base.join("A"), base.join("B"));
    std::fs::create_dir_all(&wa)?;
    std::fs::create_dir_all(&wb)?;
    let (port_a, port_b) = (free_port()?, free_port()?);
    HostKernel::seed_tree(spec, &wa, Faces { reach: vec!["br".into()], port: Some(port_a), ..Faces::default() })?;
    HostKernel::seed_tree(spec, &wb, Faces { port: Some(port_b), ..Faces::default() })?;
    open_web(&wa, None)?;
    open_web(&wb, Some(GATEWAY))?;
    // Only A gets a bridge; it dials B at the HOST-GATEWAY name (127.0.0.1 inside A is A's own
    // loopback). `peer_id: ws` is B's ws leg.
    let br = wa.join(".fantastic/agents/web/agents/rest/agents/br");
    std::fs::create_dir_all(&br)?;
    std::fs::write(
        br.join("agent.yaml"),
        serde_yaml::to_string(&json!({"id": "br", "handler_module": "ws_bridge.tools", "parent_id": "rest", "transport": "ws",
                                      "host": GATEWAY, "port": port_b, "peer_id": "ws"}))?,
    )?;

    // B (the server) first, then A; both published on every interface.
    let _b = Unit::start(engine, image, &wb, port_b, "B")?;
    let _a = Unit::start(engine, image, &wa, port_a, "A")?;
    for (port, who) in [(port_b, "B"), (port_a, "A")] {
        let up = poll(Duration::from_secs(60), Duration::from_millis(300), || async {
            Ok(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok().map(|_| ()))
        })
        .await?;
        c.need(up.is_some(), format!("container {who} serves on :{port}"));
    }
    let a = HostKernel::attach(spec, &wa, port_a);
    let booted = a.send("br", json!({"type": "boot"})).await?;
    c.need(!fantastic_e2e::value::truthy(&booted["error"]), format!("A's bridge boots: {}", short(&booted.data, 200)));
    let rf = a.send("br", json!({"type": "reflect"})).await?;
    c.need(rf["connected"] == true, format!("A's bridge is connected to B at {GATEWAY}:{port_b}: {}", short(&rf.data, 200)));
    let reply = a.send("br", json!({"type": "forward", "target": "kernel_state", "payload": {"type": "reflect"}})).await?;
    let ids: Vec<&str> = reply["tree"]["children"].as_array().into_iter().flatten().filter_map(|k| k["id"].as_str()).collect();
    c.need(reply["id"] == "kernel_state" && ids.contains(&"web"),
           format!("B's root came back across the bridge (its seeded `web` in the tree): {}", short(&reply.data, 200)));
    Ok(())
}
