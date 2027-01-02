//! A socket's outbound queue, BOUNDED in bytes (#1227).
//!
//! One consumer (the sink task) drains it, so a page that reads slowly — or
//! never — used to let every watch event pile up in memory without limit. The
//! bound is [`MAX_QUEUED_BYTES`] of text and binary frame bytes per socket. When
//! a LIVE EVENT frame ([`OutTx::send_event`]) would pass it, that event is
//! dropped; every other frame ([`OutTx::send`]: replies, settles, errors, the
//! control frames) is always queued. The first drop since the queue last drained
//! is followed, once the queue has drained, by ONE
//! `{type:"event", payload:{type:"events_dropped"}}` frame, so the page's views
//! re-read state.
//!
//! OLD NEWS IS NOT DELIVERED (#1517). On a slow line the bound alone lets a page be many
//! seconds behind. A live event that waited longer than [`MAX_AGE`] is dropped as one over
//! the bound is, with the same one notice. That skip happens at most once in [`SKIP_EVERY`]:
//! the page's re-read is itself large on such a line, and the events queued behind it must
//! not set off the next one.

use fantastic_io_bridge::codec::encode_frame;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

/// The most frame bytes one socket queues for live events.
pub(crate) const MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;

/// How long a live event may wait in the queue and still be news.
pub(crate) const MAX_AGE: Duration = Duration::from_secs(3);

/// The least time between two skips of old events.
pub(crate) const SKIP_EVERY: Duration = Duration::from_secs(30);

/// One frame leaving the socket. Text and binary share one single-consumer
/// sink, and the control frames (keepalive ping, the close echo) ride the same
/// channel so they cannot overtake a queued reply.
pub(crate) enum Out {
    Text(String),
    Binary(Vec<u8>),
    Ping,
    Close(Option<CloseFrame<'static>>),
}

impl Out {
    fn size(&self) -> usize {
        match self {
            Out::Text(t) => t.len(),
            Out::Binary(b) => b.len(),
            Out::Ping | Out::Close(_) => 0,
        }
    }
}

/// The accounting both halves share.
struct Gate {
    cap: usize,
    queued: AtomicUsize,
    /// An event was dropped since the queue last drained.
    dropped: AtomicBool,
}

/// A queued frame; a live event carries when it was queued.
type Queued = (Out, Option<Instant>);

/// The sending half. Cheap to clone.
#[derive(Clone)]
pub(crate) struct OutTx {
    tx: mpsc::UnboundedSender<Queued>,
    gate: Arc<Gate>,
}

/// A sender that keeps the socket open no longer than its owner does.
#[derive(Clone)]
pub(crate) struct WeakOutTx {
    tx: mpsc::WeakUnboundedSender<Queued>,
    gate: Arc<Gate>,
}

/// The receiving half: the sink task's.
pub(crate) struct OutRx {
    rx: mpsc::UnboundedReceiver<Queued>,
    gate: Arc<Gate>,
    /// Old events are being skipped until the queue has drained.
    skipping: bool,
    /// When the last skip ended.
    skipped: Option<Instant>,
}

pub(crate) fn channel() -> (OutTx, OutRx) {
    channel_with(MAX_QUEUED_BYTES)
}

pub(crate) fn channel_with(cap: usize) -> (OutTx, OutRx) {
    let (tx, rx) = mpsc::unbounded_channel();
    let gate = Arc::new(Gate {
        cap,
        queued: AtomicUsize::new(0),
        dropped: AtomicBool::new(false),
    });
    (
        OutTx {
            tx,
            gate: Arc::clone(&gate),
        },
        OutRx {
            rx,
            gate,
            skipping: false,
            skipped: None,
        },
    )
}

impl OutTx {
    /// Queue a frame that is NEVER dropped. `Err` once the sink is gone.
    pub(crate) fn send(&self, out: Out) -> Result<(), ()> {
        self.gate.queued.fetch_add(out.size(), Ordering::SeqCst);
        self.tx.send((out, None)).map_err(|_| ())
    }

    /// Queue a live event frame, or drop it when the queue holds the bound
    /// already. `Err` only once the sink is gone; a drop is `Ok`.
    pub(crate) fn send_event(&self, out: Out) -> Result<(), ()> {
        let size = out.size();
        let taken = self
            .gate
            .queued
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |q| {
                // a lone frame over the bound still goes out on an empty queue
                (q == 0 || q + size <= self.gate.cap).then_some(q + size)
            })
            .is_ok();
        if !taken {
            self.gate.dropped.store(true, Ordering::SeqCst);
            return if self.tx.is_closed() { Err(()) } else { Ok(()) };
        }
        self.tx.send((out, Some(Instant::now()))).map_err(|_| ())
    }

    pub(crate) fn downgrade(&self) -> WeakOutTx {
        WeakOutTx {
            tx: self.tx.downgrade(),
            gate: Arc::clone(&self.gate),
        }
    }
}

impl WeakOutTx {
    pub(crate) fn upgrade(&self) -> Option<OutTx> {
        self.tx.upgrade().map(|tx| OutTx {
            tx,
            gate: Arc::clone(&self.gate),
        })
    }
}

