//! THE AUDIO AGENT's bundle: the verbs become intents of `AudioVm`, the driver
//! runs it against the `AudioOs` port. PipeWire's sinks and sources, their
//! volume and mute, and the default of each (`pw-dump`, `wpctl`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use fantastic_system::audio::{AudioVm, Call, Config, Effect, Event};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::driver::{self, Driver, Machine, Port, Step};
use crate::sys::{self, AudioOs};

pub const HANDLER_MODULE: &str = "audio.tools";
pub const ID: &str = "audio";
/// The agent's renderer (an ES module, `export function mount(ctx)`).
pub const RENDERER: &str = include_str!("renderers/audio.js");

/// What the agent's view may call.
pub const VERBS: [&str; 6] = [
    "reflect",
    "state",
    "set_volume",
    "set_mute",
    "set_default",
    "boot",
];

const SENTENCE: &str = "The machine's audio: PipeWire sinks and sources through pw-dump and wpctl. Read `state`; `set_volume`, `set_mute` and `set_default` act on a sink or source by `id`, the first two on the default sink when the id is left out.";

/// The verbs that are intents.
const ACTS: [&str; 3] = ["set_volume", "set_mute", "set_default"];

impl Machine for AudioVm {
    type Event = Event;
    type Effect = Effect;

    fn reduce(&mut self, ev: Event) -> Vec<Effect> {
        AudioVm::reduce(self, ev)
    }
    fn state(&self) -> Value {
        serde_json::to_value(AudioVm::state(self)).unwrap_or(Value::Null)
    }
    fn start() -> Event {
        Event::Start
    }
    fn tick(now_ms: u64) -> Event {
        Event::Tick { now_ms }
    }
    fn intent(verb: &str, args: &Value) -> Option<Event> {
        // an id that is no u32 is PipeWire's invalid id: no node has it
        let id = args.get("id").filter(|v| !v.is_null()).map(|v| {
            v.as_u64()
                .and_then(|i| u32::try_from(i).ok())
                .unwrap_or(u32::MAX)
        });
        ACTS.contains(&verb).then(|| Event::Intent {
            verb: verb.into(),
            id,
            volume: args.get("volume").and_then(Value::as_f64),
            muted: args.get("muted").and_then(Value::as_bool),
        })
    }
}

/// The VM's effects, run on the OS port.
struct AudioPort(Arc<dyn AudioOs>);

#[async_trait]
impl Port<AudioVm> for AudioPort {
    async fn run(&self, effect: Effect) -> Step<Event> {
        match effect {
            Effect::Read => match self.0.read().await {
                Ok(v) => Step::Events(vec![Event::Dump(v)]),
                Err(e) => Step::Events(vec![Event::Unavailable {
                    why: e.message().into(),
                }]),
            },
            Effect::Call(c) => match self.0.call(c).await {
                Ok(()) => Step::Events(vec![Event::Changed]),
                Err(e) => Step::Refused {
                    reason: e.reason().into(),
                    message: format!("{}: {}", call_name(c), e.message()),
                },
            },
            Effect::Refuse {
                reason, message, ..
            } => Step::Refused { reason, message },
        }
    }
    fn changes(&self) -> mpsc::Receiver<Event> {
        self.0.changes()
    }
}

fn call_name(c: Call) -> &'static str {
    match c {
        Call::SetVolume { .. } => "set_volume",
        Call::SetMute { .. } => "set_mute",
        Call::SetDefault { .. } => "set_default",
    }
}

/// Where the OS port comes from.
enum Source {
    /// This machine's.
    Real,
    /// A given one (tests).
    Fixed(Arc<dyn AudioOs>),
}

/// A running agent: its driver and the loop's task.
type Running = (Arc<Driver<AudioVm>>, TaskId);

pub struct AudioBundle {
    source: Source,
    running: Mutex<HashMap<AgentId, Running>>,
}

impl AudioBundle {
    /// On this machine's OS port.
    pub fn new() -> Self {
        AudioBundle {
            source: Source::Real,
            running: Mutex::new(HashMap::new()),
        }
    }

    /// On a given port.
    pub fn with_port(port: Arc<dyn AudioOs>) -> Self {
        AudioBundle {
            source: Source::Fixed(port),
            running: Mutex::new(HashMap::new()),
        }
    }

    fn driver(&self, id: &AgentId) -> Option<Arc<Driver<AudioVm>>> {
        self.running
            .lock()
            .expect("running poisoned")
            .get(id)
            .map(|(d, _)| Arc::clone(d))
    }

