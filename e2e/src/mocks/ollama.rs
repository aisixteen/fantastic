//! ollama native: `POST /api/chat`, newline-delimited JSON; `GET /api/tags`.

use super::{halves, Inner, Probed, Wire};
use serde_json::{json, Value};

pub(super) fn error_body(message: &str) -> Value {
    json!({"error": message})
}

pub(super) fn probe(m: &Inner, path: &str) -> Option<Probed> {
    (path == "/api/tags").then(|| {
        Probed::Json(
            200,
            json!({"models": [{
                "name": m.model, "model": m.model, "modified_at": now(), "size": 1, "digest": "0".repeat(64),
                "details": {"parent_model": "", "format": "gguf", "family": "mock", "families": ["mock"],
                            "parameter_size": "1B", "quantization_level": "Q4_K_M"}}]}),
        )
    })
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

pub(super) fn on_pass(m: &Inner, text: &str, p: u64, c: u64) -> Wire {
    let line = |o: &Value| format!("{o}\n").into_bytes();
    let mut out: Vec<Vec<u8>> = halves(text)
        .into_iter()
        .map(|t| {
            line(&json!({"model": m.model, "created_at": now(),
                              "message": {"role": "assistant", "content": t}, "done": false}))
        })
        .collect();
    out.push(line(&json!({"model": m.model, "created_at": now(), "message": {"role": "assistant", "content": ""},
                          "done": true, "done_reason": "stop", "total_duration": 1_000_000, "load_duration": 1000,
                          "prompt_eval_count": p, "prompt_eval_duration": 100_000, "eval_count": c, "eval_duration": 100_000})));
    Wire {
        content_type: "application/x-ndjson",
        chunks: out,
        pause_at: None,
    }
}
