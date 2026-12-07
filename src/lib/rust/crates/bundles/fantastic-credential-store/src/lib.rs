//! credential_store — secrets an agent USES but never keeps.
//!
//! A rule-for-rule port of python's
//! `bundled_agents/security/credential_store/src/credential_store/tools.py`,
//! which is canonical — the verbs, the refusals and their texts, the record and
//! the on-disk file.
//!
//! A credential is addressed by a REF (`openai/main`) and is bound to its HOST: a
//! value plus the host it may be sent to — one host, or a list of hosts when one
//! login serves several servers (a mailbox's IMAP and SMTP): a read naming any listed
//! host matches, a read naming a host not listed is refused. A bundle that needs one names it on its
//! own record (`credentials: {store, ref}`), reads it at USE time and refuses to
//! send it to any other host — so rotating a key is rewriting the ref, and no
//! restart is ever needed.
//!
//! WHERE THE VALUES LIVE — `backend` on the record, one of:
//!   * `file` (the default): a YAML file at an ABSOLUTE path —
//!     `<home>/user/credentials/<store id>.yaml` unless `file` names another one
//!     (`<home>` is `FANTASTIC_HOME`, else `~/.fantastic`)
//!     (`/…` or `~…`; a relative path is refused at the write, and at use when a
//!     record carries one past the write). It is written 0600 and READ ONLY IF it
//!     is a regular file owned by this user with no group/other bits — anything
//!     else is refused, loud. It is judged on the ONE open it is read from
//!     ([`fs::read_private`]: `O_NOFOLLOW`, then `fstat` of that descriptor), so no
//!     swap can land between the check and the read. The document is
//!     `{refs: {ref: {host, fields: {field: value}}}}`, keys
//!     sorted, block style, written through the kernel's own YAML writer so python
//!     reads it and it reads python's.
//!   * `keychain`: the OS keychain ([`keychain::OsKeychain`]), one item per ref,
//!     under the namespace `keychain_namespace` (default `fantastic` — macOS calls
//!     it the item's "service"), account `<store id>/<ref>`, `{host, fields}` as a
//!     JSON object. A platform with no keychain in this runtime fails loud naming it.
//!   * `env`: read-only; each ref maps its fields to environment variables
//!     (`refs: {ref: {host, env: {api_key: VAR}}}`), for a container or CI.
//!
//! THE HOST IS STORED WITH THE VALUE: `set` writes the ref's
//! declared host beside its fields — the file entry and the keychain item are
//! `{host, fields}` — and `get` refuses a value whose stored host is not the one its
//! declaration names, or that carries none: a store elsewhere declaring the same id
//! and ref with another host reads nothing. The `env` backend keeps no value at rest.
//!
//! A REF IS DECLARED ONLY BY `update_agent` on the store's own record — by the
//! store's parent or the operator, the one path:
//! `refs: {<ref>: {host, fields?/env?}}` (it
//! replaces the whole map; `host` is required — the binding: a host, or a list of hosts). The DECLARATION is
//! the operator's and only `update_agent` writes or removes it:
//! `set` stores the value of a DECLARED ref, never creates one and
//! takes no `host` (an undeclared ref answers "no such ref", to the operator too;
//! a `host` on the call is refused); `get` REQUIRES the `host` the value is sent
//! to and reads nothing for a host the ref is not bound to; `forget` drops the
//! value and keeps the declaration. Any caller the kernel's call gate admits may `set`, `get` and
//! `forget` a declared ref — there are no per-ref access lists. `fields` on a ref
//! are the stored value's NAMES: `set` writes them, `forget` drops them.
//!
//! THE RECORD holds only metadata — the host and the field NAMES. The CALL
//! carries the value, and the kernel records it as `[secret]`: a `set` payload's
//! and a `get` reply's field values are marked secret (`payload_secret` /
//! `reply_secret`), so the ledger, the memory store and the state stream never
//! hold them; the caller receives them whole.
//!
//! A store on a CONNECTED kernel is covered through a bridge `forward`: the
//! calling kernel marks a forwarded `set`'s fields, and the far kernel sends the
//! `get` reply's marks back on the reply frame (`secret`), which the caller
//! records as `[secret]` too (issue #285).
//!
//! WHO MAY CALL is the kernel's call gate alone.
//!
//! A python RAISE is a bundle error rendered `"<Class>: <message>"`, which the
//! kernel settles `failed` with `raised: true` — exactly the record python's
//! dispatch makes of an exception.

#![deny(missing_docs)]

pub mod keychain;
pub mod record;
mod sys;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod verbs;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_bundle::{py_json_dumps, py_repr, py_repr_value, py_strip};
use fantastic_file::fs;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use serde::Deserialize;
use fantastic_kernel::refusal::{refusal, with, BAD_ARG, NOT_FOUND};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::keychain::{Keychain, OsKeychain};

