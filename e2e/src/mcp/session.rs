//! THE SHELL'S CALL INTO A RUNNING KERNEL, test side (#795): one MCP session on the
//! kernel's channel (`<state>/cli/send.yaml`, the operator channel: a loopback port and the token a
//! connection opens with), spoken the way `fantastic send` speaks it.
//!
//! EVERYTHING ASYNC: the `send` tool answers only the ACK (`{pid, status: accepted}`).
//! The result comes later as the session's notification `notifications/settle`, params
//! `{type: settle, re, status, data}`: `re` is the ack's pid, `data.outcomes` one row
//! `{pid, status, result}` per item:
//!
//! ```ignore
//! let row = call_settled(&proj.join(".fantastic"), "kernel", json!({"type": "reflect"}), 60.0).await;
//! row["result"]
//! ```

use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::client::SETTLE;

/// The operator channel file (`fantastic send`): every call is the kernel operator's.
pub const OPERATOR: &str = "send.yaml";
/// The narrow leg's channel file (`fantastic mcp`): outside AI tools, checked by grants.
pub const LEG: &str = "mcp.yaml";

/// One MCP client session; the deadline bounds every read (a hang guard, it fails).
pub struct Session {
    sock: TcpStream,
    buf: Vec<u8>,
    deadline: Instant,
    next_id: u64,
    /// Settles read before they were asked for.
    early: Vec<Value>,
}

impl Session {
    /// Open the session on the state folder's channel and `initialize` it.
    ///
    /// # Errors
    /// An unreadable channel file, a refused connection, or a write that fails.
    pub async fn open(state: &Path, timeout: f64) -> crate::Result<Self> {
        Self::open_on(state, OPERATOR, timeout).await
    }

