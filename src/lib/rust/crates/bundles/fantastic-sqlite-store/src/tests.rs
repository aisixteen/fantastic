//! `sqlite_store`'s own unit tests: the record's `path` rules, the file's pragmas,
//! the one row ram_store accepts that a file cannot hold. The verbs
//! themselves are ram_store's suite, run against both stores in
//! `tests/conformance.rs` and `tests/contract.rs`.

use super::*;
use fantastic_kernel::agent::Agent;
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::Item;
use std::sync::atomic::AtomicUsize;

fn agent(id: &str, hm: Option<&str>, parent: Option<&str>, meta: Value) -> Arc<Agent> {
    Agent::new(
        AgentId::from(id),
        hm.map(str::to_string),
        parent.map(AgentId::from),
        meta.as_object().cloned().unwrap_or_default(),
        PathBuf::new(),
        false,
    )
}

/// A disk-backed kernel over `dir` with the root and `alice`; no store yet.
fn kernel(dir: &Path) -> Arc<Kernel> {
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: dir.to_path_buf().join(".fantastic"),
        work_dir: dir.to_path_buf(),
    });
    k.bundles.register(HANDLER_MODULE, SqliteStoreBundle);
    let k = Arc::new(k);
    let root = agent("kernel_state", None, None, json!({"guid": "g1"}));
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "alice",
            None,
            Some("kernel_state"),
            json!({"can": {"mem": {"call": ["*"]}}}),
        ),
    );
    k
}

fn add_store(k: &Arc<Kernel>, path: &str) {
    fantastic_kernel::test_support::register(
        k,
        agent(
            "mem",
            Some(HANDLER_MODULE),
            Some("kernel_state"),
            json!({"path": path}),
        ),
    );
}

async fn call(k: &Arc<Kernel>, target: &str, payload: Value, as_: Option<&str>) -> Value {
    let item = Item::new(AgentId::from(target), payload);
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

fn rec(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

/// A `path` the declared record refuses: absent, empty, blank, absolute, climbing.
const BAD_PATHS: [Option<&str>; 8] = [
    None,
    Some(""),
    Some("  "),
    Some("/tmp/x.db"),
    Some("../x.db"),
    Some("a/../../x.db"),
    Some("@state/../x.db"),
    Some("a/.."),
];

#[tokio::test]
async fn path_is_required_relative_and_inside() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    for path in BAD_PATHS {
        // the agent is never created
        let mut p = json!({"type": "create_agent", "parent_id": "kernel_state", "handler_module": HANDLER_MODULE});
        if let Some(path) = path {
            p["path"] = json!(path);
        }
        let out = call(&k, "kernel_state", p, None).await;
        let reason = if path.is_none() {
            "missing_arg"
        } else {
            "bad_arg"
        };
        assert_eq!(out["reason"], json!(reason), "{path:?}: {out}");
        assert_eq!(out["arg"], json!("path"), "{path:?}: {out}");
    }
    for good in [
        "stores/mem.db",
        "mem.db",
        "./mem.db",
        "@state/memory.db",
        "@self/m.db",
        "a..b/c.db",
        ".hidden.db",
    ] {
        let p = json!({"type": "create_agent", "parent_id": "kernel_state", "handler_module": HANDLER_MODULE, "path": good});
        let out = call(&k, "kernel_state", p, None).await;
        assert!(
            out.get("error").is_none() && out.get("reason").is_none(),
            "{good}: {out}"
        );
    }
}

#[tokio::test]
async fn path_cannot_be_dropped_by_update() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    for bad in ["", "../x", "/abs.db"] {
        let out = call(
            &k,
            "kernel_state",
            json!({"type": "update_agent", "id": "mem", "path": bad}),
            None,
        )
        .await;
        assert_eq!(out["reason"], json!("bad_arg"), "{bad}: {out}");
        assert_eq!(out["arg"], json!("path"), "{bad}: {out}");
    }
    let out = call(
        &k,
        "kernel_state",
        json!({"type": "update_agent", "id": "mem", "path": "other.db"}),
        None,
    )
    .await;
    assert!(out.get("reason").is_none(), "{out}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_out_of_the_dir_is_refused_at_boot() {
    let tmp = tempfile::TempDir::new().unwrap();
    let work = tmp.path().join("work");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, work.join("stores")).unwrap();
    let k = kernel(&work);
    add_store(&k, "stores/mem.db");
    let out = call(&k, "mem", json!({"type": "boot"}), None).await;
    assert_eq!(out["reason"], json!("bad_arg"), "{out}");
    assert_eq!(out["arg"], json!("path"), "{out}");
    assert!(
        !outside.join("mem.db").exists(),
        "nothing was created outside the dir"
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[tokio::test]
async fn boot_opens_the_file_with_its_pragmas() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "stores/mem.db");
    assert_eq!(
        call(&k, "mem", json!({"type": "boot"}), None).await,
        Value::Null
    );
    assert!(tmp.path().join("stores/mem.db").is_file());
    let c = conns(&k)
        .0
        .lock()
        .unwrap()
        .get("mem")
        .cloned()
        .expect("the open store");
    let c = c.writer.lock().unwrap();
    let pragma = |name: &str| -> rusqlite::types::Value {
        c.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        pragma("journal_mode"),
        rusqlite::types::Value::Text("wal".into())
    );
    assert_eq!(pragma("synchronous"), rusqlite::types::Value::Integer(1));
    assert_eq!(
        pragma("busy_timeout"),
        rusqlite::types::Value::Integer(5000)
    );
    assert_eq!(pragma("foreign_keys"), rusqlite::types::Value::Integer(1));
    assert_eq!(pragma("secure_delete"), rusqlite::types::Value::Integer(1));
}

fn add_store_sync(k: &Arc<Kernel>, path: &str, synchronous: &str) {
    fantastic_kernel::test_support::register(
        k,
        agent(
            "mem",
            Some(HANDLER_MODULE),
            Some("kernel_state"),
            json!({"path": path, "synchronous": synchronous}),
        ),
    );
}

/// `synchronous` picks the pragma of the opened file: `full` is 2, `normal` is 1; WAL either way.
#[tokio::test]
async fn synchronous_option_sets_the_pragma() {
    for (opt, want) in [("full", 2), ("normal", 1)] {
        let tmp = tempfile::TempDir::new().unwrap();
        let k = kernel(tmp.path());
        add_store_sync(&k, "mem.db", opt);
        assert_eq!(
            call(&k, "mem", json!({"type": "boot"}), None).await,
            Value::Null
        );
        let c = conns(&k)
            .0
            .lock()
            .unwrap()
            .get("mem")
            .cloned()
            .expect("the open store");
        let c = c.writer.lock().unwrap();
        let sync: i64 = c.query_row("PRAGMA synchronous", [], |r| r.get(0)).unwrap();
        let wal: String = c
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!((sync, wal.as_str()), (want, "wal"), "synchronous {opt}");
    }
}

/// A value other than `full` / `normal` (`off` included) is refused at boot.
#[tokio::test]
async fn synchronous_option_refuses_another_value() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store_sync(&k, "mem.db", "off");
    let out = call(&k, "mem", json!({"type": "boot"}), None).await;
    assert!(out.get("error").is_some(), "{out}");
}

/// The one number the kernel keeps whose text is not JSON (`Infinity`) cannot be
/// typed into the declared `rows`: the call is refused whole, and the store (its
/// lock) still answers.
#[tokio::test]
async fn a_row_that_is_not_json_is_refused_whole() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let inf = fantastic_kernel::test_support::non_finite("Infinity");
    assert_eq!(inf.to_string(), "Infinity", "the token under test");
    let mut bad = Map::new();
    bad.insert("id".to_string(), Value::from(2));
    bad.insert("job_id".to_string(), inf);
    let mut payload = Map::new();
    payload.insert("type".to_string(), Value::from("append"));
    payload.insert(
        "rows".to_string(),
        Value::Array(vec![json!({"id": 1}), Value::Object(bad)]),
    );
    let out = call(&k, "mem", Value::Object(payload), Some("alice")).await;
    assert_eq!(out["reason"], json!("bad_arg"), "{out}");
    let rows = call(&k, "mem", json!({"type": "read"}), Some("alice")).await;
    assert_eq!(rows["rows"], json!([]), "all or none");
    let ok = call(
        &k,
        "mem",
        json!({"type": "append", "rows": [{"id": 3, "content": "after"}]}),
        Some("alice"),
    )
    .await;
    assert_eq!(ok["appended"], json!(1), "the store still answers: {ok}");
}

#[test]
fn the_catalog_name_is_the_kind_not_the_handler_module() {
    assert_eq!(SqliteStoreBundle.name(), "sqlite_store");
    assert_eq!(HANDLER_MODULE, "sqlite_store.tools");
}

#[tokio::test]
async fn sqlite_store_refusals_are_kernel_shape() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let dup = json!({"rows": [
        {"owner": "alice", "row": {"id": 1}},
        {"owner": "alice", "row": {"id": 1}},
    ]});
    let out = call(
        &k,
        "mem",
        json!({"type": "inject", "tables": dup}),
        Some("alice"),
    )
    .await;
    assert_eq!(out["reason"], json!("exists"), "{out}");
    let sentence = out["error"].as_str().unwrap();
    assert!(
        sentence.contains("duplicate row") && sentence != "exists",
        "{out}"
    );
}

#[test]
fn path_at_state_lands_in_the_state_folder_and_a_plain_path_in_work() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    let state = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&state).unwrap();
    let real = |p: &Path| std::fs::canonicalize(p).unwrap();
    let own = Path::new("");
    let at_state = resolve_path(&rec(json!({"path": "@state/memory.db"})), &k, own).unwrap();
    assert_eq!(at_state, real(&state).join("memory.db"));
    let plain = resolve_path(&rec(json!({"path": "plain.db"})), &k, own).unwrap();
    assert_eq!(plain, real(tmp.path()).join("plain.db"));
}

