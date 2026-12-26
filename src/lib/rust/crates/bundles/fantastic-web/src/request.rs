//! The outbound `request` verb (issue #695): one HTTP call to a host the record's
//! `request_allow` names, the host's key read from a credential store at use.
//!
//! Nothing is kept: no cookies, no proxy, no cache. The only state is a short
//! in-memory ring of the latest outcomes the agent's view shows (never persisted,
//! never holding a header, a body or a key).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use fantastic_kernel::refusal::{
    error_text, refusal, refusal_hint, with, BAD_ARG, DISABLED, NOT_ALLOWED, STORE_REFUSED,
    TIMEOUT, TRANSPORT_ERROR,
};
use fantastic_kernel::{AgentId, Item, Kernel, Status};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE, LOCATION};
use reqwest::{Method, Url};
use serde_json::{json, Map, Value};

use crate::verbs::Request;

/// The most reply-body bytes `request` returns; past it `truncated` is true.
pub const BODY_CAP: usize = 1_048_576;
/// Seconds a call may take when `timeout` is absent.
pub const DEFAULT_TIMEOUT: f64 = 30.0;
/// The most seconds `timeout` may ask for.
pub const MAX_TIMEOUT: f64 = 120.0;
/// Redirect hops followed (each one checked against the allowlist).
const MAX_REDIRECTS: usize = 5;
/// Outcomes the view keeps per agent.
const RECENT_MAX: usize = 20;
/// The credential field sent as `Authorization: Bearer <value>`.
const KEY_FIELD: &str = "api_key";
/// Headers the caller may not set: the key and the connection are the agent's.
const FORBIDDEN_HEADERS: [&str; 4] = ["authorization", "proxy-authorization", "cookie", "host"];

// ─── the allowlist ──────────────────────────────────────────────────

/// One `request_allow` entry, parsed.
struct Allow {
    scheme: String,
    host: String,
    port: Option<u16>,
    /// `*.host`: every subdomain of `host`, not `host` itself.
    wildcard: bool,
}

fn parse_allow(entry: &str) -> Option<Allow> {
    let entry = entry.trim();
    let (scheme_part, rest) = entry.split_once("://")?;
    let (wildcard, rest) = match rest.strip_prefix("*.") {
        Some(r) => (true, r),
        None => (false, rest),
    };
    let url = Url::parse(&format!("{scheme_part}://{rest}")).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return None;
    }
    Some(Allow {
        scheme: url.scheme().to_string(),
        host: url.host_str()?.to_string(),
        port: url.port_or_known_default(),
        wildcard,
    })
}

