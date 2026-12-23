//! `sqlite_store` as the KERNEL'S store: the root's `memory_store_id` names it,
//! `kernel_start` boots it first, the flusher lands the execution rows in its
//! file — and a NEW PROCESS over the same dir gets the ledger, named dedup, the
//! dead letters and an AI agent's head (folds included) back with no
//! `dump`/`inject`. Also: the prune cascade seen on disk, and many agents writing
//! alongside the flusher.
//!
//! The restart test re-executes THIS test binary (`restart_child`), once to write
//! and once to read, so the second kernel shares nothing with the first but the
//! directory.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use fantastic_ai::provider::{Provider, ProviderError, ProviderEvent, ProviderStream};
use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::{BundleError, BundleRegistry, Handler, Reply};
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::test_support::{register_fake_store, register_root_loader, wire_fake_store};
use fantastic_kernel::{AgentId, Item, Kernel, Outcome};
use serde_json::{json, Value};

// ── a probe: counts per process, fails on purpose ─────────────────────────────

#[derive(Default)]
struct Probe(Mutex<HashMap<String, i64>>);

fantastic_kernel::stand_in_verbs!(probe_verbs {
    WorkV "work" {},
    CountV "count" {},
    FailV "fail" {},
});

#[async_trait]
impl Handler for Probe {
    type Call = probe_verbs::Call;
    fn name(&self) -> &str {
        "sql_probe.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        probe_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use probe_verbs::Call;
        match call {
            Call::Reflect(_) => Ok(Some(json!({"id": id.0, "sentence": "probe"}))),
            Call::WorkV(_) => Ok(Some(json!({"ok": true}))),
            // `pid`: which PROCESS ran it — a dedup that re-ran would answer n=1
            // from the new process too, so the count alone proves nothing.
            Call::CountV(_) => {
                let mut c = self.0.lock().unwrap();
                let n = c.entry(id.0.clone()).or_insert(0);
                *n += 1;
                Ok(Some(json!({"n": *n, "pid": std::process::id()})))
            }
            Call::FailV(_) => Err("probe failed on purpose".into()),
        }
    }
}

// ── a scripted AI agent: the real `ai_chat` bundle, a canned provider agent ─────

struct Canned;

/// A message with this in it is answered by a stream that never ends.
const HOLD: &str = "hold the line";
/// Told once such an answer streams.
static HELD: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[async_trait]
impl Provider for Canned {
    async fn chat(&self, m: &[Value], _max: Option<i64>) -> Result<ProviderStream, ProviderError> {
        if m.last().is_some_and(|l| l.to_string().contains(HOLD)) {
            HELD.notify_one();
            return Ok(Box::pin(futures_util::stream::pending()));
        }
        let ev = Ok(ProviderEvent::Token(
            "noted {\"name\":\"done\",\"arguments\":{}}".into(),
        ));
        Ok(Box::pin(futures_util::stream::iter(vec![ev])))
    }
    fn model(&self) -> String {
        "canned".into()
    }
}

/// The provider agent the chat completes through: it streams the canned words.
struct CannedProvider;

#[async_trait]
impl Handler for CannedProvider {
    type Call = fantastic_ai::declared::provider::Call;
    fn name(&self) -> &str {
        "canned_provider.tools"
    }
    fn man(&self) -> &'static str {
        "A test stand-in provider."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        fantastic_ai::declared::provider::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        fantastic_ai::remote_provider::handle(
            id,
            call,
            k,
            None,
            None,
            |_, _, _| Arc::new(Canned) as Arc<dyn Provider>,
            fantastic_ai::remote_provider::NO_LIVE,
            || json!({"id": id.0, "sentence": "canned provider"}),
        )
        .await
    }
}

// ── wiring ──────────────────────────────────────────────────────────────

