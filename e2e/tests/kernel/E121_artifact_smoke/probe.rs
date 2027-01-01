//! kernel/artifact_smoke — the PACKAGED kernel boots and describes itself. NO MODEL.
//!
//! Why whole product: the packaged artifact is run as an OS process: the one-shot `reflect` in an empty directory and the boot, with exit codes and the operator's reflect after the stop.
//!
//! On the packaged rust artifact:
//!
//!   1. ONE-SHOT IN AN EMPTY DIR: `<artifact> reflect` in a fresh empty directory
//!      exits 0 and prints the root reflect (`id: kernel_state`, `runtime: RUNTIME`);
//!   2. BOOTED (the driver's seed, every call over `web_rest`): the root's runtime
//!      frame is the operator's — `rest`'s root reflect carries none of `runtime`,
//!      `env`, `version`, `peers`, `guid`; after the stop the operator's one-shot
//!      `<artifact> reflect` on the same directory carries the documented keys
//!      (`runtime → env → version`, `peers`, `persistence {provider}` naming the
//!      seeded record store, a minted `guid`, `tree` nesting `web` and `records`) and
//!      nothing that says how to call (`emits`, `cancel`, `kernel_verbs`);
//!   5. THE KERNEL VERBS: the operator's one-shot `kernel reflect part=docs` lists
//!      the ten; `rest` (a `call: [reflect]` line on the root, a `create` line on
//!      its own tree) sees in its own `reflect kernel part=docs` exactly the tree
//!      verbs that `create` line gives (`TREE_VERBS`) and none of the others;
//!   6. `reflect rest bundles: "all"` (the leg's own tree: the whole catalog) lists
//!      the shipped bundle kinds, each with its `handler_module` (an AI backend kind
//!      with its record `schema`); one instance of EVERY listed kind is created under
//!      `rest` from its schema's required fields, and its `reflect part=docs` gives a
//!      oneliner for every verb it declares, `reflect` included (a kind that cannot
//!      be instantiated is named in `NO_INSTANCE` with its reason, catalog row only).
//!
//!   7. THE EXPECTED LIST (#779):
//!      the kind set, each kind's docs
//!      verbs and its schema field names equal the constant `EXPECTED`.

use fantastic_e2e::host::{ensure_runtime, free_port, runtime, HostKernel, KernelSpec};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::value::truthy;
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "artifact_smoke", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// The distilled root reflect, as the operator sees it.
const ROOT_KEYS: [&str; 12] = [
    "id", "sentence", "parent_id", "handler_module", "display_name", "runtime", "peers", "env", "version",
    "persistence", "guid", "tree",
];
/// The root's runtime frame: the operator's only.
const OPERATOR_FRAME: [&str; 5] = ["runtime", "env", "version", "peers", "guid"];
/// A reflect says what an agent IS, never how to call it.
const NEVER_ON_REFLECT: [&str; 4] = ["emits", "cancel", "more", "kernel_verbs"];
/// The kernel verbs, exactly ten.
const KERNEL_VERBS: [&str; 10] = [
    "create_agent", "update_agent", "delete_agent", "ps", "ledger", "ack_deadletter", "kernel_start", "cancel",
    "shutdown_agents", "kernel_stop",
];
/// The root's tree verbs: a viewer holding a `create` line sees them in the root's docs.
const TREE_VERBS: [&str; 3] = ["create_agent", "update_agent", "delete_agent"];
/// Kinds whose instance cannot be created under `rest`: kind → reason.
const NO_INSTANCE: [(&str, &str); 2] = [
    ("kernel_state", "the root loader: one per kernel, never a child"),
    ("py_agent", "a base, not an agent"),
];

