//! THE MEMORY STORE — this bundle owns no rows and no files.
//!
//! An AI agent's conversation lives in the MEMORY STORE its record names
//! (`memory_store_id`) — a separate agent (`ram_store`, or a durable one) that keys
//! every row by WHO WROTE IT. So this agent reads and writes ITS OWN rows only, by
//! plain gated sends: the creator writes this agent's line on the store in its own
//! `can`, explicitly. No store named ⇒ the agent fails loud
//! at boot and at its first pass; a store that refuses or is unreachable mid-pass ⇒
//! the pass fails fast. Nothing falls back to RAM.
//!
//! THE HEAD CACHE. The rows from the last `clear` on (the head) are read ONCE, on
//! the first pass after boot, and then kept in RAM WRITE-THROUGH: every row is
//! appended to the store FIRST and enters the cache only when the store took it, so
//! the cache never holds what the store does not. Reads that reach behind the head
//! (recall, grep, `history {fold}`) go to the store. The rows are SHARED ([`crate::row`]): who
//! reads the head takes pointers, never a copy of the conversation (#1357).
//!
//! BODIES ARE NEVER PERSISTED. A reply too large to inline is kept in RAM under its
//! pid for this incarnation only; what the store keeps is the reply's `origin`
//! line (how to get it again). After a restart there are no bodies — the model
//! re-reads.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use fantastic_bundle::{py_json_dumps, quote_str};
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};

use crate::helpers::agent_meta;
use crate::row::{values, AsRow, Row};

/// The memory store is missing, refused, or unreachable — fail fast. `MemoryStoreError(RuntimeError)`.
#[derive(Debug, Clone)]
pub struct MemoryStoreError(pub String);

impl std::fmt::Display for MemoryStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A MemoryStoreError leaving a verb handler is a RAISE: the kernel settles it
/// `failed` with `{error: "MemoryStoreError: …", raised: true}` — `f"{type(e).__name__}: {e}"`.
#[derive(Debug)]
pub struct Raised(pub MemoryStoreError);

impl std::fmt::Display for Raised {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MemoryStoreError: {}", self.0 .0)
    }
}

impl std::error::Error for Raised {}

impl From<MemoryStoreError> for fantastic_kernel::bundle::BundleError {
    fn from(e: MemoryStoreError) -> Self {
        Box::new(Raised(e))
    }
}

/// Shorthand for the memory layer's results.
pub type MemResult<T> = Result<T, MemoryStoreError>;

/// A store's reply and the reply body beside it (the byte verbs' bytes).
pub(crate) type StoreReply = (Map<String, Value>, Option<fantastic_kernel::Bytes>);

/// This bundle's RAM for ONE kernel — the head caches, the bodies held this run,
/// the row watchers — kept ON the kernel's context, so two
/// kernels in one process never share them.
#[derive(Default)]
pub struct Mem {
    /// One lock for every chat of the kernel, so a head is copied outside it (#1319).
    pub(crate) heads: Mutex<HashMap<String, Arc<Vec<Row>>>>,
    /// `agent → the whole reads of its head now out` ([`WholeRead`]). Locked under `heads`.
    reading: Mutex<HashMap<String, Reading>>,
    /// How many whole reads went out so far: the number of the next.
    whole_reads: AtomicU64,
    /// `agent → the purge of its rows`, while it is out ([`purge`]): it ends when its sender goes.
    purges: Mutex<HashMap<String, tokio::sync::watch::Receiver<()>>>,
    /// `agent → [(pid, body)]`, in the order the bodies arrived.
    pub(crate) bodies: Mutex<HashMap<String, Vec<(i64, String)>>>,
    /// `agent → pids` whose body was dropped past [`HELD_BODIES_CAP`] (a grep names them gone).
    pub(crate) dropped: Mutex<HashMap<String, std::collections::HashSet<i64>>>,
    /// `agent → [(watcher id, wants bodies)]`, in registration order.
    pub(crate) watchers: Mutex<HashMap<String, Vec<(String, bool)>>>,
}

/// The memory layer's state on `kernel`.
#[must_use]
pub fn mem(kernel: &Kernel) -> Arc<Mem> {
    kernel.extension::<Mem>("ai_core.memory")
}

/// The store the record names, or the loud refusal.
pub fn store_of(self_id: &AgentId, kernel: &Kernel) -> MemResult<AgentId> {
    let meta = agent_meta(self_id, kernel);
    match meta.get("memory_store_id").and_then(Value::as_str) {
        Some(s) if !s.is_empty() => Ok(AgentId::from(s)),
        _ => Err(MemoryStoreError(
            crate::REFUSALS.render("memory.no_store", &[("self_id", self_id.as_str())]),
        )),
    }
}

/// TESTS: ONE gated call to this agent's memory store, as this agent, driven to its
/// settle ([`fantastic_kernel::test_support::settled`]) — it runs in the agent's own
/// scope, so the call is the agent's. A refusal or a failed dispatch is a
/// [`MemoryStoreError`]. A pass reads and writes its store as steps
/// ([`crate::steps`]).
#[cfg(any(test, feature = "test-support"))]
pub async fn store_call(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    payload: Value,
) -> MemResult<Map<String, Value>> {
    Ok(store_item(self_id, kernel, payload, None).await?.0)
}

