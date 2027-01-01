//! WebSocket client transport — `tokio-tungstenite` against a remote
//! `fantastic-web` `/<peer_id>/ws` surface.
//!
//! Frames serialize as JSON text. The wire shape matches what
//! `fantastic-web`'s WS server expects (`{type:"call", target,
//! payload, id}` and `{type:"reply", id, data}` / `{type:"error", id,
//! error}`) so the same code path round-trips against any remote
//! kernel hosting a web agent.
//!
//! The connect helper does NOT spawn the read loop — the bridge
//! state owns that, since it routes the inbound frames: a `call` launches
//! the call (`Kernel::call`, its settle ships the reply), a `reply` settles
//! the pending forward it answers (#795).
//!
//! THE CLIENT ON THE WIRE. It offers
//! `permessage-deflate; client_max_window_bits` and deflates every message once
//! the server accepts; the socket runs over a
//! [`fantastic_io_bridge::ws_deflate::DeflateStream`] that makes the offer
//! and applies what the server's `101` settled. A send on a closed connection
//! fails with the text `ConnectionClosed` carries (`received 1001
//! (going away) peer going away; then sent 1001 (going away) peer going away`).

use super::{BridgeTransport, Frame, TransportError};
use async_trait::async_trait;
use fantastic_io_bridge::codec::{decode_binary_frame, encode_binary_frame};
use fantastic_io_bridge::ws_deflate::{DeflateStream, CLIENT_OFFER};
use fantastic_kernel::Blob;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::{Error as WsError, ProtocolError, UrlError};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::stream::Mode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// What a leg's bytes travel on: a TCP connection, or TLS over one (`wss://`).
pub(super) trait Line: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<S: AsyncRead + AsyncWrite + Unpin + Send + Sync> Line for S {}

/// The dialled socket, noting its arrivals.
pub(super) type Dialled = Heard<Box<dyn Line>>;

type WsStream = WebSocketStream<DeflateStream<Dialled>>;

/// THE SILENCE LIMIT of a dialled link: with no byte from the far side for this long,
/// the link counts as lost, as if the socket had dropped. The far side (`web_ws`) pings
/// every socket each 20 s whatever else it carries, so a living link is never this
/// quiet: two pings may be lost before the limit. A far side that vanished without a
/// close (its machine off, the network gone) sends nothing, and nothing else here
/// notices: a read on such a socket waits for good. A relay sends nothing by itself:
/// a relay leg pings it and hears its pongs ([`super::relay`]).
pub(super) const SILENCE_LIMIT: Duration = Duration::from_secs(45);

/// When the far side was last heard, in milliseconds since the link came up.
pub(super) struct LastHeard {
    up: tokio::time::Instant,
    ms: AtomicU64,
}

impl LastHeard {
    /// A link that comes up now.
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            up: tokio::time::Instant::now(),
            ms: AtomicU64::new(0),
        })
    }

    pub(super) fn now(&self) {
        let ms = u64::try_from(self.up.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.ms.store(ms, Ordering::Relaxed);
    }

    /// Returns once nothing was heard for `limit`.
    pub(super) async fn silent_for(&self, limit: Duration) {
        loop {
            let due = self.up + Duration::from_millis(self.ms.load(Ordering::Relaxed)) + limit;
            if tokio::time::Instant::now() >= due {
                return;
            }
            tokio::time::sleep_until(due).await;
        }
    }
}

/// The socket under the WebSocket, noting every arrival: the bytes of a ping, and of a
/// large message still on its way, count as much as a whole frame.
pub(super) struct Heard<S> {
    inner: S,
    last: Arc<LastHeard>,
}

impl<S> Heard<S> {
    /// When this socket's far side was last heard.
    pub(super) fn last(&self) -> Arc<LastHeard> {
        Arc::clone(&self.last)
    }
}

