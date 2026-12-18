//! The execution-row table's contract —
//! (the tail, the id counter's block reservation) at the table level.

use super::*;
use serde_json::json;

fn row(kind: &str) -> Row {
    json!({"kind": kind}).as_object().unwrap().clone()
}

fn aid(s: &str) -> AgentId {
    AgentId::from(s)
}

#[test]
fn ids_come_from_one_counter_starting_at_one() {
    let s = RowStore::new();
    assert_eq!(s.next_id(), 1);
    assert_eq!(s.mint().0, 1);
    assert_eq!(s.mint().0, 2);
    // A put with no id takes the next one — the SAME counter, not a second.
    assert_eq!(s.put(&aid("ai"), row("call")).unwrap().0, 3);
    assert_eq!(s.next_id(), 4);
}

#[test]
fn a_pre_minted_id_is_accepted_and_anything_else_refused() {
    let s = RowStore::new();
    let reserved = s.mint().0; // 1
    let _ = s.mint(); // 2
    let mut r = row("call");
    r.insert("id".to_string(), json!(reserved));
    assert_eq!(s.put(&aid("ai"), r.clone()).unwrap().0, reserved);
    assert!(s.put(&aid("ai"), r).unwrap_err().contains("pre-minted"));
    for bad in [json!(0), json!(-1), json!(99), json!(true), json!("7")] {
        let mut r = row("call");
        r.insert("id".to_string(), bad.clone());
        assert!(s.put(&aid("ai"), r).is_err(), "{bad} must be refused");
    }
}

#[test]
fn every_row_carries_its_agent_and_a_timestamp() {
    let s = RowStore::new();
    let (id, _) = s.put(&aid("ai"), row("call")).unwrap();
    let got = s.get_one(id).unwrap();
    assert_eq!(got["agent"], json!("ai"));
    assert_eq!(got["id"], json!(id));
    assert!(got["ts"].is_number());
}

#[test]
fn a_flushed_row_leaves_ram() {
    let s = RowStore::new();
    let (a, _) = s.put(&aid("ai"), row("call")).unwrap();
    let (b, _) = s.put(&aid("ai"), row("settle")).unwrap();
    assert_eq!(s.ids(), vec![a, b]);
    assert!(s.remove_many(&[a]).is_empty(), "no settle waited for it");
    assert!(!s.contains(a));
    assert_eq!(s.ids(), vec![b]);
    // a stamp on a flushed row edits nothing
    s.stamp_outcome(a, row("x"));
    assert!(s.get_one(a).is_none());
}

#[test]
fn the_first_mint_reserves_a_block_and_the_bound_is_reported() {
    let s = RowStore::new();
    // A never-loaded table reserves on its first mint.
    let (n, bound) = s.mint();
    assert_eq!(n, 1);
    assert_eq!(bound, Some(1 + ID_BLOCK));
    for _ in 0..(ID_BLOCK / 2 - 1) {
        assert_eq!(s.mint().1, None, "inside the first half of the block: nothing to persist");
    }
    // the next block is reserved while half of this one is still unspent
    let (n, bound) = s.mint();
    assert_eq!(n, 1 + ID_BLOCK / 2);
    assert_eq!(bound, Some(1 + 2 * ID_BLOCK), "half a block left reserves the next");
    assert!(n < 1 + ID_BLOCK, "no id of the new block is handed out yet");
}

#[test]
fn restore_resumes_at_the_persisted_bound_and_never_lowers() {
    let s = RowStore::new();
    s.restore_counter(Some(5000));
    assert_eq!(s.next_id(), 5000);
    assert_eq!(s.id_reserved(), 5000 + ID_BLOCK);
    s.restore_counter(Some(10));
    assert_eq!(s.next_id(), 5000, "never lowered");
    let t = RowStore::new();
    t.restore_counter(None);
    assert_eq!(
        t.id_reserved(),
        1 + ID_BLOCK,
        "no bound: the first block in memory"
    );
}

/// A kernel for the tail tests: the tail reaches its table, and the store a catch-up
/// reads, through the kernel.
fn kernel() -> Arc<Kernel> {
    Arc::new(Kernel::new())
}