/// TESTS: [`store_call`] with a request body (the raw bytes at `data`), and the reply
/// body beside the reply: the store's byte verbs (`put_bytes`, `get_bytes`).
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn store_item(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    payload: Value,
    body: Option<Vec<u8>>,
) -> MemResult<StoreReply> {
    let (item, sid, verb) = store_request(self_id, kernel, payload, body)?;
    if let Some(purged) = purging(self_id, kernel) {
        purged.await;
    }
    let out = fantastic_kernel::test_support::settled(kernel, vec![item])
        .await
        .remove(0);
    checked(self_id, &sid, &verb, out)
}

/// The call to this agent's memory store: the item, the store and the verb it names.
/// No store named is the `Err`.
pub(crate) fn store_request(
    self_id: &AgentId,
    kernel: &Kernel,
    payload: Value,
    body: Option<Vec<u8>>,
) -> MemResult<(Item, AgentId, String)> {
    let sid = store_of(self_id, kernel)?;
    let verb = payload
        .get("type")
        .map_or_else(|| "null".to_string(), crate::helpers::shown);
    let mut item = Item::new(sid.clone(), payload);
    if let Some(b) = body {
        item = item.with_binary_key("data", b);
    }
    Ok((item, sid, verb))
}

/// A store reply CHECKED, the one rule for every store call: a refusal or a failed
/// dispatch is a [`MemoryStoreError`] naming the store and the verb; else the reply and
/// its body.
pub(crate) fn checked(
    self_id: &AgentId,
    sid: &AgentId,
    verb: &str,
    out: fantastic_kernel::Outcome,
) -> MemResult<StoreReply> {
    let reply_body = out.body.and_then(|b| b.into_at("data"));
    let res = out.result;
    let refused = res.get("error").is_some_and(|e| !e.is_null());
    if !out.status.is_completed_or(refused) {
        let err = match &res {
            Value::Object(m) => m
                .get("error")
                .map_or_else(|| "null".to_string(), crate::helpers::shown),
            _ => out.status.as_str().to_string(),
        };
        let hint = res
            .get("hint")
            .filter(|h| !h.is_null())
            .map(|h| {
                crate::REFUSALS.render(
                    "memory.store_failed_hint",
                    &[("hint", &crate::helpers::shown(h))],
                )
            })
            .unwrap_or_default();
        return Err(MemoryStoreError(crate::REFUSALS.render(
            "memory.store_failed",
            &[
                ("self_id", self_id.as_str()),
                ("store", &quote_str(&sid.0)),
                ("verb", verb),
                ("err", &err),
                ("hint", &hint),
            ],
        )));
    }
    Ok((
        match res {
            Value::Object(m) => m,
            _ => Map::new(),
        },
        reply_body,
    ))
}

/// TESTS: keep an image's `bytes` in this agent's memory store under `image_ref` (a
/// send's images are kept by its attach steps, [`crate::images::attach`]).
#[cfg(test)]
pub(crate) async fn put_bytes(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    image_ref: &str,
    media_type: &str,
    bytes: Vec<u8>,
) -> MemResult<()> {
    let head = json!({"type": "put_bytes", "ref": image_ref, "media_type": media_type});
    store_item(self_id, kernel, head, Some(bytes)).await?;
    Ok(())
}

/// The bytes this agent's memory store holds under `image_ref`: `(media type, bytes)`.
#[cfg(test)]
pub(crate) async fn get_bytes(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    image_ref: &str,
) -> MemResult<(String, Vec<u8>)> {
    let (head, body) = store_item(
        self_id,
        kernel,
        json!({"type": "get_bytes", "ref": image_ref}),
        None,
    )
    .await?;
    let media = head
        .get("media_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    body.map(|b| (media, b.to_vec())).ok_or_else(|| {
        MemoryStoreError(format!(
            "{self_id}: memory store returned no bytes for image `{image_ref}`"
        ))
    })
}

/// `status == completed and not refused` — the one success test.
trait Completed {
    fn is_completed_or(&self, refused: bool) -> bool;
}

impl Completed for fantastic_kernel::Status {
    fn is_completed_or(&self, refused: bool) -> bool {
        *self == fantastic_kernel::Status::Completed && !refused
    }
}

