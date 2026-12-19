//! THE BYTES OF A REQUEST'S IMAGES, PROVIDER SIDE (#622, "every backend sends images").
//!
//! A chat sends each image of a request to its provider ahead of the `complete` (one
//! `complete` item of the same `rid` per image, `image: {ref, media_type}`, the bytes as
//! the binary body at `data`; [`crate::remote_provider`]). A provider that goes through
//! [`crate::remote_provider::complete_verb`] keeps them here ([`on_binary`]) until that
//! `complete` takes them ([`take`]); the pass then hands each image part of its messages
//! the bytes as base64 ([`with_data`]), and the backend writes them in its own wire form
//! ([`parts`], [`data_url`]). A request with no image is untouched.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use fantastic_kernel::refusal::{refusal_hint, with, MISSING_ARG};
use fantastic_kernel::{Bytes, Kernel};
use serde_json::{json, Value};

/// The key an image part's base64 bytes go under in a pass's message ([`with_data`]).
pub const DATA: &str = "data";

/// The bytes of one request's images: `ref` (as text) → the media type and the bytes.
#[derive(Default, Clone, Debug)]
pub struct RequestImages(HashMap<String, (String, Bytes)>);

/// The key an image's `ref` goes by, whatever JSON type the chat's store gave it.
#[must_use]
pub fn ref_key(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), String::from)
}

impl RequestImages {
    /// Keep the bytes of the image `image_ref`.
    pub fn insert(&mut self, image_ref: &Value, media_type: &str, bytes: Bytes) {
        self.0
            .insert(ref_key(image_ref), (media_type.to_string(), bytes));
    }

    /// No image arrived.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The images that arrived and wait for their `complete`: `(provider agent, rid)` →
/// when the last of them arrived, and the images. An entry whose `complete` never came
/// is dropped once it is older than the request timeout.
#[derive(Default)]
struct Stash(Mutex<HashMap<(String, String), (Instant, RequestImages)>>);

fn stash(kernel: &Kernel) -> std::sync::Arc<Stash> {
    kernel.extension::<Stash>("fantastic_ai.image_bytes")
}

/// Keep one image's bytes for the request `rid` of the provider `agent`.
pub fn keep(
    kernel: &Kernel,
    agent: &str,
    rid: &str,
    image_ref: &Value,
    media_type: &str,
    bytes: Bytes,
) {
    keep_at(
        kernel,
        agent,
        rid,
        image_ref,
        media_type,
        bytes,
        Instant::now(),
    );
}

fn keep_at(
    kernel: &Kernel,
    agent: &str,
    rid: &str,
    image_ref: &Value,
    media_type: &str,
    bytes: Bytes,
    now: Instant,
) {
    let max_age = Duration::from_secs_f64(crate::constants::SEND_TIMEOUT_SECS);
    let s = stash(kernel);
    let mut held = s.0.lock().expect("image stash poisoned");
    held.retain(|_, (at, _)| now.saturating_duration_since(*at) < max_age);
    let entry = held
        .entry((agent.to_string(), rid.to_string()))
        .or_insert_with(|| (now, RequestImages::default()));
    entry.0 = now;
    entry.1.insert(image_ref, media_type, bytes);
}

/// The images kept for the request `rid` of `agent`, taken out (none: empty).
#[must_use]
pub fn take(kernel: &Kernel, agent: &str, rid: &str) -> RequestImages {
    stash(kernel)
        .0
        .lock()
        .expect("image stash poisoned")
        .remove(&(agent.to_string(), rid.to_string()))
        .map(|(_, images)| images)
        .unwrap_or_default()
}

/// THE BINARY ENTRY of a provider's `complete`: a call that carries `image` keeps its
/// bytes (the body at `data`) for the `complete` of `rid` and answers
/// `{rid, image, bytes}`; one without its bytes is refused, naming `data`. A call with
/// no `image` is not this entry's (`None`): the backend handles it as any call.
#[must_use]
pub fn on_binary(
    kernel: &Kernel,
    agent: &str,
    backend: &str,
    rid: &str,
    image: Option<&crate::declared::ImageRef>,
    body: Option<fantastic_kernel::outcome::Blob>,
) -> Option<Value> {
    let image = image?;
    let Some(bytes) = body.and_then(|b| b.into_at("data")) else {
        let mut r = refusal_hint(
            MISSING_ARG,
            format!(
                "{backend}: complete image: the image bytes are required as the body at `data`"
            ),
            "send the image's bytes as the call's binary body at `data`",
        );
        with(&mut r, "arg", json!("data"));
        return Some(r);
    };
    let n = bytes.len();
    keep(
        kernel,
        agent,
        rid,
        &json!(image.image_ref),
        &image.media_type,
        bytes,
    );
    Some(json!({"rid": rid, "image": image.image_ref, "bytes": n}))
}

/// The pass's messages with each image part given its bytes as base64 under [`DATA`].
/// A message with no image is untouched.
///
/// # Errors
/// The first image ref a message names whose bytes did not arrive.
pub fn with_data(
    messages: &mut [serde_json::Map<String, Value>],
    images: &RequestImages,
) -> Result<(), String> {
    for m in messages {
        let Some(Value::Array(parts)) = m.get_mut("images") else {
            continue;
        };
        for p in parts {
            let key = p.get("ref").map(ref_key).unwrap_or_default();
            let Some((media, bytes)) = images.0.get(&key) else {
                return Err(key);
            };
            if let Some(o) = p.as_object_mut() {
                o.insert("media_type".into(), json!(media));
                o.insert(
                    DATA.into(),
                    json!(base64::engine::general_purpose::STANDARD.encode(bytes)),
                );
            }
        }
    }
    Ok(())
}

/// The images of a pass's message, in order: `(media_type, base64)` of each part that
/// carries its bytes ([`with_data`]).
#[must_use]
pub fn parts(message: &Value) -> Vec<(&str, &str)> {
    message
        .get("images")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| Some((p.get("media_type")?.as_str()?, p.get(DATA)?.as_str()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// An image as a `data:` URL: `data:<media_type>;base64,<bytes>`.
#[must_use]
pub fn data_url(media_type: &str, base64: &str) -> String {
    format!("data:{media_type};base64,{base64}")
}

/// A pass's message in the OpenAI chat form (`/chat/completions`: an OpenAI-compatible
/// server, vLLM): a message with images has `content` as parts, each image an
/// `{"type":"image_url","image_url":{"url":"data:…"}}` before its text
/// (`{"type":"text","text":…}`, left out when empty); a message with none keeps its
/// text. Either way the message loses its `images`.
pub fn to_openai_content(message: &mut Value) {
    let urls: Vec<String> = parts(message)
        .into_iter()
        .map(|(m, d)| data_url(m, d))
        .collect();
    let Some(o) = message.as_object_mut() else {
        return;
    };
    if o.remove("images").is_none() || urls.is_empty() {
        return;
    }
    let mut content: Vec<Value> = urls
        .into_iter()
        .map(|url| json!({"type": "image_url", "image_url": {"url": url}}))
        .collect();
    match o.get("content") {
        Some(Value::String(t)) if !t.is_empty() => content.push(json!({"type": "text", "text": t})),
        _ => {}
    }
    o.insert("content".into(), Value::Array(content));
}

#[cfg(test)]
#[path = "tests_image_bytes.rs"]
mod tests;
