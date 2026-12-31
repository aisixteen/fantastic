//! Images in a chat (#622): attached to a `send`, kept as bytes in the chat's store, shown
//! to a model that can see them in the request where it is to, an anchor from the next one,
//! alt text for a model that cannot, and the capability map the chat keeps of its provider.

use super::*;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use std::io::Cursor;

const GO: &str = r#"ok"#;

/// A png of `w`x`h` with some detail in it.
fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([
            (x * 7 % 256) as u8,
            (y * 13 % 256) as u8,
            ((x * y) % 256) as u8,
        ])
    });
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

async fn ask(kernel: &Arc<Kernel>, agent: &AgentId, payload: Value) -> Value {
    crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(agent.clone(), payload)],
        ),
    )
    .await
    .remove(0)
    .result
}

async fn update(kernel: &Arc<Kernel>, agent: &AgentId, fields: Value) {
    let mut p = json!({"type": "update_agent", "id": agent.as_str()});
    for (k, v) in fields.as_object().unwrap() {
        p[k] = v.clone();
    }
    let r = ask(kernel, &AgentId::from("kernel_state"), p).await;
    assert!(r.get("error").is_none(), "{r}");
}

async fn rows(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    ask(kernel, agent, json!({"type": "rows"})).await["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// What a chat's provider says it can do: the entry of the model `test-model`.
fn caps(images: bool, max_images: i64, max_bytes: i64, max_pixels: i64) -> Value {
    let entry = if images {
        json!({"images": true, "max_images": max_images, "max_bytes": max_bytes, "max_pixels": max_pixels})
    } else {
        json!({})
    };
    json!({"provider": "x", "model": "test-model", "capabilities": entry})
}

/// A chat on the mock backend that reads files through its bridge (`file_bridge_id`), with
/// `pic.png` (`w`x`h`) in the bridge's folder, and what its provider can do as `caps`.
async fn chat_with(
    tmp: &TempDir,
    tag: &str,
    caps: Value,
) -> (Arc<Kernel>, AgentId, Arc<MockScript>) {
    let (kernel, chat) = mk_kernel(tmp, tag).await;
    update(
        &kernel,
        &chat,
        json!({"file_bridge_id": format!("ff_{chat}"), "provider_capabilities": caps}),
    )
    .await;
    let script = script(&chat, (0..12).map(|_| pass(GO)).collect(), Duration::ZERO);
    (kernel, chat, script)
}

fn put_file(tmp: &TempDir, name: &str, bytes: &[u8]) {
    let dir = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), bytes).unwrap();
}

async fn say(kernel: &Arc<Kernel>, chat: &AgentId, text: &str, images: Value) -> Value {
    ask(
        kernel,
        chat,
        json!({"type": "send", "client_id": "cli", "text": text, "images": images}),
    )
    .await
}

/// The bytes the chat's store holds under `image_ref`.
async fn stored(kernel: &Arc<Kernel>, chat: &AgentId, image_ref: &str) -> Option<Vec<u8>> {
    fantastic_kernel::test_support::as_agent(chat.clone(), async {
        crate::memory::get_bytes(chat, kernel, image_ref)
            .await
            .ok()
            .map(|(_, b)| b)
    })
    .await
}

fn user_rows(all: &[Value]) -> Vec<Value> {
    all.iter()
        .filter(|r| r["role"] == "user" && r.get("kind").is_none())
        .cloned()
        .collect()
}

/// A request message's text.
fn text_of(m: &Value) -> Value {
    json!(m["content"].as_str().unwrap_or(""))
}

