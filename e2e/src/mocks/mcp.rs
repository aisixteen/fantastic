//! A FAKE MCP SERVER (protocol 2026-07-28) on loopback, over [`super::httpd::Server`]: it
//! demands the key as `Authorization: Bearer`, checks the `Mcp-*` headers against the
//! request's `_meta`, serves `server/discover`, `tools/list` by cursor (three a page) and
//! `tools/call` for its tools (`get_weather`, `fail`, `picture`, `stream`, `structured`, `ask`,
//! `weird`, `cut`), and keeps every request it saw. One owner, shared by E95 (the kernel's
//! MCP client) and E62 (the canvas's `mcp connector`).

use super::httpd::{Handled, Request, Server};
use crate::fixtures::text_of;
use crate::Result;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x01raw";
/// The protocol version it speaks.
pub const PROTOCOL: &str = "2026-07-28";

pub fn tools() -> Vec<Value> {
    vec![
        json!({"name": "get_weather", "title": "Weather",
               "description": "Current weather for a city. Units default to metric.",
               "inputSchema": {"type": "object",
                               "properties": {"city": {"type": "string"}, "days": {"type": "integer"},
                                              "region": {"type": "string", "x-mcp-header": "Region"}},
                               "required": ["city"]}}),
        json!({"name": "fail", "description": "Always a tool error.", "inputSchema": {"type": "object"}}),
        json!({"name": "picture", "inputSchema": {"type": "object", "additionalProperties": false}}),
        json!({"name": "stream", "description": "Answers over SSE with progress.", "inputSchema": {"type": "object"}}),
        json!({"name": "structured", "inputSchema": {"type": "object"}}),
        json!({"name": "ask", "inputSchema": {"type": "object"}}),
        json!({"name": "weird", "inputSchema": {"type": "object"}}),
        json!({"name": "cut", "inputSchema": {"type": "object"}}),
        json!({"name": "reflect", "inputSchema": {"type": "object"}}),
        json!({"name": "ps", "inputSchema": {"type": "object"}}),
        json!({"name": "fail", "inputSchema": {"type": "object"}}),
        json!({"name": "bad_header",
               "inputSchema": {"type": "object",
                               "properties": {"xs": {"type": "array", "items": {"type": "string", "x-mcp-header": "X"}}}}}),
    ]
}

// ─── the fake server ──────────────────────────────────────────────────

/// What the fake answers: status, content type, body.
type Answer = (u16, Option<&'static str>, Vec<u8>);

/// A 2026-07-28 MCP server on 127.0.0.1: what it saw, and how it answers.
pub struct Fake {
    /// Every request it saw: `(headers, body)`.
    pub seen: Arc<Mutex<Vec<(Value, Value)>>>,
    /// Its server.
    pub server: Server,
    /// The key it demands as `Authorization: Bearer`.
    pub key: String,
    /// The tools it lists now ([`Fake::offer`] adds one).
    tools: Arc<Mutex<Vec<Value>>>,
    /// Woken at each request it takes: the event a wait on its calls rides.
    pub arrived: Arc<tokio::sync::Notify>,
}

fn ok(body: &Value, result: Value) -> Answer {
    let mut res = json!({"resultType": "complete"});
    if let (Some(m), Some(r)) = (res.as_object_mut(), result.as_object()) {
        m.extend(r.clone());
    }
    (
        200,
        Some("application/json"),
        json!({"jsonrpc": "2.0", "id": body["id"], "result": res})
            .to_string()
            .into_bytes(),
    )
}

fn err(status: u16, body: &Value, code: i64, msg: &str) -> Answer {
    (
        status,
        Some("application/json"),
        json!({"jsonrpc": "2.0", "id": body["id"], "error": {"code": code, "message": msg}})
            .to_string()
            .into_bytes(),
    )
}

/// A header of a request's headers JSON, by lower-cased name.
pub fn hdr<'a>(h: &'a Value, k: &str) -> Option<&'a str> {
    h[k].as_str()
}

