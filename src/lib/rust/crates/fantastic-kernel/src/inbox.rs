//! The agent inbox — a bounded queue that drops the OLDEST payload when full.
//!
//! WHY NOT `tokio::mpsc`. A channel can only refuse from the sender side: when
//! it is full `try_send` fails and the payload being sent is lost. That is the
//! opposite of what python does — its `_put_drop_oldest` evicts the head — and
//! that rule is the one a stream consumer needs: under backpressure the FRESHEST events
//! survive, because a token stream or a PTY redraw is only useful at the tip.
//!
//! Rust drifted for years with a comment claiming the behaviours matched. They
//! did not: a slow consumer kept an old head and silently discarded everything
//! new, so a stalled tab froze on stale frames instead of catching up.
//!
//! An inbox exists iff a READER registered it (`Kernel::ensure_inbox`); nothing
//! auto-vivifies one, so every queue here has someone draining it.

use crate::outcome::Blob;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// ONE queued payload — the whole payload, bytes included.
///
/// Python queues the payload DICT, so a `write_stream`'s `bytes` value rides on
/// the inbox like any other field and a drainer encodes the queued dict straight
/// through `encode_frame`. A `serde_json::Value` cannot hold bytes, so the rust
/// carrier splits: `payload` is the head (null at the bytes field) and `body` is
/// a [`Blob`] — the steps WITHIN the payload to where the value lived (a literal
/// key stays one step), which is exactly what `_binary_path` names below
/// `payload` once a drainer nests the payload in its own envelope. Without this
/// half a watcher could never receive the binary frame python sends it.
#[derive(Clone, Debug)]
pub struct InboxItem {
    /// The payload dict. For a binary payload the bytes field is `null` here.
    pub payload: Value,
    /// The raw bytes and their slot within `payload`, for a payload carrying
    /// bytes.
    pub body: Option<Blob>,
}

impl InboxItem {
    /// A text payload — no bytes anywhere in it.
    #[must_use]
    pub fn text(payload: Value) -> Self {
        Self {
            payload,
            body: None,
        }
    }

    /// A payload whose `body.path` slot held the bytes; `payload` carries `null`
    /// there.
    #[must_use]
    pub fn binary(payload: Value, body: Blob) -> Self {
        Self {
            payload,
            body: Some(body),
        }
    }
}

struct Shared {
    queue: Mutex<VecDeque<InboxItem>>,
    ready: Notify,
    bound: usize,
}

impl Shared {
    /// Take the head; when more is left behind, pass the wake on to another
    /// waiting reader (or store it for the next wait).
    fn take(&self) -> Option<InboxItem> {
        let (item, more) = {
            let mut q = self.queue.lock().expect("inbox poisoned");
            let item = q.pop_front();
            (item, !q.is_empty())
        };
        if more {
            self.ready.notify_one();
        }
        item
    }
}

/// The write half. Cloneable, never blocks, never fails.
#[derive(Clone)]
pub struct InboxSender(Arc<Shared>);

/// The read half. One per inbox — the reader that registered it.
pub struct InboxReceiver(Arc<Shared>);

impl InboxSender {
    /// Append. At the bound the OLDEST payload is evicted to make room, so the
    /// newest always lands.
    ///
    /// A reader is woken only when the queue was EMPTY: a reader waits only after
    /// it found the queue empty, so a payload landing behind another one is read
    /// by the same wake-up. Several read halves may wait on one queue
    /// (`Kernel::ensure_inbox` hands out more than one): a reader that takes a
    /// payload and leaves more behind passes the wake on ([`Shared::take`]), so a
    /// second reader is never left asleep behind a payload.
    pub fn send(&self, item: InboxItem) {
        let was_empty = {
            let mut q = self.0.queue.lock().expect("inbox poisoned");
            let was_empty = q.is_empty();
            if q.len() >= self.0.bound {
                q.pop_front();
            }
            q.push_back(item);
            was_empty
        };
        if was_empty {
            self.0.ready.notify_one();
        }
    }