/// The records persist through the kernel's own test provider, rooted at the
/// loader's dir — registered on EVERY boot.
fn registry(dir: &Path) -> BundleRegistry {
    let mut reg = BundleRegistry::new();
    register_root_loader(&mut reg);
    register_fake_store(&mut reg, &dir.join(".fantastic"));
    reg.register(
        fantastic_sqlite_store::HANDLER_MODULE,
        fantastic_sqlite_store::SqliteStoreBundle,
    );
    reg.register("sql_probe.tools", Probe::default());
    reg.register(
        "ai_chat.tools",
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    reg.register("canned_provider.tools", CannedProvider);
    reg
}

fn boot(dir: &Path) -> Arc<Kernel> {
    bootstrap(
        registry(dir),
        BootstrapOptions::one_shot(dir.join(".fantastic"), dir),
    )
    .expect("bootstrap")
    .kernel
}

async fn call(k: &Arc<Kernel>, target: &str, payload: Value) -> Outcome {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
}

async fn call_as(k: &Arc<Kernel>, who: &str, target: &str, payload: Value) -> Value {
    as_agent(
        AgentId::from(who),
        fantastic_kernel::test_support::send_settled(
            k,
            vec![Item::new(AgentId::from(target), payload)],
        ),
    )
    .await
    .remove(0)
    .result
}

async fn call_named(k: &Arc<Kernel>, target: &str, payload: Value, name: &str) -> Outcome {
    fantastic_kernel::test_support::send_settled(
        k,
        vec![Item::new(AgentId::from(target), payload).with_id(name)],
    )
    .await
    .remove(0)
}

fn root_id(k: &Arc<Kernel>) -> String {
    k.root().unwrap().id.0.clone()
}

fn guid(k: &Arc<Kernel>) -> String {
    k.root().unwrap().record().meta["guid"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn create(k: &Arc<Kernel>, fields: Value) {
    let mut p = json!({"type": "create_agent", "parent_id": root_id(k)});
    for (key, v) in fields.as_object().unwrap() {
        p[key] = v.clone();
    }
    let r = call(k, "kernel", p).await.result;
    assert_eq!(r["id"], fields["id"], "{r}");
}

/// The store, the root naming it, `probes` probe agents, and the AI `ai` wired to
/// the store both ways — then `kernel_start`. The store file is `mem.db` in the
/// kernel's workdir.
async fn wire(k: &Arc<Kernel>, dir: &Path, probes: &[&str]) {
    fantastic_kernel::test_support::boot_root(k).await; // mints the guid
    wire_fake_store(k, &dir.join(".fantastic")).await;
    // the store keeps no list of readers: each holds its own line on it
    create(
        k,
        json!({
            "id": "memory", "handler_module": fantastic_sqlite_store::HANDLER_MODULE,
            "path": "mem.db", "synchronous": "normal",
        }),
    )
    .await;
    let r = call(
        k,
        "kernel",
        json!({"type": "update_agent", "id": root_id(k), "memory_store_id": "memory"}),
    )
    .await;
    assert!(r.result.get("error").is_none(), "{}", r.result);
    for p in probes {
        create(
            k,
            json!({
                "id": p, "handler_module": "sql_probe.tools",
                "can": {"memory": {"call": ["*"]}},
            }),
        )
        .await;
    }
    create(
        k,
        json!({
            "id": "canned_p", "handler_module": "canned_provider.tools",
        }),
    )
    .await;
    create(k, json!({
        "id": "ai", "handler_module": "ai_chat.tools", "provider_id": "canned_p", "model": "canned",
        "context_window": 32768, "memory_store_id": "memory",
        "can": {"memory": {"call": ["*"]}, "canned_p": {"call": ["complete", "watch"]}},
    }))
    .await;
    let out = k.start(false).await;
    assert_eq!(out["started"], json!(true), "{out}");
    assert_eq!(out["booted"][1], json!("memory"), "{out}");
}

fn pid(o: &Outcome) -> i64 {
    o.pid.unwrap().get()
}

fn open_db(dir: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(dir.join("mem.db")).unwrap()
}

fn count(db: &rusqlite::Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

// ── restart: a new process, the same dir, nothing injected ───────────────────

fn child(phase: &str, dir: &Path) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "restart_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("SQLITE_STORE_PHASE", phase)
        .env("SQLITE_STORE_DIR", dir)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "phase {phase} failed:\n{text}");
    assert!(
        text.contains(&format!("PHASE {phase} OK")),
        "phase {phase} never ran:\n{text}"
    );
}

#[test]
fn a_new_process_gets_everything_back_without_inject() {
    let tmp = tempfile::TempDir::new().unwrap();
    child("write", tmp.path());
    child("read", tmp.path());
}

/// SEVERAL OWNERS, a fold and a prune survive a restart under the same keys, and
/// the id counter continues above the old maximum (no id is minted twice).
#[test]
fn restart_keeps_ids_folds_and_owners() {
    let tmp = tempfile::TempDir::new().unwrap();
    child("owners_write", tmp.path());
    child("owners_read", tmp.path());
}

/// Not a test of its own: the body of the two phases above. Inert unless the
/// parent set the phase.
#[tokio::test]
async fn restart_child() {
    let Ok(phase) = std::env::var("SQLITE_STORE_PHASE") else {
        return;
    };
    let dir = std::path::PathBuf::from(std::env::var("SQLITE_STORE_DIR").unwrap());
    let facts = dir.join("facts.json");
    if phase == "owners_write" {
        let k = boot(&dir);
        wire(&k, &dir, &["probe", "probe2"]).await;
        let (a, b, fold, c) = (k.mint_id(), k.mint_id(), k.mint_id(), k.mint_id());
        let r = call_as(
            &k,
            "probe",
            "memory",
            json!({"type": "append", "rows": [
            {"id": a, "content": "p one"}, {"id": b, "content": "p two"},
            {"id": fold, "kind": "fold", "content": "summary", "refs": [a, b]}]}),
        )
        .await;
        assert!(r.get("reason").is_none(), "{r}");
        let r = call_as(
            &k,
            "probe2",
            "memory",
            json!({"type": "append", "rows": [{"id": c, "content": "q one"}]}),
        )
        .await;
        assert!(r.get("reason").is_none(), "{r}");
        let r = call_as(&k, "probe", "memory", json!({"type": "prune", "ids": [a]})).await;
        assert_eq!(r["pruned"], json!(1), "{r}");
        let p = call_as(&k, "probe", "memory", json!({"type": "read"})).await["rows"].clone();
        let q = call_as(&k, "probe2", "memory", json!({"type": "read"})).await["rows"].clone();
        assert_eq!(p.as_array().unwrap().len(), 2, "{p}");
        k.shutdown().await;
        assert!(fantastic_sqlite_store::close_all(&k).is_empty());
        let f = json!({"p": p, "q": q, "max": k.rows.next_id().max(c + 1), "fold": fold, "b": b});
        std::fs::write(&facts, serde_json::to_vec(&f).unwrap()).unwrap();
    } else if phase == "owners_read" {
        let f: Value = serde_json::from_slice(&std::fs::read(&facts).unwrap()).unwrap();
        let k = boot(&dir);
        let out = k.start(false).await;
        assert_eq!(out["started"], json!(true), "{out}");
        let p = call_as(&k, "probe", "memory", json!({"type": "read"})).await["rows"].clone();
        let q = call_as(&k, "probe2", "memory", json!({"type": "read"})).await["rows"].clone();
        assert_eq!(
            p, f["p"],
            "probe's rows, the fold's refs and the prune are back"
        );
        assert_eq!(q, f["q"], "probe2's rows are its own");
        let fold = p
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == f["fold"])
            .expect("the fold");
        assert_eq!(
            fold["refs"],
            json!([f["b"]]),
            "the pruned member's ref is gone"
        );
        // the counter continues: a row without an id lands above every old id
        let r = call_as(
            &k,
            "probe",
            "memory",
            json!({"type": "append", "rows": [{"content": "fresh"}]}),
        )
        .await;
        let fresh = r["ids"][0].as_i64().unwrap_or_else(|| panic!("{r}"));
        assert!(
            fresh >= f["max"].as_i64().unwrap(),
            "{fresh} reuses an id below {}",
            f["max"]
        );
        let old_max = p
            .as_array()
            .unwrap()
            .iter()
            .chain(q.as_array().unwrap())
            .filter_map(|r| r["id"].as_i64())
            .max()
            .unwrap();
        assert!(fresh > old_max, "{fresh} <= {old_max}");
        k.shutdown().await;
    } else if phase == "write" {
        let k = boot(&dir);
        wire(&k, &dir, &["probe"]).await;
        let named = call_named(&k, "probe", json!({"type": "count"}), "nightly").await;
        assert_eq!(named.result["n"], json!(1));
        let dead = call(&k, "probe", json!({"type": "fail"})).await;
        assert_eq!(dead.status.as_str(), "failed");
        // an AI pass, then a clear-fold over it
        // the pass runs on after its send settles: read its end, then clear
        let me = AgentId::from("w_pass");
        let mut ends = k.ensure_inbox(&me);
        assert!(
            fantastic_kernel::send::as_operator(k.watch(&AgentId::from("ai"), me))
                .await
                .is_none()
        );
        let pass = call(
            &k,
            "ai",
            json!({"type": "send", "client_id": "cli", "text": "remember the lighthouse"}),
        )
        .await;
        assert!(pass.result.get("error").is_none(), "{}", pass.result);
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while let Some(ev) = ends.recv().await {
                let p = &ev.payload;
                if p["type"] == "status"
                    && ["done", "failed", "stalled"]
                        .contains(&p["phase"].as_str().unwrap_or_default())
                {
                    break;
                }
            }
        })
        .await
        .expect("the pass ended");
        let cleared = call(
            &k,
            "ai",
            json!({"type": "context_clear", "why": "new thread"}),
        )
        .await
        .result;
        let fold = cleared["cleared"]
            .as_i64()
            .unwrap_or_else(|| panic!("no clear-fold: {cleared}"));
        let head = call(&k, "ai", json!({"type": "history"})).await.result;
        k.shutdown().await;
        let f = json!({
            "guid": guid(&k), "named": pid(&named), "dead": pid(&dead), "fold": fold,
            "head": head["rows"], "pid": std::process::id(), "next_id": k.rows.next_id(),
        });
        std::fs::write(&facts, serde_json::to_vec(&f).unwrap()).unwrap();
    } else {
        let f: Value = serde_json::from_slice(&std::fs::read(&facts).unwrap()).unwrap();
        let k = boot(&dir);
        assert_eq!(json!(guid(&k)), f["guid"], "the same kernel identity");
        let out = k.start(false).await;
        assert_eq!(out["started"], json!(true), "{out}");
        assert!(
            k.rows.next_id() >= f["next_id"].as_i64().unwrap(),
            "ids never repeat across a restart"
        );
        // the ledger: read back from the file
        let led = call(&k, "kernel", json!({"type": "ledger"})).await.result;
        let by: HashMap<i64, Value> = led["executions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["id"].as_i64().unwrap(), e.clone()))
            .collect();
        let named = f["named"].as_i64().unwrap();
        let dead = f["dead"].as_i64().unwrap();
        assert_eq!(by[&named]["status"], json!("completed"), "{led}");
        assert_eq!(
            by[&dead]["status"],
            json!("failed"),
            "the dead letter is back"
        );
        assert!(by[&dead].get("acked").is_none());
        // named dedup: the earlier process's answer, the step not run again
        let again = call_named(&k, "probe", json!({"type": "count"}), "nightly").await;
        assert_eq!(again.result["n"], json!(1));
        assert_eq!(
            again.result["pid"], f["pid"],
            "answered from the store, not re-run here"
        );
        // the AI's head, read from the store by a fresh ai_core
        let head = call(&k, "ai", json!({"type": "history"})).await.result;
        assert_eq!(head["rows"], f["head"], "{head}");
        let members = call(&k, "ai", json!({"type": "history", "fold": f["fold"]}))
            .await
            .result;
        let text = serde_json::to_string(&members).unwrap();
        assert!(
            text.contains("remember the lighthouse"),
            "the fold's members are back: {members}"
        );
        // the dead letter can be acked now, in the new process
        let acked = call(&k, "kernel", json!({"type": "ack_deadletter", "id": dead}))
            .await
            .result;
        assert_eq!(acked, json!({"acked": true, "id": dead}));
        k.shutdown().await;
    }
    println!("PHASE {phase} OK");
}