#[tokio::test]
async fn append_emits_one_appended_event_per_new_row() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let state: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
    let tap = state.clone();
    k.add_state_subscriber(std::sync::Arc::new(move |ev: &Value, _body| {
        tap.lock().unwrap().push(ev.clone());
    }));
    let mut rx = k.ensure_inbox(&AgentId::from("mem"));
    let out = call(
        &k,
        "mem",
        json!({"type": "append", "rows": [{"content": "a"}, {"content": "b"}]}),
        Some("alice"),
    )
    .await;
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
    let refused = call(
        &k,
        "mem",
        json!({"type": "append", "rows": []}),
        Some("alice"),
    )
    .await;
    assert_eq!(refused["reason"], json!("bad_arg"), "{refused}");
    while let Some(item) = rx.try_recv() {
        assert_ne!(item.payload["type"], json!("appended"), "{refused}");
    }
}

#[tokio::test]
async fn stored_bytes_survive_a_reopen_of_the_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let put = |k: Arc<Kernel>| async move {
        let item = Item::new(
            AgentId::from("mem"),
            json!({"type": "put_bytes", "ref": "p1", "media_type": "image/png"}),
        )
        .with_binary_key("data", vec![9, 0, 9]);
        as_agent(
            AgentId::from("alice"),
            fantastic_kernel::test_support::send_settled(&k, vec![item]),
        )
        .await
        .remove(0)
        .result
    };
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    assert_eq!(put(Arc::clone(&k)).await["bytes"], json!(3));
    close_all(&k);
    let k2 = kernel(tmp.path());
    add_store(&k2, "mem.db");
    let out = as_agent(
        AgentId::from("alice"),
        fantastic_kernel::test_support::settled(
            &k2,
            vec![Item::new(
                AgentId::from("mem"),
                json!({"type": "get_bytes", "ref": "p1"}),
            )],
        ),
    )
    .await
    .remove(0);
    assert_eq!(
        out.result["media_type"],
        json!("image/png"),
        "{}",
        out.result
    );
    assert_eq!(out.body_bytes(), Some(&[9u8, 0, 9][..]));
}

// ─── query (issue #696) ──────────────────────────────────────────────────────

/// A kernel over `dir` with a store `mem` allowed to query `data.db` (30 rows of `t(n, s, b)`).
fn query_kernel(dir: &Path, allow: Value) -> Arc<Kernel> {
    let c = Connection::open(dir.join("data.db")).unwrap();
    c.execute_batch("CREATE TABLE t (n INTEGER, s TEXT, b BLOB); WITH RECURSIVE x(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM x WHERE i < 30) INSERT INTO t SELECT i, 'row' || i, zeroblob(4) FROM x;").unwrap();
    drop(c);
    let k = kernel(dir);
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "mem",
            Some(HANDLER_MODULE),
            Some("kernel_state"),
            json!({"path": "mem.db", "query_allow": allow}),
        ),
    );
    k
}

async fn query(k: &Arc<Kernel>, p: Value) -> Value {
    let mut p = p;
    p["type"] = json!("query");
    call(k, "mem", p, Some("alice")).await
}

#[tokio::test]
async fn query_returns_columns_and_rows_and_blobs_as_sizes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db"]));
    let out = query(
        &k,
        json!({"db": "data.db", "sql": "SELECT n, s, b FROM t WHERE n <= 2 ORDER BY n;"}),
    )
    .await;
    assert_eq!(out["columns"], json!(["n", "s", "b"]), "{out}");
    assert_eq!(
        out["rows"],
        json!([[1, "row1", {"bytes": 4}], [2, "row2", {"bytes": 4}]]),
        "{out}"
    );
    assert_eq!(out["truncated"], json!(false), "{out}");
}

#[tokio::test]
async fn query_binds_params_and_never_splices_them() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db"]));
    let out = query(&k, json!({"db": "data.db", "sql": "SELECT n FROM t WHERE n = ? AND s = ?", "params": [3, "row3"]})).await;
    assert_eq!(out["rows"], json!([[3]]), "{out}");
    let out = query(
        &k,
        json!({"db": "data.db", "sql": "SELECT n FROM t WHERE s = ?", "params": ["x' OR '1'='1"]}),
    )
    .await;
    assert_eq!(out["rows"], json!([]), "{out}");
    for bad in [json!([[1]]), json!([{"a": 1}]), json!([1, 2])] {
        let out = query(
            &k,
            json!({"db": "data.db", "sql": "SELECT n FROM t WHERE n = ?", "params": bad}),
        )
        .await;
        assert_eq!(out["reason"], json!("bad_arg"), "{bad}: {out}");
        assert_eq!(out["arg"], json!("params"), "{bad}: {out}");
    }
    let out = query(
        &k,
        json!({"db": "data.db", "sql": "SELECT n FROM t WHERE n = ?"}),
    )
    .await;
    assert_eq!(out["reason"], json!("bad_arg"), "{out}");
}

#[tokio::test]
async fn query_limit_defaults_caps_and_reports_truncated() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db"]));
    let out = query(
        &k,
        json!({"db": "data.db", "sql": "SELECT n FROM t", "limit": 10}),
    )
    .await;
    assert_eq!(out["rows"].as_array().unwrap().len(), 10, "{out}");
    assert_eq!(out["truncated"], json!(true), "{out}");
    let out = query(
        &k,
        json!({"db": "data.db", "sql": "SELECT n FROM t", "limit": 30}),
    )
    .await;
    assert_eq!(out["rows"].as_array().unwrap().len(), 30, "{out}");
    assert_eq!(out["truncated"], json!(false), "{out}");
    // default 500 and hard cap 5000, over a generated set larger than both
    let big = "WITH RECURSIVE x(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM x WHERE i < 6000) SELECT i FROM x";
    let out = query(&k, json!({"db": "data.db", "sql": big})).await;
    assert_eq!(out["rows"].as_array().unwrap().len(), 500, "{out}");
    assert_eq!(out["truncated"], json!(true), "{out}");
    let out = query(&k, json!({"db": "data.db", "sql": big, "limit": 100000})).await;
    assert_eq!(out["rows"].as_array().unwrap().len(), 5000, "{out}");
    assert_eq!(out["truncated"], json!(true), "{out}");
}

#[tokio::test]
async fn query_refuses_a_file_not_allowed_or_missing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db", "gone.db"]));
    std::fs::copy(tmp.path().join("data.db"), tmp.path().join("other.db")).unwrap();
    for db in ["other.db", "./data.db", "mem.db", "/etc/passwd"] {
        let out = query(&k, json!({"db": db, "sql": "SELECT 1"})).await;
        assert_eq!(out["reason"], json!("not_allowed"), "{db}: {out}");
    }
    let out = query(&k, json!({"db": "gone.db", "sql": "SELECT 1"})).await;
    assert_eq!(out["reason"], json!("not_found"), "{out}");
    // no allowlist at all: none
    let tmp2 = tempfile::TempDir::new().unwrap();
    let k2 = kernel(tmp2.path());
    add_store(&k2, "mem.db");
    let out = query(&k2, json!({"db": "mem.db", "sql": "SELECT 1"})).await;
    assert_eq!(out["reason"], json!("not_allowed"), "{out}");
}

#[tokio::test]
async fn query_reaches_the_stores_own_tables_only_when_its_file_is_listed() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db", "mem.db"]));
    let out = call(&k, "mem", json!({"type": "boot"}), None).await;
    assert!(out.get("reason").is_none(), "{out}");
    let out = query(
        &k,
        json!({"db": "mem.db", "sql": "SELECT COUNT(*) FROM rows"}),
    )
    .await;
    assert_eq!(out["rows"], json!([[0]]), "{out}");
}

#[tokio::test]
async fn query_refuses_two_statements_and_anything_that_writes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db"]));
    let out = query(&k, json!({"db": "data.db", "sql": "SELECT 1; SELECT 2"})).await;
    assert_eq!(out["reason"], json!("bad_arg"), "{out}");
    assert_eq!(out["arg"], json!("sql"), "{out}");
    for sql in [
        "DELETE FROM t",
        "INSERT INTO t VALUES (1, 'x', NULL)",
        "UPDATE t SET n = 0",
        "DROP TABLE t",
        "CREATE TABLE u (x)",
        "PRAGMA journal_mode = DELETE",
        "ATTACH DATABASE ':memory:' AS m",
        "VACUUM INTO 'copy.db'",
        "WITH x AS (SELECT 1) DELETE FROM t",
    ] {
        let out = query(&k, json!({"db": "data.db", "sql": sql})).await;
        assert_eq!(out["reason"], json!("bad_arg"), "{sql}: {out}");
        assert_eq!(out["arg"], json!("sql"), "{sql}: {out}");
    }
    let out = query(
        &k,
        json!({"db": "data.db", "sql": "SELECT COUNT(*) FROM t"}),
    )
    .await;
    assert_eq!(out["rows"], json!([[30]]), "nothing was written: {out}");
    assert!(!tmp.path().join("copy.db").exists());
}

#[tokio::test]
async fn query_allow_refuses_absolute_and_climbing_paths_and_empty_entries() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    for bad in ["/tmp/x.db", "../x.db", "a/../../x.db", "@state/../x.db", ""] {
        let p = json!({"type": "create_agent", "parent_id": "kernel_state", "handler_module": HANDLER_MODULE, "path": "m.db", "query_allow": [bad]});
        let out = call(&k, "kernel_state", p, None).await;
        assert_eq!(out["reason"], json!("bad_arg"), "{bad}: {out}");
        assert!(
            out["arg"].as_str().unwrap().starts_with("query_allow"),
            "{bad}: {out}"
        );
    }
    let p = json!({"type": "create_agent", "parent_id": "kernel_state", "handler_module": HANDLER_MODULE, "path": "m.db", "query_allow": ["a/data.db", "@state/x.db", "@self/y.db"]});
    let out = call(&k, "kernel_state", p, None).await;
    assert!(out.get("reason").is_none(), "{out}");
}

