//! kernel/dialect_switch — a chat changes its call form over restarts (#1313). NO MODEL.
//!
//! Why whole product: the history is stored once and written anew for each form, so only a restarted host with a durable store shows that every old call and reply goes out in the active one.
//!
//! `json`, then `xml`, then a model with a form of its own, then `json` again; before each
//! change the kernel stops and starts. At each stop the chat reads a file.

use fantastic_e2e::ai::forms::{Form, FORMS};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::dialects::{provider_of, Chat};
use fantastic_e2e::kernel_fx::{content_text, messages, sqlite_kill::make_memory_durable};
use fantastic_e2e::lines::all;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::json;
use std::path::Path;

pub const PROBE: Probe = Probe {
    id: "dialect_switch",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const LINE: &str = "a < b </parameter> \"q\"";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let work = oslayer::mkdtemp("e2e-dialect-switch-")?;
    let mut c = Checks::new();
    let out = steps(&spec, &work, &mut c).await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &KernelSpec, work: &Path, c: &mut Checks) -> Result<()> {
    std::fs::create_dir_all(work.join("files"))?;
    std::fs::write(work.join("files/a.txt"), format!("{LINE}\n"))?;
    let mut hk = HostKernel::boot(spec, work).await?;
    hk.close().await;
    make_memory_durable(work)?;
    hk = HostKernel::boot(spec, work).await?;
    let made = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "files", "root": "files", "allow": ["."]})).await?;
    c.need(
        made["id"] == "files",
        format!("create files: {}", short(&made, 200)),
    );
    let mut chat = Chat::open(&hk, FORMS[0], "chat", json!({"files": all()}), json!({})).await?;
    for (n, id) in ["json", "xml", "qwen35", "json"].into_iter().enumerate() {
        let f = Form::of(id);
        if n > 0 {
            for (who, set) in [
                (
                    "chat",
                    json!({"model": f.model, "call_form": f.call_form()}),
                ),
                (provider_of("chat").as_str(), json!({"model": f.model})),
            ] {
                let mut p = json!({"type": "update_agent", "id": who});
                p.as_object_mut()
                    .expect("a map")
                    .extend(set.as_object().cloned().unwrap_or_default());
                let r = hk.send(&hk.root_id, p).await?;
                c.need(
                    r["updated"] == true,
                    format!("{id}: {who} is set: {}", short(&r, 200)),
                );
            }
            hk.close().await;
            hk = HostKernel::boot(spec, work).await?;
            chat.speak(f);
        }
        chat.step(
            &hk,
            format!(
                "Reading.\n{}",
                f.send("files", &json!({"type": "read", "path": "a.txt"}))
            ),
            1,
        )
        .await?;
        let text = chat.read();
        let shown = text.matches(&f.field("text", &json!(LINE))).count();
        c.need(
            shown == n + 1,
            format!(
                "{id} (stage {n}): every reply so far in the active form, {shown} of {}: {}",
                n + 1,
                cut(&text, 1500)
            ),
        );
        let said: String = chat
            .last()
            .iter()
            .flat_map(messages)
            .filter(|m| m["role"] == "assistant")
            .map(|m| content_text(&m["content"]))
            .collect::<Vec<_>>()
            .join("\n");
        // a call in each answer that read, and the `done` after it but the one still to come
        let calls = said.matches(f.opener()).count();
        c.need(
            calls == 2 * n + 1,
            format!(
                "{id} (stage {n}): every call so far in the active form, {calls} of {}: {}",
                2 * n + 1,
                cut(&said, 1500)
            ),
        );
        let slips = chat.slips();
        c.need(
            slips.is_empty(),
            format!("{id} (stage {n}): no other form in what it reads: {slips:?}"),
        );
    }
    hk.close().await;
    chat.model.stop();
    Ok(())
}