// ── the cascade, on disk ─────────────────────────────────────────────

#[tokio::test]
async fn pruning_a_member_drops_its_fold_ref_in_the_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &["alice"]).await;
    let (a, b, fold) = (k.mint_id(), k.mint_id(), k.mint_id());
    let r = call_as(&k, "alice", "memory", json!({"type": "append", "rows": [
        {"id": a, "content": "x"}, {"id": b, "content": "y"}, {"id": fold, "kind": "fold", "refs": [a, b]}]})).await;
    assert!(r.get("reason").is_none(), "{r}");
    let db = open_db(&dir);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM fold_refs"), 2);
    let pr = call_as(&k, "alice", "memory", json!({"type": "prune", "ids": [a]})).await;
    assert!(pr.get("reason").is_none(), "{pr}");
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM fold_refs"),
        1,
        "the FK cascade took the member's ref"
    );
    k.shutdown().await;
}

// ── many writers and the flusher on one file ───────────────────────────

/// After the kernel's shutdown, `close_all` folds the WAL into the file and
/// closes it: only `mem.db` is left, and the rows are in it.
#[tokio::test]
async fn close_all_after_shutdown_leaves_only_the_db() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &["alice"]).await;
    let a = k.mint_id();
    let r = call_as(
        &k,
        "alice",
        "memory",
        json!({"type": "append", "rows": [{"id": a, "content": "kept"}]}),
    )
    .await;
    assert!(r.get("reason").is_none(), "{r}");
    assert!(
        dir.join("mem.db-wal").exists(),
        "a WAL while the store is open"
    );
    k.shutdown().await;
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
    assert!(
        !dir.join("mem.db-wal").exists(),
        "the WAL is folded in and gone"
    );
    assert!(!dir.join("mem.db-shm").exists());
    assert!(count(&open_db(&dir), "SELECT COUNT(*) FROM rows") >= 1);
}

