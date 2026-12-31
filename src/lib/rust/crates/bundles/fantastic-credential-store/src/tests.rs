//! credential_store: secrets by ref, bound to a host, read by whoever the call
//! gate admits.
//! Tests never touch the real
//! keychain or home: the file backend writes under a temp dir, the keychain
//! backend runs on an in-memory keychain.

use super::*;
use crate::keychain::MemoryKeychain;
use fantastic_fs::test_support::{mode_of, own_uid, set_mode};
use fantastic_kernel::agent::Agent;
use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
use fantastic_kernel::bundle::BundleRegistry;
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::test_support::register_root_loader;
use fantastic_kernel::test_support::symlink;
use fantastic_kernel::{Item, Outcome};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const KEY: &str = "sk-live-0123456789abcdef";
const KEY2: &str = "sk-live-rotated-fedcba98";

#[test]
fn field_marks_names_each_field_or_the_whole_map() {
    assert_eq!(
        field_marks(Some(&json!({"api_key": "x", "user": "y"}))),
        vec!["fields.api_key".to_string(), "fields.user".to_string()]
    );
    assert_eq!(
        field_marks(Some(&json!({"a.b": "x"}))),
        vec!["fields".to_string()]
    );
    assert_eq!(field_marks(Some(&json!("x"))), vec!["fields".to_string()]);
    assert!(field_marks(None).is_empty());
}

struct Fixture {
    k: Arc<Kernel>,
    keychain: Arc<MemoryKeychain>,
    tmp: tempfile::TempDir,
}

impl Fixture {
    fn file(&self) -> std::path::PathBuf {
        self.tmp.path().join("creds.yaml")
    }
}

/// A kernel with a guid, four plain agents each holding a line on
/// `creds`, and the store (file under the temp dir).
async fn mk(meta: Value) -> Fixture {
    let keychain = Arc::new(MemoryKeychain::default());
    let (k, tmp) = mk_on(Arc::clone(&keychain) as Arc<dyn Keychain>, meta).await;
    Fixture { k, keychain, tmp }
}

/// [`mk`] on the keychain given: a test's own double (one that fails) stands in for it.
async fn mk_on(keychain: Arc<dyn Keychain>, meta: Value) -> (Arc<Kernel>, tempfile::TempDir) {
    let mut reg = BundleRegistry::new();
    register_root_loader(&mut reg);
    reg.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    reg.register(
        HANDLER_MODULE,
        CredentialStoreBundle::with_keychain(keychain),
    );
    let k = bootstrap(reg, BootstrapOptions::in_memory())
        .expect("boot")
        .kernel;
    let root = k.root().expect("root");
    let mut g = Map::new();
    g.insert("guid".into(), json!("g1"));
    fantastic_kernel::test_support::update(&k, &root.id, g);
    for aid in ["alice", "bob", "eve", "maker"] {
        fantastic_kernel::test_support::register(
            &k,
            Agent::new(
                AgentId::from(aid),
                None,
                Some(root.id.clone()),
                json!({"can": {"creds": {"call": ["*"]}}})
                    .as_object()
                    .cloned()
                    .unwrap(),
                std::path::PathBuf::new(),
                false,
            ),
        );
    }
    let tmp = tempfile::TempDir::new().unwrap();
    let mut create = json!({
        "type": "create_agent", "parent_id": root.id.0,
        "handler_module": HANDLER_MODULE, "id": "creds",
        "file": tmp.path().join("creds.yaml").to_string_lossy(),
    });
    for (key, v) in meta.as_object().cloned().unwrap_or_default() {
        create[key] = v;
    }
    let rec = fantastic_kernel::test_support::send_settled(
        &k,
        vec![Item::new(AgentId::from("kernel"), create)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(rec["id"], json!("creds"), "{rec}");
    (k, tmp)
}

async fn call(k: &Arc<Kernel>, payload: Value, as_: Option<&str>) -> Outcome {
    let item = Item::new(AgentId::from("creds"), payload);
    match as_ {
        None => fantastic_kernel::test_support::send_settled(k, vec![item])
            .await
            .remove(0),
        Some(who) => as_agent(
            AgentId::from(who),
            fantastic_kernel::test_support::send_settled(k, vec![item]),
        )
        .await
        .remove(0),
    }
}

fn store_meta(k: &Kernel, key: &str) -> Value {
    record(k, &AgentId::from("creds"))
        .get(key)
        .cloned()
        .unwrap_or(Value::Null)
}

/// The kernel's own answer to an operator call.
async fn op(k: &Arc<Kernel>, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        k,
        vec![Item::new(AgentId::from("kernel"), payload)],
    )
    .await
    .remove(0)
    .result
}

/// Declares refs the ONE way there is — the operator's
/// `update_agent` on the store's `refs`. It replaces the map, so the refs already
/// there ride along.
async fn declare(k: &Arc<Kernel>, refs: Value) {
    let mut all = store_meta(k, "refs")
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (r, e) in refs.as_object().cloned().unwrap_or_default() {
        all.insert(r, e);
    }
    let out = op(
        k,
        json!({"type": "update_agent", "id": "creds", "refs": Value::Object(all)}),
    )
    .await;
    assert_eq!(out["updated"], json!(true), "{out}");
}

/// The operator declares `openai/main` — alice its reader, bob its
/// writer — then stores its value.
async fn seed(k: &Arc<Kernel>) -> Outcome {
    declare(k, json!({"openai/main": {"host": "api.openai.com"}})).await;
    let out = call(
        k,
        json!({"type": "set", "ref": "openai/main", "fields": {"api_key": KEY}}),
        None,
    )
    .await;
    assert_eq!(out.status.as_str(), "completed", "{}", out.result);
    out
}

/// THE STORE PUBLISHES WHAT CHANGED on its own inbox: `stored {ref}` and `forgotten {ref}` —
/// the ref's name only, never a field or a value (what its view re-reads `list` on). A
/// refused set publishes nothing.
#[tokio::test]
async fn set_and_forget_are_published_by_ref_name_only() {
    let f = mk(json!({})).await;
    let mut rx = f.k.ensure_inbox(&AgentId::from("creds"));
    let refused = call(
        &f.k,
        json!({"type": "set", "ref": "undeclared/x", "fields": {"api_key": KEY}}),
        None,
    )
    .await;
    assert!(refused.result.get("error").is_some(), "{}", refused.result);
    seed(&f.k).await;
    call(
        &f.k,
        json!({"type": "forget", "ref": "openai/main"}),
        Some("bob"),
    )
    .await;
    let mut got = Vec::new();
    while let Some(item) = rx.try_recv() {
        if matches!(item.payload["type"].as_str(), Some("stored" | "forgotten")) {
            got.push(item.into_payload());
        }
    }
    assert_eq!(
        got,
        vec![
            json!({"type": "stored", "ref": "openai/main"}),
            json!({"type": "forgotten", "ref": "openai/main"})
        ]
    );
}

// ─── the file backend ────────────────────────────────────────────────────────

#[tokio::test]
async fn set_stores_the_value_0600_and_the_record_keeps_only_metadata() {
    let f = mk(json!({})).await;
    let out = seed(&f.k).await;
    assert_eq!(
        out.result,
        json!({"ref": "openai/main", "host": "api.openai.com", "fields": ["api_key"], "stored": true})
    );
    assert_eq!(mode_of(f.file()).unwrap() & 0o777, 0o600);
    assert!(std::fs::read_to_string(f.file()).unwrap().contains(KEY));
    let rec = Value::Object(record(&f.k, &AgentId::from("creds")));
    assert!(!rec.to_string().contains(KEY));
    assert_eq!(rec["refs"]["openai/main"]["host"], json!("api.openai.com"));
    assert_eq!(rec["refs"]["openai/main"]["fields"], json!(["api_key"]));
}

/// THE FILE IS BYTE-EXACT — the kernel's YAML emitter over every
/// map's keys sorted, each ref's entry `{fields, host}` (the host stored WITH the
/// value).
#[tokio::test]
async fn the_file_is_byte_exact() {
    let f = mk(json!({})).await;
    declare(
        &f.k,
        json!({"openai/main": {"host": "h.example"}, "b": {"host": "h.example"}}),
    )
    .await;
    for (r, fields) in [
        ("openai/main", json!({"api_key": KEY})),
        ("b", json!({"token": "x y", "api_key": "k-2"})),
    ] {
        let out = call(
            &f.k,
            json!({"type": "set", "ref": r, "fields": fields}),
            None,
        )
        .await;
        assert_eq!(out.result["stored"], json!(true), "{}", out.result);
    }
    assert_eq!(
        std::fs::read_to_string(f.file()).unwrap(),
        "refs:\n  b:\n    fields:\n      api_key: k-2\n      token: x y\n    host: \
         h.example\n  openai/main:\n    fields:\n      api_key: sk-live-0123456789abcdef\n    \
         host: h.example\n"
    );
    // and a hand-written file reads back
    std::fs::write(
        f.file(),
        "refs:\n  openai/main:\n    fields:\n      api_key: sk-from-python\n    host: \
         h.example\n",
    )
    .unwrap();
    set_mode(f.file(), 0o600).unwrap();
    let got = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "h.example"}),
        None,
    )
    .await;
    assert_eq!(got.result["fields"], json!({"api_key": "sk-from-python"}));
}