/// The `handler_module` this bundle answers to — python's package path.
pub const HANDLER_MODULE: &str = "credential_store.tools";

const NAME: &str = "credential_store";
const CREDENTIALS_DIR: &str = "user/credentials";
const KEYCHAIN_NAMESPACE: &str = "fantastic";

/// What the bundle is for — its one short man text.
const MAN: &str = "A store of secrets by ref, each bound to its host (or hosts): a value is stored under a declared ref, read back only for the host it is bound to, and never shown by reflect or list.";

// ─── python raises ─────────────────────────────────────────────────

/// A python exception out of a verb: `"<Class>: <message>"`.
fn raise(class: &str, msg: impl std::fmt::Display) -> BundleError {
    format!("{class}: {msg}").into()
}

/// A failure out of the `fs` surface, as the exception python's `fs` raises: an
/// `OSError` leads with `[Errno N]` (its class follows from the errno), a utf-8
/// decode is `UnicodeDecodeError`, a clamp refusal is the `ValueError`.
fn raise_fs(msg: String) -> BundleError {
    let class = if msg.starts_with("'utf-8' codec") {
        "UnicodeDecodeError"
    } else {
        msg.strip_prefix("[Errno ")
            .and_then(|r| r.split(']').next())
            .and_then(|n| n.parse::<i32>().ok())
            .map_or("ValueError", fantastic_bundle::os_error_class)
    };
    raise(class, msg)
}

fn record(kernel: &Kernel, id: &AgentId) -> Map<String, Value> {
    kernel.resolve_target(id.as_str())
        .map(|a| a.record().meta.clone())
        .unwrap_or_default()
}

fn refs_of(rec: &Map<String, Value>) -> Map<String, Value> {
    rec.get("refs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// One ref's grant entry as a map (python indexes it with `.get`).
fn entry_map(entry: &Value) -> Map<String, Value> {
    entry.as_object().cloned().unwrap_or_default()
}

fn no_such_ref(r: &str) -> Value {
    let mut out = refusal(NOT_FOUND, format!("{NAME}: no such ref {}", py_repr(r)));
    with(&mut out, "arg", json!("ref"));
    out
}

/// The `netloc` python's `urllib.parse.urlsplit` finds in `url`: the scheme is
/// taken only when it is a valid one (an ASCII letter, then letters, digits,
/// `+-.`), and the netloc is what follows `//` up to the first `/?#`.
fn netloc(url: &str) -> String {
    let url: String = url
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = url.as_str();
    if let Some(i) = url.find(':') {
        let scheme = &url[..i];
        if scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            rest = &url[i + 1..];
        }
    }
    match rest.strip_prefix("//") {
        Some(r) => {
            let end = r.find(['/', '?', '#']).unwrap_or(r.len());
            r[..end].to_string()
        }
        None => String::new(),
    }
}

/// A host as stored and compared: the `host[:port]` of a URL or of a bare host,
/// lowercased. Python `_host`.
fn host(h: Option<&Value>) -> Option<String> {
    let s = py_strip(h?.as_str()?);
    if s.is_empty() {
        return None;
    }
    let s = if s.contains("://") {
        netloc(s)
    } else {
        s.to_string()
    };
    let s = s.to_lowercase();
    (!s.is_empty()).then_some(s)
}

/// A ref's binding as stored and compared: the one host of a text, or each host of a
/// list (a ref may serve several hosts); lowercased, repeats dropped, order kept.
/// `None` when it names no host, or any entry is not a host.
fn hosts(h: Option<&Value>) -> Option<Vec<String>> {
    match h? {
        Value::Array(a) => {
            let mut out: Vec<String> = Vec::new();
            for v in a {
                let one = host(Some(v))?;
                if !out.contains(&one) {
                    out.push(one);
                }
            }
            (!out.is_empty()).then_some(out)
        }
        one => host(Some(one)).map(|s| vec![s]),
    }
}

/// A binding as the replies show it: the host's text when there is one, else the list.
fn hosts_value(h: Option<Vec<String>>) -> Value {
    match h {
        None => Value::Null,
        Some(mut v) if v.len() == 1 => Value::String(v.remove(0)),
        Some(v) => json!(v),
    }
}

/// Whether two bindings name the same hosts, in any order.
fn same_hosts(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|h| b.contains(h))
}

