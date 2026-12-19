//! PROVIDER KEYS — in the kernel's CREDENTIAL STORE, never the environment
//! (owner, 2026-10-01: keys only through `credential_store`; no restarts).
//!
//! - ONE STORE PER TRUST AREA (#918), each a blueprint record under the root, beside
//!   the user space: `page_credentials` for the page (its leg, the main canvas,
//!   and its AI-setup flow) and `cli_credentials` for the shell's set-up wizard
//!   and the coding CLI's leg. Which store a flow uses is NAMED by its consumer: the
//!   `credential_store_id` of the asker or of the agent the flow runs at, or of its
//!   nearest ancestor naming one ([`store_for`]); the shell's own flows use the one the
//!   coding CLI's leg names ([`shell_store`]). A value is kept per store: a key
//!   stored for the page is not one the shell's agents read.
//! - Each store's BACKEND is the user's key mode
//!   (`fantastic_user_home_store::secrets`): plain → one 0600 file per store in the
//!   user's home, secure → the keychain, set on every store's record at boot. No
//!   mode chosen = no backend, and a key cannot be stored until one is.
//! - A key is a REF, `<provider>/<host>` (`responses/api.openai.com`), bound to
//!   the endpoint's host: the store refuses to hand it out for any other host.
//!   The ref is DECLARED on the store's record (`update_agent` on its `refs`),
//!   then its value written by the shell, the operator, marked `secret`: every
//!   row, event and mirror of the call shows it as `[secret]`.
//! - An AI agent NAMES its ref on its record (`credentials: {store, ref}`) and
//!   its backend reads it before every request: a stored or rotated key is live
//!   on the next call, with no restart. Reading it takes the agent's own line
//!   `<store>: {call: [get]}` — written by whoever creates it (nothing adds it for them).
//! - The refs (metadata only — host, field names) are also remembered in the
//!   user's home, so every project's store knows the keys already stored there.

use fantastic_user_home_store::secrets::{Mode, Secrets};
use serde_json::{json, Map, Value};

use fantastic_host::cps::Done;
use fantastic_host::Host;

/// The record field naming the credential store a holder's flows use (an agent
/// id), as `memory_store_id` names a memory store.
pub const STORE_FIELD: &str = "credential_store_id";
/// The credential store the shell's own flows (the terminal's set-up wizard, the root's AI)
/// use: the root names none (#1271), so it is the one the coding CLI's leg names, that leg
/// found by its bundle (`web_mcp.tools`): the shell and the coding CLI are one trust area
/// (#918).
pub fn shell_store(h: &Host) -> Result<String, String> {
    let leg = fantastic_host::find::one(&h.kernel, fantastic_host::find::MCP_LEG)?;
    let agent = h
        .kernel
        .resolve_target(&leg)
        .ok_or_else(|| format!("the coding CLI's leg `{leg}` is not in the tree"))?;
    named_by(h, &agent)?.ok_or_else(|| {
        format!("the coding CLI's leg `{leg}` names no credential store (`{STORE_FIELD}`)")
    })
}
/// The one credential field a backend sends as its key.
pub const FIELD: &str = "api_key";

fn secrets() -> Secrets {
    Secrets::new(fantastic_user_home_store::home_dir_from_env())
}

/// Where keys are kept: the chosen mode (`None` until chosen) and, in words,
/// where that is.
pub fn mode() -> Result<(Option<Mode>, String), String> {
    let s = secrets();
    let m = s.mode()?;
    Ok((m, s.describe(m)))
}

/// The `host[:port]` of an endpoint URL, lowercased — the ref's second half.
pub fn host_of(endpoint: &str) -> Option<String> {
    let rest = endpoint.split_once("://").map_or(endpoint, |(_, r)| r);
    let h = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .to_lowercase();
    (!h.is_empty()).then_some(h)
}

/// The ref a key for `module` at `endpoint` lives under.
pub fn ref_for(module: &str, endpoint: &str) -> Result<String, String> {
    let provider = module
        .strip_suffix("_backend.tools")
        .or_else(|| module.strip_suffix(".tools"))
        .unwrap_or(module);
    let host = host_of(endpoint).ok_or_else(|| format!("no host in the endpoint {endpoint:?} — fill the endpoint first; a key is bound to its host"))?;
    Ok(format!("{provider}/{host}"))
}