/// The shipped kinds the artifact is expected to describe, each with its docs verbs and its
/// record-schema field names:
/// a kind added, dropped or reshaped is a finding to be decided, then written here.
#[rustfmt::skip]
const EXPECTED: &[(&str, &[&str], &[&str])] = &[
    ("ai_chat", &["boot", "cache_usage", "context_clear", "context_fold", "context_forget", "context_recall", "context_status", "embed", "fork_points", "grep", "history", "inquiry", "inquiries", "mark", "pause", "recall", "reflect", "resume", "rows", "send", "setup", "status", "stop", "subagent", "unembed", "unwatch", "watch"],
     &["cache_primer_until", "caching", "call_form", "context_async", "context_strategy", "context_titles", "context_window", "empty_retries", "file_bridge_id", "fold_threshold", "image_max_bytes", "image_max_pixels", "line_summaries", "model", "output_reserve", "post_system_prompt", "pre_system_prompt", "provider_capabilities", "provider_id", "recent_n", "render_cache_bytes", "repeat_check", "setup_aibackend_id", "summary_retries", "summary_tokens", "system_prompt", "system_prompt_file", "transport_retries", "ui"]),
    ("anthropic_backend", &["boot", "capabilities", "complete", "models", "reflect", "set_default_model", "usage"],
     &["caching", "context_window", "credentials", "effort", "endpoint", "file_bridge_id", "frequency_penalty", "long_context_tokens", "max_tokens", "memory_store_id", "min_p", "model", "models", "no_repeat_ngram_size", "presence_penalty", "price_cache_write_1h_per_mtok", "price_input_long_per_mtok", "price_output_long_per_mtok", "prices", "repetition_penalty", "seed", "stop", "stream_idle_seconds", "temperature", "thinking_display", "top_k", "top_p", "usage_log"]),
    ("credential_store", &["forget", "get", "list", "reflect", "set"],
     &["backend", "file", "keychain_namespace", "refs"]),
    ("exec_bridge", &["ack", "clear", "connector", "declare_verbs", "grep", "interrupt", "monitor", "monitors", "output", "paste_image", "reflect", "resize", "run", "shutdown", "start", "status", "stop", "tail", "unmonitor", "write"],
     &["allowed", "cwd", "env", "inherit_env", "last_cmd", "shell"]),
    ("file_bridge", &["append", "delete", "edit", "list", "mkdir", "open_view", "pump", "read", "read_stream", "reflect", "rename", "undo", "unwatch_path", "watch_path", "write", "write_stream"],
     &["allow", "bridge", "path", "readonly", "root", "view"]),
    ("mail", &["answer_inquiry", "fetch", "inquiries", "list", "mark", "reflect", "send"],
     &["credentials", "imap", "mailboxes", "open_inquiries", "send_allow", "smtp"]),
    ("mcp_client", &["boot", "reflect"],
     &["credentials", "url"]),
    ("ollama_backend", &["boot", "capabilities", "complete", "models", "reflect", "set_default_model", "usage"],
     &["caching", "context_window", "credentials", "effort", "endpoint", "frequency_penalty", "max_tokens", "memory_store_id", "min_p", "model", "models", "no_repeat_ngram_size", "num_ctx", "presence_penalty", "prices", "repetition_penalty", "seed", "stop", "stream_idle_seconds", "temperature", "top_k", "top_p"]),
    ("openai_backend", &["boot", "capabilities", "complete", "models", "reflect", "set_default_model", "usage"],
     &["caching", "context_window", "credentials", "effort", "endpoint", "frequency_penalty", "max_tokens", "memory_store_id", "min_p", "model", "models", "no_repeat_ngram_size", "presence_penalty", "prices", "repetition_penalty", "seed", "stop", "stream_idle_seconds", "temperature", "top_k", "top_p"]),
    ("ram_store", &["append", "copy", "dump", "get_bytes", "inject", "prune", "put_bytes", "read", "reflect", "search"],
     &[]),
    ("relay_connector", &["boot", "forward", "list_peers", "reconnect", "reflect", "set_identity", "shutdown", "unwatch_directory", "unwatch_remote", "watch_directory", "watch_remote"],
     &["credentials", "exposes", "guid", "heartbeat", "partner_guid", "reconnect", "relay_url", "role", "transport"]),
    ("responses_backend", &["boot", "capabilities", "complete", "models", "reflect", "set_default_model", "usage"],
     &["caching", "context_window", "credentials", "effort", "endpoint", "frequency_penalty", "max_tokens", "memory_store_id", "min_p", "model", "models", "no_repeat_ngram_size", "presence_penalty", "prices", "repetition_penalty", "sampling", "seed", "stop", "stream_idle_seconds", "temperature", "top_k", "top_p"]),
    ("scheduler", &["boot", "history", "list", "pause", "reflect", "resume", "schedule", "shutdown", "tick_now", "unschedule"],
     &["paused"]),
    ("sqlite_store", &["append", "boot", "copy", "dump", "get_bytes", "inject", "prune", "put_bytes", "query", "read", "reflect", "search"],
     &["path", "query_allow", "synchronous"]),
    ("static_loader", &["boot", "reflect"],
     &["manifest"]),
    ("vllm_backend", &["boot", "capabilities", "complete", "models", "reflect", "set_default_model", "usage"],
     &["caching", "connect_timeout", "context_window", "credentials", "effort", "endpoint", "frequency_penalty", "kv_overflow", "kv_slots", "kv_ttl", "max_tokens", "memory_store_id", "metrics_url", "min_p", "model", "models", "no_repeat_ngram_size", "presence_penalty", "prices", "read_timeout", "repetition_penalty", "seed", "server_dialect", "stop", "stream_idle_seconds", "temperature", "top_k", "top_p"]),
    ("web", &["boot", "fetch_file", "mount", "reflect", "request", "shutdown", "stop", "unmount"],
     &["allowed_origins", "bind", "credential_store_id", "host", "port", "request_allow"]),
    ("web_rest", &["get_routes", "inbound_call", "reflect"],
     &[]),
    ("web_ws", &["get_routes", "inbound_call", "inbound_emit", "inbound_state_subscribe", "inbound_watch", "reflect"],
     &["route"]),
    ("ws_bridge", &["boot", "forward", "reconnect", "reflect", "shutdown", "unwatch_remote", "watch_remote"],
     &["host", "peer_id", "port", "transport"]),
];
/// Kinds that only appear as catalog rows (see `NO_INSTANCE`).
const CATALOG_ONLY: [&str; 2] = ["kernel_state", "py_agent"];

