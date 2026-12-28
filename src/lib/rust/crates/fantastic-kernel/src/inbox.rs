//! The agent inbox: an UNBOUNDED FIFO queue. A delivery is a push; it never
//! waits and never drops (everything is async, nothing waits on delivery, #795).
//!
//! WHY NOT `tokio::mpsc`. A channel's receiver is one value, and an inbox has
//! several read halves on one queue (`Kernel::ensure_inbox` is idempotent and
//! hands out another), plus [`InboxReceiver::ready`], the wake half a drainer
//! waits on with its receiver behind a lock.
//!
//! ONE DELIVERY PATH. [`InboxSender::send`] appends and wakes a reader; it is
//! the same for every sender, the owner of the inbox included. A delivery to an
//! inbox whose readers are all gone (every read half dropped, or the inbox
//! removed) is discarded at once: nobody reads it, so it is no delivery.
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
/// A `write_stream`'s `bytes` value must ride on the inbox like any other field,
/// and a drainer encodes the queued payload through `encode_frame`. A
/// `serde_json::Value` cannot hold bytes, so the carrier splits: `payload` is the head (null at the bytes field) and `body` is
/// a [`Blob`] — the steps WITHIN the payload to where the value lived (a literal
/// key stays one step), which is exactly what `_binary_path` names below
/// `payload` once a drainer nests the payload in its own envelope. Without this
/// half a watcher could never receive the binary frame.
#[derive(Clone, Debug)]
pub struct InboxItem {
    /// The payload dict, SHARED: the call's own payload, its mirrors to every
    /// watcher and the target's reader hold ONE value; a clone is a count bump.
    /// Nothing mutates it — a receiver that needs it changed builds its own.
    /// For a binary payload the bytes field is `null` here.
    pub payload: Arc<Value>,
    /// The raw bytes and their slot within `payload`, for a payload carrying
    /// bytes.
    pub body: Option<Blob>,
    /// A CALL'S RESULT, told by the wire leg that took the call ([`Self::as_result`]).
    /// In memory only: it is no part of the payload, so nothing a caller sends or emits
    /// can set it, and it goes with the item to every watcher's inbox.
    result: bool,
}

impl InboxItem {
    /// A text payload — no bytes anywhere in it.
    #[must_use]
    pub fn text(payload: Value) -> Self {
        Self::shared(Arc::new(payload))
    }

    /// A text payload another holder shares (the dispatch's own payload).
    #[must_use]
    pub fn shared(payload: Arc<Value>) -> Self {
        Self {
            payload,
            body: None,
            result: false,
        }
    }

    /// A payload whose `body.path` slot held the bytes; `payload` carries `null`
    /// there.
    #[must_use]
    pub fn binary(payload: Value, body: Blob) -> Self {
        Self {
            payload: Arc::new(payload),
            body: Some(body),
            result: false,
        }
    }

    /// A payload another holder shares, with the raw bytes of its slot.
    #[must_use]
    pub fn shared_binary(payload: Arc<Value>, body: Option<Blob>) -> Self {
        Self {
            payload,
            body,
            result: false,
        }
    }

    /// THIS ITEM IS A CALL'S RESULT: the settle a wire leg tells on its own stream for a
    /// call it took (a REST call's only answer). A reader that may drop live events
    /// under load (a socket's bounded queue) must not drop it: a state event can be
    /// read again, a call's result cannot. Only a leg's own code marks an item so.
    #[must_use]
    pub fn as_result(mut self) -> Self {
        self.result = true;
        self
    }

    /// Whether a wire leg marked this item as a call's result ([`Self::as_result`]).
    #[must_use]
    pub fn is_result(&self) -> bool {
        self.result
    }

    /// The payload, owned: moved out when this item holds the last reference,
    /// else copied.
    #[must_use]
    pub fn into_payload(self) -> Value {
        Arc::unwrap_or_clone(self.payload)
    }
}

struct Queue {
    items: VecDeque<InboxItem>,
    /// Read halves alive.
    readers: usize,
    /// No reader is left (the inbox was removed, or every read half dropped):
    /// a delivery is discarded.
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    /// A payload landed on an empty queue.
    ready: Notify,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().expect("inbox poisoned")
    }

    /// Take the head; when more is left behind, pass the wake on to another
    /// waiting reader (or store it for the next wait).
    fn take(&self) -> Option<InboxItem> {
        let (item, more) = {
            let mut q = self.lock();
            let item = q.items.pop_front();
            (item, !q.items.is_empty())
        };
        if more {
            self.ready.notify_one();
        }
        item
    }
}

/// The write half. Cloneable; a delivery never waits.
#[derive(Clone)]
pub struct InboxSender(Arc<Shared>);

/// A read half. `Kernel::ensure_inbox` may hand out several on one queue; the
/// queue closes when the last one is dropped.
pub struct InboxReceiver(Arc<Shared>);

impl InboxSender {
    /// Deliver: append at once. NEVER waits, NEVER drops a payload. An inbox
    /// with no reader left discards the payload.
    ///
    /// A reader is woken only when the queue was EMPTY: a reader waits only after
    /// it found the queue empty, so a payload landing behind another one is read
    /// by the same wake-up. Several read halves may wait on one queue
    /// (`Kernel::ensure_inbox` hands out more than one): a reader that takes a
    /// payload and leaves more behind passes the wake on ([`Shared::take`]), so a
    /// second reader is never left asleep behind a payload.
    pub fn send(&self, item: InboxItem) {
        let was_empty = {
            let mut q = self.0.lock();
            if q.closed {
                return;
            }
            let was_empty = q.items.is_empty();
            q.items.push_back(item);
            was_empty
        };
        if was_empty {
            self.0.ready.notify_one();
        }
    }

