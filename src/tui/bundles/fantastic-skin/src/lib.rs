//! THE SKIN AGENT (`skin.tools`, #845): ONE per kernel, seeded by `blueprint.yaml` with the id
//! `skin`, which the page addresses. The STOCK SKINS are the page's one embedded copy
//! (`web/canvas/src/bundles/skin/stock/*.js`, W3C design tokens, read here at build time; their
//! notes in `res/stock.txt`), picked by name: its record's one field,
//! `skin`, names the one shown (absent: the stock skin of the page's backdrop, which the page
//! knows). A person or an AI picks one with `update_agent skin skin=<name>`; a name the stock list
//! lacks is refused at the write.
//!
//! THE AGENT IS THE MODEL: its `reflect` carries the stock list (each skin's name, note and
//! tokens) and the name picked; from its `boot` it publishes `agent_updated {id}` on its own inbox
//! when its `skin` changes, and the page reads it again on it. The page compiles and draws the
//! tokens with its one shared skin module (`web/canvas/src/bundles/skin`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, SubscriberToken};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "skin.tools";

/// The record field that names the skin shown.
pub const FIELD: &str = "skin";

/// The event it publishes on its own inbox when its `skin` changes: the kernel's own word for a
/// changed record.
pub const UPDATED: &str = "agent_updated";

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// THE RENDERER (#1462): the ES module the page mounts in the agent's frame: the stock skins with their colours,
/// the one in use marked, a click picks one.
const RENDERER: &str = include_str!("skin_renderer.js");

/// This bundle's refusal and error texts (`res/refusals.txt`, #760).
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// This bundle's text `key` with its parameters filled.
fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// The stock skins' notes, by name.
static NOTES: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/stock.txt"));

/// THE STOCK SKINS, in their order: (name, the page's tokens module).
const STOCK: [(&str, &str); 5] = [
    (
        "day",
        include_str!("../../../web/canvas/src/bundles/skin/stock/day.js"),
    ),
    (
        "night",
        include_str!("../../../web/canvas/src/bundles/skin/stock/night.js"),
    ),
    (
        "dark",
        include_str!("../../../web/canvas/src/bundles/skin/stock/dark.js"),
    ),
    (
        "glass",
        include_str!("../../../web/canvas/src/bundles/skin/stock/glass.js"),
    ),
    (
        "ember",
        include_str!("../../../web/canvas/src/bundles/skin/stock/ember.js"),
    ),
];

/// The tokens document of a page module: `export default <the tokens as JSON>;`.
fn module_json(module: &str) -> Option<&str> {
    module
        .trim_end()
        .strip_prefix("export default ")?
        .strip_suffix(';')
}

/// The stock list as reflect gives it: `[{name, note, tokens}]`, parsed once.
///
/// # Panics
/// A stock tokens module that is not `export default <JSON>;` (a build that ships a broken page).
#[must_use]
pub fn stock() -> &'static Value {
    static LIST: OnceLock<Value> = OnceLock::new();
    LIST.get_or_init(|| {
        Value::Array(
            STOCK
                .iter()
                .map(|(name, doc)| {
                    let json =
                        module_json(doc).expect("a stock skin module: `export default {…};`");
                    let tokens: Value = serde_json::from_str(json).expect("a stock skin is JSON");
                    json!({"name": name, "note": NOTES.text(name), "tokens": tokens})
                })
                .collect(),
        )
    })
}

/// Whether `name` is a stock skin.
#[must_use]
pub fn is_stock(name: &str) -> bool {
    STOCK.iter().any(|(n, _)| *n == name)
}

/// The name agent `id`'s record picks (`None`: none).
fn picked(kernel: &Kernel, id: &AgentId) -> Option<String> {
    kernel
        .resolve_target(id.as_str())?
        .record()
        .meta
        .get(FIELD)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Each skin agent's tap on this kernel.
#[derive(Default)]
struct Follow {
    taps: Mutex<HashMap<String, SubscriberToken>>,
}

fn follow(kernel: &Kernel) -> Arc<Follow> {
    kernel.extension::<Follow>("skin.follow")
}

/// Whether one published kernel event is a change of `me`'s `skin`.
fn is_change(ev: &Value, me: &str) -> bool {
    ev.get("agent_id").and_then(Value::as_str) == Some(me)
        && ev.get("kind").and_then(Value::as_str) == Some("updated")
        && ev
            .get("changed")
            .and_then(Value::as_array)
            .is_some_and(|c| c.iter().any(|k| k == FIELD))
}

/// Start publishing `me`'s changes; a second call is a no-op.
fn start(kernel: &Arc<Kernel>, me: &AgentId) {
    let f = follow(kernel);
    let mut taps = f.taps.lock().expect("taps poisoned");
    if taps.contains_key(me.as_str()) {
        return;
    }
    let who = me.as_str().to_string();
    let id = who.clone();
    let token = kernel.publish_changes(
        me.clone(),
        move |ev| is_change(ev, &who).then_some(()),
        move |_, ()| Some(json!({"type": UPDATED, "id": id})),
    );
    taps.insert(me.as_str().to_string(), token);
}

/// Stop publishing (the agent is deleted, or the kernel stops).
fn stop(kernel: &Arc<Kernel>, me: &AgentId) {
    if let Some(token) = follow(kernel)
        .taps
        .lock()
        .expect("taps poisoned")
        .remove(me.as_str())
    {
        kernel.remove_state_subscriber(token);
    }
}

/// The bundle.
pub struct SkinBundle;

#[async_trait]
impl Handler for SkinBundle {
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

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// A `skin` the stock list lacks is refused, at create and at update.
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        _record: &Map<String, Value>,
    ) -> Option<String> {
        match meta.get(FIELD) {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) if is_stock(name) => None,
            Some(v) => {
                let names: Vec<&str> = STOCK.iter().map(|(n, _)| *n).collect();
                Some(text(
                    "not_stock",
                    &[("value", &v.to_string()), ("names", &names.join(", "))],
                ))
            }
        }
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            verbs::Call::Boot(_) => {
                start(kernel, agent_id);
                Ok(Some(json!({"following": true})))
            }
            verbs::Call::Reflect(_) => Ok(Some(json!({
                "id": agent_id.as_str(),
                "handler_module": HANDLER_MODULE,
                "sentence": MAN,
                FIELD: picked(kernel, agent_id),
                "stock": stock(),
            }))),
        }
    }

    /// Deleted: it publishes no more.
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        stop(kernel, agent_id);
        Ok(())
    }

    /// The kernel stops: so does the tap.
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        stop(kernel, agent_id);
        Ok(())
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests;