/// The rows of a store's answer, taken out of it, each tagged with the agent.
pub(crate) fn rows_of(mut res: Map<String, Value>, self_id: &AgentId) -> Vec<Value> {
    let Some(Value::Array(rows)) = res.remove("rows") else {
        return Vec::new();
    };
    rows.into_iter()
        .map(|r| {
            let mut m = match r {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            m.insert("agent".to_string(), Value::from(self_id.0.clone()));
            Value::Object(m)
        })
        .collect()
}

/// The store holds this agent's conversation AND its view rows. The CONVERSATION
/// a reader sees is everything but the view and keep rows (an
/// allow-list of kinds to HIDE: a kind forgotten here lands in the model's prompt).
pub const BOOKKEEPING: [&str; 2] = ["view", "keep"];

/// The chat roles a MESSAGE carries.
pub const CHAT_ROLES: [&str; 3] = ["user", "assistant", "system"];

fn kind_of(r: &Value) -> Option<&str> {
    r.get("kind").and_then(Value::as_str)
}

/// A trace row (#766): the chat's own record of its passes, never in the head.
fn is_trace(r: &Value) -> bool {
    kind_of(r) == Some(crate::model_format::trace::KIND)
}

/// TESTS: the head cache — loaded from the store on first use (lazy boot). A pass reads it as a step ([`crate::steps`]).
#[cfg(any(test, feature = "test-support"))]
pub async fn head(self_id: &AgentId, kernel: &Arc<Kernel>) -> MemResult<Vec<Value>> {
    if let Some(h) = cached_head(self_id, kernel) {
        return Ok(plain(&h));
    }
    let read = HeadRead::whole(self_id, kernel);
    let res = store_call(self_id, kernel, read.payload()).await?;
    let head = read.merge(self_id, kernel, res).unwrap_or_default();
    Ok(plain(&head))
}

/// TESTS: `rows` as plain values, as their readers see them.
#[cfg(any(test, feature = "test-support"))]
fn plain(rows: &[Row]) -> Vec<Value> {
    rows.iter().map(|r| r.shown().into_owned()).collect()
}

/// The head cache as it is, when it is loaded (no store read).
pub(crate) fn cached_head(self_id: &AgentId, kernel: &Kernel) -> Option<Vec<Row>> {
    let head = mem(kernel)
        .heads
        .lock()
        .expect("heads poisoned")
        .get(&self_id.0)
        .cloned();
    head.map(Arc::unwrap_or_clone)
}

/// The whole reads of one chat's head now out, by number, and the rows stored since the first
/// of them went out: such a read may have begun before a row, and no head holds the row yet.
#[derive(Default)]
struct Reading {
    out: Vec<u64>,
    late: Vec<Row>,
}

/// ONE WHOLE READ of a chat's head, out from [`HeadRead::whole`] until it is dropped. What it
/// reads becomes the head only while it is among the reads out: a chat's delete and the drop of
/// its head ([`forget`], [`forget_head`]) take them all back.
pub(crate) struct WholeRead {
    mem: Arc<Mem>,
    chat: String,
    number: u64,
}

impl Drop for WholeRead {
    fn drop(&mut self) {
        let Ok(mut reading) = self.mem.reading.lock() else {
            return;
        };
        if let Some(r) = reading.get_mut(&self.chat) {
            r.out.retain(|n| *n != self.number);
            if r.out.is_empty() {
                reading.remove(&self.chat);
            }
        }
    }
}

/// `row`, which the store holds, taken into the head `h`, once: a head read that went out while
/// the row was stored may have it already (#795). A `clear` starts the head anew.
fn take_in(h: &mut Arc<Vec<Row>>, row: &Row) {
    let id = row.get("id").and_then(Value::as_i64);
    if id.is_some() && h.iter().any(|x| x.get("id").and_then(Value::as_i64) == id) {
        return;
    }
    let h = Arc::make_mut(h);
    if kind_of(row) == Some("clear") {
        h.clear();
    }
    h.push(row.clone());
}

/// The read that brings the head cache up to the store: the WHOLE head (from the last
/// `clear`) when none is cached, else the rows AFTER its newest id
/// ([`refresh_head`]).
pub(crate) enum HeadRead {
    /// No head cached: it is read from the last `clear` on.
    Whole(WholeRead),
    /// The rows after `newest`, merged by id into the cached head (`ids`).
    After { newest: i64, ids: Vec<i64> },
}

/// What [`refresh_head`] reads now for this agent.
pub(crate) fn head_read(self_id: &AgentId, kernel: &Kernel) -> HeadRead {
    let m = mem(kernel);
    let mut heads = m.heads.lock().expect("heads poisoned");
    let ids: Vec<i64> = heads
        .get(&self_id.0)
        .map(|h| {
            h.iter()
                .filter_map(|r| r.get("id").and_then(Value::as_i64))
                .collect()
        })
        .unwrap_or_default();
    match ids.iter().copied().max() {
        Some(newest) => HeadRead::After { newest, ids },
        None => {
            heads.remove(&self_id.0);
            HeadRead::whole(self_id, kernel)
        }
    }
}

impl HeadRead {
    /// A whole read, out from now on. Of a chat deleted already (a step of it that still runs)
    /// nothing is taken into memory: nothing would drop it again (#1357).
    pub(crate) fn whole(self_id: &AgentId, kernel: &Kernel) -> Self {
        let mem = mem(kernel);
        let number = mem.whole_reads.fetch_add(1, Ordering::Relaxed);
        let mut reading = mem.reading.lock().expect("reading poisoned");
        // looked at under the lock: a delete that comes after this forgets the read
        if !fantastic_kernel::lifecycle::deleted(kernel, self_id) {
            let r = reading.entry(self_id.0.clone()).or_default();
            r.out.push(number);
        }
        drop(reading);
        Self::Whole(WholeRead {
            mem,
            chat: self_id.0.clone(),
            number,
        })
    }

    /// The store call that reads it.
    pub(crate) fn payload(&self) -> Value {
        match self {
            Self::Whole(_) => json!({"type": "read", "from_last_kind": "clear"}),
            Self::After { newest, .. } => json!({"type": "read", "after": newest}),
        }
    }

    /// The store's answer `res` taken into the head cache: the head as it is now. `None`: the
    /// cache was dropped while the rows after its newest were read ([`forget_head`]), so they
    /// are no head: nothing is cached, and the head is to be read whole.
    pub(crate) fn merge(
        &self,
        self_id: &AgentId,
        kernel: &Kernel,
        res: Map<String, Value>,
    ) -> Option<Vec<Row>> {
        let m = mem(kernel);
        match self {
            Self::Whole(read) => {
                // TRACE ROWS ARE NO PART OF THE HEAD (#766): the head does not grow by the cap
                let mut h: Arc<Vec<Row>> = Arc::new(
                    rows_of(res, self_id)
                        .into_iter()
                        .filter(|r| !is_trace(r))
                        .map(Row::from)
                        .collect(),
                );
                let mut heads = m.heads.lock().expect("heads poisoned");
                let mut reading = m.reading.lock().expect("reading poisoned");
                // not among the reads out any more: its rows stay with this reader
                let out = reading
                    .get_mut(&self_id.0)
                    .filter(|r| r.out.contains(&read.number));
                if let (Some(r), false) = (out, heads.contains_key(&self_id.0)) {
                    let late = std::mem::take(&mut r.late);
                    // what came before the last clear among them is behind it
                    let clear = late.iter().rposition(|r| kind_of(r) == Some("clear"));
                    for row in &late[clear.unwrap_or(0)..] {
                        take_in(&mut h, row);
                    }
                    heads.insert(self_id.0.clone(), Arc::clone(&h));
                }
                drop(reading);
                drop(heads);
                Some(Arc::unwrap_or_clone(h))
            }
            Self::After { ids, .. } => {
                let fresh = rows_of(res, self_id);
                let mut heads = m.heads.lock().expect("heads poisoned");
                let h = heads.get_mut(&self_id.0)?;
                // THE HEAD AS IT IS NOW, not as it was before the read: a row appended while
                // the read was out (a message arriving during a pass, #795) is in both, and
                // is kept once
                let mut seen: std::collections::HashSet<i64> = ids.iter().copied().collect();
                seen.extend(h.iter().filter_map(|r| r.get("id").and_then(Value::as_i64)));
                for r in fresh {
                    let rid = r.get("id").and_then(Value::as_i64);
                    if rid.is_some_and(|i| seen.contains(&i)) || is_trace(&r) {
                        continue;
                    }
                    let h = Arc::make_mut(h);
                    if kind_of(&r) == Some("clear") {
                        h.clear();
                    }
                    if let Some(i) = rid {
                        seen.insert(i);
                    }
                    h.push(Row::from(r));
                }
                let h = Arc::clone(h);
                drop(heads);
                Some(Arc::unwrap_or_clone(h))
            }
        }
    }
}

/// THE STORE IS THE TRUTH; the head cache must never diverge from it. The cache
/// holds this agent's own writes (write-through), but another writer may append
/// under this key too — an admin planting a row, a store fed from outside. So each
/// read of the head first reads every row AFTER the newest cached id and merges it
/// by id (a row the agent wrote meanwhile is already there). A `clear` among them
/// restarts the head. One small read per pass; the store stays passive (no push).
/// TESTS: a pass reads it as a step ([`crate::steps`]).
#[cfg(any(test, feature = "test-support"))]
pub async fn refresh_head(self_id: &AgentId, kernel: &Arc<Kernel>) -> MemResult<Vec<Value>> {
    refreshed(self_id, kernel).await.map(|h| plain(&h))
}

/// TESTS: [`refresh_head`]'s rows, shared.
#[cfg(any(test, feature = "test-support"))]
async fn refreshed(self_id: &AgentId, kernel: &Arc<Kernel>) -> MemResult<Vec<Row>> {
    loop {
        let read = head_read(self_id, kernel);
        let res = store_call(self_id, kernel, read.payload()).await?;
        if let Some(h) = read.merge(self_id, kernel, res) {
            return Ok(h);
        }
    }
}

/// The agent's conversation, in order. AGENT ID IS CONVERSATION ID: a second
/// conversation is a second agent.
///
/// A CLEAR IS A BOUNDARY, NOT A DELETION (`context_clear`): the head starts at the
/// LAST `clear` row. `behind = true` (recall, grep, `history {fold}` — the verbs
/// that reach what is not in view) reads the WHOLE conversation from the store.
/// TESTS: a pass reads it as a step ([`crate::steps`]).
#[cfg(any(test, feature = "test-support"))]
pub async fn load_history(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    behind: bool,
) -> MemResult<Vec<Value>> {
    let rows = if behind {
        let res = store_call(self_id, kernel, json!({"type": "read"})).await?;
        rows_of(res, self_id).into_iter().map(Row::from).collect()
    } else {
        refreshed(self_id, kernel).await?
    };
    Ok(plain(&chat_rows(rows, self_id.as_str())))
}

/// The conversation among stored `rows`: its messages, in order, each reply block carrying
/// what the model kept of it ([`load_history`]).
pub(crate) fn chat_rows(rows: Vec<Row>, own: &str) -> Vec<Row> {
    // THE CONVERSATION IS ITS MESSAGES — rows with a chat `role`. The agent may also
    // `append` a row of its own straight to its store (a note to itself); that row
    // is memory, not a message: it stays in the store, `grep` finds it, the view never
    // renders it as a message it cannot be.
    // WHAT THE MODEL KEPT (#641): each `keep` row's summary rides on the reply block it
    // names ([`Row::keep`]; the newest before the block's first send); never rendered but by
    // the fold.
    // A FOLD KEEPS THE FORM IT WAS FIRST SENT IN (#960): only a keep stored before that send
    let kept: Vec<(i64, i64, Value)> = rows
        .iter()
        .filter(|r| kind_of(r) == Some("keep"))
        .filter_map(|r| {
            Some((
                r.get("id")?.as_i64()?,
                r.get("of")?.as_i64()?,
                r.get("summary")?.clone(),
            ))
        })
        .collect();
    let mut rows: Vec<Row> = rows
        .into_iter()
        .filter(|r| !kind_of(r).is_some_and(|k| BOOKKEEPING.contains(&k)))
        .filter(|r| {
            r.get("role")
                .and_then(Value::as_str)
                .is_some_and(|role| CHAT_ROLES.contains(&role))
        })
        .collect();
    crate::history_view::attach_kept(&mut rows, &kept, own);
    sent_order(rows)
}

/// The parent of a row a pass wrote (an answer or a kept attempt): the last row its request
/// read. `None` for any other row.
pub(crate) fn pass_parent(r: &Value) -> Option<i64> {
    let pass =
        r.get("role").and_then(Value::as_str) == Some("assistant") || kind_of(r) == Some("attempt");
    match (
        pass,
        r.get("id").and_then(Value::as_i64),
        r.get("parent").and_then(Value::as_i64),
    ) {
        (true, Some(me), Some(p)) if p < me => Some(p),
        _ => None,
    }
}

/// THE CONVERSATION IN THE ORDER IT WAS SENT (owner, 2026-12-03: strict order, so each
/// request extends the cached one byte for byte). A pass's rows (its kept attempts and
/// re-asks, its answer) carry `parent`: the last row its request read. The pass's span runs
/// from that parent to its newest row; the rows the pass itself wrote in it (a `recall`, a
/// `fold`, a `mark`… — a `kind` of its own) belong to it. A message from OUTSIDE that
/// arrived in the span (no kind, or a `notice`, `reply`, `message`, `late`) was in no
/// request of the pass: it follows the pass's rows. A pure function of the stored rows, so
/// every later read gives the same order.
pub(crate) fn sent_order(rows: Vec<Row>) -> Vec<Row> {
    fn id(r: &Value) -> Option<i64> {
        r.get("id").and_then(Value::as_i64)
    }
    fn from_outside(r: &Value) -> bool {
        kind_of(r).is_none_or(|k| ["notice", "reply", "message", "late"].contains(&k))
    }
    if rows.iter().any(|r| id(r).is_none()) {
        return rows; // ids missing: the stored order stands
    }
    // each pass, by its parent: its newest row
    let mut newest: BTreeMap<i64, i64> = BTreeMap::new();
    for r in &rows {
        if let (Some(p), Some(me)) = (pass_parent(r), id(r)) {
            let n = newest.entry(p).or_insert(me);
            *n = me.max(*n);
        }
    }
    // (parent, newest row, the newest row of this pass and all before it): the last one says
    // when no earlier span can hold a row
    let mut spans: Vec<(i64, i64, i64)> = Vec::with_capacity(newest.len());
    for (p, n) in newest {
        let upto = spans.last().map_or(n, |s| s.2.max(n));
        spans.push((p, n, upto));
    }
    let key = |r: &Value| -> (i64, u8, i64) {
        let me = id(r).unwrap_or(0);
        if let Some(p) = pass_parent(r) {
            return (p, 1, me);
        }
        if !from_outside(r) {
            if let Some(s) = spans[..spans.partition_point(|s| s.0 < me)]
                .iter()
                .rev()
                .take_while(|s| me < s.2)
                .find(|s| me < s.1)
            {
                return (s.0, 1, me);
            }
        }
        (me, 0, me)
    };
    let mut keyed: Vec<((i64, u8, i64), Row)> = rows.into_iter().map(|r| (key(&r), r)).collect();
    keyed.sort_by_key(|a| a.0);
    keyed.into_iter().map(|(_, r)| r).collect()
}

/// The model's `keep` (#641) checked: the reply block `of` (its pid) is in the conversation
/// the pass read (the head cache its history step loaded). `Err` names why not.
pub(crate) fn keep_check(self_id: &AgentId, kernel: &Kernel, of: i64) -> Result<(), String> {
    let rows = chat_rows(
        cached_head(self_id, kernel).unwrap_or_default(),
        self_id.as_str(),
    );
    let is_reply = rows.iter().any(|r| {
        r.get("role").and_then(Value::as_str) == Some("user")
            // only a reply the chat wrote: a person's typed `[reply to …]` is plain text (#1243)
            && crate::row_attrs::chat_wrote(r, self_id.as_str())
            && crate::route::header::blocks(crate::grammar::Grammar::shipped(), r.get("content").and_then(Value::as_str).unwrap_or(""))
                .into_iter()
                .any(|b| crate::route::header::reply(crate::grammar::Grammar::shipped(), b).and_then(|t| t.pid) == Some(of))
    });
    if is_reply {
        Ok(())
    } else {
        Err(crate::REFUSALS.render("memory.keep_no_reply", &[("of", &of.to_string())]))
    }
}

/// APPEND rows to the memory store, then to the head cache (write-through). A row
/// without an id takes the kernel's next one. A `clear` restarts the head.
/// Returns the ids. TESTS: a pass writes as a step
/// ([`crate::steps`]).
#[cfg(any(test, feature = "test-support"))]
pub async fn save_history(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    new_rows: &[Value],
) -> MemResult<Vec<i64>> {
    let rows = rows_to_append(self_id, kernel, new_rows)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    store_call(self_id, kernel, append_payload(&rows)).await?;
    Ok(appended(self_id, kernel, rows))
}

/// The rows of an append as the store takes them: an id minted where none is given,
/// and WHEN it was written and BY WHOM in each row's `attributes`. A row over the cap is
/// the `Err`.
pub(crate) fn rows_to_append(
    self_id: &AgentId,
    kernel: &Kernel,
    new_rows: &[Value],
) -> MemResult<Vec<Map<String, Value>>> {
    let mut rows: Vec<Map<String, Value>> = Vec::with_capacity(new_rows.len());
    for t in new_rows {
        let mut r: Map<String, Value> = match t {
            Value::Object(m) => m
                .iter()
                .filter(|(k, _)| k.as_str() != "agent")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            other => {
                let mut m = Map::new();
                m.insert(
                    "content".to_string(),
                    Value::from(crate::helpers::shown(other)),
                );
                m
            }
        };
        if r.get("id").is_none_or(Value::is_null) {
            r.insert("id".to_string(), Value::from(kernel.mint_id()));
        }
        // WHEN it was written and BY WHOM (the agent whose chat it is, unless the
        // writer named the sender), on every row, in the row's `attributes` (merged
        // into what the writer already put there)
        let attrs = r
            .entry("attributes")
            .and_modify(|a| {
                if !a.is_object() {
                    *a = Value::Object(Map::new());
                }
            })
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(a) = attrs.as_object_mut() {
            let ts = a
                .entry("ts")
                .or_insert_with(|| Value::from(crate::helpers::now_secs()))
                .clone();
            // ITS UTC OFFSET (#766, 1.13), set once, here on append: a row that arrives
            // with one keeps it; none is stored when the C library cannot place `ts`
            if !a.contains_key(crate::row_attrs::UTC_OFFSET) {
                if let Some(off) = crate::row_attrs::offset_at(&ts) {
                    a.insert(crate::row_attrs::UTC_OFFSET.to_string(), off);
                }
            }
            a.entry("source")
                .or_insert_with(|| Value::from(self_id.as_str()));
        }
        crate::row_attrs::check_cap(self_id, &r).map_err(MemoryStoreError)?;
        rows.push(r);
    }
    Ok(rows)
}

/// The store's `append` of `rows`.
pub(crate) fn append_payload(rows: &[Map<String, Value>]) -> Value {
    json!({"type": "append", "rows": rows.iter().cloned().map(Value::Object).collect::<Vec<_>>()})
}

/// The store TOOK `rows`: each enters the head cache (once) and is announced to the
/// agent's watchers. Their ids.
pub(crate) fn appended(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    rows: Vec<Map<String, Value>>,
) -> Vec<i64> {
    let ids: Vec<i64> = rows
        .iter()
        .filter_map(|r| r.get("id").and_then(Value::as_i64))
        .collect();
    let m = mem(kernel);
    for r in rows {
        let mut stored = r;
        stored.insert("agent".to_string(), Value::from(self_id.0.clone()));
        let stored = Row::from(Value::Object(stored));
        {
            let mut heads = m.heads.lock().expect("heads poisoned");
            match heads.get_mut(&self_id.0) {
                Some(h) => take_in(h, &stored),
                // the read that makes the head may have begun before this row (#1356)
                None => {
                    let mut reading = m.reading.lock().expect("reading poisoned");
                    if let Some(r) = reading.get_mut(&self_id.0) {
                        r.late.push(stored.clone());
                    }
                }
            }
        }
        if !kind_of(&stored).is_some_and(|k| BOOKKEEPING.contains(&k)) {
            announce_row(self_id, kernel, &stored);
        }
    }
    ids
}

/// Purge a deleted agent's rows from its memory store ([`crate::verbs::on_delete`]),
/// unless the delete asked to `keep_memory`. ONE `prune` of every row the agent
/// owns, up to an id minted now: a row of an agent made again under this id has a later
/// one and stays (no `keep`: fold, view and bookkeeping rows go too; fold refs and the
/// text index follow in the store). It runs as KERNEL BOOKKEEPING on behalf of
/// the deleted agent (its key in the store), like the ledger prune: deleting is
/// already granted, the purge is its consequence, and no agent holds `prune` on
/// memory. Delete is not refusable: a store that is missing, already gone or
/// refuses is logged and the cascade goes on. The calls an agent made again under this id
/// makes to its store go out once the purge has ended ([`purging`]).
pub async fn purge(self_id: &AgentId, kernel: &Arc<Kernel>) {
    if fantastic_kernel::lifecycle::keep_memory(kernel, self_id) {
        return;
    }
    let Ok(sid) = store_of(self_id, kernel) else {
        return;
    };
    // the purge is its own task (#795): the cascade never waits for the store; its
    // answer is read when it comes
    let (me, k) = (self_id.clone(), kernel.clone());
    let payload = json!({"type": "prune", "before_id": kernel.mint_id()});
    let (out, ended) = tokio::sync::watch::channel(());
    let m = mem(kernel);
    let mut purges = m.purges.lock().expect("purges poisoned");
    purges.insert(self_id.0.clone(), ended);
    drop(purges);
    tokio::spawn(async move {
        if let Some(out) = k.bookkeeping_for(&sid, &me, payload).await {
            if let Err(e) = checked(&me, &sid, "prune", out) {
                fantastic_kernel::elog!("  [cascade] {me} memory purge failed: {e}");
            }
        }
        drop(out);
        // the ended ones go: this one, unless a later purge of the id took its place
        let mut purges = m.purges.lock().expect("purges poisoned");
        purges.retain(|_, p| p.has_changed().is_ok());
    });
}

/// THE PURGE OF THE ROWS AN AGENT DELETED UNDER THIS ID LEFT, while it is out ([`purge`]): its
/// end. An agent made again under the id starts clean (#1356): the store answers a read beside
/// the purge with the old rows, so the new agent's calls to it wait for this.
pub(crate) fn purging(
    self_id: &AgentId,
    kernel: &Kernel,
) -> Option<impl Future<Output = ()> + Send + 'static> {
    let m = mem(kernel);
    let mut purge = m
        .purges
        .lock()
        .expect("purges poisoned")
        .get(&self_id.0)
        .cloned()?;
    Some(async move {
        // nothing is ever sent: it answers when the sender is gone
        let _ = purge.changed().await;
    })
}