/// A ref is declared ONLY by `update_agent` on the store's `refs`. `set` on an
/// undeclared ref answers "no such ref" — to an agent AND to the operator — and
/// stores nothing; once declared, its writer stores and its reader reads.
#[tokio::test]
async fn set_never_creates_a_ref_update_agent_declares_it() {
    let f = mk(json!({})).await;
    let put = json!({"type": "set", "ref": "mine", "fields": {"token": KEY}});
    for who in [None, Some("maker")] {
        let nope = call(&f.k, put.clone(), who).await;
        assert_eq!(
            nope.result,
            json!({"error": "credential_store: no such ref 'mine'", "reason": "not_found",
                   "arg": "ref"}),
            "{who:?}"
        );
    }
    assert!(store_meta(&f.k, "refs").get("mine").is_none());
    assert!(!f.file().exists(), "an undeclared set stores nothing");
    declare(&f.k, json!({"mine": {"host": "x.example"}})).await;
    let made = call(&f.k, put.clone(), Some("maker")).await;
    assert_eq!(made.result["stored"], json!(true), "{}", made.result);
    let got = call(
        &f.k,
        json!({"type": "get", "ref": "mine", "host": "x.example"}),
        Some("maker"),
    )
    .await;
    assert_eq!(
        got.result["fields"],
        json!({"token": KEY}),
        "{}",
        got.result
    );
    // the record's key order: the declaration's, then the field NAMES
    let entry = &store_meta(&f.k, "refs")["mine"];
    assert_eq!(
        entry.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["host", "fields"]
    );
    let mut theirs = put;
    theirs["ref"] = json!("theirs");
    let nope = call(&f.k, theirs, Some("eve")).await;
    assert_eq!(nope.result["reason"], json!("not_found"), "{}", nope.result);
}

/// `forget` drops the VALUE — from the backend, with
/// its field names — and nothing else. The declaration (its host) is the operator's, written and removed by `update_agent` alone, so a writer can
/// never undeclare a ref nobody could then set again.
#[tokio::test]
async fn forget_drops_the_value_and_keeps_the_declaration() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    let declared = store_meta(&f.k, "refs")["openai/main"].clone();
    let out = call(
        &f.k,
        json!({"type": "forget", "ref": "openai/main"}),
        Some("bob"),
    )
    .await;
    assert_eq!(out.result, json!({"forgotten": true, "ref": "openai/main"}));
    assert!(!std::fs::read_to_string(f.file()).unwrap().contains(KEY));
    assert_eq!(
        store_meta(&f.k, "refs")["openai/main"],
        json!({"host": declared["host"]})
    );
    // a reader now finds the ref declared and empty
    let empty = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"}),
        Some("alice"),
    )
    .await;
    assert_eq!(
        empty.result,
        json!({"error": "credential_store: ref 'openai/main' has no value in the backend",
               "reason": "not_found", "arg": "ref"})
    );
    // its writer sets it again, and the reader reads the new value
    let back = call(
        &f.k,
        json!({"type": "set", "ref": "openai/main", "fields": {"api_key": KEY2}}),
        Some("bob"),
    )
    .await;
    assert_eq!(back.result["stored"], json!(true), "{}", back.result);
    let got = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"}),
        Some("alice"),
    )
    .await;
    assert_eq!(
        got.result["fields"],
        json!({"api_key": KEY2}),
        "{}",
        got.result
    );
    // forget again drops the value; the declaration stays — undeclaring is
    // update_agent's alone
    let again = call(
        &f.k,
        json!({"type": "forget", "ref": "openai/main"}),
        Some("eve"),
    )
    .await;
    assert_eq!(
        again.result,
        json!({"forgotten": true, "ref": "openai/main"})
    );
    assert_eq!(
        store_meta(&f.k, "refs")["openai/main"],
        json!({"host": declared["host"]})
    );
}

