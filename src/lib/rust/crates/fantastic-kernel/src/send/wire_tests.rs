//! The kernel's answers as they leave it: the call gate's refusals (JSON shape,
//! `reason`, `arg`, byte-identical unknown answer) and the secret marks (which
//! bytes the handler, the record, the rows, the state stream and a watcher's
//! mirror get). Each test drives the kernel path every wire face dispatches
//! through: a send item, as the operator or as an agent.

use crate::agent::{Agent, AgentId};
use crate::outcome::Item;
use crate::test_support::{as_agent, send_settled};
use crate::Kernel;
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

crate::stand_in_verbs!(wire_verbs {
    PingV "ping" {},
    WriteV "write" { path: String, bytes: serde_json::Value },
});

/// Answers `ping` and `write`, and keeps every payload it was handed, as sent.
struct WireBundle {
    got: Arc<Mutex<Vec<Value>>>,
}

#[async_trait]
impl crate::Handler for WireBundle {
    type Call = wire_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "wire"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        wire_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<crate::Reply, crate::bundle::BundleError> {
        let p = call.payload();
        self.got.lock().expect("got").push(p.clone());
        Ok(Some(json!({"ok": p["type"]})))
    }
}

/// A rooted kernel with `wire.tools` registered; the payloads its handlers got.
fn wire_kernel() -> (Arc<Kernel>, Arc<Mutex<Vec<Value>>>, tempfile::TempDir) {
    let tmp = tempfile::TempDir::new().unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let mut kernel = Kernel::new();
    kernel.bundles.register(
        "wire.tools",
        WireBundle {
            got: Arc::clone(&got),
        },
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().to_path_buf(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    (kernel, got, tmp)
}

/// The operator's `payload` to `target`, settled.
async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

/// `payload` to `target`, sent as `agent`.
async fn send_as(k: &Arc<Kernel>, agent: &str, target: &str, payload: Value) -> Value {
    let k = Arc::clone(k);
    let t = AgentId::from(target);
    as_agent(AgentId::from(agent), async move {
        send_settled(&k, vec![Item::new(t, payload)])
            .await
            .remove(0)
            .result
    })
    .await
}

/// The operator creates `id` under `parent`, holding `can` (none when null).
async fn make(k: &Arc<Kernel>, parent: &str, id: &str, can: Value) {
    let mut p = json!({"type": "create_agent", "parent_id": parent, "handler_module": "wire.tools", "id": id});
    if !can.is_null() {
        p["can"] = can;
    }
    let r = op(k, "kernel", p).await;
    assert_eq!(r["id"], json!(id), "{r}");
}

fn meta(k: &Kernel, id: &str) -> Map<String, Value> {
    k.resolve_target(id).expect("agent").record().meta
}

fn can_of(k: &Kernel, id: &str) -> Value {
    meta(k, id).get("can").cloned().unwrap_or(Value::Null)
}

/// `update_agent` of `id`'s whole `can`, sent as `writer`.
async fn write_can(k: &Arc<Kernel>, writer: &str, id: &str, can: Value) -> Value {
    send_as(
        k,
        writer,
        "kernel",
        json!({"type": "update_agent", "id": id, "can": can}),
    )
    .await
}

fn call(verbs: &[&str]) -> Value {
    json!({"call": verbs})
}

fn all() -> Value {
    json!({"call": ["*"]})
}

/// The refusal `caller` gets on a `target` it holds nothing on: the answer for a
/// missing id, its text naming the ids the caller's own lines reach (#1292).
fn unknown(k: &Kernel, caller: &str, target: &str) -> Value {
    k.unknown_to(Some(&AgentId::from(caller)), target)
}

fn is_not_allowed(r: &Value, arg: &str) -> bool {
    r["reason"] == "not_allowed" && r["arg"] == arg
}

/// The tree of the gate probe: the root, the leg `rest` (a reflect line on the root,
/// which reaches `records` in the root's tree, and update lines on `a` and `b`), `a` and `b` under `rest`, `c` under `a`,
/// and `records` under the root.
async fn gate_tree() -> (Arc<Kernel>, tempfile::TempDir) {
    let (k, _got, tmp) = wire_kernel();
    make(&k, "kernel", "records", Value::Null).await;
    // the leg's written lines: reflect on the root's tree, and an update line on each child
    // (a write of `can` is checked against what the writer holds in lines, not position)
    make(
        &k,
        "kernel",
        "rest",
        json!({"kernel_state": call(&["reflect"]), "a": {"update": ["*"]}, "b": {"update": ["*"]}}),
    )
    .await;
    for (id, parent) in [("a", "rest"), ("b", "rest"), ("c", "a")] {
        make(&k, parent, id, Value::Null).await;
        assert_eq!(
            can_of(&k, id),
            Value::Null,
            "a new agent holds no lines: {id}"
        );
    }
    (k, tmp)
}

#[tokio::test]
async fn one_line_on_the_caller_decides_and_the_target_keeps_no_list() {
    let (k, _t) = gate_tree().await;
    let r = send_as(&k, "a", "a", json!({"type": "reflect"})).await;
    assert_eq!(r["id"], "a", "own tree: {r}");
    // no line: the answer for a missing id, byte for byte
    let denied = send_as(&k, "a", "b", json!({"type": "reflect"})).await;
    assert_eq!(denied, unknown(&k, "a", "b"));
    let missing = send_as(&k, "a", "no_such_id", json!({"type": "reflect"})).await;
    assert_eq!(missing, unknown(&k, "a", "no_such_id"));
    assert!(
        denied.get("side").is_none() && denied.get("agents").is_none(),
        "{denied}"
    );
    let b_before = meta(&k, "b");
    holds(&k, "a", json!({"b": call(&["reflect"])}));
    let r = send_as(&k, "a", "b", json!({"type": "reflect"})).await;
    assert_eq!(r["id"], "b", "{r}");
    assert_eq!(
        meta(&k, "b"),
        b_before,
        "the target's record is unchanged by a line on the caller"
    );
    // one-way
    let r = send_as(&k, "b", "a", json!({"type": "reflect"})).await;
    assert_eq!(r, unknown(&k, "b", "a"));
}

/// The operator's hand writes `can` on `id` (every line replaced).
fn holds(k: &Arc<Kernel>, id: &str, can: Value) {
    let can = can.as_object().cloned().unwrap_or_default();
    k.edit_can(&AgentId::from(id), |c, _| {
        *c = can.clone();
        Ok(true)
    })
    .expect("agent exists");
}

#[tokio::test]
async fn the_levels_cover_verbs_and_a_verb_its_line_lacks_is_named() {
    let (k, _t) = gate_tree().await;
    holds(&k, "a", json!({"b": call(&["reflect"])}));
    let r = send_as(&k, "a", "b", json!({"type": "ping"})).await;
    assert!(is_not_allowed(&r, "ping"), "{r}");
    assert_eq!(r["error"], "'a' holds no call 'ping' on 'b'", "{r}");
    holds(&k, "a", json!({"b": all()}));
    assert_eq!(
        send_as(&k, "a", "b", json!({"type": "ping"})).await,
        json!({"ok": "ping"})
    );
    holds(&k, "a", json!({"b": {"update": []}}));
    assert_eq!(
        send_as(&k, "a", "b", json!({"type": "ping"})).await,
        json!({"ok": "ping"})
    );
}

#[tokio::test]
async fn position_parent_siblings_and_lines_that_reach_a_tree() {
    let (k, _t) = gate_tree().await;
    // position: an own-tree target needs no line
    assert_eq!(
        send_as(&k, "a", "c", json!({"type": "ping"})).await,
        json!({"ok": "ping"})
    );
    // the parent is not in the child's tree
    assert_eq!(
        send_as(&k, "c", "a", json!({"type": "ping"})).await,
        unknown(&k, "c", "a")
    );
    holds(&k, "c", json!({"$parent": call(&["ping"])}));
    assert_eq!(
        send_as(&k, "c", "a", json!({"type": "ping"})).await,
        json!({"ok": "ping"})
    );
    // reflect passes on any hold
    assert_eq!(
        send_as(&k, "c", "a", json!({"type": "reflect"})).await["id"],
        "a"
    );
    // a sibling's child
    assert_eq!(
        send_as(&k, "b", "c", json!({"type": "reflect"})).await,
        unknown(&k, "b", "c")
    );
    holds(&k, "b", json!({"a": call(&["reflect"])}));
    assert_eq!(
        send_as(&k, "b", "c", json!({"type": "reflect"})).await["id"],
        "c"
    );
}

#[tokio::test]
async fn the_writer_subset_and_the_cap_refuse_a_hand_out_the_writer_cannot_make() {
    let (k, _t) = gate_tree().await;
    holds(&k, "b", json!({"a": call(&["reflect"])}));
    // `rest` holds only reflect on `records` (through its line on the root)
    let r = write_can(&k, "rest", "c", json!({"records": all()})).await;
    assert!(is_not_allowed(&r, "can"), "{r}");
    // `a` (an ancestor of c) holds no line on `records`: the cap
    let r = write_can(&k, "rest", "c", json!({"records": call(&["reflect"])})).await;
    assert!(is_not_allowed(&r, "can"), "{r}");
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.contains("'a' holds no line on 'records'")),
        "{r}"
    );
    assert_eq!(
        send_as(&k, "c", "records", json!({"type": "reflect"})).await,
        unknown(&k, "c", "records")
    );
    holds(&k, "a", json!({"records": call(&["reflect"])}));
    let r = write_can(&k, "rest", "c", json!({"records": call(&["reflect"])})).await;
    assert_eq!(r["updated"], true, "{r}");
    assert_eq!(
        send_as(&k, "c", "records", json!({"type": "reflect"})).await["id"],
        "records"
    );
}

