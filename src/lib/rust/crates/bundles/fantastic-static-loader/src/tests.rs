//! static_loader — declarative YAML roster hydration + the deny-all closure.

use super::*;
use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::test_support::{as_agent, symlink};
use fantastic_kernel::{Agent, AgentRecord, Item};
use serde_json::{json, Map};

/// The verbs the roster agent answers beside `reflect`: a `set` and a `read`, whatever
/// their arguments (the tests only count what reaches it).
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct MockSet {}

/// See [`MockSet`].
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct MockRead {}

mod mock_verbs {
    use super::{MockRead, MockSet};
    fantastic_kernel::verbs! { texts: fantastic_kernel::test_support::NO_TEXTS; "set" => MockSet, "read" => MockRead }
}

/// A trivial roster agent — answers reflect, set and read.
struct MockBundle;

#[async_trait]
impl Handler for MockBundle {
    type Call = mock_verbs::Call;
    fn name(&self) -> &str {
        "mock"
    }
    fn man(&self) -> &'static str {
        "A trivial roster agent."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        mock_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &mock_record::RECORD
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(match call {
            mock_verbs::Call::Reflect(_) => json!({"id": agent_id.0, "sentence": "mock"}),
            _ => json!({"ok": true}),
        }))
    }
}

mod mock_record {
    /// The roster agents' record: freeform (a manifest seeds whatever it likes).
    #[derive(schemars::JsonSchema)]
    pub struct MockRecord {}
    fantastic_kernel::record!(texts: fantastic_kernel::test_support::NO_TEXTS; MockRecord, open);
}

const MANIFEST: &str = r#"
agents:
  - id: memory
    handler_module: mock.tools
    mode: mem
  - id: worker
    handler_module: mock.tools
    can:
      memory: {call: [set, read]}
"#;

/// The kernel's state folder, `<cwd>/.fantastic` (git-ignored). Idempotent, so
/// parallel tests are safe.
fn state() -> std::path::PathBuf {
    let dir = std::env::current_dir().unwrap().join(".fantastic");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mk_kernel() -> Arc<Kernel> {
    let cwd = std::env::current_dir().unwrap();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: state(),
        work_dir: cwd,
    });
    kernel.bundles.register("mock.tools", MockBundle);
    kernel.bundles.register(HANDLER_MODULE, StaticLoaderBundle);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        // the state folder holds the manifests
        state(),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    kernel
}

/// A manifest file inside a temp dir UNDER the kernel's STATE FOLDER, and the
/// guard that deletes it.
///
/// Inside the state folder, because a loader folder and its manifest are read
/// against the state folder: `fs` is the one disk surface and a cold bring-up
/// read is not exempt, so a manifest under `/tmp` is refused. Rust test threads
/// share one cwd, so the file comes to the state folder instead of the cwd
/// going to it.
///
/// The TempDir is RETURNED, never `forget`-ten: a leaked fixture is a file that
/// reappears on every run and lands in `git status` forever.
fn write_manifest(text: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::Builder::new()
        .prefix(".sl_fixture_")
        .tempdir_in(state())
        .unwrap();
    let path = dir.path().join("fantastic.yaml");
    std::fs::write(&path, text).unwrap();
    let rel = path
        .strip_prefix(state())
        .unwrap_or(&path)
        .to_string_lossy()
        .to_string();
    (dir, rel)
}

/// The `can` the operator gives a loader: a create line on itself, so its roster pass
/// (its own sends) may build the manifest's agents under it.
fn roster_line(id: &str) -> Value {
    json!({id: {"create": {"who": ["*"], "what": "*"}}})
}

