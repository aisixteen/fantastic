//! INHERITANCE: the one place a bundle's `record` reaches its instances. Every source
//! is the same here — a compiled bundle gives no fields,
//! a meta bundle its own and each one's on the way to its base
//! ([`crate::bundle::BundleRegistry::defaults`]). The fields go UNDER an instance's
//! own: at `create_agent` and when a record is loaded. The loader
//! only reads files; it knows nothing of this.
//!
//! A record's KIND is its `handler_module`: the one field.

use serde_json::{Map, Value};

use crate::bundle::BundleRegistry;

/// Lay the fields of the record's bundle (its `handler_module`) under `meta`'s own.
pub fn apply(bundles: &BundleRegistry, handler_module: &str, meta: &mut Map<String, Value>) {
    for (k, v) in bundles.defaults(handler_module) {
        meta.entry(k).or_insert(v);
    }
}

/// [`apply`] for a record LOADED from the state folder: every default but `can`. A
/// record is the truth on load (rule 13): the `can` part of a bundle default is a
/// create by the creator (Q10), written into the record at `create_agent`, never laid
/// under a loaded record (an agent whose lines were all taken keeps none).
pub fn apply_loaded(bundles: &BundleRegistry, handler_module: &str, meta: &mut Map<String, Value>) {
    for (k, v) in bundles.defaults(handler_module) {
        if k != "can" {
            meta.entry(k).or_insert(v);
        }
    }
}

/// What a `create_agent` makes of its arguments once the bundle's fields are under
/// them: the handler module the agent runs, its record's fields, and the call's
/// `meta` — taken out before the fields, so it is never a record field; the kernel
/// only carries it to the parent's `agent_created`.
#[must_use]
pub fn create_args(
    bundles: &BundleRegistry,
    args: crate::declared::kernel::CreateAgent,
) -> (String, Map<String, Value>, Option<Map<String, Value>>) {
    let crate::declared::kernel::CreateAgent {
        handler_module,
        fields,
        meta: carried,
        ..
    } = args;
    let mut meta = fields;
    let hm = handler_module;
    apply(bundles, &hm, &mut meta);
    (hm, meta, carried)
}

#[cfg(test)]
mod tests;
