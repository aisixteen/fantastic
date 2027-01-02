//! The request handlers behind the ordered route table.
//!
//! One `dispatch` walks the table in order (first FULL match, then the first
//! PARTIAL as `405`, then the trailing-slash toggle as `307`, then `404`), and
//! each handler answers one route.

use crate::alive::Alive;
use crate::kept;
use crate::routes::{self, Handler, Resolved, RouteTable};
use crate::{mimetypes, ws, AppState, FAVICON_PNG};
use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use fantastic_bundle::py_json_dumps;
use fantastic_kernel::typing::object_from_text;
use fantastic_kernel::{AgentId, Blob, Item};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::RwLock as AsyncRwLock;

/// Header carrying a caller-chosen execution id on a REST POST: dispatch
/// metadata rides the carrier, never the body.
const EXEC_ID_HEADER: &str = "x-fantastic-execution-id";
/// `secret` marks — comma-separated paths into the body, shown as `[secret]`.
const SECRET_HEADER: &str = "x-fantastic-secret";
/// The binary leg — JSON has no bytes type, so a verb whose payload OR reply
/// carries RAW bytes rides an octet-stream body: the raw body IS the blob, the
/// rest of the envelope is JSON on `X-Fantastic-Payload`, and the one
/// bytes-valued field is named by `X-Fantastic-Bytes-Field` (default `bytes`).
const OCTET_CT: &str = "application/octet-stream";
const PAYLOAD_HEADER: &str = "x-fantastic-payload";
/// Header naming the one bytes-valued field on an octet request/reply.
const BYTES_FIELD_HEADER: &str = "x-fantastic-bytes-field";

/// The most body bytes a rest leg reads from one request: io_bridge's one frame
/// cap.
pub(crate) const MAX_BODY: usize = fantastic_io_bridge::codec::MAX_FRAME;

/// The ws leg's socket: a MESSAGE, like a frame, is at most io_bridge's one frame
/// cap. tungstenite's default message cap is 64 MiB, so a message
/// fragmented into frames under the frame cap would be buffered and parsed at
/// four times the frame cap.
pub(crate) fn ws_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(fantastic_io_bridge::codec::MAX_FRAME),
        max_frame_size: Some(fantastic_io_bridge::codec::MAX_FRAME),
        ..Default::default()
    }
}

/// The request body — at most `limit` bytes, read chunk by chunk; `None` when it
/// is larger, with nothing past the bound read (a `declared` Content-Length over
/// it is refused before one byte). A stream that fails mid-read is an empty body,
/// as the unbounded read before it answered.
pub(crate) async fn read_capped(
    body: Body,
    declared: Option<u64>,
    limit: usize,
) -> Option<Vec<u8>> {
    use futures_util::StreamExt;
    if declared.is_some_and(|n| n > limit as u64) {
        return None;
    }
    let mut buf = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return Some(Vec::new());
        };
        buf.extend_from_slice(&chunk);
        if buf.len() > limit {
            return None;
        }
    }
    Some(buf)
}

/// One chunk of the file proxy: `length: 262144`.
const CHUNK: u64 = 262_144;

/// Walk the live route table.
pub(crate) async fn dispatch(
    state: AppState,
    table: Arc<AsyncRwLock<RouteTable>>,
    req: Request<Body>,
) -> Response {
    let websocket = routes::is_websocket(&req);
    let (path, query) = routes::split_target(&req);
    let method = req.method().clone();
    let resolved = {
        let t = table.read().await;
        match routes::resolve(&t, &path, &method, websocket) {
            Resolved::Full(route, caps) => Some(Ok((route.handler.clone(), caps))),
            Resolved::MethodNotAllowed(m) => Some(Err(m.clone())),
            Resolved::None => None,
        }
    };
    match resolved {
        Some(Ok((handler, caps))) => run(state, handler, caps, &query, req).await,
        Some(Err(allow)) => routes::method_not_allowed(&allow),
        None => {
            // Toggle the trailing slash: http only, never for `/`.
            if !websocket && path != "/" {
                let toggled = if path.ends_with('/') {
                    path.trim_end_matches('/').to_string()
                } else {
                    format!("{path}/")
                };
                let hit = {
                    let t = table.read().await;
                    routes::any_match(&t, &toggled, websocket)
                };
                if hit {
                    return routes::redirect_slash(req.headers(), &toggled, Some(&query));
                }
            }
            routes::not_found()
        }
    }
}