/// Returns the TempDir guard alongside the kernel: the fixture is deleted when
/// the caller drops it, so a test run leaves the tree exactly as it found it.
async fn boot_with_manifest(text: &str) -> (Arc<Kernel>, tempfile::TempDir) {
    let kernel = mk_kernel();
    // the create boots the loader too, and that pass goes on after the create answered: it
    // gets an empty roster, so the `boot` below is the one pass over `text`
    let (fixture, path) = write_manifest("agents: []");
    // Operator send (top-level → ungated)
    let rec = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE,
                "id": "static_loader",
                "manifest": path,
                "can": roster_line("static_loader"),
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(rec["id"], json!("static_loader"), "loader create: {rec}");
    std::fs::write(fixture.path().join("fantastic.yaml"), text).unwrap();
    // a `boot` sent AS A CALL settles once its own hydration did (#795)
    let again = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(
        again.get("error").is_none() || again.get("booted") == Some(&json!(false)),
        "{again}"
    );
    (kernel, fixture)
}

fn record(kernel: &Arc<Kernel>, id: &str) -> AgentRecord {
    kernel.resolve_target(id).unwrap().record()
}

#[tokio::test]
async fn roster_is_hydrated_as_children_of_the_loader() {
    let (kernel, _fixture) = boot_with_manifest(MANIFEST).await;
    assert!(kernel.exists("memory"));
    assert!(kernel.exists("worker"));
    for id in ["memory", "worker"] {
        assert_eq!(
            record(&kernel, id).parent_id.as_deref(),
            Some("static_loader")
        );
    }
}

#[tokio::test]
async fn declared_agents_carry_exactly_the_manifests_lines() {
    let (kernel, _fixture) = boot_with_manifest(MANIFEST).await;
    // nothing is stamped: the record's `can` is the manifest's
    assert_eq!(
        record(&kernel, "worker").meta["can"],
        json!({"memory": {"call": ["set", "read"]}})
    );
    assert!(record(&kernel, "memory").meta.get("can").is_none());
}

#[tokio::test]
async fn roster_is_closed_a_child_cannot_create_more() {
    let (kernel, _fixture) = boot_with_manifest(MANIFEST).await;
    let r = as_agent(
        AgentId::from("worker"),
        fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "mock.tools"}),
        )]),
    )
    .await
    .remove(0)
    .result;
    // a denial is the unknown answer
    assert_eq!(r["reason"], json!("unknown_agent"), "{r}");
}

#[tokio::test]
async fn boot_is_idempotent_by_id() {
    let (kernel, _fixture) = boot_with_manifest(MANIFEST).await;
    let before = kernel.agent_ids().len();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["booted"], json!(true), "{r}");
    let reapplied: Vec<String> = r["reapplied"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(reapplied.contains(&"memory".to_string()) && reapplied.contains(&"worker".to_string()));
    assert_eq!(r["created"], json!([]));
    assert_eq!(kernel.agent_ids().len(), before);
}

/// The roster pass of a boot the kernel runs itself goes on after its answer: wait for the
/// roster's agent `id`.
async fn until_made(kernel: &Arc<Kernel>, id: &str) {
    for _ in 0..500 {
        if kernel.exists(id) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the hydration made no {id}");
}

/// Create a static_loader under the root with `manifest`; returns the create reply.
async fn create_loader(kernel: &Arc<Kernel>, id: &str, manifest: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
                "id": id, "manifest": manifest, "can": roster_line(id),
            }),
        )],
    )
    .await
    .remove(0)
    .result
}

async fn boot_loader(kernel: &Arc<Kernel>, id: &str) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(id), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result
}

#[tokio::test]
async fn the_manifest_shape_is_judged_at_write_time() {
    // `validate_meta` is SHAPE-ONLY: a named manifest must be a non-empty path
    // string. Readability is boot's question (it reads under the state folder).
    let kernel = mk_kernel();
    for (i, bad) in [json!(""), json!(7), json!(["a.yaml"]), json!(null)]
        .into_iter()
        .enumerate()
    {
        let id = format!("sl_shape{i}");
        let rec = create_loader(&kernel, &id, bad.clone()).await;
        if bad.is_null() {
            // a null is no value of a text field: the bundle's own check refuses it
            assert_eq!(rec["reason"], "invalid_meta", "{bad}: {rec}");
            assert_eq!(
                rec["error"], "static_loader: manifest must be a non-empty path string",
                "{bad}"
            );
        } else {
            // the record declares `manifest` as non-empty text: the engine refuses it by name
            assert_eq!(rec["reason"], "bad_arg", "{bad}: {rec}");
            assert_eq!(rec["arg"], "manifest", "{bad}: {rec}");
        }
        assert!(
            !kernel.exists(id.as_str()),
            "a refused create must leave no agent behind"
        );
    }
}