#[tokio::test]
async fn many_agents_and_the_flusher_share_one_file() {
    const AGENTS: usize = 12;
    const ROWS: usize = 40;
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let names: Vec<String> = (0..AGENTS).map(|i| format!("w{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let k = in_dir(&dir, &refs).await;
    let mut tasks = Vec::new();
    for name in names.clone() {
        let k = Arc::clone(&k);
        tasks.push(tokio::spawn(async move {
            for i in 0..ROWS {
                let id = k.mint_id();
                let r = call_as(&k, &name, "memory", json!({"type": "append", "rows": [{"id": id, "content": format!("{name} row {i}")}]})).await;
                assert!(r.get("reason").is_none(), "{r}");
                // kernel traffic for the flusher to land meanwhile
                let _ = call(&k, &name, json!({"type": "work"})).await;
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    k.flush_executions().await;
    for name in &names {
        let r = call_as(&k, name, "memory", json!({"type": "read", "limit": 1000})).await;
        assert_eq!(
            r["rows"].as_array().map(Vec::len),
            Some(ROWS),
            "{name}: {r}"
        );
        let hit = call_as(
            &k,
            name,
            "memory",
            json!({"type": "search", "query": format!("{name} row 7")}),
        )
        .await;
        assert!(
            !hit["matches"].as_array().unwrap().is_empty(),
            "{name}: FTS finds its own row: {hit}"
        );
    }
    let db = open_db(&dir);
    let kernel_owner = format!("{}|kernel", guid(&k));
    let settles: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM rows WHERE owner = ?1 AND json_extract(doc, '$.kind') = 'settle'",
            [&kernel_owner],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        settles >= (AGENTS * ROWS) as i64,
        "every work call settled into the file: {settles}"
    );
    let ok: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ok, "ok");
    k.shutdown().await;
}

/// A kernel over `dir`, wired; its store file is `dir/mem.db`.
async fn in_dir(dir: &Path, probes: &[&str]) -> Arc<Kernel> {
    let k = boot(dir);
    wire(&k, dir, probes).await;
    k
}

/// A STOPPED KERNEL IS FREED once its host lets go of it: its own loops (the record
/// writer, the flusher) end at the stop, and a chat's state does not hold the kernel it
/// lives in. Stopped after an answer, and in the middle of one.
#[tokio::test]
async fn a_stopped_kernel_is_freed() {
    async fn holds_after_stop(text: &str) -> usize {
        let tmp = tempfile::TempDir::new().unwrap();
        let k = in_dir(tmp.path(), &["probe"]).await;
        let (ai, limit) = (AgentId::from("ai"), Duration::from_secs(20));
        let said = json!({"type": "send", "client_id": "cli", "text": text});
        let sent = call(&k, "ai", said).await.result;
        assert!(sent.get("error").is_none(), "{sent}");
        if text.contains(HOLD) {
            let streams = tokio::time::timeout(limit, HELD.notified()).await;
            assert!(streams.is_ok(), "the held answer never streamed");
            assert!(fantastic_ai::state::is_generating(&k, &ai));
        } else {
            assert!(fantastic_ai::state::until_quiet(&k, &ai, limit).await);
        }
        k.shutdown_within(Duration::from_millis(50)).await;
        assert!(fantastic_sqlite_store::close_all(&k).is_empty());
        let freed = Arc::downgrade(&k);
        drop(k);
        // what still held it ends at its next step
        for _ in 0..300 {
            if freed.strong_count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        freed.strong_count()
    }
    let held = tokio::join!(
        holds_after_stop("remember the lighthouse"),
        holds_after_stop(HOLD)
    );
    assert_eq!(held, (0, 0), "still held: after an answer, in one");
}

// ── the file's life: a stop keeps it, `delete_agent` removes it ─────────────

#[tokio::test]
async fn a_stop_keeps_the_file_and_delete_agent_removes_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &["alice"]).await;
    // a second store, so the kernel keeps its own while this one is deleted
    create(
        &k,
        json!({
            "id": "notes", "handler_module": fantastic_sqlite_store::HANDLER_MODULE,
            "path": "notes.db",
        }),
    )
    .await;
    let r = call(&k, "kernel", json!({"type": "update_agent", "id": "alice", "can": {"memory": {"call": ["*"]}, "notes": {"call": ["*"]}}})).await;
    assert!(r.result.get("error").is_none(), "{}", r.result);
    let row = k.mint_id();
    let r = call_as(
        &k,
        "alice",
        "notes",
        json!({"type": "append", "rows": [{"id": row, "content": "keep me"}]}),
    )
    .await;
    assert!(r.get("reason").is_none(), "{r}");
    for _ in 0..5 {
        call(&k, "alice", json!({"type": "work"})).await;
    }
    k.flush_executions().await;
    let before = count(&open_db(&dir), "SELECT COUNT(*) FROM rows");
    k.shutdown().await; // kernel_stop: the teardown walk runs over both stores
                        // …then the host closes the files after the final flush, as `vm` does — on
                        // Windows an open SQLite file cannot be deleted by the next kernel.
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
    assert!(
        dir.join("notes.db").is_file() && dir.join("mem.db").is_file(),
        "a stop deletes nothing"
    );
    let after = count(&open_db(&dir), "SELECT COUNT(*) FROM rows");
    assert!(
        after >= before,
        "every row is still in the file: {before} → {after}"
    );
    let notes = rusqlite::Connection::open(dir.join("notes.db")).unwrap();
    assert_eq!(count(&notes, "SELECT COUNT(*) FROM rows"), 1);
    drop(notes);

    // a new process's kernel over the same dir: an explicit delete removes the file
    let k = boot(&dir);
    let out = k.start(false).await;
    assert_eq!(out["started"], json!(true), "{out}");
    let r = call(&k, "kernel", json!({"type": "delete_agent", "id": "notes"})).await;
    assert!(r.result.get("error").is_none(), "{}", r.result);
    for f in ["notes.db", "notes.db-wal", "notes.db-shm"] {
        assert!(!dir.join(f).exists(), "{f} survived delete_agent");
    }
    assert!(
        dir.join("mem.db").is_file(),
        "only the deleted store's file goes"
    );
    k.shutdown().await;
}

// ── delete_agent purges the agent's rows, and the bytes ─────────────────

fn has_bytes(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Agent `who` keeps `bytes` under `image`.
async fn put_image(k: &Arc<Kernel>, who: &str, image: &str, bytes: &[u8]) {
    let out = fantastic_kernel::test_support::bookkeeping_for_with_body(
        k,
        &AgentId::from("memory"),
        &AgentId::from(who),
        json!({"type": "put_bytes", "ref": image, "media_type": "image/png"}),
        fantastic_kernel::Blob::key("data", bytes.to_vec()),
    )
    .await
    .expect("the store is up");
    assert!(out.result.get("error").is_none(), "{}", out.result);
}

#[tokio::test]
async fn delete_agent_purges_rows_and_overwrites_bytes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &["alice"]).await;
    let marker = "zqxv7k2m9wprt4hn8ycb3ujd5fsle6go";
    let (a, b, fold) = (k.mint_id(), k.mint_id(), k.mint_id());
    let r = call_as(
        &k,
        "ai",
        "memory",
        json!({"type": "append", "rows": [
        {"id": a, "role": "user", "content": format!("the secret is {marker}")},
        {"id": b, "role": "assistant", "content": "noted"},
        {"id": fold, "kind": "fold", "content": "summary", "refs": [a, b]}]}),
    )
    .await;
    assert!(r.get("reason").is_none(), "{r}");
    put_image(&k, "ai", "img-1", marker.as_bytes()).await;
    // a bystander's row and image must survive
    put_image(&k, "alice", "img-1", b"hers").await;
    let keep = k.mint_id();
    let r = call_as(
        &k,
        "alice",
        "memory",
        json!({"type": "append", "rows": [{"id": keep, "content": "bystander"}]}),
    )
    .await;
    assert!(r.get("reason").is_none(), "{r}");
    let owner = format!("{}|ai", guid(&k));
    let alice = format!("{}|alice", guid(&k));
    let n = |db: &rusqlite::Connection, table: &str| {
        db.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE owner = ?1"),
            [&owner],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let db = open_db(&dir);
    assert_eq!(n(&db, "rows"), 3);
    assert_eq!(n(&db, "ref_lists"), 1);
    assert_eq!(n(&db, "fold_refs"), 2);
    assert_eq!(n(&db, "text_ids"), 3);
    assert_eq!(n(&db, "blobs"), 1);
    drop(db);
    k.shutdown().await;
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
    // The kernel's own execution ledger logged the append CALL, payload and all —
    // that is the ledger's record, not the agent's memory. Scrub it from the file
    // so the marker is left ONLY in the agent's rows.
    let db = open_db(&dir);
    db.pragma_update(None, "secure_delete", "ON").unwrap();
    db.execute(
        "DELETE FROM rows WHERE owner = ?1",
        [format!("{}|kernel", guid(&k))],
    )
    .unwrap();
    db.execute("INSERT INTO text_idx (text_idx) VALUES ('optimize')", [])
        .unwrap();
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    drop(db);
    let on_disk = |dir: &Path| {
        ["mem.db", "mem.db-wal"]
            .iter()
            .any(|f| std::fs::read(dir.join(f)).is_ok_and(|b| has_bytes(&b, marker.as_bytes())))
    };
    assert!(
        on_disk(&dir),
        "the text is in the file while the agent lives"
    );

    // a new process over the same dir deletes the agent
    let k = boot(&dir);
    let out = k.start(false).await;
    assert_eq!(out["started"], json!(true), "{out}");
    // THE PURGE IS ITS OWN TASK (#1240) and the delete is answered at once (#1153: no
    // call waits for the store): what tells the test it landed is the store's own
    // `pruned` event, published once the prune committed
    let pruned = Arc::new(tokio::sync::Notify::new());
    let tap = Arc::clone(&pruned);
    k.add_state_subscriber(Arc::new(move |ev: &Value, _body| {
        if ev["kind"] == json!("emit") && ev["payload"]["type"] == json!("pruned") {
            tap.notify_one();
        }
    }));
    let r = call(&k, "kernel", json!({"type": "delete_agent", "id": "ai"})).await;
    assert_eq!(r.result["deleted"], json!(true), "{}", r.result);
    tokio::time::timeout(std::time::Duration::from_secs(20), pruned.notified())
        .await
        .expect("the deleted agent's rows were pruned");

    let db = open_db(&dir);
    for table in ["rows", "ref_lists", "fold_refs", "text_ids", "blobs"] {
        assert_eq!(
            n(&db, table),
            0,
            "{table} still holds the deleted agent's data"
        );
    }
    let left: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM rows WHERE owner = ?1",
            [&alice],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 1, "another agent's row is untouched");
    let left: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM blobs WHERE owner = ?1",
            [&alice],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 1, "another agent's image is untouched");
    drop(db);
    // the bytes: neither the file nor its WAL still holds the text
    assert!(
        !on_disk(&dir),
        "the deleted text is still in mem.db or its WAL"
    );
    k.shutdown().await;
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
    assert!(!on_disk(&dir), "the deleted text is back after close");
}

/// #1266: a deleted agent's pass is still running (the delete never waits for it),
/// and a write it sent before the delete reaches the store after the purge: the
/// store takes it as the deleted owner's. It is refused, and its text never
/// reaches the file: not its rows, not its indexes, not the WAL.
#[tokio::test]
async fn a_write_after_the_purge_never_reaches_the_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &[]).await;
    let first = k.mint_id();
    let r = call_as(
        &k,
        "ai",
        "memory",
        json!({"type": "append", "rows": [{"id": first, "content": "before"}]}),
    )
    .await;
    assert!(r.get("reason").is_none(), "{r}");
    let pruned = Arc::new(tokio::sync::Notify::new());
    let tap = Arc::clone(&pruned);
    k.add_state_subscriber(Arc::new(move |ev: &Value, _body| {
        if ev["kind"] == json!("emit") && ev["payload"]["type"] == json!("pruned") {
            tap.notify_one();
        }
    }));
    let r = call(&k, "kernel", json!({"type": "delete_agent", "id": "ai"})).await;
    assert_eq!(r.result["deleted"], json!(true), "{}", r.result);
    tokio::time::timeout(std::time::Duration::from_secs(20), pruned.notified())
        .await
        .expect("the deleted agent's rows were pruned");

    // the pass's write lands at the store now, as the deleted agent (past the gate)
    let marker = "late7k2m9wprt4hn8ycb3ujd5fsle6gq";
    let late = k.mint_id();
    let out = k
        .bookkeeping_for(
            &AgentId::from("memory"),
            &AgentId::from("ai"),
            json!({"type": "append", "rows": [
                {"id": late, "role": "assistant", "content": format!("reply {marker}")}]}),
        )
        .await
        .expect("the store is up");
    assert_eq!(
        out.result,
        fantastic_kernel::unknown_agent("ai"),
        "a write by a deleted owner is refused"
    );

    let owner = format!("{}|ai", guid(&k));
    let db = open_db(&dir);
    for table in ["rows", "text_ids"] {
        let n: i64 = db
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE owner = ?1"),
                [&owner],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "{table} holds a row of the deleted agent");
    }
    drop(db);
    let on_disk = |dir: &Path| {
        ["mem.db", "mem.db-wal"]
            .iter()
            .any(|f| std::fs::read(dir.join(f)).is_ok_and(|b| has_bytes(&b, marker.as_bytes())))
    };
    assert!(!on_disk(&dir), "the late text is in mem.db or its WAL");
    k.shutdown().await;
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
    assert!(!on_disk(&dir), "the late text is in the file after close");
}