    /// Another read half on the SAME queue — how `Kernel::ensure_inbox` stays
    /// idempotent: a reader calling it twice reads one queue, not two.
    pub(crate) fn receiver(&self) -> InboxReceiver {
        InboxReceiver(Arc::clone(&self.0))
    }
}

impl InboxReceiver {
    /// The next payload, waiting if the queue is empty.
    pub async fn recv(&mut self) -> Option<InboxItem> {
        loop {
            if let Some(v) = self.0.take() {
                return Some(v);
            }
            self.0.ready.notified().await;
        }
    }

    /// Wait until the queue MAY hold something — the WAKE half of
    /// [`Self::recv`], split out so a drainer can keep the receiver behind a
    /// lock while it forwards and still wait with that lock RELEASED. A permit
    /// is stored when nobody is waiting, so a put between a drain and this call
    /// is never missed.
    pub async fn ready(&self) {
        self.0.ready.notified().await;
    }

    /// The next payload if one is already queued.
    pub fn try_recv(&mut self) -> Option<InboxItem> {
        self.0.take()
    }
}

/// One inbox, bounded at `bound` payloads.
#[must_use]
pub fn inbox(bound: usize) -> (InboxSender, InboxReceiver) {
    let shared = Arc::new(Shared {
        queue: Mutex::new(VecDeque::new()),
        ready: Notify::new(),
        bound,
    });
    (InboxSender(Arc::clone(&shared)), InboxReceiver(shared))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn the_oldest_is_evicted_so_the_newest_always_lands() {
        let (tx, mut rx) = inbox(3);
        for i in 0..5 {
            tx.send(InboxItem::text(json!({ "n": i })));
        }
        // 0 and 1 were pushed out; the tip survives.
        let got: Vec<i64> = (0..3)
            .map(|_| {
                rx.try_recv().expect("three held").payload["n"]
                    .as_i64()
                    .unwrap()
            })
            .collect();
        assert_eq!(got, vec![2, 3, 4], "a full inbox must drop the OLDEST");
        assert!(rx.try_recv().is_none());
    }

    #[tokio::test]
    async fn a_waiting_reader_is_woken() {
        let (tx, mut rx) = inbox(8);
        let h = tokio::spawn(async move { rx.recv().await });
        tokio::task::yield_now().await;
        tx.send(InboxItem::text(json!({"n": 1})));
        assert_eq!(h.await.unwrap().unwrap().payload["n"], 1);
    }

    #[tokio::test]
    async fn two_readers_on_one_queue_both_wake() {
        // reader A takes one payload and stops; reader B must still get the next
        let (tx, mut a) = inbox(8);
        let mut b = tx.receiver();
        let ha = tokio::spawn(async move { a.recv().await });
        let hb = tokio::spawn(async move { b.recv().await });
        tokio::task::yield_now().await;
        tx.send(InboxItem::text(json!({"n": 1})));
        tx.send(InboxItem::text(json!({"n": 2})));
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut v = vec![ha.await.unwrap().unwrap().payload["n"].as_i64().unwrap(), hb.await.unwrap().unwrap().payload["n"].as_i64().unwrap()];
            v.sort_unstable();
            v
        })
        .await
        .expect("both readers woke");
        assert_eq!(got, vec![1, 2]);
    }

    #[tokio::test]
    async fn a_queued_item_keeps_its_raw_body() {
        // A payload carrying bytes rides the inbox WHOLE — the head with
        // `null` at the bytes field, the raw body alongside — so a drainer can
        // rebuild the binary frame python sends.
        let (tx, mut rx) = inbox(4);
        tx.send(InboxItem::binary(
            json!({"type": "write_stream", "bytes": null}),
            Blob::key("bytes", vec![0xde, 0xad, 0xbe, 0xef]),
        ));
        let got = rx.try_recv().expect("one held");
        assert_eq!(got.payload["type"], "write_stream");
        assert_eq!(
            got.body,
            Some(Blob::key("bytes", vec![0xde, 0xad, 0xbe, 0xef]))
        );
    }
}