/// The record's `backend` — the declared enum, `file` when the record names none.
fn backend_kind(rec: &Map<String, Value>) -> Result<record::BackendKind, BundleError> {
    serde_json::from_value::<record::Kind>(Value::Object(rec.clone()))
        .map(|k| k.backend.unwrap_or_default())
        .map_err(|e| raise("ValueError", format!("{NAME}: the record's backend: {e}")))
}

// ─── where the values live ───────────────────────────────────────

/// The `file` backend's path when the record names none — python
/// `default_file`: `<home>/user/credentials/<store id>.yaml`.
///
/// # Errors
/// A relative `FANTASTIC_HOME` with no readable current dir.
pub fn default_file(store_id: &str) -> Result<String, BundleError> {
    let home =
        fantastic_kernel::bootstrap::home_spelled().map_err(|e| raise("OSError", e.to_string()))?;
    Ok(format!("{home}/{CREDENTIALS_DIR}/{store_id}.yaml"))
}

/// python `Path.expanduser`: a leading `~` or `~user` expanded by the OS's
/// `os.path.expanduser` ([`sys::expanduser`]).
fn expanduser(p: &str) -> Result<String, BundleError> {
    if !p.starts_with('~') {
        return Ok(p.to_string());
    }
    // pathlib raises when nothing expanded the `~`.
    sys::expanduser(p).ok_or_else(|| raise("RuntimeError", "Could not determine home directory."))
}

/// python `sort_keys=True`: every mapping's keys in order, all the way down.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for k in keys {
                out.insert(k.clone(), sorted(&m[k]));
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// THE host-mismatch refusal: the ref is bound to `bound`, not `other`. One shape
/// for a `get {ref, host}` naming another host and a value stored for another
/// host — or for none. Python `_host_mismatch`.
fn host_mismatch(r: &str, bound: &Value, other: Option<&str>) -> Value {
    let mut out = refusal(
        BAD_ARG,
        format!(
            "{NAME}: ref {} is bound to host {}, not {} — refused, nothing read",
            py_repr(r),
            py_repr_value(bound),
            other.map_or_else(|| "None".to_string(), py_repr)
        ),
    );
    with(&mut out, "arg", json!("host"));
    out
}

/// The refusal for a stored value whose host is not the declared one — or that
/// carries none — or `None`. Python `_host_at_rest`.
fn host_at_rest(r: &str, stored: Option<&Value>, declared: Option<Vec<String>>) -> Option<Value> {
    let at_rest = hosts(stored);
    if let (Some(a), Some(d)) = (&at_rest, &declared) {
        if same_hosts(a, d) {
            return None;
        }
    }
    let other = at_rest.map(|a| a.join(", "));
    Some(host_mismatch(r, &hosts_value(declared), other.as_deref()))
}

/// The default backend: one YAML document of
/// `{refs: {ref: {host, fields: {field: value}}}}`, at an absolute path.
struct FileBackend {
    /// The directory the absolute (or `~`-expanded) `file` names.
    base: PathBuf,
    name: String,
    shown: String,
}

impl FileBackend {
    fn new(id: &AgentId, rec: &Map<String, Value>) -> Result<Self, BundleError> {
        let p = match rec.get("file").and_then(Value::as_str) {
            Some(f) => f.to_string(),
            None => default_file(&id.0)?,
        };
        let (parent, name) = sys::split_path(&expanduser(&p)?);
        Ok(Self {
            base: PathBuf::from(parent),
            name,
            shown: p,
        })
    }