fn store_meta(h: &Host, store: &str) -> Option<Map<String, Value>> {
    h.kernel
        .resolve_target(store)
        .map(|a| a.record().meta.clone())
}

/// The credential store the flows of `holder` use: the `credential_store_id` of
/// `holder` or of its nearest ancestor naming one (a sub-canvas uses its canvas's,
/// a page leg its web host's). `Err` when none names one, or the one named is not in
/// the tree.
pub fn store_for(h: &Host, holder: &str) -> Result<String, String> {
    let mut cur = h.kernel.resolve_target(holder);
    while let Some(a) = cur {
        if let Some(s) = named_by(h, &a)? {
            return Ok(s);
        }
        cur = a
            .parent_id
            .as_ref()
            .and_then(|p| h.kernel.resolve_target(p.as_str()));
    }
    Err(format!(
        "`{holder}` names no credential store (`{STORE_FIELD}`), nor does an agent above it"
    ))
}

/// The credential store agent `a`'s own record names (`credential_store_id`), `None` when it
/// names none; `Err` when the one named is not in the tree.
fn named_by(h: &Host, a: &fantastic_kernel::Agent) -> Result<Option<String>, String> {
    let named = a
        .record()
        .meta
        .get(STORE_FIELD)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    match named {
        Some(s) if !h.kernel.exists(&s) => Err(format!(
            "the credential store `{s}` that `{}` names is not in the tree",
            a.id.0
        )),
        named => Ok(named),
    }
}