#[tokio::test]
async fn the_leg_agent_is_named_the_verb_or_create_part_its_lines_lack() {
    let (k, _t) = gate_tree().await;
    let r = send_as(&k, "rest", "records", json!({"type": "ping"})).await;
    assert!(is_not_allowed(&r, "ping"), "a reflect line only: {r}");
    let r = send_as(
        &k,
        "rest",
        "kernel",
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": "x", "handler_module": "wire.tools"}),
    )
    .await;
    assert!(is_not_allowed(&r, "handler_module"), "{r}");
    assert!(!k.exists("x"));
}

#[tokio::test]
async fn nothing_writes_upward() {
    let (k, _t) = gate_tree().await;
    holds(&k, "a", json!({"records": call(&["reflect"])}));
    let before = can_of(&k, "a");
    let r = write_can(&k, "a", "a", json!({"records": all()})).await;
    assert!(is_not_allowed(&r, "can"), "own can via the root: {r}");
    let r = send_as(
        &k,
        "a",
        "a",
        json!({"type": "update_agent", "id": "a", "can": {"records": all()}}),
    )
    .await;
    assert_eq!(r["reason"], "not_here", "sent to itself: {r}");
    assert_ne!(r["updated"], true, "{r}");
    assert_eq!(can_of(&k, "a"), before);
    let r = send_as(
        &k,
        "a",
        "kernel",
        json!({"type": "update_agent", "id": "rest", "description": "x"}),
    )
    .await;
    assert_eq!(r, unknown(&k, "a", "rest"), "the parent's record");
}