#[tokio::test]
async fn the_tail_replays_above_the_cursor_then_follows_live() {
    let k = kernel();
    let s = &k.rows;
    let (a, _) = s.put(&aid("probe"), row("call")).unwrap();
    let (b, _) = s.put(&aid("probe"), row("call")).unwrap();
    let mut tail = k.tail_rows(a);
    let (c, _) = s.put(&aid("probe"), row("call")).unwrap();
    let (d, _) = s.put(&aid("other"), row("call")).unwrap();
    let mut got = Vec::new();
    for _ in 0..3 {
        got.push(tail.recv_row().await.unwrap().0);
    }
    assert_eq!(got, vec![b, c, d], "replay (> after) then live, once each");
}

#[tokio::test]
async fn a_dropped_tail_is_pruned() {
    let k = kernel();
    let s = &k.rows;
    let tail = k.tail_rows(0);
    assert_eq!(s.tail_count(), 1);
    drop(tail);
    let _ = s.put(&aid("a"), row("call")).unwrap();
    assert_eq!(s.tail_count(), 0, "a consumer that stopped is dropped");
}

#[tokio::test]
async fn a_row_flushed_before_the_tail_reads_it_is_still_delivered() {
    let k = kernel();
    let s = &k.rows;
    let mut tail = k.tail_rows(0);
    let ids: Vec<i64> = (0..5).map(|_| s.put(&aid("probe"), row("call")).unwrap().0).collect();
    for id in &ids {
        s.remove_many(&[*id]);
    }
    let mut got = Vec::new();
    for _ in 0..5 {
        let (id, r) = tail.recv_row().await.unwrap();
        assert_eq!(r.get("id").and_then(|v| v.as_i64()), Some(id));
        got.push(id);
    }
    assert_eq!(got, ids, "N appended, flushed, then drained: N rows");
}

#[tokio::test]
async fn every_tail_shares_the_held_row_and_none_copies_it() {
    let k = kernel();
    let s = &k.rows;
    let mut tails: Vec<RowTail> = (0..3).map(|_| k.tail_rows(0)).collect();
    let (id, _) = s.put(&aid("probe"), row("call")).unwrap();
    let held = Arc::clone(s.lock().rows.get(&id).unwrap());
    // the table, this test and the three tails hold ONE row: no tail made a copy
    assert_eq!(Arc::strong_count(&held), 5);
    // flushed out of RAM before any tail read it: the tails still hold that one row
    s.remove_many(&[id]);
    assert_eq!(Arc::strong_count(&held), 4);
    let want = held.render(id);
    for t in &mut tails {
        assert_eq!(t.recv_row().await.unwrap(), (id, want.clone()));
    }
    // read by every tail: nothing of it is left but this test's own handle
    assert_eq!(Arc::strong_count(&held), 1);
}

/// #860: a reader that stops reading holds at most [`TAIL_BOUND`] rows: past it the tail
/// is LAGGING and is sent nothing, so the rows the flusher takes out of RAM are freed.
/// Every put returns at once: no writer waits for it.
#[tokio::test]
async fn a_stuck_reader_holds_at_most_the_bound_and_no_writer_waits() {
    let k = kernel();
    let s = &k.rows;
    let _stuck = k.tail_rows(0);
    let n = 5 * TAIL_BOUND;
    for _ in 0..n {
        s.put(&aid("probe"), row("call")).unwrap();
    }
    assert_eq!(s.tail_backlog(), vec![(TAIL_BOUND, true)], "the channel is full and the tail lags");
    let held: Vec<(i64, std::sync::Weak<Held>)> =
        s.batch().into_iter().map(|(id, h)| (id, Arc::downgrade(&h))).collect();
    assert_eq!(held.len(), n);
    let ids: Vec<i64> = held.iter().map(|(id, _)| *id).collect();
    s.remove_many(&ids);
    let alive = held.iter().filter(|(_, w)| w.strong_count() > 0).count();
    assert_eq!(alive, TAIL_BOUND, "out of RAM, only the rows in the stuck tail's channel are kept");
}

