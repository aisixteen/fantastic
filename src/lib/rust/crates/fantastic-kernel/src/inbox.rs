//! The agent inbox — a bounded queue with BACKPRESSURE: a full inbox parks the
//! delivery until its reader takes something, and nothing is ever dropped.
//!
//! WHY NOT `tokio::mpsc`. A channel's receiver is one value, and an inbox has
//! several read halves on one queue (`Kernel::ensure_inbox` is idempotent and
//! hands out another), plus [`InboxReceiver::ready`], the wake half a drainer
//! waits on with its receiver behind a lock.
//!
//! NEVER DROP. A delivery to a full inbox waits (the sending task parks) until
//! the reader frees a slot. A slow reader slows its senders; it never loses a
//! payload. Memory stays bounded by the bound. A delivery to an inbox whose
//! readers are all gone (every read half dropped, or the inbox removed) is
//! discarded at once: nobody reads it, so it is no delivery.
//!
//! A READER NEVER WAITS ON ITSELF. A delivery made from a task that reads this
//! very queue (a reader that, handling one payload, emits to itself or calls an
//! agent whose traffic mirrors back into its own inbox) is appended at once, past
//! the bound: parked, it would wait for the only task that could free a slot. The
//! overshoot is what one reader adds while handling one payload, so memory stays
//! bounded; nothing is dropped.
//!
//! SELF-DELIVERY NEVER BLOCKS. A delivery an agent makes to its OWN inbox (its
//! own call mirrored to itself, its own emit, a leg's read loop delivering to the
//! leg's own watch) goes past the bound ([`InboxSender::send_own`]): the agent
//! that would free the slot is the one waiting for it. Every other sender still
//! gets backpressure, and nothing is dropped.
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
    /// The payload dict, SHARED: the call's own payload, its mirrors to every
    /// watcher and the target's reader hold ONE value; a clone is a count bump.
    /// Nothing mutates it — a receiver that needs it changed builds its own.
    /// For a binary payload the bytes field is `null` here.
    pub payload: Arc<Value>,
    /// The raw bytes and their slot within `payload`, for a payload carrying
    /// bytes.
    pub body: Option<Blob>,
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
        }
    }

    /// A payload whose `body.path` slot held the bytes; `payload` carries `null`
    /// there.
    #[must_use]
    pub fn binary(payload: Value, body: Blob) -> Self {
        Self {
            payload: Arc::new(payload),
            body: Some(body),
        }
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
    /// Senders parked on a full queue.
    parked: usize,
    /// Read halves alive.
    readers: usize,
    /// The task each read half last read from, by the half's serial: a delivery
    /// from one of these never parks (a reader never waits on itself).
    reading: Vec<(u64, tokio::task::Id)>,
    /// The next read half's serial.
    serial: u64,
    /// No reader is left (the inbox was removed, or every read half dropped):
    /// a delivery is discarded and a parked sender is released.
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    /// A payload landed on an empty queue.
    ready: Notify,
    /// A slot freed for a parked sender.
    space: Notify,
    bound: usize,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().expect("inbox poisoned")
    }

    /// Take the head; when more is left behind, pass the wake on to another
    /// waiting reader (or store it for the next wait). A slot freed while a
    /// sender is parked wakes one sender. `serial`: the read half taking, whose
    /// task is noted as reading this queue.
    fn take(&self, serial: u64) -> Option<InboxItem> {
        let task = tokio::task::try_id();
        let (item, more, parked) = {
            let mut q = self.lock();
            if let Some(task) = task {
                match q.reading.iter_mut().find(|(s, _)| *s == serial) {
                    Some(e) => e.1 = task,
                    None => q.reading.push((serial, task)),
                }
            }
            let item = q.items.pop_front();
            (item, !q.items.is_empty(), q.parked > 0)
        };
        if item.is_some() && parked {
            self.space.notify_one();
        }
        if more {
            self.ready.notify_one();
        }
        item
    }

    fn close(&self) {
        self.lock().closed = true;
        self.space.notify_waiters();
    }
}

/// The write half. Cloneable; a delivery waits while the queue is full.
#[derive(Clone)]
pub struct InboxSender(Arc<Shared>);

/// A read half. `Kernel::ensure_inbox` may hand out several on one queue; the
/// queue closes when the last one is dropped.
pub struct InboxReceiver(Arc<Shared>, u64);

/// Undoes a parked sender's count however its wait ends (woken, or the
/// delivery's task dropped).
struct Parked<'a>(&'a Shared);

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        self.0.lock().parked -= 1;
    }
}

