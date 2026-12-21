//! kernel/dialect_peer — a chat in our `xml` form calls an agent of another kernel (#1313). NO MODEL.
//!
//! Why whole product: the bridge only carries the call, so the types are read by the entry of an agent in another process, over a real socket.

use fantastic_e2e::ai::forms::Form;
use fantastic_e2e::host::{ensure_runtime, runtime, Faces, HostKernel};
use fantastic_e2e::kernel_fx::{dialects::Chat, until};
use fantastic_e2e::lines::all;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe {
    id: "dialect_peer",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let (near, far) = (
        oslayer::mkdtemp("e2e-dialect-near-")?,
        oslayer::mkdtemp("e2e-dialect-far-")?,
    );
    let mut there = HostKernel::boot_with(
        &spec,
        &far,
        Faces {
            reach: vec!["fb".into()],
            ..Faces::default()
        },
    )
    .await?;
    let here = HostKernel::boot(&spec, &near).await;
    let mut c = Checks::new();
    let out = match here {
        Ok(mut here) => {
            let out = steps(&here, &there, &far, &mut c).await;
            here.close().await;
            out
        }
        Err(e) => Err(e),
    };
    there.close().await;
    for d in [near, far] {
        let _ = std::fs::remove_dir_all(d);
    }
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(here: &HostKernel, there: &HostKernel, far: &Path, c: &mut Checks) -> Result<()> {
    std::fs::create_dir_all(far.join("data"))?;
    std::fs::write(far.join("data/a.txt"), "one\ntwo < 2\nthree\n")?;
    let made = there.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "fb", "root": "data", "allow": ["."]})).await?;
    c.need(
        made["id"] == "fb",
        format!("the far file agent: {}", short(&made, 200)),
    );
    let made = here
        .create(json!({"parent_id": "rest", "handler_module": "ws_bridge.tools", "id": "br", "transport": "ws", "host": "127.0.0.1", "port": there.port, "peer_id": "ws"}))
        .await?;
    c.need(
        made["id"] == "br",
        format!("the bridge: {}", short(&made, 200)),
    );
    let up = until(Duration::from_secs(20), || async {
        Ok(here.send("br", json!({"type": "reflect"})).await?["connected"] == true)
    })
    .await?;
    c.need(up, "the bridge is connected");
    let f = Form::of("xml");
    let chat = Chat::open(here, f, "chat", json!({"br": all()}), json!({})).await?;
    let read = |limit: serde_json::Value| {
        f.send("br", &json!({"type": "forward", "target": "fb", "payload": {"type": "read", "path": "a.txt", "offset": 1, "limit": limit}}))
    };
    chat.step(here, read(json!(1)), 1).await?;
    let got = chat.reply("br", "forward");
    c.need(
        got.contains(&f.field("text", &json!("two < 2")))
            && !got.contains("three")
            && !got.contains(">one<"),
        format!(
            "the far entry reads the numbers, the reply is in the chat's form: {}",
            cut(&got, 600)
        ),
    );
    chat.step(here, read(json!("many")), 1).await?;
    let told = chat.reply("br", "forward");
    c.need(
        told.contains(f.reply_opener())
            && ["limit", "many", "bad_arg"]
                .iter()
                .all(|w| told.contains(w)),
        format!(
            "the far entry refuses a wrong one, in the chat's form: {}",
            cut(&told, 700)
        ),
    );
    let slips = chat.slips();
    c.need(
        slips.is_empty(),
        format!("no other form in what it reads: {slips:?}"),
    );
    Ok(())
}