async fn run(
    state: AppState,
    handler: Handler,
    caps: Vec<String>,
    query: &str,
    req: Request<Body>,
) -> Response {
    match handler {
        Handler::Favicon => {
            static TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let tag = TAG.get_or_init(|| kept::tag_of([FAVICON_PNG]));
            if kept::has(req.headers(), tag) {
                return routes::respond(
                    StatusCode::NOT_MODIFIED,
                    &kept::headers(tag),
                    None,
                    Vec::new(),
                );
            }
            routes::respond(
                StatusCode::OK,
                &kept::headers(tag),
                Some("image/png"),
                FAVICON_PNG.to_vec(),
            )
        }
        Handler::FileProxy => {
            let agent_id = caps.first().cloned().unwrap_or_default();
            let path = caps.get(1).cloned().unwrap_or_default();
            file_proxy(state, agent_id, path, req.headers()).await
        }
        Handler::RestPost(owner) => {
            let target = caps.first().cloned().unwrap_or_default();
            let (parts, body) = req.into_parts();
            rest_post(state, owner, target, parts.headers, body).await
        }
        Handler::RestReflectRoot(owner) => {
            let q = query.to_string();
            rest_reflect(state, owner, "kernel".to_string(), q).await
        }
        Handler::RestReflectTarget(owner) => {
            let target = caps.first().cloned().unwrap_or_default();
            let q = query.to_string();
            rest_reflect(state, owner, target, q).await
        }
        Handler::Ws(leg) => ws_upgrade(state, leg, caps, req).await,
    }
}

// ─── `GET /{agent_id}/file/{path:path}` ─────────────────────────────