impl InboxSender {
    /// Deliver: append, waiting while the queue is at its bound. NEVER drops a
    /// payload — a slow reader slows its senders. An inbox with no reader left
    /// discards the payload at once.
    ///
    /// A reader is woken only when the queue was EMPTY: a reader waits only after
    /// it found the queue empty, so a payload landing behind another one is read
    /// by the same wake-up. Several read halves may wait on one queue
    /// (`Kernel::ensure_inbox` hands out more than one): a reader that takes a
    /// payload and leaves more behind passes the wake on ([`Shared::take`]), so a
    /// second reader is never left asleep behind a payload.
    pub async fn send(&self, item: InboxItem) {
        self.deliver(item, false).await;
    }

    /// Deliver to the OWNER's own inbox: appended at once, past the bound when
    /// the queue is full (an unbounded overflow). The owner is the only one that
    /// could free a slot, so waiting would deadlock it; the overshoot is what the
    /// owner adds to itself, and nothing is dropped.
    pub async fn send_own(&self, item: InboxItem) {
        self.deliver(item, true).await;
    }

    async fn deliver(&self, item: InboxItem, own_inbox: bool) {
        let shared = &*self.0;
        loop {
            let space = shared.space.notified();
            tokio::pin!(space);
            space.as_mut().enable();
            let parked = {
                let mut q = shared.lock();
                if q.closed {
                    return;
                }
                // a reader delivering to its own queue never parks: nothing
                // else would free the slot it waits for
                let own = q.items.len() >= shared.bound
                    && (own_inbox
                        || tokio::task::try_id().is_some_and(|t| q.reading.iter().any(|(_, r)| *r == t)));
                if q.items.len() < shared.bound || own {
                    let was_empty = q.items.is_empty();
                    q.items.push_back(item);
                    // a slot is still free and another sender waits: pass it on
                    let pass = q.parked > 0 && q.items.len() < shared.bound;
                    drop(q);
                    if was_empty {
                        shared.ready.notify_one();
                    }
                    if pass {
                        shared.space.notify_one();
                    }
                    return;
                }
                q.parked += 1;
                Parked(shared)
            };
            space.await;
            drop(parked);
        }
    }

    /// No reader is left: discard what is queued and every later delivery, and
    /// release the senders parked on it.
    pub(crate) fn close(&self) {
        self.0.close();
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
        q.serial += 1;
        let serial = q.serial;
        drop(q);
        Some(InboxReceiver(Arc::clone(&self.0), serial))
    }
}

impl Drop for InboxReceiver {
    fn drop(&mut self) {
        let last = {
            let mut q = self.0.lock();
            q.readers -= 1;
            let serial = self.1;
            q.reading.retain(|(s, _)| *s != serial);
            let last = q.readers == 0;
            if last {
                q.items.clear();
                q.closed = true;
            }
            last
        };
        if last {
            self.0.space.notify_waiters();
        }
    }
}

