//! THE POWER AGENT's bundle: the verbs become intents of `PowerVm`, the driver
//! runs it against the `PowerOs` port. Battery and lid (UPower), power off,
//! reboot, suspend and hibernate (logind).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use fantastic_system::power::{Call, Config, Effect, Event, PowerVm};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::driver::{self, Driver, Machine, Port, Step};
use crate::sys::{self, PowerOs};

pub const HANDLER_MODULE: &str = "power.tools";
pub const ID: &str = "power";
/// The agent's renderer (an ES module, `export function mount(ctx)`).
pub const RENDERER: &str = include_str!("renderers/power.js");

/// What the agent's view may call.
pub const VERBS: [&str; 7] = [
    "reflect",
    "state",
    "power_off",
    "reboot",
    "suspend",
    "hibernate",
    "boot",
];

const SENTENCE: &str = "The machine's battery, lid and power controls: UPower and logind. Read `state`; `power_off`, `reboot`, `suspend` and `hibernate` act, each only when logind says `yes`.";

impl Machine for PowerVm {
    type Event = Event;
    type Effect = Effect;

    fn reduce(&mut self, ev: Event) -> Vec<Effect> {
        PowerVm::reduce(self, ev)
    }
    fn state(&self) -> Value {
        serde_json::to_value(PowerVm::state(self)).unwrap_or(Value::Null)
    }
    fn start() -> Event {
        Event::Changed
    }
    fn tick(now_ms: u64) -> Event {
        Event::Tick { now_ms }
    }
    fn intent(verb: &str, _args: &Value) -> Option<Event> {
        matches!(verb, "power_off" | "reboot" | "suspend" | "hibernate")
            .then(|| Event::Intent { verb: verb.into() })
    }
}

/// The VM's effects, run on the OS port.
struct PowerPort(Arc<dyn PowerOs>);

#[async_trait]
impl Port<PowerVm> for PowerPort {
    async fn run(&self, effect: Effect) -> Step<Event> {
        match effect {
            Effect::Read => match self.0.read().await {
                Ok(r) => Step::Events(vec![Event::Read(r)]),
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
        Call::PowerOff => "power_off",
        Call::Reboot => "reboot",
        Call::Suspend => "suspend",
        Call::Hibernate => "hibernate",
    }
}

/// Where the OS port comes from.
enum Source {
    /// This machine's.
    Real,
    /// A given one (tests).
    Fixed(Arc<dyn PowerOs>),
}

/// A running agent: its driver and the loop's task.
type Running = (Arc<Driver<PowerVm>>, TaskId);

pub struct PowerBundle {
    source: Source,
    running: Mutex<HashMap<AgentId, Running>>,
}

impl PowerBundle {
    /// On this machine's OS port.
    pub fn new() -> Self {
        PowerBundle {
            source: Source::Real,
            running: Mutex::new(HashMap::new()),
        }
    }

    /// On a given port.
    pub fn with_port(port: Arc<dyn PowerOs>) -> Self {
        PowerBundle {
            source: Source::Fixed(port),
            running: Mutex::new(HashMap::new()),
        }
    }

    fn driver(&self, id: &AgentId) -> Option<Arc<Driver<PowerVm>>> {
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
            Source::Real => sys::power().await,
            Source::Fixed(p) => Arc::clone(p),
        };
        let (drv, task) = Driver::start(
            kernel,
            id,
            "power_loop",
            PowerVm::new(Config::default()),
            Arc::new(PowerPort(port)),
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
            None => Machine::state(&PowerVm::new(Config::default())),
        }
    }
}

impl PowerBundle {
    /// An act verb: its arguments, as the payload the machine reads, run by the driver.
    async fn act(&self, id: &AgentId, verb: &str, args: &impl serde::Serialize) -> Value {
        match self.driver(id) {
            Some(d) => d.intent(verb, &driver::args(args)).await,
            None => driver::refusal(
                "unavailable",
                &format!("{verb}: the power agent has not booted"),
            ),
        }
    }
}

impl Default for PowerBundle {
    fn default() -> Self {
        Self::new()
    }
}

mod declared {
    use fantastic_kernel::declared::web::WebCall;
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    /// No args. {available, why?, on_battery, battery: {percent, state (unknown|charging|discharging|empty|fully_charged|pending_charge|pending_discharge), time_to_empty_s, time_to_full_s, warning (unknown|none|discharging|low|critical|action)}|null (no battery), lid_closed: bool|null (no lid), can: {power_off, reboot, suspend, hibernate} (each yes|no|challenge|na), sleeping}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct State {
    }

    /// Kernel lifecycle — starts the agent's loop (reads UPower and logind, follows their changes). Returns {running}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Boot {
    }

    /// No args. Powers the machine off, only when `can.power_off` is `yes`. Refused: denied (needs authentication), unsupported, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct PowerOff {
    }

    /// No args. Reboots the machine, only when `can.reboot` is `yes`. Refused: denied, unsupported, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Reboot {
    }

    /// No args. Suspends the machine to RAM, only when `can.suspend` is `yes`. Refused: denied, unsupported, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Suspend {
    }

    /// No args. Hibernates the machine, only when `can.hibernate` is `yes`. Refused: denied, unsupported, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Hibernate {
    }

    /// The fields a power agent's record carries beside the ones every record has: none.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct Record {}

    fantastic_kernel::record!(Record);

    fantastic_kernel::verbs! {
        "state" => State,
        "boot" => Boot,
        "web_call" => WebCall,
        "power_off" => PowerOff,
        "reboot" => Reboot,
        "suspend" => Suspend,
        "hibernate" => Hibernate,
    }
}
use declared::Call as Verbs;

#[async_trait]
impl Handler for PowerBundle {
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
            Verbs::PowerOff(a) => self.act(agent_id, "power_off", &a).await,
            Verbs::Reboot(a) => self.act(agent_id, "reboot", &a).await,
            Verbs::Suspend(a) => self.act(agent_id, "suspend", &a).await,
            Verbs::Hibernate(a) => self.act(agent_id, "hibernate", &a).await,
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
