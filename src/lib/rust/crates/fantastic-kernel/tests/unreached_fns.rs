//! Public functions no other test reaches (#1147): each one called once with its
//! documented input and its result read.

use async_trait::async_trait;
use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::inbox::InboxItem;
use fantastic_kernel::{
    Agent, AgentId, AgentRecord, Asker, BundleRegistry, Handler, Item, Kernel, PeerRoute, Reply,
    StorageMode,
};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;

struct Echo;

fantastic_kernel::stand_in_verbs!(echo_verbs { ClearV "clear" {  } });
#[async_trait]
impl Handler for Echo {
    type Call = echo_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "echo"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        echo_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Some(json!({"id": id.0})))
    }
}

fn kernel(tmp: &TempDir, guid: &str) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    let mut reg = BundleRegistry::new();
    reg.register("echo.tools", Echo);
    kernel.bundles = reg;
    let kernel = Arc::new(kernel);
    let mut meta = Map::new();
    meta.insert("guid".to_string(), json!(guid));
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        meta,
        tmp.path().join(".fantastic"),
        true,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    kernel
}

fn bare(k: &Kernel, id: &str) {
    let a = Agent::new(
        AgentId::from(id),
        None,
        None,
        Map::new(),
        std::path::PathBuf::new(),
        true,
    );
    fantastic_kernel::test_support::register(k, a);
}

#[test]
fn an_agent_names_its_record_file_under_its_root() {
    let a = Agent::new(
        AgentId::from("a"),
        None,
        None,
        Map::new(),
        std::path::PathBuf::from("/some/root"),
        true,
    );
    assert_eq!(
        a.agent_file(),
        std::path::Path::new("/some/root/agent.yaml")
    );
}

#[test]
fn a_record_is_its_mapping_with_the_parent_last() {
    let mut meta = Map::new();
    meta.insert("port".to_string(), json!(7));
    let rec = AgentRecord {
        id: "a".into(),
        handler_module: Some("echo.tools".into()),
        meta,
        parent_id: Some("p".into()),
    };
    let v = fantastic_kernel::persistence::record_map(&rec);
    assert_eq!(
        v,
        json!({"id": "a", "handler_module": "echo.tools", "port": 7, "parent_id": "p"})
    );
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(keys.last().map(|k| k.as_str()), Some("parent_id"));
}

#[test]
fn a_fresh_roots_seed_is_written_once_by_write_seed() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join(".fantastic");
    let mut reg = BundleRegistry::new();
    fantastic_kernel::test_support::register_root_loader(&mut reg);
    let mut booted = bootstrap(reg, BootstrapOptions::one_shot(&state, tmp.path())).expect("boot");
    let (path, _) = booted
        .pending_seed
        .clone()
        .expect("a lockless boot keeps the seed back");
    assert!(!path.exists());
    booted.write_seed().expect("write");
    assert!(path.exists());
    assert!(booted.pending_seed.is_none());
    booted
        .write_seed()
        .expect("a second call writes nothing and is Ok");
}

#[test]
fn meta_and_refused_folders_are_listed_and_a_meta_resolves() {
    let reg = BundleRegistry::new();
    reg.register_meta(
        "m",
        json!({"name": "m", "base": "echo.tools", "record": {"x": 1}}),
    );
    reg.refuse_folder("bad", json!({"name": "bad", "error": "no base"}));
    assert_eq!(reg.meta_record("m"), Some(json!({"x": 1})));
    assert_eq!(reg.meta_chain("m"), vec!["m".to_string()]);
    assert_eq!(reg.meta_record("bad"), None);
    let rows = reg.folder_rows();
    let m = rows.iter().find(|r| r["name"] == "m").expect("m listed");
    assert_eq!(m["source"], "folder");
    assert!(m.get("record").is_none());
    let bad = rows
        .iter()
        .find(|r| r["name"] == "bad")
        .expect("bad listed");
    assert_eq!(bad["error"], "no base");
}

#[tokio::test]
async fn forget_of_an_in_memory_kernel_removes_nothing_and_is_ok() {
    let k = Arc::new(Kernel::with_storage(StorageMode::InMemory));
    let loader = Agent::new(
        AgentId::from("l"),
        None,
        None,
        Map::new(),
        "l".into(),
        false,
    );
    let agent = Agent::new(
        AgentId::from("a"),
        None,
        None,
        Map::new(),
        "a".into(),
        false,
    );
    fantastic_kernel::persistence::forget(&k, &loader, &agent)
        .await
        .expect("ok");
}