#[tokio::test]
async fn reflect_lists_the_allowlist_as_file_and_size_rows() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db", "gone.db"]));
    let out = call(&k, "mem", json!({"type": "reflect"}), None).await;
    let rows = out["query_allow"].as_array().unwrap();
    assert_eq!(rows[0]["file"], json!("data.db"), "{out}");
    assert!(rows[0]["size"].as_u64().unwrap() > 0, "{out}");
    assert_eq!(rows[1], json!({"file": "gone.db", "size": null}), "{out}");
}

#[tokio::test]
async fn reflect_has_no_view() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db"]));
    let out = call(&k, "mem", json!({"type": "reflect"}), None).await;
    assert!(out.get("view").is_none(), "{out}");
}

#[test]
fn renderer_is_declared() {
    let src = Handler::renderer(&SqliteStoreBundle, &Map::new()).expect("a renderer");
    assert!(src.contains("export function mount(ctx)"), "{src}");
    assert!(
        src.contains("agent.reflect()"),
        "it reads the store's reflect: {src}"
    );
    assert!(!src.contains("agent.call("), "it asks no web method: {src}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_query_allow_entry_linked_out_of_the_folder_is_refused_without_a_host_path() {
    let tmp = tempfile::TempDir::new().unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    Connection::open(outside.join("out.db")).unwrap();
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::os::unix::fs::symlink(&outside, work.join("ext")).unwrap();
    let k = query_kernel(&work, json!(["ext/out.db"]));
    let out = query(&k, json!({"db": "ext/out.db", "sql": "SELECT 1;"})).await;
    assert!(out.get("reason").is_some(), "refused: {out}");
    let text = out.to_string();
    assert!(text.contains("query_allow"), "names the field: {out}");
    assert!(
        !text.contains(&tmp.path().display().to_string()),
        "no host path: {out}"
    );
}

/// THE STORE'S WRITES ARE PUBLISHED on its own inbox, as `appended` is: a prune that
/// removed rows (`pruned {n}`), a whole-store inject (`injected {rows}`) and stored bytes
/// (`bytes_put {ref}`) — what its view (the file sizes) re-reads on. A prune that removed
/// nothing and a refused inject publish nothing.
#[tokio::test]
async fn prune_inject_and_put_bytes_are_published_on_the_stores_inbox() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let mut rx = k.ensure_inbox(&AgentId::from("mem"));
    let out = call(
        &k,
        "mem",
        json!({"type": "append", "rows": [{"content": "a"}, {"content": "b"}]}),
        Some("alice"),
    )
    .await;
    let first = out["ids"][0].clone();
    call(
        &k,
        "mem",
        json!({"type": "prune", "ids": [first]}),
        Some("alice"),
    )
    .await;
    call(
        &k,
        "mem",
        json!({"type": "prune", "ids": [424242]}),
        Some("alice"),
    )
    .await;
    let dup = json!({"rows": [{"owner": "alice", "row": {"id": 1}}, {"owner": "alice", "row": {"id": 1}}]});
    call(
        &k,
        "mem",
        json!({"type": "inject", "tables": dup}),
        Some("alice"),
    )
    .await;
    let one = json!({"rows": [{"owner": "alice", "row": {"id": 1}}]});
    call(
        &k,
        "mem",
        json!({"type": "inject", "tables": one}),
        Some("alice"),
    )
    .await;
    let item = Item::new(
        AgentId::from("mem"),
        json!({"type": "put_bytes", "ref": "p1", "media_type": "image/png"}),
    )
    .with_binary_key("data", vec![9, 0, 9]);
    as_agent(
        AgentId::from("alice"),
        fantastic_kernel::test_support::send_settled(&k, vec![item]),
    )
    .await;
    let mut got = Vec::new();
    while let Some(item) = rx.try_recv() {
        if matches!(
            item.payload["type"].as_str(),
            Some("pruned" | "injected" | "bytes_put")
        ) {
            got.push(item.into_payload());
        }
    }
    assert_eq!(
        got,
        vec![
            json!({"type": "pruned", "n": 1}),
            json!({"type": "injected", "rows": 1}),
            json!({"type": "bytes_put", "ref": "p1"}),
        ]
    );
}

/// The store's ratatui view lists rows by owner, id, kind and role and never a body.
#[test]
fn store_ratatui_view_draws_owners_and_never_a_row_body() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::SqliteStoreBundle,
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

/// SEARCH IN ANY SCRIPT AND AT ANY LENGTH: a case-insensitive substring over Cyrillic
/// (Ukrainian) text, and queries shorter than the index's three characters, answer
/// the same as longer ones.
#[tokio::test]
async fn search_is_case_insensitive_in_cyrillic_and_at_any_length() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let out = call(
        &k,
        "mem",
        json!({"type": "append", "rows": [
            {"content": "Київ — столиця України"},
            {"content": "ok, noted"},
            {"content": "Ґанок і їжак"}
        ]}),
        Some("alice"),
    )
    .await;
    let ids = out["ids"].as_array().unwrap().clone();
    let hits = |q: &'static str| {
        let k = Arc::clone(&k);
        async move {
            let r = call(
                &k,
                "mem",
                json!({"type": "search", "query": q}),
                Some("alice"),
            )
            .await;
            r["matches"]
                .as_array()
                .unwrap_or_else(|| panic!("{q}: {r}"))
                .iter()
                .map(|m| m["id"].clone())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        hits("КИЇВ").await,
        vec![ids[0].clone()],
        "upper-case Cyrillic finds lower-case"
    );
    assert_eq!(hits("україн").await, vec![ids[0].clone()]);
    assert_eq!(
        hits("ґ").await,
        vec![ids[2].clone()],
        "one Cyrillic letter, its capital in the text"
    );
    assert_eq!(
        hits("Ї").await,
        vec![ids[0].clone(), ids[2].clone()],
        "one letter in two rows"
    );
    assert_eq!(hits("OK").await, vec![ids[1].clone()], "two letters");
    assert!(hits("львів").await.is_empty());
}

thread_local! {
    /// How many documents this thread has parsed out of the file.
    pub(crate) static DOCS_PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn docs_parsed() -> usize {
    DOCS_PARSED.with(std::cell::Cell::get)
}

/// An in-memory store of `n` rows for `owner`: ids 1..=n, `kind` from `kinds` in turn, a heavy body each.
fn seeded(owner: &str, n: i64, kinds: &[&str]) -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(STORE_TEXTS.text("schema")).unwrap();
    let rows: Vec<Row> = (1..=n)
        .map(|i| rec(json!({"id": i, "kind": kinds[(i as usize) % kinds.len()], "content": "x".repeat(2000)})))
        .collect();
    Db(&c).insert(owner, &rows).unwrap();
    c
}

#[test]
fn prune_picks_its_ids_in_sql_and_loads_no_document() {
    let c = seeded("o", 200, &["call", "settle", "clear"]);
    let db = Db(&c);
    let wanted: HashSet<i64> = [150, 151, 152, 9999].into_iter().collect();
    let keep = [json!("clear")];
    let before = docs_parsed();
    let doomed = db.doomed("o", Some(100), &wanted, &keep).unwrap();
    assert_eq!(
        docs_parsed(),
        before,
        "the doomed ids come from the index, no document is read"
    );
    // the rule, spelled out over the rows
    let want: HashSet<i64> = (1..=200)
        .filter(|i| (*i as usize) % 3 != 2)
        .filter(|i| *i < 100 || wanted.contains(i))
        .collect();
    assert_eq!(doomed, want);
    // another owner's rows are never touched
    assert!(db
        .doomed("other", Some(100), &wanted, &keep)
        .unwrap()
        .is_empty());
}

/// Rows asked for by id among a kind are narrowed in SQL: only those documents are parsed.
#[test]
fn a_read_of_kind_and_ids_parses_only_the_ids() {
    let c = seeded("o", 300, &["call", "task"]);
    let db = Db(&c);
    let kinds = ["task".to_string()];
    let before = docs_parsed();
    let got = db
        .rows_between("o", None, None, &[], Some(&kinds), Some(&[2, 4, 5, 9999]))
        .unwrap();
    let mut ids: Vec<i64> = got.keys().copied().collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        vec![5],
        "only the ids asked for, of the kind (odd ids are tasks here)"
    );
    assert!(docs_parsed() - before <= 1, "no other document is parsed");
}

#[test]
fn prune_keep_holds_for_null_and_missing_kinds() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(STORE_TEXTS.text("schema")).unwrap();
    let rows: Vec<Row> = vec![
        rec(json!({"id": 1, "kind": "a", "content": "t"})),
        rec(json!({"id": 2, "content": "t"})),
        rec(json!({"id": 3, "kind": null, "content": "t"})),
        rec(json!({"id": 4, "kind": 7, "content": "t"})),
        rec(json!({"id": 5, "kind": "b", "content": "t"})),
    ];
    Db(&c).insert("o", &rows).unwrap();
    let db = Db(&c);
    let none = HashSet::new();
    let ids = |keep: &[Value]| {
        let mut v: Vec<i64> = db
            .doomed("o", Some(99), &none, keep)
            .unwrap()
            .into_iter()
            .collect();
        v.sort_unstable();
        v
    };
    assert_eq!(ids(&[]), [1, 2, 3, 4, 5]);
    assert_eq!(ids(&[json!("a")]), [2, 3, 4, 5]);
    assert_eq!(
        ids(&[Value::Null]),
        [1, 4, 5],
        "a missing kind and a null kind are the same"
    );
    assert_eq!(ids(&[json!("a"), Value::Null, json!(7)]), [5]);
}