/// Any agent answering `read_stream{path,offset,length}`
/// becomes an HTTP file server. The request is handed to the web host
/// (`fetch_file` — this route is the transport, the operator) and the HOST reads
/// each chunk AS ITSELF, so `web`'s own lines judge it; anything that does not answer with a chunk is a 404, and only an
/// `unauthorized` denial carries a body (a missing file must not leak its
/// absence).
///
/// A file of at most [`kept::MAX`] bytes is read whole first and goes out with the tag of its
/// bytes (#1514): a browser that says it holds that tag gets `304` and no body. The file is
/// read, and judged, on every request, so a changed one is always sent.
async fn file_proxy(
    state: AppState,
    agent_id: String,
    path: String,
    asked: &axum::http::HeaderMap,
) -> Response {
    let target = AgentId::from(agent_id.as_str());
    if !state.kernel.exists(target.as_str()) {
        return routes::respond(StatusCode::NOT_FOUND, &[], None, Vec::new());
    }
    let web = state.web_agent_id.clone();
    let kernel = Arc::clone(&state.kernel);
    let (meta, first) = read_chunk(&kernel, &web, &target, &path, json!(0)).await;
    // THE TEST IS THE CHUNK, not the absence of an error: the reply must carry
    // raw bytes under `bytes`. Anything that did
    // not answer with a chunk — a denial, a missing file, an agent that is not
    // a SOURCE at all — is a 404.
    let Some(first) = first else {
        // A source's own `unauthorized` answer carries its reason in the body,
        // and the route passes it on. A MISSING FILE, and a read the kernel
        // refused (the unknown answer), stay a bare 404 — no body, no existence
        // leak.
        if meta.get("reason").and_then(Value::as_str) == Some("unauthorized") {
            // EXACTLY four keys, in THIS order, a missing one as `null`; `see`
            // and anything else is dropped. Note the order differs from the REST refusal's.
            let mut detail = serde_json::Map::new();
            for k in ["error", "reason", "side", "hint"] {
                detail.insert(k.into(), meta.get(k).cloned().unwrap_or(Value::Null));
            }
            return routes::respond(
                StatusCode::NOT_FOUND,
                &[],
                Some("application/json"),
                py_json_dumps(&Value::Object(detail), true, None).into_bytes(),
            );
        }
        return routes::respond(StatusCode::NOT_FOUND, &[], None, Vec::new());
    };
    let ct = mimetypes::content_type(&path);
    // A zero size sends NO content-length and the body is chunked.
    let size = meta.get("size").and_then(Value::as_u64).filter(|n| *n != 0);
    let mut held = std::collections::VecDeque::from([first]);
    let mut last = meta;
    let mut whole = false;
    let mut total = held[0].len() as u64;
    let mut tag = kept::Tag::default();
    tag.add(&held[0]);
    while size.unwrap_or(0) <= kept::MAX && total <= kept::MAX {
        if last.get("eof").and_then(Value::as_bool) == Some(true) {
            whole = true;
            break;
        }
        // what breaks the read here breaks the body below, at the same chunk
        let Some(n) = last.get("next_offset").cloned() else {
            break;
        };
        let (m, Some(chunk)) = read_chunk(&kernel, &web, &target, &path, n).await else {
            break;
        };
        total += chunk.len() as u64;
        tag.add(&chunk);
        held.push_back(chunk);
        last = m;
    }
    let tag = whole.then(|| tag.done());
    if let Some(tag) = tag.as_deref().filter(|t| kept::has(asked, t)) {
        return routes::respond(
            StatusCode::NOT_MODIFIED,
            &kept::headers(tag),
            None,
            Vec::new(),
        );
    }
    let extras = tag.as_deref().map(kept::headers);
    let kernel = Arc::clone(&state.kernel);
    // hyper polls the body after this handler returned, outside its scope: each
    // later read runs with the server's identity again
    let inherited = state.inherited.clone();
    // Yield the chunk; stop on a TRUTHY `eof`; else read on
    // at `chunk["next_offset"]` — a chunk without one aborts the body
    // mid-stream.
    let stream = futures_util::stream::unfold(
        (Some(Step::Held(held, last)), kernel, target, path, web),
        move |(step, kernel, target, path, web)| {
            let inherited = inherited.clone();
            async move {
                let step = match step? {
                    Step::Held(mut held, m) => match held.pop_front() {
                        Some(buf) => {
                            return Some((
                                Ok::<fantastic_kernel::Bytes, std::io::Error>(buf),
                                (Some(Step::Held(held, m)), kernel, target, path, web),
                            ))
                        }
                        None => Step::Next(m),
                    },
                    next => next,
                };
                match step {
                    Step::Held(..) => None,
                    Step::Next(m) => {
                        if m.get("eof").and_then(Value::as_bool) == Some(true) {
                            return None;
                        }
                        let Some(n) = m.get("next_offset").cloned() else {
                            return Some((
                                Err(std::io::Error::other("KeyError: 'next_offset'")),
                                (None, kernel, target, path, web),
                            ));
                        };
                        // Every chunk is handed to the host the same way; anything
                        // that is not a chunk ends the body.
                        let (m2, body) = inherited
                            .scope(read_chunk(&kernel, &web, &target, &path, n))
                            .await;
                        let body = body?;
                        Some((Ok(body), (Some(Step::Next(m2)), kernel, target, path, web)))
                    }
                }
            }
        },
    );
    routes::respond_stream(
        &ct,
        size,
        extras.as_ref().map_or(&[], |e| e.as_slice()),
        Body::from_stream(stream),
    )
}

/// Where the file proxy's generator stands: the chunks read and not handed over yet, with the
/// reply the last of them came in, or that reply (whose `eof`/`next_offset` decide what follows).
enum Step {
    Held(std::collections::VecDeque<fantastic_kernel::Bytes>, Value),
    Next(Value),
}

