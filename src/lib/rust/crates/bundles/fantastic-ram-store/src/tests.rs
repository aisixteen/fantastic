//! ram_store: tenancy by caller, FK cascade, search, inject/dump.
//!
//! Callers act through `as_agent` (the test standing in for an agent's handler —
//! a real agent send, gated both ways); the operator is a bare `kernel.send`. The root's guid is set by hand — the root is
//! not booted here, and the store keys every row by it.

use super::*;
use fantastic_kernel::agent::Agent;
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::Item;

fn agent(id: &str, hm: Option<&str>, parent: Option<&str>, meta: Value) -> Arc<Agent> {
    Agent::new(
        AgentId::from(id),
        hm.map(str::to_string),
        parent.map(AgentId::from),
        meta.as_object().cloned().unwrap_or_default(),
        std::path::PathBuf::new(),
        false,
    )
}

fn store() -> Arc<Kernel> {
    let mut k = Kernel::new();
    k.bundles
        .register(HANDLER_MODULE, RamStoreBundle::default());
    let k = Arc::new(k);
    let root = agent("kernel_state", None, None, json!({"guid": "g1"}));
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    for a in ["alice", "bob", "carol", "leg"] {
        fantastic_kernel::test_support::register(
            &k,
            agent(
                a,
                None,
                Some("kernel_state"),
                json!({"can": {"mem": {"call": ["*"]}}}),
            ),
        );
    }
    fantastic_kernel::test_support::register(
        &k,
        agent("mem", Some(HANDLER_MODULE), Some("kernel_state"), json!({})),
    );
    k
}

async fn call(k: &Arc<Kernel>, payload: Value, as_: Option<&str>) -> Value {
    let item = Item::new(AgentId::from("mem"), payload);
    match as_ {
        None => {
            fantastic_kernel::test_support::send_settled(k, vec![item])
                .await
                .remove(0)
                .result
        }
        Some(who) => {
            as_agent(
                AgentId::from(who),
                fantastic_kernel::test_support::send_settled(k, vec![item]),
            )
            .await
            .remove(0)
            .result
        }
    }
}

async fn append(k: &Arc<Kernel>, who: &str, rows: Value) -> Value {
    call(k, json!({"type": "append", "rows": rows}), Some(who)).await
}

fn ids(v: &Value) -> Vec<i64> {
    v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn rows_are_keyed_by_caller() {
    let k = store();
    let out = append(
        &k,
        "alice",
        json!([{"id": 101, "role": "user", "content": "hi"}]),
    )
    .await;
    assert_eq!(out, json!({"ids": [101], "appended": 1}));
    // the same id is free under another owner — keys are (owner, id)
    assert_eq!(
        append(&k, "bob", json!([{"id": 101, "content": "bob"}])).await["ids"],
        json!([101])
    );
    let a = call(&k, json!({"type": "read"}), Some("alice")).await;
    let b = call(&k, json!({"type": "read"}), Some("bob")).await;
    assert_eq!(a["rows"][0]["content"], json!("hi"));
    assert_eq!(b["rows"][0]["content"], json!("bob"));
    // a duplicate id under one owner is refused, all or none
    let dup = append(&k, "alice", json!([{"id": 102}, {"id": 101}])).await;
    assert_eq!(dup["reason"], json!("exists"));
    let a = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(a["rows"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn copy_moves_rows_between_owners_only_as_the_kernel_allows() {
    let k = store();
    // alice's own child: alice holds her own tree by position
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "alice_kid",
            None,
            Some("alice"),
            json!({"can": {"mem": {"call": ["*"]}}}),
        ),
    );
    append(
        &k,
        "alice",
        json!([{"id": 1, "content": "a"}, {"id": 2, "content": "b"}, {"id": 3, "refs": [1, 2]}]),
    )
    .await;
    // to an agent alice holds nothing on: the unknown answer for it, nothing written
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "bob"}),
        Some("alice"),
    )
    .await;
    // an agent asker is told the ids it reaches (#1292): the unknown answer for "bob"
    assert_eq!(out["reason"], "unknown_agent", "{out}");
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .starts_with("no agent 'bob'; "),
        "{out}"
    );
    // from an agent bob holds nothing on: the same, for it
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "bob"}),
        Some("bob"),
    )
    .await;
    // an agent asker is told the ids it reaches (#1292): the unknown answer for "alice"
    assert_eq!(out["reason"], "unknown_agent", "{out}");
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .starts_with("no agent 'alice'; "),
        "{out}"
    );
    assert!(ids(&call(&k, json!({"type": "read"}), Some("bob")).await).is_empty());
    // a fold without its members is refused whole
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "alice_kid", "ids": [3]}),
        Some("alice"),
    )
    .await;
    assert_eq!(out["reason"], "not_found", "{out}");
    assert_eq!(out["arg"], "ids", "{out}");
    // into her own child: ids, fields and folds kept, under the child's key
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "alice_kid"}),
        Some("alice"),
    )
    .await;
    assert_eq!(out, json!({"ids": [1, 2, 3], "copied": 3}));
    let theirs = call(&k, json!({"type": "read"}), Some("alice_kid")).await;
    assert_eq!(
        theirs["rows"],
        call(&k, json!({"type": "read"}), Some("alice")).await["rows"]
    );
    // a second copy finds the rows there and writes nothing
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "alice_kid"}),
        Some("alice"),
    )
    .await;
    assert_eq!(out["reason"], "exists", "{out}");
    // the operator is never checked
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "carol", "ids": [1]}),
        None,
    )
    .await;
    assert_eq!(out, json!({"ids": [1], "copied": 1}));
}

/// M1: a line on `from` is never a read of its rows. Dave holds a call line on
/// alice (any verb) and copies alice's rows to himself: refused with the unknown
/// answer for alice, nothing written. `from` must be in the asker's own tree.
#[tokio::test]
async fn a_call_line_on_from_is_not_enough_to_copy_its_rows() {
    let k = store();
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "dave",
            None,
            Some("kernel_state"),
            json!({"can": {"mem": {"call": ["*"]}, "alice": {"call": ["send"]}}}),
        ),
    );
    append(&k, "alice", json!([{"id": 1, "content": "secret"}])).await;
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "dave"}),
        Some("dave"),
    )
    .await;
    // an agent asker is told the ids it reaches (#1292): the unknown answer for "alice"
    assert_eq!(out["reason"], "unknown_agent", "{out}");
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .starts_with("no agent 'alice'; "),
        "{out}"
    );
    assert!(ids(&call(&k, json!({"type": "read"}), Some("dave")).await).is_empty());
    // dave copies his own rows into his own child: from is his own
    append(&k, "dave", json!([{"id": 7, "content": "mine"}])).await;
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "dave_kid",
            None,
            Some("dave"),
            json!({"can": {"mem": {"call": ["*"]}}}),
        ),
    );
    let out = call(
        &k,
        json!({"type": "copy", "from": "dave", "to": "dave_kid"}),
        Some("dave"),
    )
    .await;
    assert_eq!(out, json!({"ids": [7], "copied": 1}), "{out}");
}

