//! THE NETWORK AGENT's bundle: the verbs become intents of `NetworkVm`, the driver
//! runs it against the `NetworkOs` port. NetworkManager's devices, Wi-Fi
//! networks and saved connections. The password of `connect` goes into the
//! intent and nowhere else.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use fantastic_system::network::{Args, Call, Config, Effect, Event, NetworkVm, Secret};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::driver::{self, Driver, Machine, Port, Step};
use crate::sys::{self, NetworkOs};

pub const HANDLER_MODULE: &str = "network.tools";
/// The agent's renderer (an ES module, `export function mount(ctx)`).
pub const RENDERER: &str = include_str!("renderers/network.js");

/// What the agent's view may call.
pub const VERBS: [&str; 9] = [
    "reflect",
    "state",
    "scan",
    "connect",
    "activate",
    "deactivate",
    "forget",
    "set_wireless",
    "boot",
];

/// What the bundle is for, its `man` and the sentence of its `reflect`.
const MAN: &str = include_str!("res/network/man.txt");

/// The descriptions of this bundle's verb and record schemas, by key.
static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/network/schema.txt"));

/// The verbs that are intents.
const ACTS: [&str; 6] = [
    "scan",
    "connect",
    "activate",
    "deactivate",
    "forget",
    "set_wireless",
];

impl Machine for NetworkVm {
    type Event = Event;
    type Effect = Effect;

    fn reduce(&mut self, ev: Event) -> Vec<Effect> {
        NetworkVm::reduce(self, ev)
    }
    fn state(&self) -> Value {
        serde_json::to_value(NetworkVm::state(self)).unwrap_or(Value::Null)
    }
    fn start() -> Event {
        Event::Changed
    }
    fn tick(now_ms: u64) -> Event {
        Event::Tick { now_ms }
    }
    fn intent(verb: &str, args: &Value) -> Option<Event> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
        ACTS.contains(&verb).then(|| Event::Intent {
            verb: verb.into(),
            args: Args {
                ssid: arg("ssid"),
                password: arg("password").map(Secret::new),
                uuid: arg("uuid"),
                iface: arg("iface"),
                enabled: args.get("enabled").and_then(Value::as_bool),
            },
        })
    }
}

/// The VM's effects, run on the OS port.
struct NetworkPort(Arc<dyn NetworkOs>);