/// ONE file-proxy chunk, THROUGH THE BATCH (C37/C40): the route hands
/// `fetch_file` to the web host — this route is the transport, so the hand-in
/// is the operator's — and the host's handler sends `read_stream` as itself, so
/// `web`'s own lines judge it. The chunk comes
/// back raw.
async fn read_chunk(
    kernel: &Arc<fantastic_kernel::Kernel>,
    web: &AgentId,
    target: &AgentId,
    path: &str,
    offset: Value,
) -> (Value, Option<fantastic_kernel::Bytes>) {
    let item = Item::new(
        web.clone(),
        json!({
            "type": "fetch_file",
            "agent_id": target.as_str(),
            "path": path,
            "offset": offset,
            "length": CHUNK,
        }),
    );
    // THE CALL IS ASYNC (#795): it acks, and its settle hands the chunk to the HTTP
    // response the browser reads — the one HTTP boundary ([`browser_read`])
    let Some(out) = browser_read(|then| kernel.call(item, then)).await else {
        return (Value::Null, None);
    };
    // The chunk is at the reply's `bytes` key; one anywhere else is
    // not a chunk
    (out.result, out.body.and_then(|b| b.into_at("bytes")))
}

/// A continuation handed to a browser read's call.
type BrowserThen = Box<
    dyn FnOnce(
            fantastic_kernel::Outcome,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send,
>;

/// THE ONE HTTP BOUNDARY (#795): a browser's GET — a pasted `/_reflect` URL, an `<img>`,
/// `<script src>` or iframe the file proxy serves — is answered only by the response to
/// the request it made. A browser is not an agent: it has no `reply` verb and no session a
/// later message could be pushed on, and an HTTP/1.1 response cannot come after its
/// request ended. So THIS ROUTE — a transport task the server spawned per request, no
/// agent's step, no kernel task, holding no lock — keeps the request open until the
/// call's settle reaches its continuation. The call itself is async like every call
/// (`call` makes it with the continuation it is handed): an ack, a call row, a settle row.
/// A launch refusal is the answer at once; `None` when the settle never came (the
/// kernel stopped). A POST is not this: the REST verb channel answers its ack, and the
/// settle rides the leg's watch stream.
async fn browser_read<C, Fut>(call: C) -> Option<fantastic_kernel::Outcome>
where
    C: FnOnce(BrowserThen) -> Fut,
    Fut: std::future::Future<Output = fantastic_kernel::Outcome>,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    let then: BrowserThen = Box::new(move |out| {
        Box::pin(async move {
            let _ = tx.send(out);
        })
    });
    let ack = call(then).await;
    if ack.status != fantastic_kernel::Status::Accepted {
        return Some(ack);
    }
    rx.await.ok()
}

// ─── `POST /<rest_id>/{target_id}` ──────────────────────────────────

/// The REST verb channel, JSON leg and octet leg.
/// The 413 for a body past [`MAX_BODY`].
fn too_large() -> Response {
    let mut r = fantastic_kernel::refusal::refusal(
        fantastic_kernel::refusal::TRANSPORT_ERROR,
        crate::REFUSALS.render("body_too_large", &[("max", &MAX_BODY.to_string())]),
    );
    fantastic_kernel::refusal::with(&mut r, "limit", json!(MAX_BODY));
    routes::respond(
        StatusCode::PAYLOAD_TOO_LARGE,
        &[],
        Some("application/json"),
        r.to_string().into_bytes(),
    )
}