/// The operator deletes agent `id`.
async fn delete(k: &Arc<Kernel>, id: &str) {
    let r = call(k, "kernel", json!({"type": "delete_agent", "id": id})).await;
    assert_eq!(r.result["deleted"], json!(true), "{}", r.result);
}

/// #1266: a copy whose target is a deleted owner is refused with the unknown answer for it,
/// and no row lands under it in the file.
#[tokio::test]
async fn a_copy_to_a_deleted_owner_is_refused_and_nothing_lands() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &["alice"]).await;
    // alice's own child: alice holds her own tree by position
    let r = call(
        &k,
        "kernel",
        json!({"type": "create_agent", "parent_id": "alice", "id": "alice_kid",
               "handler_module": "sql_probe.tools", "can": {"memory": {"call": ["*"]}}}),
    )
    .await;
    assert_eq!(r.result["id"], json!("alice_kid"), "{}", r.result);
    let row = k.mint_id();
    let r = call_as(
        &k,
        "alice",
        "memory",
        json!({"type": "append", "rows": [{"id": row, "content": "a"}]}),
    )
    .await;
    assert!(r.get("reason").is_none(), "{r}");
    delete(&k, "alice_kid").await;
    let out = call_as(
        &k,
        "alice",
        "memory",
        json!({"type": "copy", "from": "alice", "to": "alice_kid"}),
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
    let owner = format!("{}|alice_kid", guid(&k));
    let n: i64 = open_db(&dir)
        .query_row(
            "SELECT COUNT(*) FROM rows WHERE owner = ?1",
            [&owner],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "a row landed under the deleted owner");
    k.shutdown().await;
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
}

