//! A slow line is no dead one (#1517): the keepalive looks at the bytes, not at the pong alone.

use crate::alive::Alive;
use crate::tests::{hold_clock, next_held, pass_time, stage_web_with_ws};
use fantastic_kernel::AgentId;
use futures_util::{FutureExt, StreamExt};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn only_what_the_far_side_did_is_a_sign_of_life() {
    let (near, mut far) = tokio::io::duplex(8);
    let (mut near, signs) = Alive::new(near);
    let n = || signs.load(Ordering::Relaxed);
    near.write_all(b"12345678").await.unwrap();
    assert_eq!(n(), 0, "a write into free room says nothing");
    assert!(near.write_all(b"9").now_or_never().is_none());
    assert_eq!(n(), 0, "nor does one that finds none");
    far.read_exact(&mut [0; 4]).await.unwrap();
    near.write_all(b"9").await.unwrap();
    assert_eq!(n(), 1, "the far side made room");
    near.write_all(b"10").await.unwrap();
    assert_eq!(n(), 1);
    far.write_all(b"hi").await.unwrap();
    near.read_exact(&mut [0; 2]).await.unwrap();
    assert_eq!(n(), 2, "bytes came in");
}

/// One frame that takes over a minute to go out keeps its socket while the page takes it bit by
/// bit, though its ping stands behind it; a page that stops taking is given up.
#[tokio::test]
async fn a_page_that_slowly_takes_a_large_frame_is_kept_until_it_stops() {
    let tmp = TempDir::new().unwrap();
    let web_id = "web_slow";
    let (kernel, port) = stage_web_with_ws(&tmp, web_id).await;
    let host = AgentId::from(web_id);
    let watcher = AgentId::from("leg_watcher");
    let mut rx = kernel.ensure_inbox(&watcher);
    let leg = AgentId::from(format!("{web_id}_ws").as_str());
    fantastic_kernel::send::as_operator(kernel.watch(&leg, watcher.clone())).await;
    hold_clock();
    let tcp = tokio::net::TcpSocket::new_v4().unwrap();
    tcp.set_recv_buffer_size(16 * 1024).unwrap();
    let tcp = tcp
        .connect(([127, 0, 0, 1], port).into())
        .await
        .expect("connect");
    let (mut ws, _) =
        tokio_tungstenite::client_async(format!("ws://127.0.0.1:{port}/{web_id}/ws"), tcp)
            .await
            .expect("ws connect");
    next_held(&mut rx, "socket_open").await;
    pass_time(Duration::from_millis(2)).await;
    // the host's own events arrive once the socket watches it
    loop {
        fantastic_kernel::send::as_operator(kernel.emit(&host, json!({"type": "small"}))).await;
        if ws.next().now_or_never().is_some() {
            break;
        }
        tokio::task::yield_now().await;
    }
    // all of them taken: a frame over the queue's bound goes only on an empty queue
    for _ in 0..500 {
        let _ = ws.next().now_or_never();
        tokio::task::yield_now().await;
    }
    let body = "x".repeat(24 * 1024 * 1024);
    let large = json!({"type": "large", "body": body});
    fantastic_kernel::send::as_operator(kernel.emit(&host, large)).await;
    for _ in 0..5 {
        pass_time(Duration::from_secs(20)).await;
        let mut part = vec![0; 2 * 1024 * 1024];
        ws.get_mut().read_exact(&mut part).await.expect("bytes");
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    }
    while let Some(item) = rx.try_recv() {
        assert_ne!(item.payload["type"], "socket_closed", "a slow page was cut");
    }
    for _ in 0..3 {
        pass_time(Duration::from_secs(20)).await;
    }
    next_held(&mut rx, "socket_closed").await;
}