/// THE BODY, BOUNDED. At most [`MAX_BODY`] bytes are read (io_bridge's
/// `MAX_FRAME`); a larger body is refused 413, loud, with nothing past the bound
/// read (a declared `Content-Length` over it is refused unread). The call is then
/// sent as the leg, and the leg's `can` lines judge it.
async fn rest_post(
    state: AppState,
    owner: AgentId,
    target_id: String,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let target = AgentId::from(target_id.as_str());
    let header_str =
        |name: &str| -> Option<String> { headers.get(name).map(|v| routes::latin1(v.as_bytes())) };
    let execution_id = header_str(EXEC_ID_HEADER).filter(|v| !v.is_empty());
    let secret: Option<Vec<String>> = header_str(SECRET_HEADER)
        .filter(|v| !v.is_empty())
        .map(|v| v.split(',').map(|m| m.trim().to_string()).collect());
    let content_type = header_str(header::CONTENT_TYPE.as_str()).unwrap_or_default();
    // A Content-Length that is not plain digits
    // declares nothing
    let declared = header_str(header::CONTENT_LENGTH.as_str())
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok().or(Some(u64::MAX)));
    let Some(body) = read_capped(body, declared, MAX_BODY).await else {
        return too_large();
    };

    if content_type.starts_with(OCTET_CT) {
        // An EMPTY header value
        // is an empty envelope, not a parse error.
        let raw = header_str(PAYLOAD_HEADER).filter(|v| !v.is_empty());
        let mut payload: Value = match raw {
            // STRICT: what not every runtime can
            // hold is "not valid JSON".
            Some(s) => match fantastic_io_bridge::codec::loads(&s) {
                Ok(v) => v,
                Err(_) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        crate::REFUSALS.text("payload_not_json"),
                    )
                }
            },
            None => json!({}),
        };
        object_from_text(&mut payload);
        let Some(mut obj) = payload.as_object().cloned() else {
            return json_error(
                StatusCode::BAD_REQUEST,
                crate::REFUSALS.text("payload_not_object"),
            );
        };
        // The body is bound under the NAMED field (the header, or
        // `bytes`) — ONE LITERAL TOP-LEVEL KEY, never a path: `a.b` is
        // the key `"a.b"`, and a nested `a.b` the envelope already holds is left
        // as sent (a WS frame's `_binary_path` names the same key `["payload",
        // "a.b"]`). Each
        // handler reads its OWN key (`paste_image` reads `data`, `write_stream`
        // reads `bytes`). The kernel's binary channel carries the body under that
        // key (`Item::with_binary_key`), so the target finds it exactly where
        // the payload holds it. The slot keeps its place (or is appended) —
        // overwriting any header value there — so
        // the call row lists the field there. An absent
        // or empty header is `bytes`.
        let field = header_str(BYTES_FIELD_HEADER)
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "bytes".to_string());
        obj.insert(field.clone(), Value::Null);
        let payload = Value::Object(obj);
        // THROUGH THE BATCH, with the header's execution id NAMING the execution
        // — the item `{target, payload+bytes}` takes its `id`
        // from `X-Fantastic-Execution-Id` and is HANDED to this leg
        // (`inbound_call`), whose handler sends it onward as the leg — so a
        // repeated id on the same target REPLAYS instead of re-running.
        let body = fantastic_kernel::Blob::new(
            vec![
                fantastic_kernel::Step::Key("item".into()),
                fantastic_kernel::Step::Key("payload".into()),
                fantastic_kernel::Step::Key(field),
            ],
            body,
        );
        return rest_call(
            &state,
            &owner,
            inbound_call(&target, payload, execution_id, secret),
            Some(body),
        )
        .await;
    }

    // ── JSON leg ────────────────────────────────────────────────────
    let mut payload: Value = if body.is_empty() {
        json!({})
    } else {
        // The JSON text's encoding is DETECTED first, so a
        // UTF-8 BOM, a UTF-16 or a UTF-32 body all parse; `serde_json` reads
        // UTF-8 only. A body that will not decode at
        // all is a MALFORMED BODY — answered with the same 400 as a parse error.
        let Some(text) = decode_json_bytes(&body) else {
            return json_error(
                StatusCode::BAD_REQUEST,
                crate::REFUSALS.text("body_not_json"),
            );
        };
        // STRICT.
        match fantastic_io_bridge::codec::loads(&text) {
            Ok(v) => v,
            // Don't echo the parser exception back — generic message only
            // (information exposure through an exception).
            Err(_) => {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    crate::REFUSALS.text("body_not_json"),
                )
            }
        }
    };
    // an object sent as its JSON text is that object
    object_from_text(&mut payload);
    if !payload.is_object() {
        return json_error(
            StatusCode::BAD_REQUEST,
            crate::REFUSALS.text("body_not_object"),
        );
    }
    rest_call(
        &state,
        &owner,
        inbound_call(&target, payload, execution_id, secret),
        None,
    )
    .await
}

