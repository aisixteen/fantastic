//! backends/wire_responses — the OpenAI Responses wire, measured raw.
//!
//! Why whole product: a live endpoint contract probe: the raw Responses wire of the provider is measured with no kernel, and only a live endpoint shows it.
//!
//! No kernel and no provider: the endpoint our `responses_backend` talks to, asked
//! directly with the record the plug builds. What the provider relies on, checked at
//! the source — and the proxy's contract: raw text out, reasoning as `reasoning_text`,
//! a cut ends `response.incomplete`, stateless, native tools refused.
//!
//!   1. non-stream: `object:response`, `status:completed`, a `message` item whose
//!      `output_text` carries the answer;
//!   2. stream: `response.created` first, `response.completed` last, strictly rising
//!      `sequence_number`, output deltas that add up to `output_text.done`, any
//!      reasoning before the first output delta, closed by the server;
//!   3. a `max_output_tokens` cut: `response.incomplete` last, status `incomplete`,
//!      reason `max_output_tokens` — streamed and not;
//!   4. no `function_call` item for a plain prompt;
//!   5. refused with a 400: native `tools`, `store:true`, `previous_response_id`.

use fantastic_e2e::ai::backends::backend;
use fantastic_e2e::ai::proxy::quote_str;
use fantastic_e2e::ai::sse::{check, post_json, post_sse};
use fantastic_e2e::probe::{require_env, Ctx, Probe};
use fantastic_e2e::value::cut;
use fantastic_e2e::verdict::Outcome;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

pub const PROBE: Probe = Probe {
    id: "wire_responses",
    endpoints: &["RESPONSES_ENDPOINT"],
    roster: &[],
    run: |ctx| Box::pin(main(ctx)),
};

const ASK: &str = "Reply with exactly one word: pong";

fn headers(key: &str) -> Map<String, Value> {
    let mut h = Map::new();
    h.insert("authorization".into(), json!(format!("Bearer {key}")));
    h.insert("content-type".into(), json!("application/json"));
    h
}

fn body(model: &str, sampling: &Value, max_output_tokens: u64, stream: bool, over: Value) -> Value {
    let mut b = json!({
        "model": model,
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": ASK}]}],
        "max_output_tokens": max_output_tokens,
        "stream": stream,
        "store": false,
    });
    for extra in [sampling, &over] {
        if let (Some(m), Some(e)) = (b.as_object_mut(), extra.as_object()) {
            m.extend(e.clone());
        }
    }
    b
}

