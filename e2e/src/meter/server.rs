//! The forwarding meter server: a recorder between the kernels of one run and a model
//! endpoint (vLLM or the Anthropic Messages API).
//!
//! The launcher points each test's endpoint variable at `<meter>/m/<test name><endpoint
//! path>`, so every request lands in `meter.jsonl` under the test that made it — sub-AIs
//! included, since they inherit the endpoint.
//!
//! Recorded per request: the endpoint's own `usage` — OpenAI-shaped (prompt / completion /
//! cached tokens; the last chunk of a stream carries it, with `stream_options.include_usage`)
//! or Anthropic-shaped (`message_start` input tokens with cache write and cache read,
//! `message_delta` output tokens), both written into the same fields: `prompt_tokens` (for
//! Anthropic, input + cache write + cache read), `cache_write_tokens`, `cached_tokens` (the
//! cache read), `completion_tokens` — plus `finish_reason` (Anthropic's `stop_reason`), time
//! to first byte and total time, and the request's message count and content chars (a
//! top-level Anthropic `system` counts into the chars). Headers are forwarded, never logged.
//!
//! THE PASS TEXT. Each request also lands as `passes/<tag>/<NNN>.txt` beside `meter.jsonl`:
//! the message the model was answering, its THINKING (the stream's `reasoning_content` /
//! `reasoning`, which no log or history row shows) and its reply — written when the stream
//! ends, so a pass cut at a timeout is kept too.

use crate::mocks::httpd::{Conn, Handled, Request, Server};
use crate::fixtures::py_dumps;
use crate::Result;
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Headers a hop owns: neither forwarded to the upstream nor back.
const HOP: [&str; 5] = ["host", "content-length", "connection", "transfer-encoding", "accept-encoding"];

/// Chars of a message's content: a string, or a list of content blocks.
fn text_len(content: &Value) -> usize {
    match content {
        Value::String(s) => s.chars().count(),
        Value::Array(a) => a.iter().filter(|p| p.is_object()).map(|p| p["text"].as_str().map_or(0, |t| t.chars().count())).sum(),
        _ => 0,
    }
}

/// `(message count, content chars)` of a request body; `None` when it is not a JSON map.
fn content_chars(body: &[u8]) -> Option<(usize, usize)> {
    let req: Value = serde_json::from_slice(body).ok()?;
    if !req.is_object() {
        return None;
    }
    let msgs = req["messages"].as_array().cloned().unwrap_or_default();
    let chars: usize = msgs.iter().map(|m| text_len(&m["content"])).sum::<usize>() + text_len(&req["system"]);
    Some((msgs.len(), chars))
}

/// The text of the last message of a request body ("" when there is none).
fn last_message(body: &[u8]) -> String {
    let Some(req) = serde_json::from_slice::<Value>(body).ok().filter(Value::is_object) else {
        return String::new();
    };
    let Some(last) = req["messages"].as_array().and_then(|m| m.last()) else {
        return String::new();
    };
    match &last["content"] {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter(|p| p.is_object()).map(|p| p["text"].as_str().unwrap_or("")).collect(),
        _ => String::new(),
    }
}

fn truthy(v: &Value) -> bool {
    crate::value::truthy(v)
}

/// The thought and the answer text one data object carries.
fn text_of(obj: &Value, think: &mut String, said: &mut String) {
    for ch in obj["choices"].as_array().into_iter().flatten() {
        let d = [&ch["delta"], &ch["message"]].into_iter().find(|d| truthy(d)).cloned().unwrap_or(json!({}));
        for k in ["reasoning_content", "reasoning"] {
            if let Some(r) = d[k].as_str().filter(|s| !s.is_empty()) {
                think.push_str(r);
                break;
            }
        }
        if let Some(c) = d["content"].as_str().filter(|s| !s.is_empty()) {
            said.push_str(c);
        }
    }
    // Anthropic: `content_block_delta` carries a text or a thinking delta.
    if obj["type"] == "content_block_delta" {
        let d = &obj["delta"];
        if d["type"] == "thinking_delta" {
            if let Some(r) = d["thinking"].as_str().filter(|s| !s.is_empty()) {
                think.push_str(r);
            }
        }
        if d["type"] == "text_delta" {
            if let Some(c) = d["text"].as_str().filter(|s| !s.is_empty()) {
                said.push_str(c);
            }
        }
    }
}