fn answer(key: &str, all: &[Value], h: &Value, body: &Value) -> Answer {
    if hdr(h, "authorization") != Some(&format!("Bearer {key}")) {
        return (401, None, Vec::new());
    }
    let meta = &body["params"]["_meta"];
    let have = |k: &str| meta.get(k).is_some();
    if !(have("io.modelcontextprotocol/protocolVersion")
        && have("io.modelcontextprotocol/clientCapabilities"))
    {
        return err(400, body, -32602, "missing _meta");
    }
    if hdr(h, "mcp-protocol-version") != meta["io.modelcontextprotocol/protocolVersion"].as_str() {
        return err(400, body, -32020, "protocol header mismatch");
    }
    if hdr(h, "mcp-method") != body["method"].as_str() {
        return err(400, body, -32020, "Mcp-Method mismatch");
    }
    let accept = hdr(h, "accept").unwrap_or("");
    if !accept.contains("application/json") || !accept.contains("text/event-stream") {
        return (406, None, Vec::new());
    }
    match body["method"].as_str().unwrap_or("") {
        "server/discover" => ok(
            body,
            json!({"supportedVersions": [PROTOCOL], "capabilities": {"tools": {"listChanged": true}},
                   "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "e2e-fake", "version": "1"}},
                   "instructions": "Weather and friends."}),
        ),
        "tools/list" => {
            let start: usize = match &body["params"]["cursor"] {
                Value::String(s) => s.parse().unwrap_or(0),
                _ => 0,
            };
            let page: Vec<Value> = all.iter().skip(start).take(3).cloned().collect();
            let mut res = json!({"tools": page});
            if start + 3 < all.len() {
                res["nextCursor"] = json!((start + 3).to_string());
            }
            ok(body, res)
        }
        "tools/call" => {
            let name = body["params"]["name"].as_str().unwrap_or("");
            if hdr(h, "mcp-name") != Some(name) {
                return err(400, body, -32020, "Mcp-Name mismatch");
            }
            tool(name, &body["params"]["arguments"], body, h)
        }
        m => err(404, body, -32601, &format!("no method {m}")),
    }
}

fn tool(name: &str, args: &Value, body: &Value, h: &Value) -> Answer {
    let b64 = crate::value::b64_encode(PNG);
    match name {
        "get_weather" => {
            if args.get("city").is_none() || args["city"] == "Nowhere" {
                return err(400, body, -32602, "city required");
            }
            if !args["region"].is_null()
                && args.get("region").is_some()
                && hdr(h, "mcp-param-region") != args["region"].as_str()
            {
                return err(400, body, -32020, "Mcp-Param-Region mismatch");
            }
            return ok(
                body,
                json!({"content": [{"type": "text", "text": format!("sunny in {}", text_of(&args["city"]))}], "isError": false}),
            );
        }
        "fail" => {
            return ok(
                body,
                json!({"content": [{"type": "text", "text": "no such city"}], "isError": true}),
            );
        }
        "picture" => {
            return ok(
                body,
                json!({"content": [
                    {"type": "image", "data": b64, "mimeType": "image/png"},
                    {"type": "resource", "resource": {"uri": "mem://x", "mimeType": "application/octet-stream", "blob": b64}}]}),
            );
        }
        "structured" => {
            return ok(
                body,
                json!({"content": [{"type": "text", "text": "{\"t\": 21}"}], "structuredContent": {"t": 21}}),
            );
        }
        "ask" => {
            return ok(
                body,
                json!({"resultType": "input_required",
                       "inputRequests": {"who": {"method": "elicitation/create", "params": {"message": "name?"}}},
                       "requestState": "st-1"}),
            );
        }
        "typed" => {
            return ok(
                body,
                json!({"content": [{"type": "text", "text": "taken"}], "isError": false}),
            );
        }
        "weird" => return ok(body, json!({"resultType": "telepathy"})),
        _ => {}
    }
    let mut events: Vec<Value> = Vec::new();
    if name == "stream" {
        events = vec![
            json!({"jsonrpc": "2.0", "method": "notifications/progress",
                   "params": {"progressToken": "p", "progress": 1, "total": 2}}),
            json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "half"}}),
            json!({"jsonrpc": "2.0", "id": body["id"],
                   "result": {"resultType": "complete", "content": [{"type": "text", "text": "done"}]}}),
        ];
    }
    if name == "cut" {
        events = vec![json!({"jsonrpc": "2.0", "method": "notifications/progress",
                             "params": {"progressToken": "p", "progress": 1}})];
    }
    let mut sse = String::from(": keep-alive\n\n");
    for e in &events {
        sse.push_str(&format!("data: {e}\n\n"));
    }
    (200, Some("text/event-stream"), sse.into_bytes())
}

impl Fake {
    pub async fn start(key: &str) -> Result<Self> {
        Self::serving(key, tools()).await
    }