#[tokio::test]
async fn a_line_is_checked_at_the_write() {
    let (k, _t) = gate_tree().await;
    for (can, text, reason) in [
        (json!({"$bogus": all()}), None, "invalid_meta"),
        (json!({"*": all()}), None, "invalid_meta"),
        (json!({"b2": 5}), None, "bad_arg"),
        (json!({"a": {"call": "x"}}), None, "bad_arg"),
        (json!({"a": {"call": ["x"], "update": []}}), None, "bad_arg"),
        (json!({"$parent": {"update": []}}), None, "invalid_meta"),
        (json!({"g1|x": all()}), Some("peer target"), "invalid_meta"),
    ] {
        let before = can_of(&k, "b");
        let r = write_can(&k, "rest", "b", can.clone()).await;
        assert_eq!(r["reason"], reason, "{can}: {r}");
        if let Some(t) = text {
            assert!(r["error"].as_str().unwrap_or("").contains(t), "{can}: {r}");
        }
        assert_eq!(can_of(&k, "b"), before, "{can}");
    }
    let r = write_can(&k, "rest", "b", json!({"nobody_here": all()})).await;
    assert_eq!(r, unknown(&k, "rest", "nobody_here"));
}

/// A delete the caller's lines do not hold is named in the kernel texts' words
/// (`gate.lacks`, `gate.lacks.delete`, `gate.lacks.hint`), byte for byte as before.
#[tokio::test]
async fn a_delete_its_lines_do_not_hold_is_named_with_whom_to_ask() {
    let (k, _t) = gate_tree().await;
    holds(
        &k,
        "a",
        json!({"kernel": call(&["delete_agent"]), "b": call(&["reflect"])}),
    );
    let r = send_as(
        &k,
        "a",
        "kernel",
        json!({"type": "delete_agent", "id": "b"}),
    )
    .await;
    assert!(is_not_allowed(&r, "delete"), "{r}");
    assert_eq!(r["error"], "'a' holds no delete of 'b'", "{r}");
    assert_eq!(
        r["hint"], "your lines on 'b' do not hold it; ask whoever holds a wider line",
        "{r}"
    );
    assert_eq!(r["deleted"], false, "{r}");
    assert!(k.exists("b"));
}

