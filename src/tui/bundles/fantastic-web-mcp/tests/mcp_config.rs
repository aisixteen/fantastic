//! THE LEG KEEPS `.mcp.json` RIGHT — through a real file_bridge, as the leg.
//!
//! No `file_bridge_id` → nothing happens. Set → the config is read through the
//! bridge, `mcpServers.fantastic` made `{command: <this binary>, args: ["mcp"]}`,
//! written back only when it changed, every other key kept; anything that fails is
//! loud (the boot's `{error, reason: "invalid_meta"}`, reflect `mcp_config_error`).

use std::sync::Arc;

use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    AgentId, BundleRegistry, Item, Kernel,
};
use fantastic_web_mcp::{server_entry, with_entry, WebMcpBundle, HANDLER_MODULE};
use serde_json::{json, Value};

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    let item = Item::new(AgentId::from(target), payload);
    fantastic_kernel::test_support::send_settled(&Arc::clone(k), vec![item])
        .await
        .remove(0)
        .result
}

const VERBS: [&str; 2] = ["read_stream", "write"];

/// A kernel running in `dir`, a bridge `cfg` over it exposing `.mcp.json`
/// (`grant`: whether the leg holds its line on it), and the leg `mcp` with `meta`.
async fn setup(dir: &std::path::Path, grant: bool, meta: Value) -> (Arc<Kernel>, Value) {
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, WebMcpBundle);
    reg.register(
        fantastic_file::HANDLER_MODULE,
        fantastic_file::FileBundle::default(),
    );
    reg.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::one_shot(dir.join(".fantastic"), dir))
            .expect("boots")
            .kernel,
    );
    let root = k.root().expect("root").id.0.clone();
    let r = op(
        &k,
        &root,
        json!({"type": "create_agent", "parent_id": root, "id": "cfg",
        "handler_module": fantastic_file::HANDLER_MODULE, "allow": [".mcp.json"]}),
    )
    .await;
    assert!(r.get("error").is_none(), "create cfg: {r}");
    let can = if grant {
        json!({"cfg": {"call": VERBS}})
    } else {
        json!({})
    };
    let mut create = json!({"type": "create_agent", "parent_id": root, "id": "mcp",
        "handler_module": HANDLER_MODULE, "can": can});
    for (key, v) in meta.as_object().cloned().unwrap_or_default() {
        create[key] = v;
    }
    let r = op(&k, &root, create).await;
    assert!(r.get("error").is_none(), "create mcp: {r}");
    let boot = op(&k, "mcp", json!({"type": "boot"})).await;
    (k, boot)
}