/// The TCP half of tokio-tungstenite's `connect_async`, the socket noting its arrivals:
/// the host, the port and the connect fail with the same errors. `wss://` is TLS, done
/// before anything of the request is sent.
#[allow(clippy::result_large_err)] // tungstenite's own error, as `connect_async` returns it
pub(super) async fn dial_heard(
    request: &tokio_tungstenite::tungstenite::handshake::client::Request,
    last: Arc<LastHeard>,
) -> Result<Dialled, WsError> {
    let domain = request
        .uri()
        .host()
        .ok_or(WsError::Url(UrlError::NoHostName))?
        .to_string();
    let port = request
        .uri()
        .port_u16()
        .or_else(|| match request.uri().scheme_str() {
            Some("wss") => Some(443),
            Some("ws") => Some(80),
            _ => None,
        })
        .ok_or(WsError::Url(UrlError::UnsupportedUrlScheme))?;
    let mode = tokio_tungstenite::tungstenite::client::uri_mode(request.uri())?;
    let tcp = TcpStream::connect(format!("{domain}:{port}"))
        .await
        .map_err(WsError::Io)?;
    let inner: Box<dyn Line> = match mode {
        Mode::Plain => Box::new(tcp),
        Mode::Tls => Box::new(
            fantastic_io_bridge::tls::connect(&domain, tcp)
                .await
                .map_err(WsError::Io)?,
        ),
    };
    Ok(Heard { inner, last })
}

impl<S: AsyncRead + Unpin> AsyncRead for Heard<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.last.now();
        }
        r
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Heard<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// The silence limit of a link to `url`: [`SILENCE_LIMIT`].
#[cfg(not(test))]
pub(super) fn silence_limit(_url: &str) -> Duration {
    SILENCE_LIMIT
}

/// Test seam: the links a test made short of patience, by the port they dial.
#[cfg(test)]
static IMPATIENT: std::sync::Mutex<Vec<(u16, Duration)>> = std::sync::Mutex::new(Vec::new());

/// Test seam: a link dialled to `port` counts as lost after `limit` of silence, so the
/// limit is met in milliseconds.
#[cfg(test)]
pub(crate) fn hear_within(port: u16, limit: Duration) {
    IMPATIENT
        .lock()
        .expect("IMPATIENT poisoned")
        .push((port, limit));
}

#[cfg(test)]
pub(super) fn silence_limit(url: &str) -> Duration {
    let dialled = |port: &u16| url.contains(&format!(":{port}/"));
    let known = IMPATIENT.lock().expect("IMPATIENT poisoned");
    known
        .iter()
        .rev()
        .find(|(port, _)| dialled(port))
        .map_or(SILENCE_LIMIT, |(_, limit)| *limit)
}

/// The `close_timeout`: how long `close()` waits for
/// the peer's close frame.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

/// The close text: `<code> (<explanation>)`, then the
/// reason when there is one.
fn close_text(code: u16, reason: &str) -> String {
    let explanation = match code {
        3000..=3999 => crate::REFUSALS.text("close_registered"),
        4000..=4999 => crate::REFUSALS.text("close_private"),
        1000..=1015 => match crate::REFUSALS.get(&format!("close_{code}")) {
            Some(t) => t,
            None => crate::REFUSALS.text("close_unknown"),
        },
        _ => crate::REFUSALS.text("close_unknown"),
    };
    if reason.is_empty() {
        format!("{code} ({explanation})")
    } else {
        format!("{code} ({explanation}) {reason}")
    }
}

/// The closing handshake as this connection saw it — what was received, what was
/// sent and which came first — and whether the socket has ended.
#[derive(Default)]
struct Closing {
    rcvd: Option<(u16, String)>,
    sent: Option<(u16, String)>,
    rcvd_then_sent: bool,
    /// The reader saw the socket's last frame (a close, an error, the end).
    ended: bool,
}

