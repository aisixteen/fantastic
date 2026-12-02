//! What the two kiosk probes (E91 `system_views`, E92 `lock_overlay`) share: an `emit`
//! frame on the host's `/user/ws`, a bare websocket upgrade's status, and the facts read
//! from a system agent's own source (its handler module, its `VERBS`, its view).

use futures_util::SinkExt;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

/// The agent's own state event, as the wire's `emit` makes it (what a page's watch sees).
///
/// # Errors
/// The socket refused.
pub async fn emit_state(port: u16, target: &str, state: &Value) -> crate::Result<()> {
    let mut req = format!("ws://127.0.0.1:{port}/user/ws").into_client_request()?;
    req.headers_mut().insert("Origin", format!("http://127.0.0.1:{port}").parse()?);
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(30), tokio_tungstenite::connect_async(req))
        .await
        .map_err(|_| "emit: no upgrade in 30 s")??;
    ws.send(Message::Text(json!({"type": "emit", "target": target, "payload": {"type": "state", "state": state}}).to_string())).await?;
    // NO EVENT: an `emit` is fire-and-forget (no ack); the beat lets it leave before the
    // close (a close first can drop it)
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = ws.close(None).await;
    Ok(())
}

/// The HTTP status a websocket upgrade to `/user/ws` with this `Origin` gets: 101 when it
/// is let in, the refusal's status otherwise (or the error's text).
pub async fn upgrade_status(port: u16, origin: &str) -> Value {
    let Ok(mut req) = format!("ws://127.0.0.1:{port}/user/ws").into_client_request() else { return json!("bad request") };
    let Ok(o) = origin.parse() else { return json!("bad origin") };
    req.headers_mut().insert("Origin", o);
    match tokio::time::timeout(Duration::from_secs(30), tokio_tungstenite::connect_async(req)).await {
        Ok(Ok(_)) => json!(101),
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(r))) => json!(r.status().as_u16()),
        Ok(Err(e)) => json!(format!("{e}")),
        Err(_) => json!("no upgrade in 30 s"),
    }
}

/// `(handler module, VERBS)` from `<agents_src>/<agent>.rs`: the same list `ensure`
/// grants and the view's `calls`.
///
/// # Errors
/// The source cannot be read or has no such constants.
pub fn rust_facts(agents_src: &Path, agent: &str) -> crate::Result<(String, Vec<String>)> {
    let text = std::fs::read_to_string(agents_src.join(format!("{agent}.rs")))?;
    let module = regex::Regex::new(r#"HANDLER_MODULE: &str = "([^"]+)""#)?.captures(&text).ok_or(format!("{agent}: no HANDLER_MODULE"))?[1].to_string();
    let body = regex::Regex::new(r"(?s)VERBS: \[&str; \d+\] = \[(.*?)\];")?.captures(&text).ok_or(format!("{agent}: no VERBS"))?[1].to_string();
    let verbs = regex::Regex::new(r#""(\w+)""#)?.captures_iter(&body).map(|m| m[1].to_string()).collect();
    Ok((module, verbs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facts_are_read_from_the_source() {
        let d = crate::oslayer::mkdtemp("e2e-unit-kiosk-").unwrap();
        std::fs::write(d.join("x.rs"), "pub const HANDLER_MODULE: &str = \"x.tools\";\npub const VERBS: [&str; 2] = [\n \"a\", \"b_c\",\n];\n").unwrap();
        assert_eq!(rust_facts(&d, "x").unwrap(), ("x.tools".to_string(), vec!["a".to_string(), "b_c".to_string()]));
        assert!(rust_facts(&d, "y").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
