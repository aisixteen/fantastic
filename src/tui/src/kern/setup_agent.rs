//! THE CANVAS'S SET-UP CELL, host side: the `setup` agent.
//!
//! The canvas's set-up cell (`setup_view.ts`) does everything the terminal's
//! set-up page does — list the backends, write an AI agent's record, choose
//! where keys are kept and store a backend's key there, save / load / forget
//! saved set-ups, set the default — through the canvas's existing socket leg
//! (`canvas_ws`), with its OWN state (it does not drive the terminal's screen).
//!
//! NOT RUN BY DEFAULT. The canvas spawns this agent under the leg as the cell's
//! backend (the view/backend pair) and deletes it with the cell; `Host::boot`
//! deletes any left behind, so it is never hydrated (the cell then shows its
//! backend lost; ⟳ respawns it). While it exists it does, as the shell (the
//! operator), exactly what the terminal's page does (`kern/setup`, `kern/keys`,
//! `kern/saved`) — the cell reaches the home store through this agent, never directly.

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

use crate::env::ClientCfg;
use crate::kern::backend::By;
use crate::kern::cps::{self, Done};
use crate::kern::host::Host;

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "setup.tools";

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text; how to call it is rendered from its
/// declared verbs (`docs`, `reflect`).
const MAN: &str = "The canvas's AI set-up cell, host side: what the terminal's set-up page does (list the backends, write an AI agent, choose where keys are kept and store a key, save and forget set-ups, set the default), as the human. It exists only while the cell is open.";

/// The bundle.
#[derive(Default)]
pub struct SetupBundle;

/// THE KEY STORE OF THE SET-UP CELL'S FLOWS (#918): the one its asker names (the page
/// leg's: its web host's `credential_store_id`), else the shell's.
fn key_store(host: &Host, by: &By) -> Result<String, String> {
    crate::kern::backend::key_store(host, by, &AgentId::from(crate::kern::keys::SHELL_HOLDER))
}

impl SetupBundle {
    fn host(kernel: &Arc<Kernel>) -> Option<Host> {
        let root = kernel.root()?.id.0.clone();
        Some(Host { kernel: Arc::clone(kernel), cfg: ClientCfg::here(), root })
    }