#[tokio::test]
async fn publish_changes_emits_each_pick_on_the_followers_inbox_until_removed() {
    let tmp = TempDir::new().unwrap();
    let k = kernel(&tmp, "h0");
    bare(&k, "me");
    let mut rx = k.ensure_inbox(&AgentId::from("me"));
    let token = k.publish_changes(
        AgentId::from("me"),
        |ev: &Value| (ev["type"] == "ping").then(|| ev["n"].as_i64().unwrap()),
        |_k, n| Some(json!({"type": "seen", "n": n})),
    );
    k.publish_state(json!({"type": "other"}));
    k.publish_state(json!({"type": "ping", "n": 1}));
    k.publish_state(json!({"type": "ping", "n": 2}));
    for want in [1, 2] {
        let got = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("an event")
            .expect("open");
        assert_eq!(*got.payload, json!({"type": "seen", "n": want}));
    }
    k.remove_state_subscriber(token);
    k.publish_state(json!({"type": "ping", "n": 3}));
    assert!(tokio::time::timeout(Duration::from_millis(200), rx.recv())
        .await
        .is_err());
}

#[tokio::test]
async fn a_watcher_is_counted_and_a_quiet_item_reaches_it() {
    let tmp = TempDir::new().unwrap();
    let k = kernel(&tmp, "h0");
    bare(&k, "src");
    let src = AgentId::from("src");
    let w = AgentId::from("w");
    let mut rx = k.ensure_inbox(&w);
    assert!(!k.has_watchers(&src).await);
    assert!(!k.has_watchers(&AgentId::from("gone")).await);
    assert!(
        fantastic_kernel::send::as_operator(k.watch(&src, w.clone()))
            .await
            .is_none()
    );
    assert!(k.has_watchers(&src).await);
    fantastic_kernel::send::as_operator(k.emit_item_quiet(&src, InboxItem::text(json!({"n": 1}))))
        .await;
    let got = rx.try_recv().expect("mirrored");
    assert_eq!(*got.payload, json!({"n": 1}));
    // a watcher leaving is told once, to whoever asked before it left; one that was
    // never there tells nothing
    assert!(k.watchers_left(&AgentId::from("gone")).is_none());
    let mut left = k.watchers_left(&src).expect("an agent here");
    fantastic_kernel::send::as_operator(k.unwatch(&src, &AgentId::from("stranger"))).await;
    assert!(!left.has_changed().unwrap());
    fantastic_kernel::send::as_operator(k.unwatch(&src, &w)).await;
    assert!(!k.has_watchers(&src).await);
    assert!(left.has_changed().unwrap());
    left.mark_unchanged();
    fantastic_kernel::send::as_operator(k.unwatch(&src, &w)).await;
    assert!(!left.has_changed().unwrap());
}

type Log = Arc<Mutex<Vec<String>>>;

fn watchable(log: &Log) -> Arc<PeerRoute> {
    let (c, e, w) = (Arc::clone(log), Arc::clone(log), Arc::clone(log));
    PeerRoute::with_watch(
        "leg",
        move |agent, _p, _b, _a| {
            c.lock().unwrap().push(format!("call {agent}"));
            Box::pin(async {})
        },
        move |agent, payload, _b| {
            e.lock().unwrap().push(format!("emit {agent} {payload}"));
            Box::pin(async {})
        },
        move |agent, on| {
            w.lock().unwrap().push(format!("watch {agent} {on}"));
            Box::pin(async {})
        },
    )
}

#[tokio::test]
async fn a_route_that_carries_watches_asks_the_peer_and_emits() {
    let log = Log::default();
    let r = watchable(&log);
    r.watch("desk".into(), true)
        .expect("a watching route")
        .await;
    r.emit("desk".into(), json!({"a": 1}), None).await;
    assert_eq!(
        *log.lock().unwrap(),
        vec!["watch desk true", "emit desk {\"a\":1}"]
    );
    let plain = PeerRoute::new(
        "tab",
        |_, _, _, _| Box::pin(async {}),
        |_, _, _| Box::pin(async {}),
    );
    assert!(plain.watch("desk".into(), true).is_none());
}