#[tokio::test]
async fn ids_are_reusable_and_a_delete_takes_the_lines_and_the_subtree() {
    let (k, _t) = gate_tree().await;
    holds(&k, "a", json!({"b": call(&["reflect"])}));
    let r = send_as(
        &k,
        "rest",
        "kernel",
        json!({"type": "delete_agent", "id": "b"}),
    )
    .await;
    assert_eq!(r["deleted"], true, "{r}");
    assert!(
        can_of(&k, "a").get("b").is_none(),
        "a's line on b goes with b: {}",
        can_of(&k, "a")
    );
    let r = write_can(&k, "rest", "c", json!({"b": all()})).await;
    assert_eq!(r, unknown(&k, "rest", "b"), "a new line on the absent id");
    make(&k, "rest", "b", Value::Null).await;
    assert_eq!(
        send_as(&k, "a", "b", json!({"type": "reflect"})).await,
        unknown(&k, "a", "b"),
        "the old line is gone"
    );
    holds(&k, "a", json!({"b": call(&["reflect"])}));
    assert_eq!(
        send_as(&k, "a", "b", json!({"type": "reflect"})).await["id"],
        "b"
    );
    let r = send_as(
        &k,
        "rest",
        "kernel",
        json!({"type": "delete_agent", "id": "a"}),
    )
    .await;
    assert_eq!(r["deleted"], true, "{r}");
    assert!(!k.exists("a") && !k.exists("c"), "c went with its parent");
}

// ─── secret marks ───────────────────────────────────────────────────────────

mod marks {
    use super::*;

    const SHOWN: &str = "[secret]";

    /// A watcher `w` of `t`, with a reader; the state events collected.
    async fn watched() -> (
        Arc<Kernel>,
        Arc<Mutex<Vec<Value>>>,
        crate::inbox::InboxReceiver,
        Arc<Mutex<Vec<Value>>>,
        (tempfile::TempDir, crate::SubscriberToken),
    ) {
        let (k, got, tmp) = wire_kernel();
        make(&k, "kernel", "t", Value::Null).await;
        make(&k, "kernel", "w", Value::Null).await;
        let rx = k.ensure_inbox(&AgentId::from("w"));
        assert!(
            crate::send::as_operator(k.watch(&AgentId::from("t"), AgentId::from("w")))
                .await
                .is_none()
        );
        let events = Arc::new(Mutex::new(Vec::<Value>::new()));
        let sink = Arc::clone(&events);
        let tok = k.add_state_subscriber(Arc::new(move |ev: &Value, _b| {
            sink.lock().expect("events").push(ev.clone())
        }));
        (k, got, rx, events, (tmp, tok))
    }

