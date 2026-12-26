//! THE BLOB CHANNEL — an agent's sidecars, persisted THROUGH the loader.
//!
//! A dumb BYTE authority: no data semantics — the caller owns its format. What
//! the consumer gets is that it never computes a path and never wires a provider
//! of its own; it names ITSELF and a filename, and the loader puts the bytes at
//! `agents/<agent_id>/<name>` in whatever store is discovered.
//!
//! No store wired ⇒ an ERROR, not RAM. The tree's auto-flush law says "no
//! provider, no persistence"; a sidecar verb that silently succeeded into
//! nowhere would be the opposite of that — the caller believes it saved.

use crate::agent::{Agent, AgentId};
use crate::bundle::BundleError;
use crate::kernel::Kernel;
use serde_json::{json, Value};
use std::sync::Arc;

/// Files the KERNEL manages. A sidecar may not overwrite them.
const RESERVED_BLOB_NAMES: [&str; 2] = [
    crate::persistence::RECORD_FILE,
    crate::persistence::ORDER_FILE,
];

/// Is `name` a file the kernel manages? A sidecar may not overwrite it (a sidecar
/// that could rewrite `agent.yaml` would let a consumer edit its own record, grants
/// included, through a byte channel). The name's shape (one bare filename) is the
/// verb declaration's pattern; this is the one rule that needs the reserved list.
fn reserved_name(name: &str) -> bool {
    RESERVED_BLOB_NAMES.contains(&name.to_lowercase().as_str())
}

/// Store-relative dir for an agent's sidecars — `agents/<id>`, or `""` for the
/// loader itself — relative to THE ADDRESSED LOADER's root.
/// Prefers the LIVE agent's own `root_path`; a
/// record that is no longer (or not yet) live resolves by walking its parent
/// chain under that loader.
///
/// A WALK THAT REFUSES RAISES. The path walk catches nothing, so an entry
/// that escapes the loader's
/// root fails the verb (`ValueError: fs: path '<rel>' escapes root`, settled
/// `failed`) — it is not a reply the handler composed.
fn blob_reldir(kernel: &Arc<Kernel>, loader: &Agent, aid: &str) -> Result<String, BundleError> {
    let abs = match kernel.agents.get(&AgentId::from(aid)) {
        Some(agent) => agent.root_path.clone(),
        None => super::RecordPlaces::new(
            kernel,
            super::loader_dir(kernel, loader).map_err(|e| -> BundleError {
                crate::refusal::text(
                    "raised",
                    &[("class", "RuntimeError"), ("message", &e.to_string())],
                )
                .into()
            })?,
            super::loader_children(loader),
            loader.id.0.clone(),
        )
        .resolve(aid, None)
        .map_err(|e| -> BundleError {
            // A clamp refusal is a `ValueError`; the cwd's `OSError` leads with
            // `[Errno N]`, and its class follows from the errno.
            let class = e
                .strip_prefix("[Errno ")
                .and_then(|r| r.split(']').next())
                .and_then(|n| n.parse::<i32>().ok())
                .map_or("ValueError", fantastic_bundle::os_error_class);
            crate::refusal::text("raised", &[("class", class), ("message", &e.to_string())]).into()
        })?,
    };
    Ok(super::loader_reldir(kernel, loader, &abs))
}

/// Shared preamble: the path rules, then the store, then the path.
///
/// `Ok(Err(reply))` = the bare `{error}` the verb answers with; `Err` = the walk
/// RAISED ([`blob_reldir`]).
fn resolve(
    kernel: &Arc<Kernel>,
    loader: &Agent,
    verb: &str,
    aid: &str,
    name: &str,
) -> Result<Result<(AgentId, String), Value>, BundleError> {
    if reserved_name(name) {
        return Ok(Err(crate::refusal::bad(
            verb,
            "name",
            &crate::refusal::text("blob.name.want", &[]),
        )));
    }
    // THE ADDRESSED LOADER's store, never another's.
    let Some(store) = super::find_store_for(kernel, loader) else {
        return Ok(Err(crate::refusal::refusal(
            crate::refusal::NOT_FOUND,
            crate::refusal::text("blob.no_store", &[("verb", verb)]),
        )));
    };
    let reldir = blob_reldir(kernel, loader, aid)?;
    let path = if reldir.is_empty() {
        name.to_string()
    } else {
        format!("{reldir}/{name}")
    };
    Ok(Ok((store, path)))
}