#[tokio::test]
async fn an_unreadable_manifest_is_reported_at_boot() {
    // The write is shape-only, so the record lands; `boot` names the resolved
    // path in the OS error text and boots nothing.
    let kernel = mk_kernel();
    let rec = create_loader(&kernel, "sl2", json!("nope.yaml")).await;
    assert!(rec.get("error").is_none(), "{rec}");
    let r = boot_loader(&kernel, "sl2").await;
    let abs = fantastic_bundle::realpath(&state())
        .unwrap()
        .join("nope.yaml");
    assert_eq!(
        r,
        json!({
            "error": format!(
                "static_loader: cannot read manifest 'nope.yaml': \
                 [Errno 2] No such file or directory: {}",
                fantastic_bundle::quote_str(&abs.to_string_lossy())
            ),
            "booted": false,
        })
    );
}

#[tokio::test]
async fn the_manifest_is_read_against_the_state_folder() {
    let kernel = mk_kernel();
    let (_fx, rel) = write_manifest(MANIFEST);
    let rec = create_loader(&kernel, "sl_state", json!(rel)).await;
    assert!(rec.get("error").is_none(), "{rec}");
    for id in ["memory", "worker"] {
        until_made(&kernel, id).await;
        assert_eq!(
            record(&kernel, id).parent_id,
            Some("sl_state".to_string()),
            "{id}"
        );
    }
}

#[tokio::test]
async fn a_roster_entry_without_an_id_is_refused_loud() {
    // #105 — the roster is keyed by id, so an id-less entry can never match the
    // agent the LAST boot minted: every reboot created ANOTHER one beside it and
    // the flush persisted them all, with no word to the operator.
    let (kernel, _fixture) = boot_with_manifest("agents:\n  - handler_module: mock.tools\n").await;
    let before = kernel.agent_ids().len();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["booted"], json!(false), "{r}");
    let err = r["error"].as_str().unwrap_or_default();
    assert!(err.contains("explicit id"), "{err}");
    assert!(err.contains("mock.tools"), "the entry is named: {err}");
    // NOTHING was created — not on this boot, and not by the create-time boot.
    assert_eq!(kernel.agent_ids().len(), before);
    assert_eq!(before, 2, "just the root + the loader itself");
}

#[tokio::test]
async fn an_id_less_entry_is_refused_before_the_valid_ones_hydrate() {
    // The refusal is a REFUSAL, not a skip: boot stops at the bad entry.
    let (kernel, _fixture) = boot_with_manifest(
        "agents:\n  - handler_module: mock.tools\n  - id: memory\n    handler_module: mock.tools\n",
    )
    .await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["booted"], json!(false), "{r}");
    assert!(!kernel.exists("memory"));
}

// ─── the exact-text sweep ───────────────────────────────────

/// A loader agent built directly, so a record this bundle's `validate_meta`
/// would refuse can still be reflected/booted (nothing gates the
/// in-memory record either).
fn loader_with_meta(meta: Map<String, Value>) -> Arc<Agent> {
    Agent::new(
        AgentId::from("sl"),
        Some(HANDLER_MODULE.to_string()),
        None,
        meta,
        std::path::PathBuf::new(),
        false,
    )
}

fn meta_of(pairs: &[(&str, Value)]) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_string(), v.clone());
    }
    m
}

