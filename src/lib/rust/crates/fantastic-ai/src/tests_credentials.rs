//! A backend's key, read from a credential store at USE time
//! ([`crate::credentials`]).
//!
//! Against a real `credential_store` (file backend under a temp dir, keychain in
//! memory): the reader asks AS the agent, pinned to the endpoint's host, the
//! answer marked secret; nothing is cached, so a rotated key is used by the next
//! request; no value lands in the ledger.

use crate::credentials::{key_reader, CredentialError};
use crate::provider::ProviderError;
use fantastic_credential_store::test_support as creds;
use fantastic_kernel::agent::Agent;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};
use std::sync::Arc;

const EP: &str = "https://api.example.com/v1/messages";
const KEY: &str = "sk-ant-live-0123456789";
const KEY2: &str = "sk-ant-rotated-9876543210";

/// A kernel with a guid, the credential store, and agent `ai` whose record names
/// `credentials: {store: creds, ref: claude}` — the ref bound to
/// `api.example.com`.
async fn mk(tmp: &tempfile::TempDir) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel
        .bundles
        .register(fantastic_credential_store::HANDLER_MODULE, creds::bundle());
    kernel.bundles.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        json!({"guid": "g1"}).as_object().cloned().unwrap(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    creds::set_key(&kernel, tmp.path(), "ai", "claude", "api.example.com", KEY).await;
    let mut meta = Map::new();
    creds::add_credentials(&mut meta, "claude");
    fantastic_kernel::test_support::register(
        &kernel,
        Agent::new(
            AgentId::from("ai"),
            None,
            Some(root.id.clone()),
            meta,
            std::path::PathBuf::new(),
            false,
        ),
    );
    kernel
}

#[tokio::test]
async fn the_reader_reads_the_key_per_request_and_records_none() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let read = key_reader(&AgentId::from("ai"), &k, "responses_backend", true);
    assert_eq!(
        fantastic_kernel::test_support::as_agent(AgentId::from("ai"), read.read_now(EP)).await,
        Ok(Some(KEY.to_string()))
    );
    // rotate
    creds::set_key(&k, tmp.path(), "ai", "claude", "api.example.com", KEY2).await;
    assert_eq!(
        fantastic_kernel::test_support::as_agent(AgentId::from("ai"), read.read_now(EP)).await,
        Ok(Some(KEY2.to_string())),
        "a rotated key is used by the next request"
    );
    let ledger = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "ledger"}),
        )],
    )
    .await
    .remove(0)
    .result
    .to_string();
    assert!(!ledger.contains(KEY) && !ledger.contains(KEY2), "{ledger}");
}

#[tokio::test]
async fn a_key_bound_to_another_host_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let read = key_reader(&AgentId::from("ai"), &k, "responses_backend", true);
    let e = fantastic_kernel::test_support::as_agent(
        AgentId::from("ai"),
        read.read_now("https://evil.example.net/v1/messages"),
    )
    .await
    .unwrap_err();
    assert!(e.0.contains("bound to host 'api.example.com'"), "{e}");
    assert_eq!(
        e.0,
        "responses_backend: credentials creds/claude: credential_store: ref 'claude' is bound \
         to host 'api.example.com', not 'evil.example.net' — refused, nothing read"
    );
}

#[tokio::test]
async fn no_credentials_is_no_key_or_a_loud_refusal() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    fantastic_kernel::test_support::register(
        &k,
        Agent::new(
            AgentId::from("bare"),
            None,
            Some(AgentId::from("kernel_state")),
            Map::new(),
            std::path::PathBuf::new(),
            false,
        ),
    );
    let bare = AgentId::from("bare");
    assert_eq!(
        fantastic_kernel::test_support::as_agent(
            bare.clone(),
            key_reader(&bare, &k, "vllm_backend", false).read_now(EP)
        )
        .await,
        Ok(None)
    );
    let e = fantastic_kernel::test_support::as_agent(
        bare.clone(),
        key_reader(&bare, &k, "responses_backend", true).read_now(EP),
    )
    .await
    .unwrap_err();
    assert_eq!(
        e.0,
        "responses_backend: no `credentials` on bare — name the key's credential store and ref \
         (the verb `update_agent` sets it: `credentials` holds `store` and `ref`)"
    );
    // a raise renders under the `CredentialError` class name
    let pe: ProviderError = e.into();
    assert_eq!(pe.kind, "CredentialError");
}

#[tokio::test]
async fn a_malformed_record_or_a_missing_field_is_named() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let ai = AgentId::from("ai");
    let set_cred = |v: Value| {
        let mut patch = Map::new();
        patch.insert("credentials".into(), v);
        fantastic_kernel::test_support::update(&k, &ai, patch);
    };
    set_cred(json!({"store": "creds"}));
    assert_eq!(
        fantastic_kernel::test_support::as_agent(ai.clone(), key_reader(&ai, &k, "responses_backend", true)
            .read_now(EP)).await
            .unwrap_err(),
        CredentialError(
            "responses_backend: credentials creds/: get: argument 'ref' must be string of at least 1 character(s), got text \"\""
                .to_string()
        )
    );
    // a ref with no `api_key` field — declared by the operator's `update_agent`
    // (which replaces the map, so `claude` rides along), then stored
    set_cred(json!({"store": "creds", "ref": "other"}));
    let store = AgentId::from(creds::STORE);
    let mut refs = k.resolve_target(store.as_str()).unwrap().record().meta["refs"].clone();
    refs["other"] = json!({"host": "api.example.com"});
    let declared = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "update_agent", "id": creds::STORE, "refs": refs}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(declared["updated"], json!(true), "{declared}");
    let out = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(
            store,
            json!({"type": "set", "ref": "other", "fields": {"token": "t"}}),
        )],
    )
    .await
    .remove(0);
    assert_eq!(out.result["stored"], json!(true), "{}", out.result);
    assert_eq!(
        fantastic_kernel::test_support::as_agent(
            ai.clone(),
            key_reader(&ai, &k, "responses_backend", true).read_now(EP)
        )
        .await
        .unwrap_err()
        .0,
        "responses_backend: credential 'other' in 'creds' has no 'api_key' field"
    );
}