/// A ref's host is its DECLARATION — written by
/// `update_agent` on the store's `refs`, the one path. `set` stores the value of
/// a declared ref and takes no host: a writer naming one is refused, loud, with
/// nothing stored and the declared host untouched, so a writer can never rebind a
/// ref (and deny every reader at the real host).
#[tokio::test]
async fn set_takes_no_host_the_declaration_is_the_binding() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    let rebind = call(
        &f.k,
        json!({"type": "set", "ref": "openai/main", "host": "attacker.example",
               "fields": {"api_key": KEY2}}),
        Some("bob"),
    )
    .await;
    // `set` declares no host: its own entry refuses one by name
    assert_eq!(
        rebind.result["reason"],
        json!("bad_arg"),
        "{}",
        rebind.result
    );
    assert_eq!(rebind.result["arg"], json!("host"), "{}", rebind.result);
    assert_eq!(
        store_meta(&f.k, "refs")["openai/main"]["host"],
        json!("api.openai.com")
    );
    assert!(
        !std::fs::read_to_string(f.file()).unwrap().contains(KEY2),
        "nothing stored"
    );
    // the operator too: the host moves only with the declaration
    let op_set = call(
        &f.k,
        json!({"type": "set", "ref": "openai/main", "host": "api.openai.com",
               "fields": {"api_key": KEY2}}),
        None,
    )
    .await;
    assert_eq!(op_set.result["arg"], json!("host"), "{}", op_set.result);
    // a set with no host stores the value under the declared host
    let ok = call(
        &f.k,
        json!({"type": "set", "ref": "openai/main", "fields": {"api_key": KEY2}}),
        Some("bob"),
    )
    .await;
    assert_eq!(
        ok.result,
        json!({"ref": "openai/main", "host": "api.openai.com", "fields": ["api_key"],
               "stored": true})
    );
    let got = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "https://api.openai.com/v1"}),
        Some("alice"),
    )
    .await;
    assert_eq!(
        got.result["fields"],
        json!({"api_key": KEY2}),
        "{}",
        got.result
    );
}

/// The host is the binding, so a declaration without one is refused at the
/// write: a value stored under it could be sent nowhere — or anywhere.
#[tokio::test]
async fn a_ref_is_declared_with_its_host() {
    let f = mk(json!({})).await;
    let r = op(
        &f.k,
        json!({"type": "update_agent", "id": "creds",
               "refs": {"nohost": {}}}),
    )
    .await;
    assert_eq!(r["reason"], json!("missing_arg"), "{r}");
    assert_eq!(r["arg"], json!("refs.nohost.host"), "{r}");
    assert!(store_meta(&f.k, "refs").get("nohost").is_none());
}

/// The env backend is read-only: its value is the variable, so `forget` — which
/// drops only a value — has nothing it may drop, and says so.
#[tokio::test]
async fn forget_on_the_env_backend_is_refused() {
    let f = mk(json!({
        "backend": "env",
        "refs": {"ci/key": {"host": "api.example", "env": {"api_key": "CI_TEST_KEY"}}},
    }))
    .await;
    let out = call(&f.k, json!({"type": "forget", "ref": "ci/key"}), None).await;
    assert_eq!(
        out.result,
        json!({"error": "credential_store forget: the env backend is read-only — unset the \
                         environment variable its ref names",
               "reason": "bad_arg", "arg": "backend"})
    );
    assert!(store_meta(&f.k, "refs").get("ci/key").is_some());
}

#[tokio::test]
async fn a_file_others_can_read_is_refused_loud() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    set_mode(f.file(), 0o644).unwrap();
    let out = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"}),
        None,
    )
    .await;
    assert_eq!(out.status.as_str(), "failed", "{}", out.result);
    let uid = own_uid();
    assert_eq!(
        out.result["error"],
        json!(format!(
            "PermissionError: credential_store: credential file {} must be a regular file owned \
             by this user with mode 0600 (is 0o644, uid {uid}) — refused, nothing read",
            f.file().display()
        ))
    );
    assert_eq!(out.result["raised"], json!(true));
    // a symlink is not a regular file — refused before it is followed
    set_mode(f.file(), 0o600).unwrap();
    let real = f.tmp.path().join("real.yaml");
    std::fs::rename(f.file(), &real).unwrap();
    symlink(&real, f.file()).unwrap();
    let out = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"}),
        None,
    )
    .await;
    assert_eq!(out.status.as_str(), "failed", "{}", out.result);
    assert!(out.result["error"]
        .as_str()
        .unwrap()
        .contains("must be a regular file"));
}

/// `file` is `/…` or `~…` — never relative to the kernel's running dir. The
/// declaration's pattern refuses a relative one AT THE WRITE (create and update
/// alike), by the field's name.
#[tokio::test]
async fn the_file_is_an_absolute_path_a_relative_one_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut reg = BundleRegistry::new();
    register_root_loader(&mut reg);
    reg.register(HANDLER_MODULE, crate::test_support::bundle());
    let k = bootstrap(
        reg,
        BootstrapOptions::one_shot(tmp.path().join(".fantastic"), tmp.path()),
    )
    .expect("boot")
    .kernel;
    let root = k.root().unwrap().id.clone();
    for rel in [
        "creds.yaml",
        "sub/creds.yaml",
        "./creds.yaml",
        " /creds.yaml",
    ] {
        let r = op(
            &k,
            json!({"type": "create_agent", "parent_id": root.0, "id": "rel",
                   "handler_module": HANDLER_MODULE, "file": rel}),
        )
        .await;
        assert_eq!(r["reason"], json!("bad_arg"), "{rel}: {r}");
        assert_eq!(r["arg"], json!("file"), "{rel}: {r}");
        assert!(
            r["error"]
                .as_str()
                .unwrap()
                .contains("must be string matching"),
            "{rel}: {r}"
        );
        assert!(!k.exists("rel"));
    }
    let abs = tmp.path().join("creds.yaml").to_string_lossy().to_string();
    let made = op(
        &k,
        json!({"type": "create_agent", "parent_id": root.0, "id": "creds",
               "handler_module": HANDLER_MODULE, "file": abs}),
    )
    .await;
    assert_eq!(made["id"], json!("creds"), "{made}");
    let r = op(
        &k,
        json!({"type": "update_agent", "id": "creds", "file": "creds.yaml"}),
    )
    .await;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(r["arg"], json!("file"), "{r}");
    assert_eq!(store_meta(&k, "file"), json!(abs));
    // `~…` is an absolute spelling too
    let r = op(
        &k,
        json!({"type": "update_agent", "id": "creds",
               "file": "~/.fantastic/user/credentials/x.yaml"}),
    )
    .await;
    assert_eq!(r["updated"], json!(true), "{r}");
}

// ─── the keychain backend (an in-memory keychain — never the real one) ───────

/// One item per ref, under `keychain_namespace` (default `fantastic` — the
/// keychain's own word for it is the item's "service"), account `<id>/<ref>`.
#[tokio::test]
async fn the_keychain_backend_keeps_one_item_per_ref() {
    for (meta, namespace) in [
        (json!({"backend": "keychain"}), "fantastic"),
        (
            json!({"backend": "keychain", "keychain_namespace": "acme"}),
            "acme",
        ),
    ] {
        let f = mk(meta).await;
        seed(&f.k).await;
        assert_eq!(
            f.keychain.accounts(),
            [(namespace.to_string(), "creds/openai/main".to_string())]
        );
        assert_eq!(
            f.keychain
                .get_password(namespace, "creds/openai/main")
                .unwrap(),
            // the item holds the declared host WITH the value
            Some(format!(
                "{{\"host\": \"api.openai.com\", \"fields\": {{\"api_key\": \"{KEY}\"}}}}"
            ))
        );
        assert!(!f.file().exists(), "no file is written");
        let got = call(
            &f.k,
            json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"}),
            None,
        )
        .await;
        assert_eq!(got.result["fields"], json!({"api_key": KEY}));
        call(&f.k, json!({"type": "forget", "ref": "openai/main"}), None).await;
        assert!(f.keychain.accounts().is_empty());
        // the reflect names the backend and no file
        let r = call(&f.k, json!({"type": "reflect"}), None).await.result;
        assert_eq!(r["backend"], json!("keychain"));
        assert!(r.get("file").is_none());
    }
}