    /// No reader is left: discard what is queued and every later delivery.
    pub(crate) fn close(&self) {
        let mut q = self.0.lock();
        q.closed = true;
        q.items.clear();
    }

    /// Whether the queue closed (no reader left).
    #[cfg(test)]
    pub(crate) fn is_closed(&self) -> bool {
        self.0.lock().closed
    }

    /// Another read half on the SAME queue — how `Kernel::ensure_inbox` stays
    /// idempotent: a reader calling it twice reads one queue, not two. `None`
    /// once the queue closed: its last reader went (or it was removed), and the
    /// caller makes a fresh queue instead. The check and the count are one lock
    /// hold, and the last reader's drop clears and closes under one hold too, so
    /// a new read half never lands on a queue that is closing under it.
    pub(crate) fn receiver(&self) -> Option<InboxReceiver> {
        let mut q = self.0.lock();
        if q.closed {
            return None;
        }
        q.readers += 1;
        drop(q);
        Some(InboxReceiver(Arc::clone(&self.0)))
    }
}

impl Drop for InboxReceiver {
    fn drop(&mut self) {
        let mut q = self.0.lock();
        q.readers -= 1;
        if q.readers == 0 {
            q.items.clear();
            q.closed = true;
        }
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

/// One inbox.
#[must_use]
pub fn inbox() -> (InboxSender, InboxReceiver) {
    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue {
            items: VecDeque::new(),
            readers: 1,
            closed: false,
        }),
        ready: Notify::new(),
    });
    (InboxSender(Arc::clone(&shared)), InboxReceiver(shared))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn nothing_is_dropped_and_nothing_waits_however_many_are_queued() {
        let (tx, mut rx) = inbox();
        for n in 0..10_000 {
            tx.send(InboxItem::text(json!({"n": n})));
        }
        for n in 0..10_000 {
            assert_eq!(rx.try_recv().unwrap().payload["n"], n, "FIFO, none lost");
        }
        assert!(rx.try_recv().is_none());
    }

    #[test]
    fn a_delivery_to_a_queue_nobody_reads_is_discarded() {
        let (tx, rx) = inbox();
        tx.send(InboxItem::text(json!({"n": 0})));
        drop(rx);
        assert!(tx.is_closed());
        tx.send(InboxItem::text(json!({})));
        assert!(tx.receiver().is_none());
    }

    #[test]
    fn a_closed_queue_hands_out_no_new_reader() {
        // the last reader's drop clears and closes in one hold; a read half
        // asked for afterwards is refused, so the caller makes a fresh queue
        let (tx, rx) = inbox();
        drop(rx);
        assert!(tx.is_closed());
        assert!(tx.receiver().is_none(), "no reader on a closed queue");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn many_senders_all_land() {
        let (tx, mut rx) = inbox();
        let mut hs = Vec::new();
        for s in 0..8 {
            let tx = tx.clone();
            hs.push(tokio::spawn(async move {
                for i in 0..200 {
                    tx.send(InboxItem::text(json!({"s": s, "i": i})));
                }
            }));
        }
        let mut seen = std::collections::HashSet::new();
        while seen.len() < 1600 {
            let it = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .expect("no stall")
                .unwrap();
            assert!(seen.insert((
                it.payload["s"].as_i64().unwrap(),
                it.payload["i"].as_i64().unwrap()
            )));
        }
        for h in hs {
            h.await.unwrap();
        }
        assert!(rx.try_recv().is_none());
    }

    #[tokio::test]
    async fn a_waiting_reader_is_woken() {
        let (tx, mut rx) = inbox();
        let h = tokio::spawn(async move { rx.recv().await });
        tokio::task::yield_now().await;
        tx.send(InboxItem::text(json!({"n": 1})));
        assert_eq!(h.await.unwrap().unwrap().payload["n"], 1);
    }

    #[tokio::test]
    async fn two_readers_on_one_queue_both_wake() {
        // reader A takes one payload and stops; reader B must still get the next
        let (tx, mut a) = inbox();
        let mut b = tx.receiver().expect("open");
        let ha = tokio::spawn(async move { a.recv().await });
        let hb = tokio::spawn(async move { b.recv().await });
        tokio::task::yield_now().await;
        tx.send(InboxItem::text(json!({"n": 1})));
        tx.send(InboxItem::text(json!({"n": 2})));
        let got = tokio::time::timeout(Duration::from_secs(5), async {
            let mut v = vec![
                ha.await.unwrap().unwrap().payload["n"].as_i64().unwrap(),
                hb.await.unwrap().unwrap().payload["n"].as_i64().unwrap(),
            ];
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
        // rebuild the binary frame.
        let (tx, mut rx) = inbox();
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

    #[tokio::test]
    async fn a_put_before_the_wait_is_not_missed() {
        let (tx, rx) = inbox();
        tx.send(InboxItem::text(json!({"n": 1})));
        tokio::time::timeout(Duration::from_secs(5), rx.ready())
            .await
            .expect("the stored permit wakes the waiter");
    }
}