#[test]
fn a_marker_is_found_in_the_index_and_a_page_reads_only_its_own_rows() {
    let c = seeded("o", 5000, &["call", "settle", "clear"]);
    let db = Db(&c);
    let before = docs_parsed();
    assert_eq!(db.marker("o", "clear").unwrap(), Some(5000));
    assert_eq!(db.marker("o", "none").unwrap(), None);
    assert_eq!(db.marker("other", "clear").unwrap(), None);
    let (page, total) = db
        .ids_page(
            "o",
            (Some(10), None),
            Some(&["call".to_string()]),
            false,
            Some(7),
        )
        .unwrap();
    assert_eq!((page.len(), total), (7, 1663));
    let (page, total) = db
        .ids_page("o", (None, Some(100)), None, true, Some(3))
        .unwrap();
    assert_eq!((page, total), (vec![99, 98, 97], 99));
    assert_eq!(
        docs_parsed(),
        before,
        "markers and pages are ids from the index, no document"
    );
}

#[tokio::test]
async fn a_pager_over_the_store_returns_every_row_once_with_the_same_totals() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let rows: Vec<Value> = (0..25)
        .map(|i| json!({"kind": if i % 2 == 0 { "call" } else { "settle" }, "content": i}))
        .collect();
    call(
        &k,
        "mem",
        json!({"type": "append", "rows": rows}),
        Some("alice"),
    )
    .await;
    let mut seen: Vec<Value> = Vec::new();
    let mut after = Value::Null;
    loop {
        let mut q = json!({"type": "read", "kinds": ["call"], "limit": 4});
        if !after.is_null() {
            q["after"] = after.clone();
        }
        let out = call(&k, "mem", q, Some("alice")).await;
        assert!(out.get("error").is_none(), "{out}");
        seen.extend(
            out["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["content"].clone()),
        );
        after = out["next"].clone();
        if after.is_null() {
            break;
        }
    }
    assert_eq!(
        seen,
        (0..25).step_by(2).map(|i| json!(i)).collect::<Vec<_>>()
    );
    let newest = call(
        &k,
        "mem",
        json!({"type": "read", "order": "desc", "limit": 2}),
        Some("alice"),
    )
    .await;
    assert_eq!(newest["total"], json!(25));
    assert_eq!(newest["rows"][0]["content"], json!(24));
    assert!(!newest["next"].is_null());
}

#[tokio::test]
async fn from_last_kind_reads_from_the_newest_marker() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let kinds = ["a", "clear", "b", "clear", "c", "d"];
    let rows: Vec<Value> = kinds
        .iter()
        .enumerate()
        .map(|(i, kind)| json!({"kind": kind, "content": i}))
        .collect();
    call(
        &k,
        "mem",
        json!({"type": "append", "rows": rows}),
        Some("alice"),
    )
    .await;
    let out = call(
        &k,
        "mem",
        json!({"type": "read", "from_last_kind": "clear"}),
        Some("alice"),
    )
    .await;
    let got: Vec<Value> = out["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["content"].clone())
        .collect();
    assert_eq!(got, [json!(3), json!(4), json!(5)]);
    assert_eq!(out["total"], json!(3));
    let out = call(
        &k,
        "mem",
        json!({"type": "read", "from_last_kind": "clear", "kinds": ["d", "clear"]}),
        Some("alice"),
    )
    .await;
    let got: Vec<Value> = out["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["content"].clone())
        .collect();
    assert_eq!(got, [json!(3), json!(5)]);
    let out = call(
        &k,
        "mem",
        json!({"type": "read", "from_last_kind": "absent"}),
        Some("alice"),
    )
    .await;
    assert_eq!(out["total"], json!(6), "no marker: every row");
}

/// A write under way on the store `mem` of `k`, until the function returned is called.
fn writing(k: &Arc<Kernel>) -> impl FnOnce() {
    let held = conns(k)
        .get(&AgentId::from("mem"))
        .expect("the store is open");
    let (locked_tx, locked_rx) = std::sync::mpsc::channel::<()>();
    let (free_tx, free_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _guard = held.writer.lock().unwrap();
        locked_tx.send(()).unwrap();
        let _ = free_rx.recv();
    });
    locked_rx.recv().unwrap();
    move || {
        free_tx.send(()).unwrap();
        holder.join().unwrap();
    }
}

/// A store call that takes a long time on the connection holds a blocking-pool thread, not the
/// runtime's only worker: another task on that runtime keeps running meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_slow_store_call_leaves_the_one_worker_free() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    assert!(call(&k, "mem", json!({"type": "boot"}), None)
        .await
        .get("error")
        .is_none());
    let end = writing(&k);
    let k2 = Arc::clone(&k);
    let row = json!({"type": "append", "rows": [{"content": "x"}]});
    let append = tokio::spawn(async move { call(&k2, "mem", row, Some("alice")).await });
    let started = std::time::Instant::now();
    for _ in 0..10 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "a timer ran on time while the write waited"
    );
    assert!(
        !append.is_finished(),
        "the write is still waiting for the connection"
    );
    end();
    let out = append.await.unwrap();
    assert!(out.get("error").is_none(), "{out}");
}

/// #1356: the search asks the text index ONCE and narrows its hits to the owner. Asked per row
/// of the owner, a chat of 37,000 rows took minutes.
#[test]
fn a_search_asks_the_index_once() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(STORE_TEXTS.text("schema")).unwrap();
    let mut st = c
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            STORE_TEXTS.text("text_match")
        ))
        .unwrap();
    let steps: Vec<String> = st
        .query_map(params!["g1|alice", "\"abc\""], |r| r.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(steps[0].contains("VIRTUAL TABLE"), "{steps:?}");
    assert!(steps[1].contains("INTEGER PRIMARY KEY"), "{steps:?}");
}

/// `f` within a time no waiting call would keep.
async fn soon<T>(what: &str, f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(20), f)
        .await
        .unwrap_or_else(|_| panic!("{what} waits"))
}

/// A store `mem` with two rows and the bytes `img-1` of `alice`.
async fn a_store_in_use(dir: &Path) -> Arc<Kernel> {
    let k = kernel(dir);
    add_store(&k, "mem.db");
    let rows = json!({"type": "append", "rows": [{"id": 1, "content": "old news"}, {"id": 2, "content": "a second"}]});
    let out = call(&k, "mem", rows, Some("alice")).await;
    assert!(out.get("error").is_none(), "{out}");
    let put = json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"});
    bytes(&k, put, vec![1, 0, 2]).await;
    k
}

/// `payload` sent to `mem` by `alice` with `data` as its body.
async fn bytes(k: &Arc<Kernel>, payload: Value, data: Vec<u8>) -> fantastic_kernel::Outcome {
    fantastic_kernel::test_support::bookkeeping_for_with_body(
        k,
        &AgentId::from("mem"),
        &AgentId::from("alice"),
        payload,
        fantastic_kernel::Blob::key("data", data),
    )
    .await
    .expect("the store is up")
}

/// A read under way on `mem`, its rows as they were when this returns; the sender ends it.
async fn a_long_read(
    k: &Arc<Kernel>,
) -> (tokio::task::JoinHandle<Value>, std::sync::mpsc::Sender<()>) {
    let (began_tx, began_rx) = tokio::sync::oneshot::channel::<()>();
    let (free_tx, free_rx) = std::sync::mpsc::channel::<()>();
    let k = Arc::clone(k);
    let read = tokio::spawn(async move {
        SqliteStoreBundle
            .reading(&AgentId::from("mem"), &k, move |db, _| {
                db.ids("g1|alice").map_err(db_err)?;
                began_tx.send(()).unwrap();
                let _ = free_rx.recv();
                Ok(json!(db.ids("g1|alice").map_err(db_err)?))
            })
            .await
    });
    began_rx.await.unwrap();
    (read, free_tx)
}

/// #1356: every verb that only reads answers while a write holds the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_waits_for_no_write() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let end = writing(&k);
    let read = |p: Value| call(&k, "mem", p, Some("alice"));
    let out = soon("a read", read(json!({"type": "read"}))).await;
    assert_eq!(out["total"], json!(2), "{out}");
    let out = soon("a search", read(json!({"type": "search", "query": "news"}))).await;
    assert_eq!(out["matches"][0]["id"], json!(1), "{out}");
    let out = soon("a reflect", read(json!({"type": "reflect"}))).await;
    assert_eq!(out["rows"], json!(2), "{out}");
    let out = soon("a dump", read(json!({"type": "dump"}))).await;
    assert_eq!(out["tables"]["rows"].as_array().map(Vec::len), Some(2));
    let got = bytes(&k, json!({"type": "get_bytes", "ref": "img-1"}), Vec::new());
    assert!(soon("get_bytes", got).await.body_bytes().is_some());
    end();
}

/// #1356: a write waits for no read. The read under way keeps the rows it began with; one that
/// begins after the write has the new row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_waits_for_no_read_and_the_next_read_has_its_row() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let (read, end) = a_long_read(&k).await;
    let row = json!({"type": "append", "rows": [{"id": 3, "content": "fresh news"}]});
    let out = soon("an append", call(&k, "mem", row, Some("alice"))).await;
    assert_eq!(out["ids"], json!([3]), "{out}");
    let found = soon("a search", search_ids(&k, "news")).await;
    assert_eq!(found, [json!(1), json!(3)]);
    end.send(()).unwrap();
    assert_eq!(read.await.unwrap(), json!([1, 2]));
}

/// Whether the store's file or its WAL holds `text`.
fn on_disk(dir: &Path, text: &str) -> bool {
    ["mem.db", "mem.db-wal"].iter().any(|f| {
        let held = std::fs::read(dir.join(f)).unwrap_or_default();
        held.windows(text.len()).any(|w| w == text.as_bytes())
    })
}

