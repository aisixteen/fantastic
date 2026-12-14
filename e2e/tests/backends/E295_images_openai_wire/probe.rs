//! backends/images_openai_wire — an image in a chat, on an OpenAI-compatible wire (#622). NO MODEL.
//!
//! Why whole product: the image is read through the chat's file bridge, kept in the chat's
//! store, its bytes cross the kernel's binary path to the provider, and the provider's
//! capability comes from a `setting` row in the provider's own store; the request body is
//! read at a live server. No crate unit joins all of them.
//!
//! A scripted OpenAI-compatible chat server (the shared vLLM mock: every request body
//! recorded) and, on the PACKAGED host of `RUNTIME` (rust), every call through `web_rest`:
//! a `file_bridge` exposing `red.png` (the work folder), a store that holds each provider's
//! `capabilities` setting, and per backend (`openai_backend`, `vllm_backend`) a provider
//! and an `ai_chat.tools` chat with `file_bridge_id`. Then, for each backend:
//!
//!   1. the setting says the model takes images: `send {text, images: [{path}]}` reaches the
//!      server as a user message whose `content` is parts, an `image_url` with a `data:`
//!      URL of the file's own bytes (kept as they are: within the limits) BEFORE the
//!      `text` part;
//!   2. the setting says the model takes none: the same send is stored, and the server gets
//!      plain string `content` with the image's alt text and no `image_url` anywhere;
//!   3. a model the setting names no entry for takes none (unknown never means yes).

