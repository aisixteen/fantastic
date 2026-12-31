//! `fantastic send '<item json>'` — ONE call into the kernel running in this
//! directory, from a shell (owner, 2026-10-01: credentials decision 2).
//!
//! - ATTACH-ONLY: it speaks MCP once over the running kernel's MCP channel
//!   (the user-only socket named by the state folder, `local`), as the `mcp` leg; no
//!   live kernel → it fails loud and starts nothing. `--statedir DIR` names the
//!   kernel's state folder, else it is `<current dir>/.fantastic`.
//! - `$env:NAME`: a string value that is exactly `$env:NAME`, anywhere in the
//!   payload, is replaced by THIS shell's `NAME` — the only place one is ever
//!   resolved (the kernel never reads its own env for it). A missing variable, or one
//!   named inside a text of JSON, fails before anything is sent.
//! - EVERYTHING ASYNC (#795, owner Q4): it prints the ACK of handing the item to the
//!   leg — `{pid, status: accepted}`, exit code 0 — or, exit code 1, why it was not
//!   taken (no kernel, an item of the wrong shape). ACCEPTED IS NOT DONE: what the
//!   target answered, a refusal too, comes after the ACK as `notifications/settle`,
//!   which this command does not read. A client that needs it keeps an MCP session open
//!   (`fantastic mcp`).

use std::io::Write as _;

use fantastic_kernel::typing::object_from_text;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use std::path::{Path, PathBuf};

use crate::local::MCP;

const PREFIX: &str = "$env:";

/// The name this command connects under: always to the everyday leg, whatever a setup put up.
pub(crate) const CLIENT: &str = "fantastic send";

/// Entry point, called from `main` before any runtime exists.
pub fn main(argv: &[String]) -> ! {
    let (statedir, raw) = match argv {
        [raw] => (None, raw),
        [flag, dir, raw] if flag == "--statedir" && !dir.is_empty() => {
            (Some(PathBuf::from(dir)), raw)
        }
        _ => {
            eprintln!("fantastic send: `[--statedir DIR] <item>` — an item: '{{\"target\":…,\"payload\":{{\"type\":…}}}}' (got {} arguments)", argv.len());
            std::process::exit(2);
        }
    };
    let item = match prepare(raw, |n| std::env::var(n).ok()) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("fantastic send: {e}");
            std::process::exit(2);
        }
    };
    let state = match fantastic_kernel::bootstrap::state_dir_for(statedir.as_deref(), None) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("fantastic send: no working directory: {e}");
            std::process::exit(2);
        }
    };
    match fantastic_kernel::lock::held(&state) {
        Ok(Some(pid)) if pid != std::process::id() => {}
        Ok(_) => {
            eprintln!("fantastic send: no kernel runs on this state folder — start `fantastic` or `fantastic mcp` for it first");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("fantastic send: {e}");
            std::process::exit(1);
        }
    }
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("fantastic send: no runtime: {e}");
            std::process::exit(1);
        }
    };
    let code = match rt.block_on(call(item, &state.join("cli"))) {
        Ok(ack) => {
            let _ = writeln!(
                std::io::stdout(),
                "{}",
                serde_json::to_string_pretty(&ack).unwrap_or_else(|_| ack.to_string())
            );
            i32::from(ack.get("status").and_then(Value::as_str) != Some("accepted"))
        }
        Err(e) => {
            eprintln!("fantastic send: {e}");
            1
        }
    };
    std::process::exit(code);
}

/// Parse the item and resolve every `$env:NAME` in its payload through `env`.
pub fn prepare(raw: &str, env: impl Fn(&str) -> Option<String>) -> Result<Value, String> {
    let mut item: Value = serde_json::from_str(raw)
        .map_err(|e| crate::text("send.no_json", &[("why", &e.to_string())]))?;
    // the item or its payload written as JSON text is what that text holds
    object_from_text(&mut item);
    if let Some(payload) = item.get_mut("payload") {
        object_from_text(payload);
    }
    let obj = item
        .as_object_mut()
        .ok_or_else(|| crate::text("send.no_object", &[]))?;
    if obj
        .get("target")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(crate::text("send.no_target", &[]));
    }
    let payload = obj
        .get_mut("payload")
        .filter(|p| p.is_object())
        .ok_or_else(|| crate::text("send.no_payload", &[]))?;
    resolve(payload, &env)?;
    Ok(item)
}