/// Drop a deleted agent's head, bodies and watchers on this kernel
/// ([`crate::verbs::on_delete`]).
pub fn forget(self_id: &AgentId, kernel: &Kernel) {
    forget_head(self_id, kernel);
    let m = mem(kernel);
    m.bodies.lock().expect("bodies poisoned").remove(&self_id.0);
    m.dropped
        .lock()
        .expect("dropped poisoned")
        .remove(&self_id.0);
    m.watchers
        .lock()
        .expect("watchers poisoned")
        .remove(&self_id.0);
}

/// Drop this agent's head cache — a new incarnation reads its
/// store afresh (`boot`). What a whole read now out brings is no head either ([`WholeRead`]).
/// Bodies are this run's only and stay.
pub fn forget_head(self_id: &AgentId, kernel: &Kernel) {
    let m = mem(kernel);
    let mut heads = m.heads.lock().expect("heads poisoned");
    heads.remove(&self_id.0);
    let mut reading = m.reading.lock().expect("reading poisoned");
    reading.remove(&self_id.0);
}

/// The most bytes of held reply bodies ONE agent keeps in RAM (the total length of the
/// held texts). Past it the OLDEST bodies are dropped first.
pub const HELD_BODIES_CAP: usize = 64 * 1024 * 1024;

/// A reply too big to hand the model as a message: kept IN RAM under its pid (never
/// persisted); the model is handed its digest + `origin` line. The agent's held bodies
/// stay within [`HELD_BODIES_CAP`]: the oldest go first, and their pids are remembered as
/// dropped ([`dropped`]). Returns false when the body alone is over the cap (not held).
pub fn store_reply(self_id: &AgentId, kernel: &Kernel, pid: i64, body: &str) -> bool {
    if body.len() > HELD_BODIES_CAP {
        return false;
    }
    let m = mem(kernel);
    let mut all = m.bodies.lock().expect("bodies poisoned");
    let list = all.entry(self_id.0.clone()).or_default();
    // a body stored again is the newest, so the eviction below never takes it
    list.retain(|(p, _)| *p != pid);
    list.push((pid, body.to_string()));
    let mut total: usize = list.iter().map(|(_, t)| t.len()).sum();
    let mut gone = Vec::new();
    while total > HELD_BODIES_CAP {
        let (p, t) = list.remove(0);
        total -= t.len();
        gone.push(p);
    }
    let mut dropped = m.dropped.lock().expect("dropped poisoned");
    let set = dropped.entry(self_id.0.clone()).or_default();
    set.remove(&pid);
    set.extend(gone);
    true
}