/// `text` leaves the disk, and nothing calls the store meanwhile.
async fn off_the_disk(dir: &Path, text: &str) {
    soon("the fold", async {
        while on_disk(dir, text) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// #1356: what a prune removed leaves the disk once the read that began before it ends; with no
/// read under way it is gone when the prune answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prune_beside_a_read_leaves_the_disk_when_the_read_ends() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let on_disk = |text: &str| on_disk(tmp.path(), text);
    assert!(on_disk("old news"));
    let prune = |id: i64| json!({"type": "prune", "ids": [id]});
    let (read, end) = a_long_read(&k).await;
    let out = soon("a prune", call(&k, "mem", prune(1), Some("alice"))).await;
    assert_eq!(out["pruned"], json!(1), "{out}");
    end.send(()).unwrap();
    assert_eq!(read.await.unwrap(), json!([1, 2]));
    off_the_disk(tmp.path(), "old news").await;
    call(&k, "mem", prune(2), Some("alice")).await;
    assert!(!on_disk("a second"), "no read was under way");
}

/// What the test below runs at the end of the prune's fold, before the prune knows how it went.
static AT_THE_FOLDS_END: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);

/// #1356: the fold meets a read, and that read ends before the prune has heard so: the text
/// leaves the disk all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_that_ends_as_the_fold_meets_it_has_it_made() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let (read, end) = a_long_read(&k).await;
    let (over_tx, over_rx) = std::sync::mpsc::channel();
    tokio::spawn(async move { over_tx.send(read.await.unwrap()) });
    *AT_THE_FOLDS_END.lock().unwrap() = Some(Box::new(move || {
        end.send(()).unwrap();
        assert_eq!(over_rx.recv().unwrap(), json!([1, 2]));
    }));
    let mem = conns(&k).get(&AgentId::from("mem")).unwrap();
    mem.writer.lock().unwrap().profile(Some(|sql, _| {
        if sql.contains("wal_checkpoint") {
            if let Some(f) = AT_THE_FOLDS_END.lock().unwrap().take() {
                f();
            }
        }
    }));
    let prune = json!({"type": "prune", "ids": [1]});
    let out = soon("a prune", call(&k, "mem", prune, Some("alice"))).await;
    assert_eq!(out["pruned"], json!(1), "{out}");
    assert!(AT_THE_FOLDS_END.lock().unwrap().is_none(), "the fold ran");
    off_the_disk(tmp.path(), "old news").await;
}

/// #1356: a `query` of the store's own file holds its pages too: a fold it was in the way of is
/// made when it ends, here with its caller gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_query_of_the_stores_own_file_has_the_fold_made_when_it_ends() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["mem.db"]));
    let append = |id: i64| json!({"type": "append", "rows": [{"id": id, "content": format!("old news {id}.")}]});
    call(&k, "mem", append(1), Some("alice")).await;
    let endless = "WITH RECURSIVE c(x) AS (SELECT count(*) FROM rows UNION ALL SELECT x+1 FROM c) SELECT count(*) FROM c";
    let asked = serde_json::from_value(json!({"db": "mem.db", "sql": endless})).unwrap();
    let running = tokio::spawn({
        let k = Arc::clone(&k);
        async move {
            SqliteStoreBundle
                .query(&AgentId::from("mem"), asked, &k)
                .await
        }
    });
    let mem = conns(&k).get(&AgentId::from("mem")).unwrap();
    // until the query is under way and a prune's fold meets it
    let met = soon("the query", async {
        for id in 2.. {
            call(&k, "mem", append(id), Some("alice")).await;
            let prune = json!({"type": "prune", "ids": [id]});
            call(&k, "mem", prune, Some("alice")).await;
            if mem.unfolded.load(Ordering::Acquire) {
                return id;
            }
        }
        unreachable!()
    })
    .await;
    let text = format!("old news {met}.");
    assert!(on_disk(tmp.path(), &text));
    running.abort();
    off_the_disk(tmp.path(), &text).await;
}

/// #1356: a prune beside a read, and the process is killed before the read ends: the next one takes
/// the text off the disk when it opens the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_opened_after_a_kill_takes_a_prunes_text_off_the_disk() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let (read, end) = a_long_read(&k).await;
    let prune = json!({"type": "prune", "ids": [1]});
    let out = soon("a prune", call(&k, "mem", prune, Some("alice"))).await;
    assert_eq!(out["pruned"], json!(1), "{out}");
    // the files as a kill now would leave them
    let left = tempfile::TempDir::new().unwrap();
    for f in ["mem.db", "mem.db-wal"] {
        std::fs::copy(tmp.path().join(f), left.path().join(f)).unwrap();
    }
    end.send(()).unwrap();
    read.await.unwrap();
    assert!(on_disk(left.path(), "old news"));
    let k = kernel(left.path());
    add_store(&k, "mem.db");
    let out = call(&k, "mem", json!({"type": "read"}), Some("alice")).await;
    assert_eq!(out["total"], json!(1), "{out}");
    assert!(!on_disk(left.path(), "old news"));
}

/// #1356: reads that end while a write holds the store and a fold is still to be made leave one
/// task waiting for it, not one each: the reads after them have a thread.
#[test]
fn reads_that_end_beside_a_write_leave_one_fold_waiting() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let k = a_store_in_use(tmp.path()).await;
        let mem = conns(&k).get(&AgentId::from("mem")).unwrap();
        let end = writing(&k);
        mem.unfolded.store(true, Ordering::Release);
        for _ in 0..8 {
            let read = call(&k, "mem", json!({"type": "read"}), Some("alice"));
            let out = soon("a read", read).await;
            assert_eq!(out["total"], json!(2), "{out}");
        }
        end();
    });
}

/// #1356: however many calls read at once, a store has no more files open than its share of what
/// the process may open: the rest wait their turn, and each has its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_reads_at_once_take_turns() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let reads = (0..300).map(|_| {
        let (k, now, most) = (Arc::clone(&k), Arc::clone(&now), Arc::clone(&most));
        tokio::spawn(async move {
            SqliteStoreBundle
                .reading(&AgentId::from("mem"), &k, move |db, _| {
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    let ids = db.ids("g1|alice").map_err(db_err);
                    now.fetch_sub(1, Ordering::SeqCst);
                    Ok(json!(ids?))
                })
                .await
        })
    });
    let reads: Vec<_> = reads.collect();
    for read in reads {
        assert_eq!(soon("a read", read).await.unwrap(), json!([1, 2]));
    }
    let most = most.load(Ordering::SeqCst);
    assert!(most <= READERS, "{most} at once");
}

/// #1356: a read whose caller is gone ends, in a statement and between two: nothing holds the
/// store when it is closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_ends_with_its_caller() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let mem = AgentId::from("mem");
    let brief = std::time::Duration::from_millis(100);
    let endless =
        "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c) SELECT count(*) FROM c";
    let statement = SqliteStoreBundle.reading(&mem, &k, move |db, _| {
        let n: i64 = db.0.query_row(endless, [], |r| r.get(0)).map_err(db_err)?;
        Ok(json!(n))
    });
    assert!(tokio::time::timeout(brief, statement).await.is_err());
    let between = SqliteStoreBundle.reading(&mem, &k, |db, gone| loop {
        going_on(gone)?;
        db.any("g1|alice").map_err(db_err)?;
    });
    assert!(tokio::time::timeout(brief, between).await.is_err());
    let busy = close_all_within(&k, std::time::Duration::from_secs(20));
    assert!(busy.is_empty(), "{busy:?}");
}

/// A store a read still holds is not waited on for ever: `close_all` gives it its time, leaves it
/// open, names it, and closes the others.
#[tokio::test]
async fn close_all_names_a_store_that_stays_busy_and_closes_the_rest() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "busy.db");
    fantastic_kernel::test_support::register(
        &k,
        agent(
            "idle",
            Some(HANDLER_MODULE),
            Some("kernel_state"),
            json!({"path": "idle.db"}),
        ),
    );
    for id in ["mem", "idle"] {
        assert!(call(&k, id, json!({"type": "boot"}), None)
            .await
            .get("error")
            .is_none());
    }
    let end = writing(&k);
    let started = std::time::Instant::now();
    let lines = close_all_within(&k, std::time::Duration::from_millis(150));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "it did not wait for the holder"
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("sqlite_store mem: "), "{lines:?}");
    end();
}

/// The search answers for `q` as the ids of the matching rows.
async fn search_ids(k: &Arc<Kernel>, q: &str) -> Vec<Value> {
    let r = call(
        k,
        "mem",
        json!({"type": "search", "query": q}),
        Some("alice"),
    )
    .await;
    r["matches"]
        .as_array()
        .unwrap_or_else(|| panic!("{q}: {r}"))
        .iter()
        .map(|m| m["id"].clone())
        .collect()
}

#[tokio::test]
async fn the_text_index_keeps_no_copy_of_the_text() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let out = call(
        &k,
        "mem",
        json!({"type": "append", "rows": [
            {"content": "alpha \"quoted\" and [bracketed]*"},
            {"content": "beta gamma"}
        ]}),
        Some("alice"),
    )
    .await;
    let ids = out["ids"].as_array().unwrap().clone();
    assert_eq!(search_ids(&k, "gamma").await, vec![ids[1].clone()]);
    assert_eq!(search_ids(&k, "\"quoted\"").await, vec![ids[0].clone()]);
    assert_eq!(search_ids(&k, "[bracketed]*").await, vec![ids[0].clone()]);
    assert_eq!(
        call(
            &k,
            "mem",
            json!({"type": "prune", "ids": [ids[1].clone()]}),
            Some("alice")
        )
        .await
        .get("reason"),
        None
    );
    assert!(
        search_ids(&k, "gamma").await.is_empty(),
        "a deleted row leaves the index"
    );
    close_all(&k);
    let c = Connection::open(tmp.path().join("mem.db")).unwrap();
    let sql: String = c
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'text_idx'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sql.contains("contentless_delete"), "{sql}");
    let content_tables: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'text_idx_content'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        content_tables, 0,
        "the index has no content table to hold the text"
    );
    let left: i64 = c
        .query_row("SELECT COUNT(*) FROM text_ids", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 1);
}

