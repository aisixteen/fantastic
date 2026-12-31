//! Anthropic Messages: `POST /v1/messages` over SSE; `GET /v1/models/<id>` (ModelInfo);
//! every answer carries a `request-id` header.
//!
//! Frames: message_start, content_block_start, ping, content_block_delta (×2),
//! content_block_stop, message_delta (stop_reason end_turn), message_stop. A scripted
//! `<think>T</think>A` streams T as a thinking block, then A as text.

use super::hex;
use super::{halves, split_think, sse, Inner, Plan, Probed, Wire};
use serde_json::{json, Map, Value};

pub(super) fn error_body(m: &Inner, status: u16, message: &str) -> Value {
    let kind = match status {
        400 => "invalid_request_error",
        401 => "authentication_error",
        402 => "billing_error",
        403 => "permission_error",
        404 => "not_found_error",
        409 => "conflict_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        500 => "api_error",
        504 => "timeout_error",
        529 => "overloaded_error",
        s if s < 500 => "invalid_request_error",
        _ => "api_error",
    };
    json!({"type": "error", "error": {"type": kind, "message": message}, "request_id": m.request_id})
}

pub(super) fn probe(m: &Inner, path: &str) -> Option<Probed> {
    if path == format!("/v1/models/{}", m.model) {
        return Some(Probed::Json(
            200,
            json!({"type": "model", "id": m.model, "display_name": m.model,
                   "created_at": "2026-01-01T00:00:00Z", "capabilities": null,
                   "deprecated_at": null, "lifecycle": "active", "line": null,
                   "max_input_tokens": m.opts.context_window, "max_tokens": m.opts.max_tokens, "retires_at": null}),
        ));
    }
    if path.starts_with("/v1/models/") {
        let name = path.rsplit('/').next().unwrap_or("");
        return Some(Probed::Json(
            404,
            error_body(m, 404, &format!("model: {name}")),
        ));
    }
    None
}

pub(super) fn on_pass(m: &Inner, text: &str, p: u64, c: u64, plan: Plan) -> Wire {
    let ev = |kind: &str, body: Value| {
        let mut o = Map::new();
        o.insert("type".into(), json!(kind));
        if let Some(b) = body.as_object() {
            o.extend(b.clone());
        }
        sse(Some(kind), &Value::Object(o))
    };
    let mut usage = json!({"input_tokens": p, "output_tokens": 1});
    if plan.cached > 0 {
        usage["cache_read_input_tokens"] = json!(plan.cached);
    }
    let mut out = vec![
        ev(
            "message_start",
            json!({"message": {"id": format!("msg_{}", hex(24)), "type": "message", "role": "assistant",
                               "content": [], "model": m.model, "stop_reason": null, "stop_sequence": null,
                               "usage": usage}}),
        ),
        ev("ping", json!({})),
    ];
    let (think, answer) = split_think(text);
    // A SCRIPTED EMPTY THOUGHT (`<think></think>`, whitespace inside allowed) is a thinking
    // block with no text: a model thinking with its display off (#973). Only such a block takes
    // `Plan::stall_mid`, held right after its `content_block_start`; any other answer streams as
    // before, its plan ignored.
    let opened = text
        .strip_prefix("<think>")
        .is_some_and(|r| r.contains("</think>"));
    let empty = opened && think.trim().is_empty();
    let thought = !think.is_empty() || empty;
    let mut index = 0;
    let mut pause_at = None;
    if thought {
        out.push(ev(
            "content_block_start",
            json!({"index": index, "content_block": {"type": "thinking", "thinking": ""}}),
        ));
        if empty && !plan.stall_mid.is_zero() {
            pause_at = Some((out.len(), plan.stall_mid));
        }
        if !empty {
            for t in halves(&think) {
                out.push(ev(
                    "content_block_delta",
                    json!({"index": index, "delta": {"type": "thinking_delta", "thinking": t}}),
                ));
            }
        }
        out.push(ev("content_block_stop", json!({"index": index})));
        index += 1;
    }
    out.push(ev(
        "content_block_start",
        json!({"index": index, "content_block": {"type": "text", "text": ""}}),
    ));
    for t in halves(&answer) {
        out.push(ev(
            "content_block_delta",
            json!({"index": index, "delta": {"type": "text_delta", "text": t}}),
        ));
    }
    out.push(ev("content_block_stop", json!({"index": index})));
    out.push(ev(
        "message_delta",
        json!({"delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": c}}),
    ));
    out.push(ev("message_stop", json!({})));
    Wire {
        content_type: "text/event-stream; charset=utf-8",
        chunks: out,
        pause_at,
    }
}
