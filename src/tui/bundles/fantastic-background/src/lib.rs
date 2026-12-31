//! THE BACKGROUND AGENT (`background.tools`, #845): ONE per kernel, seeded by `blueprint.yaml`
//! with the id `background`, which the page addresses. ITS LIST IS THE PAGE'S ONE EMBEDDED LIST
//! of backgrounds (`web/canvas/src/bundles/backgrounds/list.js`, read here at build time): the
//! light (css, in the skin's own colours), then each stock scene in each of its colour sets,
//! named `<scene>-<colour set>` (`isoline-ember`), then each plain shader and each image by its own name. Its record's one field, `background`,
//! names the one drawn (absent: the first). A person or an AI picks one with
//! `update_agent background background=<name>`; a name the list lacks is refused at the write.
//!
//! THE AGENT IS THE MODEL OF THE PICK: its `reflect` carries the list (`{name, note}`) and the name
//! picked; from its `boot` it publishes `agent_updated {id}` on its own inbox when its
//! `background` changes, and the page reads it again on it. The page draws that name from the
//! same list (`stock.js`): a shader or a scene as a part of its one GL scene, an image by css.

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

/// The event it publishes on its own inbox when its `background` changes: the kernel's own
/// word for a changed record.
pub const UPDATED: &str = "agent_updated";

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// THE RENDERER (#1463): the ES module the page mounts in the agent's frame: the backgrounds by name,
/// the one in use marked, a click picks one.
const RENDERER: &str = include_str!("background_renderer.js");

/// This bundle's refusal and error texts (`res/refusals.txt`, #760).
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// This bundle's text `key` with its parameters filled.
fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// The page's list: the light the page draws by css, the stock scenes, the plain shaders and the
/// images (their sources and files are the page's).
#[derive(Deserialize)]
struct ListFile {
    lights: Vec<Entry>,
    stock: Vec<Scene>,
    shaders: Vec<Entry>,
    images: Vec<Entry>,
}

/// One stock scene: its colour sets.
#[derive(Deserialize)]
struct Scene {
    name: String,
    note: String,
    sets: Vec<Entry>,
}

/// A named entry: the light, a colour set of a scene, a plain shader or an image.
#[derive(Deserialize)]
struct Entry {
    name: String,
    #[serde(default)]
    note: String,
}

/// One background of the list: its name and its note.
pub struct Background {
    /// `<scene>-<colour set>`, or a plain shader's or an image's own name.
    pub name: String,
    /// What it shows.
    pub note: String,
}

/// THE BACKGROUNDS, in the page's order: the light, each scene in each of its colour sets, then
/// each shader, then each image.
///
/// # Panics
/// A list file that does not parse (a build that ships a broken page).
#[must_use]
pub fn list() -> &'static [Background] {
    static LIST: OnceLock<Vec<Background>> = OnceLock::new();
    LIST.get_or_init(|| {
        // the page's module: `export default <the list as JSON>;`
        let module = include_str!("../../../web/canvas/src/bundles/backgrounds/list.js");
        let json = module
            .trim_end()
            .strip_prefix("export default ")
            .and_then(|s| s.strip_suffix(';'))
            .expect("the page's backgrounds module: `export default {…};`");
        let file: ListFile = serde_json::from_str(json).expect("the page's backgrounds");
        let scenes = file.stock.iter().flat_map(|scene| {
            scene.sets.iter().map(move |set| Background {
                name: format!("{}-{}", scene.name, set.name),
                note: scene.note.clone(),
            })
        });
        let named = |s: &Entry| Background {
            name: s.name.clone(),
            note: s.note.clone(),
        };
        let plain = file.shaders.iter().chain(&file.images).map(named);
        (file.lights.iter().map(named))
            .chain(scenes)
            .chain(plain)
            .collect()
    })
}

/// Whether `name` is in the list.
#[must_use]
pub fn is_listed(name: &str) -> bool {
    list().iter().any(|b| b.name == name)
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

    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// A `background` the list lacks is refused, at create and at update.
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        _record: &Map<String, Value>,
    ) -> Option<String> {
        match meta.get(FIELD) {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) if is_listed(name) => None,
            Some(v) => Some(text("not_listed", &[("value", &v.to_string())])),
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
                let names: Vec<Value> = list()
                    .iter()
                    .map(|b| json!({"name": b.name, "note": b.note}))
                    .collect();
                Ok(Some(json!({
                    "id": agent_id.as_str(),
                    "handler_module": HANDLER_MODULE,
                    "sentence": MAN,
                    FIELD: picked(kernel, agent_id),
                    "list": names,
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