fn resolve(v: &mut Value, env: &impl Fn(&str) -> Option<String>) -> Result<(), String> {
    match v {
        Value::String(s) => {
            if let Some(name) = s.strip_prefix(PREFIX) {
                if name.is_empty() {
                    return Err(crate::text("send.no_name", &[("prefix", PREFIX)]));
                }
                let val = env(name).ok_or_else(|| crate::text("send.unset", &[("name", name)]))?;
                *v = Value::String(val);
            } else if names_a_variable(s) {
                return Err(crate::text("send.in_text", &[("prefix", PREFIX)]));
            }
        }
        Value::Object(m) => {
            for x in m.values_mut() {
                resolve(x, env)?;
            }
        }
        Value::Array(a) => {
            for x in a.iter_mut() {
                resolve(x, env)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Whether `s` is the JSON text of an object or a list that names a variable: what takes it
/// reads it as that object, with the name in the place of the value.
fn names_a_variable(s: &str) -> bool {
    fn within(v: &Value) -> bool {
        match v {
            Value::String(s) => s.starts_with(PREFIX) || names_a_variable(s),
            Value::Object(m) => m.values().any(within),
            Value::Array(a) => a.iter().any(within),
            _ => false,
        }
    }
    s.contains(PREFIX)
        && serde_json::from_str::<Value>(s).is_ok_and(|v| !v.is_string() && within(&v))
}

/// One MCP session over the kernel's channel in `cli`: initialize, then the `send`
/// tool with the one item. Its ACK back (`{pid, status: accepted}`); the session
/// closes.
pub(crate) async fn call(item: Value, cli: &Path) -> Result<Value, String> {
    let mut s = Session::open(cli).await?;
    let ack = s.send(item).await?;
    s.close().await;
    Ok(ack)
}

/// One MCP client session on the kernel's channel.
struct Session {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<crate::local::Stream>>>,
    w: tokio::io::WriteHalf<crate::local::Stream>,
}

impl Session {
    async fn open(cli: &Path) -> Result<Self, String> {
        let sock = crate::local::connect(cli, MCP).await.map_err(|e| {
            crate::text(
                "send.no_channel",
                &[
                    (
                        "path",
                        &crate::local::address(cli, MCP).display().to_string(),
                    ),
                    ("why", &e.to_string()),
                ],
            )
        })?;
        let (r, w) = sock.into_split();
        let mut s = Self {
            lines: BufReader::new(r).lines(),
            w,
        };
        s.write(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                          "clientInfo": {"name": CLIENT, "version": env!("CARGO_PKG_VERSION")}}}))
            .await?;
        s.write(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await?;
        Ok(s)
    }

    async fn write(&mut self, m: &Value) -> Result<(), String> {
        let mut line = m.to_string();
        line.push('\n');
        self.w
            .write_all(line.as_bytes())
            .await
            .map_err(|e| format!("write: {e}"))?;
        self.w.flush().await.map_err(|e| format!("write: {e}"))
    }

    /// The `send` tool with one item: its ack.
    async fn send(&mut self, item: Value) -> Result<Value, String> {
        self.write(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
               "params": {"name": "send", "arguments": {"items": [item]}}}))
            .await?;
        while let Some(line) = self
            .lines
            .next_line()
            .await
            .map_err(|e| format!("read: {e}"))?
        {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("id") != Some(&json!(2)) {
                continue;
            }
            if let Some(e) = msg.get("error") {
                return Err(crate::text("send.refused", &[("why", &e.to_string())]));
            }
            let text = msg
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .unwrap_or("");
            return match serde_json::from_str::<Value>(text) {
                Ok(ack @ Value::Object(_)) => Ok(ack),
                // a shape error on the item, or the leg's refusal: the tool's message, said as it is
                _ => Err(text.to_string()),
            };
        }
        Err(crate::text("send.closed", &[]))
    }

    async fn close(mut self) {
        let _ = self.w.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(n: &str) -> Option<String> {
        (n == "KEY").then(|| "sk-123".to_string())
    }

    #[test]
    fn an_env_value_is_resolved() {
        let item = prepare(
            r#"{"target":"credentials","payload":{"type":"set","ref":"r","fields":{"api_key":"$env:KEY"},"a":["$env:KEY"]}}"#,
            env,
        )
        .unwrap();
        assert_eq!(item["payload"]["fields"]["api_key"], "sk-123");
        assert_eq!(item["payload"]["a"][0], "sk-123");
    }

    /// The item, or its payload, written as JSON text (a client that wrote its JSON
    /// twice) is what the text holds; a text that holds no object is refused.
    #[test]
    fn an_item_written_as_text_is_the_item() {
        let payload = json!({"type": "set", "fields": {"api_key": "$env:KEY"}});
        let item = json!({"target": "t", "payload": payload});
        let want = prepare(&item.to_string(), env).unwrap();
        assert_eq!(want["payload"]["fields"]["api_key"], "sk-123");
        let inner = json!({"target": "t", "payload": payload.to_string()});
        for twice in [
            json!(item.to_string()),
            inner.clone(),
            json!(inner.to_string()),
        ] {
            assert_eq!(prepare(&twice.to_string(), env).unwrap(), want, "{twice}");
        }
        for bad in [
            "[object Object]",
            "\"[1]\"",
            r#"{"target":"t","payload":"list"}"#,
        ] {
            assert!(prepare(bad, env).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_missing_variable_fails_before_sending() {
        let e = prepare(
            r#"{"target":"t","payload":{"type":"v","k":"$env:NOPE"}}"#,
            env,
        )
        .unwrap_err();
        assert!(e.contains("$NOPE is not set"), "{e}");
    }

    /// A variable named inside a text of JSON is refused: what takes the text would read the
    /// object in it and keep the name as the value. Any other text goes as it is.
    #[test]
    fn a_variable_in_a_text_of_json_fails_before_sending() {
        let fields = json!({"api_key": "$env:KEY"}).to_string();
        let set = |k: &Value| json!({"target": "t", "payload": {"type": "set", "k": k}});
        for text in [
            fields.clone(),
            json!([fields]).to_string(),
            json!([1, {"a": ["$env:KEY"]}]).to_string(),
        ] {
            let e = prepare(&set(&json!(text)).to_string(), env).unwrap_err();
            assert!(e.contains("a text of JSON names a variable"), "{text}: {e}");
        }
        for text in [
            "{\"a\":\"x $env:KEY\"}",
            "see $env:KEY",
            "\"$env:KEY\"",
            "{\"a\":\"$env:KEY\"",
        ] {
            let item = prepare(&set(&json!(text)).to_string(), env).unwrap();
            assert_eq!(item["payload"]["k"], text);
        }
    }

    #[test]
    fn only_a_whole_value_is_resolved() {
        let item = prepare(
            r#"{"target":"t","payload":{"type":"v","k":"x $env:KEY"}}"#,
            env,
        )
        .unwrap();
        assert_eq!(item["payload"]["k"], "x $env:KEY");
    }

    /// A fake kernel channel in `cli`: it answers the `send` tool with its ack and
    /// pushes the settle after it.
    async fn fake_channel(cli: &Path) {
        let l = crate::local::bind(cli, MCP).unwrap();
        tokio::spawn(async move {
            let s = l.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let m: Value = serde_json::from_str(&line).unwrap();
                if m["method"] != "tools/call" {
                    continue;
                }
                let ack = json!({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [{"type": "text",
                    "text": json!({"pid": 7, "status": "accepted"}).to_string()}], "isError": false}});
                let note = json!({"jsonrpc": "2.0", "method": fantastic_web_mcp::SETTLE_METHOD,
                    "params": {"type": "settle", "re": 7, "status": "completed",
                               "data": {"outcomes": [{"pid": 8, "status": "completed", "result": {"ok": true}}]}}});
                for v in [ack, note] {
                    w.write_all(format!("{v}\n").as_bytes()).await.unwrap();
                }
            }
        });
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("fc-send-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("cli")
    }

    /// `fantastic send` prints the ACK alone (#795, Q4).
    #[tokio::test]
    async fn send_answers_only_the_ack() {
        let cli = scratch("ack");
        fake_channel(&cli).await;
        let ack = call(json!({"target": "t", "payload": {"type": "v"}}), &cli)
            .await
            .unwrap();
        assert_eq!(ack, json!({"pid": 7, "status": "accepted"}));
    }

    #[test]
    fn an_item_without_target_or_payload_is_refused() {
        assert!(prepare(r#"{"payload":{"type":"v"}}"#, env).is_err());
        assert!(prepare(r#"{"target":"t"}"#, env).is_err());
        assert!(prepare(r#"[1]"#, env).is_err());
    }

    /// What is wrong with an item is said, and which part of it.
    #[test]
    fn a_refused_item_says_what_is_wrong() {
        for (raw, why) in [
            ("{target: t}", "the item is not JSON: "),
            ("[1]", "the item must be one object {target, payload}"),
            (r#"{"payload":{"type":"v"}}"#, "the item has no `target`"),
            (
                r#"{"target":"","payload":{"type":"v"}}"#,
                "the item has no `target`",
            ),
            (r#"{"target":"t"}"#, "the item has no `payload` object"),
            (
                r#"{"target":"t","payload":[1]}"#,
                "the item has no `payload` object",
            ),
            (
                r#"{"target":"t","payload":{"k":["$env:"]}}"#,
                "`$env:` names no variable",
            ),
        ] {
            let e = prepare(raw, env).unwrap_err();
            assert!(e.starts_with(why), "{raw}: {e}");
        }
    }

    /// A kernel channel in `cli` that writes `lines` once the tool call came, then closes.
    fn channel_saying(cli: &Path, lines: Vec<String>) {
        let l = crate::local::bind(cli, MCP).unwrap();
        tokio::spawn(async move {
            let (r, mut w) = l.accept().await.unwrap().into_split();
            let mut got = BufReader::new(r).lines();
            while let Ok(Some(line)) = got.next_line().await {
                let m: Value = serde_json::from_str(&line).unwrap();
                if m["method"] == "tools/call" {
                    break;
                }
            }
            for line in lines {
                w.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            }
        });
    }

    /// `call` against a channel that says `lines`.
    async fn answer_to(tag: &str, lines: Vec<String>) -> Result<Value, String> {
        let cli = scratch(tag);
        channel_saying(&cli, lines);
        let item = json!({"target": "t", "payload": {"type": "v"}});
        let out = call(item, &cli).await;
        crate::local::close(&cli, MCP);
        out
    }

    fn tool_text(id: i64, text: &str) -> String {
        json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}]}})
            .to_string()
    }

    /// The ack is the answer to THIS call: a line that is no JSON, a notification and the
    /// answer to `initialize` are passed over.
    #[tokio::test]
    async fn only_the_answer_to_the_call_is_the_ack() {
        let ack = json!({"pid": 7, "status": "accepted"});
        let lines = vec![
            "not json".to_string(),
            tool_text(1, r#"{"pid":1}"#),
            json!({"jsonrpc": "2.0", "method": "notifications/settle"}).to_string(),
            tool_text(2, &ack.to_string()),
        ];
        assert_eq!(answer_to("own", lines).await, Ok(ack));
    }

    /// A call that was not taken is an error that says why.
    #[tokio::test]
    async fn a_call_that_is_not_taken_says_why() {
        let refused =
            json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32603, "message": "no leg"}});
        let e = answer_to("refused", vec![refused.to_string()]).await;
        let e = e.unwrap_err();
        assert!(
            e.starts_with("the kernel refused the call: ") && e.contains("no leg"),
            "{e}"
        );
        // the tool's own message is said as it is
        let said = "items.0: unknown field `x`";
        let e = answer_to("shape", vec![tool_text(2, said)]).await;
        assert_eq!(e, Err(said.to_string()));
        let e = answer_to("silent", vec![]).await;
        assert_eq!(
            e,
            Err("the kernel closed the channel without an answer".to_string())
        );
    }

    #[tokio::test]
    async fn a_kernel_with_no_channel_is_named() {
        let cli = scratch("none");
        let e = call(json!({"target": "t", "payload": {}}), &cli)
            .await
            .unwrap_err();
        let at = crate::local::address(&cli, MCP);
        let want = format!(
            "the kernel's MCP channel `{}` does not answer: ",
            at.display()
        );
        assert!(e.starts_with(&want), "{e}");
    }
}