/// M2: the copy check run with NO ORIGIN SCOPE (work spawned with a bare
/// `tokio::spawn`) is nobody, never the operator: the unknown answer for `from`.
#[tokio::test]
async fn a_copy_check_with_no_origin_scope_is_refused() {
    let k = store();
    let a = verbs::CopyRows {
        from: "alice".to_string(),
        to: "carol".to_string(),
        ids: None,
    };
    let kk = Arc::clone(&k);
    let bare = tokio::spawn(async move { may_copy(&kk, &a) })
        .await
        .unwrap();
    assert_eq!(bare, Err(fantastic_kernel::unknown_agent("alice")));
    let a = verbs::CopyRows {
        from: "alice".to_string(),
        to: "carol".to_string(),
        ids: None,
    };
    let shell = fantastic_kernel::send::as_operator(async { may_copy(&k, &a) }).await;
    assert_eq!(shell, Ok(()));
}

#[tokio::test]
async fn owner_is_never_a_writable_field() {
    let k = store();
    // an `owner` on the call is no argument of the verb: refused by name, nothing written
    let out = call(
        &k,
        json!({"type": "append", "owner": "bob", "rows": [{"id": 5}]}),
        Some("alice"),
    )
    .await;
    assert_eq!(out["reason"], json!("bad_arg"), "{out}");
    assert_eq!(out["arg"], json!("owner"), "{out}");
    let alice = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(alice["rows"], json!([]));
    let read = call(&k, json!({"type": "read", "owner": "bob"}), Some("alice")).await;
    assert_eq!(read["reason"], json!("bad_arg"), "{read}");
    assert_eq!(read["arg"], json!("owner"), "{read}");
    // the row lands under the CALLER's key
    append(&k, "alice", json!([{"id": 5}])).await;
    let bob = call(&k, json!({"type": "read"}), Some("bob")).await;
    assert_eq!(bob["rows"], json!([]));
}

#[tokio::test]
async fn missing_id_takes_the_kernels_next() {
    let k = store();
    let before = k.rows.next_id();
    let out = append(&k, "alice", json!([{"content": "x"}])).await;
    assert!(out["ids"][0].as_i64().unwrap() >= before);
}

#[tokio::test]
async fn refs_must_name_own_rows() {
    let k = store();
    append(&k, "bob", json!([{"id": 10}])).await;
    let out = append(
        &k,
        "alice",
        json!([{"id": 20, "kind": "fold", "refs": [10]}]),
    )
    .await;
    assert_eq!(out["reason"], json!("not_found"));
    // members in the same batch are fine
    let out = append(
        &k,
        "alice",
        json!([{"id": 1}, {"id": 2}, {"id": 3, "kind": "fold", "refs": [1, 2]}]),
    )
    .await;
    assert_eq!(out["ids"], json!([1, 2, 3]));
}

#[tokio::test]
async fn prune_cascades_to_fold_refs() {
    let k = store();
    append(
        &k,
        "alice",
        json!([{"id": 1}, {"id": 2}, {"id": 3, "kind": "fold", "refs": [1, 2]}]),
    )
    .await;
    let out = call(&k, json!({"type": "prune", "before_id": 2}), Some("alice")).await;
    assert_eq!(out, json!({"pruned": 1}));
    let fold = call(&k, json!({"type": "read", "ids": [3]}), Some("alice")).await;
    assert_eq!(fold["rows"][0]["refs"], json!([2]));
}

#[tokio::test]
async fn search_lines_and_fold_descent() {
    let k = store();
    append(
        &k,
        "alice",
        json!([
            {"id": 1, "content": "alpha\nthe audit marker is 7\nomega"},
            {"id": 2, "content": "nothing"},
            {"id": 3, "kind": "fold", "refs": [1, 2], "content": "[fold] survey"},
        ]),
    )
    .await;
    let got = call(
        &k,
        json!({"type": "search", "query": "AUDIT"}),
        Some("alice"),
    )
    .await;
    assert_eq!(
        got["matches"],
        json!([{"id": 1, "line": 2, "text": "the audit marker is 7"}])
    );
    let scoped = call(
        &k,
        json!({"type": "search", "query": "marker", "ids": [3]}),
        Some("alice"),
    )
    .await;
    assert_eq!(scoped["total"], json!(1));
}

#[tokio::test]
async fn read_paging_and_selectors() {
    let k = store();
    append(
        &k,
        "alice",
        json!([
            {"id": 1, "kind": "call", "name": "job"},
            {"id": 2, "kind": "clear"},
            {"id": 3},
            {"id": 4, "kind": "view"},
        ]),
    )
    .await;
    let head = call(
        &k,
        json!({"type": "read", "from_last_kind": "clear"}),
        Some("alice"),
    )
    .await;
    assert_eq!(ids(&head), vec![2, 3, 4]);
    let named = call(
        &k,
        json!({"type": "read", "match": {"name": "job"}}),
        Some("alice"),
    )
    .await;
    assert_eq!(ids(&named), vec![1]);
    let last_view = call(
        &k,
        json!({"type": "read", "kinds": ["view"], "order": "desc", "limit": 1}),
        Some("alice"),
    )
    .await;
    assert_eq!(ids(&last_view), vec![4]);
    let page = call(&k, json!({"type": "read", "limit": 2}), Some("alice")).await;
    assert_eq!(ids(&page), vec![1, 2]);
    assert_eq!(page["next"], json!(2));
    let rest = call(&k, json!({"type": "read", "after": 2}), Some("alice")).await;
    assert_eq!(ids(&rest), vec![3, 4]);
}