/// Whether the body held under `pid` was dropped for the cap ([`HELD_BODIES_CAP`]).
#[must_use]
pub fn dropped(self_id: &AgentId, kernel: &Kernel, pid: i64) -> bool {
    mem(kernel)
        .dropped
        .lock()
        .expect("dropped poisoned")
        .get(&self_id.0)
        .is_some_and(|s| s.contains(&pid))
}

/// Every body held this run for this agent, `(pid, text)` in arrival order.
#[must_use]
pub fn bodies(self_id: &AgentId, kernel: &Kernel) -> Vec<(i64, String)> {
    mem(kernel)
        .bodies
        .lock()
        .expect("bodies poisoned")
        .get(&self_id.0)
        .cloned()
        .unwrap_or_default()
}

/// The agent's STATE: the ordered ids it sees, each at a resolution — a `view`
/// row in its memory store; the newest one in the head is current.
///
/// `folds`: the fold rows this view shows that are not stored yet, each under its
/// provisional id ([`crate::folds::provisional_id`]). They and the view row are ONE
/// store append, folds first: a crash leaves both or neither (#766 RS5). Their ids are
/// minted HERE, in fold order, right before that append, and every provisional id is
/// rewritten to its minted one in the folds (`id`, `parent`, `refs`, the head of
/// `content`) and in the view's `ids` ([`crate::folds::remap_ids`]): a row appended
/// while a summarizer ran has a lower id than the folds, and the store's id order after
/// a restart is the order before the stop (#766, fold id order). Returns the map
/// (provisional -> minted), for the caller's own copies of the rows. TESTS: a pass
/// writes its view as a step ([`crate::steps::save_view`]).
#[cfg(any(test, feature = "test-support"))]
pub async fn save_view(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
    folds: &[Value],
    ids: &[Value],
    budget: i64,
    why: &str,
) -> MemResult<std::collections::BTreeMap<i64, i64>> {
    let (rows, map) = view_rows(kernel, folds, ids, budget, why);
    save_history(self_id, kernel, &rows).await?;
    Ok(map)
}