    fn load(&self) -> Result<Map<String, Value>, BundleError> {
        if !fs::exists(&self.base, &self.name).map_err(raise_fs)? {
            return Ok(Map::new());
        }
        // ONE open, judged on its own descriptor (`fs::read_private`): checking the
        // path and then reading the path again leaves a window a swapped leaf
        // slips through.
        let raw = match fs::read_private(&self.base, &self.name) {
            Ok(raw) => raw,
            Err(fs::PrivateReadError::NotPrivate(np)) => {
                return Err(raise(
                    "PermissionError",
                    format!(
                        "{NAME}: credential file {} must be a regular file owned by this user \
                         with mode 0600 (is 0o{:o}, uid {}) — refused, nothing read",
                        self.shown, np.mode, np.uid
                    ),
                ));
            }
            Err(fs::PrivateReadError::Os(e)) => return Err(raise_fs(e)),
        };
        let text = String::from_utf8(raw).map_err(|e| {
            raise_fs(fantastic_bundle::utf8_decode_error_str(
                e.as_bytes(),
                &e.utf8_error(),
            ))
        })?;
        let doc = fantastic_kernel::yaml_io::load(&text).map_err(|e| raise("YAMLError", e))?;
        Ok(doc
            .as_object()
            .and_then(|d| d.get("refs"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default())
    }

    /// The ref's entry at rest, `{host, fields}`.
    fn get(&self, r: &str) -> Result<Option<Map<String, Value>>, BundleError> {
        Ok(self.load()?.get(r).and_then(Value::as_object).cloned())
    }

    fn save(&self, refs: Map<String, Value>) -> Result<(), BundleError> {
        let mut doc = Map::new();
        doc.insert("refs".to_string(), Value::Object(refs));
        let text = fantastic_kernel::yaml_io::dump(&sorted(&Value::Object(doc)));
        fs::write_bytes(&self.base, &self.name, text.as_bytes(), true, Some(0o600))
            .map_err(raise_fs)
    }

    fn put(&self, r: &str, at_rest: Value) -> Result<(), BundleError> {
        let mut refs = self.load()?;
        refs.insert(r.to_string(), at_rest);
        self.save(refs)
    }

    fn drop_ref(&self, r: &str) -> Result<(), BundleError> {
        let mut refs = self.load()?;
        // python `refs.pop(ref, None) is not None` — a stored null is "absent"
        if refs.shift_remove(r).is_some_and(|v| !v.is_null()) {
            self.save(refs)?;
        }
        Ok(())
    }
}

/// The OS keychain: one item per ref, `{host, fields}` as a JSON object.
struct KeychainBackend {
    kc: Arc<dyn Keychain>,
    /// The record's `keychain_namespace` — the keychain's own word for it is the
    /// item's "service".
    namespace: String,
    prefix: String,
}

/// A keychain failure, raised as python's `keyring` errors are.
fn raise_keychain(e: String) -> BundleError {
    if e.starts_with("credential_store: the keychain backend has no OS keychain") {
        raise("RuntimeError", e)
    } else {
        raise("KeyringError", e)
    }
}

impl KeychainBackend {
    fn new(kc: Arc<dyn Keychain>, id: &AgentId, rec: &Map<String, Value>) -> Self {
        let namespace = rec
            .get("keychain_namespace")
            .and_then(Value::as_str)
            .map_or_else(|| KEYCHAIN_NAMESPACE.to_string(), str::to_string);
        Self {
            kc,
            namespace,
            prefix: format!("{}/", id.0),
        }
    }

    /// The ref's item, `{host, fields}`.
    fn get(&self, r: &str) -> Result<Option<Map<String, Value>>, BundleError> {
        let account = format!("{}{r}", self.prefix);
        let Some(raw) = self
            .kc
            .get_password(&self.namespace, &account)
            .map_err(raise_keychain)?
        else {
            return Ok(None);
        };
        let v: Value = serde_json::from_str(&raw).map_err(|e| raise("JSONDecodeError", e))?;
        Ok(v.as_object().cloned())
    }

    fn put(&self, r: &str, at_rest: Value) -> Result<(), BundleError> {
        let account = format!("{}{r}", self.prefix);
        self.kc
            .set_password(
                &self.namespace,
                &account,
                &py_json_dumps(&at_rest, true, None),
            )
            .map_err(raise_keychain)
    }

    fn drop_ref(&self, r: &str) -> Result<(), BundleError> {
        let account = format!("{}{r}", self.prefix);
        if self
            .kc
            .get_password(&self.namespace, &account)
            .map_err(raise_keychain)?
            .is_some()
        {
            self.kc
                .delete_password(&self.namespace, &account)
                .map_err(raise_keychain)?;
        }
        Ok(())
    }
}

/// Read-only: each ref's fields come from the environment variables its record
/// entry names (`env: {field: VAR}`). No value at rest, so no host at rest.
fn env_get(rec: &Map<String, Value>, r: &str) -> Result<Option<Map<String, Value>>, BundleError> {
    let refs = refs_of(rec);
    let names = refs
        .get(r)
        .and_then(Value::as_object)
        .and_then(|e| e.get("env"))
        .and_then(Value::as_object);
    let Some(names) = names.filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    let mut out = Map::new();
    for (field, var) in names {
        let var = var.as_str().unwrap_or_default();
        match std::env::var(var) {
            Ok(val) if !val.is_empty() => {
                out.insert(field.clone(), Value::String(val));
            }
            _ => {
                return Err(raise(
                    "LookupError",
                    format!(
                        "{NAME}: ref {} reads {} from ${var}, which is unset",
                        py_repr(r),
                        py_repr(field)
                    ),
                ));
            }
        }
    }
    Ok(Some(out))
}

/// The record's backend, built for one call — python `_backend(agent)`.
enum Backend {
    File(FileBackend),
    Keychain(KeychainBackend),
    Env(Map<String, Value>),
}

impl Backend {
    fn get(&self, r: &str) -> Result<Option<Map<String, Value>>, BundleError> {
        match self {
            Self::File(b) => b.get(r),
            Self::Keychain(b) => b.get(r),
            Self::Env(rec) => env_get(rec, r),
        }
    }

    /// Store `fields` WITH `host`: the value at rest is
    /// `{host, fields}` — python's `put(ref, host, fields)`.
    fn put(
        &self,
        r: &str,
        host: Value,
        fields: Map<String, Value>,
    ) -> Result<(), BundleError> {
        let at_rest = json!({"host": host, "fields": fields});
        match self {
            Self::File(b) => b.put(r, at_rest),
            Self::Keychain(b) => b.put(r, at_rest),
            // python's `_Env` has no `put`; `set` refuses the env backend first.
            Self::Env(_) => Err(raise(
                "AttributeError",
                "'_Env' object has no attribute 'put'",
            )),
        }
    }

    fn drop_ref(&self, r: &str) -> Result<(), BundleError> {
        match self {
            Self::File(b) => b.drop_ref(r),
            Self::Keychain(b) => b.drop_ref(r),
            Self::Env(_) => Err(raise(
                "AttributeError",
                "'_Env' object has no attribute 'drop'",
            )),
        }
    }
}

// ─── the bundle ────────────────────────────────────────────────────

/// The `credential_store.tools` bundle. It holds the keychain it talks to — the
/// OS one by default ([`Self::default`]), an in-memory double in tests
/// ([`Self::with_keychain`]).
pub struct CredentialStoreBundle {
    keychain: Arc<dyn Keychain>,
    /// ONE WRITE AT A TIME. `set`/`forget` read the backend and the record,
    /// change them and write both back; python runs that with no await in
    /// between, so it is atomic on its event loop. Dispatches here run on many
    /// threads, so the same read-modify-write is serialized explicitly — two
    /// rotations must not lose one another's ref. The record write is a call
    /// (#795), so each `set`/`forget` is a JOB of a serial queue: the next starts when
    /// the previous one's write has settled, and no handler waits for it — a queued
    /// call has deferred its settle.
    writes: Arc<Mutex<Serial>>,
}

/// A record write still to make, and the reply once it is written.
enum Step {
    /// Answered now: nothing to write.
    Done(Value),
    /// The store's own `refs` to write, then `reply`.
    Write(Map<String, Value>, Value),
}

/// One `set` or `forget`, run when the queue reaches it.
type Job = Box<dyn FnOnce(Next) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send>;

/// The serial queue of a store's writes.
#[derive(Default)]
struct Serial {
    busy: bool,
    queue: std::collections::VecDeque<Job>,
}

/// What a job calls once it is done: the next queued job starts.
struct Next(Arc<Mutex<Serial>>);

impl Next {
    async fn next(self) {
        let job = {
            let mut q = self.0.lock().expect("writes poisoned");
            let job = q.queue.pop_front();
            if job.is_none() {
                q.busy = false;
            }
            job
        };
        if let Some(job) = job {
            job(self).await;
        }
    }
}

/// Run `job` now when no write is running, else queue it.
async fn enqueue(writes: &Arc<Mutex<Serial>>, job: Job) {
    {
        let mut q = writes.lock().expect("writes poisoned");
        if q.busy {
            q.queue.push_back(job);
            return;
        }
        q.busy = true;
    }
    job(Next(Arc::clone(writes))).await;
}

impl Default for CredentialStoreBundle {
    fn default() -> Self {
        Self::with_keychain(Arc::new(OsKeychain))
    }
}

impl CredentialStoreBundle {
    /// A store whose `keychain` backend talks to `keychain` — the tests' double.
    #[must_use]
    pub fn with_keychain(keychain: Arc<dyn Keychain>) -> Self {
        Self {
            keychain,
            writes: Arc::default(),
        }
    }

    fn backend(&self, id: &AgentId, rec: &Map<String, Value>) -> Result<Backend, BundleError> {
        use record::BackendKind;
        match backend_kind(rec)? {
            BackendKind::File => Ok(Backend::File(FileBackend::new(id, rec)?)),
            BackendKind::Keychain => Ok(Backend::Keychain(KeychainBackend::new(
                Arc::clone(&self.keychain),
                id,
                rec,
            ))),
            BackendKind::Env => Ok(Backend::Env(rec.clone())),
        }
    }

    /// A `set` or `forget` as a job of the store's serial queue (#795): the call
    /// defers; when the queue reaches it, `step` reads and changes the backend and the
    /// record, the record is written (a call), and its settle publishes `kind`, settles
    /// the call and starts the next job.
    async fn write<F>(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
        kind: &'static str,
        step: F,
    ) -> Result<Reply, BundleError>
    where
        F: FnOnce(&AgentId, &Arc<Kernel>) -> Result<Step, BundleError> + Send + 'static,
    {
        let d = match kernel.defer() {
            Ok(d) => d,
            Err(refused) => return Ok(Some(refused)),
        };
        let (id, k) = (agent_id.clone(), Arc::clone(kernel));
        let job: Job = Box::new(move |next| {
            Box::pin(async move {
                let pid = d.pid();
                let reply = match step(&id, &k) {
                    Err(e) => {
                        let raised = json!({"error": e.to_string(), "raised": true});
                        k.settle_deferred(pid, fantastic_kernel::Outcome::new(Some(pid), fantastic_kernel::Status::Failed, raised));
                        return next.next().await;
                    }
                    Ok(Step::Done(v)) => v,
                    Ok(Step::Write(patch, reply)) => {
                        let (me, kk) = (id.clone(), Arc::clone(&k));
                        k.write_own(&id, patch, move |written| async move {
                            let out = if fantastic_kernel::is_refused(&written) { written } else { reply };
                            published(&kk, &me, kind, &out).await;
                            kk.settle_deferred(pid, fantastic_kernel::Outcome::of_reply(Some(pid), out));
                            next.next().await;
                        })
                        .await;
                        return;
                    }
                };
                published(&k, &id, kind, &reply).await;
                k.settle_deferred(pid, fantastic_kernel::Outcome::of_reply(Some(pid), reply));
                next.next().await;
            })
        });
        enqueue(&self.writes, job).await;
        Ok(Some(Value::Null))
    }

    fn reflect(id: &AgentId, rec: &Map<String, Value>) -> Value {
        let backend = match backend_kind(rec) {
            Ok(b) => b,
            Err(e) => return json!({"error": e.to_string()}),
        };
        let mut out = Map::new();
        out.insert("id".into(), json!(id.0));
        out.insert("sentence".into(), json!(MAN));
        out.insert(
            "backend".into(),
            json!(match backend {
                record::BackendKind::File => "file",
                record::BackendKind::Keychain => "keychain",
                record::BackendKind::Env => "env",
            }),
        );
        out.insert("refs".into(), json!(refs_of(rec).len()));
        if matches!(backend, record::BackendKind::File) {
            let file = match rec.get("file").filter(|v| !v.is_null()) {
                Some(v) => v.clone(),
                // python's `default_file`, which raises where this cannot be read
                None => json!(default_file(&id.0).unwrap_or_else(|e| e.to_string())),
            };
            out.insert("file".into(), file);
        }
        Value::Object(out)
    }

    fn set(
        &self,
        id: &AgentId,
        args: &verbs::Set,
        kernel: &Arc<Kernel>,
    ) -> Result<Step, BundleError> {
        // the binding is the declaration's alone: `set` declares no host argument, so
        // the entry refuses one by name
        let r = args.ref_name.as_str();
        // the entry checked the map (at least one entry) and every name and value
        let fields: Map<String, Value> = args
            .fields
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        let rec = record(kernel, id);
        if matches!(backend_kind(&rec)?, record::BackendKind::Env) {
            let mut out = refusal(
                BAD_ARG,
                format!(
                    "{NAME} set: the env backend is read-only — set the environment variable and \
                     name it in the ref's `env`"
                ),
            );
            with(&mut out, "arg", json!("backend"));
            return Ok(Step::Done(out));
        }
        let mut refs = refs_of(&rec);
        // declared by update_agent alone — set never makes one
        let Some(mut entry) = refs.get(r).filter(|v| !v.is_null()).map(entry_map) else {
            return Ok(Step::Done(no_such_ref(r)));
        };
        let h = hosts(entry.get("host"));
        // the declared host is stored WITH the value
        let mut sorted_names: Vec<String> = fields.keys().cloned().collect();
        sorted_names.sort();
        self.backend(id, &rec)?.put(r, hosts_value(h.clone()), fields)?;
        // the value's NAMES, never a value
        entry.insert("fields".into(), json!(sorted_names));
        refs.insert(r.to_string(), Value::Object(entry));
        let mut patch = Map::new();
        patch.insert("refs".into(), Value::Object(refs));
        Ok(Step::Write(
            patch,
            json!({"ref": r, "host": hosts_value(h), "fields": sorted_names, "stored": true}),
        ))
    }

    fn get(&self, id: &AgentId, args: &verbs::Get, kernel: &Kernel) -> Result<Value, BundleError> {
        let r = args.ref_name.as_str();
        let rec = record(kernel, id);
        let refs = refs_of(&rec);
        let Some(entry) = refs.get(r).filter(|v| !v.is_null()).map(entry_map) else {
            return Ok(no_such_ref(r));
        };
        // THE HOST IS REQUIRED (#918): a read names where the value goes, and is
        // refused unless the ref is bound to it
        let want = host(Some(&json!(args.host)));
        let declared = hosts(entry.get("host"));
        if !want.as_ref().is_some_and(|w| declared.as_ref().is_some_and(|d| d.contains(w))) {
            return Ok(host_mismatch(
                r,
                entry.get("host").unwrap_or(&Value::Null),
                want.as_deref(),
            ));
        }
        let backend = self.backend(id, &rec)?;
        let mut fields = backend.get(r)?;
        if let Some(stored) = fields.as_ref().filter(|f| !f.is_empty()) {
            if !matches!(backend, Backend::Env(_)) {
                // THE HOST AT REST: a value is read only for the host it
                // was stored with — the declaration of a store elsewhere sharing
                // this id and ref names its own host, and reads nothing.
                if let Some(bad) = host_at_rest(r, stored.get("host"), hosts(entry.get("host"))) {
                    return Ok(bad);
                }
                fields = stored.get("fields").and_then(Value::as_object).cloned();
            }
        }
        let Some(fields) = fields.filter(|f| !f.is_empty()) else {
            let mut out = refusal(
                NOT_FOUND,
                format!("{NAME}: ref {} has no value in the backend", py_repr(r)),
            );
            with(&mut out, "arg", json!("ref"));
            return Ok(out);
        };
        Ok(json!({"ref": r, "host": hosts_value(hosts(entry.get("host"))), "fields": fields}))
    }

    fn list(id: &AgentId, kernel: &Kernel) -> Value {
        let mut refs: Vec<(String, Value)> = refs_of(&record(kernel, id)).into_iter().collect();
        refs.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = Vec::new();
        for (r, entry) in refs {
            let entry = entry_map(&entry);
            let fields = match entry.get("fields").filter(|v| !v.is_null()) {
                Some(v) => v.clone(),
                None => {
                    let mut names: Vec<String> = entry
                        .get("env")
                        .and_then(Value::as_object)
                        .map(|m| m.keys().cloned().collect())
                        .unwrap_or_default();
                    names.sort();
                    json!(names)
                }
            };
            let mut row = Map::new();
            row.insert("ref".into(), json!(r));
            row.insert("host".into(), hosts_value(hosts(entry.get("host"))));
            row.insert("fields".into(), fields);
            out.push(Value::Object(row));
        }
        json!({"refs": out})
    }

    fn forget(
        &self,
        id: &AgentId,
        args: &verbs::Forget,
        kernel: &Arc<Kernel>,
    ) -> Result<Step, BundleError> {
        let r = args.ref_name.as_str();
        let rec = record(kernel, id);
        if matches!(backend_kind(&rec)?, record::BackendKind::Env) {
            let mut out = refusal(
                BAD_ARG,
                format!(
                    "{NAME} forget: the env backend is read-only — unset the environment \
                     variable its ref names"
                ),
            );
            with(&mut out, "arg", json!("backend"));
            return Ok(Step::Done(out));
        }
        let mut refs = refs_of(&rec);
        let Some(mut entry) = refs.get(r).filter(|v| !v.is_null()).map(entry_map) else {
            return Ok(Step::Done(no_such_ref(r)));
        };
        self.backend(id, &rec)?.drop_ref(r)?;
        // the value's names go with the value; the declaration stays
        let reply = json!({"forgotten": true, "ref": r});
        if entry.shift_remove("fields").is_none() {
            return Ok(Step::Done(reply));
        }
        refs.insert(r.to_string(), Value::Object(entry));
        let mut patch = Map::new();
        patch.insert("refs".into(), Value::Object(refs));
        Ok(Step::Write(patch, reply))
    }
}


/// A reply that may carry a value in `fields`.
#[derive(Deserialize)]
struct Answer {
    fields: Option<Value>,
}

/// The secret marks of a `fields` value: `fields.<name>` for each name of a
/// map; the whole `fields` when a name is empty or holds a dot (a dotted mark
/// would name a nested key and miss it) or `fields` is not a map.
fn field_marks(fields: Option<&Value>) -> Vec<String> {
    match fields {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(m)) if m.keys().all(|k| !k.is_empty() && !k.contains('.')) => {
            m.keys().map(|k| format!("fields.{k}")).collect()
        }
        Some(_) => vec!["fields".to_string()],
    }
}

/// The secret paths of a call to a credential store: a `set`'s field values. The
/// call is read through the declared entry; a `set` the entry refuses (a bad
/// `fields`) is marked whole, since its values were never checked. Shared with
/// every bundle that forwards calls to a store.
pub fn set_marks(payload: &Value) -> Vec<String> {
    use fantastic_kernel::verbs::Parse;
    match verbs::Call::parse(NAME, payload, &[]) {
        Ok(verbs::Call::Set(a)) => field_marks(Some(&json!(a.fields))),
        Err(refusal) if refusal.get("verb") == Some(&json!("set")) => vec!["fields".to_string()],
        _ => Vec::new(),
    }
}

/// The store's renderer (an ES module, `export function mount(ctx)`): ref names, hosts,
/// field names and who may use the store — never a value. It re-reads on `stored` /
/// `forgotten` (`ctx.agent.on`).
const RENDERER: &str = include_str!("credentials_renderer.js");

/// The `payload.type`s its `web_call` answers: the renderer's reads, each the verb it
/// names. NEVER `get` (a value) and never a write: a page holds no secret. The grants
/// come from the store's plain `reflect` (`ctx.agent.reflect`), not from here.
pub const WEB_TYPES: [&str; 1] = ["list"];

/// A renderer's `web_call` as the store's own verb ([`WEB_TYPES`]), parsed and checked
/// as any call to it is; any other type is refused (`unknown_web`).
fn web_own(agent_id: &AgentId, w: verbs::WebCall) -> Result<verbs::Call, Value> {
    use fantastic_kernel::verbs::Parse;
    let ty = w.payload.r#type;
    if !WEB_TYPES.contains(&ty.as_str()) {
        return Err(fantastic_kernel::declared::web::unknown_web(agent_id.as_str(), &ty, &WEB_TYPES));
    }
    let mut args = w.payload.rest;
    args.insert("type".to_string(), Value::String(ty));
    <verbs::Call as Parse>::parse(agent_id.as_str(), &Value::Object(args), &[])
}

#[async_trait]
impl Handler for CredentialStoreBundle {
    type Call = verbs::Call;

