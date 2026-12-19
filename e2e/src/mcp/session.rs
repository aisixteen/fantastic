//! THE SHELL'S CALL INTO A RUNNING KERNEL, test side (#795): one MCP session on the
//! kernel's channel (the user-only socket [`channel`] names after the state folder;
//! a pipe of that name on Windows), spoken the way `fantastic send` speaks it.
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
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::client::SETTLE;

/// A channel connection: bytes both ways.
trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// The channel `name` (`mcp.sock`, `tui.sock`) of the kernel on `state`, as the host's
/// `local::address` names it: `fantastic-<FNV-1a of the state folder's canonical path,
/// lowercased>-<name>`, in [`channel_folder`] (a pipe of that name on Windows). Ask it
/// again once the host made the state folder: the name is of its real path.
#[must_use]
pub fn channel(state: &Path, name: &str) -> std::path::PathBuf {
    let canonical = std::fs::canonicalize(state).unwrap_or_else(|_| state.to_path_buf());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in canonical.to_string_lossy().to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let file = format!("fantastic-{h:016x}-{name}");
    #[cfg(unix)]
    {
        channel_folder().join(file)
    }
    #[cfg(windows)]
    {
        std::path::PathBuf::from(format!(r"\\.\pipe\{file}"))
    }
}

/// This user's channel folder: `fantastic-<uid>` under `$XDG_RUNTIME_DIR`, else
/// `$TMPDIR`, else `/tmp`, as the host's `local` picks it.
#[cfg(unix)]
#[must_use]
pub fn channel_folder() -> std::path::PathBuf {
    let base = ["XDG_RUNTIME_DIR", "TMPDIR"]
        .iter()
        .filter_map(std::env::var_os)
        .map(std::path::PathBuf::from)
        .find(|p| p.is_absolute() && p.is_dir())
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    // SAFETY: getuid has no preconditions and cannot fail
    let uid = unsafe { libc::getuid() };
    base.join(format!("fantastic-{uid}"))
}

/// Where a channel of `state` appears, to watch for it: this user's channel folder
/// (made, `0o700`, when missing), or `state` on Windows (a pipe is no file).
///
/// # Errors
/// The folder cannot be made.
pub fn channel_watch(state: &Path) -> std::io::Result<std::path::PathBuf> {
    #[cfg(unix)]
    {
        let _ = state;
        let folder = channel_folder();
        if !folder.is_dir() {
            std::fs::create_dir_all(&folder)?;
            std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        }
        Ok(folder)
    }
    #[cfg(windows)]
    {
        Ok(state.to_path_buf())
    }
}

/// The kernel's MCP channel on `state`.
#[cfg(unix)]
async fn connect(state: &Path) -> std::io::Result<Box<dyn Duplex>> {
    Ok(Box::new(
        tokio::net::UnixStream::connect(channel(state, "mcp.sock")).await?,
    ))
}

/// The kernel's MCP channel on `state`.
#[cfg(windows)]
async fn connect(state: &Path) -> std::io::Result<Box<dyn Duplex>> {
    Ok(Box::new(
        tokio::net::windows::named_pipe::ClientOptions::new().open(channel(state, "mcp.sock"))?,
    ))
}

/// One MCP client session; the deadline bounds every read (a hang guard, it fails).
pub struct Session {
    sock: Box<dyn Duplex>,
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
    /// A refused connection, or a write that fails.
    pub async fn open(state: &Path, timeout: f64) -> crate::Result<Self> {
        let bound = Duration::from_secs_f64(timeout);
        let sock = tokio::time::timeout(bound, connect(state))
            .await
            .map_err(|_| "connecting to the kernel's channel timed out")??;
        let mut s = Self {
            sock,
            buf: Vec::new(),
            deadline: Instant::now() + bound,
            next_id: 2,
            early: Vec::new(),
        };
        s.write(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                        "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                                   "clientInfo": {"name": "e2e", "version": "0"}}}))
            .await?;
        s.write(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await?;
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
        Ok(Some(
            serde_json::from_slice(&line[..line.len() - 1]).unwrap_or_else(|_| json!({})),
        ))
    }

    /// The tool call's ACK: `{pid, status: accepted}`, or `{error}` with the tool's text.
    ///
    /// # Errors
    /// A failed write or read.
    pub async fn send(&mut self, items: Value, tool: &str) -> crate::Result<Value> {
        let rid = self.next_id;
        self.next_id += 1;
        let args = if tool == "send" {
            json!({"items": items})
        } else {
            items[0].clone()
        };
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
            let text = msg["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string();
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
        Ok(
            json!({"status": "lost", "data": {"error": "the kernel closed the channel before the call settled"}}),
        )
    }
}

/// ONE item through the `send` tool: its row `{pid, status, result}` from the settle
/// notification; `{error}` when the call was not accepted or never settled.
pub async fn call_settled(state: &Path, target: &str, payload: Value, timeout: f64) -> Value {
    let mut s = match Session::open(state, timeout).await {
        Ok(s) => s,
        Err(e) => return json!({"error": format!("{e}")}),
    };
    let run = async {
        let ack = s
            .send(json!([{"target": target, "payload": payload}]), "send")
            .await?;
        if ack["status"] != "accepted" {
            return Ok::<Value, crate::Error>(
                json!({"error": ack.get("error").map_or_else(|| ack.to_string(), |e| e.as_str().map_or_else(|| e.to_string(), str::to_string))}),
            );
        }
        let p = s.settle(ack["pid"].as_i64().unwrap_or(-1)).await?;
        Ok(
            match p["data"]["outcomes"].as_array().and_then(|r| r.first()) {
                Some(row) => row.clone(),
                None => json!({"error": p.to_string()}),
            },
        )
    };
    run.await
        .unwrap_or_else(|e| json!({"error": format!("{e}")}))
}

/// The item's `result` (`{}` when it has none), or `{error}`: what a probe reads.
pub async fn result_of(state: &Path, target: &str, payload: Value, timeout: f64) -> Value {
    let row = call_settled(state, target, payload, timeout).await;
    if row.get("error").is_some() && row.get("result").is_none() {
        return json!({"error": row["error"]});
    }
    crate::value::or_empty(&row["result"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};

    /// A fake kernel channel: answers `tools/call` with an ack and, BEFORE the ack,
    /// a settle for another call (read early), then the settle.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_call_is_an_ack_then_a_settle() {
        let dir = crate::oslayer::mkdtemp("e2e-unit-session-").unwrap();
        std::fs::create_dir_all(dir.join("cli")).unwrap();
        // the real channel folder, made 0o700 the way the product makes it (a plain
        // create_dir_all leaves it 0o775, and every later bind refuses it)
        channel_watch(&dir).unwrap();
        let at = channel(&dir, "mcp.sock");
        let _ = std::fs::remove_file(&at);
        let lis = tokio::net::UnixListener::bind(&at).unwrap();
        let srv = tokio::spawn(async move {
            let (s, _) = lis.accept().await.unwrap();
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