    fn rows_blob(k: &Arc<Kernel>) -> String {
        let all: Vec<String> = k
            .rows
            .batch()
            .into_iter()
            .map(|(_, h)| format!("{:?}", h.row()))
            .collect();
        all.join("\n")
    }

    #[tokio::test]
    async fn the_handler_gets_the_clear_value_and_everything_kept_or_shown_gets_the_mark() {
        let (k, got, mut rx, events, _t) = watched().await;
        let out = send_settled(
            &k,
            vec![Item::new(
                "t",
                json!({"type": "write", "path": "f.txt", "bytes": "CLEAR-1"}),
            )
            .with_secret(["bytes"])],
        )
        .await
        .remove(0);
        assert_eq!(out.result, json!({"ok": "write"}));
        let seen = got.lock().expect("got").clone();
        assert_eq!(
            seen.last().expect("handled")["bytes"],
            "CLEAR-1",
            "the handler got the payload as sent"
        );
        let rows = rows_blob(&k);
        assert!(!rows.contains("CLEAR-1"), "a row kept the value: {rows}");
        assert!(rows.contains(SHOWN), "{rows}");
        let evs = events.lock().expect("events").clone();
        assert!(
            !format!("{evs:?}").contains("CLEAR-1"),
            "state stream: {evs:?}"
        );
        let writes: Vec<&Value> = evs
            .iter()
            .filter(|f| {
                f["kind"] == "send" && f["agent_id"] == "t" && f["payload"]["type"] == "write"
            })
            .collect();
        assert!(
            !writes.is_empty(),
            "no write event in the state stream: {evs:?}"
        );
        for f in &writes {
            assert_eq!(f["payload"]["bytes"], SHOWN, "{f}");
        }
        let mirrored = rx.try_recv().expect("the watcher's mirror");
        assert_eq!(mirrored.payload["bytes"], SHOWN);
        assert_eq!(mirrored.payload["path"], "f.txt");
        assert!(!mirrored.payload.to_string().contains("CLEAR-1"));
    }

    #[tokio::test]
    async fn a_nested_mark_on_update_agent_keeps_the_record_clear_and_shows_the_mark() {
        let (k, _got, _rx, events, _t) = watched().await;
        let r = send_settled(
            &k,
            vec![Item::new(
                "kernel",
                json!({"type": "update_agent", "id": "t", "env": {"x": "NEST-CLEAR", "y": "plain"}}),
            )
            .with_secret(["env.x"])],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["updated"], true, "{r}");
        assert_eq!(
            meta(&k, "t")["env"],
            json!({"x": "NEST-CLEAR", "y": "plain"}),
            "the record holds env.x clear"
        );
        let rows = rows_blob(&k);
        assert!(!rows.contains("NEST-CLEAR"), "a row kept the value: {rows}");
        assert!(rows.contains(SHOWN) && rows.contains("plain"), "{rows}");
        let upd: Vec<Value> = events
            .lock()
            .expect("events")
            .iter()
            .filter(|f| f["kind"] == "send" && f["payload"]["type"] == "update_agent")
            .cloned()
            .collect();
        assert!(!upd.is_empty());
        for f in &upd {
            assert_eq!(f["payload"]["env"]["x"], SHOWN, "{f}");
            assert_eq!(f["payload"]["env"]["y"], "plain", "{f}");
            assert!(
                !json!({"payload": f["payload"], "summary": f["summary"]})
                    .to_string()
                    .contains("NEST-CLEAR"),
                "{f}"
            );
        }
    }

    #[tokio::test]
    async fn a_mark_naming_nothing_is_skipped_and_the_call_runs() {
        let (k, got, _rx, _events, _t) = watched().await;
        let r = send_settled(
            &k,
            vec![Item::new(
                "t",
                json!({"type": "write", "path": "skip.txt", "bytes": "x"}),
            )
            .with_secret(["nosuch.path"])],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r, json!({"ok": "write"}));
        assert_eq!(got.lock().expect("got").len(), 1);
    }