#[tokio::test]
async fn an_unknown_verb_is_a_coded_refusal() {
    // `shutdown` is not a verb of this bundle either.
    let (kernel, _fixture) = boot_with_manifest(MANIFEST).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "frobnicate"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], json!("unhandled"), "{r}");
    assert_eq!(r["verb"], json!("frobnicate"), "{r}");
    // `shutdown` is declared by none: refused like any unknown verb
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "shutdown"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], json!("unhandled"), "{r}");
}

#[tokio::test]
async fn a_record_without_a_manifest_boots_with_its_own_text() {
    // A loader may exist before its roster does; `boot` says so in
    // its own words rather than the record being unwritable.
    let kernel = mk_kernel();
    let rec = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE, "id": "sl4",
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(rec["id"], json!("sl4"), "{rec}");
    let b = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("sl4"), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        b,
        json!({
            "error": "static_loader: no 'manifest' path on the record",
            "booted": false,
        })
    );
}

/// `agents:` that is no list (a mapping by id, a bare name) is refused at boot, naming the
/// manifest, and none of what it names is created.
#[tokio::test]
async fn a_manifest_whose_agents_are_no_list_boots_nothing() {
    for (id, text) in [
        (
            "sl_map",
            "agents:\n  memory:\n    handler_module: mock.tools\n",
        ),
        ("sl_name", "agents: memory\n"),
    ] {
        let kernel = mk_kernel();
        let (_fixture, rel) = write_manifest(text);
        let rec = create_loader(&kernel, id, json!(rel)).await;
        assert!(rec.get("error").is_none(), "{rec}");
        assert_eq!(
            boot_loader(&kernel, id).await,
            json!({
                "error": format!(
                    "static_loader: `agents:` in {} must be a list",
                    fantastic_bundle::quote_str(&rel)
                ),
                "booted": false,
            })
        );
        assert!(!kernel.exists("memory"), "{text:?}");
    }
}

#[test]
fn an_empty_manifest_string_is_no_manifest() {
    // Only a non-empty string counts as a manifest.
    let agent = loader_with_meta(meta_of(&[("manifest", json!(""))]));
    assert_eq!(
        load_manifest(&agent, &state()).unwrap_err(),
        "static_loader: no 'manifest' path on the record"
    );
}

#[tokio::test]
async fn a_manifest_outside_the_state_folder_is_refused_at_boot() {
    // The cold bring-up read is not exempt from the state-folder law, and
    // the tail is the `fs` error's own text.
    let kernel = mk_kernel();
    let rec = create_loader(&kernel, "sl3", json!("/etc/hosts")).await;
    assert!(rec.get("error").is_none(), "{rec}");
    let err = boot_loader(&kernel, "sl3").await["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        err.starts_with(
            "static_loader: cannot read manifest '/etc/hosts': fs: path '/etc/hosts' escapes root"
        ),
        "{err}"
    );
}

#[test]
fn an_absolute_manifest_inside_the_state_folder_is_refused() {
    // `fs.resolve` refuses ANY leading '/', re-rooting nothing.
    let (fixture, rel) = write_manifest(MANIFEST);
    let abs = state().join(&rel);
    let agent = loader_with_meta(meta_of(&[("manifest", json!(abs.display().to_string()))]));
    let err = load_manifest(&agent, &state()).unwrap_err();
    assert!(
        err.starts_with(&format!(
            "static_loader: cannot read manifest {q}: fs: path {q} escapes root",
            q = fantastic_bundle::quote_str(&abs.to_string_lossy())
        )),
        "{err}"
    );
    drop(fixture);
}

#[test]
fn a_symlinked_manifest_escaping_the_state_folder_is_refused() {
    // The clamp resolves symlinks, and the escape is reported
    // under the `cannot read manifest` prefix.
    let (fixture, rel) = write_manifest(MANIFEST);
    let link = state().join(&rel).with_file_name("link.yaml");
    symlink("/etc/hosts", &link).unwrap();
    let rel_link = std::path::Path::new(&rel)
        .with_file_name("link.yaml")
        .display()
        .to_string();
    let agent = loader_with_meta(meta_of(&[("manifest", json!(rel_link.clone()))]));
    let err = load_manifest(&agent, &state()).unwrap_err();
    assert!(
        err.starts_with(&format!(
            "static_loader: cannot read manifest {q}: fs: path {q} escapes root",
            q = fantastic_bundle::quote_str(&rel_link)
        )),
        "{err}"
    );
    drop(fixture);
}