/// THE REST CALL IS ASYNC (#795, owner 2026-11-27): the admitted call is handed to
/// the leg, and the POST answers only its ACK — `{pid, status: "accepted"}`, or the
/// refusal at launch. The leg's settle is told on the leg's OWN watch stream as
/// `{type: "settle", re: <pid>, status, data}` (a reply body rides as a binary
/// event, at its slot of `data`); a client watches the leg (over its ws face) and
/// reads it there. Emitted QUIET: the settle reaches the leg's watchers and not the
/// state stream. MARKED A CALL'S RESULT (#1400): a watcher's socket queues it as it
/// queues a reply, never as a live event it may drop. It rides the leg's inbox (a full one makes it wait), and every watcher of the leg
/// sees it (the owner's accepted caveat).
async fn rest_call(state: &AppState, owner: &AgentId, hand: Value, body: Option<Blob>) -> Response {
    let (kernel, leg) = (Arc::clone(&state.kernel), owner.clone());
    let ack = fantastic_io_bridge::inbound::hand_in(
        &state.kernel,
        owner,
        hand,
        body,
        move |out| async move {
            let mut payload =
                fantastic_io_bridge::inbound::settle_payload(json!(out.pid.map(|p| p.get())), &out);
            let item = match out.body {
                None => fantastic_kernel::inbox::InboxItem::text(payload),
                Some(b) => {
                    let at = Blob::new(b.nested_in("data"), b.bytes);
                    let _ = at.place(&mut payload, Value::Null);
                    fantastic_kernel::inbox::InboxItem::binary(payload, at)
                }
            };
            kernel.emit_item_quiet(&leg, item.as_result()).await;
        },
    )
    .await;
    json_reply(fantastic_io_bridge::inbound::ack_value(&ack))
}

/// The hand-in of one admitted REST call: `{type: inbound_call, item: {target,
/// payload, id?}}` — the leg's handler sends the item onward AS THE LEG.
fn inbound_call(
    target: &AgentId,
    payload: Value,
    execution_id: Option<String>,
    secret: Option<Vec<String>>,
) -> Value {
    let mut item = serde_json::Map::new();
    item.insert("target".into(), json!(target.as_str()));
    item.insert("payload".into(), payload);
    if let Some(id) = execution_id {
        item.insert("id".into(), json!(id));
    }
    if let Some(m) = secret {
        item.insert("secret".into(), json!(m));
    }
    json!({"type": "inbound_call", "item": Value::Object(item)})
}

// ─── `GET /<rest_id>/_reflect[/{target_id}]` ────────────────────────

/// The browser-pastable reflect
/// shortcuts, composed from the query flags; a null reply is a bare 404.
async fn rest_reflect(
    state: AppState,
    owner: AgentId,
    target_id: String,
    query: String,
) -> Response {
    let payload = routes::reflect_payload(&query);
    let target = AgentId::from(target_id.as_str());
    // A BROWSER'S GET, like the file proxy's chunk (`read_chunk`): the hand-in acks,
    // and its settle is the HTTP response the browser reads — the one HTTP boundary
    // ([`browser_read`]). Only a POST is the async verb channel (`rest_call`).
    let hand_in = inbound_call(&target, payload, None, None);
    let reply = browser_read(|then| {
        fantastic_io_bridge::inbound::hand_in(&state.kernel, &owner, hand_in, None, then)
    })
    .await
    .map_or(Value::Null, |o| o.result);
    if reply.is_null() {
        return routes::respond(StatusCode::NOT_FOUND, &[], None, Vec::new());
    }
    routes::respond(
        StatusCode::OK,
        &[],
        Some("application/json"),
        reply.to_string().into_bytes(),
    )
}