#[tokio::test]
async fn an_index_that_kept_its_text_is_rebuilt_once_at_open_with_the_same_answers() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("mem.db");
    {
        let c = Connection::open(&path).unwrap();
        c.execute_batch(STORE_TEXTS.text("schema")).unwrap();
        c.execute_batch(
            "DROP TRIGGER rows_text_gone; DROP TABLE text_idx; DROP TABLE text_ids;
             CREATE VIRTUAL TABLE text_idx USING fts5 (owner UNINDEXED, id UNINDEXED, text, tokenize = 'trigram case_sensitive 1');
             CREATE TRIGGER rows_text_gone AFTER DELETE ON rows BEGIN
               DELETE FROM text_idx WHERE owner = old.owner AND id = old.id;
             END;",
        )
        .unwrap();
        for (id, text) in [(1, "Old Alpha text"), (2, "second row, other words")] {
            c.execute(
                "INSERT INTO rows (owner, id, doc) VALUES ('g1|alice', ?1, ?2)",
                params![id, json!({"id": id, "content": text}).to_string()],
            )
            .unwrap();
            c.execute(
                "INSERT INTO text_idx (owner, id, text) VALUES ('g1|alice', ?1, ?2)",
                params![id, text.to_lowercase()],
            )
            .unwrap();
        }
    }
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    assert_eq!(search_ids(&k, "ALPHA").await, vec![json!(1)]);
    assert_eq!(search_ids(&k, "other words").await, vec![json!(2)]);
    assert_eq!(search_ids(&k, "ro").await, vec![json!(2)]);
    close_all(&k);
    let c = Connection::open(&path).unwrap();
    let sql: String = c
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'text_idx'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sql.contains("contentless_delete"), "{sql}");
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM text_ids", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 2);
    drop(c);
    // a second open finds the new index and builds nothing again
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    assert_eq!(search_ids(&k, "ALPHA").await, vec![json!(1)]);
    close_all(&k);
    let c = Connection::open(&path).unwrap();
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM text_ids", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 2);
}

#[tokio::test]
async fn a_failed_index_rebuild_rolls_back_whole_and_the_next_open_retries() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("mem.db");
    {
        let c = Connection::open(&path).unwrap();
        c.execute_batch(STORE_TEXTS.text("schema")).unwrap();
        c.execute_batch(
            "DROP TRIGGER rows_text_gone; DROP TABLE text_idx;
             CREATE VIRTUAL TABLE text_idx USING fts5 (text, tokenize = 'trigram case_sensitive 1');
             CREATE TRIGGER rows_text_gone AFTER DELETE ON rows BEGIN
               DELETE FROM text_ids WHERE owner = old.owner AND id = old.id;
             END;
             INSERT INTO rows (owner, id, doc) VALUES ('g1|alice', 1, '{\"id\":1,\"content\":\"Old Alpha\"}');
             CREATE TRIGGER no_ids BEFORE INSERT ON text_ids BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    }
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let r = call(
        &k,
        "mem",
        json!({"type": "search", "query": "alpha"}),
        Some("alice"),
    )
    .await;
    assert!(r.get("reason").is_some(), "{r}");
    close_all(&k);
    let c = Connection::open(&path).unwrap();
    let sql: String = c
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'text_idx'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        !sql.contains("contentless_delete"),
        "the failed rebuild left the old index in place: {sql}"
    );
    c.execute_batch("DROP TRIGGER no_ids").unwrap();
    drop(c);
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    assert_eq!(search_ids(&k, "alpha").await, vec![json!(1)]);
}

/// The query refusals read their texts from `res/refusals.txt` (#760), word for word what
/// the code built before.
#[tokio::test]
async fn the_query_refusals_read_their_texts_from_the_resource_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db", "gone.db"]));
    let cases = [
        (
            json!({"db": "other.db", "sql": "SELECT 1"}),
            "sqlite_store: query: \"other.db\" is not in this store's query_allow",
        ),
        (
            json!({"db": "gone.db", "sql": "SELECT 1"}),
            "sqlite_store: query: \"gone.db\" does not exist",
        ),
        (
            json!({"db": "data.db", "sql": "  "}),
            "sqlite_store: query: `sql` holds no statement",
        ),
        (
            json!({"db": "data.db", "sql": "SELECT 1; SELECT 2"}),
            "sqlite_store: query: one statement only",
        ),
        (
            json!({"db": "data.db", "sql": "DELETE FROM t"}),
            "sqlite_store: query: only a read-only select is allowed",
        ),
        (
            json!({"db": "data.db", "sql": "SELECT ?1, ?2", "params": [1]}),
            "sqlite_store: query: the statement has 2 placeholder(s), `params` has 1",
        ),
    ];
    for (p, want) in cases {
        let out = query(&k, p.clone()).await;
        assert_eq!(out["error"], json!(want), "{p}: {out}");
    }
    let out = query(&k, json!({"db": "other.db", "sql": "SELECT 1"})).await;
    assert_eq!(
        out["hint"],
        json!("name one entry of the record's `query_allow`, as written there")
    );
}

/// Every refusal key with the parameters the code renders it with (#760): each key is named by
/// the code and renders with exactly these parameters (a mismatch panics). The texts themselves
/// live only in `res/refusals.txt`.
#[test]
fn every_refusal_key_is_used_and_renders_with_its_parameters() {
    let cases: [(&str, &[(&str, &str)]); 33] = [
        ("no_guid", &[]),
        ("no_guid_hint", &[]),
        ("no_origin", &[]),
        ("no_origin_hint", &[]),
        ("query_bad", &[("msg", "m")]),
        ("query_not_allowed", &[("db", "\"a.db\"")]),
        ("query_not_allowed_hint", &[]),
        ("query_no_file", &[("db", "\"a.db\"")]),
        ("query_limit", &[]),
        ("query_param_number", &[("n", "1e400")]),
        ("query_param_kind", &[]),
        ("query_cannot_open", &[("db", "\"a.db\""), ("e", "busy")]),
        ("query_no_statement", &[]),
        ("query_read_only", &[]),
        ("query_one_statement", &[]),
        ("query_one_statement_err", &[("e", "near x")]),
        ("query_placeholders", &[("have", "2"), ("got", "1")]),
        ("query_allow_unresolved", &[]),
        ("record_path", &[("e", "missing field")]),
        ("db_error", &[("e", "disk I/O error")]),
        ("path_root", &[("e", "no folder")]),
        ("path_io", &[("path", "/w"), ("e", "denied")]),
        ("no_disk", &[]),
        ("path_escapes", &[("path", "\"../x\"")]),
        ("record_bad", &[("e", "bad")]),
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

/// `dump` never shows raw bytes, so `inject` of a dump keeps the ones there (#1325).
#[tokio::test]
async fn a_store_restored_from_its_own_dump_keeps_its_bytes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let rows = json!({"type": "append", "rows": [{"id": 1, "content": "a"}]});
    call(&k, "mem", rows, Some("alice")).await;
    let as_alice = |item| {
        as_agent(
            AgentId::from("alice"),
            fantastic_kernel::test_support::send_settled(&k, vec![item]),
        )
    };
    let put = json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"});
    as_alice(Item::new(AgentId::from("mem"), put).with_binary_key("data", vec![1, 2])).await;
    let tables = call(&k, "mem", json!({"type": "dump"}), None).await["tables"].clone();
    let out = call(&k, "mem", json!({"type": "inject", "tables": tables}), None).await;
    assert_eq!(out, json!({"rows": 1}));
    let get = json!({"type": "get_bytes", "ref": "img-1"});
    let got = as_alice(Item::new(AgentId::from("mem"), get))
        .await
        .remove(0);
    assert_eq!(got.body_bytes(), Some(&[1u8, 2][..]), "{}", got.result);
}

/// A `query` that never ends stops when its call is cancelled (#1325). While it runs it
/// holds a read lock on the file, so another connection cannot take it whole.
#[test]
fn a_cancelled_query_stops_its_statement() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (ran, stopped) = rt.block_on(async {
        let k = query_kernel(tmp.path(), json!(["data.db"]));
        let sql = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c) SELECT count(*) FROM c, t";
        let ack = as_agent(
            AgentId::from("alice"),
            k.call(
                Item::new(
                    AgentId::from("mem"),
                    json!({"type": "query", "db": "data.db", "sql": sql}),
                ),
                |_| async {},
            ),
        )
        .await;
        let pid = ack.pid.expect("accepted");
        let other = Connection::open(tmp.path().join("data.db")).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        let free = || other.execute_batch("BEGIN EXCLUSIVE; COMMIT;").is_ok();
        let until = |want: bool| {
            let t = std::time::Instant::now();
            while t.elapsed() < std::time::Duration::from_secs(5) {
                if free() == want {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            false
        };
        let ran = until(false);
        k.cancel_task(&pid).await;
        (ran, until(true))
    });
    // a statement still running would hold the runtime's drop for ever
    rt.shutdown_background();
    assert!(ran, "the statement was running");
    assert!(
        stopped,
        "the statement still runs after its call was cancelled"
    );
}

/// #1323: the first callers of a store come together; one opens the file and builds the old
/// index again, the others wait for that one connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callers_that_come_together_rebuild_an_old_index_once() {
    const ROWS: i64 = 1500;
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("mem.db");
    {
        let c = Connection::open(&path).unwrap();
        c.execute_batch(STORE_TEXTS.text("schema")).unwrap();
        c.execute_batch(
            "DROP TRIGGER rows_text_gone; DROP TABLE text_idx;
             CREATE VIRTUAL TABLE text_idx USING fts5 (text, tokenize = 'trigram case_sensitive 1');
             CREATE TABLE built (id INTEGER);
             CREATE TRIGGER count_built AFTER INSERT ON text_ids BEGIN INSERT INTO built VALUES (new.id); END;
             BEGIN;",
        )
        .unwrap();
        for id in 1..=ROWS {
            c.execute(
                "INSERT INTO rows (owner, id, doc) VALUES ('g1|alice', ?1, ?2)",
                params![
                    id,
                    json!({"id": id, "content": format!("row {id} alpha")}).to_string()
                ],
            )
            .unwrap();
        }
        c.execute_batch("COMMIT").unwrap();
    }
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let callers: Vec<_> = (0..6)
        .map(|_| {
            let k = Arc::clone(&k);
            tokio::spawn(async move { search_ids(&k, "row 1500 alpha").await })
        })
        .collect();
    for c in callers {
        assert_eq!(c.await.unwrap(), vec![json!(ROWS)]);
    }
    close_all(&k);
    let c = Connection::open(&path).unwrap();
    let built: i64 = c
        .query_row("SELECT COUNT(*) FROM built", [], |r| r.get(0))
        .unwrap();
    assert_eq!(built, ROWS, "each row was indexed once");
}

