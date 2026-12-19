//! The kernel's sockets, for a check that talks to a fantastic from outside (a port map, a
//! QEMU forward): `http_get`, `ws_connect`, `forward_call`.
//!
//! Requests name the server's authority in `Host` and are dialled at a port map; no
//! `Origin` is sent unless asked (a browser page's is checked by the guard).

use super::Fail;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// The port a check dials by default (the home kernel's forward out of a guest).
pub const HOME_FORWARD: u16 = 18765;

/// A websocket dialled at a port map.
pub type Ws = WebSocketStream<TcpStream>;

/// What a call or a connect ends in.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// The forward or the kernel is not (yet) there: a wait retries it.
    Transport(String),
    /// The kernel answered an `error` frame: the run is over.
    Fail(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(s) | Self::Fail(s) => f.write_str(s),
        }
    }
}

impl From<CallError> for Fail {
    fn from(e: CallError) -> Self {
        Fail(e.to_string())
    }
}

fn transport<E: std::fmt::Display>(e: E) -> CallError {
    CallError::Transport(e.to_string())
}

/// The `Host` a request at `port` carries by default: a loopback bind's own authority.
#[must_use]
pub fn default_authority(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// GET through the forward, naming the server's authority in `Host` (the host guard).
///
/// `connect` is the TCP port dialled on loopback (the forward, or a container's port map);
/// `authority` is the `Host` value (default `127.0.0.1:<port>`).
///
/// # Errors
/// A refused, half-closed or silent connection, or an answer that is not HTTP.
pub async fn http_get(
    port: u16,
    path: &str,
    connect: u16,
    authority: Option<&str>,
) -> Result<(u16, String), String> {
    let host = authority.map_or_else(|| default_authority(port), str::to_string);
    let go = async {
        let mut s = TcpStream::connect(("127.0.0.1", connect))
            .await
            .map_err(|e| e.to_string())?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.map_err(|e| e.to_string())?;
        let r = crate::http::parse(&raw).map_err(|e| e.to_string())?;
        Ok((r.status, String::from_utf8_lossy(&r.body).into_owned()))
    };
    tokio::time::timeout(Duration::from_secs(5), go)
        .await
        .map_err(|_| format!("GET {path}: no answer in 5 s"))?
}

/// `get` answers 200 with `marker` in the body. A refused or half-closed connection is not
/// yet served (the server is still coming up).
pub async fn page_served(
    port: u16,
    path: &str,
    marker: &str,
    connect: u16,
    authority: Option<&str>,
) -> bool {
    matches!(http_get(port, path, connect, authority).await, Ok((200, body)) if body.contains(marker))
}

/// A websocket to the server's kernel: the TCP connection goes to `connect`, the URI (and so
/// `Host`) names `authority`. No `Origin` is sent unless `origin` is given: a browser page's
/// websocket sends its own (the guard checks it).
///
/// # Errors
/// A refused connection or upgrade, or none in 10 s.
pub async fn ws_connect(
    port: u16,
    path: &str,
    connect: u16,
    authority: Option<&str>,
    origin: Option<&str>,
) -> Result<Ws, CallError> {
    let host = authority.map_or_else(|| default_authority(port), str::to_string);
    let mut req = format!("ws://{host}{path}")
        .into_client_request()
        .map_err(transport)?;
    if let Some(o) = origin {
        req.headers_mut()
            .insert("Origin", o.parse().map_err(transport)?);
    }
    let go = async {
        let tcp = TcpStream::connect(("127.0.0.1", connect))
            .await
            .map_err(transport)?;
        let (ws, _) = tokio_tungstenite::client_async(req, tcp)
            .await
            .map_err(transport)?;
        Ok(ws)
    };
    tokio::time::timeout(Duration::from_secs(10), go)
        .await
        .map_err(|_| CallError::Transport(format!("ws :{connect}{path}: no upgrade in 10 s")))?
}

/// The answer to call `id` in one frame: `Ok(Some(data))` when this frame answers it (the
/// `settle` after the ack, or a refusal at launch), `Ok(None)` for any other frame. An
/// `error` frame for the call is a failure, never a value.
///
/// # Errors
/// An `error` frame for the call.
pub fn reply_data(frame: &Value, id: &Value) -> Result<Option<Value>, CallError> {
    if frame["type"] == "error" && &frame["id"] == id {
        return Err(CallError::Fail(format!("the call {id} failed: {frame}")));
    }
    Ok(crate::ws::call_answer(frame, id))
}

/// A call to agent `target` the way a page makes one: through `user`'s `forward`.
///
/// # Errors
/// A transport failure (retry it) or an `error` frame (a failure).
pub async fn forward_call(
    port: u16,
    target: &str,
    payload: Value,
    timeout: f64,
    connect: u16,
    authority: Option<&str>,
    origin: Option<&str>,
) -> Result<Value, CallError> {
    let frame = user_frame(target, payload);
    let id = frame["id"].clone();
    let mut ws = ws_connect(port, "/user/ws", connect, authority, origin).await?;
    ws.send(Message::Text(frame.to_string()))
        .await
        .map_err(transport)?;
    let end = Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        let left = end
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(100));
        let m = tokio::time::timeout(left, ws.next())
            .await
            .map_err(|_| CallError::Transport(format!("no answer to {id} in {timeout} s")))?
            .ok_or_else(|| CallError::Transport("the socket closed".into()))?
            .map_err(transport)?;
        let Message::Text(t) = m else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&t) else {
            continue;
        };
        if let Some(data) = reply_data(&v, &id)? {
            let _ = ws.close(None).await;
            // a `null` settle is no answer: a wait retries it
            if data.is_null() {
                return Err(CallError::Transport(format!("the call {id} settled null")));
            }
            return Ok(data);
        }
    }
}