    /// [`Session::open`] on the channel file `channel` of the state folder's `cli/`: [`OPERATOR`]
    /// (the shell's own, unchecked) or [`LEG`] (`fantastic mcp`'s, the narrow outside-tool leg).
    ///
    /// # Errors
    /// As [`Session::open`].
    pub async fn open_on(state: &Path, channel: &str, timeout: f64) -> crate::Result<Self> {
        let ep = super::disk::read_yaml(&state.join("cli").join(channel))?;
        let port = ep["port"].as_u64().ok_or_else(|| format!("{channel} has no port"))?;
        let token = ep["token"].as_str().map_or_else(|| ep["token"].to_string(), str::to_string);
        let bound = Duration::from_secs_f64(timeout);
        let mut sock = tokio::time::timeout(bound, TcpStream::connect(("127.0.0.1", u16::try_from(port)?)))
            .await
            .map_err(|_| "connecting to the kernel's channel timed out")??;
        sock.write_all(token.as_bytes()).await?;
        let mut s = Self { sock, buf: Vec::new(), deadline: Instant::now() + bound, next_id: 2, early: Vec::new() };
        s.write(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                        "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                                   "clientInfo": {"name": "e2e", "version": "0"}}}))
            .await?;
        s.write(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;
        Ok(s)
    }

    async fn write(&mut self, msg: &Value) -> crate::Result<()> {
        self.sock.write_all(format!("{msg}\n").as_bytes()).await?;
        Ok(())
    }

    /// The next JSON line, `Ok(None)` when the kernel closed the channel; a line that
    /// is not JSON is `{}`.
    ///
    /// # Errors
    /// No answer before the deadline.
    pub async fn read(&mut self) -> crate::Result<Option<Value>> {
        while !self.buf.contains(&b'\n') {
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("the MCP session got no answer in time".into());
            }
            let mut chunk = vec![0u8; 65536];
            let n = tokio::time::timeout(left, self.sock.read(&mut chunk))
                .await
                .map_err(|_| "the MCP session got no answer in time")??;
            if n == 0 {
                return Ok(None);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
        let at = self.buf.iter().position(|b| *b == b'\n').unwrap_or(0);
        let line: Vec<u8> = self.buf.drain(..=at).collect();
        Ok(Some(serde_json::from_slice(&line[..line.len() - 1]).unwrap_or_else(|_| json!({}))))
    }

    /// The tool call's ACK: `{pid, status: accepted}`, or `{error}` with the tool's text.
    ///
    /// # Errors
    /// A failed write or read.
    pub async fn send(&mut self, items: Value, tool: &str) -> crate::Result<Value> {
        let rid = self.next_id;
        self.next_id += 1;
        let args = if tool == "send" { json!({"items": items}) } else { items[0].clone() };
        self.write(&json!({"jsonrpc": "2.0", "id": rid, "method": "tools/call",
                           "params": {"name": tool, "arguments": args}}))
            .await?;
        while let Some(msg) = self.read().await? {
            if msg["method"] == SETTLE {
                self.early.push(msg);
                continue;
            }
            if msg["id"] != rid {
                continue;
            }
            if msg.get("error").is_some() {
                return Ok(json!({"error": msg["error"].to_string()}));
            }
            let text = msg["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
            return Ok(match serde_json::from_str::<Value>(&text) {
                Ok(ack) if ack.is_object() => ack,
                _ => json!({"error": text}),
            });
        }
        Ok(json!({"error": "the kernel closed the channel without an answer"}))
    }

    /// The settle notification naming `re`: its params `{type, re, status, data}`.
    ///
    /// # Errors
    /// No settle before the deadline.
    pub async fn settle(&mut self, re: i64) -> crate::Result<Value> {
        if let Some(i) = self.early.iter().position(|m| m["params"]["re"] == re) {
            return Ok(self.early.remove(i)["params"].clone());
        }
        while let Some(msg) = self.read().await? {
            if msg["method"] == SETTLE && msg["params"]["re"] == re {
                return Ok(msg["params"].clone());
            }
        }
        Ok(json!({"status": "lost", "data": {"error": "the kernel closed the channel before the call settled"}}))
    }
}

/// ONE item through the `send` tool: its row `{pid, status, result}` from the settle
/// notification; `{error}` when the call was not accepted or never settled.
pub async fn call_settled(state: &Path, target: &str, payload: Value, timeout: f64) -> Value {
    call_settled_on(state, OPERATOR, target, payload, timeout).await
}

/// [`call_settled`] on the channel file `channel`.
pub async fn call_settled_on(state: &Path, channel: &str, target: &str, payload: Value, timeout: f64) -> Value {
    let mut s = match Session::open_on(state, channel, timeout).await {
        Ok(s) => s,
        Err(e) => return json!({"error": format!("{e}")}),
    };
    let run = async {
        let ack = s.send(json!([{"target": target, "payload": payload}]), "send").await?;
        if ack["status"] != "accepted" {
            return Ok::<Value, crate::Error>(json!({"error": ack.get("error").map_or_else(|| ack.to_string(), |e| e.as_str().map_or_else(|| e.to_string(), str::to_string))}));
        }
        let p = s.settle(ack["pid"].as_i64().unwrap_or(-1)).await?;
        Ok(match p["data"]["outcomes"].as_array().and_then(|r| r.first()) {
            Some(row) => row.clone(),
            None => json!({"error": p.to_string()}),
        })
    };
    run.await.unwrap_or_else(|e| json!({"error": format!("{e}")}))
}

/// The item's `result` (`{}` when it has none), or `{error}`: what a probe reads.
pub async fn result_of(state: &Path, target: &str, payload: Value, timeout: f64) -> Value {
    result_of_on(state, OPERATOR, target, payload, timeout).await
}

/// [`result_of`] on the channel file `channel` ([`LEG`]: as the narrow `mcp` leg).
pub async fn result_of_on(state: &Path, channel: &str, target: &str, payload: Value, timeout: f64) -> Value {
    let row = call_settled_on(state, channel, target, payload, timeout).await;
    if row.get("error").is_some() && row.get("result").is_none() {
        return json!({"error": row["error"]});
    }
    crate::value::or_empty(&row["result"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::TcpListener;

    /// A fake kernel channel: reads the token, answers `tools/call` with an ack and,
    /// BEFORE the ack, a settle for another call (read early), then the settle.
    #[tokio::test]
    async fn a_call_is_an_ack_then_a_settle() {
        let dir = crate::oslayer::mkdtemp("e2e-unit-session-").unwrap();
        std::fs::create_dir_all(dir.join("cli")).unwrap();
        let lis = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = lis.local_addr().unwrap().port();
        std::fs::write(dir.join("cli/send.yaml"), format!("port: {port}\ntoken: tok-1\n")).unwrap();
        let srv = tokio::spawn(async move {
            let (mut s, _) = lis.accept().await.unwrap();
            let mut tok = [0u8; 5];
            s.read_exact(&mut tok).await.unwrap();
            assert_eq!(&tok, b"tok-1");
            let mut lines = BufReader::new(s).lines();
            while let Some(line) = lines.next_line().await.unwrap() {
                let m: Value = serde_json::from_str(&line).unwrap();
                if m["method"] == "tools/call" {
                    let early = json!({"jsonrpc": "2.0", "method": SETTLE, "params": {"re": 77, "type": "settle", "data": {}}});
                    let ack = json!({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [{"type": "text", "text": "{\"pid\": 9, \"status\": \"accepted\"}"}]}});
                    let settle = json!({"jsonrpc": "2.0", "method": SETTLE, "params": {"re": 9, "type": "settle", "status": "completed",
                        "data": {"outcomes": [{"pid": 9, "status": "completed", "result": {"id": "kernel"}}]}}});
                    let w = lines.get_mut();
                    for out in [early, ack, settle] {
                        w.write_all(format!("{out}\n").as_bytes()).await.unwrap();
                    }
                }
            }
        });
        let r = result_of(&dir, "kernel", json!({"type": "reflect"}), 10.0).await;
        assert_eq!(r, json!({"id": "kernel"}));
        srv.abort();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn no_channel_is_an_error_row() {
        let dir = crate::oslayer::mkdtemp("e2e-unit-session-").unwrap();
        let row = call_settled(&dir, "kernel", json!({"type": "ps"}), 2.0).await;
        assert!(row["error"].is_string());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