#[tokio::test]
async fn a_name_match_reads_the_rows_carrying_it() {
    let k = store();
    append(
        &k,
        "alice",
        json!([
            {"id": 1, "kind": "call", "name": "job"},
            {"id": 2, "kind": "settle", "name": "job"},
            {"id": 3, "kind": "call", "name": "other"},
            {"id": 4, "kind": "call", "name": "job", "verb": "x"},
            {"id": 5, "kind": "clear"},
            {"id": 6, "kind": "call", "name": 7},
        ]),
    )
    .await;
    append(&k, "bob", json!([{"id": 1, "kind": "call", "name": "job"}])).await;
    let read = |q: Value| {
        let k = &k;
        async move {
            let mut q = q;
            q["type"] = json!("read");
            ids(&call(k, q, Some("alice")).await)
        }
    };
    assert_eq!(read(json!({"match": {"name": "job"}})).await, vec![1, 2, 4]);
    assert_eq!(
        read(json!({"kinds": ["call"], "match": {"name": "job"}})).await,
        vec![1, 4]
    );
    assert_eq!(
        read(json!({"match": {"name": "job", "verb": "x"}})).await,
        vec![4]
    );
    assert_eq!(
        read(json!({"match": {"name": "job"}, "order": "desc", "limit": 1})).await,
        vec![4]
    );
    assert_eq!(
        read(json!({"match": {"name": "job"}, "from_last_kind": "clear"})).await,
        Vec::<i64>::new()
    );
    assert_eq!(
        read(json!({"match": {"name": "nobody"}})).await,
        Vec::<i64>::new()
    );
    assert_eq!(read(json!({"match": {"name": 7}})).await, vec![6]);
    call(&k, json!({"type": "prune", "before_id": 3}), Some("alice")).await;
    assert_eq!(read(json!({"match": {"name": "job"}})).await, vec![4]);
}

#[tokio::test]
async fn dump_inject_roundtrip() {
    let k = store();
    append(
        &k,
        "alice",
        json!([{"id": 1}, {"id": 2}, {"id": 3, "kind": "fold", "refs": [1, 2]}]),
    )
    .await;
    // a plain verb — the gate decides who reaches it
    let by_alice = call(&k, json!({"type": "dump"}), Some("alice")).await;
    assert!(by_alice["tables"].is_object(), "{by_alice}");
    let tables = call(&k, json!({"type": "dump"}), None).await["tables"].clone();
    call(&k, json!({"type": "prune", "before_id": 99}), Some("alice")).await;
    let empty = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(empty["rows"], json!([]));
    let out = call(&k, json!({"type": "inject", "tables": tables}), None).await;
    assert_eq!(out, json!({"rows": 3}));
    assert_eq!(
        call(&k, json!({"type": "dump"}), None).await["tables"],
        tables
    );
    // a broken FK is refused and nothing changes
    let mut bad = tables.clone();
    bad["fold_refs"][0]["members"] = json!([999]);
    let refused = call(&k, json!({"type": "inject", "tables": bad}), None).await;
    assert_eq!(refused["reason"], json!("bad_arg"));
    assert_eq!(
        call(&k, json!({"type": "dump"}), None).await["tables"],
        tables
    );
}

#[tokio::test]
async fn reflect_names_the_posture_and_the_verbs() {
    let k = store();
    append(&k, "alice", json!([{"id": 1}])).await;
    let r = call(&k, json!({"type": "reflect"}), None).await;
    assert_eq!(r["durable"], json!(false));
    assert_eq!(r["owners"], json!(1));
    assert_eq!(r["rows"], json!(1));
    assert_eq!(r["optional_verbs"], json!(["search"]));
    // `reflect` renders the declared verbs, builtin and common, in declaration order
    let names: Vec<&str> = r["verbs"]
        .as_object()
        .expect("reflect carries the verbs block")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        names,
        vec![
            "append",
            "read",
            "search",
            "prune",
            "inject",
            "dump",
            "put_bytes",
            "get_bytes",
            "copy",
            "reflect"
        ]
    );
}

/// A number whose text is not JSON (`Infinity`) cannot be typed into the declared
/// `rows`: the entry refuses the call by name, and the store — never reached,
/// never poisoned — answers the next call of every owner.
#[tokio::test]
async fn a_row_holding_a_non_json_number_is_refused_and_the_store_survives() {
    let k = store();
    let inf = fantastic_kernel::test_support::non_finite("Infinity");
    assert_eq!(inf.to_string(), "Infinity", "the token under test");
    // Assembled by hand: `json!` over this value is exactly the panic.
    let mut row = Map::new();
    row.insert("id".to_string(), Value::from(7));
    row.insert("job_id".to_string(), inf);
    let mut payload = Map::new();
    payload.insert("type".to_string(), Value::from("append"));
    payload.insert("rows".to_string(), Value::Array(vec![Value::Object(row)]));
    let out = call(&k, Value::Object(payload), Some("alice")).await;
    assert_eq!(out["reason"], json!("bad_arg"), "{out}");
    let read = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(read["rows"], json!([]), "{read}");
    // the lock is not poisoned: another owner's call still answers
    let other = append(&k, "bob", json!([{"id": 1, "content": "after"}])).await;
    assert_eq!(other["appended"], json!(1), "{other}");
}

#[tokio::test]
async fn refs_are_row_ids_written_as_numbers_or_digits() {
    let k = store();
    let first = append(&k, "alice", json!([{"kind": "msg", "content": "a"}])).await;
    let rid = first["ids"][0].as_i64().unwrap();
    let r = append(
        &k,
        "alice",
        json!([{"kind": "fold", "content": "f", "refs": ["the first"]}]),
    )
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "rows[0].refs[0]", "{r}");
    let r = append(
        &k,
        "alice",
        json!([{"kind": "fold", "content": "f", "refs": [rid.to_string()]}]),
    )
    .await;
    assert_eq!(r["appended"], 1, "digits are read as the row id: {r}");
    let r = append(
        &k,
        "alice",
        json!([{"kind": "fold", "content": "f", "refs": [rid]}]),
    )
    .await;
    assert_eq!(r["appended"], 1, "{r}");
}