    async fn boot(&self, id: &AgentId, kernel: &Arc<Kernel>) -> Value {
        if self.driver(id).is_some() {
            return json!({"running": true});
        }
        let port = match &self.source {
            Source::Real => sys::audio().await,
            Source::Fixed(p) => Arc::clone(p),
        };
        let (drv, task) = Driver::start(
            kernel,
            id,
            "audio_loop",
            AudioVm::new(Config::default()),
            Arc::new(AudioPort(port)),
        );
        self.running
            .lock()
            .expect("running poisoned")
            .insert(id.clone(), (drv, task));
        json!({"running": true})
    }

    async fn state(&self, id: &AgentId) -> Value {
        match self.driver(id) {
            Some(d) => d.state().await,
            None => Machine::state(&AudioVm::new(Config::default())),
        }
    }
}

impl AudioBundle {
    /// An act verb: its arguments, as the payload the machine reads, run by the driver.
    async fn act(&self, id: &AgentId, verb: &str, args: &impl serde::Serialize) -> Value {
        match self.driver(id) {
            Some(d) => d.intent(verb, &driver::args(args)).await,
            None => driver::refusal(
                "unavailable",
                &format!("{verb}: the audio agent has not booted"),
            ),
        }
    }
}

impl Default for AudioBundle {
    fn default() -> Self {
        Self::new()
    }
}

mod declared {
    use fantastic_kernel::declared::web::WebCall;
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    /// No args. {available, why?, sinks: [{id, name, description, volume (0.0..1.5, what wpctl shows, two places), muted, default}], sources: [the same]}, each list by id.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct State {
    }

    /// Kernel lifecycle — starts the agent's loop (reads pw-dump, follows pw-dump --monitor). Returns {running}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Boot {
    }

    /// args: volume (number, clamped to 0.0..1.5), id? (a sink or source; the default sink when left out). Refused: bad_arg (no number), not_found (no such id, or no default sink), unavailable, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct SetVolume {
        /// The volume, clamped to 0.0..1.5.
        pub volume: f64,
        /// A sink or source; the default sink when left out.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub id: Option<i64>,
    }

    /// args: muted (bool), id? (a sink or source; the default sink when left out). Refused: bad_arg, not_found, unavailable, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct SetMute {
        /// Mute (true) or unmute (false).
        pub muted: bool,
        /// A sink or source; the default sink when left out.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub id: Option<i64>,
    }

    /// args: id (a sink or source). Makes it the default of its kind. Refused: bad_arg (no id), not_found, unavailable, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct SetDefault {
        /// A sink or source: it becomes the default of its kind.
        pub id: i64,
    }

    /// The fields a audio agent's record carries beside the ones every record has: none.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct Record {}

    fantastic_kernel::record!(Record);

    fantastic_kernel::verbs! {
        "state" => State,
        "boot" => Boot,
        "web_call" => WebCall,
        "set_volume" => SetVolume,
        "set_mute" => SetMute,
        "set_default" => SetDefault,
    }
}
use declared::Call as Verbs;

#[async_trait]
impl Handler for AudioBundle {
    type Call = Verbs;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        SENTENCE
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        declared::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &declared::RECORD
    }

    fn renderer(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Verbs,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        // a renderer's `web_call` is answered as the verb it names
        let call = match call {
            Verbs::WebCall(w) => match driver::web_call::<Verbs>(agent_id, w, &VERBS) {
                Ok(inner) => inner,
                Err(refused) => return Ok(Some(refused)),
            },
            call => call,
        };
        let reply = match call {
            Verbs::WebCall(_) => driver::refusal("unhandled", "web_call: a web_call does not nest"),
            Verbs::Boot(_) => self.boot(agent_id, kernel).await,
            Verbs::State(_) => self.state(agent_id).await,
            Verbs::Reflect(_) => {
                let s = self.state(agent_id).await;
                let mut r =
                    json!({"id": agent_id.0, "sentence": SENTENCE, "available": s["available"]});
                if let Some(why) = s.get("why").filter(|w| !w.is_null()) {
                    r["why"] = why.clone();
                }
                r
            }
            Verbs::SetVolume(a) => self.act(agent_id, "set_volume", &a).await,
            Verbs::SetMute(a) => self.act(agent_id, "set_mute", &a).await,
            Verbs::SetDefault(a) => self.act(agent_id, "set_default", &a).await,
        };
        Ok(Some(reply))
    }

    /// The loop dies with the agent.
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        let gone = self
            .running
            .lock()
            .expect("running poisoned")
            .remove(agent_id);
        if let Some((_, task)) = gone {
            kernel.cancel_task(&task).await;
        }
        Ok(())
    }
}
