//! The stores every e2e kernel is seeded with, reached the same way on every run.
//!
//! * `memory` — the kernel's MEMORY STORE, a `ram_store` the root names
//!   (`memory_store_id`); its rows are keyed by WHO writes them.
//! * `creds` — the CREDENTIAL STORE, `env` backend: no backend reads a key from the
//!   environment; the STORE reads the variable the run exports, one ref per keyed
//!   plug, bound to the host of that plug's endpoint. A key user holds
//!   `creds: {call: [get]}` in its own `can`.

use serde_json::{json, Map, Value};

/// The one memory store id every e2e kernel carries.
pub const MEMORY: &str = "memory";
/// The one credential store id every e2e kernel carries.
pub const CREDS: &str = "creds";

/// Per keyed plug: `(ref, the env var the store reads, the env var naming the
/// plug's endpoint)`. The ref IS the plug name.
pub const KEYED: [(&str, &str, &str); 4] = [
    ("openai", "OPENAI_API_KEY", "OPENAI_ENDPOINT"),
    ("responses", "OPENAI_API_KEY", "RESPONSES_ENDPOINT"),
    ("vllm", "VLLM_API_KEY", "VLLM_ENDPOINT"),
    ("anthropic", "ANTHROPIC_API_KEY", "ANTHROPIC_ENDPOINT"),
];

/// The `memory` ram_store record.
#[must_use]
pub fn memory_record(parent_id: &str) -> Value {
    json!({"id": MEMORY, "handler_module": "ram_store.tools", "parent_id": parent_id})
}

/// `[(ref, env var, endpoint)]` for every keyed plug whose endpoint this run names.
/// A ref whose key var is unset still exists: reading it fails loud, naming it.
#[must_use]
pub fn env_refs() -> Vec<(String, String, String)> {
    KEYED
        .iter()
        .filter_map(|(r, var, ep)| {
            std::env::var(ep)
                .ok()
                .filter(|v| !v.is_empty())
                .map(|e| ((*r).to_string(), (*var).to_string(), e))
        })
        .collect()
}

/// The `creds` record: env-backed, one ref per `(ref, env var, endpoint)`.
#[must_use]
pub fn creds_record(parent_id: &str, refs: &[(String, String, String)]) -> Value {
    let mut m = Map::new();
    for (r, var, endpoint) in refs {
        m.insert(
            r.clone(),
            json!({"host": endpoint, "env": {"api_key": var}}),
        );
    }
    json!({"id": CREDS, "handler_module": "credential_store.tools", "parent_id": parent_id,
           "backend": "env", "refs": m})
}

/// The `credentials` field of an AI record reading `ref` from `creds`.
#[must_use]
pub fn credentials(r: &str) -> Value {
    json!({"store": CREDS, "ref": r})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_creds_record_names_refs_not_values() {
        let r = creds_record(
            "rest",
            &[("vllm".into(), "VLLM_API_KEY".into(), "http://h:1/v1".into())],
        );
        assert_eq!(
            r["refs"]["vllm"],
            json!({"host": "http://h:1/v1", "env": {"api_key": "VLLM_API_KEY"}})
        );
        assert_eq!(r["backend"], "env");
        assert_eq!(memory_record("rest")["handler_module"], "ram_store.tools");
    }
}