impl OutRx {
    /// The next frame to write. When events were dropped and the queue has
    /// drained, the one `events_dropped` notice comes before anything is awaited.
    pub(crate) async fn recv(&mut self) -> Option<Out> {
        loop {
            let (out, event) = match self.rx.try_recv() {
                Ok(o) => o,
                Err(mpsc::error::TryRecvError::Disconnected) => return None,
                Err(mpsc::error::TryRecvError::Empty) => {
                    if std::mem::take(&mut self.skipping) {
                        self.skipped = Some(Instant::now());
                    }
                    if self.gate.dropped.swap(false, Ordering::SeqCst) {
                        let frame = json!({"type": "event", "payload": {"type": "events_dropped"}});
                        return Some(Out::Text(encode_frame(&frame)));
                    }
                    self.rx.recv().await?
                }
            };
            self.gate.queued.fetch_sub(out.size(), Ordering::SeqCst);
            if event.is_some_and(|at| self.is_old(at)) {
                self.skipping = true;
                self.gate.dropped.store(true, Ordering::SeqCst);
                continue;
            }
            return Some(out);
        }
    }

    /// Whether the event queued `at` is skipped: every event is, from the first old one until
    /// the queue has drained (the re-read covers them all).
    fn is_old(&self, at: Instant) -> bool {
        self.skipping
            || (at.elapsed() > MAX_AGE && self.skipped.is_none_or(|t| t.elapsed() >= SKIP_EVERY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(n: usize) -> Out {
        Out::Text("x".repeat(n))
    }

    #[tokio::test]
    async fn a_reader_that_never_drains_holds_the_queue_at_the_bound() {
        let (tx, _rx) = channel_with(1000);
        for _ in 0..500 {
            tx.send_event(text(100)).unwrap();
        }
        assert!(tx.gate.queued.load(Ordering::SeqCst) <= 1000);
        assert_eq!(tx.gate.queued.load(Ordering::SeqCst), 1000);
    }

    #[tokio::test]
    async fn replies_and_settles_are_never_dropped_and_one_notice_follows() {
        let (tx, mut rx) = channel_with(300);
        for _ in 0..10 {
            tx.send_event(text(100)).unwrap();
        }
        // over the bound: the frame still queues
        tx.send(Out::Text("reply".into())).unwrap();
        tx.send(Out::Text("settle".into())).unwrap();
        let mut got = Vec::new();
        while got.len() < 6 {
            let Some(Out::Text(t)) = rx.recv().await else {
                panic!("closed")
            };
            got.push(t);
        }
        assert_eq!(got[3], "reply");
        assert_eq!(got[4], "settle");
        let notice = &got[5];
        assert!(notice.contains("events_dropped"), "{notice}");
        // drained and no further drop: no second notice
        drop(tx);
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn the_queue_takes_events_again_once_drained() {
        let (tx, mut rx) = channel_with(200);
        for _ in 0..4 {
            tx.send_event(text(100)).unwrap();
        }
        for _ in 0..2 {
            rx.recv().await.unwrap();
        }
        // the queue drained: the notice
        let Some(Out::Text(t)) = rx.recv().await else {
            panic!()
        };
        assert!(t.contains("events_dropped"));
        tx.send_event(text(100)).unwrap();
        let Some(Out::Text(t)) = rx.recv().await else {
            panic!()
        };
        assert_eq!(t.len(), 100);
    }

    fn said(out: Option<Out>) -> String {
        match out {
            Some(Out::Text(t)) => t,
            _ => panic!("no text frame"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn old_events_are_skipped_with_one_notice_and_replies_still_come() {
        let (tx, mut rx) = channel();
        for _ in 0..5 {
            tx.send_event(text(10)).unwrap();
        }
        tx.send(Out::Text("reply".into())).unwrap();
        tokio::time::advance(MAX_AGE + Duration::from_secs(1)).await;
        tx.send_event(Out::Text("fresh, but behind old ones".into()))
            .unwrap();
        assert_eq!(said(rx.recv().await), "reply");
        assert!(said(rx.recv().await).contains("events_dropped"));
        assert_eq!(tx.gate.queued.load(Ordering::SeqCst), 0);
        tx.send_event(Out::Text("news".into())).unwrap();
        assert_eq!(said(rx.recv().await), "news");
    }

    #[tokio::test(start_paused = true)]
    async fn the_events_behind_a_slow_re_read_set_off_no_second_one() {
        let (tx, mut rx) = channel();
        let old = || async {
            tx.send_event(Out::Text("old".into())).unwrap();
            tokio::time::advance(MAX_AGE + Duration::from_secs(1)).await;
        };
        old().await;
        assert!(said(rx.recv().await).contains("events_dropped"));
        old().await;
        assert_eq!(said(rx.recv().await), "old");
        tokio::time::advance(SKIP_EVERY).await;
        old().await;
        assert!(said(rx.recv().await).contains("events_dropped"));
    }
}