impl Closing {
    /// A close frame arrived; if none was sent, it is ECHOED (with the
    /// frame's own code and reason, as tungstenite does).
    fn received(&mut self, code: u16, reason: String) {
        if self.sent.is_none() {
            self.sent = Some((code, reason.clone()));
            self.rcvd_then_sent = true;
        }
        self.rcvd = Some((code, reason));
    }

    /// Closing or closed: a close frame was
    /// sent or received, or the socket is gone.
    fn is_closed(&self) -> bool {
        self.rcvd.is_some() || self.sent.is_some() || self.ended
    }

    /// The text of `ConnectionClosed` for what was received and sent.
    fn text(&self) -> String {
        let fmt = |c: &(u16, String)| close_text(c.0, &c.1);
        match (&self.rcvd, &self.sent) {
            (None, None) => crate::REFUSALS.text("close_none").to_string(),
            (None, Some(s)) => crate::REFUSALS.render("close_sent_only", &[("s", &fmt(s))]),
            (Some(r), None) => crate::REFUSALS.render("close_rcvd_only", &[("r", &fmt(r))]),
            (Some(r), Some(s)) if self.rcvd_then_sent => {
                crate::REFUSALS.render("close_rcvd_sent", &[("r", &fmt(r)), ("s", &fmt(s))])
            }
            (Some(r), Some(s)) => {
                crate::REFUSALS.render("close_sent_rcvd", &[("r", &fmt(r)), ("s", &fmt(s))])
            }
        }
    }
}

/// tokio-tungstenite's `connect_async`, over a [`DeflateStream`] and with
/// the offer on the request: the URL, the host, the TCP connect and the
/// handshake fail with the same error texts.
async fn connect_offering_deflate(url: &str, last: Arc<LastHeard>) -> Result<WsStream, String> {
    let text = |e: WsError| e.to_string();
    let mut request = url.into_client_request().map_err(text)?;
    request.headers_mut().insert(
        "Sec-WebSocket-Extensions",
        HeaderValue::from_static(CLIENT_OFFER),
    );
    let socket = dial_heard(&request, last).await.map_err(text)?;
    let (stream, _resp) = tokio_tungstenite::client_async_with_config(
        request,
        DeflateStream::client(socket),
        Some(super::ws_config()),
    )
    .await
    .map_err(text)?;
    Ok(stream)
}

/// The warning `ws_bridge: skipping malformed frame: <e>`. No logging handler is
/// configured, so the BARE message lands on stderr. The `<e>`
/// tail is the codec's own text.
fn skip_malformed(err: &str) {
    fantastic_kernel::elog!("ws_bridge: skipping malformed frame: {err}");
}

/// The warning `ws_bridge: skipping non-object frame` — a frame that decoded, but not to a dict.
fn skip_non_object() {
    fantastic_kernel::elog!("ws_bridge: skipping non-object frame");
}

/// WebSocket client transport.
///
/// On construction we split the socket and spawn a reader task that
/// pushes inbound text frames onto an mpsc queue. `recv_frame`
/// reads from that queue; `send_frame` writes directly to the
/// sink (guarded by a Mutex so concurrent sends serialize cleanly).
pub struct WsTransport {
    sink: Mutex<futures_util::stream::SplitSink<WsStream, Message>>,
    rx: Mutex<mpsc::Receiver<Result<Frame, TransportError>>>,
    reader_task: Mutex<Option<JoinHandle<()>>>,
    closing: Arc<std::sync::Mutex<Closing>>,
}

impl WsTransport {
    /// Connect to `url` (e.g. `ws://host:port/peer_id/ws`) with a
    /// default 5s timeout and return a transport wrapping the live
    /// socket. Spawns the reader task as a side-effect.
    pub async fn connect(url: &str) -> Result<Arc<Self>, TransportError> {
        Self::connect_with_timeout(url, std::time::Duration::from_secs(5)).await
    }