#[test]
fn a_falsy_yaml_document_boots_empty() {
    // an empty document is an empty mapping
    for doc in ["", "~", "{}"] {
        let (fixture, rel) = write_manifest(doc);
        let agent = loader_with_meta(meta_of(&[("manifest", json!(rel))]));
        assert_eq!(
            load_manifest(&agent, &state()).unwrap(),
            Vec::<Value>::new(),
            "{doc:?}"
        );
        drop(fixture);
    }
    let (fixture, rel) = write_manifest("[1]");
    let agent = loader_with_meta(meta_of(&[("manifest", json!(rel.clone()))]));
    assert_eq!(
        load_manifest(&agent, &state()).unwrap_err(),
        format!(
            "static_loader: manifest {} must be a mapping with `agents:`",
            fantastic_bundle::quote_str(&rel)
        )
    );
    drop(fixture);
}

#[tokio::test]
async fn a_roster_entry_without_a_handler_module_is_refused_and_a_bad_one_is_judged_by_create() {
    let (kernel, _fixture) = boot_with_manifest("agents:\n  - id: a\n").await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["booted"], json!(false), "{r}");
    assert_eq!(
        r["error"],
        json!("static_loader: each roster entry needs a handler_module: {'id': 'a'}")
    );
    // a handler_module that is empty or not text is judged by `create_agent`
    for value in ["''", "0", "5"] {
        let (kernel, _fixture) = boot_with_manifest(&format!(
            "agents:\n  - id: a\n    handler_module: {value}\n"
        ))
        .await;
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("static_loader"),
                json!({"type": "boot"}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["booted"], json!(false), "{r}");
        assert!(
            r["error"]
                .as_str()
                .unwrap()
                .starts_with("static_loader: create failed for {'id': 'a', 'handler_module': "),
            "{r}"
        );
    }
}

/// A spec's own `type` key never changes the verb: the entry is created.
#[tokio::test]
async fn a_spec_type_key_cannot_change_the_create_verb() {
    let (kernel, _fixture) = boot_with_manifest(
        "agents:\n  - id: a\n    handler_module: mock.tools\n    type: reflect\n",
    )
    .await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["booted"], json!(true), "{r}");
    assert!(kernel.exists("a"), "{r}");
}

#[test]
fn reflect_display_name_empty_falls_back_to_id() {
    // An empty `display_name` falls back to the id.
    let agent = loader_with_meta(meta_of(&[("display_name", json!(""))]));
    assert_eq!(reflect_reply(&agent)["display_name"], json!("sl"));
    let agent = loader_with_meta(meta_of(&[("display_name", json!("Roster"))]));
    assert_eq!(reflect_reply(&agent)["display_name"], json!("Roster"));
}

#[test]
fn reflect_manifest_is_the_raw_meta_value() {
    // The manifest is reported as written.
    let agent = loader_with_meta(meta_of(&[("manifest", json!(7))]));
    assert_eq!(reflect_reply(&agent)["manifest"], json!(7));
    let agent = loader_with_meta(Map::new());
    assert_eq!(reflect_reply(&agent)["manifest"], Value::Null);
}

#[test]
fn the_loader_declares_its_boot_and_its_record() {
    let names: Vec<&str> = declared::VERBS.iter().map(|v| v.name).collect();
    assert_eq!(names, ["boot"]);
    assert!(!declared::VERBS[0].doc().is_empty());
    assert!(RECORD.schema()["properties"]["manifest"].is_object());
}