    /// One verb, its answer to `done`: the ones that call the kernel (settings with the kept
    /// dialogs, a configure, a write, the keys, the saved set-ups) answer when their
    /// last call settled (#795), the rest at once.
    async fn run(host: &Host, call: verbs::Call, by: &By, done: Done<Value>) {
        use verbs::Call;
        // a refusal ends the verb at once
        macro_rules! bail {
            ($r:expr) => {
                return done($r).await
            };
        }
        match call {
            Call::Reflect(_) => unreachable!("answered before the host is built"),
            Call::Backends(_) => done(json!({"backends": crate::kern::setup::backends(host).iter().map(|b| json!({
                "module": b.module,
                "key": b.key,
                "fields": b.fields.iter().map(|f| json!({
                    "name": f.name, "type": f.ty, "required": f.required, "enum": f.one_of,
                    "default": f.default, "hint": f.hint,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>()}))
            .await,
            // the keys stored so far (ref + host, never a value) and where they are kept
            Call::Keys(_) => done(match (key_store(host, by).and_then(|s| crate::kern::keys::stored(&s)), crate::kern::keys::mode()) {
                (Ok(refs), Ok((m, w))) => json!({
                    "keys": refs.iter().map(|(r, h)| json!({"ref": r, "host": h})).collect::<Vec<_>>(),
                    "mode": m.map(|m| m.name()),
                    "where": w,
                }),
                (Err(e), _) | (_, Err(e)) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
            })
            .await,
            // an AI agent's settings, as the wizard shows them: its handler and
            // every schema field's current value
            Call::AiSettings(a) => match ai_record(host, &a.id) {
                Ok((handler, meta)) => {
                    let Some(backend) = crate::kern::setup::backends(host).into_iter().find(|b| b.module == handler) else {
                        bail!(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("ai_settings: this build links no backend {handler:?}")));
                    };
                    let fields: serde_json::Map<String, Value> =
                        backend.fields.iter().filter_map(|f| meta.get(&f.name).map(|v| (f.name.clone(), v.clone()))).collect();
                    // the saved set-up it was made from lives on its kept dialog row
                    let id = a.id;
                    crate::kern::backend::BackendBundle::dialogs_map(
                        host,
                        by,
                        cps::done(move |r: Result<serde_json::Map<String, Value>, String>| async move {
                            let saved = r.ok().and_then(|d| d.get(&id).and_then(|r| r.get("saved").cloned()));
                            done(json!({"id": id, "handler": handler, "fields": fields, "saved": saved})).await;
                        }),
                    )
                    .await;
                }
                Err(e) => done(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("ai_settings: {e}"))).await,
            },
            // change a live AI agent's fields (same backend): live on its next
            // pass — the backend reads its record per call. The key for its
            // endpoint, when one is stored, is named, with its line `get`.
            Call::ConfigureAi(a) => {
                let id = a.id;
                let (handler, meta) = match ai_record(host, &id) {
                    Ok(r) => r,
                    Err(e) => bail!(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_ai: {e}"))),
                };
                let mut upd = match crate::kern::setup::declared_fields(host, "configure_ai", &handler, a.fields) {
                    Ok(m) => m,
                    Err(refusal) => bail!(refusal),
                };
                let endpoint = upd.get("endpoint").or_else(|| meta.get("endpoint")).and_then(Value::as_str).unwrap_or("").to_string();
                if crate::kern::keys::keyed(host, &handler).is_some() {
                    let keys = match key_store(host, by) {
                        Ok(k) => k,
                        Err(e) => bail!(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_ai: {e}"))),
                    };
                    if let Ok(r) = crate::kern::keys::ref_for(&handler, &endpoint) {
                        if crate::kern::keys::has(host, &keys, &r) {
                            upd.insert("credentials".into(), json!({"store": keys, "ref": r}));
                            // the configure call writes this line because it changes the agent's key
                            let mut can = meta.get("can").and_then(Value::as_object).cloned().unwrap_or_default();
                            can.insert(keys.clone(), json!({"call": ["get"]}));
                            upd.insert("can".into(), Value::Object(can));
                        }
                    }
                }
                // declared names only, then the verb and the target — a field can never replace either
                upd.insert("type".into(), json!("update_agent"));
                upd.insert("id".into(), json!(id));
                let payload = Value::Object(upd);
                // the update is the ASKER's (gm rule 7): this handler acts for whoever asked
                by.asker(host, "kernel", payload, move |out| async move {
                    done(match out.result.get("error").and_then(Value::as_str) {
                        Some(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("configure_ai: {e}")),
                        None => json!({"configured": id, "note": "live on its next pass"}),
                    })
                    .await;
                })
                .await;
            }
            Call::WriteAi(a) => {
                let fields = match crate::kern::setup::declared_fields(host, "write_ai", &a.handler, a.fields) {
                    Ok(m) => m,
                    Err(refusal) => bail!(refusal),
                };
                let rec = crate::kern::setup::Record {
                    id: a.id,
                    handler: a.handler,
                    fields,
                    may_call: a.may_call,
                };
                let id = rec.id.clone();
                crate::kern::setup::write(
                    host,
                    &rec,
                    cps::done(move |r: Result<String, String>| async move {
                        done(match r {
                            Ok(path) => json!({"written": path, "id": id}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
            Call::KeyMode(_) => done(match crate::kern::keys::mode() {
                Ok((m, w)) => json!({"mode": m.map(|m| m.name()), "where": w}),
                Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
            })
            .await,
            Call::SetKeyMode(a) => {
                let m = match a.mode {
                    verbs::Mode::Plain => fantastic_user_home_store::secrets::Mode::Plain,
                    verbs::Mode::Secure => fantastic_user_home_store::secrets::Mode::Secure,
                };
                crate::kern::keys::set_mode(
                    host,
                    m,
                    cps::done(move |r: Result<String, String>| async move {
                        done(match r {
                            Ok(w) => json!({"mode": m.name(), "where": w}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
            // The page's call carries the value unmarked (the page has no secret
            // marks): its rows hold it. The onward `set` is marked.
            Call::StoreKey(a) => {
                let keys = match key_store(host, by) {
                    Ok(k) => k,
                    Err(e) => bail!(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("store_key: {e}"))),
                };
                crate::kern::keys::store(
                    host,
                    &keys,
                    &a.module,
                    &a.endpoint,
                    &a.secret,
                    cps::done(move |r: Result<String, String>| async move {
                        done(match r {
                            Ok(r) => json!({"stored": r, "note": "live on the next call — no restart"}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
            Call::Saved(_) => {
                crate::kern::saved::shelf(
                    host,
                    cps::done(move |r: Result<crate::kern::saved::Shelf, String>| async move {
                        done(match r {
                            Ok(sh) => json!({
                                "saved": sh.saved.iter().map(|t| json!({"name": t.name, "record": t.record})).collect::<Vec<_>>(),
                                "preferred": sh.preferred,
                                "dir": sh.dir,
                            }),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
            Call::Save(a) => {
                let mut record = match crate::kern::setup::declared_fields(host, "save", &a.handler, a.fields) {
                    Ok(m) => m,
                    Err(refusal) => bail!(refusal),
                };
                // the backend + every field set — never an id, a key or grants;
                // the stored key for its endpoint is NAMED (a ref, never the value):
                // a backend that requires one refuses a saved set-up without it
                let keys = match key_store(host, by) {
                    Ok(k) => k,
                    Err(e) => bail!(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("save: {e}"))),
                };
                if let Err(e) = crate::kern::keys::attach(host, &keys, &a.handler, &mut record) {
                    bail!(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, format!("save: {e}")));
                }
                record.insert("handler_module".into(), json!(a.handler));
                let record = Value::Object(record);
                let name = a.name;
                crate::kern::saved::save(
                    host,
                    &name.clone(),
                    record,
                    cps::done(move |r: Result<String, String>| async move {
                        done(match r {
                            Ok(path) => json!({"saved": name, "path": path}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
            Call::Forget(a) => {
                let name = a.name;
                crate::kern::saved::forget(
                    host,
                    &name.clone(),
                    cps::done(move |r: Result<(), String>| async move {
                        done(match r {
                            Ok(()) => json!({"forgotten": name}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::NOT_FOUND, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
            Call::Prefer(a) => {
                crate::kern::saved::prefer(
                    host,
                    a.name.as_deref(),
                    cps::done(move |r: Result<Option<String>, String>| async move {
                        done(match r {
                            Ok(pr) => json!({"preferred": pr}),
                            Err(e) => fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, e),
                        })
                        .await;
                    }),
                )
                .await;
            }
        }
    }
}

#[async_trait]
impl Handler for SetupBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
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

    async fn handle(&self, _agent_id: &AgentId, call: Self::Call, kernel: &Arc<Kernel>) -> Result<Reply, BundleError> {
        if let verbs::Call::Reflect(_) = call {
            return Ok(Some(json!({
                "handler_module": HANDLER_MODULE,
                "sentence": MAN,
            })));
        }
        let Some(host) = Self::host(kernel) else {
            return Ok(Some(fantastic_kernel::refusal(fantastic_kernel::refusal::BAD_ARG, "setup: the kernel has no root")));
        };
        // the verb answers from its calls: its settle is deferred (#795), the identity of
        // this dispatch captured once for the chain
        let by = By::here();
        Ok(Some(crate::kern::cps::reply_later(kernel, |done| async move { Self::run(&host, call, &by, done).await }).await))
    }
}

/// An AI agent's handler and record fields — refused for any other agent.
fn ai_record(host: &Host, id: &str) -> Result<(String, serde_json::Map<String, Value>), String> {
    let a = host.kernel.resolve_target(id).ok_or_else(|| format!("no agent {id:?}"))?;
    let rec = a.record();
    let handler = rec.handler_module.clone().ok_or_else(|| format!("{id:?} has no handler"))?;
    if !crate::kern::setup::backends(host).iter().any(|b| b.module == handler) {
        return Err(format!("{id:?} is not an AI agent ({handler})"));
    }
    Ok((handler, rec.meta.clone()))
}

/// Delete every `setup` agent a previous run left behind: it lives only while a
/// page is open, and is never hydrated. Each delete is a call (#795); a refusal is let go.
pub async fn sweep(host: &Host) {
    let stale: Vec<String> = host
        .kernel
        .agent_ids()
        .into_iter()
        .filter_map(|aid| host.kernel.resolve_target(aid.as_str()))
        .filter(|e| e.record().handler_module.as_deref() == Some(HANDLER_MODULE))
        .map(|e| e.id.0.clone())
        .collect();
    for id in stale {
        host.operator_then("kernel", json!({"type": "delete_agent", "id": id}), |_| async {}).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One call through the agent's entry, on a kernel with no root: the declared verbs
    /// check it before any handler runs.
    async fn ask(payload: Value) -> Value {
        let kernel = Arc::new(Kernel::new());
        fantastic_kernel::test_support::register(&kernel, fantastic_kernel::Agent::new(
            AgentId::from("setup"),
            None,
            None,
            Default::default(),
            std::path::PathBuf::new(),
            false,
        ));
        fantastic_kernel::Bundle::handle_binary(&SetupBundle, &AgentId::from("setup"), Arc::new(payload), None, &kernel)
            .await
            .unwrap()
            .0
            .unwrap_or(Value::Null)
    }

    fn why(r: &Value) -> (Option<&str>, Option<&str>) {
        (r["reason"].as_str(), r["arg"].as_str())
    }

    #[tokio::test]
    async fn every_verb_is_checked_by_its_declaration() {
        let r = ask(json!({"type": "zzz_nope"})).await;
        assert_eq!(r["reason"], "unhandled", "{r}");
        for v in verbs::VERBS.iter().map(|v| v.name).chain(["reflect"]) {
            assert!(r["error"].as_str().unwrap().contains(v), "{v} in {r}");
        }
        for v in verbs::VERBS {
            let r = ask(json!({"type": v.name, "zzz_unknown": 1})).await;
            assert_eq!(why(&r), (Some("bad_arg"), Some("zzz_unknown")), "{}: {r}", v.name);
            let required: Vec<String> =
                fantastic_kernel::verbs::args(v.schema()).into_iter().filter(|a| a.required).map(|a| a.name).collect();
            if !required.is_empty() {
                let r = ask(json!({"type": v.name})).await;
                assert_eq!(r["reason"], "missing_arg", "{}: {r}", v.name);
                assert!(required.iter().any(|n| r["arg"] == json!(n)), "{}: {r}", v.name);
            }
        }
        // wrongly typed, never coerced
        for (p, arg) in [
            (json!({"type": "ai_settings", "id": 3}), "id"),
            (json!({"type": "configure_ai", "id": "a", "fields": ["x"]}), "fields"),
            (json!({"type": "write_ai", "id": "a", "handler": "vllm_backend.tools", "may_call": "x"}), "may_call"),
            (json!({"type": "write_ai", "id": "  ", "handler": "vllm_backend.tools"}), "id"),
            (json!({"type": "set_key_mode", "mode": "plaintext"}), "mode"),
            (json!({"type": "forget", "name": 3}), "name"),
            (json!({"type": "prefer", "name": ""}), "name"),
        ] {
            let r = ask(p.clone()).await;
            assert_eq!(r["reason"], "bad_arg", "{p}: {r}");
            assert_eq!(r["arg"], json!(arg), "{p}: {r}");
        }
        // an empty required text is a wrong value
        let r = ask(json!({"type": "store_key", "module": "m", "endpoint": "e", "secret": ""})).await;
        assert_eq!(why(&r), (Some("bad_arg"), Some("secret")), "{r}");
        // the one answer needing no host: reflect
        let r = ask(json!({"type": "reflect"})).await;
        assert_eq!(r["handler_module"], HANDLER_MODULE, "{r}");
    }
}