/// #1324: `keep_memory` leaves the file of a store inside the deleted subtree.
#[tokio::test]
async fn keep_memory_leaves_the_file_of_a_store_in_the_deleted_subtree() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    for (top, store, file) in [("a", "a_mem", "a.db"), ("b", "b_mem", "b.db")] {
        fantastic_kernel::test_support::adopt(
            &k,
            agent(top, None, Some("kernel_state"), json!({})),
        );
        fantastic_kernel::test_support::adopt(
            &k,
            agent(
                store,
                Some(HANDLER_MODULE),
                Some(top),
                json!({"path": file}),
            ),
        );
        let rows = json!({"type": "append", "rows": [{"content": "kept"}]});
        let r = call(&k, store, rows, None).await;
        assert_eq!(r["appended"], json!(1), "{r}");
        let r = call(&k, store, json!({"type": "read"}), None).await;
        assert_eq!(r["total"], json!(1), "{r}");
    }
    for (id, keep) in [("a", true), ("b", false)] {
        let del = json!({"type": "delete_agent", "id": id, "keep_memory": keep});
        let r = call(&k, "kernel", del, None).await;
        assert_eq!(r["deleted"], json!(true), "{r}");
    }
    assert!(tmp.path().join("a.db").exists(), "kept");
    // #1356: with every row in it, its WAL folded by the connection that closed last
    for beside in ["a.db-wal", "a.db-shm"] {
        assert!(!tmp.path().join(beside).exists(), "{beside}");
    }
    assert!(
        !tmp.path().join("b.db").exists(),
        "a plain delete removes it"
    );
}

/// #1324: a prune that leaves its caller no row takes the caller's bytes, whatever its bound.
#[tokio::test]
async fn a_prune_that_leaves_no_row_takes_the_bytes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let rows =
        json!({"type": "append", "rows": [{"id": 1, "content": "x"}, {"id": 2, "content": "y"}]});
    call(&k, "mem", rows, Some("alice")).await;
    let put = json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/png"});
    bytes(&k, put, vec![1, 0, 2]).await;
    for (before, held) in [(2, true), (3, false)] {
        let prune = json!({"type": "prune", "before_id": before});
        call(&k, "mem", prune, Some("alice")).await;
        let get = json!({"type": "get_bytes", "ref": "img-1"});
        let got = bytes(&k, get, Vec::new()).await.body_bytes().is_some();
        assert_eq!(got, held, "below {before}");
    }
}

// ─── a call the store cannot key ─────────────────────────────────────────────

/// The root's guid, set or taken away (an empty one is none).
fn set_guid(k: &Arc<Kernel>, guid: &str) {
    let patch = rec(json!({"guid": guid}));
    fantastic_kernel::test_support::update(k, &AgentId::from("kernel_state"), patch);
}

/// Every verb that keys rows or bytes by its caller.
fn keyed_calls() -> Vec<Value> {
    vec![
        json!({"type": "append", "rows": [{"id": 9, "content": "new"}]}),
        json!({"type": "read"}),
        json!({"type": "search", "query": "news"}),
        json!({"type": "prune", "before_id": 1_000}),
        json!({"type": "copy", "from": "alice", "to": "alice"}),
        json!({"type": "put_bytes", "ref": "img-1", "media_type": "image/gif"}),
        json!({"type": "get_bytes", "ref": "img-1"}),
    ]
}

/// What `alice` holds: every row, and the bytes `img-1`.
async fn alices(k: &Arc<Kernel>) -> (Value, Value, Option<Vec<u8>>) {
    let rows = call(k, "mem", json!({"type": "read"}), Some("alice")).await;
    let get = json!({"type": "get_bytes", "ref": "img-1"});
    let got = bytes(k, get, Vec::new()).await;
    let body = got.body_bytes().map(<[u8]>::to_vec);
    (rows["rows"].clone(), got.result, body)
}

/// A kernel whose root holds no guid yet has nothing to key a row by: every such verb is
/// refused and told to boot the root, and what the file held is there once the guid is.
#[tokio::test]
async fn without_a_guid_every_keyed_verb_is_refused_and_nothing_changes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = a_store_in_use(tmp.path()).await;
    let before = alices(&k).await;
    assert_eq!(before.2, Some(vec![1, 0, 2]));
    set_guid(&k, "");
    for payload in keyed_calls() {
        let out = bytes(&k, payload.clone(), vec![7]).await;
        assert_eq!(
            out.result,
            json!({
                "error": "sqlite_store: this kernel has no guid yet — the store keys every row by it",
                "reason": "not_found",
                "hint": "boot the kernel root first (it mints the guid)",
            }),
            "{payload}"
        );
        assert!(out.body.is_none(), "{payload}");
    }
    set_guid(&k, "g1");
    assert_eq!(alices(&k).await, before);
}

/// `payload` to the store's handler itself, in whatever origin scope the test runs in.
async fn handled(k: &Arc<Kernel>, payload: &Value) -> (Value, bool) {
    let call = match <verbs::Call as fantastic_kernel::verbs::Parse>::parse("mem", payload, &[]) {
        Ok(call) => call,
        Err(refused) => panic!("{payload}: {refused}"),
    };
    let body = Some(Blob::key("data", vec![7]));
    let (reply, body) = SqliteStoreBundle
        .handle_binary(&AgentId::from("mem"), call, body, k)
        .await
        .unwrap();
    (reply.unwrap(), body.is_some())
}

/// Work that lost its identity (a bare `tokio::spawn`: no origin scope at all) is nobody,
/// never the operator: it reads none of the operator's rows and writes none.
#[tokio::test]
async fn a_call_with_no_origin_is_never_the_operator() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let rows = json!({"type": "append", "rows": [{"id": 1, "content": "old news"}]});
    let r = call(&k, "mem", rows, None).await;
    assert_eq!(r["appended"], json!(1), "{r}");
    for payload in keyed_calls() {
        let (r, body) = handled(&k, &payload).await;
        assert_eq!(
            r,
            json!({
                "error": "sqlite_store: a call with no origin is refused — work that lost its \
                          identity is never the operator",
                "reason": "not_found",
                "hint": "spawn work with spawn_inherit or spawn_task so it keeps its identity",
            }),
            "{payload}"
        );
        assert!(!body, "{payload}");
    }
    let r = call(&k, "mem", json!({"type": "read"}), None).await;
    assert_eq!(r["rows"], json!([{"id": 1, "content": "old news"}]), "{r}");
    let get = json!({"type": "get_bytes", "ref": "img-1"});
    let r = fantastic_kernel::send::as_operator(handled(&k, &get)).await;
    assert_eq!(
        r.0["reason"],
        json!("not_found"),
        "no bytes were kept: {}",
        r.0
    );
    assert_eq!(
        r.0["ref"],
        json!("img-1"),
        "the operator is let in: {}",
        r.0
    );
}

// ─── a file the store cannot open ────────────────────────────────────────────

/// What a store that cannot open its file answers: boot, a write and a read give `reason`
/// and a text holding `words`; `reflect` still answers, its counts unknown.
async fn refuses_to_open(k: &Arc<Kernel>, reason: &str, words: &str) {
    for payload in [
        json!({"type": "boot"}),
        json!({"type": "append", "rows": [{"id": 1}]}),
        json!({"type": "read"}),
        json!({"type": "dump"}),
    ] {
        let r = call(k, "mem", payload.clone(), None).await;
        assert_eq!(r["reason"], json!(reason), "{payload}: {r}");
        let error = r["error"].as_str().unwrap();
        assert!(error.contains(words), "{payload}: {error}");
    }
    let r = call(k, "mem", json!({"type": "reflect"}), None).await;
    assert_eq!(r["id"], json!("mem"), "{r}");
    assert_eq!(
        (&r["owners"], &r["rows"]),
        (&Value::Null, &Value::Null),
        "{r}"
    );
    assert!(r["error"].as_str().unwrap().contains(words), "{r}");
    assert!(
        conns(k).get(&AgentId::from("mem")).is_none(),
        "none is open"
    );
}

/// A kernel in RAM has no folder for the file: refused, never a store that forgets.
#[tokio::test]
async fn an_in_memory_kernel_has_no_store_file() {
    let mut k = Kernel::new();
    k.bundles.register(HANDLER_MODULE, SqliteStoreBundle);
    let k = Arc::new(k);
    let root = agent("kernel_state", None, None, json!({"guid": "g1"}));
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    add_store(&k, "mem.db");
    refuses_to_open(&k, "bad_arg", "needs a disk-backed kernel").await;
}