/// The message of a request that carries `text`.
fn message<'a>(request: &'a [Value], text: &str) -> &'a Value {
    request
        .iter()
        .find(|m| m["content"].as_str().is_some_and(|c| c.starts_with(text)))
        .unwrap_or_else(|| panic!("no message starting {text:?} in {request:?}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attached_image_is_stored_as_bytes_and_sits_in_the_row_as_a_part() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, script) =
        chat_with(&tmp, "img_row", caps(true, 5, 5_000_000, 1_150_000)).await;
    let raw = png(64, 48);
    put_file(&tmp, "pic.png", &raw);
    let r = say(&kernel, &chat, "look", json!([{"path": "pic.png"}])).await;
    assert!(r.get("error").is_none(), "{r}");
    let row = user_rows(&rows(&kernel, &chat).await).remove(0);
    assert_eq!(
        row["content"],
        json!("look"),
        "the image is not in `content`"
    );
    let part = &row["images"][0];
    assert_eq!(part["type"], json!("image"));
    assert_eq!(part["needs"], json!("images"));
    assert_eq!(part["media_type"], json!("image/png"));
    assert_eq!(
        (part["width"].clone(), part["height"].clone()),
        (json!(64), json!(48))
    );
    assert_eq!(part["bytes"], json!(raw.len()));
    assert!(
        part["hash"].as_str().is_some_and(|h| h.len() == 16),
        "{part}"
    );
    let info = &row["attributes"]["image"][0];
    assert_eq!(info["name"], json!("pic.png"));
    assert_eq!(
        info["original"],
        json!({"width": 64, "height": 48, "bytes": raw.len()})
    );
    assert_eq!(
        info["stored"], info["original"],
        "inside the limits: kept as it came"
    );
    assert_eq!(info["tokens"], json!(64 * 48 / 750));
    // the bytes are in the store, raw, and nowhere in the listing
    assert_eq!(
        stored(&kernel, &chat, part["ref"].as_str().unwrap()).await,
        Some(raw)
    );
    let listing = ask(&kernel, &chat, json!({"type": "history"}))
        .await
        .to_string();
    assert!(!listing.contains("base64"), "{listing}");
    assert_eq!(script.passes_served(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_sees_gets_the_image_in_every_request_and_recall_carries_it_to_a_new_row() {
    // #868 (owner, 2026-12-07): an image row is whole in every request until a compaction
    // makes it a placeholder; a recall of it brings the image in a NEW reply row
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, script) =
        chat_with(&tmp, "img_see", caps(true, 5, 5_000_000, 1_150_000)).await;
    put_file(&tmp, "pic.png", &png(64, 48));
    say(&kernel, &chat, "look", json!([{"path": "pic.png"}])).await;
    let first = script.request_messages(0);
    let sent = message(&first, "look");
    assert_eq!(sent["images"].as_array().map(Vec::len), Some(1), "{sent}");
    assert_eq!(text_of(sent), json!("look"));
    let id = user_rows(&rows(&kernel, &chat).await)[0]["id"]
        .as_i64()
        .unwrap();
    // the next requests: the model has answered, the row is still whole
    for (n, text) in [(1, "and now"), (2, "and then")] {
        say(&kernel, &chat, text, json!(null)).await;
        let req = script.request_messages(n);
        let old = message(&req, "look");
        assert_eq!(
            old["images"].as_array().map(Vec::len),
            Some(1),
            "request {n}: {old}"
        );
        assert_eq!(text_of(old), json!("look"), "no anchor beside it");
    }
    // a recall of the row names its images and carries them for the reply row
    let back = ask(&kernel, &chat, json!({"type": "recall", "id": id})).await;
    let note = crate::model_format::fill(
        crate::model_format::texts::RECALL_IMAGES_HERE,
        &[("n", "1")],
    );
    assert!(
        back["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains(&note),
        "{back}"
    );
    // the answer is the row and nothing else: the parts are no key of it (#868)
    let keys: Vec<&String> = back.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["messages", "total", "truncated"], "{back}");
    assert!(
        !back.to_string().contains("\"ref\""),
        "no image part in the answer: {back}"
    );
    // the requests' parts name the form
    let all: String = rows(&kernel, &chat)
        .await
        .iter()
        .filter(|r| r["role"] == "assistant")
        .map(|r| r["attributes"]["parts"].to_string())
        .collect();
    assert!(all.contains("\"form\":\"image\""), "no image form: {all}");
    assert!(!all.contains("image_anchor"), "{all}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_cannot_see_gets_alt_text_and_never_the_bytes() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, script) = chat_with(&tmp, "img_alt", caps(false, 0, 0, 0)).await;
    put_file(&tmp, "pic.png", &png(64, 48));
    say(&kernel, &chat, "look", json!([{"path": "pic.png"}])).await;
    let sent = script.request_messages(0);
    let m = message(&sent, "look");
    assert!(m.get("images").is_none(), "{m}");
    assert_eq!(
        text_of(m),
        json!("look\n<image name=\"pic.png\" width=\"64\" height=\"48\" shown=\"no\"/> not shown to this model")
    );
    // the row still holds the part, and the store the bytes
    let row = user_rows(&rows(&kernel, &chat).await).remove(0);
    assert!(
        stored(&kernel, &chat, row["images"][0]["ref"].as_str().unwrap())
            .await
            .is_some()
    );
    say(&kernel, &chat, "next", json!(null)).await;
    let again = script.request_messages(1);
    assert!(message(&again, "look")["content"]
        .as_str()
        .unwrap()
        .contains("not shown to this model"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_chat_goes_from_an_image_model_to_a_text_model_and_back() {
    let tmp = TempDir::new().unwrap();
    let image_model = caps(true, 5, 5_000_000, 1_150_000);
    let (kernel, chat, script) = chat_with(&tmp, "img_swap", image_model.clone()).await;
    put_file(&tmp, "pic.png", &png(64, 48));
    say(&kernel, &chat, "first", json!([{"path": "pic.png"}])).await;
    let before = rows(&kernel, &chat).await;
    let part = user_rows(&before)[0]["images"][0].clone();
    // a model that cannot see
    update(
        &kernel,
        &chat,
        json!({"provider_capabilities": caps(false, 0, 0, 0)}),
    )
    .await;
    say(&kernel, &chat, "second", json!([{"ref": part["ref"]}])).await;
    let text_only = script.request_messages(1);
    assert!(message(&text_only, "first")["content"]
        .as_str()
        .unwrap()
        .contains("not shown to this model"));
    assert!(message(&text_only, "second")["content"]
        .as_str()
        .unwrap()
        .contains("not shown to this model"));
    assert!(
        text_only.iter().all(|m| m.get("images").is_none()),
        "{text_only:?}"
    );
    // and back to one that can: the same bytes, shown again
    update(
        &kernel,
        &chat,
        json!({"provider_capabilities": image_model}),
    )
    .await;
    say(&kernel, &chat, "third", json!([{"ref": part["ref"]}])).await;
    let back = script.request_messages(2);
    assert_eq!(
        message(&back, "third")["images"].as_array().map(Vec::len),
        Some(1),
        "{back:?}"
    );
    assert_eq!(
        message(&back, "first")["images"].as_array().map(Vec::len),
        Some(1),
        "an answered row stays whole"
    );
    // the store was never changed by any of it: the first part is still the first row's
    let after = rows(&kernel, &chat).await;
    assert_eq!(user_rows(&after)[0]["images"][0], part);
    assert!(stored(&kernel, &chat, part["ref"].as_str().unwrap())
        .await
        .is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_over_the_limits_after_the_downscale_or_not_an_image_is_refused() {
    let tmp = TempDir::new().unwrap();
    // 100 bytes cannot hold any image of this size, however small it is made
    let (kernel, chat, script) = chat_with(&tmp, "img_over", caps(true, 1, 100, 1_000)).await;
    put_file(&tmp, "pic.png", &png(64, 48));
    put_file(&tmp, "text.png", b"this is not an image at all");
    for (images, why) in [
        (json!([{"path": "pic.png"}]), "after scaling it down"),
        (json!([{"path": "text.png"}]), "is not an image"),
        (
            json!([{"path": "pic.png"}, {"path": "pic.png"}]),
            "takes 1 per request",
        ),
        (json!([{"path": "pic.png", "ref": "x"}]), "exactly one of"),
        (json!([{"path": "../outside.png"}]), "read_stream"),
    ] {
        let r = say(&kernel, &chat, "look", images).await;
        assert!(
            r["error"].as_str().is_some_and(|e| e.contains(why)),
            "{why}: {r}"
        );
        assert_eq!(r["reason"], json!("bad_arg"));
    }
    assert_eq!(script.passes_served(), 0, "a refused send runs no pass");
    assert!(rows(&kernel, &chat).await.is_empty(), "and stores no row");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_larger_than_the_model_takes_is_scaled_down_and_the_original_size_is_kept() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, _script) =
        chat_with(&tmp, "img_scale", caps(true, 5, 5_000_000, 1_000)).await;
    put_file(&tmp, "big.png", &png(200, 100));
    say(&kernel, &chat, "look", json!([{"path": "big.png"}])).await;
    let row = user_rows(&rows(&kernel, &chat).await).remove(0);
    let part = &row["images"][0];
    let (w, h) = (
        part["width"].as_u64().unwrap(),
        part["height"].as_u64().unwrap(),
    );
    assert!(w * h <= 1_000 && w * h > 500, "{w}x{h}");
    assert_eq!(w / h, 2, "the proportions stay");
    let info = &row["attributes"]["image"][0];
    assert_eq!(info["original"]["width"], json!(200));
    assert_eq!(info["stored"]["width"], json!(w));
    let bytes = stored(&kernel, &chat, part["ref"].as_str().unwrap())
        .await
        .unwrap();
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!(
        (u64::from(decoded.width()), u64::from(decoded.height())),
        (w, h)
    );
    assert_eq!(part["bytes"], json!(bytes.len()));
    // a chat setting lowers the limit further
    update(&kernel, &chat, json!({"image_max_pixels": 200})).await;
    say(&kernel, &chat, "again", json!([{"path": "big.png"}])).await;
    let newest = user_rows(&rows(&kernel, &chat).await).pop().unwrap();
    let p = &newest["images"][0];
    assert!(
        p["width"].as_u64().unwrap() * p["height"].as_u64().unwrap() <= 200,
        "{p}"
    );
}

/// An image whose format changes while it is made to fit is stored under the type of its new
/// bytes: a gif over the pixel limit goes on as a png, a png still too large in bytes as a jpeg.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewritten_image_is_stored_under_the_type_of_its_new_bytes() {
    let as_format = |img: image::DynamicImage, format| {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), format).unwrap();
        out
    };
    let gif = as_format(
        image::load_from_memory(&png(200, 100)).unwrap(),
        image::ImageFormat::Gif,
    );
    // noise: no png of it is small, whatever its size in pixels
    let mut seed = 1_u32;
    let noise = image::RgbImage::from_fn(400, 300, |_, _| {
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        };
        image::Rgb([next(), next(), next()])
    });
    let noise = as_format(
        image::DynamicImage::ImageRgb8(noise),
        image::ImageFormat::Png,
    );
    for (tag, file, raw, max_bytes, max_pixels, want) in [
        ("img_gif", "a.gif", gif, 5_000_000, 1_000, "image/png"),
        (
            "img_noise",
            "a.png",
            noise,
            150_000,
            1_150_000,
            "image/jpeg",
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let (kernel, chat, _script) =
            chat_with(&tmp, tag, caps(true, 5, max_bytes, max_pixels)).await;
        put_file(&tmp, file, &raw);
        let r = say(&kernel, &chat, "look", json!([{"path": file}])).await;
        assert!(r.get("error").is_none(), "{file}: {r}");
        let part = user_rows(&rows(&kernel, &chat).await).remove(0)["images"][0].clone();
        assert_eq!(part["media_type"], json!(want), "{file}: {part}");
        let bytes = stored(&kernel, &chat, part["ref"].as_str().unwrap())
            .await
            .unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap().to_mime_type(),
            want,
            "{file}: the bytes are of the type the row names"
        );
    }
}

// ── the capability map ────────────────────────────────────────────────────────

/// A provider that answers `capabilities` with the `capabilities_reply` of its record and
/// keeps the images that reach it on the binary path.
struct Pics;

type Seen = std::sync::Mutex<Vec<(String, String, Vec<u8>)>>;
static SEEN: std::sync::OnceLock<Seen> = std::sync::OnceLock::new();

fn seen() -> &'static Seen {
    SEEN.get_or_init(Seen::default)
}

mod pics_verbs {
    use crate::declared::{Capabilities, Complete};
    fantastic_kernel::verbs! { texts: fantastic_kernel::test_support::NO_TEXTS; "complete" => Complete, "capabilities" => Capabilities }
}

#[async_trait]
impl Handler for Pics {
    type Call = pics_verbs::Call;
    fn name(&self) -> &str {
        "pics"
    }
    fn man(&self) -> &'static str {
        "A provider stand-in that keeps the images it is handed."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        pics_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &crate::tests_decl::any::RECORD
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            pics_verbs::Call::Reflect(_) => Ok(Some(json!({"id": id.as_str()}))),
            pics_verbs::Call::Capabilities(_) => {
                let meta = helpers::agent_meta(id, kernel);
                match meta.get("capabilities_refuses") {
                    Some(_) => Ok(Some(json!({"error": "refused", "reason": "unauthorized"}))),
                    None => Ok(Some(
                        meta.get("capabilities_reply").cloned().unwrap_or(json!({})),
                    )),
                }
            }
            pics_verbs::Call::Complete(a) => {
                Ok(Some(json!({"rid": a.rid, "model": "m", "prompt_tokens": 1,
                                               "completion_tokens": 1, "stop_reason": "end_turn"})))
            }
        }
    }
    async fn handle_binary(
        &self,
        _id: &AgentId,
        call: Self::Call,
        body: Option<fantastic_kernel::outcome::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::outcome::Blob>), BundleError> {
        if let pics_verbs::Call::Complete(a) = &call {
            if let (Some(image), Some(bytes)) = (&a.image, body.and_then(|b| b.into_at("data"))) {
                seen().lock().unwrap().push((
                    a.rid.clone(),
                    image.image_ref.clone(),
                    bytes.to_vec(),
                ));
                return Ok((Some(json!({"rid": a.rid})), None));
            }
        }
        Ok((Handler::handle(self, _id, call, kernel).await?, None))
    }
}

/// A chat on the mock backend whose `provider_id` names the stub provider `capp`.
async fn chat_with_provider(
    tmp: &TempDir,
    tag: &str,
    reply: Value,
) -> (Arc<Kernel>, AgentId, String) {
    let kernel = base_kernel(tmp, |k| k.bundles.register("pics.tools", Pics)).await;
    let id = id_for(tmp, tag);
    let file_id = format!("ff_{id}");
    add_file_bridge(&kernel, &file_id, &tmp.path().join(".fantastic")).await;
    let chat = add_backend(&kernel, &id, &file_id).await;
    let root = kernel.root().unwrap();
    let provider = format!("capp_{tag}");
    fantastic_kernel::test_support::register(
        &kernel,
        Agent::new(
            AgentId::from(provider.as_str()),
            Some("pics.tools".into()),
            Some(root.id.clone()),
            json!({"capabilities_reply": reply})
                .as_object()
                .unwrap()
                .clone(),
            tmp.path().join("capp"),
            false,
        ),
    );
    let mut can = helpers::agent_meta(&chat, &kernel)["can"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    can.insert(
        provider.clone(),
        json!({"call": ["complete", "watch", "capabilities"]}),
    );
    update(
        &kernel,
        &chat,
        json!({"provider_id": provider, "can": can, "file_bridge_id": file_id}),
    )
    .await;
    script(&chat, (0..12).map(|_| pass(GO)).collect(), Duration::ZERO);
    (kernel, chat, provider)
}

fn held(kernel: &Arc<Kernel>, chat: &AgentId) -> Value {
    helpers::agent_meta(chat, kernel)
        .get("provider_capabilities")
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chat_keeps_its_providers_capabilities_and_asks_again_only_on_a_change() {
    let tmp = TempDir::new().unwrap();
    let e1 =
        json!({"images": true, "max_images": 3, "max_bytes": 5_000_000, "max_pixels": 1_150_000});
    let e2 =
        json!({"images": true, "max_images": 9, "max_bytes": 4_000_000, "max_pixels": 900_000});
    let reply = json!({"capabilities": {"test-model": e1, "small-model": {"images": false}}});
    let (kernel, chat, provider) = chat_with_provider(&tmp, "caps_map", reply).await;
    let provider_id = AgentId::from(provider.as_str());
    assert_eq!(
        held(&kernel, &chat),
        Value::Null,
        "nothing before the first pass"
    );
    // every write of the map to the chat's record shows as an `updated` event naming it
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (counter, chat_id) = (writes.clone(), chat.as_str().to_string());
    kernel.add_state_subscriber(Arc::new(move |ev, _| {
        let names = ev["changed"]
            .as_array()
            .is_some_and(|c| c.iter().any(|k| k == "provider_capabilities"));
        if ev["kind"] == "updated" && ev["agent_id"] == chat_id && names {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }));
    let written = || writes.load(std::sync::atomic::Ordering::SeqCst);
    say(&kernel, &chat, "hello", json!(null)).await;
    assert_eq!(written(), 1, "the first read writes the map once");
    assert_eq!(
        held(&kernel, &chat),
        json!({"provider": provider, "model": "test-model", "capabilities": e1}),
        "read from the provider when the chat starts"
    );
    // the provider now says something else, but nothing the chat is set to has changed: not asked
    let other = json!({"capabilities": {"test-model": e2, "small-model": e2}});
    update(&kernel, &provider_id, json!({"capabilities_reply": other})).await;
    say(&kernel, &chat, "again", json!(null)).await;
    assert_eq!(held(&kernel, &chat)["capabilities"], e1);
    assert_eq!(written(), 1, "an unchanged pass writes no record");
    // the model changes: asked again, and the entry is the new model's
    update(&kernel, &chat, json!({"model": "small-model"})).await;
    say(&kernel, &chat, "third", json!(null)).await;
    assert_eq!(held(&kernel, &chat)["capabilities"], e2);
    assert_eq!(held(&kernel, &chat)["model"], json!("small-model"));
    // a model the provider does not know has no capability
    update(&kernel, &chat, json!({"model": "unheard-of"})).await;
    say(&kernel, &chat, "fourth", json!(null)).await;
    assert_eq!(held(&kernel, &chat)["capabilities"], json!({}));
    assert!(!crate::images::can(
        &helpers::agent_meta(&chat, &kernel),
        "images"
    ));
}

/// The first message of a chat may carry an image: what its provider can do is in the chat's
/// record before the message is stored and its request built.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_image_of_the_first_message_reaches_a_model_that_sees() {
    let tmp = TempDir::new().unwrap();
    let e =
        json!({"images": true, "max_images": 3, "max_bytes": 5_000_000, "max_pixels": 1_150_000});
    let reply = json!({"capabilities": {"test-model": e}});
    let (kernel, chat, _) = chat_with_provider(&tmp, "caps_first", reply).await;
    put_file(&tmp, "pic.png", &png(32, 32));
    say(&kernel, &chat, "look", json!([{"path": "pic.png"}])).await;
    let sent = script_for(&chat).request_messages(0);
    let images = message(&sent, "look")["images"].as_array().map(Vec::len);
    assert_eq!(images, Some(1), "{sent:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_incarnation_asks_again_and_keeps_the_map_when_the_provider_does_not_answer() {
    let tmp = TempDir::new().unwrap();
    let e1 =
        json!({"images": true, "max_images": 3, "max_bytes": 5_000_000, "max_pixels": 1_150_000});
    let e2 =
        json!({"images": true, "max_images": 4, "max_bytes": 4_000_000, "max_pixels": 900_000});
    let (kernel, chat, provider) = chat_with_provider(
        &tmp,
        "caps_boot",
        json!({"capabilities": {"test-model": e1}}),
    )
    .await;
    let provider_id = AgentId::from(provider.as_str());
    say(&kernel, &chat, "hello", json!(null)).await;
    assert_eq!(held(&kernel, &chat)["capabilities"], e1);
    // a restart asks the provider once more
    update(
        &kernel,
        &provider_id,
        json!({"capabilities_reply": {"capabilities": {"test-model": e2}}}),
    )
    .await;
    ask(&kernel, &chat, json!({"type": "boot"})).await;
    say(&kernel, &chat, "again", json!(null)).await;
    let second = held(&kernel, &chat);
    assert_eq!(second["capabilities"], e2);
    // a provider that refuses leaves the hydrated map as it was, and images work from it
    update(&kernel, &provider_id, json!({"capabilities_refuses": true})).await;
    ask(&kernel, &chat, json!({"type": "boot"})).await;
    put_file(&tmp, "pic.png", &png(32, 32));
    say(&kernel, &chat, "look", json!([{"path": "pic.png"}])).await;
    assert_eq!(held(&kernel, &chat), second);
    let script = script_for(&chat);
    let sent = script.request_messages(script.passes_served() - 1);
    assert_eq!(
        message(&sent, "look")["images"].as_array().map(Vec::len),
        Some(1),
        "{sent:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_images_of_a_request_reach_the_provider_on_the_binary_path_before_the_pass() {
    let tmp = TempDir::new().unwrap();
    let k = base_kernel(&tmp, |k| k.bundles.register("pics.tools", Pics)).await;
    let root = k.root().unwrap();
    let meta = fantastic_ram_store::test_support::memory_meta(
        &k,
        "chat",
        json!({"pics": {"call": ["*"]}}),
    )
    .await;
    fantastic_kernel::test_support::register(
        &k,
        Agent::new(
            AgentId::from("chat"),
            None,
            Some(root.id.clone()),
            meta,
            tmp.path().join("chat"),
            false,
        ),
    );
    fantastic_kernel::test_support::register(
        &k,
        Agent::new(
            AgentId::from("pics"),
            Some("pics.tools".into()),
            Some(root.id.clone()),
            json!({}).as_object().unwrap().clone(),
            tmp.path().join("pics"),
            false,
        ),
    );
    let chat = AgentId::from("chat");
    let raw = png(16, 16);
    let part = json!({"type": "image", "needs": "images", "ref": "img-7", "media_type": "image/png",
                      "width": 16, "height": 16, "bytes": raw.len(), "hash": "x"});
    let rp = crate::remote_provider::RemoteProvider::new(&k, &chat, "pics");
    // the request as a message: its image goes first (a store read, then one `complete`
    // item, each a step), then the `complete` that carries the messages
    let (tx, rx) =
        tokio::sync::oneshot::channel::<Result<String, crate::provider::ProviderError>>();
    fantastic_kernel::test_support::as_agent(chat.clone(), async {
        crate::memory::put_bytes(&chat, &k, "img-7", "image/png", raw.clone())
            .await
            .unwrap();
        let messages = vec![json!({"role": "user", "content": "see", "images": [part]})];
        let done: crate::provider::Done = Box::new(move |r| {
            Box::pin(async move {
                let _ = tx.send(r);
            })
        });
        rp.begin(
            messages,
            None,
            (std::time::Duration::from_secs(30), 30.0),
            Arc::new(NoLive) as Arc<dyn crate::provider::Live>,
            done,
            Box::new(|_| {}),
        )
        .await;
    })
    .await;
    let whole = tokio::time::timeout(std::time::Duration::from_secs(20), rx)
        .await
        .expect("the request settled")
        .expect("done ran");
    assert_eq!(
        whole.ok().as_deref(),
        Some(""),
        "the pass's answer: the provider streams nothing"
    );
    let got = seen().lock().unwrap().clone();
    let mine: Vec<_> = got
        .iter()
        .filter(|(rid, _, _)| rid.starts_with("chat~"))
        .collect();
    assert_eq!(mine.len(), 1, "{got:?}");
    assert_eq!((mine[0].1.as_str(), &mine[0].2), ("img-7", &raw));
}

/// A live view that shows nothing.
struct NoLive;

#[async_trait::async_trait]
impl crate::provider::Live for NoLive {
    async fn token(&self, _t: &str) {}
}

#[test]
fn the_failed_image_recall_text_names_the_row_and_the_error_and_not_the_message() {
    let t = crate::model_format::fill(
        crate::model_format::texts::RECALL_IMAGES_FAILED,
        &[("id", "42"), ("error", "store down")],
    );
    assert!(t.contains("42") && t.contains("store down"), "{t}");
    assert!(!t.contains("are in this message"), "{t}");
}

#[test]
fn a_row_without_images_attaches_nothing() {
    let kernel = Arc::new(Kernel::new());
    let rows = vec![json!({"id": 7, "role": "user", "content": "plain"}).into()];
    assert!(
        crate::route::images_of_row(&AgentId::from("no_img_probe"), &kernel, &rows, 7).is_none()
    );
}

/// Under `context_strategy: none` a request over the model's image limit is refused for
/// that reason, not as a full context (#915).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn under_none_a_request_over_the_image_limit_is_refused_for_the_images() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, script) =
        chat_with(&tmp, "img_none", caps(true, 2, 5_000_000, 1_150_000)).await;
    update(&kernel, &chat, json!({"context_strategy": "none"})).await;
    put_file(&tmp, "pic.png", &png(32, 32));
    let mut rx = rebind_backend_inbox(&kernel, &chat);
    for n in 0..2 {
        say(
            &kernel,
            &chat,
            &format!("pic {n}"),
            json!([{"path": "pic.png"}]),
        )
        .await;
        drain(&mut rx).await;
    }
    let served = script.passes_served();
    say(&kernel, &chat, "pic over", json!([{"path": "pic.png"}])).await;
    let evs = drain(&mut rx).await;
    let err = evs
        .iter()
        .find(|v| v["type"] == json!("status") && v["phase"] == json!("failed"))
        .and_then(|v| v["detail"]["error"].as_str())
        .unwrap_or_else(|| panic!("the refusal is said: {evs:#?}"))
        .to_string();
    assert!(err.contains("images"), "{err}");
    assert!(
        err.contains("3 in the request, and this model takes 2 per request"),
        "{err}"
    );
    assert!(!err.contains("context full"), "{err}");
    assert_eq!(
        script.passes_served(),
        served,
        "no request reached the backend"
    );
}

// ── the three unit lines of the Anthropic path (#622) ────────────────────────────

/// A NEW image arriving while the chat's model cannot see images: the send is accepted
/// (not refused), the row is stored with its part and the store keeps the bytes (so a
/// switch back can show it), and the request carries the alt line in its place. The
/// notice to the sender is open on the issue (accept-and-store vs refuse is the
/// owner's), so no notice is pinned here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_image_on_a_model_that_cannot_see_is_accepted_and_stored() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat, script) = chat_with(&tmp, "img_new_blind", caps(false, 0, 0, 0)).await;
    put_file(&tmp, "pic.png", &png(64, 48));
    let r = say(&kernel, &chat, "look", json!([{"path": "pic.png"}])).await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(r.get("error").is_none(), "{r}");
    let row = user_rows(&rows(&kernel, &chat).await).remove(0);
    assert_eq!(row["id"], r["re"], "the reply names the stored row");
    let image_ref = row["images"][0]["ref"].as_str().unwrap().to_string();
    assert_eq!(stored(&kernel, &chat, &image_ref).await, Some(png(64, 48)));
    let sent = script.request_messages(0);
    assert!(text_of(message(&sent, "look"))
        .as_str()
        .unwrap()
        .contains("not shown to this model"));
}

/// THE LEDGER of an image request: the request's `attributes.parts` names the image
/// part by its form (`image` on a model that sees it, `image_alt` on one that cannot),
/// and the row keeps each image's token estimate (w×h/750) in `attributes.image`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ledger_names_the_image_part_by_its_form_and_the_row_keeps_its_token_estimate() {
    let tmp = TempDir::new().unwrap();
    for (tag, sees, form) in [
        ("img_led_see", true, "image"),
        ("img_led_blind", false, "image_alt"),
    ] {
        let (kernel, chat, _script) =
            chat_with(&tmp, tag, caps(sees, 5, 5_000_000, 1_150_000)).await;
        put_file(&tmp, "pic.png", &png(150, 100));
        say(&kernel, &chat, "look", json!([{"path": "pic.png"}])).await;
        let all = rows(&kernel, &chat).await;
        let row = user_rows(&all).remove(0);
        assert_eq!(
            row["attributes"]["image"][0]["tokens"],
            json!(150 * 100 / 750),
            "{tag}"
        );
        let answer = all
            .iter()
            .find(|r| r["role"] == "assistant" && r["attributes"].get("parts").is_some())
            .expect("an answer with its parts");
        let new_input: Vec<&Value> = answer["attributes"]["parts"]["list"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["part"] == "new_input")
            .collect();
        assert_eq!(new_input.len(), 1, "{tag}: {answer}");
        assert_eq!(new_input[0]["form"], json!(form), "{tag}: {answer}");
    }
}

/// NOTHING OF `attributes` reaches the context beyond what the image's own form states:
/// on a model that sees, the message's text in the request is its own text alone; on one
/// that cannot, the alt line names the image (name, the stored size) and nothing else.
/// The original size of a scaled-down image, the token estimate, the hash, the ref and
/// the stamp never show in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_of_the_attributes_reaches_the_context_beyond_the_image_s_form() {
    let tmp = TempDir::new().unwrap();
    for (tag, sees) in [("img_attr_see", true), ("img_attr_blind", false)] {
        let (kernel, chat, script) = chat_with(&tmp, tag, caps(sees, 5, 5_000_000, 1_000)).await;
        put_file(&tmp, "wide.png", &png(200, 100));
        say(&kernel, &chat, "look", json!([{"path": "wide.png"}])).await;
        let row = user_rows(&rows(&kernel, &chat).await).remove(0);
        let info = &row["attributes"]["image"][0];
        let part = &row["images"][0];
        let shown = text_of(message(&script.request_messages(0), "look"));
        let text = shown.as_str().unwrap().to_string();
        if sees {
            assert_eq!(shown, json!("look"), "{tag}");
        } else {
            let (w, h) = (
                part["width"].as_u64().unwrap(),
                part["height"].as_u64().unwrap(),
            );
            assert_eq!(
                shown,
                json!(format!(
                    "look\n<image name=\"wide.png\" width=\"{w}\" height=\"{h}\" shown=\"no\"/> not shown to this model"
                )),
                "{tag}"
            );
        }
        let mut leaks = vec![
            info["original"]["bytes"].to_string(),
            part["hash"].as_str().unwrap().to_string(),
            part["ref"].as_str().unwrap().to_string(),
            row["attributes"]["ts"].to_string(),
            "tokens".to_string(),
            "original".to_string(),
        ];
        if info["original"]["width"] != part["width"] {
            leaks.push(format!("\"{}\"", info["original"]["width"]));
        }
        for leaked in leaks {
            assert!(
                !text.contains(&leaked),
                "{tag}: {leaked:?} reached the context: {text}"
            );
        }
    }
}