    /// Connect with an explicit timeout. Used by tests + callers who
    /// want a tighter bound than the 5s default.
    pub async fn connect_with_timeout(
        url: &str,
        timeout: std::time::Duration,
    ) -> Result<Arc<Self>, TransportError> {
        let heard = LastHeard::new();
        let silence = silence_limit(url);
        let connect_fut = connect_offering_deflate(url, Arc::clone(&heard));
        let stream = match tokio::time::timeout(timeout, connect_fut).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                return Err(TransportError::Other(
                    crate::REFUSALS.render("ws_connect", &[("url", url), ("e", &e.to_string())]),
                ))
            }
            Err(_) => {
                return Err(TransportError::Other(crate::REFUSALS.render(
                    "ws_connect_timeout",
                    &[("url", url), ("timeout", &format!("{timeout:?}"))],
                )))
            }
        };
        let (sink, mut source) = stream.split();
        let (tx, rx) = mpsc::channel::<Result<Frame, TransportError>>(64);
        let closing: Arc<std::sync::Mutex<Closing>> = Arc::default();
        let seen = Arc::clone(&closing);
        let reader = tokio::spawn(async move {
            loop {
                let msg = tokio::select! {
                    // what has arrived is read first: a reader that was held up is
                    // not a silent far side
                    biased;
                    msg = source.next() => msg,
                    // the far side went silent: the link is lost, as on a drop
                    () = heard.silent_for(silence) => break,
                };
                let Some(msg) = msg else { break };
                let frame_result = match msg {
                    // Text WS message → a plain JSON envelope. A frame that does
                    // not decode, or decodes to a non-object, is SKIPPED with
                    // the warning line and the reader keeps going — the peer
                    // is remote, so bad bytes are an input, not a bug. Raising
                    // here killed the engine read loop while `closed` stayed
                    // false, leaving a bridge that reflects `connected:true` and
                    // answers every forward with a timeout that never names the
                    // dead reader.
                    // STRICT: `decode_frame` → `io_bridge.loads`.
                    Ok(Message::Text(t)) => match fantastic_io_bridge::codec::loads(&t) {
                        Ok(v) if v.is_object() => Ok(Frame::Text(v)),
                        Ok(_) => {
                            skip_non_object();
                            continue;
                        }
                        Err(e) => {
                            skip_malformed(
                                &crate::REFUSALS.render("bad_text_frame", &[("e", &e.to_string())]),
                            );
                            continue;
                        }
                    },
                    // Binary WS message → the `[4B len|header|body]` codec frame
                    // (a read_stream/write_stream chunk — raw bytes, no base64).
                    // A frame that named no slot places no body — the
                    // decode returns the plain envelope.
                    Ok(Message::Binary(b)) => match decode_binary_frame(&b) {
                        Ok(f) if f.head.is_object() => Ok(match f.path {
                            Some(path) => Frame::Binary(f.head, Blob::new(path, f.body)),
                            None => Frame::Text(f.head),
                        }),
                        Ok(_) => {
                            skip_non_object();
                            continue;
                        }
                        Err(e) => {
                            skip_malformed(&e);
                            continue;
                        }
                    },
                    Ok(Message::Close(frame)) => {
                        // An empty close frame parses as 1005 with no reason.
                        let (code, reason) = frame.map_or((1005, String::new()), |f| {
                            (u16::from(f.code), f.reason.into_owned())
                        });
                        seen.lock()
                            .expect("closing poisoned")
                            .received(code, reason);
                        let _ = tx
                            .send(Err(TransportError::ConnectionClosed(
                                crate::REFUSALS.text("peer_close").into(),
                            )))
                            .await;
                        // KEEP READING until the socket ends: tungstenite sends
                        // the queued echo of a close on its next read (an
                        // immediate echo is not made), and the peer then drops the socket.
                        while let Some(Ok(_)) = source.next().await {}
                        break;
                    }
                    Ok(_) => continue, // ping/pong/etc handled by tungstenite
                    Err(e) => Err(TransportError::ConnectionClosed(
                        crate::REFUSALS.render("ws_read", &[("e", &e.to_string())]),
                    )),
                };
                let is_err = matches!(&frame_result, Err(TransportError::ConnectionClosed(_)));
                if tx.send(frame_result).await.is_err() {
                    break;
                }
                if is_err {
                    break;
                }
            }
            seen.lock().expect("closing poisoned").ended = true;
        });
        Ok(Arc::new(Self {
            sink: Mutex::new(sink),
            rx: Mutex::new(rx),
            reader_task: Mutex::new(Some(reader)),
            closing,
        }))
    }

    /// A failed send: on a closed (or broken)
    /// connection, `ConnectionClosed`'s text — what was received and sent in
    /// the closing handshake; anything else, the library's own text.
    fn send_error(&self, e: &WsError) -> TransportError {
        let closed = matches!(
            e,
            WsError::ConnectionClosed
                | WsError::AlreadyClosed
                | WsError::Io(_)
                | WsError::Protocol(
                    ProtocolError::SendAfterClosing | ProtocolError::ResetWithoutClosingHandshake
                )
        );
        let text = if closed {
            self.closing.lock().expect("closing poisoned").text()
        } else {
            e.to_string()
        };
        TransportError::ConnectionClosed(text)
    }
}