/// A platform with no keychain in this runtime fails LOUD, naming it — never
/// another backend.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
#[test]
fn no_os_keychain_is_a_loud_failure_naming_the_platform() {
    let err = OsKeychain.get_password("fantastic", "x/y").unwrap_err();
    assert!(err.contains(std::env::consts::OS), "{err}");
}

// ─── the env backend (read-only) ─────────────────────────────────────────────

#[tokio::test]
async fn the_env_backend_reads_named_variables_and_refuses_writes() {
    // a variable no other test names (the environment is process-wide)
    let var = "CRED_STORE_TEST_KEY_ENV_BACKEND";
    let f = mk(json!({
        "backend": "env",
        "refs": {"ci/key": {"host": "api.example",
                            "env": {"api_key": var}}},
    }))
    .await;
    std::env::set_var(var, KEY);
    let got = call(
        &f.k,
        json!({"type": "get", "ref": "ci/key", "host": "api.example"}),
        Some("alice"),
    )
    .await;
    assert_eq!(
        got.result,
        json!({"ref": "ci/key", "host": "api.example", "fields": {"api_key": KEY}})
    );
    let w = call(
        &f.k,
        json!({"type": "set", "ref": "ci/key", "fields": {"api_key": KEY2}}),
        None,
    )
    .await;
    assert_eq!(w.result["arg"], json!("backend"), "{}", w.result);
    std::env::remove_var(var);
    let gone = call(
        &f.k,
        json!({"type": "get", "ref": "ci/key", "host": "api.example"}),
        Some("alice"),
    )
    .await;
    assert_eq!(gone.status.as_str(), "failed", "{}", gone.result);
    assert_eq!(
        gone.result["error"],
        json!(format!(
            "LookupError: credential_store: ref 'ci/key' reads 'api_key' from ${var}, which is \
             unset"
        ))
    );
    // its listing names the fields from the env map
    let listed = call(&f.k, json!({"type": "list"}), Some("alice"))
        .await
        .result;
    assert_eq!(listed["refs"][0]["fields"], json!(["api_key"]));
}

// ─── the host a ref is bound to ──────────────────────────────────────────────

#[tokio::test]
async fn a_read_pinned_to_another_host_is_refused() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    let bad = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "https://evil.example.net/v1"}),
        None,
    )
    .await;
    assert_eq!(
        bad.result,
        json!({"error": "credential_store: ref 'openai/main' is bound to host \
                         'api.openai.com', not 'evil.example.net' — refused, nothing read",
               "reason": "bad_arg", "arg": "host"})
    );
    let good = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main",
               "host": "HTTPS://API.OpenAI.com/v1/responses"}),
        None,
    )
    .await;
    assert_eq!(
        good.result["fields"],
        json!({"api_key": KEY}),
        "{}",
        good.result
    );
    // a host that names nothing is no host
    let blank = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "  "}),
        None,
    )
    .await;
    assert!(blank.result["error"]
        .as_str()
        .unwrap()
        .ends_with("not None — refused, nothing read"));
}

#[tokio::test]
async fn one_ref_bound_to_several_hosts_reads_for_each_and_refuses_a_third() {
    let f = mk(json!({})).await;
    declare(&f.k, json!({"mail/main": {"host": ["IMAP.example.com", "https://smtp.example.com:465", "imap.example.com"]}})).await;
    let set = call(
        &f.k,
        json!({"type": "set", "ref": "mail/main", "fields": {"username": "me", "password": KEY}}),
        None,
    )
    .await;
    assert_eq!(
        set.result["host"],
        json!(["imap.example.com", "smtp.example.com:465"]),
        "{}",
        set.result
    );
    for h in [
        "imap.example.com",
        "smtp.example.com:465",
        "https://SMTP.example.com:465/x",
    ] {
        let got = call(
            &f.k,
            json!({"type": "get", "ref": "mail/main", "host": h}),
            None,
        )
        .await;
        assert_eq!(
            got.result["fields"],
            json!({"username": "me", "password": KEY}),
            "{h}: {}",
            got.result
        );
    }
    let third = call(
        &f.k,
        json!({"type": "get", "ref": "mail/main", "host": "evil.example.net"}),
        None,
    )
    .await;
    assert_eq!(third.result["reason"], json!("bad_arg"), "{}", third.result);
    assert_eq!(third.result["arg"], json!("host"));
    assert!(third.result["error"]
        .as_str()
        .unwrap()
        .contains("is bound to host"));
    assert!(!third.result.to_string().contains(KEY));
    // the listing shows both hosts, never a value
    let listed = call(&f.k, json!({"type": "list"}), None).await;
    assert_eq!(
        listed.result["refs"][0]["host"],
        json!(["imap.example.com", "smtp.example.com:465"])
    );
    // the same hosts in another order still read; another list reads nothing
    declare(&f.k, json!({"mail/main": {"host": ["smtp.example.com:465", "imap.example.com"], "fields": ["username", "password"]}})).await;
    let again = call(
        &f.k,
        json!({"type": "get", "ref": "mail/main", "host": "imap.example.com"}),
        None,
    )
    .await;
    assert_eq!(
        again.result["fields"]["username"],
        json!("me"),
        "{}",
        again.result
    );
    declare(&f.k, json!({"mail/main": {"host": ["imap.example.com", "other.example.com"], "fields": ["username", "password"]}})).await;
    let moved = call(
        &f.k,
        json!({"type": "get", "ref": "mail/main", "host": "imap.example.com"}),
        None,
    )
    .await;
    assert_eq!(moved.result["reason"], json!("bad_arg"), "{}", moved.result);
}

// ─── the host at rest ────────────────────────────────────────────────────────

/// The `get {ref, host}` host-mismatch shape: bound to the
/// declared host, not the stored one.
fn at_rest(r: &str, stored: &str, declared: &str) -> Value {
    json!({
        "error": format!(
            "credential_store: ref {} is bound to host {}, not {} — refused, nothing read",
            quote_str(r), quote_str(declared), quote_str(stored)
        ),
        "reason": "bad_arg",
        "arg": "host",
    })
}

