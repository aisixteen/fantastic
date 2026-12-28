//! backends/images_other_wires — an image in a chat, on the Ollama and Responses wires (#857). NO MODEL.
//!
//! Why whole product: the image is read through the chat's file bridge, kept in the chat's
//! store, its bytes cross the kernel's binary path to the provider, and the provider's
//! capability comes from a `setting` row in the provider's own store; the request body is
//! read at a live server. No crate unit joins all of them.
//!
//! The scripted Ollama and Responses servers (every request body recorded) and, on the
//! PACKAGED host of `RUNTIME` (rust), every call through `web_rest`: a `file_bridge` exposing
//! `red.png`, and per wire a provider with its `capabilities` setting and three
//! `ai_chat.tools` chats with `file_bridge_id`. Each chat gets `send {text, images: [{path}]}`:
//!
//!   1. a model the setting says takes images: Ollama's user message holds the file's own
//!      bytes in `images`, its `content` the text; the Responses user item's first part is
//!      an `input_image` with a `data:` URL of the file's own bytes, an `input_text` after it;
//!   2. a model the setting says takes none, and 3. one it names no entry for (unknown never
//!      means yes): the text with the image's alt text, and no image anywhere.

use fantastic_e2e::capture::png::base64;
use fantastic_e2e::fixtures::passes::run_pass;
use fantastic_e2e::fixtures::{get, provider as provider_line, token_hex};
use fantastic_e2e::host::{ensure_runtime, runtime, HostKernel};
use fantastic_e2e::lines::{all, call};
use fantastic_e2e::mocks::{Mock, Provider, DONE};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::short;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};

pub const PROBE: Probe = Probe {
    id: "images_other_wires",
    endpoints: &[],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const KEY_VAR: &str = "E2E_IMG_KEY";
/// The file the chats read their image from, in the work folder.
const FILE: &str = "red.png";
/// A 1x1 PNG.
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const ASK: &str = "what colour";
/// The model the setting says takes images, one it says takes none, and one it names no entry for.
const SEES: &str = "mock-sees";
const BLIND: &str = "mock-blind";
const UNKNOWN: &str = "mock-unknown";

/// What the newest user message of a request holds, whatever the wire.
struct Seen {
    /// Each image's base64, in order; a part that is no PNG `data:` URL stays as it is.
    images: Vec<String>,
    text: String,
    /// The images stand before the text, where the wire orders them.
    images_first: bool,
}

/// One wire: its scripted server, the bundle that speaks it, how its request is read.
struct Wire {
    name: &'static str,
    server: Provider,
    module: &'static str,
    read: fn(&Value) -> Seen,
    /// Does any message of the request carry an image?
    any_image: fn(&Value) -> bool,
}

static WIRES: [Wire; 2] = [
    Wire {
        name: "ollama",
        server: Provider::Ollama,
        module: "ollama_backend.tools",
        read: ollama,
        any_image: |body| {
            rows(&body["messages"])
                .iter()
                .any(|m| m.get("images").is_some())
        },
    },
    Wire {
        name: "responses",
        server: Provider::Responses,
        module: "responses_backend.tools",
        read: responses,
        any_image: |body| {
            rows(&body["input"]).iter().any(|m| {
                rows(&m["content"])
                    .iter()
                    .any(|p| p["type"] == "input_image")
            })
        },
    },
];

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// The newest user message of a list.
fn user(messages: &Value) -> Value {
    let newest = rows(messages).iter().rfind(|m| m["role"] == "user");
    newest.cloned().unwrap_or(Value::Null)
}

/// `POST /api/chat`: the text in `content`, the images beside it, so no order between them.
fn ollama(body: &Value) -> Seen {
    let m = user(&body["messages"]);
    Seen {
        images: rows(&m["images"]).iter().map(text).collect(),
        text: text(&m["content"]),
        images_first: true,
    }
}

/// `POST /v1/responses`: the user item's `content` is parts.
fn responses(body: &Value) -> Seen {
    let m = user(&body["input"]);
    let parts = rows(&m["content"]);
    let of = |kind: &str| {
        parts
            .iter()
            .filter(|p| p["type"] == kind)
            .collect::<Vec<_>>()
    };
    let bare = |url: String| {
        url.strip_prefix("data:image/png;base64,")
            .map_or(url.clone(), str::to_string)
    };
    let first_text = parts.iter().position(|p| p["type"] == "input_text");
    let last_image = parts.iter().rposition(|p| p["type"] == "input_image");
    Seen {
        images: of("input_image")
            .into_iter()
            .map(|p| bare(text(&p["image_url"])))
            .collect(),
        text: of("input_text")
            .into_iter()
            .map(|p| text(&p["text"]))
            .collect(),
        images_first: last_image < first_text,
    }
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let mut spec = ensure_runtime(&ctx.repo, &name)?;
    // the kernel's STORE reads it (env backend), never a record: handed to the kernel, not set here
    let key = format!("img-e2e-{}", token_hex(12));
    spec.env.push((KEY_VAR.to_string(), key));
    let work = oslayer::mkdtemp("e2e-images-other-")?;
    std::fs::write(work.join(FILE), base64(PNG_B64)?)?;
    let mut c = Checks::new();
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let out = steps(&hk, &mut c).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    out?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &HostKernel, c: &mut Checks) -> Result<()> {
    // the bridge the chats read the image through
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "imgfb", "allow": [FILE]}))
        .await?;
    c.need(
        rec["id"] == "imgfb",
        format!("create the file bridge: {}", short(&rec, 200)),
    );
    let mut servers = Vec::new();
    for w in &WIRES {
        servers.push((w, Mock::start(w.server, SEES).await?));
    }
    // one ref per server, bound to its host
    let refs: serde_json::Map<String, Value> = servers
        .iter()
        .map(|(w, m)| {
            (
                w.name.to_string(),
                json!({"host": m.host(), "env": {"api_key": KEY_VAR}}),
            )
        })
        .collect();
    let r = hk
        .send(
            &hk.root_id,
            json!({"type": "update_agent", "id": "creds", "refs": refs}),
        )
        .await?;
    c.need(
        r["updated"] == true,
        format!("creds: one ref per server: {}", short(&r, 200)),
    );
    for (w, server) in &servers {
        println!("── {}  {}", w.name, server.url());
        let pid = provider(hk, w, server, c).await?;
        for (model, sees) in [(SEES, true), (BLIND, false), (UNKNOWN, false)] {
            one_chat(hk, w, server, &pid, (model, sees), c).await?;
        }
        server.stop();
    }
    Ok(())
}