#[tokio::test]
async fn a_manifest_that_reassigns_a_handler_module_fails_loud() {
    // The text quotes all three names as `repr` does (no `Some(...)`).
    let (kernel, fixture) = boot_with_manifest(MANIFEST).await;
    drop(fixture);
    let (fixture, path) =
        write_manifest("agents:\n  - id: memory\n    handler_module: static_loader.tools\n");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": "static_loader", "manifest": path}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["updated"], json!(true), "{r}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        r,
        json!({
            "error": "static_loader: 'memory' exists as 'mock.tools' but the manifest \
                      declares 'static_loader.tools' — a handler_module is fixed at create; \
                      delete the agent to re-declare it",
            "booted": false,
        })
    );
    drop(fixture);
}

/// A manifest re-applies only the agents its loader placed: an id that lives outside
/// the loader (a sibling, `user`, the root) is refused and left as it is.
#[tokio::test]
async fn a_manifest_never_re_applies_an_agent_outside_its_loader() {
    let (kernel, fixture) = boot_with_manifest(MANIFEST).await;
    drop(fixture);
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "create_agent", "parent_id": "kernel", "id": "outsider",
                   "handler_module": "mock.tools"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], json!("outsider"), "{made}");
    let (_fixture, path) = write_manifest(
        "agents:\n  - id: outsider\n    handler_module: mock.tools\n    display_name: taken\n",
    );
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": "static_loader", "manifest": path}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["updated"], json!(true), "{r}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["booted"], json!(false), "{r}");
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("'outsider' exists outside this loader"),
        "{r}"
    );
    assert!(record(&kernel, "outsider")
        .meta
        .get("display_name")
        .is_none());
}

#[tokio::test]
async fn a_refused_re_apply_names_the_agent_and_forwards_the_error() {
    // Only a TRUTHY error is a failure, and the tail is `str(error)`.
    // (The kernel's own refusal text is pinned by C19/C26/C27, not here.)
    let (kernel, fixture) = boot_with_manifest(MANIFEST).await;
    drop(fixture);
    let (_fixture, path) = write_manifest(
        "agents:\n  - id: memory\n    handler_module: mock.tools\n    handler_module_x: 1\n    id_2: 2\n    display_name: ''\n    can: 5\n",
    );
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": "static_loader", "manifest": path}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["updated"], json!(true), "{r}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "boot"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["booted"], json!(false), "{r}");
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .starts_with("static_loader: re-applying 'memory': "),
        "{r}"
    );
}

// The manifest reader is the kernel's one YAML reader (`yaml_io::load`,
// YAML 1.1 loader); its vectors live with it
// (`fantastic-kernel/src/yaml_io/read_tests.rs`).

/// A NON-SCALAR mapping key is an error (`found unhashable
/// key`): the manifest is refused as invalid YAML, never read as a mapping with
/// a stringified key (the old yaml-rust2 reader accepted `? [a]\n: 1`).
#[test]
fn an_unhashable_mapping_key_is_invalid_yaml() {
    for doc in ["? [a]\n: 1", "? {a: 1}\n: 1\n", "[a]: 1\n"] {
        let (fixture, rel) = write_manifest(doc);
        let agent = loader_with_meta(meta_of(&[("manifest", json!(rel.clone()))]));
        let err = load_manifest(&agent, &state()).unwrap_err();
        assert!(
            err.starts_with(&format!(
                "static_loader: manifest {} is not valid YAML: ",
                fantastic_bundle::quote_str(&rel)
            )) && err.contains("found unhashable key"),
            "{doc:?}: {err}"
        );
        drop(fixture);
    }
}