/// #1266: bytes a deleted owner's pass sent before the delete reach the store after it
/// (past the gate, as the deleted owner): refused, and no blob reaches the file.
#[tokio::test]
async fn put_bytes_by_a_deleted_owner_is_refused_and_nothing_lands() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &["alice"]).await;
    delete(&k, "alice").await;
    let late = fantastic_kernel::test_support::bookkeeping_for_with_body(
        &k,
        &AgentId::from("memory"),
        &AgentId::from("alice"),
        json!({"type": "put_bytes", "ref": "img-9", "media_type": "image/png"}),
        fantastic_kernel::Blob::key("data", vec![1u8, 2, 3]),
    )
    .await
    .expect("the store is up");
    assert_eq!(late.result, fantastic_kernel::unknown_agent("alice"));
    let owner = format!("{}|alice", guid(&k));
    let n: i64 = open_db(&dir)
        .query_row(
            "SELECT COUNT(*) FROM blobs WHERE owner = ?1",
            [&owner],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "a blob landed under the deleted owner");
    k.shutdown().await;
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
}

/// #1325: `copy` takes the bytes the copied rows name with them, and no others.
#[tokio::test]
async fn a_copy_takes_the_images_its_rows_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().to_path_buf();
    let k = in_dir(&dir, &["alice", "bob"]).await;
    for image in ["img-1", "img-2"] {
        put_image(&k, "alice", image, &[1, 0, 2]).await;
    }
    let row = k.mint_id();
    let r = call_as(
        &k,
        "alice",
        "memory",
        json!({"type": "append", "rows": [{"id": row, "content": "look", "images": [{"ref": "img-1"}]}]}),
    )
    .await;
    assert!(r.get("reason").is_none(), "{r}");
    let r = call(
        &k,
        "memory",
        json!({"type": "copy", "from": "alice", "to": "bob"}),
    )
    .await
    .result;
    assert_eq!(r["copied"], json!(1), "{r}");
    let theirs: Vec<(String, Vec<u8>)> = open_db(&dir)
        .prepare("SELECT ref, data FROM blobs WHERE owner = ?1")
        .unwrap()
        .query_map([format!("{}|bob", guid(&k))], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(theirs, vec![("img-1".to_string(), vec![1, 0, 2])]);
    k.shutdown().await;
    assert!(fantastic_sqlite_store::close_all(&k).is_empty());
}