#[tokio::test]
async fn prune_keep_is_a_list_of_kinds() {
    let k = store();
    append(
        &k,
        "alice",
        json!([{"kind": "fold", "content": "a"}, {"kind": "old", "content": "b"},
               {"kind": "msg", "content": "c"}]),
    )
    .await;
    let out = call(
        &k,
        json!({"type": "prune", "before_id": 1_000_000, "keep": ["fold", "old"]}),
        Some("alice"),
    )
    .await;
    assert_eq!(out["pruned"], 1, "only `msg` is not kept: {out}");
    // a kind-less row is not in `keep`
    append(&k, "alice", json!([{"content": "kindless"}])).await;
    let out = call(
        &k,
        json!({"type": "prune", "before_id": 1_000_000, "keep": ["fold"]}),
        Some("alice"),
    )
    .await;
    assert_eq!(out["pruned"], 2, "`old` and the kind-less row go: {out}");
    // a `keep` that is not a list is refused by name, nothing deleted
    for keep in [json!("fold"), json!(5)] {
        let out = call(
            &k,
            json!({"type": "prune", "before_id": 1_000_000, "keep": keep}),
            Some("alice"),
        )
        .await;
        assert_eq!(out["reason"], json!("bad_arg"), "{out}");
        assert_eq!(out["arg"], json!("keep"), "{out}");
    }
    let left = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(ids(&left).len(), 1, "{left}");
}

#[tokio::test]
async fn a_zero_limit_is_refused_by_the_declared_minimum() {
    let k = store();
    append(
        &k,
        "alice",
        json!([{"kind": "msg", "content": "x one"}, {"kind": "msg", "content": "x two"}]),
    )
    .await;
    for (payload, arg) in [
        (json!({"type": "read", "limit": 0}), "limit"),
        (json!({"type": "search", "query": "x", "limit": 0}), "limit"),
        (json!({"type": "search", "query": "x", "width": 0}), "width"),
    ] {
        let r = call(&k, payload.clone(), Some("alice")).await;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("bad_arg"), Some(arg)),
            "{payload}: {r}"
        );
    }
    let r = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(ids(&r).len(), 2, "{r}");
    assert_eq!(r["next"], Value::Null);
}

// ─── refusal wire shapes + the id parser ────────────────────────────────────
//
// `preserve_order` makes a refusal's KEY ORDER part of the wire, and `Value`
// equality ignores it — so these compare the serialized text.

fn wire(v: &Value) -> String {
    serde_json::to_string(v).unwrap()
}

#[tokio::test]
async fn unknown_type_is_coded_unhandled_with_the_raw_verb_in_order() {
    let k = store();
    for (verb, want) in [
        (
            json!("frob"),
            r#"{"error":"unknown verb 'frob'; mem answers: append, read, search, prune, inject, dump, put_bytes, get_bytes, copy, reflect","reason":"unhandled","hint":"reflect mem tier=detailed lists each verb's arguments","verb":"frob"}"#,
        ),
        (
            json!("it's"),
            r#"{"error":"unknown verb \"it's\"; mem answers: append, read, search, prune, inject, dump, put_bytes, get_bytes, copy, reflect","reason":"unhandled","hint":"reflect mem tier=detailed lists each verb's arguments","verb":"it's"}"#,
        ),
    ] {
        assert_eq!(
            wire(&call(&k, json!({"type": verb}), Some("alice")).await),
            want
        );
    }
    // `shutdown` is no verb of the store: refused like any unknown one
    assert_eq!(
        call(&k, json!({"type": "shutdown"}), Some("alice")).await["reason"],
        json!("unhandled")
    );
}

#[tokio::test]
async fn arg_refusals_carry_error_reason_arg_in_that_order() {
    let k = store();
    append(&k, "alice", json!([{"id": 1, "content": "a"}])).await;
    // a row id that is not a kernel int and refs that are not row ids are the engine's refusals
    for (payload, at) in [
        (
            json!({"type": "append", "rows": [{"id": "five"}]}),
            "rows[0].id",
        ),
        (json!({"type": "append", "rows": [{"id": 0}]}), "rows[0].id"),
        (
            json!({"type": "append", "rows": [{"id": 7, "refs": ["x"]}]}),
            "rows[0].refs[0]",
        ),
    ] {
        let got = call(&k, payload.clone(), Some("alice")).await;
        assert_eq!(got["reason"], "bad_arg", "{payload}: {got}");
        assert_eq!(got["arg"], at, "{payload}: {got}");
    }
    // an empty list, a missing list and a wrongly typed one are the entry's refusals
    for (payload, reason) in [
        (json!({"type": "append", "rows": []}), "bad_arg"),
        (json!({"type": "append"}), "missing_arg"),
        (json!({"type": "append", "rows": "x"}), "bad_arg"),
        (json!({"type": "append", "rows": [1]}), "bad_arg"),
    ] {
        let got = call(&k, payload.clone(), Some("alice")).await;
        assert_eq!(got["reason"], json!(reason), "{payload}: {got}");
        let at = if payload["rows"] == json!([1]) {
            "rows[0]"
        } else {
            "rows"
        };
        assert_eq!(got["arg"], json!(at), "{payload}: {got}");
    }
}

#[tokio::test]
async fn limits_and_ids_are_typed_integers() {
    // `limit`/`width` are integers, a text of digits is read as one; any other text, a
    // float, a bool and a negative number are refused by name.
    let k = store();
    let rows: Vec<Value> = (1..=5)
        .map(|i| json!({"id": i, "content": format!("needle {i}")}))
        .collect();
    append(&k, "alice", Value::Array(rows)).await;
    let hits = |r: &Value| r["matches"].as_array().unwrap().len();
    for (limit, want) in [(json!(2), 2), (json!(3), 3), (json!("3"), 3)] {
        let r = call(
            &k,
            json!({"type": "search", "query": "needle", "limit": limit.clone()}),
            Some("alice"),
        )
        .await;
        assert_eq!(hits(&r), want, "limit={limit}: {r}");
        assert_eq!(r["total"], json!(5), "limit={limit}");
        assert_eq!(r["truncated"], json!(want < 5), "limit={limit}");
    }
    for limit in [
        json!("three"),
        json!("2.0"),
        json!(-1),
        json!(2.0),
        json!(true),
    ] {
        let r = call(
            &k,
            json!({"type": "search", "query": "needle", "limit": limit.clone()}),
            Some("alice"),
        )
        .await;
        assert_eq!(r["reason"], json!("bad_arg"), "limit={limit}: {r}");
        assert_eq!(r["arg"], json!("limit"), "limit={limit}: {r}");
    }
    let r = call(
        &k,
        json!({"type": "search", "query": "needle", "width": 3}),
        Some("alice"),
    )
    .await;
    assert_eq!(r["matches"][0]["text"], json!("nee"));
    // a row-id list takes integers only
    let r = call(&k, json!({"type": "read", "ids": ["one"]}), Some("alice")).await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(r["arg"], json!("ids[0]"), "{r}");
}