/// The unknown type, as TEXT — key order is part of
/// the wire (`preserve_order`) and `Value` equality ignores it.
#[tokio::test]
async fn unknown_type_wire_shape_is_byte_exact() {
    let (kernel, _fixture) = boot_with_manifest(MANIFEST).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("static_loader"),
            json!({"type": "frob"}),
        )],
    )
    .await
    .remove(0)
    .result;
    // the agent's own entry refuses: the verb it was asked, and what it answers
    assert_eq!(r["reason"], json!("unhandled"), "{r}");
    assert_eq!(r["verb"], json!("frob"), "{r}");
    assert!(
        r["error"].as_str().is_some_and(|e| e.contains("boot")),
        "{r}"
    );
    // a call with no verb at all is refused the same way
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("static_loader"), json!({}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
}

/// ONCE LOADED, THE LOADER IS AN AGENT LIKE ANY OTHER: its roster pass is its own
/// sends, checked against its own lines, whoever sends `boot` (an agent holding a
/// `boot` line on it, the operator) — the same pass either way. A deleted roster
/// agent comes back and a changed line is re-applied: the manifest is truth, within
/// what the loader holds.
#[tokio::test]
async fn a_boot_is_the_loaders_own_whoever_sends_it() {
    let (kernel, _fixture) = boot_with_manifest(
        "agents:\n  - id: memory\n    handler_module: mock.tools\n  - id: worker\n    \
         handler_module: mock.tools\n    can:\n      memory: {call: [set, read]}\n",
    )
    .await;
    for p in [
        json!({"type": "update_agent", "id": "worker", "can": {"static_loader": {"call": ["boot"]}}}),
        json!({"type": "delete_agent", "id": "memory"}),
    ] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(AgentId::from("kernel"), p)],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "{r}");
    }
    let r = as_agent(
        AgentId::from("worker"),
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("static_loader"),
                json!({"type": "boot"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        r,
        json!({"booted": true, "created": ["memory"], "reapplied": ["worker"]}),
        "{r}"
    );
    assert_eq!(
        record(&kernel, "worker").meta["can"],
        json!({"memory": {"call": ["set", "read"]}})
    );
}

/// The boot the kernel gives a loader after a restart ([`Kernel::announce`], as
/// `kernel_start`'s `boot_all` and the shell do) is the same pass as at its create:
/// the loader's own, so the manifest is re-applied.
#[tokio::test]
async fn the_boot_after_load_is_the_same_pass_as_at_create() {
    let (kernel, _fixture) =
        boot_with_manifest("agents:\n  - id: memory\n    handler_module: mock.tools\n").await;
    assert!(kernel.exists("memory"));
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "delete_agent", "id": "memory"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["deleted"], json!(true), "{r}");
    let loader = kernel.resolve_target("static_loader").expect("loader");
    let out = kernel
        .announce(&loader, json!({"type": "boot"}))
        .await
        .expect("the loader declares boot");
    // a boot the kernel runs directly answers at once (#795): the roster's creates are
    // calls, and the agent is back once they settled
    assert_eq!(out.result, json!({"booted": true}), "{}", out.result);
    until_made(&kernel, "memory").await;
}

/// A loader whose record holds no create line still builds its roster: the roster
/// sits in its own tree, and position creates there.
#[tokio::test]
async fn a_loader_without_a_create_line_builds_its_roster_by_position() {
    let kernel = mk_kernel();
    let (_fixture, path) =
        write_manifest("agents:\n  - id: memory\n    handler_module: mock.tools\n");
    let rec = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({
                "type": "create_agent", "parent_id": "kernel",
                "handler_module": HANDLER_MODULE, "id": "static_loader",
                "manifest": path,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(rec["id"], json!("static_loader"), "{rec}");
    until_made(&kernel, "memory").await;
    assert_eq!(
        record(&kernel, "memory").parent_id.as_deref(),
        Some("static_loader")
    );
}

/// Every argument, given as text, is read as the type it is declared; a wrong one is
/// refused by its path.
#[test]
fn every_declared_argument_reads_from_text_and_refuses_by_its_path() {
    use fantastic_kernel::test_support::arguments::{unread, unrefused};
    let wrong = [
        unread(&crate::StaticLoaderBundle),
        unrefused(&crate::StaticLoaderBundle),
    ]
    .concat();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