/// The rows of a [`save_view`] append — the folds, then the view row — with their ids
/// minted, and the map (provisional -> minted).
pub(crate) fn view_rows(
    kernel: &Kernel,
    folds: &[Value],
    ids: &[Value],
    budget: i64,
    why: &str,
) -> (Vec<Value>, std::collections::BTreeMap<i64, i64>) {
    let map: std::collections::BTreeMap<i64, i64> = folds
        .iter()
        .filter_map(crate::folds::row_id)
        .filter(|id| *id < 0)
        .map(|id| (id, kernel.mint_id()))
        .collect();
    let mut rows = folds.to_vec();
    rows.push(json!({
        "kind": "view",
        "ts": crate::helpers::now_secs(),
        "budget": budget,
        "why": why,
        "ids": ids,
    }));
    for r in &mut rows {
        crate::folds::remap_ids(r, &map);
    }
    (rows, map)
}

/// TESTS: the current view doc, when one has been written and carries an `ids` list.
/// Load the stored view.
#[cfg(any(test, feature = "test-support"))]
pub async fn load_view(
    self_id: &AgentId,
    kernel: &Arc<Kernel>,
) -> MemResult<Option<Map<String, Value>>> {
    Ok(view_in(&head(self_id, kernel).await?))
}

/// The current view doc among the head's `rows` ([`load_view`]): the newest `view` row,
/// when it carries an `ids` list.
pub(crate) fn view_in<R: AsRow>(rows: &[R]) -> Option<Map<String, Value>> {
    values(rows)
        .rev()
        .find(|r| kind_of(r) == Some("view"))?
        .as_object()
        .filter(|m| m.get("ids").is_some_and(Value::is_array))
        .cloned()
}