/// A work folder that is gone is named, and not made again.
#[tokio::test]
async fn a_missing_work_folder_is_named() {
    let tmp = tempfile::TempDir::new().unwrap();
    let gone = tmp.path().join("gone");
    let k = kernel(&gone);
    add_store(&k, "mem.db");
    refuses_to_open(&k, "bad_arg", &gone.display().to_string()).await;
    assert!(!gone.exists());
}

/// A folder under the file's name, a file in its folder's place, and a file that is no
/// database: each is refused and left byte for byte as it was.
#[tokio::test]
async fn what_stands_in_the_files_place_is_left_alone() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("folder")).unwrap();
    let text = "these are notes, not a database\n".repeat(64);
    std::fs::write(tmp.path().join("notes.txt"), &text).unwrap();
    for (path, words) in [
        ("folder", "unable to open"),
        ("notes.txt/mem.db", "notes.txt"),
        ("notes.txt", "not a database"),
    ] {
        let k = kernel(tmp.path());
        add_store(&k, path);
        refuses_to_open(&k, "unhandled", words).await;
    }
    assert!(tmp.path().join("folder").is_dir());
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("notes.txt")).unwrap(),
        text
    );
}

/// The file taken away under an open store: a read is refused, never answered as empty.
/// (On Windows an open file cannot be removed.)
#[cfg(unix)]
#[tokio::test]
async fn a_read_of_a_file_that_was_removed_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let rows = json!({"type": "append", "rows": [{"id": 1, "content": "a"}]});
    let r = call(&k, "mem", rows, None).await;
    assert_eq!(r["appended"], json!(1), "{r}");
    std::fs::remove_file(tmp.path().join("mem.db")).unwrap();
    let r = call(&k, "mem", json!({"type": "read"}), None).await;
    assert_eq!(r["reason"], json!("unhandled"), "{r}");
    assert!(r.get("rows").is_none(), "{r}");
}

/// A deleted store whose file cannot be removed says which one, and leaves it.
#[tokio::test]
async fn a_delete_that_cannot_remove_the_file_names_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("folder")).unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "folder");
    let r = SqliteStoreBundle.on_delete(&AgentId::from("mem"), &k).await;
    let e = r.expect_err("a folder is no file to remove").to_string();
    assert!(
        e.starts_with("sqlite_store: ") && e.contains("folder"),
        "{e}"
    );
    assert!(tmp.path().join("folder").is_dir());
}

// ─── a write that fails on its way in ────────────────────────────────────────

/// A write whose transaction cannot begin, or cannot commit, is refused and leaves nothing:
/// its row is not there, its id is free, and the next write lands.
#[tokio::test]
async fn a_write_that_cannot_begin_or_commit_leaves_no_row() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let boot = call(&k, "mem", json!({"type": "boot"}), None).await;
    assert_eq!(boot, Value::Null);
    let on_writer = |f: fn(&Connection)| {
        let store = conns(&k).get(&AgentId::from("mem")).unwrap();
        let writer = store.writer.lock().unwrap();
        f(&writer);
    };
    let append = json!({"type": "append", "rows": [{"id": 1, "content": "a"}]});
    type Step = fn(&Connection);
    let cases: [(&str, Step, Step); 2] = [
        (
            "begin",
            |c| c.execute_batch("BEGIN").unwrap(),
            |c| c.execute_batch("ROLLBACK").unwrap(),
        ),
        (
            "commit",
            |c| {
                c.commit_hook(Some(|| true));
            },
            |c| {
                c.commit_hook(None::<fn() -> bool>);
            },
        ),
    ];
    for (what, spoil, mend) in cases {
        on_writer(spoil);
        let r = call(&k, "mem", append.clone(), None).await;
        assert_eq!(r["reason"], json!("unhandled"), "{what}: {r}");
        assert!(r.get("appended").is_none(), "{what}: {r}");
        on_writer(mend);
        let left = call(&k, "mem", json!({"type": "read"}), None).await;
        assert_eq!(left["rows"], json!([]), "{what}: {left}");
    }
    let r = call(&k, "mem", append, None).await;
    assert_eq!(r["ids"], json!([1]), "{r}");
}

/// A panic in a store call is a refusal to its caller, with the reason in it.
#[tokio::test]
async fn a_panic_in_a_store_call_is_a_refusal() {
    let r = blocking(|| panic!("the statement broke")).await;
    assert_eq!(r["reason"], json!("unhandled"), "{r}");
    let error = r["error"].as_str().unwrap();
    assert!(
        error.starts_with("sqlite_store: the store call did not finish: "),
        "{error}"
    );
}

// ─── copy ────────────────────────────────────────────────────────────────────

/// `copy` is all or none: a row already there, a fold without its members and an agent the
/// caller holds nothing on are each refused, and the other owner's rows stay as they were.
#[tokio::test]
async fn a_refused_copy_writes_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel(tmp.path());
    add_store(&k, "mem.db");
    let line = json!({"can": {"mem": {"call": ["*"]}}});
    for (id, parent) in [("kid", "alice"), ("bob", "kernel_state")] {
        fantastic_kernel::test_support::register(&k, agent(id, None, Some(parent), line.clone()));
    }
    let rows = json!({"type": "append", "rows": [
        {"id": 1, "content": "a"}, {"id": 2, "content": "b"}, {"id": 3, "refs": [1, 2]},
    ]});
    let r = call(&k, "mem", rows, Some("alice")).await;
    assert_eq!(r["appended"], json!(3), "{r}");
    let held = json!({"type": "append", "rows": [{"id": 2, "content": "kid's"}]});
    call(&k, "mem", held, Some("kid")).await;
    let copy = |to: &str, ids: Value| {
        call(
            &k,
            "mem",
            json!({"type": "copy", "from": "alice", "to": to, "ids": ids}),
            Some("alice"),
        )
    };
    // row 1 is free, row 2 is not: neither lands
    let r = copy("kid", json!([1, 2])).await;
    assert_eq!(r["reason"], json!("exists"), "{r}");
    assert_eq!(r["id"], json!(2), "{r}");
    assert_eq!(
        r["error"],
        json!("copy: row 2 already exists for kid"),
        "{r}"
    );
    // member 1 is missing on the other side, member 2 is there
    let r = copy("kid", json!([3])).await;
    assert_eq!(r["reason"], json!("not_found"), "{r}");
    assert_eq!(r["arg"], json!("ids"), "{r}");
    assert_eq!(
        r["error"],
        json!("copy: row 3 refs rows that are not copied: [1]"),
        "{r}"
    );
    let r = copy("bob", json!([1])).await;
    assert_eq!(r["reason"], json!("unknown_agent"), "{r}");
    let kid = call(&k, "mem", json!({"type": "read"}), Some("kid")).await;
    assert_eq!(kid["rows"], json!([{"id": 2, "content": "kid's"}]), "{kid}");
    let bob = call(&k, "mem", json!({"type": "read"}), Some("bob")).await;
    assert_eq!(bob["rows"], json!([]), "{bob}");
    // the member that was missing goes along: now the fold may
    let r = copy("kid", json!([1, 3])).await;
    assert_eq!(r, json!({"ids": [1, 3], "copied": 2}));
}

// ─── query: what SQLite itself refuses ───────────────────────────────────────

/// A statement SQLite cannot prepare or finish is the caller's `sql`: refused with SQLite's
/// own words, and no rows, not even the ones read before the failure.
#[tokio::test]
async fn a_statement_sqlite_refuses_is_the_callers_sql() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db"]));
    for (sql, words) in [
        ("SELECT nope FROM t", "no such column: nope"),
        ("SELECT 1; DELETE FROM t", "one statement only"),
        ("SELECT 1; FROM t", "one statement only (near \"FROM\""),
        // it fails on the third row, two were read
        (
            "SELECT CASE WHEN n < 3 THEN n ELSE abs(-9223372036854775807 - 1) END FROM t",
            "integer overflow",
        ),
    ] {
        let r = query(&k, json!({"db": "data.db", "sql": sql})).await;
        assert_eq!(r["reason"], json!("bad_arg"), "{sql}: {r}");
        assert_eq!(r["arg"], json!("sql"), "{sql}: {r}");
        let error = r["error"].as_str().unwrap();
        assert!(error.contains(words), "{sql}: {error}");
        assert!(r.get("rows").is_none(), "{sql}: {r}");
    }
    let r = query(
        &k,
        json!({"db": "data.db", "sql": "SELECT COUNT(*) FROM t"}),
    )
    .await;
    assert_eq!(r["rows"], json!([[30]]), "{r}");
}

/// A listed file this user may not read is named by its entry, as the caller's `db`. A user
/// the permission bits do not bind (root reads anything) cannot be refused so: there the
/// test says so and checks nothing.
#[cfg(unix)]
#[tokio::test]
async fn a_listed_file_that_cannot_be_opened_is_the_callers_db() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let k = query_kernel(tmp.path(), json!(["data.db"]));
    let file = tmp.path().join("data.db");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&file).is_ok() {
        eprintln!("not checked: the permission bits do not bind this user");
        return;
    }
    let r = query(&k, json!({"db": "data.db", "sql": "SELECT 1"})).await;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(r["arg"], json!("db"), "{r}");
    let error = r["error"].as_str().unwrap();
    assert!(
        error.starts_with("sqlite_store: query: \"data.db\" cannot be opened read-only: "),
        "{error}"
    );
    // the entry names the file: where it lies on the host is not the caller's to know
    let host = tmp.path().display().to_string();
    assert!(!error.contains(&host), "{error}");
}