fn int_or_zero(v: &Value) -> i64 {
    if truthy(v) {
        v.as_i64().unwrap_or(0)
    } else {
        0
    }
}

/// Fold one data object's usage / stop reason into the request's record.
fn note(rec: &mut Map<String, Value>, obj: &Value) {
    if obj["type"] == "message_start" || obj["type"] == "message_delta" {
        note_anthropic(rec, obj);
        return;
    }
    if truthy(&obj["usage"]) {
        let u = &obj["usage"];
        rec.insert("prompt_tokens".into(), u["prompt_tokens"].clone());
        rec.insert("completion_tokens".into(), u["completion_tokens"].clone());
        if truthy(&u["prompt_tokens_details"]) {
            rec.insert("cached_tokens".into(), u["prompt_tokens_details"]["cached_tokens"].clone());
            if !u["prompt_tokens_details"]["cache_write_tokens"].is_null() {
                rec.insert("cache_write_tokens".into(), u["prompt_tokens_details"]["cache_write_tokens"].clone());
            }
        }
    }
    for ch in obj["choices"].as_array().into_iter().flatten() {
        if truthy(&ch["finish_reason"]) {
            rec.insert("finish_reason".into(), ch["finish_reason"].clone());
        }
    }
}

/// `message_start` carries the input side of usage; `message_delta` the output tokens
/// (cumulative, so the last one wins) and the stop reason. The prompt is input + cache write
/// + cache read, the same definition the backend records.
fn note_anthropic(rec: &mut Map<String, Value>, obj: &Value) {
    if obj["type"] == "message_start" {
        let u = &obj["message"]["usage"];
        let write = int_or_zero(&u["cache_creation_input_tokens"]);
        let read = int_or_zero(&u["cache_read_input_tokens"]);
        rec.insert("prompt_tokens".into(), json!(int_or_zero(&u["input_tokens"]) + write + read));
        rec.insert("cache_write_tokens".into(), json!(write));
        rec.insert("cached_tokens".into(), json!(read));
        return;
    }
    if truthy(&obj["usage"]) {
        rec.insert("completion_tokens".into(), obj["usage"]["output_tokens"].clone());
    }
    if truthy(&obj["delta"]["stop_reason"]) {
        rec.insert("finish_reason".into(), obj["delta"]["stop_reason"].clone());
    }
}

