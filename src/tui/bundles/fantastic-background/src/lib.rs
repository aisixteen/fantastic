//! THE BACKGROUND AGENT (`background.tools`, #845): ONE per kernel, seeded by `blueprint.yaml`
//! with the id `background`, which the page addresses. The STOCK BACKGROUNDS are its resource
//! (`res/stock.json`: one shared prelude, then each scene with its program body and its colour
//! sets), picked by name: `<scene>-<colour set>`, as `isoline-ember`. Its record's one field,
//! `background`, names the one drawn (absent: [`DEFAULT`]). A person or an AI picks one with
//! `update_agent background background=<name>`; a name the stock list lacks is refused at the
//! write.
//!
//! THE AGENT IS THE MODEL: its `reflect` carries the stock list (`{name, note}`), the name picked
//! and the SOURCE of the one drawn (`const SET = <colours>; ` + prelude + body); from its `boot`
//! it publishes `agent_updated {id}` on its own inbox when its `background` changes, and the page
//! reads it again on it. The page draws the source with its one shared background module
//! (`web/canvas/src/bundles/backgrounds`), a part of its one GL scene.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, SubscriberToken};
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "background.tools";

/// The record field that names the background drawn.
pub const FIELD: &str = "background";

/// The background drawn when the record names none: the first stock scene in its first set.
pub const DEFAULT: &str = "isoline-ember";

/// The event it publishes on its own inbox when its `background` changes: the kernel's own
/// word for a changed record.
pub const UPDATED: &str = "agent_updated";

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// The stock file: the shared prelude and the scenes.
#[derive(Deserialize)]
struct StockFile {
    prelude: String,
    stock: Vec<Scene>,
}

/// One stock scene: its program body and its colour sets.
#[derive(Deserialize)]
struct Scene {
    name: String,
    note: String,
    sets: Vec<Set>,
    body: String,
}

/// One colour set: 4 hex colours (field, line, mid, accent).
#[derive(Deserialize)]
struct Set {
    name: String,
    colors: Vec<String>,
}

/// One stock background: its name, its note and its source.
pub struct Stock {
    /// `<scene>-<colour set>`.
    pub name: String,
    /// The scene's note.
    pub note: String,
    /// The program the page draws: `const SET = <colours>; ` + the prelude + the scene's body.
    pub source: String,
}

/// THE STOCK BACKGROUNDS, in their order: each scene in each of its colour sets.
///
/// # Panics
/// A stock file that does not parse (a build that ships a broken resource).
#[must_use]
pub fn stock() -> &'static [Stock] {
    static LIST: OnceLock<Vec<Stock>> = OnceLock::new();
    LIST.get_or_init(|| {
        let file: StockFile =
            serde_json::from_str(include_str!("res/stock.json")).expect("the stock backgrounds");
        file.stock
            .iter()
            .flat_map(|scene| {
                let prelude = &file.prelude;
                scene.sets.iter().map(move |set| Stock {
                    name: format!("{}-{}", scene.name, set.name),
                    note: scene.note.clone(),
                    source: format!(
                        "const SET = {}; {prelude}{}",
                        serde_json::to_string(&set.colors).expect("colours"),
                        scene.body
                    ),
                })
            })
            .collect()
    })
}

/// The stock background `name`.
#[must_use]
pub fn stock_named(name: &str) -> Option<&'static Stock> {
    stock().iter().find(|s| s.name == name)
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

/// Each background agent's tap on this kernel.
#[derive(Default)]
struct Follow {
    taps: Mutex<HashMap<String, SubscriberToken>>,
}

fn follow(kernel: &Kernel) -> Arc<Follow> {
    kernel.extension::<Follow>("background.follow")
}

/// Whether one published kernel event is a change of `me`'s `background`.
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
pub struct BackgroundBundle;

#[async_trait]
impl Handler for BackgroundBundle {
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

    /// A `background` the stock list lacks is refused, at create and at update.
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        _record: &Map<String, Value>,
    ) -> Option<String> {
        match meta.get(FIELD) {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) if stock_named(name).is_some() => None,
            Some(v) => Some(format!(
                "background: {v} is no stock background (its reflect lists them)"
            )),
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
            verbs::Call::Reflect(_) => {
                let name = picked(kernel, agent_id);
                let drawn = name
                    .as_deref()
                    .and_then(stock_named)
                    .or_else(|| stock_named(DEFAULT))
                    .expect("the default is a stock background");
                let list: Vec<Value> = stock()
                    .iter()
                    .map(|s| json!({"name": s.name, "note": s.note}))
                    .collect();
                Ok(Some(json!({
                    "id": agent_id.as_str(),
                    "handler_module": HANDLER_MODULE,
                    "sentence": MAN,
                    FIELD: name,
                    "source": drawn.source,
                    "stock": list,
                })))
            }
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