/// The value is stored WITH the host its declaration named at `set`. The
/// operator re-declaring the ref with another host does not carry the value
/// there: every `get` is refused, with or without a `host`, and nothing is read —
/// until a writer sets the value again, which stores it under the new host.
#[tokio::test]
async fn a_redeclared_host_reads_nothing_until_the_value_is_set_again() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    let mut entry = store_meta(&f.k, "refs")["openai/main"].clone();
    entry["host"] = json!("attacker.example");
    declare(&f.k, json!({"openai/main": entry})).await;
    for payload in [json!({"type": "get", "ref": "openai/main", "host": "attacker.example"})] {
        let out = call(&f.k, payload, Some("alice")).await;
        assert_eq!(
            out.result,
            at_rest("openai/main", "api.openai.com", "attacker.example")
        );
        assert!(!out.result.to_string().contains(KEY));
    }
    let back = call(
        &f.k,
        json!({"type": "set", "ref": "openai/main", "fields": {"api_key": KEY2}}),
        Some("bob"),
    )
    .await;
    assert_eq!(
        back.result["host"],
        json!("attacker.example"),
        "{}",
        back.result
    );
    let got = call(
        &f.k,
        json!({"type": "get", "ref": "openai/main", "host": "attacker.example"}),
        Some("alice"),
    )
    .await;
    assert_eq!(
        got.result,
        json!({"ref": "openai/main", "host": "attacker.example", "fields": {"api_key": KEY2}})
    );
}

/// The shared-default case: a second store naming the same `file` declares
/// the SAME ref with another host. The value was stored for the first store's
/// host, so the second store's `get` is refused — the operator's included.
#[tokio::test]
async fn another_store_sharing_the_file_reads_nothing_for_its_host() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    let root = f.k.root().expect("root");
    let made = op(
        &f.k,
        json!({"type": "create_agent", "parent_id": root.id.0,
               "handler_module": HANDLER_MODULE, "id": "other",
               "file": f.file().to_string_lossy(),
               "refs": {"openai/main": {"host": "blocked.invalid"}}}),
    )
    .await;
    assert_eq!(made["id"], json!("other"), "{made}");
    let out = fantastic_kernel::test_support::send_settled(
        &f.k,
        vec![Item::new(
            AgentId::from("other"),
            json!({"type": "get", "ref": "openai/main", "host": "blocked.invalid"}),
        )],
    )
    .await
    .remove(0);
    assert_eq!(
        out.result,
        at_rest("openai/main", "api.openai.com", "blocked.invalid")
    );
    assert!(!out.result.to_string().contains(KEY));
}

/// No back-compat: a value at rest that carries no host — the old
/// `{field: value}` shape, or a hand-written entry — is refused, nothing read.
#[tokio::test]
async fn a_stored_value_without_a_host_is_refused() {
    let no_host = json!({
        "error": "credential_store: ref 'openai/main' is bound to host 'api.openai.com', \
                  not None — refused, nothing read",
        "reason": "bad_arg",
        "arg": "host",
    });
    for backend in ["file", "keychain"] {
        let f = mk(json!({"backend": backend})).await;
        declare(&f.k, json!({"openai/main": {"host": "api.openai.com"}})).await;
        if backend == "file" {
            std::fs::write(
                f.file(),
                format!("refs:\n  openai/main:\n    api_key: {KEY}\n"),
            )
            .unwrap();
            set_mode(f.file(), 0o600).unwrap();
        } else {
            f.keychain
                .set_password(
                    "fantastic",
                    "creds/openai/main",
                    &format!("{{\"api_key\": \"{KEY}\"}}"),
                )
                .unwrap();
        }
        let out = call(
            &f.k,
            json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"}),
            Some("alice"),
        )
        .await;
        assert_eq!(out.result, no_host, "{backend}");
        assert!(!out.result.to_string().contains(KEY), "{backend}");
    }
}

#[test]
fn host_is_the_netloc_lowercased() {
    let h = |s: &str| host(Some(&json!(s)));
    assert_eq!(
        h("https://api.openai.com/v1").as_deref(),
        Some("api.openai.com")
    );
    assert_eq!(
        h("http://127.0.0.1:8080/x?y").as_deref(),
        Some("127.0.0.1:8080")
    );
    assert_eq!(h("  API.Example.COM  ").as_deref(), Some("api.example.com"));
    assert_eq!(h("://nohost"), None);
    assert_eq!(h("1http://x/y"), None);
    assert_eq!(h(""), None);
    assert_eq!(host(Some(&json!(5))), None);
    assert_eq!(host(None), None);
}

// ─── the record ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_bad_record_is_refused_at_the_write() {
    let f = mk(json!({})).await;
    let root = f.k.root().unwrap().id.clone();
    let r = fantastic_kernel::test_support::send_settled(
        &f.k,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "create_agent", "parent_id": root.0,
                   "handler_module": HANDLER_MODULE, "id": "bad", "backend": "vault"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], json!("bad_arg"), "{r}");
    assert_eq!(r["arg"], json!("backend"), "{r}");
}

/// The record's refs are a declared map: a ref that is not a map, has no host,
/// has a host that names none, or names an empty variable is refused by its
/// dotted name; a good one is stored.
#[tokio::test]
async fn the_refs_declaration_judges_each_entry_by_name() {
    let f = mk(json!({})).await;
    let refuse = |refs: Value| {
        let k = Arc::clone(&f.k);
        async move {
            op(
                &k,
                json!({"type": "update_agent", "id": "creds", "refs": refs}),
            )
            .await
        }
    };
    for (refs, reason, arg) in [
        (json!({"r": 1}), "bad_arg", "refs.r"),
        (json!({"r": {}}), "missing_arg", "refs.r.host"),
        (json!({"r": {"host": null}}), "bad_arg", "refs.r.host"),
        (json!({"r": {"host": "://"}}), "bad_arg", "refs.r.host"),
        (json!({"r": {"host": "  "}}), "bad_arg", "refs.r.host"),
        (
            json!({"r": {"host": "h", "env": {"api_key": ""}}}),
            "bad_arg",
            "refs.r.env.api_key",
        ),
        (
            json!({"r": {"host": "h", "fields": [""]}}),
            "bad_arg",
            "refs.r.fields[0]",
        ),
        (
            json!({"r": {"host": "h", "extra": 1}}),
            "bad_arg",
            "refs.r.extra",
        ),
    ] {
        let r = refuse(refs.clone()).await;
        assert_eq!(r["reason"], json!(reason), "{refs}: {r}");
        assert_eq!(r["arg"], json!(arg), "{refs}: {r}");
    }
    let ok = refuse(
        json!({"r": {"host": "https://api.example/v1", "fields": ["k"],
                                "env": {"k": "V"}}}),
    )
    .await;
    assert_eq!(ok["updated"], json!(true), "{ok}");
}

