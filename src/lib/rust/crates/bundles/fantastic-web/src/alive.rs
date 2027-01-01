//! Whether the far side of a socket still takes or sends bytes (#1517).
//!
//! A ping waits behind what was queued before it, and its pong behind the frame the page is
//! sending, so on a slow line a pong says nothing for as long as a large frame is under way.
//! What does say it is the byte stream itself: bytes that came in, and room that the far side
//! made for a write that had none. A write into free room says nothing: the system takes it
//! for a dead line too.

use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// A byte stream that counts the signs of life of its far side.
pub(crate) struct Alive<S> {
    inner: S,
    signs: Arc<AtomicU64>,
    /// The last write found no room.
    full: bool,
}

impl<S> Alive<S> {
    /// The stream, and the count that grows while the far side lives.
    pub(crate) fn new(inner: S) -> (Self, Arc<AtomicU64>) {
        let signs = Arc::new(AtomicU64::new(0));
        let alive = Alive {
            inner,
            signs: Arc::clone(&signs),
            full: false,
        };
        (alive, signs)
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Alive<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let got = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.signs.fetch_add(1, Ordering::Relaxed);
        }
        got
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Alive<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let put = Pin::new(&mut self.inner).poll_write(cx, buf);
        match &put {
            Poll::Pending => self.full = true,
            Poll::Ready(Ok(n)) if *n > 0 && std::mem::take(&mut self.full) => {
                self.signs.fetch_add(1, Ordering::Relaxed);
            }
            Poll::Ready(_) => {}
        }
        put
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