/// Detect the encoding of the JSON bytes and decode them (surrogates allowed).
/// `None` = the bytes do not decode.
///
/// A HEADER is parsed as text, with NO encoding detection, and a leading BOM is
/// REFUSED — so this is the body's path only.
///
/// RESIDUAL: a lone surrogate would survive decoding, but a
/// `String` cannot hold one, so such a body
/// reads as undecodable here instead of parsing.
fn decode_json_bytes(b: &[u8]) -> Option<String> {
    const BOM_UTF8: &[u8] = &[0xEF, 0xBB, 0xBF];
    const BOM_UTF32_BE: &[u8] = &[0x00, 0x00, 0xFE, 0xFF];
    const BOM_UTF32_LE: &[u8] = &[0xFF, 0xFE, 0x00, 0x00];
    const BOM_UTF16_BE: &[u8] = &[0xFE, 0xFF];
    const BOM_UTF16_LE: &[u8] = &[0xFF, 0xFE];

    // The ladder, in order: a UTF-32 BOM before a UTF-16 one (the
    // UTF-32-LE BOM starts with the UTF-16-LE BOM), then UTF-8, then the
    // null-byte pattern of a BOM-less body.
    if b.starts_with(BOM_UTF32_BE) {
        return decode_utf32(&b[4..], true);
    }
    if b.starts_with(BOM_UTF32_LE) {
        return decode_utf32(&b[4..], false);
    }
    if b.starts_with(BOM_UTF16_BE) {
        return decode_utf16(&b[2..], true);
    }
    if b.starts_with(BOM_UTF16_LE) {
        return decode_utf16(&b[2..], false);
    }
    if b.starts_with(BOM_UTF8) {
        // `utf-8-sig` — the codec eats the BOM.
        return String::from_utf8(b[3..].to_vec()).ok();
    }
    if b.len() >= 4 {
        if b[0] == 0 {
            return if b[1] != 0 {
                decode_utf16(b, true)
            } else {
                decode_utf32(b, true)
            };
        }
        if b[1] == 0 {
            return if b[2] != 0 || b[3] != 0 {
                decode_utf16(b, false)
            } else {
                decode_utf32(b, false)
            };
        }
    } else if b.len() == 2 {
        if b[0] == 0 {
            return decode_utf16(b, true);
        }
        if b[1] == 0 {
            return decode_utf16(b, false);
        }
    }
    String::from_utf8(b.to_vec()).ok()
}

fn decode_utf16(b: &[u8], big_endian: bool) -> Option<String> {
    let (pairs, rest) = b.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units: Vec<u16> = pairs
        .iter()
        .map(|c| {
            if big_endian {
                u16::from_be_bytes(*c)
            } else {
                u16::from_le_bytes(*c)
            }
        })
        .collect();
    String::from_utf16(&units).ok()
}

fn decode_utf32(b: &[u8], big_endian: bool) -> Option<String> {
    let (quads, rest) = b.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    quads
        .iter()
        .map(|c| {
            let n = if big_endian {
                u32::from_be_bytes(*c)
            } else {
                u32::from_le_bytes(*c)
            };
            char::from_u32(n)
        })
        .collect()
}

// ─── shared REST pieces ─────────────────────────────────────────────

/// A dispatched reply is 200 even when it carries `{error}`;
/// only a malformed or oversized request is 4xx, and a `None` reply
/// is `204`.
pub(crate) fn json_reply(reply: Value) -> Response {
    if reply.is_null() {
        return routes::respond(StatusCode::NO_CONTENT, &[], None, Vec::new());
    }
    routes::respond(
        StatusCode::OK,
        &[],
        Some("application/json"),
        reply.to_string().into_bytes(),
    )
}

fn json_error(status: StatusCode, message: &str) -> Response {
    routes::respond(
        status,
        &[],
        Some("application/json"),
        json!({"error": message}).to_string().into_bytes(),
    )
}

// ─── the WS upgrade ─────────────────────────────────────────────────