/// A key that is not a legal HTTP header value — a control character,
/// a non-ASCII one, whitespace at an edge — is refused by the reader, naming
/// the ref and never the value (the HTTP client quotes a refused header in its
/// error). The store keeps whatever it was given; a key with inner spaces rides.
#[tokio::test]
async fn a_key_that_is_not_a_legal_header_value_is_refused_by_its_ref() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    let read = key_reader(&AgentId::from("ai"), &k, "responses_backend", true);
    for bad in [
        format!("{KEY}\n"),
        format!("{KEY}\r\nX-Probe: y"),
        format!("{KEY} "),
        format!(" {KEY}"),
        format!("{KEY}\t"),
        format!("{}\u{0}{}", &KEY[..4], &KEY[4..]),
        format!("{}\u{7f}{}", &KEY[..4], &KEY[4..]),
        format!("{KEY}é"),
    ] {
        creds::set_key(&k, tmp.path(), "ai", "claude", "api.example.com", &bad).await;
        let e = fantastic_kernel::test_support::as_agent(AgentId::from("ai"), read.read_now(EP))
            .await
            .unwrap_err();
        assert_eq!(
            e.0,
            "responses_backend: credential 'claude' in 'creds': 'api_key' is not a legal \
             HTTP header value (a control or non-ASCII character, or whitespace at an edge) \
             — store it again without",
            "{bad:?}"
        );
        assert!(!e.0.contains(&KEY[4..]));
    }
    creds::set_key(&k, tmp.path(), "ai", "claude", "api.example.com", "sk a\tb").await;
    assert_eq!(
        fantastic_kernel::test_support::as_agent(AgentId::from("ai"), read.read_now(EP)).await,
        Ok(Some("sk a\tb".to_string()))
    );
}

const TOKEN: &str = "tok-made-up-4455";
const APP: &str = "app-made-up-77";

/// Store `fields` on ref `claude` (already declared, bound to `api.example.com`).
async fn store_fields(k: &Arc<Kernel>, fields: Value) {
    let out = fantastic_kernel::test_support::send_settled(
        k,
        vec![Item::new(
            AgentId::from(creds::STORE),
            json!({"type": "set", "ref": "claude", "fields": fields}),
        )],
    )
    .await
    .remove(0);
    assert_eq!(out.result["stored"], json!(true), "{}", out.result);
}

#[tokio::test]
async fn read_fields_returns_the_named_fields_of_one_ref_in_order() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    store_fields(&k, json!({"token": TOKEN, "app_id": APP})).await;
    let read = key_reader(&AgentId::from("ai"), &k, "github_backend", true);
    assert_eq!(
        fantastic_kernel::test_support::as_agent(
            AgentId::from("ai"),
            read.read_fields_now(EP, &["app_id", "token"])
        )
        .await,
        Ok(Some(vec![APP.to_string(), TOKEN.to_string()]))
    );
    assert_eq!(
        fantastic_kernel::test_support::as_agent(
            AgentId::from("ai"),
            read.read_fields_now(EP, &["token", "app_id"])
        )
        .await,
        Ok(Some(vec![TOKEN.to_string(), APP.to_string()]))
    );
}

#[tokio::test]
async fn read_fields_names_the_missing_field_never_a_value() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    store_fields(&k, json!({"token": TOKEN})).await;
    let read = key_reader(&AgentId::from("ai"), &k, "github_backend", true);
    let e = fantastic_kernel::test_support::as_agent(
        AgentId::from("ai"),
        read.read_fields_now(EP, &["token", "app_id"]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        e.0,
        "github_backend: credential 'claude' in 'creds' has no 'app_id' field"
    );
    assert!(!e.0.contains(TOKEN), "{e}");
}

#[tokio::test]
async fn read_fields_is_pinned_to_the_endpoint_host() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    store_fields(&k, json!({"token": TOKEN})).await;
    let read = key_reader(&AgentId::from("ai"), &k, "github_backend", true);
    let e = fantastic_kernel::test_support::as_agent(
        AgentId::from("ai"),
        read.read_fields_now("https://evil.example.net/v1", &["token"]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        e.0,
        "github_backend: credentials creds/claude: credential_store: ref 'claude' is bound to \
         host 'api.example.com', not 'evil.example.net' — refused, nothing read"
    );
    assert!(!e.0.contains(TOKEN), "{e}");
}

#[tokio::test]
async fn read_fields_without_credentials_is_none_when_optional() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = mk(&tmp).await;
    fantastic_kernel::test_support::register(
        &k,
        Agent::new(
            AgentId::from("bare"),
            None,
            Some(AgentId::from("kernel_state")),
            Map::new(),
            std::path::PathBuf::new(),
            false,
        ),
    );
    let read = key_reader(&AgentId::from("bare"), &k, "github_backend", false);
    assert_eq!(
        fantastic_kernel::test_support::as_agent(
            AgentId::from("bare"),
            read.read_fields_now(EP, &["token"])
        )
        .await,
        Ok(None)
    );
}