/// `persist_blob` — whole-file write of one sidecar, through `loader`'s store.
///
/// # Errors
/// The walk to a record that is not live RAISED ([`blob_reldir`]).
pub async fn persist_blob(
    kernel: &Arc<Kernel>,
    loader: &Agent,
    agent_id: &str,
    name: &str,
    content: &str,
) -> Result<Value, BundleError> {
    let (store, path) = match resolve(kernel, loader, "persist_blob", agent_id, name)? {
        Ok(v) => v,
        Err(e) => return Ok(e),
    };
    // The loader writing to its OWN named store is persistence bookkeeping —
    // a side effect of this already-authorized verb, not the loader reaching out
    // as an agent — so the store's handler runs directly, like create_agent's boot.
    let reply = super::store_write(
        kernel,
        &store,
        json!({"type": "write_stream", "path": path, "bytes": null, "truncate": true}),
        content.as_bytes().to_vec(),
    )
    .await;
    if let Some(e) = crate::refusal::error_text(&reply) {
        let mut out = json!({
            "error": crate::refusal::text("persist_blob.refused", &[("e", &e)]),
        });
        // Carry the provider's own machine fields through — a gate denial on the
        // store must not be relabelled, and each is copied only when truthy.
        for k in ["reason", "hint"] {
            if let Some(v) = reply
                .get(k)
                .filter(|v| !v.is_null() && v.as_str() != Some(""))
            {
                out[k] = v.clone();
            }
        }
        return Ok(out);
    }
    Ok(json!({
        "ok": true,
        "name": name,
        "size": reply.get("size").cloned().unwrap_or(Value::Null),
    }))
}

/// Decode a sidecar STRICTLY. `errors="replace"` turned a non-text file into
/// U+FFFD mojibake and handed it back as `content` — the caller could not tell a
/// corrupt read from a real one. A sidecar is text by contract; anything else is
/// a refusal naming the byte.
fn decoded_blob(name: &Value, raw: Vec<u8>) -> Value {
    match String::from_utf8(raw) {
        Ok(text) => json!({ "name": name, "content": text }),
        Err(e) => json!({
            "error": crate::refusal::text(
                "load_blob.not_utf8",
                &[("name", &name.to_string()), ("at", &e.utf8_error().valid_up_to().to_string())],
            ),
            "reason": "bad_encoding",
            "name": name,
            "content": Value::Null,
        }),
    }
}

/// `load_blob` — read one sidecar back.
///
/// `content: null` when the file is absent (the store's `not_found`): a never-written
/// sidecar reads empty rather than erroring, because "nothing saved yet" is the normal
/// first state. Any other read the store refuses is that refusal, never `null`.
///
/// PUMPED TO EOF. `read_stream` is a CHUNK verb, so a single call returns a
/// PREFIX of any larger sidecar; returning that prefix is data loss dressed as a
/// successful load. A store that reports no forward progress is said, not spun on,
/// and a read the store refuses past the first chunk is that refusal
/// (`load_blob: <its error>`, with its `reason` and `hint`), a missing file included.
///
/// # Errors
/// The walk to a record that is not live RAISED ([`blob_reldir`]).
pub async fn load_blob(
    kernel: &Arc<Kernel>,
    loader: &Agent,
    agent_id: &str,
    name: &str,
) -> Result<Value, BundleError> {
    let (store, path) = match resolve(kernel, loader, "load_blob", agent_id, name)? {
        Ok(v) => v,
        Err(e) => return Ok(e),
    };
    let name = Value::String(name.to_string());
    let mut chunks: Vec<u8> = Vec::new();
    let mut offset: u64 = 0;
    let mut last;
    loop {
        let (reply, body) = super::store_read(
            kernel,
            &store,
            json!({"type": "read_stream", "path": path, "offset": offset}),
        )
        .await;
        last = reply.clone();
        if reply.get("error").is_some() {
            break;
        }
        if let Some(b) = body {
            chunks.extend_from_slice(&b);
        }
        if reply.get("eof").and_then(Value::as_bool).unwrap_or(false) {
            return Ok(decoded_blob(&name, chunks));
        }
        match reply.get("next_offset").and_then(Value::as_u64) {
            Some(n) if n > offset => offset = n,
            _ => {
                return Ok(json!({
                    "error": crate::refusal::text(
                        "load_blob.stalled",
                        &[("name", &name.to_string()), ("offset", &offset.to_string())],
                    ),
                    "name": name,
                    "content": Value::Null,
                }))
            }
        }
    }
    // The store refused a read (`last`). A file that is not there is the one refusal
    // that is no failure, and only as the first read's answer: past the first chunk
    // the part that was read is not the sidecar.
    let reason = last.get("reason").and_then(Value::as_str);
    if chunks.is_empty() && reason == Some(crate::refusal::NOT_FOUND) {
        return Ok(json!({ "name": name, "content": Value::Null }));
    }
    let e = crate::refusal::error_text(&last)
        .or_else(|| reason.filter(|r| !r.is_empty()).map(str::to_string))
        .unwrap_or_else(|| crate::refusal::text("load_blob.refused.default", &[]));
    let mut out = json!({
        "error": crate::refusal::text("load_blob.refused", &[("e", &e)]),
    });
    // the store's own machine fields, each copied only when it says something
    for k in ["reason", "hint"] {
        if let Some(v) = last
            .get(k)
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
        {
            out[k] = v.clone();
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "blob/tests.rs"]
mod tests;
