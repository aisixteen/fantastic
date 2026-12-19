//! What the kiosk probe (E91 `system_views`) uses: an `emit`
//! frame on the host's `/user/ws`, and the facts read
//! from a system agent's own source (its handler module, its `VERBS`, its view).

use futures_util::{SinkExt, StreamExt};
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
    req.headers_mut()
        .insert("Origin", format!("http://127.0.0.1:{port}").parse()?);
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(30),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| "emit: no upgrade in 30 s")??;
    ws.send(Message::Text(
        json!({"type": "emit", "target": target, "payload": {"type": "state", "state": state}})
            .to_string(),
    ))
    .await?;
    // an `emit` is fire-and-forget (no ack): the close handshake is the event. The host reads
    // its frames in order, so its answer to the close says the emit before it was taken
    // (the guard bounds a host that never answers)
    let _ = ws.close(None).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while ws.next().await.is_some() {}
    })
    .await;
    Ok(())
}

/// `(handler module, VERBS)` from `<agents_src>/<agent>.rs`: the same list `ensure`
/// grants and the view's `calls`.
///
/// # Errors
/// The source cannot be read or has no such constants.
pub fn rust_facts(agents_src: &Path, agent: &str) -> crate::Result<(String, Vec<String>)> {
    let text = std::fs::read_to_string(agents_src.join(format!("{agent}.rs")))?;
    let module = regex::Regex::new(r#"HANDLER_MODULE: &str = "([^"]+)""#)?
        .captures(&text)
        .ok_or(format!("{agent}: no HANDLER_MODULE"))?[1]
        .to_string();
    let body = regex::Regex::new(r"(?s)VERBS: \[&str; \d+\] = \[(.*?)\];")?
        .captures(&text)
        .ok_or(format!("{agent}: no VERBS"))?[1]
        .to_string();
    let verbs = regex::Regex::new(r#""(\w+)""#)?
        .captures_iter(&body)
        .map(|m| m[1].to_string())
        .collect();
    Ok((module, verbs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facts_are_read_from_the_source() {
        let d = crate::oslayer::mkdtemp("e2e-unit-kiosk-").unwrap();
        std::fs::write(d.join("x.rs"), "pub const HANDLER_MODULE: &str = \"x.tools\";\npub const VERBS: [&str; 2] = [\n \"a\", \"b_c\",\n];\n").unwrap();
        assert_eq!(
            rust_facts(&d, "x").unwrap(),
            (
                "x.tools".to_string(),
                vec!["a".to_string(), "b_c".to_string()]
            )
        );
        assert!(rust_facts(&d, "y").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