/// The call frame for `target` through `user`'s `forward` (a call to `user` goes as it is).
fn user_frame(target: &str, payload: Value) -> Value {
    let body = if target == "user" {
        payload
    } else {
        json!({"type": "forward", "target": target, "payload": payload})
    };
    json!({"type": "call", "target": "user", "payload": body, "id": crate::ws::token("host-call")})
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn reply_data_is_the_settle_or_a_launch_refusal() {
        let id = json!("a");
        assert_eq!(reply_data(&json!({"type": "event", "payload": {"type": "settle", "re": "a", "data": {"x": 1}}}), &id).unwrap(), Some(json!({"x": 1})));
        assert_eq!(
            reply_data(
                &json!({"type": "reply", "id": "a", "data": {"status": "accepted", "pid": 1}}),
                &id
            )
            .unwrap(),
            None
        );
        assert_eq!(
            reply_data(
                &json!({"type": "reply", "id": "a", "data": {"error": "no"}}),
                &id
            )
            .unwrap(),
            Some(json!({"error": "no"}))
        );
    }

    #[test]
    fn other_frames_are_not_the_reply() {
        let id = json!("a");
        for f in [
            json!({"type": "reply", "id": "b", "data": {"error": "x"}}),
            json!({"type": "event", "id": "a"}),
            json!({"type": "reply"}),
            json!([]),
            Value::Null,
        ] {
            assert_eq!(reply_data(&f, &id).unwrap(), None, "{f}");
        }
    }

    #[test]
    fn an_error_frame_for_the_call_fails() {
        let e = reply_data(
            &json!({"type": "error", "id": "a", "data": "no"}),
            &json!("a"),
        )
        .unwrap_err();
        assert!(matches!(e, CallError::Fail(_)));
    }

    /// A one-shot server: answers the first request with `reply`, handing back the request.
    async fn serve_once(reply: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s.read(&mut buf).await.unwrap();
            let _ = s.write_all(reply.as_bytes()).await;
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        (port, h)
    }

    #[tokio::test]
    async fn the_page_check_dials_the_port_map_with_the_browser_authority() {
        let (port, seen) =
            serve_once("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\ntitle")
                .await;
        assert!(page_served(9999, "/p", "title", port, Some("localhost:9999")).await);
        let req = seen.await.unwrap();
        assert!(req.starts_with("GET /p HTTP/1.1\r\n"), "{req}");
        assert!(req.contains("Host: localhost:9999\r\n"), "{req}");
        assert_eq!(req.matches("Host:").count(), 1, "{req}");
    }

    #[tokio::test]
    async fn a_protocol_error_is_not_yet_served() {
        let (port, _) = serve_once("").await;
        assert!(
            !page_served(1, "/", "x", port, None).await,
            "a half-closed connection"
        );
        assert!(
            !page_served(1, "/", "x", 1, None).await,
            "a refused connection"
        );
        let (port, _) = serve_once(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx",
        )
        .await;
        assert!(!page_served(1, "/", "x", port, None).await, "a non-200");
        let (port, _) =
            serve_once("HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\ny").await;
        assert!(
            !page_served(1, "/", "x", port, None).await,
            "the marker is not there"
        );
    }

    #[tokio::test]
    #[allow(clippy::result_large_err)]
    async fn a_call_goes_through_forward_and_waits_for_its_settle() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                s,
                |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                    assert_eq!(req.headers()["host"], "localhost:4444");
                    assert_eq!(req.headers()["origin"], "http://localhost:4444");
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let Some(Ok(Message::Text(t))) = ws.next().await else {
                panic!("no frame")
            };
            let f: Value = serde_json::from_str(&t).unwrap();
            assert_eq!(
                f["payload"],
                json!({"type": "forward", "target": "home", "payload": {"type": "list"}})
            );
            let id = f["id"].clone();
            ws.send(Message::Text(
                json!({"type": "reply", "id": id, "data": {"status": "accepted", "pid": 9}})
                    .to_string(),
            ))
            .await
            .unwrap();
            ws.send(Message::Text(json!({"type": "event", "payload": {"type": "settle", "re": id, "data": {"rows": []}}}).to_string())).await.unwrap();
        });
        let got = forward_call(
            4444,
            "home",
            json!({"type": "list"}),
            5.0,
            port,
            Some("localhost:4444"),
            Some("http://localhost:4444"),
        )
        .await
        .unwrap();
        assert_eq!(got, json!({"rows": []}));
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn a_null_settle_is_retried() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            let Some(Ok(Message::Text(t))) = ws.next().await else {
                return;
            };
            let id = serde_json::from_str::<Value>(&t).unwrap()["id"].clone();
            ws.send(Message::Text(
                json!({"type": "event", "payload": {"type": "settle", "re": id, "data": null}})
                    .to_string(),
            ))
            .await
            .unwrap();
        });
        let e = forward_call(1, "home", json!({}), 2.0, port, None, None)
            .await
            .unwrap_err();
        assert!(matches!(e, CallError::Transport(_)), "{e}");
    }

    #[tokio::test]
    async fn a_silent_server_is_a_transport_error() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let _ws = tokio_tungstenite::accept_async(s).await.unwrap();
            // NOT A WAIT: the test server holds the socket open (the subject: a peer that never answers)
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let e = forward_call(1, "home", json!({}), 0.3, port, None, None)
            .await
            .unwrap_err();
        assert!(matches!(e, CallError::Transport(_)), "{e}");
    }
}