fn message_text(resp: &Value) -> String {
    resp["output"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|it| it["type"] == "message")
        .flat_map(|it| it["content"].as_array().into_iter().flatten())
        .filter(|p| p["type"] == "output_text")
        .map(|p| p["text"].as_str().unwrap_or(""))
        .collect()
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let bk = backend(None)?;
    let blockers = bk.blockers();
    if !blockers.is_empty() {
        return Ok(Outcome::Fail(blockers.join("; ")));
    }
    let url = ctx.endpoint("RESPONSES_ENDPOINT")?.to_string();
    let rec = bk.record(None, &Map::new());
    let key = require_env("OPENAI_API_KEY")?;
    let h = headers(&key);
    let sampling = rec.get("sampling").cloned().unwrap_or(Value::Null);
    let model = bk.model.clone();
    let budget = rec.get("max_tokens").and_then(Value::as_u64).filter(|b| *b != 0).unwrap_or(8192);
    let body = |max: u64, stream: bool, over: Value| body(&model, &sampling, max, stream, over);
    let mut checks: Vec<(String, bool)> = Vec::new();
    let c = &mut checks;

    // 1: non-stream
    let r = post_json(&url, &h, &body(budget, false, json!({}))).await?;
    let b = r.body.clone().unwrap_or_else(|| json!({}));
    check(c, "non-stream: 200 JSON", r.status == 200 && r.body.as_ref().is_some_and(Value::is_object), &format!("{} {}", r.status, cut(&r.text, 200)));
    check(
        c,
        "non-stream: object response, status completed",
        b["object"] == "response" && b["status"] == "completed",
        &format!("object={} status={}", quote_str(&b["object"]), quote_str(&b["status"])),
    );
    let kinds: Vec<Value> = b["output"].as_array().into_iter().flatten().map(|it| it["type"].clone()).collect();
    check(
        c,
        "non-stream: message item carries output_text",
        !message_text(&b).trim().is_empty(),
        &format!("items={} text={}", quote_str(&Value::Array(kinds.clone())), quote_str(&json!(cut(&message_text(&b), 60)))),
    );
    check(c, "non-stream: no function_call item", !kinds.iter().any(|k| k == "function_call"), &quote_str(&Value::Array(kinds)));
    println!("     usage={}  (reported only — ai_core calibrates when present)", quote_str(&b["usage"]));

    // 2: stream
    let r = post_sse(&url, &h, &body(budget, true, json!({}))).await?;
    check(c, "stream: 200 text/event-stream", r.status == 200 && r.ctype.contains("event-stream"), &format!("{} {} {}", r.status, r.ctype, cut(&r.text, 200)));
    let ev = &r.events;
    let types: Vec<&str> = ev.iter().map(|e| e["type"].as_str().unwrap_or("")).collect();
    check(
        c,
        "stream: response.created first, response.completed last",
        types.first() == Some(&"response.created") && types.last() == Some(&"response.completed"),
        &format!("first={:?} last={:?} n={}", types.iter().take(1).collect::<Vec<_>>(), types.iter().rev().take(1).collect::<Vec<_>>(), types.len()),
    );
    let seq: Vec<Option<i64>> = ev.iter().map(|e| e["sequence_number"].as_i64()).collect();
    check(
        c,
        "stream: sequence_number strictly rising",
        seq.iter().all(Option::is_some) && seq.windows(2).all(|w| w[0] < w[1]),
        &format!("{:?}…{:?}", seq.iter().take(3).collect::<Vec<_>>(), seq.iter().rev().take(2).rev().collect::<Vec<_>>()),
    );
    let join = |ty: &str, field: &str| -> String { ev.iter().filter(|e| e["type"] == ty).map(|e| e[field].as_str().unwrap_or("")).collect() };
    let deltas = join("response.output_text.delta", "delta");
    let done = join("response.output_text.done", "text");
    let fin = ev.last().map_or(Value::Null, |e| e["response"].clone());
    let fin_text = message_text(&fin);
    check(
        c,
        "stream: output deltas == output_text.done == final message",
        !deltas.trim().is_empty() && deltas == done && done == fin_text,
        &format!("{} / {} / {}", quote_str(&json!(cut(&deltas, 40))), quote_str(&json!(cut(&done, 40))), quote_str(&json!(cut(&fin_text, 40)))),
    );
    let reasoning: Vec<usize> = types
        .iter()
        .enumerate()
        .filter(|(_, t)| matches!(**t, "response.reasoning_text.delta" | "response.reasoning_summary_text.delta"))
        .map(|(i, _)| i)
        .collect();
    let first_out = types.iter().position(|t| *t == "response.output_text.delta");
    check(
        c,
        "stream: reasoning (if any) before the first output delta",
        reasoning.is_empty() || first_out.is_none() || reasoning.iter().max() < first_out.as_ref(),
        &format!("reasoning_deltas={}", reasoning.len()),
    );
    check(c, "stream: no function_call item", !ev.iter().any(|e| e["item"]["type"] == "function_call"), "");
    check(c, "stream: closed by the server", r.closed, "");

    // 3: the cut — streamed, then not
    let r = post_sse(&url, &h, &body(16, true, json!({}))).await?;
    let last = r.events.last().cloned().unwrap_or(Value::Null);
    let lr = &last["response"];
    check(
        c,
        "cut stream: response.incomplete last, reason max_output_tokens",
        last["type"] == "response.incomplete" && lr["status"] == "incomplete" && lr["incomplete_details"]["reason"] == "max_output_tokens",
        &format!("last={} status={} details={}", quote_str(&last["type"]), quote_str(&lr["status"]), quote_str(&lr["incomplete_details"])),
    );
    check(c, "cut stream: closed by the server", r.closed, "");
    let r = post_json(&url, &h, &body(16, false, json!({}))).await?;
    let b = r.body.clone().unwrap_or_else(|| json!({}));
    check(
        c,
        "cut non-stream: status incomplete, reason max_output_tokens",
        b["status"] == "incomplete" && b["incomplete_details"]["reason"] == "max_output_tokens",
        &format!("{} status={} details={}", r.status, quote_str(&b["status"]), quote_str(&b["incomplete_details"])),
    );

    // 5: refusals — raw means no native tools; stateless means no server-side state
    let tool = json!({"type": "function", "name": "ping", "parameters": {"type": "object", "properties": {}}});
    for (name, over) in [
        ("native tools", json!({"tools": [tool]})),
        ("store:true", json!({"store": true})),
        ("previous_response_id", json!({"previous_response_id": "resp_e2e_probe"})),
    ] {
        let r = post_json(&url, &h, &body(64, false, over)).await?;
        check(c, &format!("refused with 400: {name}"), r.status == 400, &format!("{} {}", r.status, cut(&r.text, 120)));
    }

    let n_ok = checks.iter().filter(|(_, ok)| *ok).count();
    let ok = n_ok == checks.len();
    Ok(Outcome::of(ok, format!("{n_ok}/{} wire checks{}", checks.len(), if ok { "" } else { " — see XX lines" })))
}