use fantastic_e2e::capture::png::base64;
use fantastic_e2e::fixtures::passes::run_pass;
use fantastic_e2e::fixtures::{provider as provider_line, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::{all, call};
use fantastic_e2e::mocks::{Mock, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};

pub const PROBE: Probe = Probe { id: "images_openai_wire", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const KEY_VAR: &str = "E2E_IMG_KEY";
/// The file the chats read their image from, in the work folder.
const FILE: &str = "red.png";
/// A 1x1 PNG.
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
/// The model the setting says takes images, one it says takes none, and one it names no entry for.
const SEES: &str = "mock-sees";
const BLIND: &str = "mock-blind";
const UNKNOWN: &str = "mock-unknown";

/// backend name → handler module.
/// and the record fields the backend asks of its operator beyond endpoint, model and key.
const BACKENDS: [(&str, &str, &str); 2] = [("openai", "openai_backend.tools", "{}"), ("vllm", "vllm_backend.tools", r#"{"kv_slots": 4, "kv_overflow": "evict"}"#)];

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    let mock = Mock::vllm(SEES).await?;
    let key = format!("img-e2e-{}", token_hex(12));
    // the kernel's STORE reads it (env backend), never a record: handed to the kernel, not set here
    spec.env.push((KEY_VAR.to_string(), key));
    let work = oslayer::mkdtemp("e2e-images-openai-")?;
    std::fs::write(work.join(FILE), base64(PNG_B64)?)?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&hk, &mock, &mut c).await;
    hk.close().await;
    mock.stop();
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

/// One `send` with the image; the request body the server got for it, `None` when it got none.
async fn look(hk: &HostKernel, mock: &Mock, chat: &str, c: &mut Checks) -> Result<Option<Value>> {
    let before = mock.passes().len();
    mock.reply(&[DONE]);
    let out = run_pass(hk, chat, json!({"type": "send", "client_id": "cli", "text": "what colour", "images": [{"path": FILE}]}), 60.0).await?;
    c.need(!out.failed(), format!("{chat}: the pass ends: {}", out.note(200)));
    let seen = mock.passes();
    Ok((seen.len() > before).then(|| seen[seen.len() - 1].body_or_empty()))
}

/// The newest user message of a request body.
fn user_message(body: &Value) -> Value {
    body["messages"].as_array().and_then(|m| m.iter().rfind(|m| m["role"] == "user").cloned()).unwrap_or(Value::Null)
}

async fn steps(hk: &HostKernel, mock: &Mock, c: &mut Checks) -> Result<()> {
    let png = base64(PNG_B64)?;
    let refs = json!({"mock": {"host": mock.host(), "env": {"api_key": KEY_VAR}}});
    let r = hk.send(&hk.root_id, json!({"type": "update_agent", "id": "creds", "refs": refs})).await?;
    c.need(r["updated"] == true, format!("creds: the mock's ref: {}", short(&r, 200)));
    // the bridge the chats read the image through
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "imgfb", "allow": [FILE]}))
        .await?;
    c.need(rec["id"] == "imgfb", format!("create the file bridge: {}", short(&rec, 200)));

    for (backend, module, extra) in BACKENDS {
        println!("── {backend}  {}", mock.url());
        let pid = format!("ai_{backend}");
        let mut prec = json!({"parent_id": "rest", "handler_module": module, "id": pid,
                              "endpoint": mock.url(), "model": SEES, "context_window": 32768,
                              "credentials": {"store": "creds", "ref": "mock"},
                              "memory_store_id": "memory", "can": {"memory": all(), "creds": fantastic_e2e::fixtures::get()}});
        let extra: Value = serde_json::from_str(extra)?;
        prec.as_object_mut().expect("a map").extend(extra.as_object().cloned().unwrap_or_default());
        let rec = hk.create(prec).await?;
        c.need(rec["id"] == pid.as_str(), format!("{backend}: create provider: {}", short(&rec, 200)));
        // what each model takes, in the provider's config: a `setting` row under ITS key in
        // the store (a store keeps each caller's rows apart): written by the host's own caller (`rest`), then copied
        let caps = json!({SEES: {"images": true, "max_images": 2}, BLIND: {"images": false}});
        let row = json!({"type": "append", "rows": [{"kind": "setting", "name": "capabilities", "value": caps}]});
        let w = hk.send("memory", row).await?;
        let ids = w["ids"].clone();
        let r = hk.send("memory", json!({"type": "copy", "from": "rest", "to": pid, "ids": ids})).await?;
        c.need(ids.is_array() && r.get("error").is_none(), format!("{backend}: the capabilities setting is written: {} {}", short(&w.data, 120), short(&r.data, 200)));
        let caps = hk.send(&pid, json!({"type": "capabilities"})).await?;
        c.need(caps["capabilities"][SEES]["images"] == true && caps["capabilities"][BLIND]["images"] == false,
               format!("{backend}: the provider's capabilities are its setting: {}", short(&caps.data, 240)));

        for (model, sees) in [(SEES, true), (BLIND, false), (UNKNOWN, false)] {
            let chat = format!("chat_{backend}_{model}");
            let rec = hk
                .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": chat,
                               "provider_id": pid, "model": model, "context_window": 32768,
                               "file_bridge_id": "imgfb", "memory_store_id": "memory",
                               "can": {"memory": all(), pid.as_str(): provider_line(), "imgfb": call(&["read_stream"])}}))
                .await?;
            c.need(rec["id"] == chat.as_str(), format!("{backend}/{model}: create chat: {}", short(&rec, 200)));
            let Some(body) = look(hk, mock, &chat, c).await? else {
                c.need(false, format!("{backend}/{model}: the server got a request"));
                continue;
            };
            let msg = user_message(&body);
            if sees {
                let parts = msg["content"].as_array().cloned().unwrap_or_default();
                let url = parts.first().map(|p| p["image_url"]["url"].as_str().unwrap_or_default().to_string()).unwrap_or_default();
                c.need(parts.first().is_some_and(|p| p["type"] == "image_url"),
                       format!("{backend}/{model}: the image is the first part: {}", short(&msg, 200)));
                let sent = url.strip_prefix("data:image/png;base64,").map(base64).transpose()?;
                c.need(sent.as_deref() == Some(&png[..]), format!("{backend}/{model}: the data URL holds the file's bytes: {}", short(&json!(url), 120)));
                c.need(parts.get(1).is_some_and(|p| p["type"] == "text" && p["text"].as_str().is_some_and(|t| t.contains("what colour"))),
                       format!("{backend}/{model}: the text part follows: {}", short(&msg, 200)));
            } else {
                let text = msg["content"].as_str().unwrap_or_default();
                c.need(text.contains("what colour") && text.contains(FILE) && text.contains("not shown to this model"),
                       format!("{backend}/{model}: plain content with the alt text: {}", short(&msg, 240)));
                c.need(!body.to_string().contains("image_url"), format!("{backend}/{model}: no image_url in the request"));
            }
        }
    }
    Ok(())
}