#[tokio::test]
async fn two_stores_hold_separate_tables_and_delete_frees_one() {
    // per-agent state: a second store of the same kind starts empty, and its
    // own delete does not touch the first's rows.
    let k = store();
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "mem2",
            Some(HANDLER_MODULE),
            Some("kernel_state"),
            json!({}),
        ),
    );
    fantastic_kernel::test_support::grant(&k, "alice", "mem2", json!({"call": ["*"]}));
    append(&k, "alice", json!([{"id": 1, "content": "in mem"}])).await;
    let read2 = as_agent(
        AgentId::from("alice"),
        fantastic_kernel::test_support::send_settled(
            &k,
            vec![Item::new(AgentId::from("mem2"), json!({"type": "read"}))],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        read2["rows"],
        json!([]),
        "mem2 shares nothing with mem: {read2}"
    );
    let gone = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": "mem2"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(gone.get("error").is_none(), "{gone}");
    let read1 = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(ids(&read1), vec![1], "mem keeps its rows");
}

#[tokio::test]
async fn append_emits_one_appended_event_per_new_row() {
    let k = store();
    let state: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
    let tap = state.clone();
    k.add_state_subscriber(std::sync::Arc::new(move |ev: &Value, _body| {
        tap.lock().unwrap().push(ev.clone());
    }));
    let mut rx = k.ensure_inbox(&AgentId::from("mem"));
    let out = append(&k, "alice", json!([{"content": "a"}, {"content": "b"}])).await;
    let ids = out["ids"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 2, "{out}");
    // the inbox also holds the append request itself; keep the events
    let mut events = Vec::new();
    while let Some(item) = rx.try_recv() {
        if item.payload["type"] == json!("appended") {
            events.push(item.into_payload());
        }
    }
    let want: Vec<Value> = ids
        .iter()
        .map(|id| json!({"type": "appended", "table": "rows", "id": id}))
        .collect();
    assert_eq!(events, want);
    // and each one went out as an emit on the state stream too
    let on_state: Vec<Value> = state
        .lock()
        .unwrap()
        .iter()
        .filter(|ev| ev["kind"] == json!("emit") && ev["payload"]["type"] == json!("appended"))
        .map(|ev| ev["payload"].clone())
        .collect();
    assert_eq!(on_state, want);
    // a refused append emits nothing
    let refused = append(&k, "alice", json!([])).await;
    assert_eq!(refused["reason"], json!("bad_arg"), "{refused}");
    while let Some(item) = rx.try_recv() {
        assert_ne!(item.payload["type"], json!("appended"), "{refused}");
    }
}

/// THE STORE'S OTHER WRITES ARE PUBLISHED too, as sqlite_store's are: a prune that removed
/// rows (`pruned {n}`) and a whole-store inject (`injected {rows}`) — its view re-reads the
/// counts on these. A prune that removed nothing and a refused inject publish nothing.
#[tokio::test]
async fn prune_and_inject_are_published_on_the_stores_inbox() {
    let k = store();
    let mut rx = k.ensure_inbox(&AgentId::from("mem"));
    let out = append(&k, "alice", json!([{"content": "a"}, {"content": "b"}])).await;
    let first = out["ids"][0].clone();
    call(&k, json!({"type": "prune", "ids": [first]}), Some("alice")).await;
    call(&k, json!({"type": "prune", "ids": [424242]}), Some("alice")).await;
    let bad = json!({"rows": "not a list"});
    call(&k, json!({"type": "inject", "tables": bad}), Some("alice")).await;
    let one = json!({"rows": [{"owner": "alice", "row": {"id": 1}}]});
    call(&k, json!({"type": "inject", "tables": one}), Some("alice")).await;
    let mut got = Vec::new();
    while let Some(item) = rx.try_recv() {
        if matches!(item.payload["type"].as_str(), Some("pruned" | "injected")) {
            got.push(item.into_payload());
        }
    }
    assert_eq!(
        got,
        vec![
            json!({"type": "pruned", "n": 1}),
            json!({"type": "injected", "rows": 1})
        ]
    );
}

// ─── put_bytes / get_bytes (#622) ───────────────────────────────────

/// A call carrying `bytes` as the request body at `data`: the reply and its body.
async fn call_bytes(
    k: &Arc<Kernel>,
    payload: Value,
    bytes: Option<&[u8]>,
    as_: &str,
) -> (Value, Option<Vec<u8>>) {
    let mut item = Item::new(AgentId::from("mem"), payload);
    if let Some(b) = bytes {
        item = item.with_binary_key("data", b.to_vec());
    }
    let out = as_agent(
        AgentId::from(as_),
        fantastic_kernel::test_support::send_settled(k, vec![item]),
    )
    .await
    .remove(0);
    let body = out.body_bytes().map(<[u8]>::to_vec);
    (out.result, body)
}

#[tokio::test]
async fn bytes_round_trip_under_the_callers_key() {
    let k = store();
    let raw: Vec<u8> = vec![0, 255, 7, 0, 128, 10, 13];
    let (put, none) = call_bytes(
        &k,
        json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"}),
        Some(&raw),
        "alice",
    )
    .await;
    assert_eq!(
        put,
        json!({"ref": "img-1", "media_type": "image/png", "bytes": 7})
    );
    assert!(none.is_none());
    let (got, body) = call_bytes(
        &k,
        json!({"type": "get_bytes", "ref": "img-1"}),
        None,
        "alice",
    )
    .await;
    assert_eq!(
        got,
        json!({"ref": "img-1", "media_type": "image/png", "bytes": 7})
    );
    assert_eq!(body, Some(raw.clone()));
    // another caller has its own space: the same ref is not there
    let (other, body) = call_bytes(
        &k,
        json!({"type": "get_bytes", "ref": "img-1"}),
        None,
        "bob",
    )
    .await;
    assert_eq!(other["reason"], json!("not_found"), "{other}");
    assert!(body.is_none());
    // a second put replaces; an empty body is a legal blob
    call_bytes(
        &k,
        json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/jpeg"}),
        Some(&[]),
        "alice",
    )
    .await;
    let (got, body) = call_bytes(
        &k,
        json!({"type": "get_bytes", "ref": "img-1"}),
        None,
        "alice",
    )
    .await;
    assert_eq!(got["media_type"], json!("image/jpeg"));
    assert_eq!(body, Some(Vec::new()));
}