#[tokio::test]
async fn a_watched_peer_agent_streams_to_its_watchers_and_a_refusal_ends_the_watch() {
    let tmp = TempDir::new().unwrap();
    let k = kernel(&tmp, "h0");
    let log = Log::default();
    k.register_peer("g1", &watchable(&log));
    let w = AgentId::from("w");
    let mut rx = k.ensure_inbox(&w);
    let target = AgentId::from("g1|desk");
    assert!(
        fantastic_kernel::send::as_operator(k.watch(&target, w.clone()))
            .await
            .is_none()
    );
    assert_eq!(*log.lock().unwrap(), vec!["watch desk true"]);
    assert_eq!(k.peer_watched("g1"), vec!["desk".to_string()]);
    assert!(k.peer_watched("g2").is_empty());

    k.peer_event("g1", "desk", &InboxItem::text(json!({"seen": 1})));
    assert_eq!(
        *rx.try_recv().expect("streamed").payload,
        json!({"seen": 1})
    );
    k.peer_event("g1", "other", &InboxItem::text(json!({"seen": 2})));
    assert!(
        rx.try_recv().is_none(),
        "an event nobody watches is dropped"
    );

    k.peer_watch_refused("g1", "desk", &InboxItem::text(json!({"error": "refused"})));
    assert_eq!(rx.try_recv().expect("refusal").payload["error"], "refused");
    assert!(
        k.peer_watched("g1").is_empty(),
        "the refused watch is forgotten"
    );
}

#[tokio::test]
async fn spawn_inherit_keeps_the_spawners_identity() {
    let seen = fantastic_kernel::test_support::as_agent(AgentId::from("who"), async {
        fantastic_kernel::spawn_inherit(async { fantastic_kernel::current_sender() })
            .await
            .unwrap()
    })
    .await;
    assert_eq!(seen, Some(AgentId::from("who")));
}

#[tokio::test]
async fn an_asker_names_the_asking_agent_and_call_for_then_runs_then_once() {
    assert!(Asker::current().is_none(), "no origin scope, no asker");
    let op = fantastic_kernel::send::as_operator(async { Asker::current() })
        .await
        .unwrap();
    assert!(op.id().is_none(), "the operator asks as no agent");

    let tmp = TempDir::new().unwrap();
    let k = kernel(&tmp, "h0");
    bare(&k, "peer");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let k2 = Arc::clone(&k);
    fantastic_kernel::send::as_operator(async move {
        let asker = Asker::current().unwrap();
        k2.call_for_then(
            &asker,
            Item::new(AgentId::from("nobody"), json!({"type": "clear"})),
            move |out| async move {
                let _ = tx.send(out);
            },
        )
        .await;
    })
    .await;
    let out = tokio::time::timeout(Duration::from_secs(5), rx)
        .await
        .expect("then ran")
        .unwrap();
    assert!(
        fantastic_kernel::is_refused(&out.result),
        "{:?}",
        out.result
    );
}

mod decls {
    use fantastic_kernel::texts::Texts;
    use fantastic_kernel::verbs::{self, RecordDecl, Verb};
    use serde_json::json;

    /// Clears things.
    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct ClearArgs {
        /// How many.
        n: Option<i64>,
    }

    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct Rec {
        port: Option<i64>,
    }

    static TEXTS: Texts = Texts::new("@@ verb.clear\nClears things.\n");

    #[test]
    fn a_verb_declares_its_name_and_says_what_it_does() {
        let v = Verb::of::<ClearArgs>("clear", &TEXTS);
        assert_eq!(v.name, "clear");
        assert_eq!(v.doc(), "Clears things.");
    }

    #[test]
    fn a_record_declaration_keeps_its_openness_and_builds_its_schema() {
        let r = RecordDecl::of::<Rec>(true, &TEXTS, "Rec");
        assert!(r.open);
        assert!(r.schema()["properties"].get("port").is_some());
    }

    #[test]
    fn a_call_is_the_verb_then_its_arguments() {
        let c = verbs::call("ping", json!({"n": 1}));
        assert_eq!(c, json!({"type": "ping", "n": 1}));
        assert_eq!(c.as_object().unwrap().keys().next().unwrap(), "type");
    }

    #[test]
    #[should_panic(expected = "arguments are an object")]
    fn a_call_with_non_object_arguments_is_a_programming_error() {
        let _ = verbs::call("ping", json!([1]));
    }

    #[test]
    #[should_panic(expected = "would override the verb")]
    fn a_call_whose_arguments_name_a_type_is_a_programming_error() {
        let _ = verbs::call("ping", json!({"type": "x"}));
    }

    #[test]
    fn a_call_schema_requires_a_type() {
        let mut g = schemars::gen::SchemaGenerator::default();
        let s = serde_json::to_value(verbs::call_with_type(&mut g)).unwrap();
        assert_eq!(s["required"], json!(["type"]));
        assert_eq!(s["properties"]["type"]["minLength"], 1);
    }

    #[test]
    fn unparsed_arguments_are_refused_naming_the_verb_and_why() {
        let r = verbs::unparsed("clear", "wrong shape");
        let text = fantastic_kernel::error_text(&r).expect("a refusal");
        assert!(
            text.contains("clear") && text.contains("wrong shape"),
            "{text}"
        );
    }
}