fn wired() -> Value {
    json!({"file_bridge_id": "cfg", "mcp_config_file": ".mcp.json"})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_config_is_created_with_this_binary() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (_k, boot) = setup(tmp.path(), true, wired()).await;
    assert_eq!(boot, Value::Null, "{boot}");
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(tmp.path().join(".mcp.json")).unwrap())
            .unwrap();
    assert_eq!(doc["mcpServers"]["fantastic"], server_entry().unwrap());
    assert_eq!(doc["mcpServers"]["fantastic"]["args"], json!(["mcp"]));
    assert!(
        std::path::Path::new(doc["mcpServers"]["fantastic"]["command"].as_str().unwrap())
            .is_absolute()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn other_servers_and_keys_are_kept_and_a_stale_entry_is_corrected() {
    let tmp = tempfile::TempDir::new().unwrap();
    let before = r#"{"zeta": 1, "mcpServers": {"other": {"command": "x", "args": ["y"]}, "fantastic": {"command": "/old/fantastic", "args": ["mcp"]}}, "alpha": true}"#;
    std::fs::write(tmp.path().join(".mcp.json"), before).unwrap();
    let (k, boot) = setup(tmp.path(), true, wired()).await;
    assert_eq!(boot, Value::Null, "{boot}");
    let after = std::fs::read_to_string(tmp.path().join(".mcp.json")).unwrap();
    let doc: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(
        doc["mcpServers"]["other"],
        json!({"command": "x", "args": ["y"]})
    );
    assert_eq!(doc["mcpServers"]["fantastic"], server_entry().unwrap());
    let keys: Vec<&String> = doc.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["zeta", "mcpServers", "alpha"], "key order kept");
    // right already: the next boot writes nothing
    let mtime = std::fs::metadata(tmp.path().join(".mcp.json"))
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(op(&k, "mcp", json!({"type": "boot"})).await, Value::Null);
    assert_eq!(
        std::fs::metadata(tmp.path().join(".mcp.json"))
            .unwrap()
            .modified()
            .unwrap(),
        mtime
    );
    assert!(op(&k, "mcp", json!({"type": "reflect"}))
        .await
        .get("mcp_config_error")
        .is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_file_bridge_id_does_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (k, boot) = setup(tmp.path(), true, json!({"mcp_config_file": ".mcp.json"})).await;
    assert_eq!(boot, Value::Null);
    assert!(!tmp.path().join(".mcp.json").exists());
    assert!(op(&k, "mcp", json!({"type": "reflect"}))
        .await
        .get("mcp_config_error")
        .is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn set_and_unusable_is_loud() {
    // no path on the bridge
    let tmp = tempfile::TempDir::new().unwrap();
    let (k, boot) = setup(tmp.path(), true, json!({"file_bridge_id": "cfg"})).await;
    assert_eq!(boot["reason"], "invalid_meta", "{boot}");
    assert!(
        boot["error"].as_str().unwrap().contains("mcp_config_file"),
        "{boot}"
    );
    let r = op(&k, "mcp", json!({"type": "reflect"})).await;
    assert!(
        r["mcp_config_error"]
            .as_str()
            .unwrap()
            .contains("mcp_config_file"),
        "{r}"
    );

    // the bridge does not admit the leg
    let tmp = tempfile::TempDir::new().unwrap();
    let (_k, boot) = setup(tmp.path(), false, wired()).await;
    assert_eq!(boot["reason"], "invalid_meta", "{boot}");
    assert!(
        boot["error"]
            .as_str()
            .unwrap_or_default()
            .contains("read_stream"),
        "{boot}"
    );
    assert!(!tmp.path().join(".mcp.json").exists());

    // not a JSON object: never overwritten
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join(".mcp.json"), "[1, 2]").unwrap();
    let (_k, boot) = setup(tmp.path(), true, wired()).await;
    assert!(
        boot["error"]
            .as_str()
            .unwrap()
            .contains("not a JSON object"),
        "{boot}"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join(".mcp.json")).unwrap(),
        "[1, 2]"
    );
}

/// A config that cannot be read as JSON text is somebody's file: refused by name, and left
/// byte for byte as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_config_that_is_no_json_text_is_left_as_it_was() {
    for (bytes, says) in [
        (
            b"{\"mcpServers\": {".as_slice(),
            "cfg .mcp.json: the file is not JSON: ",
        ),
        (
            b"{\"a\": \"\xff\"}".as_slice(),
            "cfg .mcp.json: not utf-8 (",
        ),
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join(".mcp.json");
        std::fs::write(&file, bytes).unwrap();
        let (k, boot) = setup(tmp.path(), true, wired()).await;
        assert_eq!(boot["reason"], "invalid_meta", "{boot}");
        assert!(boot["error"].as_str().unwrap().contains(says), "{boot}");
        let r = op(&k, "mcp", json!({"type": "reflect"})).await;
        assert!(
            r["mcp_config_error"].as_str().unwrap().contains(says),
            "{r}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
    }
}

/// A bridge that lets the leg read and not write: the boot is refused naming the write, and
/// `reflect` keeps saying so until a boot succeeds.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_write_is_loud_until_a_boot_succeeds() {
    let tmp = tempfile::TempDir::new().unwrap();
    let file = tmp.path().join(".mcp.json");
    std::fs::write(&file, "{}").unwrap();
    let mut meta = wired();
    meta["can"] = json!({"cfg": {"call": ["read_stream"]}});
    let (k, boot) = setup(tmp.path(), true, meta).await;
    assert_eq!(boot["reason"], "invalid_meta", "{boot}");
    assert!(
        boot["error"]
            .as_str()
            .unwrap()
            .contains("cfg write .mcp.json: "),
        "{boot}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
    let r = op(&k, "mcp", json!({"type": "reflect"})).await;
    assert_eq!(r["mcp_config_error"], boot["error"], "{r}");

    let root = k.root().expect("root").id.0.clone();
    let r = op(
        &k,
        &root,
        json!({"type": "update_agent", "id": "mcp", "can": {"cfg": {"call": VERBS}}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(op(&k, "mcp", json!({"type": "boot"})).await, Value::Null);
    let r = op(&k, "mcp", json!({"type": "reflect"})).await;
    assert!(r.get("mcp_config_error").is_none(), "{r}");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(doc["mcpServers"]["fantastic"], server_entry().unwrap());
}

fantastic_kernel::stand_in_verbs!(chunk_verbs {
    ReadStream "read_stream" { path: String, offset: i64 },
    Write "write" { path: String, bytes: String },
});

/// A bridge that is not `file_bridge`: `whole.json` comes in two chunks, any other path in
/// one that says neither `eof` nor where to read on. It keeps what is written to it.
#[derive(Default, Clone)]
struct Chunks(Arc<std::sync::Mutex<Vec<(String, String)>>>);

const TWO_CHUNKS: (&str, &str) = (r#"{"kept": tr"#, "ue}");

#[async_trait::async_trait]
impl fantastic_kernel::Handler for Chunks {
    type Call = chunk_verbs::Call;
    fn name(&self) -> &str {
        "chunks"
    }
    fn man(&self) -> &'static str {
        "A test stand-in bridge."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        chunk_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::Reply, fantastic_kernel::bundle::BundleError> {
        Ok(Some(match call {
            chunk_verbs::Call::Write(w) => {
                self.0.lock().unwrap().push((w.path, w.bytes));
                json!({"written": true})
            }
            _ => json!({"id": id.as_str(), "sentence": "a bridge"}),
        }))
    }
    async fn handle_binary(
        &self,
        id: &AgentId,
        call: Self::Call,
        _body: Option<fantastic_kernel::Blob>,
        k: &Arc<Kernel>,
    ) -> Result<
        (fantastic_kernel::Reply, Option<fantastic_kernel::Blob>),
        fantastic_kernel::bundle::BundleError,
    > {
        let chunk_verbs::Call::ReadStream(r) = &call else {
            return Ok((self.handle(id, call, k).await?, None));
        };
        let first = TWO_CHUNKS.0.len() as i64;
        let (meta, bytes) = match (r.path.as_str(), r.offset) {
            ("whole.json", 0) => (json!({"bytes": null, "next_offset": first}), TWO_CHUNKS.0),
            ("whole.json", at) if at == first => {
                (json!({"bytes": null, "eof": true}), TWO_CHUNKS.1)
            }
            _ => (json!({"bytes": null}), TWO_CHUNKS.0),
        };
        Ok((
            Some(meta),
            Some(fantastic_kernel::Blob::key(
                "bytes",
                bytes.as_bytes().to_vec(),
            )),
        ))
    }
}

/// The config is read chunk by chunk to its `eof`. A chunk that names no way on is a refusal:
/// half a file is never taken for the whole and written back.
#[tokio::test(flavor = "multi_thread")]
async fn a_config_is_read_to_its_end_or_not_written_at_all() {
    let bridge = Chunks::default();
    let mut reg = BundleRegistry::new();
    reg.register(HANDLER_MODULE, WebMcpBundle);
    reg.register("chunks.tools", bridge.clone());
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().expect("root").id.0.clone();
    let mut boots = Vec::new();
    for rec in [
        json!({"id": "cfg", "handler_module": "chunks.tools"}),
        json!({"id": "cut", "handler_module": HANDLER_MODULE, "file_bridge_id": "cfg",
               "mcp_config_file": "cut.json", "can": {"cfg": {"call": VERBS}}}),
        json!({"id": "whole", "handler_module": HANDLER_MODULE, "file_bridge_id": "cfg",
               "mcp_config_file": "whole.json", "can": {"cfg": {"call": VERBS}}}),
    ] {
        let mut create = rec.clone();
        create["type"] = json!("create_agent");
        create["parent_id"] = json!(root);
        let r = op(&k, &root, create).await;
        assert!(r.get("error").is_none(), "create: {r}");
        if rec["id"] != "cfg" {
            boots.push(op(&k, rec["id"].as_str().unwrap(), json!({"type": "boot"})).await);
        }
    }
    assert_eq!(boots[0]["reason"], "invalid_meta", "{}", boots[0]);
    assert_eq!(
        boots[0]["error"], "cfg read_stream cut.json: the reply names no next_offset",
        "{}",
        boots[0]
    );
    assert_eq!(boots[1], Value::Null, "{}", boots[1]);
    let written = bridge.0.lock().unwrap().clone();
    assert!(!written.is_empty());
    for (path, text) in &written {
        assert_eq!(path, "whole.json", "{text}");
        let doc: Value = serde_json::from_str(text).unwrap();
        assert_eq!(doc["kept"], true, "{doc}");
        assert_eq!(doc["mcpServers"]["fantastic"], server_entry().unwrap());
    }
}

#[test]
fn mcp_servers_must_be_an_object() {
    let e = with_entry(r#"{"mcpServers": []}"#, &json!({})).unwrap_err();
    assert!(e.contains("mcpServers"), "{e}");
}