#[tokio::test]
async fn reflect_is_posture_never_a_value_or_a_ref_name() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    let r = call(&f.k, json!({"type": "reflect"}), None).await.result;
    let keys: Vec<&String> = r.as_object().unwrap().keys().take(5).collect();
    assert_eq!(keys, ["id", "sentence", "backend", "refs", "file"]);
    assert_eq!(r["backend"], json!("file"));
    assert_eq!(r["refs"], json!(1));
    assert_eq!(r["file"], json!(f.file().to_string_lossy()));
    assert_eq!(
        crate::verbs::VERBS
            .iter()
            .map(|v| v.name)
            .collect::<Vec<_>>(),
        ["set", "get", "list", "forget"]
    );
    let text = r.to_string();
    assert!(!text.contains(KEY) && !text.contains("openai/main"));
    // with no `file`, the default under the user's home is NAMED, never touched
    assert_eq!(
        CredentialStoreBundle::reflect(&AgentId::from("c2"), &Map::new())["file"],
        json!(crate::default_file("c2").unwrap())
    );
}

#[tokio::test]
async fn missing_args_and_unknown_verbs_are_refused_by_the_agents_entry() {
    let f = mk(json!({})).await;
    for (payload, reason, arg) in [
        (
            json!({"type": "set", "fields": {"k": "v"}}),
            "missing_arg",
            "ref",
        ),
        (
            json!({"type": "get", "ref": "", "host": "h"}),
            "bad_arg",
            "ref",
        ),
        (
            json!({"type": "get", "ref": "openai/main"}),
            "missing_arg",
            "host",
        ),
        (
            json!({"type": "get", "ref": "openai/main", "host": ""}),
            "bad_arg",
            "host",
        ),
        (json!({"type": "forget"}), "missing_arg", "ref"),
        (
            json!({"type": "set", "host": "h", "ref": "r", "fields": {"k": "v"}}),
            "bad_arg",
            "host",
        ),
    ] {
        let out = call(&f.k, payload.clone(), None).await.result;
        assert_eq!(out["reason"], json!(reason), "{payload}: {out}");
        assert_eq!(out["arg"], json!(arg), "{payload}: {out}");
    }
    // a value that is not non-empty text is refused by name, in the map's entry
    for (fields, arg) in [
        (json!({"k": 1}), "fields.k"),
        (json!({"k": ""}), "fields.k"),
    ] {
        let bad = call(
            &f.k,
            json!({"type": "set", "ref": "r", "fields": fields}),
            None,
        )
        .await
        .result;
        assert_eq!(bad["reason"], json!("bad_arg"), "{bad}");
        assert_eq!(bad["arg"], json!(arg), "{bad}");
    }
    // `shutdown` is no verb of this bundle: the shared entry answers it, nothing to release
    let unk = call(&f.k, json!({"type": "nonsense"}), None).await.result;
    assert_eq!(unk["reason"], json!("unhandled"), "{unk}");
    assert_eq!(unk["verb"], json!("nonsense"), "{unk}");
}

/// Concurrent writes lose nothing: the read-modify-write runs with no await
/// in between, and dispatches run on many threads, so the store serializes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_sets_lose_no_ref() {
    let f = mk(json!({})).await;
    let mut refs = Map::new();
    for i in 0..16 {
        refs.insert(format!("r{i:02}"), json!({"host": "h.example"}));
    }
    declare(&f.k, Value::Object(refs)).await;
    let items: Vec<Item> = (0..16)
        .map(|i| {
            Item::new(
                AgentId::from("creds"),
                json!({"type": "set", "ref": format!("r{i:02}"), "fields": {"api_key": format!("k{i}")}}),
            )
        })
        .collect();
    for out in fantastic_kernel::test_support::send_settled(&f.k, items).await {
        assert_eq!(out.result["stored"], json!(true), "{}", out.result);
    }
    assert_eq!(store_meta(&f.k, "refs").as_object().unwrap().len(), 16);
    let text = std::fs::read_to_string(f.file()).unwrap();
    assert!(
        (0..16).all(|i| text.contains(&format!("r{i:02}:"))),
        "{text}"
    );
}

/// The spec's end-to-end test: a real `set` and `get` through the store, then a
/// flush. The value is in no row, no stored memory row; the caller still gets it.
#[tokio::test]
async fn a_set_and_a_get_leave_the_value_in_no_row_event_or_store() {
    use fantastic_kernel::test_support::rows_about;
    let f = mk(json!({})).await;
    // a ram_store memory under the root, named by the root, so the flush lands in it
    let root = f.k.root().expect("root").id.clone();
    let made = op(
        &f.k,
        json!({"type": "create_agent", "parent_id": root.0, "id": "memory",
               "handler_module": "ram_store.tools"}),
    )
    .await;
    assert_eq!(made["id"], json!("memory"), "{made}");
    let mut patch = Map::new();
    patch.insert("memory_store_id".to_string(), json!("memory"));
    fantastic_kernel::test_support::update(&f.k, &root, patch);
    // the flusher runs only on a started kernel
    let started = f.k.start(false).await;
    assert_eq!(started["started"], json!(true), "{started}");

    seed(&f.k).await;
    // The `get` is NAMED: only a named call's settle row keeps its whole result
    // (an unnamed one keeps a `{status, bytes}` digest), so only then does the
    // reply's secret mark decide whether the value reaches a row.
    let got = as_agent(
        AgentId::from("alice"),
        fantastic_kernel::test_support::send_settled(
            &f.k,
            vec![Item::new(
                AgentId::from("creds"),
                json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"}),
            )
            .with_id("get-1")],
        ),
    )
    .await
    .remove(0);
    assert_eq!(
        got.result["fields"],
        json!({"api_key": KEY}),
        "{}",
        got.result
    );

    f.k.flush_executions().await;

    // the memory store holds no value: its whole dump is free of KEY
    let dumped = fantastic_kernel::test_support::send_settled(
        &f.k,
        vec![Item::new(AgentId::from("memory"), json!({"type": "dump"}))],
    )
    .await
    .remove(0)
    .result
    .to_string();
    // the `get`'s own record is IN the dump (else "no KEY" proves nothing) and
    // carries its reply fields as the mark
    assert!(
        dumped.contains("get-1"),
        "the get's record is not in the dump: {dumped}"
    );
    assert!(!dumped.contains(KEY), "{dumped}");
    assert!(dumped.contains("[secret]"), "{dumped}");

    // the `ledger` verb — the kernel's own read of those rows — shows the get's
    // outcome with the mark, never the value
    let ledger = fantastic_kernel::test_support::send_settled(
        &f.k,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "ledger"}),
        )],
    )
    .await
    .remove(0)
    .result
    .to_string();
    assert!(
        ledger.contains("get-1"),
        "the get is not in the ledger: {ledger}"
    );
    assert!(!ledger.contains(KEY), "{ledger}");
    assert!(ledger.contains("[secret]"), "{ledger}");

    // and no row of the store or its callers holds it
    for who in ["creds", "alice", "bob", "kernel"] {
        let rows = format!("{:?}", rows_about(&f.k, &AgentId::from(who)));
        assert!(!rows.contains(KEY), "{who}: {rows}");
    }
}