impl InboxReceiver {
    /// The next payload, waiting if the queue is empty.
    pub async fn recv(&mut self) -> Option<InboxItem> {
        loop {
            if let Some(v) = self.0.take(self.1) {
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
        self.0.take(self.1)
    }
}

/// One inbox, bounded at `bound` payloads.
#[must_use]
pub fn inbox(bound: usize) -> (InboxSender, InboxReceiver) {
    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue {
            items: VecDeque::new(),
            parked: 0,
            readers: 1,
            reading: Vec::new(),
            serial: 0,
            closed: false,
        }),
        ready: Notify::new(),
        space: Notify::new(),
        // a queue holds at least one payload, or no delivery could ever land
        bound: bound.max(1),
    });
    (InboxSender(Arc::clone(&shared)), InboxReceiver(shared, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    #[tokio::test]
    async fn a_full_inbox_parks_the_delivery_and_drops_nothing() {
        let (tx, mut rx) = inbox(2);
        tx.send(InboxItem::text(json!({"n": 0}))).await;
        tx.send(InboxItem::text(json!({"n": 1}))).await;
        // the third waits for a slot
        let tx2 = tx.clone();
        let parked = tokio::spawn(async move { tx2.send(InboxItem::text(json!({"n": 2}))).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!parked.is_finished(), "a delivery to a full inbox must wait");
        assert_eq!(rx.try_recv().unwrap().payload["n"], 0);
        tokio::time::timeout(Duration::from_secs(5), parked).await.expect("a slot freed").unwrap();
        let got: Vec<i64> = (0..2).map(|_| rx.try_recv().unwrap().payload["n"].as_i64().unwrap()).collect();
        assert_eq!(got, vec![1, 2], "every payload, in order");
        assert!(rx.try_recv().is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn many_parked_senders_all_land() {
        // more senders than slots, a slow reader: every payload arrives once
        let (tx, mut rx) = inbox(3);
        let mut hs = Vec::new();
        for s in 0..8 {
            let tx = tx.clone();
            hs.push(tokio::spawn(async move {
                for i in 0..200 {
                    tx.send(InboxItem::text(json!({"s": s, "i": i}))).await;
                }
            }));
        }
        let mut seen = std::collections::HashSet::new();
        while seen.len() < 1600 {
            let it = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("no stall").unwrap();
            assert!(seen.insert((it.payload["s"].as_i64().unwrap(), it.payload["i"].as_i64().unwrap())));
        }
        for h in hs {
            h.await.unwrap();
        }
        assert!(rx.try_recv().is_none());
    }

    #[tokio::test]
    async fn a_parked_sender_is_released_when_the_reader_goes() {
        let (tx, rx) = inbox(1);
        tx.send(InboxItem::text(json!({"n": 0}))).await;
        let tx2 = tx.clone();
        let parked = tokio::spawn(async move { tx2.send(InboxItem::text(json!({"n": 1}))).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(rx);
        tokio::time::timeout(Duration::from_secs(5), parked).await.expect("released").unwrap();
        assert!(tx.is_closed());
        // a later delivery to a queue nobody reads returns at once
        tokio::time::timeout(Duration::from_secs(5), tx.send(InboxItem::text(json!({})))).await.expect("no wait");
    }

    #[test]
    fn a_closed_queue_hands_out_no_new_reader() {
        // the last reader's drop clears and closes in one hold; a read half
        // asked for afterwards is refused, so the caller makes a fresh queue
        let (tx, rx) = inbox(4);
        drop(rx);
        assert!(tx.is_closed());
        assert!(tx.receiver().is_none(), "no reader on a closed queue");
    }

    #[tokio::test]
    async fn a_reader_delivering_to_its_own_full_queue_does_not_wait_on_itself() {
        // bound 1: the reader takes one payload and, handling it, sends two to
        // its own queue — parked, it would wait for itself forever
        let (tx, mut rx) = inbox(1);
        tx.send(InboxItem::text(json!({"n": 0}))).await;
        let h = tokio::spawn(async move {
            let first = rx.recv().await.unwrap();
            tx.send(InboxItem::text(json!({"n": 1}))).await;
            tx.send(InboxItem::text(json!({"n": 2}))).await;
            let mut got = vec![first.payload["n"].as_i64().unwrap()];
            while let Some(it) = rx.try_recv() {
                got.push(it.payload["n"].as_i64().unwrap());
            }
            got
        });
        let got = tokio::time::timeout(Duration::from_secs(5), h).await.expect("no self-wait").unwrap();
        assert_eq!(got, vec![0, 1, 2], "nothing dropped");
    }

    #[tokio::test]
    async fn another_task_still_parks_on_a_full_queue() {
        // the bypass is the reader's own task only
        let (tx, mut rx) = inbox(1);
        assert!(rx.try_recv().is_none()); // this task is noted as a reader
        tx.send(InboxItem::text(json!({"n": 0}))).await;
        let tx2 = tx.clone();
        let other = tokio::spawn(async move { tx2.send(InboxItem::text(json!({"n": 1}))).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!other.is_finished(), "a sender that is no reader waits");
        assert_eq!(rx.try_recv().unwrap().payload["n"], 0);
        tokio::time::timeout(Duration::from_secs(5), other).await.expect("a slot freed").unwrap();
    }

    #[tokio::test]
    async fn a_waiting_reader_is_woken() {
        let (tx, mut rx) = inbox(8);
        let h = tokio::spawn(async move { rx.recv().await });
        tokio::task::yield_now().await;
        tx.send(InboxItem::text(json!({"n": 1}))).await;
        assert_eq!(h.await.unwrap().unwrap().payload["n"], 1);
    }

    #[tokio::test]
    async fn two_readers_on_one_queue_both_wake() {
        // reader A takes one payload and stops; reader B must still get the next
        let (tx, mut a) = inbox(8);
        let mut b = tx.receiver().expect("open");
        let ha = tokio::spawn(async move { a.recv().await });
        let hb = tokio::spawn(async move { b.recv().await });
        tokio::task::yield_now().await;
        tx.send(InboxItem::text(json!({"n": 1}))).await;
        tx.send(InboxItem::text(json!({"n": 2}))).await;
        let got = tokio::time::timeout(Duration::from_secs(5), async {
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
        ))
        .await;
        let got = rx.try_recv().expect("one held");
        assert_eq!(got.payload["type"], "write_stream");
        assert_eq!(
            got.body,
            Some(Blob::key("bytes", vec![0xde, 0xad, 0xbe, 0xef]))
        );
    }
}
