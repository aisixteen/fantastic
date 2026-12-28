//! kernel/drop_corrected — a corrected wrong answer leaves its words in the model's view and
//! nothing else (#1333). NO MODEL.
//!
//! Why whole product: what the model's server has cached is what it received, so only the requests of the packaged host, before and after a restart on a durable store, show that dropping an answer breaks nothing.
//!
//! One chat with `drop_corrected: true` reads a file, answers once in a form that is not its own
//! and is asked again, reads the file again, writes a report with a call in that other form and is
//! asked again; the kernel stops and starts; it reads once more. Each right answer after a wrong one
//! is text with no call (#1359).

use fantastic_e2e::ai::forms::Form;
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel, KernelSpec};
use fantastic_e2e::kernel_fx::dialects::Chat;
use fantastic_e2e::kernel_fx::{content_text, messages, sqlite_kill::make_memory_durable};
use fantastic_e2e::lines::all;
use fantastic_e2e::mocks::Request;
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::{cut, short};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::path::Path;

pub const PROBE: Probe = Probe {
    id: "drop_corrected",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

/// What the answer with the wrong call says before it.
const SAID: &str = "Reading it my own way.";
/// What the second answer with the wrong call says before it.
const REPORT: &str = "The report: the file holds one line.";
/// How the note that asks again opens.
const NOTE: &str = "[malformed call";

async fn main(ctx: Ctx) -> Result<Outcome> {
    let spec = ensure_runtime(&ctx.repo, &runtime(&ctx.runtime)?)?;
    let work = oslayer::mkdtemp("e2e-drop-corrected-")?;
    let mut c = Checks::new();
    let out = steps(&spec, &work, &mut c).await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// Whether a request holds the wrong call or a note that asks again.
fn holds(req: &Request, call: &str) -> bool {
    messages(req).iter().any(|m| {
        let text = content_text(&m["content"]);
        text.contains(call) || text.starts_with(NOTE)
    })
}

/// Whether `next` is the messages of `prev`, unchanged, and `more` after them.
fn extends(prev: &Request, next: &Request, more: usize) -> bool {
    let (p, n) = (messages(prev), messages(next));
    n.len() == p.len() + more && n[..p.len()] == p[..]
}

async fn steps(spec: &KernelSpec, work: &Path, c: &mut Checks) -> Result<()> {
    std::fs::create_dir_all(work.join("files"))?;
    std::fs::write(work.join("files/a.txt"), "one line\n")?;
    let mut hk = HostKernel::boot(spec, work).await?;
    hk.close().await;
    make_memory_durable(work)?;
    hk = HostKernel::boot(spec, work).await?;
    let made = hk.create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "files", "root": "files", "allow": ["."]})).await?;
    c.need(
        made["id"] == "files",
        format!("create files: {}", short(&made, 200)),
    );
    let (own, other) = (Form::of("qwen3"), Form::of("xml"));
    let call = json!({"type": "read", "path": "a.txt"});
    let read = format!("Reading.\n{}", own.send("files", &call));
    let wrong = other.send("files", &call);
    let chat = Chat::open(
        &hk,
        own,
        "chat",
        json!({"files": all()}),
        json!({"drop_corrected": true}),
    )
    .await?;

    // requests 0-1: a read and its reply; 2-3: the wrong call and its re-ask; 4-5: a read again;
    // 6-7: the report and its re-ask
    chat.step(&hk, read.clone(), 1).await?;
    chat.step(&hk, format!("{SAID}\n{wrong}"), 0).await?;
    chat.step(&hk, read.clone(), 1).await?;
    chat.step(&hk, format!("{REPORT}\n{wrong}"), 0).await?;
    // 8-9: a read after a restart, which first asks the model what of its history it wants
    hk.close().await;
    hk = HostKernel::boot(spec, work).await?;
    chat.step(&hk, read, 1).await?;

    let all = chat.model.passes();
    let held: Vec<usize> = (0..all.len()).filter(|k| holds(&all[*k], &wrong)).collect();
    c.need(
        held == [3, 7],
        format!(
            "the wrong call and the notes are in their re-asks and in no other request: {held:?}"
        ),
    );
    // the chat's own requests: the ones that open with its system block
    let block = all.first().and_then(|r| messages(r).first().cloned());
    let reqs: Vec<&Request> = all
        .iter()
        .filter(|r| messages(r).first() == block.as_ref())
        .collect();
    c.need(
        reqs.len() == 10,
        format!("two requests a step: {} of {}", reqs.len(), all.len()),
    );
    // (request, the one it extends, the messages after it): the restart adds a row of its own
    for (k, from, more) in [
        (1, 0, 2),
        (2, 1, 2),
        (3, 2, 2),
        (4, 2, 2),
        (5, 4, 2),
        (6, 5, 2),
        (7, 6, 2),
        (8, 6, 3),
        (9, 8, 2),
    ] {
        let (Some(prev), Some(next)) = (reqs.get(from), reqs.get(k)) else {
            break;
        };
        c.need(
            extends(prev, next, more),
            format!(
                "request {k} is request {from} and {more} messages more: {} after {}: {}",
                messages(next).len(),
                messages(prev).len(),
                cut(
                    &Value::Array(messages(next)[1..].to_vec()).to_string(),
                    1500
                )
            ),
        );
    }
    // what a wrong answer said opens the answer after it, once, over the restart too
    for (words, first, at) in [(SAID, 4, 2), (REPORT, 8, 6)] {
        for (k, req) in reqs.iter().enumerate().skip(first) {
            let place = reqs.get(at).map_or(0, |r| messages(r).len());
            let told: Vec<(usize, String)> = messages(req)
                .iter()
                .enumerate()
                .filter(|(_, m)| m["role"] == "assistant")
                .map(|(i, m)| (i, content_text(&m["content"])))
                .filter(|(_, text)| text.contains(words))
                .collect();
            c.need(
                told.len() == 1
                    && told[0].0 == place
                    && told[0].1.starts_with(&format!("{words}\n\n")),
                format!("request {k}: `{words}` opens message {place} and no other: {told:?}"),
            );
        }
    }
    let h = hk
        .send("chat", json!({"type": "history", "limit": 500}))
        .await?;
    let kept: Vec<String> = h["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["kind"] == "attempt")
        .map(|r| r["head"].as_str().unwrap_or("").to_string())
        .collect();
    c.need(
        kept.len() == 4
            && kept[0].contains(SAID)
            && kept[1].starts_with(NOTE)
            && kept[2].contains(REPORT)
            && kept[3].starts_with(NOTE),
        format!("the store keeps the wrong answers and their notes: {kept:?}"),
    );
    hk.close().await;
    chat.model.stop();
    Ok(())
}