/// #860: a lagging reader catches up. It reads what its channel holds, then the rows it
/// was not sent (here still in RAM), in id order, once each, then follows the puts again.
#[tokio::test]
async fn a_lagging_reader_gets_every_row_in_order_after_catching_up() {
    let k = kernel();
    let s = &k.rows;
    let mut tail = k.tail_rows(0);
    let put: Vec<i64> = (0..3 * TAIL_BOUND + 7).map(|_| s.put(&aid("probe"), row("call")).unwrap().0).collect();
    assert_eq!(s.tail_backlog(), vec![(TAIL_BOUND, true)]);
    let mut got = Vec::with_capacity(put.len());
    for _ in 0..put.len() {
        let (id, r) = tail.recv_row().await.unwrap();
        assert_eq!(r.get("id").and_then(Value::as_i64), Some(id));
        got.push(id);
    }
    assert_eq!(got, put, "every row, in order, once");
    assert_eq!(s.tail_backlog(), vec![(0, false)], "caught up: no longer lagging");
    let (live, _) = s.put(&aid("probe"), row("call")).unwrap();
    assert_eq!(tail.recv_row().await.unwrap().0, live, "the puts are sent to it again");
}

// ─── typed rows render the bytes an open row had ────────────────────────────

/// What `put` made of an open row before rows were typed: its own keys, then
/// `id` (where it stood, else last), `agent`, `ts`; a stamp inserted after.
fn as_put(mut row: Row, id: i64, agent: &str, ts: f64, stamps: &[Row]) -> Row {
    row.insert("id".into(), Value::Null);
    row.insert("agent".into(), json!(agent));
    row.entry("ts".to_string()).or_insert_with(|| Value::from(ts));
    row.insert("id".into(), json!(id));
    for st in stamps {
        for (k, v) in st {
            row.insert(k.clone(), v.clone());
        }
    }
    row
}

fn dumps(row: &Row) -> String {
    fantastic_bundle::py_json_dumps(&Value::Object(row.clone()), true, None)
}

fn ts_of(s: &RowStore, id: i64) -> f64 {
    s.get_one(id).unwrap()["ts"].as_f64().unwrap()
}

#[test]
fn a_typed_call_row_renders_the_open_row_byte_for_byte() {
    for (name, secret, parent, caller, reply_to) in [
        (None, None, None, None, None),
        (Some("job"), Some(vec!["key".to_string(), "a.b".to_string()]), Some(7), Some("hub"), Some("hub")),
    ] {
        let s = RowStore::new();
        let id = s.mint().0;
        let payload = json!({"type": "ping", "n": 1.5, "nested": {"z": [1, "two", null]}});
        let call = CallRow {
            verb: json!("ping"),
            parent,
            caller: caller.map(str::to_string),
            payload: std::sync::Arc::new(payload.clone()),
            named: name.is_some(),
            reply_to: reply_to.map(str::to_string),
            retries: 2,
            attempts: 1,
            timeout: json!(30),
            name: name.map(str::to_string),
            secret: secret.clone(),
            outcome: None,
        };
        s.put_exec(&aid("t0"), Some(id), ExecRow::Call(Box::new(call)), None).unwrap();
        s.stamp_attempts(id, 2);
        let outcome = json!({"status": "failed", "error": "boom", "reason": "r"}).as_object().unwrap().clone();
        s.stamp_outcome(id, outcome.clone());
        // the row as the launch built it, and as `put` and the stamps completed it
        let mut old = Map::new();
        old.insert("id".into(), json!(id));
        old.insert("kind".into(), json!("call"));
        old.insert("verb".into(), json!("ping"));
        old.insert("parent".into(), Value::from(parent));
        old.insert("caller".into(), Value::from(caller));
        old.insert("payload".into(), payload);
        old.insert("named".into(), json!(name.is_some()));
        old.insert("reply_to".into(), Value::from(reply_to));
        old.insert("retries".into(), json!(2u32));
        old.insert("attempts".into(), json!(1));
        old.insert("timeout".into(), json!(30));
        if let Some(n) = name {
            old.insert("name".into(), json!(n));
        }
        if let Some(m) = &secret {
            old.insert("secret".into(), json!(m));
        }
        let mut attempts = Map::new();
        attempts.insert("attempts".into(), json!(2u32));
        let mut stamped = Map::new();
        stamped.insert("outcome".into(), Value::Object(outcome));
        let want = as_put(old, id, "t0", ts_of(&s, id), &[attempts, stamped]);
        assert_eq!(dumps(&s.get_one(id).unwrap()), dumps(&want));
    }
}

