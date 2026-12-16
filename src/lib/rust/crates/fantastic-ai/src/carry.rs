//! WHAT A CHAT PASSES ON (#1192): an AI chat that creates another chat of its own kind
//! (the same compiled bundle at the end of both bundle chains) hands it how it runs:
//! its call form, its request knobs and its repeat check. A field the create names, or
//! the new bundle's own record declares, is never overwritten.

use std::sync::Arc;

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{Map, Value};

/// The fields carried besides the request knobs ([`crate::record::KNOBS`]).
pub const CARRIED: [&str; 2] = [crate::dialect::CALL_FORM, crate::repeat_check::FIELD];

/// A `create_agent` payload made for `self_id` (its model's own, or one a product's
/// registry makes for it): the creator's carried fields added where the new agent is a chat
/// of the creator's kind and names none of its own.
pub fn into_create(kernel: &Arc<Kernel>, self_id: &AgentId, payload: &mut Map<String, Value>) {
    let Some(child) = payload.get("handler_module").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    let Some(me) = kernel.resolve_target(self_id.as_str()) else { return };
    let Some(mine) = me.handler_module.as_deref() else { return };
    let bundles = &kernel.bundles;
    if bundles.base_of(&child) != bundles.base_of(mine) {
        return;
    }
    let declared = bundles.defaults(&child);
    let meta = crate::helpers::agent_meta(self_id, kernel);
    let fields = crate::record::knobs_of(&meta)
        .into_iter()
        .chain(CARRIED.iter().filter_map(|k| meta.get(*k).filter(|v| !v.is_null()).map(|v| ((*k).to_string(), v.clone()))));
    for (k, v) in fields {
        if !payload.contains_key(&k) && !declared.contains_key(&k) {
            payload.insert(k, v);
        }
    }
}