    /// The CATALOG name — python's entry-point name.
    fn name(&self) -> &str {
        NAME
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
        verbs::dynamic_verbs(agent)
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The refs and grants drawn, never a value (`credentials_renderer.js`).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// A `set`'s field values are secret: recorded as `[secret]`. The call is read
    /// through the declared entry; a `set` the entry refuses (a bad `fields`) is
    /// recorded whole as secret, since its values were never checked.
    fn payload_secret(&self, payload: &Value) -> Vec<String> {
        set_marks(payload)
    }

    /// A `get` reply's field values are secret: recorded as `[secret]`; the
    /// caller gets them whole.
    fn reply_secret(&self, payload: &Value, reply: &Value) -> Vec<String> {
        use fantastic_kernel::verbs::Parse;
        match verbs::Call::parse(NAME, payload, &[]) {
            Ok(verbs::Call::Get(_)) => match serde_json::from_value::<Answer>(reply.clone()) {
                Ok(a) => field_marks(a.fields.as_ref()),
                Err(_) => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::Call;
        let out = match call {
            // THE WEB SIDE: each type the renderer asks is the verb it names (a read),
            // answered by that verb's own handler
            Call::WebCall(w) => match web_own(agent_id, w) {
                Ok(own) => return self.handle(agent_id, own, kernel).await,
                Err(refused) => refused,
            },
            Call::Reflect(_) => Self::reflect(agent_id, &record(kernel, agent_id)),
            Call::Set(a) => {
                let keychain = Arc::clone(&self.keychain);
                return self
                    .write(agent_id, kernel, "stored", move |id, k| {
                        Self::with_keychain(keychain).set(id, &a, k)
                    })
                    .await;
            }
            Call::Get(a) => self.get(agent_id, &a, kernel)?,
            Call::List(_) => Self::list(agent_id, kernel),
            Call::Forget(a) => {
                let keychain = Arc::clone(&self.keychain);
                return self
                    .write(agent_id, kernel, "forgotten", move |id, k| {
                        Self::with_keychain(keychain).forget(id, &a, k)
                    })
                    .await;
            }
        };
        Ok(Some(out))
    }
}

/// WHAT CHANGED, PUBLISHED on the store's own inbox: a ref stored (`stored {ref}`) or
/// forgotten (`forgotten {ref}`) — the ref's NAME only, never a field or a value. Its
/// renderer re-reads `list` on these. A refusal (no `ref` in the reply) publishes nothing.
async fn published(kernel: &Arc<Kernel>, agent_id: &AgentId, kind: &str, out: &Value) {
    if out.get(kind).and_then(Value::as_bool) != Some(true) {
        return;
    }
    if let Some(r) = out.get("ref").and_then(Value::as_str) {
        kernel.emit(agent_id, json!({"type": kind, "ref": r})).await;
    }
}

#[cfg(test)]
mod tests;