/// The current view doc in the head cache, read by a pass after its history step
/// loaded the head ([`view_in`]); `None` when no head is cached.
pub(crate) fn cached_view(self_id: &AgentId, kernel: &Kernel) -> Option<Map<String, Value>> {
    view_in(&cached_head(self_id, kernel)?)
}

// ROW EVENT WATCHERS — the kernel holds no rows, so this agent announces its own:
// `watchers[agent] = [(watcher id, wants bodies)]`, registered by the `watch` verb
// (the agent's own gate decides who may call it); a watcher whose inbox is gone is
// dropped.

/// A content-free digest of one row — `{id, kind, role, bytes}`, and the row's
/// `attributes.cost` as `cost` when it carries one (an assistant row's pass cost and the
/// chat's running cost, #970).
#[must_use]
pub fn row_digest(row: &Value) -> Value {
    let text = match row.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => py_json_dumps(other, true, None),
        None => "null".to_string(),
    };
    let kind = match row.get("kind") {
        Some(k) if !k.is_null() => k.clone(),
        _ => row.get("role").cloned().unwrap_or(Value::Null),
    };
    let mut d = Map::new();
    d.insert(
        "id".to_string(),
        row.get("id").cloned().unwrap_or(Value::Null),
    );
    d.insert("kind".to_string(), kind);
    d.insert(
        "role".to_string(),
        row.get("role").cloned().unwrap_or(Value::Null),
    );
    d.insert("bytes".to_string(), Value::from(text.chars().count()));
    if let Some(cost) = row.get("attributes").and_then(|a| a.get("cost")) {
        d.insert("cost".to_string(), cost.clone());
    }
    Value::Object(d)
}