#[tokio::test]
async fn bytes_verbs_refuse_a_missing_ref_or_body() {
    let k = store();
    let (r, _) = call_bytes(
        &k,
        json!({"type": "get_bytes", "ref": "nope"}),
        None,
        "alice",
    )
    .await;
    assert_eq!(r["reason"], json!("not_found"), "{r}");
    let (r, _) = call_bytes(&k, json!({"type": "get_bytes"}), None, "alice").await;
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
    let (r, _) = call_bytes(
        &k,
        json!({"type": "put_bytes", "media_type": "image/png"}),
        Some(&[1]),
        "alice",
    )
    .await;
    assert_eq!(r["arg"], json!("ref"), "{r}");
    let (r, _) = call_bytes(
        &k,
        json!({"type": "put_bytes", "ref": "a"}),
        Some(&[1]),
        "alice",
    )
    .await;
    assert_eq!(r["arg"], json!("media_type"), "{r}");
    let (r, _) = call_bytes(
        &k,
        json!({"type": "put_bytes", "ref": "a", "media_type": "image/png"}),
        None,
        "alice",
    )
    .await;
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
    let (r, _) = call_bytes(&k, json!({"type": "get_bytes", "ref": "a"}), None, "alice").await;
    assert_eq!(r["reason"], json!("not_found"), "nothing was stored: {r}");
}

#[tokio::test]
async fn stored_bytes_never_show_in_rows_or_the_dump() {
    let k = store();
    append(&k, "alice", json!([{"id": 1, "content": "hi"}])).await;
    let rows = call(&k, json!({"type": "read"}), Some("alice")).await;
    let dump = call(&k, json!({"type": "dump"}), None).await;
    let hits = call(&k, json!({"type": "search", "query": "x"}), Some("alice")).await;
    call_bytes(
        &k,
        json!({"type": "put_bytes", "ref": "1", "media_type": "image/png"}),
        Some(b"xxxx"),
        "alice",
    )
    .await;
    assert_eq!(call(&k, json!({"type": "read"}), Some("alice")).await, rows);
    assert_eq!(call(&k, json!({"type": "dump"}), None).await, dump);
    assert_eq!(
        call(&k, json!({"type": "search", "query": "x"}), Some("alice")).await,
        hits
    );
    let r = call(&k, json!({"type": "reflect"}), None).await;
    assert_eq!(r["rows"], json!(1));
}

// ─── the web side: its renderer ─────────────────────

#[test]
fn renderer_is_declared() {
    let src = Handler::renderer(&RamStoreBundle::default(), &Map::new()).expect("a renderer");
    assert!(src.contains("export function mount(ctx)"), "{src}");
    assert!(
        src.contains("call({ type: \"dump\" })"),
        "it calls its own verbs: {src}"
    );
}

#[tokio::test]
async fn reflect_has_no_view() {
    let k = store();
    let out = call(&k, json!({"type": "reflect"}), None).await;
    assert!(out.get("view").is_none(), "{out}");
}

#[tokio::test]
async fn a_new_store_dumps_an_empty_tables_rows_list() {
    let k = store();
    let out = call(&k, json!({"type": "dump"}), None).await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(out["tables"]["rows"], json!([]), "{out}");
}

/// The store's ratatui view lists rows by owner, id, kind and role and never a body.
#[test]
fn store_ratatui_view_draws_owners_and_never_a_row_body() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::RamStoreBundle::default(),
        &serde_json::Map::new(),
    )
    .expect("a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("rows".into(), serde_json::json!({"tables": {"rows": [{"owner": "owner_one", "row": {"id": 7, "kind": "msg", "role": "user", "content": "BODY TEXT"}}]}}));
    replies.insert("hits".into(), serde_json::json!({"total": 8, "truncated": false, "matches": (1..=8).map(|n| serde_json::json!({"id": 7, "line": n, "text": format!("found text {n}")})).collect::<Vec<_>>()}));
    let text = fantastic_ratatui::render_lines(&view, &replies, 80, 40).join("\n");
    for want in [
        "owner_one",
        "msg",
        "user",
        "7 1  found text 1",
        "7 8  found text 8",
    ] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
    assert!(!text.contains("BODY TEXT"), "{text}");
    let reads = view
        .blocks
        .iter()
        .filter(|b| b.read.as_ref().is_some_and(|r| r.verb == "dump"))
        .count();
    assert_eq!(reads, 1, "one dump read per refresh");
}

/// #1266: a write a deleted agent's pass sent before the delete reaches the store
/// after it (past the gate, as the deleted owner): refused, and no row lands. An
/// agent created again under the id writes again.
#[tokio::test]
async fn a_deleted_owner_writes_nothing_until_its_id_is_made_again() {
    let k = store();
    append(&k, "carol", json!([{"id": 1, "content": "before"}])).await;
    let gone = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": "carol"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(gone["deleted"], json!(true), "{gone}");
    let late = k
        .bookkeeping_for(
            &AgentId::from("mem"),
            &AgentId::from("carol"),
            json!({"type": "append", "rows": [{"id": 2, "content": "late"}]}),
        )
        .await
        .expect("the store is up");
    assert_eq!(late.result, fantastic_kernel::unknown_agent("carol"));
    let dump = call(&k, json!({"type": "dump"}), None).await;
    let late_rows: Vec<&Value> = dump["tables"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["owner"] == json!("g1|carol") && r["row"]["id"] == json!(2))
        .collect();
    assert!(late_rows.is_empty(), "the late row landed: {dump}");
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "carol",
            None,
            Some("kernel_state"),
            json!({"can": {"mem": {"call": ["*"]}}}),
        ),
    );
    let again = append(&k, "carol", json!([{"id": 3, "content": "new"}])).await;
    assert_eq!(again["ids"], json!([3]), "{again}");
}