/// The wire's provider, with what its models take in its own `capabilities` setting; its id.
async fn provider(hk: &HostKernel, w: &Wire, server: &Mock, c: &mut Checks) -> Result<String> {
    let name = w.name;
    let pid = format!("ai_{name}");
    let rec = hk
        .create(
            json!({"parent_id": "rest", "handler_module": w.module, "id": pid,
                       "endpoint": server.url(), "model": SEES, "context_window": 32768,
                       "credentials": {"store": "creds", "ref": name},
                       "memory_store_id": "memory", "can": {"memory": all(), "creds": get()}}),
        )
        .await?;
    c.need(
        rec["id"] == pid.as_str(),
        format!("{name}: create provider: {}", short(&rec, 200)),
    );
    // a store keeps each caller's rows apart: written by the host's own caller (`rest`), then
    // copied to the provider
    let caps = json!({SEES: {"images": true, "max_images": 2}, BLIND: {"images": false}});
    let row = json!({"kind": "setting", "name": "capabilities", "value": caps});
    let ids = hk
        .send("memory", json!({"type": "append", "rows": [row]}))
        .await?["ids"]
        .clone();
    hk.send(
        "memory",
        json!({"type": "copy", "from": "rest", "to": pid, "ids": ids}),
    )
    .await?;
    let got = hk.send(&pid, json!({"type": "capabilities"})).await?;
    let got = &got["capabilities"];
    c.need(
        got[SEES]["images"] == true && got[BLIND]["images"] == false,
        format!(
            "{name}: the provider's capabilities are its setting: {}",
            short(got, 240)
        ),
    );
    Ok(pid)
}

/// A new chat on `model`, one `send` with the image, and what the server got for it.
async fn one_chat(
    hk: &HostKernel,
    w: &Wire,
    server: &Mock,
    pid: &str,
    (model, sees): (&str, bool),
    c: &mut Checks,
) -> Result<()> {
    let tag = format!("{}/{model}", w.name);
    let chat = format!("chat_{}_{model}", w.name);
    let rec = hk
        .create(json!({"parent_id": "rest", "handler_module": "ai_chat.tools", "id": chat,
                       "provider_id": pid, "model": model, "context_window": 32768,
                       "file_bridge_id": "imgfb", "memory_store_id": "memory",
                       "can": {"memory": all(), pid: provider_line(), "imgfb": call(&["read_stream"])}}))
        .await?;
    c.need(
        rec["id"] == chat.as_str(),
        format!("{tag}: create chat: {}", short(&rec, 200)),
    );

    let before = server.passes().len();
    server.reply(&[DONE]);
    let send = json!({"type": "send", "client_id": "cli", "text": ASK, "images": [{"path": FILE}]});
    let out = run_pass(hk, &chat, send, 60.0).await?;
    c.need(
        !out.failed(),
        format!("{tag}: the pass ends: {}", out.note(200)),
    );
    let passes = server.passes();
    let Some(body) = passes
        .get(before..)
        .and_then(<[_]>::last)
        .map(|p| p.body_or_empty())
    else {
        c.need(false, format!("{tag}: the server got a request"));
        return Ok(());
    };
    c.need(
        body["model"] == model,
        format!(
            "{tag}: the request names the chat's model: {}",
            body["model"]
        ),
    );
    let seen = (w.read)(&body);
    if sees {
        c.need(
            seen.images == [PNG_B64],
            format!(
                "{tag}: the server got the file's own bytes, once: {}",
                short(&json!(seen.images), 200)
            ),
        );
        c.need(
            seen.text.contains(ASK) && seen.images_first,
            format!(
                "{tag}: the text goes with it, after the image where the wire orders them: {:?}",
                seen.text
            ),
        );
        c.need(
            !seen.text.contains("not shown to this model"),
            format!(
                "{tag}: and says nothing of an image not shown: {:?}",
                seen.text
            ),
        );
    } else {
        c.need(
            seen.text.contains(ASK)
                && seen.text.contains(FILE)
                && seen.text.contains("not shown to this model"),
            format!(
                "{tag}: the text goes with the image's alt text: {:?}",
                seen.text
            ),
        );
        c.need(
            !(w.any_image)(&body),
            format!("{tag}: no message of the request carries an image"),
        );
    }
    Ok(())
}
