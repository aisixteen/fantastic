//! OpenAI Responses: `POST /v1/responses` over SSE. No probe.
//!
//! Each frame is `event: <type>` + `data: {…, "type": <type>, "sequence_number": n}`:
//! created, in_progress, output_item.added, content_part.added, output_text.delta (×2),
//! output_text.done, content_part.done, output_item.done, completed.

use super::hex;
use super::{halves, sse, Inner, Wire};
use serde_json::{json, Map, Value};

pub(super) fn error_body(status: u16, message: &str) -> Value {
    let kind = match status {
        400 | 401 | 403 | 404 => "invalid_request_error",
        429 => "rate_limit_exceeded",
        _ => "server_error",
    };
    let code = match status {
        401 => json!("invalid_api_key"),
        429 => json!("rate_limit_exceeded"),
        500 => json!("server_error"),
        _ => Value::Null,
    };
    json!({"error": {"message": message, "type": kind, "param": null, "code": code}})
}

pub(super) fn on_pass(m: &Inner, req: &Value, text: &str, p: u64, c: u64) -> Wire {
    let rid = format!("resp_{}", hex(32));
    let mid = format!("msg_{}", hex(32));
    let created = m.created as f64;
    let mut seq = 0u64;
    let response = |status: &str, output: Value, usage: Value| {
        json!({"id": rid, "object": "response", "created_at": created, "status": status, "error": null,
               "incomplete_details": null, "instructions": req.get("instructions").cloned().unwrap_or(Value::Null),
               "model": m.model, "output": output, "parallel_tool_calls": true, "tool_choice": "auto",
               "tools": [], "temperature": req.get("temperature").cloned().unwrap_or(Value::Null), "top_p": null,
               "max_output_tokens": req.get("max_output_tokens").cloned().unwrap_or(Value::Null),
               "previous_response_id": null, "usage": usage})
    };
    let mut ev = |kind: &str, body: Value| {
        let mut o = Map::new();
        o.insert("type".into(), json!(kind));
        o.insert("sequence_number".into(), json!(seq));
        seq += 1;
        if let Some(b) = body.as_object() {
            o.extend(b.clone());
        }
        sse(Some(kind), &Value::Object(o))
    };
    let part0 = json!({"type": "output_text", "text": "", "annotations": [], "logprobs": []});
    let mut part = part0.clone();
    part["text"] = json!(text);
    let msg0 = json!({"id": mid, "type": "message", "role": "assistant", "status": "in_progress", "content": []});
    let mut msg = msg0.clone();
    msg["status"] = json!("completed");
    msg["content"] = json!([part]);
    let usage = json!({"input_tokens": p, "input_tokens_details": {"cached_tokens": 0},
                       "output_tokens": c, "output_tokens_details": {"reasoning_tokens": 0},
                       "total_tokens": p + c});
    let at = json!({"item_id": mid, "output_index": 0, "content_index": 0});
    let with = |extra: Value| {
        let mut o = at.as_object().cloned().unwrap_or_default();
        o.extend(extra.as_object().cloned().unwrap_or_default());
        Value::Object(o)
    };
    let mut out = vec![
        ev(
            "response.created",
            json!({"response": response("in_progress", json!([]), Value::Null)}),
        ),
        ev(
            "response.in_progress",
            json!({"response": response("in_progress", json!([]), Value::Null)}),
        ),
        ev(
            "response.output_item.added",
            json!({"output_index": 0, "item": msg0}),
        ),
        ev("response.content_part.added", with(json!({"part": part0}))),
    ];
    for d in halves(text) {
        out.push(ev(
            "response.output_text.delta",
            with(json!({"delta": d, "logprobs": []})),
        ));
    }
    out.push(ev(
        "response.output_text.done",
        with(json!({"text": text, "logprobs": []})),
    ));
    out.push(ev(
        "response.content_part.done",
        with(json!({"part": part})),
    ));
    out.push(ev(
        "response.output_item.done",
        json!({"output_index": 0, "item": msg}),
    ));
    out.push(ev(
        "response.completed",
        json!({"response": response("completed", json!([msg]), usage)}),
    ));
    Wire {
        content_type: "text/event-stream; charset=utf-8",
        chunks: out,
        pause_at: None,
    }
}