#[async_trait]
impl BridgeTransport for WsTransport {
    async fn send_frame(&self, frame: Value) -> Result<(), TransportError> {
        // The text half of `encode_frame`.
        let text = fantastic_io_bridge::codec::encode_frame(&frame);
        let mut sink = self.sink.lock().await;
        sink.send(Message::Text(text))
            .await
            // `ConnectionClosed` with the library's text, no prefix.
            .map_err(|e| self.send_error(&e))
    }

    async fn send_binary(&self, header: Value, body: Blob) -> Result<(), TransportError> {
        let wire = encode_binary_frame(&header, &body.path, &body.bytes);
        let mut sink = self.sink.lock().await;
        sink.send(Message::Binary(wire))
            .await
            .map_err(|e| self.send_error(&e))
    }

    /// The socket's own state, so a leg whose
    /// remote dropped reflects `connected:false` and `boot` dials again.
    fn closed(&self) -> bool {
        self.closing.lock().expect("closing poisoned").is_closed()
    }

    /// The peer closed first, with 1008: `web_ws` keeps one connection per kernel.
    fn retired(&self) -> bool {
        let c = self.closing.lock().expect("closing poisoned");
        c.rcvd_then_sent && c.rcvd.as_ref().is_some_and(|(code, _)| *code == 1008)
    }

    async fn recv_frame(&self) -> Result<Frame, TransportError> {
        let mut rx = self.rx.lock().await;
        match rx.recv().await {
            Some(r) => r,
            None => Err(TransportError::ConnectionClosed(
                crate::REFUSALS.text("ws_reader_ended").into(),
            )),
        }
    }

    async fn close(&self) {
        // Tear down sink first so any in-flight send fails fast. The close
        // is sent with 1000 and no reason — unless the peer's close
        // already arrived, which it has echoed.
        {
            let mut sink = self.sink.lock().await;
            let first = {
                let mut c = self.closing.lock().expect("closing poisoned");
                let first = c.sent.is_none();
                if first {
                    c.sent = Some((1000, String::new()));
                }
                first
            };
            if first {
                let _ = sink
                    .send(Message::Close(Some(CloseFrame {
                        code: CloseCode::Normal,
                        reason: "".into(),
                    })))
                    .await;
            }
            let _ = sink.close().await;
        }
        // `close()` WAITS for the peer's close frame (the
        // `close_timeout`, 10 s) before it lets the connection go — so a send
        // after it reports `sent 1000 (OK); then received 1000 (OK)`.
        if let Some(handle) = self.reader_task.lock().await.take() {
            let abort = handle.abort_handle();
            if tokio::time::timeout(CLOSE_TIMEOUT, handle).await.is_err() {
                abort.abort();
            }
        }
    }
}
