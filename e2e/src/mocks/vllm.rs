//! vLLM (OpenAI-compatible chat): `POST /v1/chat/completions` over SSE, `GET /v1/models`,
//! `GET /metrics` (the `vllm:cache_config_info` gauge).
//!
//! Wire shapes, from vLLM's own server and the OpenAI `ChatCompletionChunk`: the first
//! delta `{"role":"assistant","content":""}`, the answer, a last chunk with
//! `finish_reason:"stop"` and an empty delta, with `stream_options.include_usage` a
//! usage-only chunk (`choices: []`), then `data: [DONE]`.

use super::hex;
use super::Plan;
use super::{frames, halves, split_think, sse, Inner, Probed, Wire};
use serde_json::{json, Value};

/// The prefix of a scripted answer whose stream is cut at `max_tokens`.
pub const CUT: &str = "<cut>";

pub(super) fn error_body(status: u16, message: &str) -> Value {
    let kind = match status {
        400 => "BadRequestError",
        401 => "Unauthorized",
        404 => "NotFoundError",
        500 => "InternalServerError",
        503 => "ServiceUnavailable",
        _ => "Error",
    };
    json!({"error": {"message": message, "type": kind, "param": null, "code": status}})
}

pub(super) fn probe(m: &Inner, path: &str) -> Option<Probed> {
    match path {
        "/v1/models" => Some(Probed::Json(
            200,
            json!({"object": "list", "data": [{
                "id": m.model, "object": "model", "created": m.created,
                "owned_by": "vllm", "root": m.model, "parent": null,
                "max_model_len": m.opts.context_window, "permission": []}]}),
        )),
        "/metrics" => {
            let tokens = m.opts.kv_slots * m.opts.context_window;
            let labels: [(&str, String); 7] = [
                ("block_size", m.opts.block_size.to_string()),
                ("cache_dtype", "auto".into()),
                ("enable_prefix_caching", "True".into()),
                ("engine", "0".into()),
                (
                    "kv_cache_max_concurrency",
                    format!("{:?}", m.opts.kv_slots as f64),
                ),
                ("kv_cache_size_tokens", tokens.to_string()),
                ("num_gpu_blocks", (tokens / m.opts.block_size).to_string()),
            ];
            let body: Vec<String> = labels.iter().map(|(k, v)| format!("{k}=\"{v}\"")).collect();
            Some(Probed::Text(
                200,
                format!(
                    "# HELP vllm:cache_config_info Information of the LLMEngine CacheConfig\n\
                     # TYPE vllm:cache_config_info gauge\n\
                     vllm:cache_config_info{{{}}} 1.0\n",
                    body.join(",")
                ),
            ))
        }
        _ => None,
    }
}

pub(super) fn on_pass(
    m: &Inner,
    req: &Value,
    text: &str,
    p: u64,
    c: u64,
    thinking: bool,
    plan: Plan,
) -> Wire {
    let cid = format!("chatcmpl-{}", hex(32));
    let created = m.created;
    let chunk = |delta: Value, finish: Value| {
        sse(
            None,
            &json!({"id": cid, "object": "chat.completion.chunk", "created": created, "model": m.model,
                          "choices": [{"index": 0, "delta": delta, "logprobs": null, "finish_reason": finish}]}),
        )
    };
    // a stream cut at the output bound: an answer starting with `<cut>` streams the rest,
    // then ends with `finish_reason: length` (no usage chunk)
    if let Some(rest) = text.strip_prefix(CUT) {
        let mut out = vec![chunk(
            json!({"role": "assistant", "content": ""}),
            Value::Null,
        )];
        out.extend(
            halves(rest)
                .into_iter()
                .map(|t| chunk(json!({"content": t}), Value::Null)),
        );
        out.push(chunk(json!({}), json!("length")));
        out.push(b"data: [DONE]\n\n".to_vec());
        return Wire {
            content_type: "text/event-stream; charset=utf-8",
            chunks: out,
            pause_at: None,
        };
    }
    let (think, answer) = if thinking {
        split_think(text)
    } else {
        (String::new(), text.to_string())
    };
    let mut out = vec![chunk(
        json!({"role": "assistant", "content": ""}),
        Value::Null,
    )];
    out.extend(
        halves(&think)
            .into_iter()
            .map(|t| chunk(json!({"reasoning_content": t}), Value::Null)),
    );
    // a held answer: its first line (in frames, when they are sized), then (after the pause)
    // the rest
    let held = !plan.stall_mid.is_zero();
    let mut pause_at = None;
    let parts = if held {
        let (first, rest) = match answer.split_once('\n') {
            Some((h, t)) => (format!("{h}\n"), t.to_string()),
            None => (answer.clone(), String::new()),
        };
        let mut parts = match m.opts.frame_chars {
            0 => vec![first],
            n => frames(&first, n),
        };
        pause_at = Some((out.len() + parts.len(), plan.stall_mid));
        parts.push(rest);
        parts
    } else {
        frames(&answer, m.opts.frame_chars)
    };
    out.extend(
        parts
            .into_iter()
            .filter(|t| !held || !t.is_empty())
            .map(|t| chunk(json!({"content": t}), Value::Null)),
    );
    if plan.cut {
        return Wire {
            content_type: "text/event-stream; charset=utf-8",
            chunks: out,
            pause_at,
        };
    }
    out.push(chunk(json!({}), json!("stop")));
    if req["stream_options"]["include_usage"]
        .as_bool()
        .unwrap_or(false)
    {
        // the usage-only final chunk: EMPTY choices, then `usage`
        out.push(sse(
            None,
            &json!({"id": cid, "object": "chat.completion.chunk", "created": created, "model": m.model,
                    "choices": [], "usage": {"prompt_tokens": p, "completion_tokens": c, "total_tokens": p + c}}),
        ));
    }
    out.push(b"data: [DONE]\n\n".to_vec());
    Wire {
        content_type: "text/event-stream; charset=utf-8",
        chunks: out,
        pause_at,
    }
}