/// Minimal record values per kind, beyond what `minimal()` derives from the schema.
fn minimal_for(kind: &str) -> Value {
    match kind {
        "file_bridge" => json!({"root": ".", "allow": ["."]}),
        "sqlite_store" => json!({"path": "smoke.sqlite"}),
        "web" => json!({"port": "{port}"}),
        "anthropic_backend" => json!({"endpoint": "http://127.0.0.1:9/v1/messages", "context_window": 8192}),
        "responses_backend" => json!({"credentials": {"store": "creds", "ref": "responses"}}),
        "vllm_backend" => json!({"endpoint": "http://127.0.0.1:9/v1", "kv_slots": 1}),
        _ => json!({}),
    }
}

/// `<artifact> [args…]` → (exit code, parsed reply, raw); in a fresh empty dir when `cwd` is None.
async fn one_shot(spec: &KernelSpec, cwd: Option<&Path>, args: &[&str]) -> Result<(i32, Option<Value>, String)> {
    let tmp = if cwd.is_none() { Some(oslayer::mkdtemp("e2e-artifact-empty-")?) } else { None };
    let d = cwd.or(tmp.as_deref()).expect("a dir");
    let args: Vec<&str> = if args.is_empty() { vec!["reflect"] } else { args.to_vec() };
    let mut cmd = tokio::process::Command::new(&spec.cmd[0]);
    cmd.args(&spec.cmd[1..]).args(&args).current_dir(d).envs(spec.env.iter().map(|(a, b)| (a, b))).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(120), cmd.output()).await;
    if let Some(t) = &tmp {
        let _ = std::fs::remove_dir_all(t);
    }
    let out = out.map_err(|_| "one-shot: no exit in 120 s")??;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let code = out.status.code().unwrap_or(-1);
    Ok(match serde_json::from_str::<Value>(&stdout) {
        Ok(v) => (code, Some(v), stdout),
        Err(_) => {
            let all = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
            let tail: String = all.chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
            (code, None, tail)
        }
    })
}