    /// [`Fake::start`] with `tools` for its list.
    pub async fn serving(key: &str, tools: Vec<Value>) -> Result<Self> {
        let tools = Arc::new(Mutex::new(tools));
        let seen: Arc<Mutex<Vec<(Value, Value)>>> = Arc::default();
        let (s2, key2) = (seen.clone(), key.to_string());
        let arrived = Arc::new(tokio::sync::Notify::new());
        let (a2, t2) = (arrived.clone(), tools.clone());
        let server = Server::start(None, move |req: Request, mut conn| -> Handled {
            let (seen, key, arrived, tools) = (s2.clone(), key2.clone(), a2.clone(), t2.clone());
            Box::pin(async move {
                if req.method == "GET" {
                    // the 2026-07-28 transport has no GET stream
                    let _ = conn.bytes(405, None, b"", &[]).await;
                    return;
                }
                let body: Value = if req.body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&req.body).unwrap_or(Value::Null)
                };
                let h = req.headers_json();
                seen.lock().expect("seen").push((h.clone(), body.clone()));
                arrived.notify_waiters();
                let now = tools.lock().expect("tools").clone();
                let (status, ctype, payload) = answer(&key, &now, &h, &body);
                let _ = conn.bytes(status, ctype, &payload, &[]).await;
            })
        })
        .await?;
        Ok(Self {
            seen,
            server,
            key: key.to_string(),
            tools,
            arrived,
        })
    }

    /// List `tool` too from now on, after the ones it lists; a client reads it at its next `tools/list`.
    ///
    /// # Panics
    /// A poisoned lock.
    pub fn offer(&self, tool: Value) {
        self.tools.lock().expect("tools").push(tool);
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.server.port)
    }

    pub fn calls(&self, method: &str) -> Vec<(Value, Value)> {
        self.seen
            .lock()
            .expect("seen")
            .iter()
            .filter(|(_, b)| b["method"] == method)
            .cloned()
            .collect()
    }

    /// Resume when it has seen more than `n` calls of `method`: at each request it takes
    /// (the guard `secs` bounds a miss).
    pub async fn calls_beyond(&self, method: &str, n: usize, secs: f64) -> bool {
        let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs);
        loop {
            let woken = self.arrived.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            if self.calls(method).len() > n {
                return true;
            }
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() || tokio::time::timeout(left, woken).await.is_err() {
                return self.calls(method).len() > n;
            }
        }
    }

    pub fn all(&self) -> Vec<(Value, Value)> {
        self.seen.lock().expect("seen").clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn headers(key: &str) -> Vec<(String, String)> {
        [
            ("authorization", format!("Bearer {key}")),
            ("mcp-protocol-version", PROTOCOL.into()),
            ("mcp-method", "tools/list".into()),
            ("accept", "application/json, text/event-stream".into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    fn body(cursor: Option<&str>) -> Value {
        let mut p = json!({"_meta": {"io.modelcontextprotocol/protocolVersion": PROTOCOL, "io.modelcontextprotocol/clientCapabilities": {}}});
        if let Some(c) = cursor {
            p["cursor"] = json!(c);
        }
        json!({"id": 1, "method": "tools/list", "params": p})
    }

    #[tokio::test]
    async fn it_refuses_without_the_key_pages_by_three_and_counts_calls() {
        let f = Fake::start("kk").await.unwrap();
        let b = body(None).to_string();
        let r = crate::http::request(
            f.server.port,
            "POST",
            "/mcp",
            &[],
            b.as_bytes(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(r.status, 401);
        let r = crate::http::request(
            f.server.port,
            "POST",
            "/mcp",
            &headers("kk"),
            b.as_bytes(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            (
                v["result"]["tools"].as_array().unwrap().len(),
                v["result"]["nextCursor"].clone()
            ),
            (3, json!("3"))
        );
        assert_eq!(
            f.calls("tools/list").len(),
            2,
            "the refused request is seen too"
        );
        assert_eq!(f.all().len(), 2);
        // a tool offered while it runs is listed by the next `tools/list`
        let last = tools().len();
        f.offer(json!({"name": "late", "inputSchema": {"type": "object"}}));
        let r = crate::http::request(
            f.server.port,
            "POST",
            "/mcp",
            &headers("kk"),
            body(Some(&last.to_string())).to_string().as_bytes(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["result"]["tools"][0]["name"], "late", "{v}");
        let mut h = headers("kk");
        h[2].1 = "x".into();
        let r = crate::http::request(
            f.server.port,
            "POST",
            "/mcp",
            &h,
            b.as_bytes(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(r.status, 400);
        f.server.stop();
    }
}