/// `v` as JSON with `, ` and `: ` separators, every non-ASCII character escaped.
fn dumps(v: &Value) -> String {
    let mut out = String::new();
    for c in py_dumps(v).chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// The state one running meter shares.
struct Meter {
    upstream: String,
    client: reqwest::Client,
    sink: Mutex<std::fs::File>,
    passes: PathBuf,
    seq: Mutex<HashMap<String, usize>>,
}

impl Meter {
    /// The next `NNN` of `tag`'s pass files.
    fn next_seq(&self, tag: &str) -> usize {
        let mut m = self.seq.lock().expect("seq");
        let n = m.entry(tag.to_string()).or_insert(0);
        *n += 1;
        *n
    }

    /// Write one finished request: its `meter.jsonl` line and its pass file.
    fn finish(&self, tag: &str, rec: &Map<String, Value>, body: &[u8], think: &str, said: &str) {
        let line = format!("{}\n", dumps(&Value::Object(rec.clone())));
        if let Ok(mut f) = self.sink.lock() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
        let dir = self.passes.join(tag);
        let _ = std::fs::create_dir_all(&dir);
        let head: Map<String, Value> = ["t0", "messages", "prompt_tokens", "completion_tokens", "dur", "finish_reason"]
            .iter()
            .map(|k| ((*k).to_string(), rec.get(*k).cloned().unwrap_or(Value::Null)))
            .collect();
        let text = format!(
            "{}\n\n=== ANSWERING ===\n{}\n\n=== THINKING ===\n{think}\n\n=== REPLY ===\n{said}\n",
            dumps(&Value::Object(head)),
            last_message(body),
        );
        let _ = std::fs::write(dir.join(format!("{:03}.txt", self.next_seq(tag))), text);
    }
}

/// Serve on `127.0.0.1:port` until the process is stopped.
///
/// # Errors
/// A port that cannot be bound, an `out` file that cannot be opened.
pub async fn serve(port: u16, upstream: &str, out: &Path) -> Result<()> {
    // Open for the server's whole life: every request lands as it ends.
    let sink = std::fs::OpenOptions::new().create(true).append(true).open(out)?;
    let passes = out.parent().map_or_else(|| PathBuf::from("passes"), |p| p.join("passes"));
    let meter = Arc::new(Meter {
        upstream: upstream.to_string(),
        client: reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()?,
        sink: Mutex::new(sink),
        passes,
        seq: Mutex::default(),
    });
    let m2 = meter.clone();
    let server = Server::start(Some(port), move |req, conn| -> Handled {
        let m = m2.clone();
        Box::pin(async move { route(&m, req, conn).await })
    })
    .await?;
    let _keep = &server;
    std::future::pending::<()>().await;
    Ok(())
}

async fn route(m: &Arc<Meter>, req: Request, mut conn: Conn) {
    if req.path == "/health" {
        let _ = conn.bytes(200, Some("text/plain; charset=utf-8"), b"ok", &[]).await;
        return;
    }
    let routed = req.path.strip_prefix("/m/").and_then(|r| r.split_once('/'));
    let Some((tag, rest)) = routed.filter(|(t, _)| !t.is_empty()) else {
        let _ = conn.bytes(404, Some("text/plain; charset=utf-8"), b"Not Found", &[]).await;
        return;
    };
    if req.method != "GET" && req.method != "POST" {
        let _ = conn.bytes(405, Some("text/plain; charset=utf-8"), b"Method Not Allowed", &[]).await;
        return;
    }
    forward(m, &req, tag, rest, &mut conn).await;
}

async fn forward(m: &Arc<Meter>, req: &Request, tag: &str, rest: &str, conn: &mut Conn) {
    let t0 = now();
    let began = Instant::now();
    let (n_msgs, chars) = content_chars(&req.body).map_or((Value::Null, Value::Null), |(a, b)| (json!(a), json!(b)));
    let mut rec = Map::new();
    rec.insert("tag".into(), json!(tag));
    rec.insert("path".into(), json!(rest));
    rec.insert("t0".into(), json!(t0));
    rec.insert("messages".into(), n_msgs);
    rec.insert("content_chars".into(), chars);
    let method = reqwest::Method::from_bytes(req.method.as_bytes()).unwrap_or(reqwest::Method::POST);
    let mut up = m.client.request(method, format!("{}/{rest}", m.upstream)).body(req.body.clone());
    for (k, v) in &req.headers {
        if !HOP.contains(&k.as_str()) {
            up = up.header(k.as_str(), v.as_str());
        }
    }
    let resp = match up.send().await {
        Ok(r) => r,
        Err(e) => {
            let _ = conn.bytes(502, Some("text/plain; charset=utf-8"), format!("meter: upstream: {e}").as_bytes(), &[]).await;
            return;
        }
    };
    let status = resp.status().as_u16();
    rec.insert("status".into(), json!(status));
    let keep: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter(|(k, _)| !HOP.contains(&k.as_str()) && k.as_str() != "content-encoding")
        .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string())))
        .collect();
    let mut think = String::new();
    let mut said = String::new();
    let mut alive = conn.chunked_head(status, &keep).await.is_ok();
    let mut buf: Vec<u8> = Vec::new();
    let mut first = true;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else { break };
        if first {
            rec.insert("ttfb".into(), json!(round3(began.elapsed().as_secs_f64())));
            first = false;
        }
        buf.extend_from_slice(&chunk);
        // whole lines are parsed as they complete; the unfinished tail waits
        while let Some(at) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=at).collect();
            let line = line.trim_ascii();
            if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.trim_ascii();
                if !data.is_empty() && data != b"[DONE]" {
                    if let Some(obj) = serde_json::from_slice::<Value>(data).ok().filter(Value::is_object) {
                        note(&mut rec, &obj);
                        text_of(&obj, &mut think, &mut said);
                    }
                }
            }
        }
        if alive && conn.chunk(&chunk).await.is_err() {
            // the client went away: the request still ends, and is recorded
            alive = false;
            break;
        }
    }
    if alive {
        let tail = buf.trim_ascii();
        if tail.starts_with(b"{") {
            if let Some(obj) = serde_json::from_slice::<Value>(tail).ok().filter(Value::is_object) {
                note(&mut rec, &obj);
                text_of(&obj, &mut think, &mut said);
            }
        }
        let _ = conn.finish().await;
    }
    rec.insert("dur".into(), json!(round3(began.elapsed().as_secs_f64())));
    // the files are written off the runtime's workers
    let (m2, tag, body) = (m.clone(), tag.to_string(), req.body.clone());
    let _ = tokio::task::spawn_blocking(move || m2.finish(&tag, &rec, &body, &think, &said)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec_of(frames: &[Value]) -> (Map<String, Value>, String, String) {
        let (mut rec, mut think, mut said) = (Map::new(), String::new(), String::new());
        for f in frames {
            note(&mut rec, f);
            text_of(f, &mut think, &mut said);
        }
        (rec, think, said)
    }

    #[test]
    fn an_openai_usage_with_a_cache_write_records_it() {
        let (rec, _, _) = rec_of(&[json!({"choices": [], "usage": {"prompt_tokens": 5323, "completion_tokens": 45, "prompt_tokens_details": {"cache_write_tokens": 5319, "cached_tokens": 0}}})]);
        assert_eq!((rec["cache_write_tokens"].clone(), rec["cached_tokens"].clone()), (json!(5319), json!(0)));
    }

    #[test]
    fn an_openai_stream_gives_usage_text_and_thought() {
        let (rec, think, said) = rec_of(&[
            json!({"choices": [{"delta": {"reasoning_content": "hm"}, "finish_reason": null}]}),
            json!({"choices": [{"delta": {"content": "hi"}, "finish_reason": "stop"}]}),
            json!({"choices": [], "usage": {"prompt_tokens": 9, "completion_tokens": 2, "prompt_tokens_details": {"cached_tokens": 4}}}),
        ]);
        assert_eq!((think.as_str(), said.as_str()), ("hm", "hi"));
        assert_eq!(Value::Object(rec), json!({"finish_reason": "stop", "prompt_tokens": 9, "completion_tokens": 2, "cached_tokens": 4}));
    }

    #[test]
    fn an_anthropic_stream_prices_input_plus_cache() {
        let (rec, think, said) = rec_of(&[
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 5, "cache_creation_input_tokens": 3, "cache_read_input_tokens": 2}}}),
            json!({"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": "t"}}),
            json!({"type": "content_block_delta", "delta": {"type": "text_delta", "text": "a"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 7}}),
        ]);
        assert_eq!((think.as_str(), said.as_str()), ("t", "a"));
        assert_eq!(rec["prompt_tokens"], 10);
        assert_eq!((rec["cache_write_tokens"].clone(), rec["cached_tokens"].clone()), (json!(3), json!(2)));
        assert_eq!((rec["completion_tokens"].clone(), rec["finish_reason"].clone()), (json!(7), json!("end_turn")));
    }

    #[test]
    fn request_sizes_count_system_and_blocks() {
        let body = r#"{"system": "abc", "messages": [{"content": "hé"}, {"content": [{"text": "xy"}, "z"]}]}"#.as_bytes();
        assert_eq!(content_chars(body), Some((2, 7)));
        assert_eq!(last_message(body), "xy");
        assert_eq!(content_chars(b"[1]"), None);
        assert_eq!(content_chars(b"nope"), None);
    }

    #[test]
    fn json_is_spaced_and_ascii() {
        assert_eq!(dumps(&json!({"a": "é", "b": [1, null]})), "{\"a\": \"\\u00e9\", \"b\": [1, null]}");
    }
}