/// The operator deletes agent `id`.
async fn delete(k: &Arc<Kernel>, id: &str) {
    let gone = fantastic_kernel::test_support::send_settled(
        k,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": id}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(gone["deleted"], json!(true), "{gone}");
}

/// #1266: a copy whose target is a deleted owner is refused with the unknown answer for it,
/// and no row lands under it.
#[tokio::test]
async fn a_copy_to_a_deleted_owner_is_refused_and_nothing_lands() {
    let k = store();
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "alice_kid",
            None,
            Some("alice"),
            json!({"can": {"mem": {"call": ["*"]}}}),
        ),
    );
    append(&k, "alice", json!([{"id": 1, "content": "a"}])).await;
    delete(&k, "alice_kid").await;
    let out = call(
        &k,
        json!({"type": "copy", "from": "alice", "to": "alice_kid"}),
        Some("alice"),
    )
    .await;
    // an agent asker is told the ids it reaches (#1292): the unknown answer for "alice_kid"
    assert_eq!(out["reason"], "unknown_agent", "{out}");
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .starts_with("no agent 'alice_kid'; "),
        "{out}"
    );
    let dump = call(&k, json!({"type": "dump"}), None).await;
    assert!(
        !dump["tables"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["owner"] == json!("g1|alice_kid")),
        "a row landed under the deleted owner: {dump}"
    );
}

/// #1266: bytes a deleted owner's pass sent before the delete reach the store after it
/// (past the gate, as the deleted owner): refused, and the blob is not kept.
#[tokio::test]
async fn put_bytes_by_a_deleted_owner_is_refused_and_nothing_is_kept() {
    let k = store();
    delete(&k, "carol").await;
    let late = fantastic_kernel::test_support::bookkeeping_for_with_body(
        &k,
        &AgentId::from("mem"),
        &AgentId::from("carol"),
        json!({"type": "put_bytes", "ref": "img-9", "media_type": "image/png"}),
        fantastic_kernel::Blob::key("data", vec![1u8, 2, 3]),
    )
    .await
    .expect("the store is up");
    assert_eq!(late.result, fantastic_kernel::unknown_agent("carol"));
    // nothing was kept under the deleted owner's key
    let read = k
        .bookkeeping_for(
            &AgentId::from("mem"),
            &AgentId::from("carol"),
            json!({"type": "get_bytes", "ref": "img-9"}),
        )
        .await
        .expect("the store is up");
    assert!(read.body_bytes().is_none(), "{}", read.result);
    assert!(read.result.get("bytes").is_none(), "{}", read.result);
}

/// The store's refusals read their texts from `res/refusals.txt` (#760), word for word
/// what the code built before.
#[tokio::test]
async fn the_append_refusals_read_their_texts_from_the_resource_file() {
    let k = store();
    append(&k, "alice", json!([{"id": 5, "role": "user"}])).await;
    let again = append(&k, "alice", json!([{"id": 5, "role": "user"}])).await;
    assert_eq!(
        again["error"],
        json!("append: row 5 already exists for this owner")
    );
    let dangling = append(
        &k,
        "alice",
        json!([{"id": 6, "role": "user", "refs": [99]}]),
    )
    .await;
    assert_eq!(
        dangling["error"],
        json!("append: row 6 refs rows that do not exist for this owner: [99]")
    );
}

/// Every refusal key with the parameters the code renders it with (#760): each key is named by
/// the code and renders with exactly these parameters (a mismatch panics). The texts themselves
/// live only in `res/refusals.txt`.
#[test]
fn every_refusal_key_is_used_and_renders_with_its_parameters() {
    let cases: [(&str, &[(&str, &str)]); 12] = [
        ("no_guid", &[]),
        ("no_guid_hint", &[]),
        ("no_origin", &[]),
        ("no_origin_hint", &[]),
        ("append_exists", &[("rid", "3")]),
        ("append_missing_refs", &[("rid", "3"), ("refs", "[1, 2]")]),
        ("put_bytes_data", &[]),
        ("get_bytes_none", &[("key", "k")]),
        ("copy_exists", &[("rid", "3"), ("to", "bob")]),
        ("copy_missing_refs", &[("rid", "3"), ("refs", "[1]")]),
        ("put_bytes_binary", &[]),
        ("get_bytes_binary", &[]),
    ];
    for (key, params) in cases {
        let _ = REFUSALS.render(key, params);
    }
    assert_eq!(
        REFUSALS.keys().count(),
        cases.len(),
        "every key is listed here"
    );
    let src = include_str!("lib.rs");
    for key in REFUSALS.keys() {
        assert!(src.contains(&format!("\"{key}\"")), "{key} is never used");
    }
}

/// #1325: the prune of everything a caller has (a deleted agent's purge) takes its bytes
/// too, and only its own; a prune of some rows takes none.
#[tokio::test]
async fn a_prune_of_everything_takes_the_callers_bytes() {
    let k = store();
    for who in ["alice", "bob"] {
        call_bytes(
            &k,
            json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"}),
            Some(&[1, 0, 2]),
            who,
        )
        .await;
    }
    let get = json!({"type": "get_bytes", "ref": "img-1"});
    let rows =
        json!({"type": "append", "rows": [{"id": 1, "content": "x"}, {"id": 2, "content": "y"}]});
    call(&k, rows, Some("alice")).await;
    call(&k, json!({"type": "prune", "before_id": 2}), Some("alice")).await;
    assert!(call_bytes(&k, get.clone(), None, "alice").await.1.is_some());
    // the last row goes, and the bytes with it
    call(&k, json!({"type": "prune", "before_id": 3}), Some("alice")).await;
    assert!(call_bytes(&k, get.clone(), None, "alice").await.1.is_none());
    assert!(call_bytes(&k, get, None, "bob").await.1.is_some());
}

/// `dump` never shows raw bytes, so `inject` of a dump keeps the ones there (#1325).
#[tokio::test]
async fn a_store_restored_from_its_own_dump_keeps_its_bytes() {
    let k = store();
    append(&k, "alice", json!([{"id": 1, "content": "a"}])).await;
    call_bytes(
        &k,
        json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"}),
        Some(&[1, 2]),
        "alice",
    )
    .await;
    let tables = call(&k, json!({"type": "dump"}), None).await["tables"].clone();
    let out = call(&k, json!({"type": "inject", "tables": tables}), None).await;
    assert_eq!(out, json!({"rows": 1}));
    let (got, body) = call_bytes(
        &k,
        json!({"type": "get_bytes", "ref": "img-1"}),
        None,
        "alice",
    )
    .await;
    assert_eq!(body, Some(vec![1, 2]), "{got}");
}