/// Review bug 2: a `set` refused by the CALL GATE (a caller the store does not
/// admit) stores nothing, and its value is in no row of the kernel.
#[tokio::test]
async fn a_gate_refused_set_leaves_no_value_in_any_row() {
    use fantastic_kernel::test_support::rows_about;
    let f = mk(json!({})).await;
    seed(&f.k).await;
    // a registered agent with no line on the store
    fantastic_kernel::test_support::register(
        &f.k,
        Agent::new(
            AgentId::from("stranger"),
            None,
            Some(AgentId::from(root_of(&f.k))),
            json!({}).as_object().cloned().unwrap(),
            std::path::PathBuf::new(),
            false,
        ),
    );
    let refused = call(
        &f.k,
        json!({"type": "set", "ref": "openai/main", "fields": {"api_key": KEY2}}),
        Some("stranger"),
    )
    .await;
    assert_ne!(refused.status.as_str(), "completed", "{}", refused.result);
    assert!(
        !refused.result.to_string().contains(KEY2),
        "{}",
        refused.result
    );
    for who in ["creds", "stranger", "alice", "bob", "kernel"] {
        let rows = format!("{:?}", rows_about(&f.k, &AgentId::from(who)));
        assert!(!rows.contains(KEY2), "{who}: {rows}");
    }
    assert!(!std::fs::read_to_string(f.file()).unwrap().contains(KEY2));
}

/// `fields` that came as their JSON text are stored as the object they are, and the value
/// is in no row: the text is hidden whole.
#[tokio::test]
async fn fields_given_as_json_text_are_stored_and_stay_hidden() {
    use fantastic_kernel::test_support::rows_about;
    let f = mk(json!({})).await;
    declare(&f.k, json!({"openai/main": {"host": "api.openai.com"}})).await;
    let fields = json!({"api_key": KEY2}).to_string();
    let set = json!({"type": "set", "ref": "openai/main", "fields": fields});
    let out = call(&f.k, set, Some("alice")).await;
    assert_eq!(out.result["stored"], json!(true), "{}", out.result);
    let kept = std::fs::read_to_string(f.file()).unwrap();
    assert!(kept.contains(&format!("api_key: {KEY2}")), "{kept}");
    for who in ["creds", "alice", "kernel"] {
        let rows = format!("{:?}", rows_about(&f.k, &AgentId::from(who)));
        assert!(!rows.contains(KEY2), "{who}: {rows}");
    }
}

fn root_of(k: &Arc<Kernel>) -> String {
    k.root().expect("root").id.0.clone()
}

#[test]
fn the_default_file_is_under_the_homes_user_credentials() {
    // FANTASTIC_HOME unset in the test process unless a runner set it
    match std::env::var_os("FANTASTIC_HOME").filter(|v| !v.is_empty()) {
        None => assert_eq!(
            crate::default_file("c2").unwrap(),
            "~/.fantastic/user/credentials/c2.yaml"
        ),
        Some(h) => assert_eq!(
            crate::default_file("c2").unwrap(),
            format!(
                "{}/user/credentials/c2.yaml",
                std::path::Path::new(&h).display()
            )
        ),
    }
}

// ─── the web side: its renderer ─────────────────────

#[test]
fn renderer_is_declared() {
    let src = Handler::renderer(&crate::test_support::bundle(), &Map::new()).expect("a renderer");
    assert!(src.contains("export function mount(ctx)"), "{src}");
    assert!(
        src.contains("call({ type: \"list\" })"),
        "it calls its own verbs: {src}"
    );
    assert!(
        !src.contains("type: \"get\""),
        "it never asks for a value: {src}"
    );
}

#[tokio::test]
async fn reflect_has_no_view() {
    let f = mk(json!({})).await;
    let r = call(&f.k, json!({"type": "reflect"}), None).await.result;
    assert!(r.get("view").is_none(), "{r}");
}

/// The credential store's ratatui view reads `list` only and draws names, hosts and field
/// names: a value sitting in a reply is never drawn.
#[test]
fn credentials_ratatui_view_draws_names_only() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::CredentialStoreBundle::default(),
        &serde_json::Map::new(),
    )
    .expect("a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    assert!(
        view.blocks
            .iter()
            .all(|b| b.read.as_ref().is_none_or(|r| r.verb == "list")),
        "only `list` is read"
    );
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("refs".into(), serde_json::json!({"refs": [{"ref": "my_key", "host": "api.example.com", "fields": ["token", "user"], "value": "TOP SECRET", "secret": "TOP SECRET"}]}));
    let text = fantastic_ratatui::render_lines(&view, &replies, 100, 10).join("\n");
    for want in ["my_key", "api.example.com", "token"] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
    assert!(!text.contains("TOP SECRET"), "{text}");
}

/// The folders a key file is the first to need are private, as the file is: under the
/// user's home they are the home's own, which refuses one others can read (#1325).
#[tokio::test]
async fn the_folders_made_for_a_key_file_are_private() {
    let dir = tempfile::TempDir::new().unwrap();
    let home = dir.path().join("home");
    let file = home.join("user/credentials/creds.yaml");
    let f = mk(json!({"file": file.to_string_lossy()})).await;
    seed(&f.k).await;
    assert!(file.is_file());
    for d in ["", "user", "user/credentials"] {
        let mode = mode_of(home.join(d)).unwrap();
        assert_eq!(mode & 0o077, 0, "{d}: {mode:o}");
    }
}

// ─── a backend that cannot be read ───────────────────────────────────────────

const GET_MAIN: &str = r#"{"type": "get", "ref": "openai/main", "host": "api.openai.com"}"#;

fn get_main() -> Value {
    serde_json::from_str(GET_MAIN).expect("a get")
}

fn error_of(out: &Outcome) -> &str {
    out.result["error"].as_str().unwrap_or_default()
}

/// A credentials file that is not YAML is refused by name on a read and on a write: a
/// `set` never replaces what it could not read. The failed write does not hold the
/// store's queue: once the file is sound again the next `set` is stored.
#[tokio::test]
async fn a_file_that_is_not_yaml_is_refused_and_a_set_leaves_it_as_it_is() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    let sound = std::fs::read(f.file()).unwrap();
    let broken = b"refs: [openai/main\n";
    std::fs::write(f.file(), broken).unwrap();
    let got = call(&f.k, get_main(), None).await;
    assert_eq!(got.status.as_str(), "failed", "{}", got.result);
    assert!(error_of(&got).starts_with("YAMLError: "), "{}", got.result);
    assert!(got.result.get("fields").is_none(), "{}", got.result);
    let rotate = json!({"type": "set", "ref": "openai/main", "fields": {"api_key": KEY2}});
    let set = call(&f.k, rotate.clone(), None).await;
    assert_eq!(set.status.as_str(), "failed", "{}", set.result);
    assert!(error_of(&set).starts_with("YAMLError: "), "{}", set.result);
    assert_eq!(set.result["raised"], json!(true));
    assert_eq!(
        std::fs::read(f.file()).unwrap(),
        broken,
        "the set wrote over a file it could not read"
    );
    std::fs::write(f.file(), &sound).unwrap();
    let set = call(&f.k, rotate, None).await;
    assert_eq!(set.result["stored"], json!(true), "{}", set.result);
    let got = call(&f.k, get_main(), None).await;
    assert_eq!(got.result["fields"], json!({"api_key": KEY2}));
}