/// Every credential store a record names in `credential_store_id`, sorted, once each.
fn named_stores(h: &Host) -> Vec<String> {
    let mut out: Vec<String> = h
        .kernel
        .agent_ids()
        .into_iter()
        .filter_map(|id| h.kernel.resolve_target(id.as_str()))
        .filter_map(|a| {
            a.record()
                .meta
                .get(STORE_FIELD)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn refs_of(meta: &Map<String, Value>) -> Map<String, Value> {
    meta.get("refs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// Every credential store a record names ([`STORE_FIELD`]), each as
/// [`ensure_store`] sets it, one after another; `done` gets the first refusal, or `Ok`.
pub async fn ensure_stores(h: &Host, done: Done<Result<(), String>>) {
    let mut left = named_stores(h);
    left.reverse();
    ensure_each(h.clone(), left, done).await;
}

fn ensure_each(
    h: Host,
    mut left: Vec<String>,
    done: Done<Result<(), String>>,
) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        let Some(store) = left.pop() else {
            return done(Ok(())).await;
        };
        let h2 = h.clone();
        ensure_store(
            &h,
            &store,
            fantastic_host::cps::done(move |r: Result<(), String>| async move {
                match r {
                    Ok(()) => ensure_each(h2, left, done).await,
                    Err(e) => done(Err(e)).await,
                }
            }),
        )
        .await;
    })
}

/// The store's record, as the user's key mode says: its backend set to the
/// mode's, and every ref the user's home remembers made known to it. With no
/// mode chosen there is nothing to set. The store itself is the blueprint's. The
/// `update_agent` is a call (#795): `done` gets the answer with its settle.
pub async fn ensure_store(h: &Host, store: &str, done: Done<Result<(), String>>) {
    let store = store.to_string();
    match store_update(h, &store) {
        Ok(Some(payload)) => {
            h.operator_then("kernel", payload, move |out| async move {
                done(match out.result.get("error").and_then(Value::as_str) {
                    Some(e) => Err(format!("the credential store {store}: {e}")),
                    None => Ok(()),
                })
                .await;
            })
            .await;
        }
        Ok(None) => done(Ok(())).await,
        Err(e) => done(Err(e)).await,
    }
}

/// The `update_agent` that sets the store's record as the key mode says; `None` with no mode.
fn store_update(h: &Host, store: &str) -> Result<Option<Value>, String> {
    let s = secrets();
    let Some(m) = s.mode()? else { return Ok(None) };
    // the store's `file` must be ABSOLUTE; a relative FANTASTIC_HOME is made so here
    let home = std::path::absolute(s.home()?).map_err(|e| format!("the user's home: {e}"))?;
    let mut fields = m
        .store(&home, store)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut refs = store_meta(h, store)
        .map(|m| refs_of(&m))
        .unwrap_or_default();
    for (r, host) in s.refs(store)? {
        let e = refs.entry(r).or_insert_with(|| json!({}));
        if let Some(o) = e.as_object_mut() {
            o.entry("host").or_insert(json!(host));
            o.entry("fields").or_insert(json!([FIELD]));
        }
    }
    fields.insert("refs".into(), Value::Object(refs));
    if store_meta(h, store).is_none() {
        return Err(format!("the credential store `{store}` is not in the tree"));
    }
    let mut payload = json!({"type": "update_agent", "id": store});
    payload.as_object_mut().expect("an object").extend(fields);
    Ok(Some(payload))
}

/// Choose (or change) where keys are kept; `done` gets where they are, in words. Refused
/// while keys are stored in another mode: they cannot move, and would be left behind.
pub async fn set_mode(h: &Host, m: Mode, done: Done<Result<String, String>>) {
    let s = secrets();
    let now = match s.mode() {
        Ok(n) => n,
        Err(e) => return done(Err(e)).await,
    };
    if now.is_some_and(|n| n != m) {
        match s.every_ref() {
            Ok(refs) if !refs.is_empty() => {
                return done(Err(format!(
                    "{} key(s) are kept {} — they cannot move to another mode; forget them first",
                    refs.len(),
                    s.describe(now)
                )))
                .await;
            }
            Ok(_) => {}
            Err(e) => return done(Err(e)).await,
        }
    }
    if let Err(e) = s.set_mode(m) {
        return done(Err(e)).await;
    }
    ensure_stores(
        h,
        fantastic_host::cps::done(move |r: Result<(), String>| async move {
            done(r.map(|()| secrets().describe(Some(m)))).await;
        }),
    )
    .await;
}

/// Declare ref `r` bound to `host` on the store's record, keeping every other
/// ref: `refs` is written whole, by the operator.
async fn declare(h: &Host, store: &str, r: &str, host: &str, done: Done<Result<(), String>>) {
    let mut refs = store_meta(h, store)
        .map(|m| refs_of(&m))
        .unwrap_or_default();
    let e = refs.entry(r.to_string()).or_insert_with(|| json!({}));
    if let Some(o) = e.as_object_mut() {
        o.insert("host".into(), json!(host));
        o.entry("fields").or_insert(json!([FIELD]));
    }
    let r = r.to_string();
    h.operator_then(
        "kernel",
        json!({"type": "update_agent", "id": store, "refs": refs}),
        move |out| async move {
            done(match out.result.get("error").and_then(Value::as_str) {
                Some(e) => Err(format!("the key's ref {r} could not be declared: {e}")),
                None => Ok(()),
            })
            .await;
        },
    )
    .await;
}

/// Store `secret` in `store` as the key for `module` at `endpoint`; `done` gets the ref. Three
/// calls in a chain, each sent when the one before settled: the store's record, the ref's
/// declaration (`set` never creates one), the value.
///
/// The store's record and the ref's declaration are the shell's (the ref names are derived
/// from `module` and `endpoint`; no value in them); the value's `set` goes as `by`: checked
/// against the asker's lines, or the operator's for [`By::Operator`](crate::ai::By).
pub async fn store(
    h: &Host,
    by: &crate::ai::By,
    store: &str,
    module: &str,
    endpoint: &str,
    secret: &str,
    done: Done<Result<String, String>>,
) {
    let s = secrets();
    match s.mode() {
        Ok(Some(_)) => {}
        Ok(None) => {
            return done(Err(
                "choose where keys are kept first — plain or secure".to_string()
            ))
            .await
        }
        Err(e) => return done(Err(e)).await,
    }
    let r = match ref_for(module, endpoint) {
        Ok(r) => r,
        Err(e) => return done(Err(e)).await,
    };
    let by = by.clone();
    let (h2, secret, endpoint, store) = (
        h.clone(),
        secret.to_string(),
        endpoint.to_string(),
        store.to_string(),
    );
    ensure_store(
        h,
        &store.clone(),
        fantastic_host::cps::done(move |res: Result<(), String>| async move {
            if let Err(e) = res {
                return done(Err(e)).await;
            }
            let host = host_of(&endpoint).unwrap_or_default();
            let h3 = h2.clone();
            declare(
                &h2,
                &store.clone(),
                &r.clone(),
                &host.clone(),
                fantastic_host::cps::done(move |res: Result<(), String>| async move {
                    if let Err(e) = res {
                        return done(Err(e)).await;
                    }
                    let (remember, hostname, kept) = (r.clone(), host, store.clone());
                    by.asker_secret(
                        &h3,
                        &store,
                        json!({"type": "set", "ref": r, "fields": {FIELD: secret}}),
                        &["fields.api_key"],
                        move |out| async move {
                            if let Some(e) = out.result.get("error").and_then(Value::as_str) {
                                return done(Err(format!("the key was not stored: {e}"))).await;
                            }
                            done(
                                secrets()
                                    .remember_ref(&kept, &remember, &hostname)
                                    .map(|()| remember),
                            )
                            .await;
                        },
                    )
                    .await;
                }),
            )
            .await;
        }),
    )
    .await;
}

/// Every key the user's home remembers in key store `store`: `(ref, host)` —
/// metadata only, never a value (the set-up wizard's "saved keys").
pub fn stored(store: &str) -> Result<Vec<(String, String)>, String> {
    secrets().refs(store)
}

/// [`stored`] for the shell's own key store ([`shell_store`]).
pub fn shell_stored(h: &Host) -> Result<Vec<(String, String)>, String> {
    shell_store(h).and_then(|s| stored(&s))
}

/// Whether `module`'s records take a key: `Some(required)` when its record
/// schema declares a `credentials` field.
pub fn keyed(h: &Host, module: &str) -> Option<bool> {
    h.kernel
        .bundles
        .catalog()
        .find(|(m, _)| *m == module)
        .map(|(_, b)| fantastic_kernel::verbs::record_fields(b.record()))
        .and_then(|s| {
            s["fields"].as_array().and_then(|a| {
                a.iter()
                    .find(|f| f["name"] == "credentials")
                    .map(|f| f["required"].as_bool().unwrap_or(false))
            })
        })
}

/// Name, on a record about to be created, the key it needs in `store`: the ref for
/// its handler at its endpoint, when one is stored there. A backend that REQUIRES a
/// key with none stored is refused here, naming the ref. A record that already names
/// `credentials` in `store` is left as it is; one naming another store (a saved
/// set-up made in another trust area) is named again, in `store`.
pub fn attach(
    h: &Host,
    store: &str,
    module: &str,
    rec: &mut Map<String, Value>,
) -> Result<(), String> {
    let named = rec
        .get("credentials")
        .and_then(|c| c.get("store"))
        .and_then(Value::as_str);
    if named == Some(store) {
        return Ok(());
    }
    rec.remove("credentials");
    let Some(required) = keyed(h, module) else {
        return Ok(());
    };
    let endpoint = rec.get("endpoint").and_then(Value::as_str).unwrap_or("");
    match ref_for(module, endpoint) {
        Ok(r) if has(h, store, &r) => {
            rec.insert("credentials".into(), json!({"store": store, "ref": r}));
            Ok(())
        }
        Ok(r) if required => Err(format!(
            "no key stored for {r} — store one first (k on the set-up page)"
        )),
        Err(e) if required => Err(e),
        _ => Ok(()),
    }
}

/// Whether a key is declared under `r` in `store`.
pub fn has(h: &Host, store: &str, r: &str) -> bool {
    store_meta(h, store).is_some_and(|m| refs_of(&m).contains_key(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ref_is_the_provider_and_the_endpoints_host() {
        assert_eq!(
            ref_for(
                "responses_backend.tools",
                "https://api.openai.com/v1/responses"
            )
            .unwrap(),
            "responses/api.openai.com"
        );
        assert_eq!(
            ref_for("vllm_backend.tools", "http://Box.Local:8000/v1").unwrap(),
            "vllm/box.local:8000"
        );
        assert!(
            ref_for("vllm_backend.tools", "").is_err(),
            "no endpoint, no host, no ref"
        );
        assert_eq!(
            ref_for("mcp_client.tools", "http://127.0.0.1:9000/mcp").unwrap(),
            "mcp_client/127.0.0.1:9000",
            "an MCP server's key: its bundle name and the url's host"
        );
        assert_eq!(host_of("http://u:p@h.example/x"), Some("h.example".into()));
    }
}