#[test]
fn typed_settle_and_delivered_rows_render_the_open_rows_byte_for_byte() {
    let s = RowStore::new();
    let outcome = json!({"status": "completed", "bytes": 12});
    let (sid, ..) = s
        .put_exec(
            &aid("kernel_state"),
            None,
            ExecRow::Settle(SettleRow { parent: 5, settled: "t1".into(), outcome: outcome.clone(), attempts: 3 }),
            None,
        )
        .unwrap();
    let mut old = Map::new();
    old.insert("kind".into(), json!("settle"));
    old.insert("parent".into(), json!(5));
    old.insert("settled".into(), json!("t1"));
    old.insert("outcome".into(), outcome);
    old.insert("attempts".into(), json!(3u32));
    let want = as_put(old, sid, "kernel_state", ts_of(&s, sid), &[]);
    assert_eq!(dumps(&s.get_one(sid).unwrap()), dumps(&want));

    let (did, ..) = s
        .put_exec(&aid("kernel_state"), None, ExecRow::Delivered { parent: 5, settle: sid }, None)
        .unwrap();
    let mut old = Map::new();
    old.insert("kind".into(), json!("delivered"));
    old.insert("parent".into(), json!(5));
    old.insert("settle".into(), json!(sid));
    let want = as_put(old, did, "kernel_state", ts_of(&s, did), &[]);
    assert_eq!(dumps(&s.get_one(did).unwrap()), dumps(&want));
}

#[test]
fn an_open_row_renders_as_put_made_it() {
    let s = RowStore::new();
    let pre = s.mint().0;
    let given = json!({"kind": "task", "id": pre, "verb": "x", "agent": "first", "ts": 1.25})
        .as_object()
        .unwrap()
        .clone();
    s.put(&aid("ai"), given.clone()).unwrap();
    let want = as_put(given, pre, "ai", 0.0, &[]);
    assert_eq!(dumps(&s.get_one(pre).unwrap()), dumps(&want));
}

/// #851: a settle waiting for the store is handed back by the flush that wrote
/// its row — in settle-row id order — and only by it.
#[test]
fn waiting_settles_come_back_with_their_rows_in_id_order() {
    let s = RowStore::new();
    let mut rx = Vec::new();
    let mut ids = Vec::new();
    for exec in [7, 3, 9] {
        let (done, stored) = tokio::sync::oneshot::channel();
        let (id, _) = s
            .put_exec(&aid("kernel_state"), None, ExecRow::Open(row("settle")), Some(Release { exec, settle: true, done }))
            .unwrap();
        ids.push(id);
        rx.push(stored);
    }
    let other = s.put(&aid("t"), row("call")).unwrap().0;
    assert_eq!(s.waiting(), 3);
    // a flush of rows that hold no waiter releases nothing
    assert!(s.remove_many(&[other]).is_empty());
    let released = s.remove_many(&[ids[0], ids[2]]);
    assert_eq!(released.iter().map(|(_, r)| r.exec).collect::<Vec<_>>(), vec![7, 9]);
    assert_eq!(s.waiting(), 1);
    let released = s.remove_many(&[ids[1]]);
    assert_eq!(released.iter().map(|(_, r)| r.exec).collect::<Vec<_>>(), vec![3]);
    assert_eq!(s.waiting(), 0);
}

#[test]
fn len_and_is_empty_follow_the_rows_held() {
    let s = RowStore::new();
    assert!(s.is_empty());
    assert_eq!(s.len(), 0);
    s.put(&aid("ai"), row("call")).unwrap();
    s.put(&aid("ai"), row("call")).unwrap();
    assert!(!s.is_empty());
    assert_eq!(s.len(), 2);
}