#[async_trait]
impl Port<NetworkVm> for NetworkPort {
    async fn run(&self, effect: Effect) -> Step<Event> {
        match effect {
            Effect::Read => match self.0.read().await {
                Ok(r) => Step::Events(vec![Event::Read(r)]),
                Err(e) => Step::Events(vec![Event::Unavailable {
                    why: e.message().into(),
                }]),
            },
            Effect::Call(c) => match self.0.call(c.clone()).await {
                Ok(()) => Step::Events(vec![Event::Changed]),
                Err(e) => Step::Refused {
                    reason: e.reason().into(),
                    message: format!("{}: {}", call_name(&c), e.message()),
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

fn call_name(c: &Call) -> &'static str {
    match c {
        Call::Scan => "scan",
        Call::Activate { .. } => "activate",
        Call::ConnectNew { .. } => "connect",
        Call::Deactivate { .. } => "deactivate",
        Call::Forget { .. } => "forget",
        Call::SetWireless { .. } => "set_wireless",
    }
}

/// Where the OS port comes from.
enum Source {
    /// This machine's.
    Real,
    /// A given one (tests).
    Fixed(Arc<dyn NetworkOs>),
}

/// A running agent: its driver and the loop's task.
type Running = (Arc<Driver<NetworkVm>>, TaskId);

pub struct NetworkBundle {
    source: Source,
    running: Mutex<HashMap<AgentId, Running>>,
}

impl NetworkBundle {
    /// On this machine's OS port.
    pub fn new() -> Self {
        NetworkBundle {
            source: Source::Real,
            running: Mutex::new(HashMap::new()),
        }
    }

    /// On a given port.
    pub fn with_port(port: Arc<dyn NetworkOs>) -> Self {
        NetworkBundle {
            source: Source::Fixed(port),
            running: Mutex::new(HashMap::new()),
        }
    }

    fn driver(&self, id: &AgentId) -> Option<Arc<Driver<NetworkVm>>> {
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
            Source::Real => sys::network().await,
            Source::Fixed(p) => Arc::clone(p),
        };
        let running = driver::enter(
            &self.running,
            kernel,
            id,
            "network_loop",
            NetworkVm::new(Config {
                user: sys::user_name(),
            }),
            Arc::new(NetworkPort(port)),
        );
        json!({"running": running})
    }

    async fn state(&self, id: &AgentId) -> Value {
        match self.driver(id) {
            Some(d) => d.state().await,
            None => Machine::state(&NetworkVm::new(Config {
                user: sys::user_name(),
            })),
        }
    }
}

impl NetworkBundle {
    /// An act verb: its arguments, as the payload the machine reads, run by the driver.
    async fn act(&self, id: &AgentId, verb: &str, args: &impl serde::Serialize) -> Value {
        match self.driver(id) {
            Some(d) => d.intent(verb, &driver::args(args)).await,
            None => driver::refusal(
                "unavailable",
                &crate::text("not_booted", &[("verb", verb), ("agent", "network")]),
            ),
        }
    }
}

impl Default for NetworkBundle {
    fn default() -> Self {
        Self::new()
    }
}

mod declared {
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    /// A text no refusal repeats.
    fn secret_text(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
        serde_json::from_value(serde_json::json!({"type": "string", "writeOnly": true}))
            .expect("a text schema")
    }

    /// No args. {available, why?, state (unknown|asleep|disconnected|disconnecting|connecting|connected_local|connected_site|connected_global), connectivity (unknown|none|portal|limited|full), wireless: {enabled, hardware_enabled}, devices: [{iface, kind (ethernet|wifi|other), state (NetworkManager's device state, e.g. activated), connection, ip4: ["10.0.2.15/24"]}], access_points: [{ssid (0x<hex> when not UTF-8), strength (0-100), security (open|wpa-psk|sae|wep|enterprise), frequency_mhz, active, known}] (one per ssid, the strongest first), known: [{uuid, id, kind, autoconnect}], busy}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct State {}

    /// Kernel lifecycle — starts the agent's loop (reads NetworkManager, follows its signals). Returns {running}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Boot {}

    /// No args. Asks every Wi-Fi device to scan; the list follows in `state` events. Refused: unavailable (wireless off), not_found (no Wi-Fi device). Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Scan {}

    /// args: ssid (as listed in `access_points`), password? (WPA: 8-63 characters or 64 hex digits; never kept). A saved connection with that ssid is activated; otherwise a new one is made. Refused: bad_arg (no ssid, no password, bad length), not_found (no such network), unsupported (enterprise, wep), unavailable, denied, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Connect {
        /// As listed in `access_points`.
        pub ssid: String,
        /// WPA: 8-63 characters or 64 hex digits; never kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(schema_with = "secret_text")]
        pub password: Option<String>,
    }

    /// args: uuid (a saved connection). Activates it on the first device of its kind. Refused: bad_arg, not_found, unavailable, denied, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Activate {
        /// A saved connection.
        pub uuid: String,
    }

    /// args: iface (a device with an active connection). Refused: bad_arg, not_found, unavailable, denied, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Deactivate {
        /// A device with an active connection.
        pub iface: String,
    }

    /// args: uuid (a saved connection). Deletes it. Refused: bad_arg, not_found, unavailable, denied, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Forget {
        /// A saved connection.
        pub uuid: String,
    }

    /// args: enabled (bool). Turns the Wi-Fi radio on or off. Refused: bad_arg, unsupported (the hardware switch is off), unavailable, denied, failed. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct SetWireless {
        /// Wi-Fi radio on (true) or off (false).
        pub enabled: bool,
    }

    /// The fields a network agent's record carries beside the ones every record has: none.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct Record {}

    fantastic_kernel::record!(texts: super::SCHEMA_TEXTS; Record);

    fantastic_kernel::verbs! {
        texts: super::SCHEMA_TEXTS;
        "state" => State,
        "boot" => Boot,
        "scan" => Scan,
        "connect" => Connect,
        "activate" => Activate,
        "deactivate" => Deactivate,
        "forget" => Forget,
        "set_wireless" => SetWireless,
    }
}
use declared::Call as Verbs;

#[async_trait]
impl Handler for NetworkBundle {
    type Call = Verbs;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        MAN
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

    /// A password is recorded as `[secret]` only.
    fn payload_secret(&self, _payload: &Value) -> Vec<String> {
        vec!["password".to_string()]
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Verbs,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let reply = match call {
            Verbs::Boot(_) => self.boot(agent_id, kernel).await,
            Verbs::State(_) => self.state(agent_id).await,
            Verbs::Reflect(_) => {
                let s = self.state(agent_id).await;
                let mut r = json!({"id": agent_id.0, "sentence": MAN, "available": s["available"]});
                if let Some(why) = s.get("why").filter(|w| !w.is_null()) {
                    r["why"] = why.clone();
                }
                r
            }
            Verbs::Scan(a) => self.act(agent_id, "scan", &a).await,
            Verbs::Connect(a) => self.act(agent_id, "connect", &a).await,
            Verbs::Activate(a) => self.act(agent_id, "activate", &a).await,
            Verbs::Deactivate(a) => self.act(agent_id, "deactivate", &a).await,
            Verbs::Forget(a) => self.act(agent_id, "forget", &a).await,
            Verbs::SetWireless(a) => self.act(agent_id, "set_wireless", &a).await,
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