/// The upgrade: axum checks the
/// request (method, `Connection`, `Upgrade`, version, key — its own refusals),
/// then `Sec-WebSocket-Extensions` is negotiated as the
/// per-message deflate factory does ([`ws_deflate::server_negotiate`]),
/// and the `101` goes out in this header order (`Upgrade, Connection,
/// Sec-WebSocket-Accept, Sec-WebSocket-Extensions?, date, server`). The
/// upgraded socket runs [`ws::ws_loop`] over a [`ws_deflate::DeflateStream`]
/// carrying what was negotiated.
///
/// A header that cannot be parsed is a `400`, a compressor zlib cannot
/// build (a 256-byte server window) a `500`.
async fn ws_upgrade(
    state: AppState,
    leg: AgentId,
    caps: Vec<String>,
    req: Request<Body>,
) -> Response {
    use fantastic_io_bridge::ws_deflate::{self, Refused};
    // a literal route names its host the way the catch-all would
    let host = AgentId::from(match caps.first() {
        Some(c) => c.clone(),
        None => routes::percent_decode(req.uri().path())
            .split('/')
            .find(|s| !s.is_empty())
            .unwrap_or("")
            .to_string(),
    });
    let (mut parts, _body) = req.into_parts();
    // the upgrade handle is shared (an `Arc`): axum takes its own copy to check
    // the request is upgradable, and this one carries the socket
    let on_upgrade = parts.extensions.get::<hyper::upgrade::OnUpgrade>().cloned();
    if let Err(rej) = axum::extract::ws::WebSocketUpgrade::from_request_parts(&mut parts, &()).await
    {
        return rej.into_response();
    }
    let Some(on_upgrade) = on_upgrade else {
        // axum refuses a request with no upgrade handle before this
        return StatusCode::UPGRADE_REQUIRED.into_response();
    };
    let offers: Vec<String> = parts
        .headers
        .get_all(header::SEC_WEBSOCKET_EXTENSIONS)
        .iter()
        .map(|v| routes::latin1(v.as_bytes()))
        .collect();
    let offers: Vec<&str> = offers.iter().map(String::as_str).collect();
    let negotiated = match ws_deflate::server_negotiate(&offers) {
        Ok(n) => n,
        Err(Refused::BadRequest(body)) => return handshake_refused(StatusCode::BAD_REQUEST, body),
        Err(Refused::ServerError(body)) => {
            return handshake_refused(StatusCode::INTERNAL_SERVER_ERROR, body)
        }
    };
    let accept = parts
        .headers
        .get(header::SEC_WEBSOCKET_KEY)
        .map(|k| tokio_tungstenite::tungstenite::handshake::derive_accept_key(k.as_bytes()));
    let params = negotiated.as_ref().map(|(_, p)| *p);
    fantastic_kernel::spawn_inherit(async move {
        let Ok(upgraded) = on_upgrade.await else {
            return;
        };
        let (io, signs) = Alive::new(hyper_util::rt::TokioIo::new(upgraded));
        let Ok(io) = ws_deflate::DeflateStream::negotiated(io, params) else {
            return;
        };
        let socket = tokio_tungstenite::WebSocketStream::from_raw_socket(
            io,
            tokio_tungstenite::tungstenite::protocol::Role::Server,
            Some(ws_config()),
        )
        .await;
        ws::ws_loop(state, socket, signs, host, leg).await;
    });
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let h = resp.headers_mut();
    h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Some(a) = accept.and_then(|a| HeaderValue::from_str(&a).ok()) {
        h.insert(header::SEC_WEBSOCKET_ACCEPT, a);
    }
    if let Some(v) = negotiated.and_then(|(answer, _)| HeaderValue::from_str(&answer).ok()) {
        h.insert(header::SEC_WEBSOCKET_EXTENSIONS, v);
    }
    if let Ok(v) = HeaderValue::from_str(&routes::http_date()) {
        h.insert(header::DATE, v);
    }
    h.insert(header::SERVER, HeaderValue::from_static("uvicorn"));
    resp
}

/// An aborted handshake: the status, `Date`,
/// `Content-Length`, `Content-Type: text/plain`, `Connection: close` and the
/// body — no `server` header.
fn handshake_refused(status: StatusCode, body: String) -> Response {
    let len = body.len();
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&routes::http_date()) {
        h.insert(header::DATE, v);
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    h.insert(header::CONNECTION, HeaderValue::from_static("close"));
    resp
}