/// The record's `request_allow`, as strings.
pub(crate) fn allow_list(rec: &Map<String, Value>) -> Vec<String> {
    rec.get("request_allow")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `url`'s scheme, host and port match an entry of `allow` exactly.
fn allowed(url: &Url, allow: &[String]) -> bool {
    let (Some(host), port) = (url.host_str(), url.port_or_known_default()) else {
        return false;
    };
    allow.iter().filter_map(|e| parse_allow(e)).any(|a| {
        a.scheme == url.scheme()
            && a.port == port
            && if a.wildcard {
                host.len() > a.host.len() + 1 && host.ends_with(&format!(".{}", a.host))
            } else {
                a.host == host
            }
    })
}

/// `host` or `host:port` (a non-default port) — what a credential ref is bound to.
fn netloc(url: &Url) -> String {
    let host = url.host_str().unwrap_or("").to_lowercase();
    match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

// ─── the credential ─────────────────────────────────────────────────

/// The credential store this host reads keys from: the one its record names in
/// `credential_store_id`, none when it names none.
fn store_ids(rec: &Map<String, Value>) -> Vec<AgentId> {
    rec.get("credential_store_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| vec![AgentId::from(s)])
        .unwrap_or_default()
}

/// A step's continuation (#795): what runs with a call's settle.
type Boxed = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
type Then<T> = Box<dyn FnOnce(T) -> Boxed + Send>;

/// ONE CALL AS A STEP (#795): `item` goes out through [`Kernel::call`] as this agent,
/// and its settle — or its refusal at launch, at once — runs `next`. Nothing waits.
async fn step<F, Fut>(kernel: &Arc<Kernel>, item: Item, next: F)
where
    F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let slot = Arc::new(Mutex::new(Some(next)));
    let held = Arc::clone(&slot);
    let ack = kernel
        .call(item, move |o| async move {
            let next = held.lock().expect("step poisoned").take();
            if let Some(next) = next {
                next(o).await;
            }
        })
        .await;
    if ack.status != Status::Accepted {
        let next = slot.lock().expect("step poisoned").take();
        if let Some(next) = next {
            next(ack).await;
        }
    }
}

/// The ref of a store's `list` reply bound to `netloc` that holds an `api_key`.
fn ref_in(listed: &Value, netloc: &str) -> Option<String> {
    listed
        .get("refs")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|row| {
            let bound = row.get("host").and_then(Value::as_str).unwrap_or("");
            let has_key = match row.get("fields") {
                Some(Value::Array(a)) => a.iter().any(|f| f.as_str() == Some(KEY_FIELD)),
                Some(Value::Object(m)) => m.contains_key(KEY_FIELD),
                _ => false,
            };
            (has_key && bound == netloc)
                .then(|| row.get("ref").and_then(Value::as_str).map(str::to_string))
                .flatten()
        })
}

/// The `(store, ref)` bound to `netloc` that holds an `api_key`, as steps: stores in id
/// order (`stores`), refs in the store's order, the first match. A store that refuses
/// the `list` (this agent holds no line on it) is passed over.
fn find_ref(
    kernel: Arc<Kernel>,
    netloc: String,
    mut stores: Vec<AgentId>,
    then: Then<Option<(String, String)>>,
) -> Boxed {
    Box::pin(async move {
        if stores.is_empty() {
            return then(None).await;
        }
        let store = stores.remove(0);
        let k = Arc::clone(&kernel);
        step(
            &kernel,
            Item::new(store.clone(), json!({"type": "list"})),
            move |out| async move {
                if out.status == Status::Completed {
                    if let Some(r) = ref_in(&out.result, &netloc) {
                        return then(Some((store.as_str().to_string(), r))).await;
                    }
                }
                find_ref(k, netloc, stores, then).await;
            },
        )
        .await;
    })
}

/// Does [`bound_refs`] read any store for `allow`: a host that is no wildcard, and a
/// credential store to ask.
pub(crate) fn looks_up(rec: &Map<String, Value>, allow: &[String]) -> bool {
    allow
        .iter()
        .any(|e| parse_allow(e).is_some_and(|a| !a.wildcard))
        && !store_ids(rec).is_empty()
}

/// The credential ref names (`store/ref`, never a value) for each host of the
/// allowlist — what the view shows — as steps: `then` gets them once every host is
/// looked up.
pub(crate) fn bound_refs(
    kernel: Arc<Kernel>,
    rec: &Map<String, Value>,
    allow: Vec<String>,
    then: Then<Value>,
) -> Boxed {
    refs_from(
        kernel,
        store_ids(rec),
        allow.into_iter().collect(),
        Map::new(),
        then,
    )
}

fn refs_from(
    kernel: Arc<Kernel>,
    stores: Vec<AgentId>,
    mut left: VecDeque<String>,
    mut out: Map<String, Value>,
    then: Then<Value>,
) -> Boxed {
    Box::pin(async move {
        let Some(entry) = left.pop_front() else {
            return then(Value::Object(out)).await;
        };
        let Some(a) = parse_allow(&entry) else {
            return refs_from(kernel, stores, left, out, then).await;
        };
        let loc = match (a.wildcard, a.port) {
            (true, _) => {
                out.insert(entry, Value::Null);
                return refs_from(kernel, stores, left, out, then).await;
            }
            (false, Some(p)) if Some(p) != default_port(&a.scheme) => format!("{}:{p}", a.host),
            _ => a.host.clone(),
        };
        let k = Arc::clone(&kernel);
        let rest = stores.clone();
        find_ref(
            kernel,
            loc.to_lowercase(),
            stores,
            Box::new(move |found| {
                Box::pin(async move {
                    let name = found.map(|(s, r)| format!("{s}/{r}"));
                    out.insert(entry, name.map_or(Value::Null, Value::String));
                    refs_from(k, rest, left, out, then).await;
                })
            }),
        )
        .await;
    })
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

/// Whether a credential may travel to `url`: only over https, or to a loopback
/// host (127.0.0.1, ::1, localhost). Over plain http to any other host the call
/// goes WITHOUT the credential (it is not read from the store at all).
fn may_carry_key(url: &Url) -> bool {
    url.scheme() == "https"
        || matches!(
            url.host_str().map(str::to_ascii_lowercase).as_deref(),
            Some("127.0.0.1" | "[::1]" | "localhost")
        )
}

/// The key for `url`'s host, read from the store at use, as steps: `then` gets `None`
/// when no ref is bound to the host or the scheme may not carry it. A store that
/// answers without the key is a refusal naming the ref, never a value.
fn secret_for(
    kernel: Arc<Kernel>,
    stores: Vec<AgentId>,
    url: &Url,
    then: Then<Result<Option<String>, Value>>,
) -> Boxed {
    let loc = netloc(url);
    let carries = may_carry_key(url);
    Box::pin(async move {
        if !carries {
            return then(Ok(None)).await;
        }
        let k = Arc::clone(&kernel);
        find_ref(
            kernel,
            loc.clone(),
            stores,
            Box::new(move |found| {
                Box::pin(async move {
                    let Some((store, r)) = found else {
                        return then(Ok(None)).await;
                    };
                    let item = Item::new(
                        AgentId::from(store.as_str()),
                        json!({"type": "get", "ref": r, "host": loc}),
                    );
                    step(&k, item, move |out| async move {
                        then(key_of(&out, &store, &r, &loc)).await;
                    })
                    .await;
                })
            }),
        )
        .await;
    })
}

/// The key a store's `get` answered, or the refusal naming the ref.
fn key_of(
    out: &fantastic_kernel::Outcome,
    store: &str,
    r: &str,
    loc: &str,
) -> Result<Option<String>, Value> {
    let key = out
        .result
        .get("fields")
        .and_then(|f| f.get(KEY_FIELD))
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty());
    match (out.status == Status::Completed, key) {
        (true, Some(k)) if HeaderValue::from_str(&format!("Bearer {k}")).is_ok() => {
            Ok(Some(k.to_string()))
        }
        _ => {
            let why = error_text(&out.result).unwrap_or_else(|| {
                crate::REFUSALS.render(
                    "no_usable_key",
                    &[
                        ("store", &store.to_string()),
                        ("ref", &r.to_string()),
                        ("field", KEY_FIELD),
                    ],
                )
            });
            let mut e = refusal(
                STORE_REFUSED,
                format!("request: credential {store}/{r} for {loc}: {why}"),
            );
            with(&mut e, "store_error", json!(why));
            if let Some(reason) = out.result.get("reason") {
                with(&mut e, "store_reason", reason.clone());
            }
            Err(e)
        }
    }
}

// ─── the recent ring ────────────────────────────────────────────────

/// The recent outcomes of every `web` agent of one kernel, kept ON that kernel
/// ([`fantastic_kernel::Kernel::extension`]).
#[derive(Default)]
struct Ring(Mutex<HashMap<AgentId, VecDeque<Value>>>);

fn ring(kernel: &fantastic_kernel::Kernel) -> Arc<Ring> {
    kernel.extension::<Ring>("web.recent_requests")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// One finished call's row: method, host, status (null when it failed), time.
fn remember(
    kernel: &fantastic_kernel::Kernel,
    agent: &AgentId,
    method: &str,
    host: &str,
    status: Option<u16>,
) {
    let ring = ring(kernel);
    let mut ring = ring.0.lock().expect("request ring poisoned");
    let rows = ring.entry(agent.clone()).or_default();
    rows.push_front(json!({"method": method, "host": host, "status": status, "at": now_secs()}));
    rows.truncate(RECENT_MAX);
}

/// The latest outcomes of `agent`, newest first.
pub(crate) fn recent(kernel: &fantastic_kernel::Kernel, agent: &AgentId) -> Value {
    let ring = ring(kernel);
    let ring = ring.0.lock().expect("request ring poisoned");
    Value::Array(
        ring.get(agent)
            .map(|r| r.iter().cloned().collect())
            .unwrap_or_default(),
    )
}

/// Forget `agent`'s ring (the agent is gone).
pub(crate) fn forget(kernel: &fantastic_kernel::Kernel, agent: &AgentId) {
    ring(kernel)
        .0
        .lock()
        .expect("request ring poisoned")
        .remove(agent);
}

// ─── the call ───────────────────────────────────────────────────────

fn bad(arg: &str, msg: impl Into<String>, hint: &str) -> Value {
    let mut e = refusal_hint(BAD_ARG, msg, hint);
    with(&mut e, "arg", json!(arg));
    e
}

fn not_allowed(url: &Url, why: &str) -> Value {
    let mut e = refusal_hint(
        NOT_ALLOWED,
        crate::REFUSALS.render("host_not_allowed", &[("host", &netloc(url)), ("why", why)]),
        crate::REFUSALS.text("host_not_allowed_hint"),
    );
    with(&mut e, "host", json!(netloc(url)));
    e
}

/// Replace every occurrence of `needle` in `hay` with `[secret]`.
fn redact(hay: &[u8], needle: &[u8]) -> Vec<u8> {
    if needle.is_empty() || hay.len() < needle.len() {
        return hay.to_vec();
    }
    let mut out = Vec::with_capacity(hay.len());
    let mut i = 0;
    while i < hay.len() {
        if hay[i..].starts_with(needle) {
            out.extend_from_slice(b"[secret]");
            i += needle.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

/// The body to return: the key redacted FIRST, then the cap applied. `more` says
/// the reader stopped with bytes left. Returns `(body, truncated)`; a partial key
/// left at the very end of a cut body is dropped.
fn finish_body(raw: Vec<u8>, more: bool, key: Option<&[u8]>) -> (Vec<u8>, bool) {
    let mut body = key.map_or(raw.clone(), |k| redact(&raw, k));
    let mut truncated = more;
    if body.len() > BODY_CAP {
        body.truncate(BODY_CAP);
        truncated = true;
    }
    if let (true, Some(k)) = (truncated, key) {
        for n in (1..k.len().min(body.len() + 1)).rev() {
            if body.ends_with(&k[..n]) {
                body.truncate(body.len() - n);
                break;
            }
        }
    }
    (body, truncated)
}

/// A cut inside a multi-byte character stays text: back to the last whole one.
fn whole_chars(buf: &mut Vec<u8>) {
    if let Err(e) = std::str::from_utf8(buf) {
        if e.error_len().is_none() {
            buf.truncate(e.valid_up_to());
        }
    }
}

/// What a finished transport error says, with nothing from the request in it.
fn transport(e: &reqwest::Error) -> Value {
    if e.is_timeout() {
        return refusal_hint(
            TIMEOUT,
            crate::REFUSALS.text("no_answer"),
            crate::REFUSALS.text("no_answer_hint"),
        );
    }
    let what = if e.is_connect() {
        crate::REFUSALS.text("cannot_connect")
    } else if e.is_redirect() {
        crate::REFUSALS.text("too_many_redirects")
    } else if e.is_body() || e.is_decode() {
        crate::REFUSALS.text("body_unreadable")
    } else {
        crate::REFUSALS.text("failed_in_transit")
    };
    refusal(
        TRANSPORT_ERROR,
        crate::REFUSALS.render("transport", &[("what", what)]),
    )
}

fn parse_method(m: &str) -> Option<Method> {
    match m.to_ascii_uppercase().as_str() {
        "GET" => Some(Method::GET),
        "HEAD" => Some(Method::HEAD),
        "POST" => Some(Method::POST),
        "PUT" => Some(Method::PUT),
        "PATCH" => Some(Method::PATCH),
        "DELETE" => Some(Method::DELETE),
        "OPTIONS" => Some(Method::OPTIONS),
        _ => None,
    }
}

/// The checked inputs of one call.
struct Plan {
    method: Method,
    url: Url,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
    json_body: bool,
    timeout: Duration,
}

fn plan(a: &Request, allow: &[String]) -> Result<Plan, Value> {
    if allow.iter().all(|e| parse_allow(e).is_none()) {
        return Err(refusal_hint(
            DISABLED,
            crate::REFUSALS.text("no_allow_host"),
            crate::REFUSALS.text("no_allow_host_hint"),
        ));
    }
    let Some(method) = parse_method(&a.method) else {
        return Err(bad(
            "method",
            crate::REFUSALS.render("bad_method", &[("method", &format!("{:?}", a.method))]),
            crate::REFUSALS.text("bad_method_hint"),
        ));
    };
    let mut url = Url::parse(&a.url).map_err(|_| {
        bad(
            "url",
            crate::REFUSALS.text("url_not_absolute"),
            crate::REFUSALS.text("url_hint"),
        )
    })?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(bad(
            "url",
            crate::REFUSALS.text("url_not_http"),
            crate::REFUSALS.text("url_hint"),
        ));
    }
    if !allowed(&url, allow) {
        return Err(not_allowed(&url, crate::REFUSALS.text("must_match")));
    }
    if let Some(q) = &a.query {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in q {
            let text = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => {
                    return Err(bad(
                        "query",
                        crate::REFUSALS.render("query_value", &[("key", &format!("{k:?}"))]),
                        crate::REFUSALS.text("query_value_hint"),
                    ))
                }
            };
            pairs.append_pair(k, &text);
        }
    }
    let mut headers = HeaderMap::new();
    for (k, v) in a.headers.iter().flatten() {
        if FORBIDDEN_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
            return Err(bad(
                "headers",
                crate::REFUSALS.render("header_agents", &[("key", &format!("{k:?}"))]),
                crate::REFUSALS.text("header_agents_hint"),
            ));
        }
        let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) else {
            return Err(bad(
                "headers",
                crate::REFUSALS.render("header_illegal", &[("key", &format!("{k:?}"))]),
                crate::REFUSALS.text("header_illegal_hint"),
            ));
        };
        headers.insert(name, value);
    }
    let (body, json_body) = match (&a.json, &a.body) {
        (Some(_), Some(_)) => {
            return Err(bad(
                "body",
                crate::REFUSALS.text("json_and_body"),
                crate::REFUSALS.text("json_and_body_hint"),
            ))
        }
        (Some(j), None) => (Some(serde_json::to_vec(j).unwrap_or_default()), true),
        (None, Some(b)) => (Some(b.clone().into_bytes()), false),
        (None, None) => (None, false),
    };
    let secs = a.timeout.unwrap_or(DEFAULT_TIMEOUT);
    if !(0.001..=MAX_TIMEOUT).contains(&secs) {
        return Err(bad(
            "timeout",
            crate::REFUSALS.render("timeout_range", &[("max", &MAX_TIMEOUT.to_string())]),
            crate::REFUSALS.text("timeout_hint"),
        ));
    }
    Ok(Plan {
        method,
        url,
        headers,
        body,
        json_body,
        timeout: Duration::from_secs_f64(secs),
    })
}

/// Serve one `request` (#795): the call DEFERS its settle. Each hop's credential is
/// read from its store as steps ([`secret_for`]), and the HTTP exchange is the
/// handler's own I/O, a task under the deferred execution (its `cancel` ends it); a
/// redirect is the next hop. The last hop settles the call. `timeout` bounds the
/// whole request, every hop and credential read included.
pub(crate) async fn serve(
    agent: &AgentId,
    a: &Request,
    rec: &Map<String, Value>,
    kernel: &Arc<Kernel>,
) -> Value {
    let allow = allow_list(rec);
    let plan = match plan(a, &allow) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let first_host = netloc(&plan.url);
    let hop = Hop {
        kernel: Arc::clone(kernel),
        agent: agent.clone(),
        pid: d.pid(),
        verb: plan.method.to_string(),
        first_host,
        ends: tokio::time::Instant::now() + plan.timeout,
        client: None,
        allow,
        stores: store_ids(rec),
        hops: 0,
        plan,
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(hop.plan.timeout)
        .build();
    match client {
        Ok(c) => {
            next_hop(Hop {
                client: Some(c),
                ..hop
            })
            .await
        }
        Err(_) => {
            let host = netloc(&hop.plan.url);
            finish(
                hop,
                refusal(TRANSPORT_ERROR, crate::REFUSALS.text("no_client")),
                host,
                None,
            )
            .await;
        }
    }
    Value::Null
}

/// One `request` in flight: what its next hop needs.
struct Hop {
    kernel: Arc<Kernel>,
    agent: AgentId,
    /// The deferred execution the last hop settles.
    pid: fantastic_kernel::TaskId,
    /// The method the call asked for (what the recent ring shows).
    verb: String,
    /// The first hop's host: a request that runs out of time names it.
    first_host: String,
    /// When the whole request runs out of time.
    ends: tokio::time::Instant,
    client: Option<reqwest::Client>,
    allow: Vec<String>,
    /// The credential store its record names (`credential_store_id`).
    stores: Vec<AgentId>,
    hops: usize,
    plan: Plan,
}

/// The request ran out of time.
fn timed_out() -> Value {
    refusal_hint(
        TIMEOUT,
        crate::REFUSALS.text("no_answer"),
        crate::REFUSALS.text("no_answer_hint"),
    )
}

/// The last hop: the outcome kept in the recent ring, published on the agent's inbox
/// (its view re-reads `recent_requests`), and the deferred call settled with it.
async fn finish(hop: Hop, out: Value, last_host: String, status: Option<u16>) {
    remember(&hop.kernel, &hop.agent, &hop.verb, &last_host, status);
    hop.kernel
        .emit(
            &hop.agent,
            json!({"type": "request_served", "method": hop.verb, "host": last_host, "status": status}),
        )
        .await;
    let st = if fantastic_kernel::is_refused(&out) {
        Status::Errored
    } else {
        Status::Completed
    };
    hop.kernel.settle_deferred(
        hop.pid,
        fantastic_kernel::Outcome::new(Some(hop.pid), st, out),
    );
}

/// The next hop, as steps: its host's credential, then the exchange as the handler's
/// own I/O, then the next hop of a redirect, or the settle.
fn next_hop(hop: Hop) -> Boxed {
    Box::pin(async move {
        if tokio::time::Instant::now() >= hop.ends {
            let host = hop.first_host.clone();
            return finish(hop, timed_out(), host, None).await;
        }
        let url = hop.plan.url.clone();
        let kernel = Arc::clone(&hop.kernel);
        secret_for(
            kernel,
            hop.stores.clone(),
            &url,
            Box::new(move |secret| {
                Box::pin(async move {
                    let host = netloc(&hop.plan.url);
                    let secret = match secret {
                        Ok(s) => s,
                        Err(e) => return finish(hop, e, host, None).await,
                    };
                    // THE HANDLER'S OWN I/O: a task under the deferred execution, so its
                    // `cancel` ends the exchange with it; an execution already ended runs
                    // nothing
                    let (k, owner, pid) = (Arc::clone(&hop.kernel), hop.agent.clone(), hop.pid);
                    if !k.tasks.contains(&pid) {
                        return;
                    }
                    fantastic_kernel::CURRENT_TASK.sync_scope(pid, || {
                        k.spawn_task(&owner, "request", async move {
                            let left = hop
                                .ends
                                .saturating_duration_since(tokio::time::Instant::now());
                            let ran =
                                tokio::time::timeout(left, exchange(&hop, secret.as_deref())).await;
                            match ran {
                                Err(_) => {
                                    let host = hop.first_host.clone();
                                    finish(hop, timed_out(), host, None).await;
                                }
                                Ok(Exchange::Done(out, status)) => {
                                    finish(hop, out, host, status).await
                                }
                                Ok(Exchange::Next {
                                    url,
                                    method,
                                    drop_body,
                                    status,
                                }) => {
                                    let mut hop = hop;
                                    hop.hops += 1;
                                    if hop.hops > MAX_REDIRECTS {
                                        let r = refusal(
                                            TRANSPORT_ERROR,
                                            crate::REFUSALS.text("request_redirects"),
                                        );
                                        return finish(hop, r, host, Some(status)).await;
                                    }
                                    if !allowed(&url, &hop.allow) {
                                        let r = not_allowed(
                                            &url,
                                            crate::REFUSALS.text("redirect_left"),
                                        );
                                        return finish(hop, r, host, Some(status)).await;
                                    }
                                    if drop_body {
                                        hop.plan.method = method;
                                        hop.plan.body = None;
                                    }
                                    hop.plan.url = url;
                                    next_hop(hop).await;
                                }
                            }
                        });
                    });
                })
            }),
        )
        .await;
    })
}

/// What one HTTP exchange came to.
enum Exchange {
    /// The reply (or a refusal) and the host's status, when it answered.
    Done(Value, Option<u16>),
    /// A redirect to `url`: the next hop, as `method` without the body when
    /// `drop_body`.
    Next {
        url: Url,
        method: Method,
        drop_body: bool,
        status: u16,
    },
}

/// ONE HTTP exchange of a hop, with its credential (`secret`).
async fn exchange(hop: &Hop, secret: Option<&str>) -> Exchange {
    let Some(client) = hop.client.as_ref() else {
        return Exchange::Done(
            refusal(TRANSPORT_ERROR, crate::REFUSALS.text("no_client")),
            None,
        );
    };
    let Plan {
        method,
        url,
        headers,
        body,
        json_body,
        ..
    } = &hop.plan;
    let mut req = client
        .request(method.clone(), url.clone())
        .headers(headers.clone());
    if let Some(b) = body {
        if *json_body && !headers.contains_key(CONTENT_TYPE) {
            req = req.header(CONTENT_TYPE, "application/json");
        }
        req = req.body(b.clone());
    }
    if let Some(k) = secret {
        if let Ok(mut v) = HeaderValue::from_str(&format!("Bearer {k}")) {
            v.set_sensitive(true);
            req = req.header(AUTHORIZATION, v);
        }
    }
    let mut resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return Exchange::Done(transport(&e), None),
    };
    let status = resp.status();
    if status.is_redirection() {
        if let Some(loc) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()) {
            let Ok(next) = url.join(loc) else {
                return Exchange::Done(
                    bad(
                        "url",
                        crate::REFUSALS.text("redirect_unusable"),
                        crate::REFUSALS.text("redirect_unusable_hint"),
                    ),
                    Some(status.as_u16()),
                );
            };
            let keeps = matches!(status.as_u16(), 307 | 308);
            let drop_body = !keeps && !matches!(*method, Method::GET | Method::HEAD);
            return Exchange::Next {
                url: next,
                method: if drop_body {
                    Method::GET
                } else {
                    method.clone()
                },
                drop_body,
                status: status.as_u16(),
            };
        }
    }
    // read up to the cap plus a key's length less one, so a key straddling the
    // cap is whole when it is redacted; the cut comes after (see `finish_body`)
    let limit = BODY_CAP + secret.map_or(0, |k| k.len().saturating_sub(1));
    let mut buf: Vec<u8> = Vec::new();
    let mut more = false;
    loop {
        match resp.chunk().await {
            Ok(Some(c)) => {
                if buf.len() + c.len() > limit {
                    buf.extend_from_slice(&c[..limit - buf.len()]);
                    more = true;
                    break;
                }
                buf.extend_from_slice(&c);
            }
            Ok(None) => break,
            Err(e) => return Exchange::Done(transport(&e), Some(status.as_u16())),
        }
    }
    let secret_bytes = secret.map(str::as_bytes);
    let mut out = Map::new();
    out.insert("status".into(), json!(status.as_u16()));
    let mut hdrs = Map::new();
    for (k, v) in resp.headers() {
        if k.as_str() == "set-cookie" {
            continue;
        }
        let mut text = String::from_utf8_lossy(v.as_bytes()).into_owned();
        if let Some(s) = secret_bytes {
            text = String::from_utf8_lossy(&redact(text.as_bytes(), s)).into_owned();
        }
        hdrs.insert(k.as_str().to_string(), json!(text));
    }
    let is_json = hdrs
        .get("content-type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.to_ascii_lowercase().contains("json"));
    out.insert("headers".into(), Value::Object(hdrs));
    let (mut buf, truncated) = finish_body(buf, more, secret_bytes);
    if truncated {
        whole_chars(&mut buf);
    }
    match String::from_utf8(buf) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(v) if is_json && !truncated => out.insert("json".into(), v),
            _ => out.insert("text".into(), Value::String(text)),
        },
        Err(e) => out.insert(
            "bytes".into(),
            Value::String(base64::engine::general_purpose::STANDARD.encode(e.into_bytes())),
        ),
    };
    out.insert("truncated".into(), json!(truncated));
    Exchange::Done(Value::Object(out), Some(status.as_u16()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).expect("url")
    }

    #[test]
    fn the_allowlist_matches_scheme_host_and_port_exactly() {
        let allow = vec![
            "https://api.example.com".to_string(),
            "http://127.0.0.1:8080".to_string(),
        ];
        assert!(allowed(&url("https://api.example.com/v1/x?y=1"), &allow));
        assert!(allowed(&url("https://api.example.com:443/"), &allow));
        assert!(allowed(&url("http://127.0.0.1:8080/a"), &allow));
        assert!(!allowed(&url("http://api.example.com/"), &allow), "scheme");
        assert!(
            !allowed(&url("https://api.example.com:8443/"), &allow),
            "port"
        );
        assert!(
            !allowed(&url("https://api.example.com.evil.test/"), &allow),
            "suffix"
        );
        assert!(
            !allowed(&url("https://evil.test/@api.example.com"), &allow),
            "path trick"
        );
        assert!(!allowed(&url("http://127.0.0.1:9/"), &allow));
    }

    #[test]
    fn a_wildcard_admits_subdomains_only() {
        let allow = vec!["https://*.example.com".to_string()];
        assert!(allowed(&url("https://a.example.com/"), &allow));
        assert!(allowed(&url("https://a.b.example.com/"), &allow));
        assert!(!allowed(&url("https://example.com/"), &allow));
        assert!(!allowed(&url("https://badexample.com/"), &allow));
        assert!(!allowed(&url("http://a.example.com/"), &allow));
    }

    #[test]
    fn a_malformed_entry_matches_nothing() {
        for e in [
            "example.com",
            "ftp://example.com",
            "https://example.com/path",
            "https://u:p@example.com",
            "",
        ] {
            assert!(parse_allow(e).is_none(), "{e}");
        }
    }

    /// The declaration refuses such a `timeout` first for a call that comes through the
    /// kernel; the check here holds for any other caller.
    #[test]
    fn a_timeout_out_of_range_plans_no_call() {
        let allow = vec!["https://api.example.com".to_string()];
        let ask = |timeout: Option<f64>| Request {
            method: "GET".into(),
            url: "https://api.example.com/".into(),
            headers: None,
            query: None,
            json: None,
            body: None,
            timeout,
        };
        for t in [0.0, -1.0, MAX_TIMEOUT + 0.5, f64::NAN] {
            let Err(r) = plan(&ask(Some(t)), &allow) else {
                panic!("{t} was planned");
            };
            assert_eq!(r["reason"], json!(BAD_ARG), "{t}: {r}");
            assert_eq!(r["arg"], json!("timeout"), "{t}: {r}");
        }
        for (t, secs) in [
            (None, DEFAULT_TIMEOUT),
            (Some(MAX_TIMEOUT), MAX_TIMEOUT),
            (Some(0.001), 0.001),
        ] {
            let Ok(p) = plan(&ask(t), &allow) else {
                panic!("{t:?} was refused");
            };
            assert_eq!(p.timeout, Duration::from_secs_f64(secs));
        }
    }

    #[test]
    fn redaction_replaces_every_occurrence() {
        assert_eq!(
            redact(b"a SECRET b SECRET", b"SECRET"),
            b"a [secret] b [secret]"
        );
        assert_eq!(redact(b"none", b"SECRET"), b"none");
    }

    #[test]
    fn a_key_straddling_the_cap_is_redacted_before_the_cut() {
        let key = b"SECRETKEY12345";
        let mut raw = vec![b'x'; BODY_CAP - 5];
        raw.extend_from_slice(key); // starts 5 bytes before the cap
        raw.extend_from_slice(b"tail");
        let (body, truncated) = finish_body(raw, true, Some(key));
        assert!(truncated);
        assert!(body.len() <= BODY_CAP);
        let text = String::from_utf8(body).unwrap();
        assert!(!text.contains("SECRET") && !text.contains("12345"), "leak");
        assert!(
            text.ends_with("[secr"),
            "redacted whole, then cut: {}",
            &text[BODY_CAP - 8..]
        );
        // an uncut partial key at the very end of a cut body is dropped too
        let mut raw = vec![b'x'; BODY_CAP - 3];
        raw.extend_from_slice(&key[..8]);
        let (body, _) = finish_body(raw, true, Some(key));
        assert_eq!(
            body.len(),
            BODY_CAP - 3,
            "the partial key at the end is dropped"
        );
        assert!(body.iter().all(|&b| b == b'x'));
    }

    #[test]
    fn a_cut_inside_a_multi_byte_character_stays_text() {
        let mut buf = "ab\u{e9}".as_bytes().to_vec(); // 'é' is two bytes
        buf.pop(); // cut inside it
        whole_chars(&mut buf);
        assert_eq!(String::from_utf8(buf).unwrap(), "ab");
        let mut whole = "ab\u{e9}".as_bytes().to_vec();
        whole_chars(&mut whole);
        assert_eq!(String::from_utf8(whole).unwrap(), "ab\u{e9}");
    }

    #[test]
    fn a_credential_goes_over_https_or_loopback_only() {
        assert!(may_carry_key(&url("https://api.example.com/")));
        assert!(may_carry_key(&url("http://127.0.0.1:8080/")));
        assert!(may_carry_key(&url("http://[::1]:8080/")));
        assert!(may_carry_key(&url("http://localhost:8080/")));
        assert!(!may_carry_key(&url("http://api.example.com/")));
        assert!(!may_carry_key(&url("http://10.0.0.5:8080/")));
    }

    #[test]
    fn the_ring_keeps_the_latest_first_and_is_bounded() {
        let id = AgentId::from("ring_test_agent");
        let kernel = fantastic_kernel::Kernel::new();
        for i in 0..(RECENT_MAX + 5) {
            remember(
                &kernel,
                &id,
                "GET",
                "h",
                Some(200 + u16::try_from(i).unwrap()),
            );
        }
        let rows = recent(&kernel, &id);
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), RECENT_MAX);
        assert_eq!(rows[0]["status"], json!(200 + RECENT_MAX as u64 + 4));
        forget(&kernel, &id);
        assert_eq!(recent(&kernel, &id), json!([]));
        // another kernel's ring is its own
        remember(&kernel, &id, "GET", "h", None);
        assert_eq!(recent(&fantastic_kernel::Kernel::new(), &id), json!([]));
    }
}
