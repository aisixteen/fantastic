//! The leg tells its watchers when a socket opens and when it closes, so the side
//! that was dialed (a box a master reaches over a tunnel) knows its link without a
//! call: `socket_open {client_id}`, `peer_connected {guid}` once a hello made the peer
//! addressable, then `socket_closed {client_id, guid}`.

use super::*;
use futures_util::SinkExt;
use tokio_tungstenite::tungstenite::Message as TMessage;

/// The next event of `ty` on `rx`, within 5 s.
async fn next_of(rx: &mut fantastic_kernel::inbox::InboxReceiver, ty: &str) -> Value {
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        while let Some(item) = rx.try_recv() {
            if item.payload["type"] == json!(ty) {
                return item.into_payload();
            }
        }
        assert!(tokio::time::Instant::now() < end, "no `{ty}` in time");
        let _ = tokio::time::timeout(Duration::from_millis(100), rx.ready()).await;
    }
}

#[tokio::test]
async fn the_leg_emits_socket_open_and_socket_closed() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_socket_events";
    let leg = AgentId::from(format!("{web_id}_ws").as_str());
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let watcher = AgentId::from("leg_watcher");
    let mut rx = kernel.ensure_inbox(&watcher);
    fantastic_kernel::send::as_operator(kernel.watch(&leg, watcher.clone())).await;

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/{web_id}/ws"))
            .await
            .expect("ws connect");
    let open = next_of(&mut rx, "socket_open").await;
    let client = open["client_id"].as_str().expect("a client id").to_string();
    assert!(!client.is_empty(), "{open}");

    ws.send(TMessage::Text(
        json!({"type": "hello", "guid": "g-peer", "leg": "g_peer_leg"}).to_string(),
    ))
    .await
    .unwrap();
    // the peer is addressable now: the leg says so, with the guid the view re-reads the peers for
    let hello = next_of(&mut rx, "peer_connected").await;
    assert_eq!(hello["guid"], json!("g-peer"), "{hello}");
    ws.close(None).await.unwrap();
    let closed = next_of(&mut rx, "socket_closed").await;
    assert_eq!(closed["client_id"], json!(client), "{closed}");
    assert_eq!(closed["guid"], json!("g-peer"), "{closed}");
}

/// A dead connection is said to be closed when the server gives up on it, also while a
/// write to it is stuck: the far side stopped reading with a frame half sent (#1329).
#[tokio::test]
async fn a_stuck_write_does_not_hold_back_socket_closed() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_stuck_write";
    let leg = AgentId::from(format!("{web_id}_ws").as_str());
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let watcher = AgentId::from("leg_watcher");
    let mut rx = kernel.ensure_inbox(&watcher);
    fantastic_kernel::send::as_operator(kernel.watch(&leg, watcher.clone())).await;
    let sock = tokio::net::TcpSocket::new_v4().unwrap();
    sock.set_recv_buffer_size(4096).unwrap();
    let tcp = sock
        .connect(([127, 0, 0, 1], port).into())
        .await
        .expect("tcp connect");
    let (mut ws, _) = tokio_tungstenite::client_async(
        format!("ws://127.0.0.1:{port}/{web_id}/ws"),
        tokio_tungstenite::MaybeTlsStream::Plain(tcp),
    )
    .await
    .expect("ws connect");
    // answered: the connect-time watch of the host before it is in place
    let call = json!({"type": "call", "id": "c", "target": web_id, "payload": {"type": "reflect"}});
    ws.send(TMessage::Text(call.to_string())).await.unwrap();
    ws_answer(&mut ws, &json!("c")).await;

    // more than the socket's buffers hold, and nobody reads it
    let big = json!({"type": "blob", "pad": "x".repeat(16 * 1024 * 1024)});
    fantastic_kernel::send::as_operator(kernel.emit(&AgentId::from(web_id), big)).await;
    hold_clock();
    // the ping, then the tick that finds it unanswered
    pass_time(Duration::from_secs(21)).await;
    pass_time(Duration::from_secs(21)).await;
    next_held(&mut rx, "socket_closed").await;
    drop(ws);
}