// ─── a call the store cannot key ────────────────────────────────

/// The root's guid, set or taken away (an empty one is none).
fn set_guid(k: &Arc<Kernel>, guid: &str) {
    let mut patch = Map::new();
    patch.insert("guid".to_string(), json!(guid));
    fantastic_kernel::test_support::update(k, &AgentId::from("kernel_state"), patch);
}

/// Every verb that keys rows or bytes by its caller.
fn keyed_calls() -> Vec<Value> {
    vec![
        json!({"type": "append", "rows": [{"id": 9, "content": "new"}]}),
        json!({"type": "read"}),
        json!({"type": "search", "query": "a"}),
        json!({"type": "prune", "before_id": 1_000}),
        json!({"type": "copy", "from": "alice", "to": "carol"}),
        json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/gif"}),
        json!({"type": "get_bytes", "ref": "img-1"}),
    ]
}

/// A kernel whose root holds no guid yet has nothing to key a row by: every such verb is
/// refused and told to boot the root, nothing is written or deleted, and the rows and bytes
/// of before are there once the guid is.
#[tokio::test]
async fn without_a_guid_every_keyed_verb_is_refused_and_nothing_changes() {
    let k = store();
    append(&k, "alice", json!([{"id": 1, "content": "a"}])).await;
    let put = json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"});
    call_bytes(&k, put, Some(&[1, 2]), "alice").await;
    let before = call(&k, json!({"type": "dump"}), None).await;
    set_guid(&k, "");
    let data: &[u8] = &[7];
    for payload in keyed_calls() {
        let sent = (payload["type"] == json!("put_bytes")).then_some(data);
        let (r, body) = call_bytes(&k, payload.clone(), sent, "alice").await;
        assert_eq!(
            r,
            json!({
                "error": "ram_store: this kernel has no guid yet — the store keys every row by it",
                "reason": "not_found",
                "hint": "boot the kernel root first (it mints the guid)",
            }),
            "{payload}"
        );
        assert!(body.is_none(), "{payload}");
    }
    set_guid(&k, "g1");
    assert_eq!(call(&k, json!({"type": "dump"}), None).await, before);
    let get = json!({"type": "get_bytes", "ref": "img-1"});
    let (got, body) = call_bytes(&k, get, None, "alice").await;
    assert_eq!(got["media_type"], json!("image/png"), "{got}");
    assert_eq!(body, Some(vec![1, 2]));
}

/// `payload` to `store`'s handler itself, in whatever origin scope the test runs in.
async fn handled(store: &RamStoreBundle, k: &Arc<Kernel>, payload: &Value) -> (Value, bool) {
    let call = match <verbs::Call as fantastic_kernel::verbs::Parse>::parse("mem", payload, &[]) {
        Ok(call) => call,
        Err(refused) => panic!("{payload}: {refused}"),
    };
    let body = Some(Blob::key("data", vec![7]));
    let (reply, body) = store
        .handle_binary(&AgentId::from("mem"), call, body, k)
        .await
        .unwrap();
    (reply.unwrap(), body.is_some())
}

/// Work that lost its identity (a bare `tokio::spawn`: no origin scope at all) is nobody,
/// never the operator: it reads none of the operator's rows and writes none.
#[tokio::test]
async fn a_call_with_no_origin_is_never_the_operator() {
    let k = store();
    let mem = RamStoreBundle::default();
    let operator = |payload: Value| {
        let (mem, k) = (&mem, &k);
        fantastic_kernel::send::as_operator(async move { handled(mem, k, &payload).await.0 })
    };
    let r = operator(json!({"type": "append", "rows": [{"id": 1, "content": "a"}]})).await;
    assert_eq!(r["appended"], json!(1), "{r}");
    let r = operator(json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"})).await;
    assert_eq!(r["bytes"], json!(1), "{r}");
    for payload in keyed_calls() {
        let (r, body) = handled(&mem, &k, &payload).await;
        assert_eq!(
            r,
            json!({
                "error": "ram_store: a call with no origin is refused — work that lost its \
                          identity is never the operator",
                "reason": "not_found",
                "hint": "spawn work with spawn_inherit or spawn_task so it keeps its identity",
            }),
            "{payload}"
        );
        assert!(!body, "{payload}");
    }
    let r = operator(json!({"type": "read"})).await;
    assert_eq!(r["rows"], json!([{"id": 1, "content": "a"}]), "{r}");
    let r = operator(json!({"type": "get_bytes", "ref": "img-1"})).await;
    assert_eq!(r["media_type"], json!("image/png"), "{r}");
}

/// One id twice in a batch: the batch is refused by that id, and none of its rows lands.
#[tokio::test]
async fn an_id_twice_in_one_batch_is_refused_whole() {
    let k = store();
    let r = append(&k, "alice", json!([{"id": 4}, {"id": 5}, {"id": 4}])).await;
    assert_eq!(r["reason"], json!("exists"), "{r}");
    assert_eq!(r["id"], json!(4), "{r}");
    assert!(r.get("ids").is_none(), "{r}");
    let left = call(&k, json!({"type": "read"}), Some("alice")).await;
    assert_eq!(left["rows"], json!([]), "{left}");
    // the ids are still free
    let r = append(&k, "alice", json!([{"id": 4}, {"id": 5}])).await;
    assert_eq!(r["ids"], json!([4, 5]), "{r}");
}

/// The bytes verbs have no text form: the handler's text path refuses both and says where
/// the bytes go.
#[tokio::test]
async fn the_bytes_verbs_are_refused_on_the_text_path() {
    let k = store();
    let mem = RamStoreBundle::default();
    for payload in [
        json!({"type": "put_bytes", "ref": "a", "media_type": "image/png"}),
        json!({"type": "get_bytes", "ref": "a"}),
    ] {
        let call = <verbs::Call as fantastic_kernel::verbs::Parse>::parse("mem", &payload, &[]);
        let r = mem
            .handle(&AgentId::from("mem"), call.unwrap(), &k)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r["reason"], json!("bad_arg"), "{payload}: {r}");
        let error = r["error"].as_str().unwrap();
        assert!(error.ends_with("as a binary body, at `data`"), "{error}");
    }
}