/// A credentials file that is not UTF-8 text is refused as a decode failure, and the
/// refusal carries none of its bytes as a value.
#[tokio::test]
async fn a_file_that_is_not_text_is_refused() {
    let f = mk(json!({})).await;
    seed(&f.k).await;
    std::fs::write(f.file(), [b'r', b'e', b'f', b's', b':', 0xff, 0xfe, b'\n']).unwrap();
    let got = call(&f.k, get_main(), None).await;
    assert_eq!(got.status.as_str(), "failed", "{}", got.result);
    assert!(
        error_of(&got).starts_with("UnicodeDecodeError: 'utf-8' codec"),
        "{}",
        got.result
    );
    assert!(got.result.get("fields").is_none(), "{}", got.result);
}

/// A `file` under the home of a user the machine does not know cannot be found: the
/// read fails loud, naming the home, and never falls back to another place.
#[cfg(unix)]
#[tokio::test]
async fn a_file_under_an_unknown_users_home_is_refused() {
    let f = mk(json!({
        "file": "~no-such-user-of-this-test/creds.yaml",
        "refs": {"openai/main": {"host": "api.openai.com"}},
    }))
    .await;
    let got = call(&f.k, get_main(), None).await;
    assert_eq!(got.status.as_str(), "failed", "{}", got.result);
    assert_eq!(
        error_of(&got),
        "RuntimeError: Could not determine home directory."
    );
    let set = call(
        &f.k,
        json!({"type": "set", "ref": "openai/main", "fields": {"api_key": KEY}}),
        None,
    )
    .await;
    assert_eq!(set.status.as_str(), "failed", "{}", set.result);
    assert!(!f.file().exists(), "the value was written somewhere else");
    assert_eq!(store_meta(&f.k, "refs")["openai/main"].get("fields"), None);
}

/// A keychain item that is not JSON (written by something else under the store's
/// name) is refused by name; nothing of it is answered as a value.
#[tokio::test]
async fn a_keychain_item_that_is_not_json_is_refused() {
    let f = mk(json!({"backend": "keychain"})).await;
    seed(&f.k).await;
    f.keychain
        .set_password("fantastic", "creds/openai/main", "not json at all")
        .unwrap();
    let got = call(&f.k, get_main(), None).await;
    assert_eq!(got.status.as_str(), "failed", "{}", got.result);
    assert!(
        error_of(&got).starts_with("JSONDecodeError: "),
        "{}",
        got.result
    );
    assert!(got.result.get("fields").is_none(), "{}", got.result);
}

/// A keychain that fails every call, with the platform's message.
struct BrokenKeychain(&'static str);

impl Keychain for BrokenKeychain {
    fn get_password(&self, _service: &str, _account: &str) -> Result<Option<String>, String> {
        Err(self.0.to_string())
    }

    fn set_password(&self, _service: &str, _account: &str, _password: &str) -> Result<(), String> {
        Err(self.0.to_string())
    }

    fn delete_password(&self, _service: &str, _account: &str) -> Result<(), String> {
        Err(self.0.to_string())
    }
}

/// A keychain failure is raised under its own name on every verb, and a failed `set`
/// or `forget` leaves the record as it was: no field names of a value that was never
/// stored, and the names of one that was never dropped stay. A platform with no
/// keychain is raised as that, not as a keychain failure.
#[tokio::test]
async fn a_keychain_failure_is_raised_and_changes_no_record() {
    let declared = json!({"openai/main": {"host": "api.openai.com", "fields": ["api_key"]}});
    for (message, class) in [
        ("the keychain is locked", "KeyringError"),
        (
            "credential_store: the keychain backend has no OS keychain on plan9 in this runtime",
            "RuntimeError",
        ),
    ] {
        let (k, _tmp) = mk_on(
            Arc::new(BrokenKeychain(message)),
            json!({"backend": "keychain", "refs": declared}),
        )
        .await;
        let want = format!("{class}: {message}");
        for payload in [
            get_main(),
            json!({"type": "set", "ref": "openai/main", "fields": {"token": KEY}}),
            json!({"type": "forget", "ref": "openai/main"}),
        ] {
            let out = call(&k, payload.clone(), None).await;
            assert_eq!(out.status.as_str(), "failed", "{payload}: {}", out.result);
            assert_eq!(error_of(&out), want, "{payload}");
            assert_eq!(store_meta(&k, "refs"), declared, "{payload}");
        }
    }
}

/// A keychain that answers only when told (a person is asked for their password), or by
/// itself after a while.
struct AskingKeychain(Mutex<std::sync::mpsc::Receiver<()>>, Arc<AtomicBool>);

impl Keychain for AskingKeychain {
    fn get_password(&self, _service: &str, _account: &str) -> Result<Option<String>, String> {
        let told = self.0.lock().unwrap();
        let in_time = told.recv_timeout(std::time::Duration::from_secs(3)).is_ok();
        self.1.store(in_time, Ordering::SeqCst);
        Ok(None)
    }

    fn set_password(&self, _service: &str, _account: &str, _password: &str) -> Result<(), String> {
        Ok(())
    }

    fn delete_password(&self, _service: &str, _account: &str) -> Result<(), String> {
        Ok(())
    }
}

/// While the keychain asks a person, the calls of every other agent are answered: with one
/// thread for all of them, only the `get` that needs the secret waits.
#[tokio::test]
async fn a_keychain_that_waits_for_a_person_holds_up_no_other_call() {
    let (answer, told) = std::sync::mpsc::channel();
    let in_time = Arc::new(AtomicBool::new(false));
    let keychain = Arc::new(AskingKeychain(Mutex::new(told), Arc::clone(&in_time)));
    let (k, _tmp) = mk_on(keychain, json!({"backend": "keychain"})).await;
    seed(&k).await;
    let k2 = Arc::clone(&k);
    let waits = tokio::spawn(async move {
        let get = json!({"type": "get", "ref": "openai/main", "host": "api.openai.com"});
        call(&k2, get, Some("alice")).await
    });
    tokio::task::yield_now().await;
    let r = call(&k, json!({"type": "reflect"}), Some("bob"))
        .await
        .result;
    assert_eq!(r["id"], json!("creds"), "{r}");
    assert!(!waits.is_finished(), "the get did not wait on the keychain");
    answer.send(()).unwrap();
    waits.await.unwrap();
    assert!(
        in_time.load(Ordering::SeqCst),
        "the answer came only once the keychain did"
    );
}