    #[tokio::test]
    async fn a_malformed_or_type_mark_is_bad_arg_secret_and_the_write_never_runs() {
        let (k, got, _rx, _events, _t) = watched().await;
        for bad in [vec!["a..b"], vec!["type"], vec![""]] {
            let r = send_settled(
                &k,
                vec![Item::new(
                    "t",
                    json!({"type": "write", "path": "bad.txt", "bytes": "BAD-CLEAR"}),
                )
                .with_secret(bad.clone())],
            )
            .await
            .remove(0)
            .result;
            assert_eq!(r["reason"], "bad_arg", "{bad:?}: {r}");
            assert_eq!(r["arg"], "secret", "{bad:?}: {r}");
        }
        assert!(got.lock().expect("got").is_empty(), "a refused write ran");
        assert!(!rows_blob(&k).contains("BAD-CLEAR"));
    }
}

/// #1292: an agent's unknown answer names the ids its own `can` lines reach, in
/// record order, each once, a `$parent` line as its parent's id, a line that holds
/// nothing left out; the same text for
/// a missing id and a hidden one, on a send, a reflect and a kernel verb's operand.
/// The operator's stays the plain one. Text only: the fields are the plain ones.
#[tokio::test]
async fn the_unknown_answer_names_the_ids_the_caller_reaches() {
    let (k, _got, _t) = wire_kernel();
    for id in [
        "worker_exec",
        "worker_files",
        "provider",
        "memory",
        "hidden",
        "capped",
    ] {
        make(&k, "kernel_state", id, Value::Null).await;
    }
    // the worker's parent holds what the worker is given: the cap keeps its lines
    make(
        &k,
        "kernel_state",
        "lead",
        json!({
            "worker_exec": all(),
            "worker_files": {"call": ["*"], "create": {"who": ["*"], "what": "*"}},
            "provider": all(),
            "memory": all(),
        }),
    )
    .await;
    make(
        &k,
        "lead",
        "worker",
        json!({
            "worker_exec": call(&["run"]),
            "worker_files": {"call": ["read"], "create": {"who": ["*"], "what": "*"}},
            "provider": call(&["complete"]),
            "memory": call(&["append"]),
            "$parent": call(&["send"]),
            // lines that reach nothing are not offered: one the parent's cap cuts
            // (the lead holds no line on `capped`), one on an id that is gone
            "capped": call(&["ping"]),
            "ghost": call(&["ping"]),
        }),
    )
    .await;
    let want =
        "no agent 'FILES'; you reach: worker_exec, worker_files, provider, memory, lead ($parent)";
    let missing = send_as(&k, "worker", "FILES", json!({"type": "ping"})).await;
    assert_eq!(missing["error"], want, "{missing}");
    let keys: Vec<&String> = missing.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["error", "reason"], "{missing}");
    assert_eq!(missing["reason"], "unknown_agent");
    // a hidden id answers the same bytes, its own id named
    let hidden = send_as(&k, "worker", "hidden", json!({"type": "ping"})).await;
    assert_eq!(
        hidden,
        json!({"error": want.replace("'FILES'", "'hidden'"), "reason": "unknown_agent"})
    );
    let reflect = send_as(&k, "worker", "hidden", json!({"type": "reflect"})).await;
    assert_eq!(reflect, hidden);
    // a kernel verb's operand: missing and hidden alike
    let upd = |id: &str| json!({"type": "update_agent", "id": id, "description": "x"});
    let gone = send_as(&k, "worker", "kernel", upd("nope")).await;
    assert_eq!(gone["error"], want.replace("'FILES'", "'nope'"), "{gone}");
    let seen = send_as(&k, "worker", "kernel", upd("hidden")).await;
    assert_eq!(seen, hidden, "{seen}");
    // an agent with no line: told its `can` names none
    make(&k, "kernel_state", "bare", Value::Null).await;
    let r = send_as(&k, "bare", "FILES", json!({"type": "ping"})).await;
    assert_eq!(
        r,
        json!({"error": "no agent 'FILES'; your `can` names no agent", "reason": "unknown_agent"})
    );
    // the operator: the plain answer
    assert_eq!(
        op(&k, "FILES", json!({"type": "ping"})).await,
        crate::refusal::unknown_agent("FILES")
    );
}