fn tail(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

fn field_list(entry: &Value) -> Vec<Value> {
    entry["schema"]["fields"].as_array().cloned().unwrap_or_default()
}

/// The record fields for one instance of `kind`.
fn minimal(kind: &str, entry: &Value) -> Result<Value> {
    let mut out = serde_json::Map::new();
    for (k, v) in minimal_for(kind).as_object().cloned().unwrap_or_default() {
        out.insert(k, if v == "{port}" { json!(free_port()?) } else { v });
    }
    for f in field_list(entry) {
        let (Some(name), true) = (f["name"].as_str(), f.is_object() && truthy(&f["required"])) else { continue };
        if out.contains_key(name) {
            continue;
        }
        let full = f["type"].as_str().unwrap_or("string").to_string();
        let ty = full.split_whitespace().next().unwrap_or("").to_lowercase();
        let v = if f.get("default").is_some() {
            f["default"].clone()
        } else if ty.starts_with('\'') {
            json!(ty.split('\'').nth(1).unwrap_or(""))
        } else if full.contains("https?://") {
            json!("http://127.0.0.1:9/")
        } else {
            match ty.as_str() {
                "integer" | "int" | "number" => json!(1),
                "boolean" | "bool" => json!(false),
                "array" | "list" => json!([]),
                "object" | "map" => json!({}),
                _ => json!("x"),
            }
        };
        out.insert(name.to_string(), v);
    }
    Ok(Value::Object(out))
}

async fn operator_checks(spec: &KernelSpec, work: &Path, name: &str, c: &mut Checks) -> Result<()> {
    let (code, rf, raw) = one_shot(spec, Some(work), &["reflect"]).await?;
    let has_rf = rf.is_some();
    let rf = rf.filter(Value::is_object).unwrap_or(json!({}));
    let ks = keys(&rf);
    let missing: Vec<&str> = ROOT_KEYS.iter().copied().filter(|k| !ks.contains(*k)).collect();
    c.need(code == 0 && missing.is_empty(),
           format!("the operator's root reflect has the documented keys; exit {code}, missing {missing:?}{}",
                   if rf.as_object().is_some_and(|m| !m.is_empty()) { String::new() } else { format!(" raw={:?}", tail(&raw, 200)) }));
    let _ = has_rf;
    let never: Vec<&str> = NEVER_ON_REFLECT.iter().copied().filter(|k| ks.contains(*k)).collect();
    c.need(never.is_empty(), format!("no how-to-call keys on reflect: {never:?}"));
    let order: Vec<&String> = rf.as_object().into_iter().flat_map(|m| m.keys()).filter(|k| ["runtime", "env", "version"].contains(&k.as_str())).collect();
    c.need(order == ["runtime", "env", "version"], format!("key order runtime → env → version: {order:?}"));
    c.need(rf["runtime"] == name, format!("runtime = {name}: {}", rf["runtime"]));
    let want_env = fantastic_e2e::probe::knob("FANTASTIC_ENV").unwrap_or_else(|| "host".into());
    c.need(rf["env"] == want_env.as_str(), format!("env from $FANTASTIC_ENV (default host): {}", rf["env"]));
    let want_ver = fantastic_e2e::probe::knob("FANTASTIC_VERSION").map_or(Value::Null, Value::from);
    c.need(rf["version"] == want_ver, format!("version from $FANTASTIC_VERSION (default null): {}", rf["version"]));
    c.need(rf["persistence"] == json!({"provider": "records"}), format!("persistence names the seeded record store: {}", rf["persistence"]));
    c.need(rf["guid"].as_str().is_some_and(|g| g.len() >= 16), format!("a guid minted at boot: {}", rf["guid"]));
    c.need(rf["peers"] == json!([]), format!("no peers: {}", rf["peers"]));
    let tree_ids: BTreeSet<&str> = rf["tree"]["children"].as_array().into_iter().flatten().filter_map(|k| k["id"].as_str()).collect();
    c.need(tree_ids.contains("web") && tree_ids.contains("records"), format!("tree nests the seeded children: {tree_ids:?}"));
    let (code, dk, raw) = one_shot(spec, Some(work), &["kernel", "reflect", "part=docs"]).await?;
    let kv = keys(&dk.clone().unwrap_or(json!({}))["verbs"]);
    let missing: Vec<&str> = KERNEL_VERBS.iter().copied().filter(|k| !kv.contains(*k)).collect();
    c.need(code == 0 && missing.is_empty(),
           format!("the operator's `kernel reflect part=docs` lists the kernel verbs; exit {code}, missing {missing:?}{}",
                   if dk.is_some() { String::new() } else { format!(" raw={:?}", tail(&raw, 200)) }));
    Ok(())
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let mut c = Checks::new();

    // 1 · one-shot in an empty dir
    let (code, rep, raw) = one_shot(&spec, None, &[]).await?;
    let id = rep.as_ref().map(|r| r["id"].clone());
    let rt = rep.as_ref().map(|r| r["runtime"].clone());
    c.need(code == 0 && rep.as_ref().is_some_and(Value::is_object) && id == Some(json!("kernel_state")) && rt == Some(json!(name)),
           format!("one-shot `reflect` in an empty dir: exit {code}, id={} runtime={}{}",
                   id.as_ref().map_or("None".into(), ToString::to_string), rt.as_ref().map_or("None".into(), ToString::to_string),
                   if rep.is_some() { String::new() } else { format!(" raw={:?}", tail(&raw, 200)) }));

    let work = oslayer::mkdtemp("e2e-artifact-smoke-")?;
    let mut hk = HostKernel::boot(&spec, &work).await?;
    let r = steps(&mut hk, &spec, &work, &name, &mut c).await;
    hk.close().await;
    let _ = std::fs::remove_dir_all(&work);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(hk: &mut HostKernel, spec: &KernelSpec, work: &Path, name: &str, c: &mut Checks) -> Result<()> {
    let root = hk.root_id.clone();
    // 2 · rest's root reflect: no operator frame
    let rf = hk.send(&root, json!({"type": "reflect"})).await?;
    let ks = keys(&rf);
    let frame: Vec<&str> = OPERATOR_FRAME.iter().copied().filter(|k| ks.contains(*k)).collect();
    c.need(rf["id"] == root.as_str() && frame.is_empty(), format!("rest's root reflect carries none of the operator frame: {frame:?}"));

    // 5 · rest's view of the kernel verbs
    let rk = hk.send("kernel", json!({"type": "reflect", "part": "docs"})).await?;
    let rkv = keys(&rk["verbs"]);
    let seen: BTreeSet<&str> = KERNEL_VERBS.iter().copied().filter(|k| rkv.contains(*k)).collect();
    // the tree verbs its `create` line gives, `ps`, which its line on the root holds (#1295), and
    // what serves its own calls, which needs no line
    let want: BTreeSet<&str> = TREE_VERBS.iter().copied().chain(["ps", "ledger", "ack_deadletter", "cancel"]).collect();
    c.need(seen == want, format!("rest's reflect kernel part=docs lists exactly the tree verbs its `create` line gives, the `ps` its root line holds and the three for its own calls: {seen:?} of {rkv:?}, want {want:?}"));

    // 6 · the shipped catalog, and every kind's docs on an instance
    let r = hk.send("rest", json!({"type": "reflect", "bundles": "all", "tree": "none"})).await?;
    let cat: BTreeMap<String, Value> = r["bundles"].as_array().into_iter().flatten().filter(|b| b.is_object())
        .map(|b| (b["name"].as_str().unwrap_or("None").to_string(), b.clone())).collect();
    println!("     {name} ships {} kinds: {:?}", cat.len(), cat.keys().collect::<Vec<_>>());
    let odd: Vec<(&String, &Value)> = cat.iter().filter(|(k, e)| e["handler_module"] != format!("{k}.tools").as_str()).map(|(k, e)| (k, &e["handler_module"])).collect();
    c.need(!cat.is_empty() && odd.is_empty(), format!("each kind names its handler_module: {odd:?}"));
    let backends: Vec<&String> = cat.keys().filter(|k| k.ends_with("_backend")).collect();
    c.need(!backends.is_empty() && backends.iter().all(|k| cat[*k]["schema"].is_object()),
           format!("each AI backend kind carries a schema: {:?}", backends.iter().map(|k| (k, cat[*k]["schema"].is_object())).collect::<Vec<_>>()));
    let mut undoc: Vec<(String, String)> = vec![];
    let mut uncreated: Vec<(String, String)> = vec![];
    let (mut unexpected, mut verb_diff, mut field_diff): (Vec<String>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
    for (k, e) in &cat {
        if let Some((_, why)) = NO_INSTANCE.iter().find(|(n, _)| n == k) {
            c.need(e["handler_module"] == format!("{k}.tools").as_str(), format!("{k}: catalog row only ({why})"));
            continue;
        }
        let iid = format!("smoke_{k}");
        let mut meta = json!({"type": "create_agent", "parent_id": "rest", "id": iid, "handler_module": e["handler_module"]});
        meta.as_object_mut().expect("a map").extend(minimal(k, e)?.as_object().cloned().unwrap_or_default());
        let made = hk.send(&root, meta).await?;
        if made["id"] != iid.as_str() {
            uncreated.push((k.clone(), fantastic_e2e::value::cut(&made.data.to_string(), 160)));
            continue;
        }
        let d = hk.send(&iid, json!({"type": "reflect", "part": "docs"})).await?;
        let ok = !truthy(&d["error"]) && d["verbs"].as_object().is_some_and(|v| {
            v.contains_key("reflect") && v.values().all(|x| x.as_str().is_some_and(|s| !s.trim().is_empty()))
        });
        let seen_verbs: BTreeSet<String> = d["verbs"].as_object().map(|v| v.keys().cloned().collect()).unwrap_or_default();
        let seen_fields: BTreeSet<String> = field_list(e).iter().filter_map(|f| f["name"].as_str().map(str::to_string)).collect();
        match EXPECTED.iter().find(|(n, _, _)| n == k) {
            None => unexpected.push(k.clone()),
            Some((_, v, f)) => {
                let (wv, wf): (BTreeSet<String>, BTreeSet<String>) =
                    (v.iter().map(|s| (*s).to_string()).collect(), f.iter().map(|s| (*s).to_string()).collect());
                if wv != seen_verbs {
                    verb_diff.push(format!("{k}: missing {:?}, extra {:?}", wv.difference(&seen_verbs).collect::<Vec<_>>(), seen_verbs.difference(&wv).collect::<Vec<_>>()));
                }
                if wf != seen_fields {
                    field_diff.push(format!("{k}: missing {:?}, extra {:?}", wf.difference(&seen_fields).collect::<Vec<_>>(), seen_fields.difference(&wf).collect::<Vec<_>>()));
                }
            }
        }
        if !ok {
            undoc.push((k.clone(), fantastic_e2e::value::cut(&d.data.to_string(), 160)));
        }
    }
    c.need(uncreated.is_empty(), format!("one instance of every kind not in NO_INSTANCE is created: {uncreated:?}"));
    c.need(undoc.is_empty(), format!("reflect <instance> part=docs gives a oneliner for every verb: {undoc:?}"));

    let want_kinds: BTreeSet<String> = EXPECTED.iter().map(|(n, _, _)| (*n).to_string()).chain(CATALOG_ONLY.iter().map(|s| (*s).to_string())).collect();
    let have: BTreeSet<String> = cat.keys().cloned().collect();
    c.need(have == want_kinds, format!("the kind set is the expected list: only here {:?}, missing {:?}",
                                       have.difference(&want_kinds).collect::<Vec<_>>(), want_kinds.difference(&have).collect::<Vec<_>>()));
    c.need(unexpected.is_empty() && verb_diff.is_empty(), format!("per kind, the expected docs verbs: {}", fantastic_e2e::value::cut(&verb_diff.join("; "), 600)));
    c.need(field_diff.is_empty(), format!("per kind, the expected schema fields: {}", fantastic_e2e::value::cut(&field_diff.join("; "), 600)));

    // 2 + 5 · the operator's view, after the stop (one-shots take the lock)
    hk.close().await;
    operator_checks(spec, work, name, c).await
}
