//! Unit tests for [`crate::bundle`].

use super::*;
use serde_json::json;

struct FakeBundle;

crate::stand_in_verbs!(fakebundle_verbs { FrobV "frob" {  }, PingV "ping" {  } });
#[async_trait]
impl Handler for FakeBundle {
    type Call = fakebundle_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "fake"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        fakebundle_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    async fn handle(
        &self,
        _agent_id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(json!({"ok": true})))
    }
}

#[tokio::test]
async fn register_and_lookup() {
    let mut reg = BundleRegistry::new();
    reg.register("fake.tools", FakeBundle);
    let b = reg.get("fake.tools").expect("registered");
    let kernel = Arc::new(Kernel::new());
    let agent = crate::Agent::new(
        AgentId::from("x"),
        Some("fake.tools".to_string()),
        None,
        Map::new(),
        std::path::PathBuf::from("/tmp/nowhere/x"),
        true,
    );
    kernel.register(agent);
    let (reply, body) = b
        .handle_binary(
            &AgentId::from("x"),
            Arc::new(json!({"type": "ping"})),
            None,
            &kernel,
        )
        .await
        .unwrap();
    assert_eq!(reply, Some(json!({"ok": true})));
    assert_eq!(body, None);
}

#[test]
fn unknown_handler_returns_none() {
    let reg = BundleRegistry::new();
    assert!(reg.get("nope.tools").is_none());
}

/// Default `handle_binary` impl dispatches the JSON header through `handle`
/// and DROPS the raw blob — never base64-encoded onto the payload (pure
/// streams: base64 on the wire is banned).
#[tokio::test]
async fn default_handle_binary_dispatches_header_and_drops_blob() {
    struct CaptureBundle;
    crate::stand_in_verbs!(capturebundle_verbs { FrobV "frob" {  }, PingV "ping" {  } });
    #[async_trait]
    impl Handler for CaptureBundle {
        type Call = capturebundle_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "capture"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            capturebundle_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            _agent_id: &AgentId,
            call: Self::Call,
            _kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            let payload = &call.payload();
            Ok(Some(json!({
                "type": payload.get("type").cloned().unwrap_or(Value::Null),
                "data": payload.get("data").cloned().unwrap_or(Value::Null),
            })))
        }
    }
    let b: Arc<dyn Bundle> = Arc::new(CaptureBundle);
    let kernel = Arc::new(Kernel::new());
    kernel.register(crate::Agent::new(
        AgentId::from("x"),
        Some("capture.tools".to_string()),
        None,
        Map::new(),
        std::path::PathBuf::from("/tmp/nowhere/x"),
        true,
    ));
    let header = json!({"type": "frob"});
    let blob = vec![0xCA, 0xFE, 0xBA, 0xBE];
    let (reply, body) = b
        .handle_binary(
            &AgentId::from("x"),
            Arc::new(header),
            Some(crate::outcome::Blob::key("data", blob.clone())),
            &kernel,
        )
        .await
        .unwrap();
    let reply = reply.unwrap();
    assert_eq!(reply["type"], "frob");
    // The raw blob is NOT base64-encoded onto the payload — `data` stays absent.
    assert_eq!(reply["data"], Value::Null);
    // Default impl returns no reply body — `None`, which is what tells a leg
    // "this verb answers no chunk" apart from a 0-byte one.
    assert_eq!(body, None);
}

#[test]
fn a_bare_bundle_name_resolves_to_its_tools_module() {
    let mut reg = BundleRegistry::new();
    reg.register("fake.tools", FakeBundle);
    assert!(reg.get("fake").is_some());
    assert!(reg.get("fake.tools").is_some());
    assert!(reg.get("missing").is_none());
}

#[test]
fn a_folder_name_clashes_with_a_registered_bundle() {
    let mut reg = BundleRegistry::new();
    reg.register("fake.tools", FakeBundle);
    assert!(reg.clashes("fake.tools"), "the handler module");
    assert!(reg.clashes("fake"), "its package");
    assert!(!reg.clashes("other"));
}

/// A bundle that takes any field but a negative `port`.
struct Picky;

#[async_trait]
impl Handler for Picky {
    type Call = crate::test_support::NoCall;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "picky"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        crate::test_support::no_verbs()
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        _record: &Map<String, Value>,
    ) -> Option<String> {
        let port = meta.get("port")?.as_i64()?;
        (port < 0).then(|| format!("port {port} is no port"))
    }
    async fn handle(
        &self,
        _agent_id: &AgentId,
        _call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(None)
    }
}

fn fields(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

#[test]
fn a_record_its_bundle_refuses_carries_the_bundles_words_and_the_id_it_was_written_to() {
    let none = Map::new();
    let bad = fields(json!({"port": -1}));
    assert_eq!(
        Picky.check_write("update_agent", &bad, &none, Some("p1")),
        Err(json!({"error": "port -1 is no port", "reason": "invalid_meta", "id": "p1"}))
    );
    // at a create there is no agent to name yet
    assert_eq!(
        Picky.check_write("create_agent", &bad, &none, None),
        Err(json!({"error": "port -1 is no port", "reason": "invalid_meta"}))
    );
    let good = fields(json!({"port": 1}));
    assert_eq!(
        Picky.check_write("update_agent", &good, &none, Some("p1")),
        Ok(good.clone())
    );
}

#[test]
fn a_meta_bundle_that_cannot_stand_is_refused_and_not_registered() {
    let mut reg = BundleRegistry::new();
    reg.register("fake.tools", FakeBundle);
    for (yaml, why) in [
        ("sentence: s\n", "m: base: required — the bundle it extends"),
        (
            "base: fake.tools\n",
            "m: sentence: required — one line saying what it is",
        ),
        (
            "base: fake.tools\nsentence: s\nrecord: [1]\n",
            "m: record: must be a mapping of the fields every instance inherits",
        ),
        (
            "base: nobody\nsentence: s\n",
            "m: base: 'nobody' is no bundle of this kernel — a folder extends a registered \
             handler_module or another meta bundle",
        ),
    ] {
        assert_eq!(
            reg.register_meta_yaml("m", yaml),
            Err(why.to_string()),
            "{yaml}"
        );
        assert!(reg.get("m").is_none());
        assert!(reg.folder_rows().is_empty());
    }
}

#[test]
fn a_meta_bundle_never_extends_itself_through_another() {
    let mut reg = BundleRegistry::new();
    reg.register("fake.tools", FakeBundle);
    reg.register_meta_yaml("a", "base: fake.tools\nsentence: first\n")
        .unwrap();
    reg.register_meta_yaml("b", "base: a\nsentence: over a\n")
        .unwrap();
    assert_eq!(
        reg.register_meta_yaml("a", "base: b\nsentence: second\n"),
        Err("a: base: 'b' leads back to 'a' — a meta bundle cannot extend itself".to_string())
    );
    let row = |name: &str| {
        let rows = reg.folder_rows();
        rows.into_iter().find(|r| r["name"] == name).unwrap()
    };
    assert_eq!(row("a")["sentence"], "first", "the one that stood stays");
    assert_eq!(row("a")["base"], "fake.tools");
    assert!(reg.get("b").is_some(), "and what extends it still resolves");
}
