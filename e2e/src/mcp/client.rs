//! A scripted stdio MCP client, protocol 2025-11-25 — the one Claude Code's stdio
//! client speaks (its first frame is `initialize` at that version). No Claude Code is
//! ever run by a test (TOS): this is the whole of its part.
//!
//! EVERYTHING ASYNC (#795): a tool call answers its ACK, `{pid, status: accepted}`;
//! its settle comes later as the session's notification `notifications/settle`,
//! params `{type, re, status, data}`. Every read is bounded.

use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// The server notification that carries a tool call's settle (#795).
pub const SETTLE: &str = "notifications/settle";
/// The bound on one read: no reply within it is a failure naming stderr.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// One `fantastic mcp` process and the session spoken to it.
pub struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    out: tokio::io::Lines<BufReader<ChildStdout>>,
    next_id: u64,
    /// Settles read before they were asked for: a call that settles at once may have
    /// its settle written before its ack.
    early: Vec<Value>,
    stderr: Arc<Mutex<String>>,
    drain: Option<tokio::task::JoinHandle<()>>,
}

impl Client {
    /// Spawn `<binary> mcp <argv…>` in `cwd`, with `home` as its `FANTASTIC_HOME`.
    ///
    /// # Errors
    /// When the binary cannot be spawned.
    pub fn spawn(binary: &Path, argv: &[String], cwd: &Path, home: &Path) -> crate::Result<Self> {
        let mut cmd = Command::new(binary);
        cmd.arg("mcp")
            .args(argv)
            .current_dir(cwd)
            .env("FANTASTIC_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        let out = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
        let mut err = BufReader::new(child.stderr.take().ok_or("no stderr")?).lines();
        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&stderr);
        let drain = tokio::spawn(async move {
            while let Ok(Some(line)) = err.next_line().await {
                let mut s = sink.lock().expect("stderr lock");
                s.push_str(&line);
                s.push('\n');
            }
        });
        Ok(Self {
            child,
            stdin,
            out,
            next_id: 0,
            early: Vec::new(),
            stderr,
            drain: Some(drain),
        })
    }

    /// Everything the process wrote to stderr so far.
    #[must_use]
    pub fn stderr(&self) -> String {
        self.stderr.lock().expect("stderr lock").clone()
    }

    async fn write(&mut self, msg: &Value) -> crate::Result<()> {
        let stdin = self.stdin.as_mut().ok_or("stdin is closed")?;
        stdin.write_all(format!("{msg}\n").as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn read(&mut self) -> crate::Result<Value> {
        match tokio::time::timeout(READ_TIMEOUT, self.out.next_line()).await {
            Ok(Ok(Some(line))) if !line.is_empty() => Ok(serde_json::from_str(&line)?),
            _ => {
                let e = self.stderr();
                let tail: String = e
                    .chars()
                    .rev()
                    .take(400)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                Err(format!(
                    "no reply within {}s; stderr: {tail}",
                    READ_TIMEOUT.as_secs()
                )
                .into())
            }
        }
    }

    /// One request and its reply (settle notifications met on the way are kept).
    ///
    /// # Errors
    /// No reply in time, or a line that is not JSON.
    pub async fn call(&mut self, method: &str, params: Option<Value>) -> crate::Result<Value> {
        self.next_id += 1;
        let rid = self.next_id;
        self.write(&json!({"jsonrpc": "2.0", "id": rid, "method": method, "params": params.unwrap_or_else(|| json!({}))}))
            .await?;
        loop {
            let msg = self.read().await?;
            if msg["method"] == SETTLE {
                self.early.push(msg);
                continue;
            }
            if msg["id"] == rid {
                return Ok(msg);
            }
            // a notification for another request is skipped
        }
    }

    /// The settle notification naming `re` (#795): its params `{type, re, status, data}`.
    ///
    /// # Errors
    /// No settle in time.
    pub async fn settle(&mut self, re: i64) -> crate::Result<Value> {
        if let Some(i) = self.early.iter().position(|m| m["params"]["re"] == re) {
            return Ok(self.early.remove(i)["params"].clone());
        }
        loop {
            let msg = self.read().await?;
            if msg["method"] == SETTLE {
                if msg["params"]["re"] == re {
                    return Ok(msg["params"].clone());
                }
                self.early.push(msg);
            }
        }
    }

    /// A notification (no reply).
    ///
    /// # Errors
    /// A closed stdin.
    pub async fn notify(&mut self, method: &str, params: Option<Value>) -> crate::Result<()> {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params.unwrap_or_else(|| json!({}))})).await
    }

    /// Whether the server ends the session: its output ends, every message before the end
    /// read and dropped.
    pub async fn ended(&mut self, bound: Duration) -> bool {
        let end = async { while matches!(self.out.next_line().await, Ok(Some(_))) {} };
        tokio::time::timeout(bound, end).await.is_ok()
    }

    /// Whether the process still runs.
    pub fn runs(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Close stdin (EOF is how a client leaves), wait for the exit: its code, `-9`
    /// when it had to be killed, a signal as the negative signal number.
    pub async fn close(&mut self, bound: Duration) -> i32 {
        drop(self.stdin.take());
        let code = match tokio::time::timeout(bound, self.child.wait()).await {
            Ok(Ok(st)) => exit_code(st),
            Ok(Err(_)) => -1,
            Err(_) => {
                let _ = self.child.kill().await;
                return -9;
            }
        };
        // everything it wrote to stderr, read: the pipe outlives the process by a moment
        if let Some(d) = self.drain.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), d).await;
        }
        code
    }
}

/// A process's exit code, a signal as its negative number.
#[must_use]
pub fn exit_code(st: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(c) = st.code() {
            return c;
        }
        -st.signal().unwrap_or(1)
    }
    #[cfg(not(unix))]
    {
        st.code().unwrap_or(-1)
    }
}