/// Register `watcher` for this agent's row events: the watch bookkeeping.
pub fn add_watcher(self_id: &AgentId, kernel: &Kernel, watcher: &str, body: bool) {
    let m = mem(kernel);
    let mut ws = m.watchers.lock().expect("watchers poisoned");
    let list = ws.entry(self_id.0.clone()).or_default();
    match list.iter_mut().find(|(w, _)| w == watcher) {
        Some(slot) => slot.1 = body,
        None => list.push((watcher.to_string(), body)),
    }
}

/// Stop announcing to `watcher`.
pub fn remove_watcher(self_id: &AgentId, kernel: &Kernel, watcher: &str) {
    let m = mem(kernel);
    let mut ws = m.watchers.lock().expect("watchers poisoned");
    if let Some(list) = ws.get_mut(&self_id.0) {
        list.retain(|(w, _)| w != watcher);
    }
}

/// Put the row event in every watcher's inbox: a content-free digest, plus the
/// content for a `body:true` watcher.
pub fn announce_row(self_id: &AgentId, kernel: &Arc<Kernel>, row: &Value) {
    let m = mem(kernel);
    let list = match m
        .watchers
        .lock()
        .expect("watchers poisoned")
        .get(&self_id.0)
    {
        Some(l) if !l.is_empty() => l.clone(),
        _ => return,
    };
    let mut gone: Vec<String> = Vec::new();
    for (wid, body) in list {
        let Some(q) = kernel
            .inboxes
            .get(&AgentId::from(wid.as_str()))
            .map(|e| e.clone())
        else {
            gone.push(wid);
            continue;
        };
        let mut digest = row_digest(row);
        if body {
            if let Some(d) = digest.as_object_mut() {
                d.insert(
                    "content".to_string(),
                    row.get("content").cloned().unwrap_or(Value::Null),
                );
            }
        }
        let mut ev = Map::new();
        ev.insert("type".to_string(), Value::from("row"));
        ev.insert("source".to_string(), Value::from(self_id.0.clone()));
        ev.insert("row".to_string(), digest);
        q.send(fantastic_kernel::inbox::InboxItem::text(Value::Object(ev)));
    }
    if !gone.is_empty() {
        let mut ws = m.watchers.lock().expect("watchers poisoned");
        if let Some(l) = ws.get_mut(&self_id.0) {
            l.retain(|(w, _)| !gone.contains(w));
        }
    }
}
