//! THE LOCK AGENT's bundle: the verbs become intents of `LockVm`, the driver
//! runs it against the `LockOs` port. The kiosk's lock screen: its own view
//! (`renderers/lock.js`) draws it while `state.locked`; this agent keeps the PIN (Argon2id, in
//! `<home>/lock.yaml`) and follows logind's `Lock` and `Unlock`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use fantastic_system::lock::{Args, Call, Config, Effect, Event, LockVm, Pin};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::driver::{self, Driver, Machine, Port, Step};
use crate::sys::{self, LockOs};

pub const HANDLER_MODULE: &str = "lock.tools";
/// The agent's renderer (an ES module, `export function mount(ctx)`).
pub const RENDERER: &str = include_str!("renderers/lock.js");

/// What the agent's view may call.
pub const VERBS: [&str; 9] = [
    "reflect",
    "state",
    "lock",
    "unlock",
    "set_pin",
    "clear_pin",
    "set_auto_lock",
    "activity",
    "boot",
];

/// What the bundle is for, its `man` and the sentence of its `reflect`.
const MAN: &str = include_str!("res/lock/man.txt");

/// The descriptions of this bundle's verb and record schemas, by key.
static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/lock/schema.txt"));

/// The verbs that are intents.
const ACTS: [&str; 6] = [
    "lock",
    "unlock",
    "set_pin",
    "clear_pin",
    "set_auto_lock",
    "activity",
];

impl Machine for LockVm {
    type Event = Event;
    type Effect = Effect;

    fn reduce(&mut self, ev: Event) -> Vec<Effect> {
        LockVm::reduce(self, ev)
    }
    fn state(&self) -> Value {
        serde_json::to_value(LockVm::state(self)).unwrap_or(Value::Null)
    }
    fn start() -> Event {
        Event::Start
    }
    fn tick(now_ms: u64) -> Event {
        Event::Tick { now_ms }
    }
    fn intent(verb: &str, args: &Value) -> Option<Event> {
        if verb == "activity" {
            return Some(Event::Activity {
                now_ms: driver::now_ms(),
            });
        }
        // a PIN given as a number loses its leading zeros: only text counts
        let pin = |k: &str| args.get(k).and_then(Value::as_str).map(Pin::new);
        let minutes = args.get("minutes").filter(|v| !v.is_null());
        let parsed = minutes
            .and_then(|v| v.as_u64())
            .and_then(|m| u32::try_from(m).ok());
        ACTS.contains(&verb).then(|| Event::Intent {
            verb: verb.into(),
            args: Args {
                pin: pin("pin"),
                old: pin("old"),
                new: pin("new"),
                minutes: parsed,
                bad_minutes: minutes.is_some() && parsed.is_none(),
                now_ms: driver::now_ms(),
            },
        })
    }
}

/// The VM's effects, run on the OS port.
struct LockPort(Arc<dyn LockOs>);

#[async_trait]
impl Port<LockVm> for LockPort {
    async fn run(&self, effect: Effect) -> Step<Event> {
        match effect {
            Effect::Read => match self.0.read().await {
                Ok(r) => Step::Events(vec![Event::Read(r)]),
                Err(e) => Step::Events(vec![Event::Unavailable {
                    why: e.message().into(),
                }]),
            },
            Effect::CheckPin { pin } => match self.0.check_pin(pin).await {
                Ok(ok) => Step::Events(vec![Event::PinChecked { ok }]),
                Err(e) => Step::Events(vec![Event::PinError {
                    why: e.message().into(),
                }]),
            },
            Effect::Call(c) => match self.0.call(c.clone()).await {
                Ok(()) => Step::Events(vec![]),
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
        Call::SetLockedHint { .. } => "SetLockedHint",
        Call::HoldInhibitor { .. } => "Inhibit",
        Call::Persist { .. } => "lock.yaml",
    }
}

/// Where the OS port comes from.
enum Source {
    /// This machine's.
    Real,
    /// A given one (tests).
    Fixed(Arc<dyn LockOs>),
}

/// A running agent: its driver and the loop's task.
type Running = (Arc<Driver<LockVm>>, TaskId);

pub struct LockBundle {
    source: Source,
    running: Mutex<HashMap<AgentId, Running>>,
}

impl LockBundle {
    /// On this machine's OS port.
    pub fn new() -> Self {
        LockBundle {
            source: Source::Real,
            running: Mutex::new(HashMap::new()),
        }
    }

    /// On a given port.
    pub fn with_port(port: Arc<dyn LockOs>) -> Self {
        LockBundle {
            source: Source::Fixed(port),
            running: Mutex::new(HashMap::new()),
        }
    }

    fn driver(&self, id: &AgentId) -> Option<Arc<Driver<LockVm>>> {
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
            Source::Real => sys::lock().await,
            Source::Fixed(p) => Arc::clone(p),
        };
        let running = driver::enter(
            &self.running,
            kernel,
            id,
            "lock_loop",
            LockVm::new(Config::default()),
            Arc::new(LockPort(port)),
        );
        json!({"running": running})
    }

    async fn state(&self, id: &AgentId) -> Value {
        match self.driver(id) {
            Some(d) => d.state().await,
            None => Machine::state(&LockVm::new(Config::default())),
        }
    }
}

impl LockBundle {
    /// An act verb: its arguments, as the payload the machine reads, run by the driver.
    async fn act(&self, id: &AgentId, verb: &str, args: &impl serde::Serialize) -> Value {
        match self.driver(id) {
            Some(d) => d.intent(verb, &driver::args(args)).await,
            None => driver::refusal(
                "unavailable",
                &crate::text("not_booted", &[("verb", verb), ("agent", "lock")]),
            ),
        }
    }
}

impl Default for LockBundle {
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

    /// No args. {available, why?, locked, has_pin, auto_lock_min (0 = off), failures (wrong PINs in a row), retry_at_ms|null (the epoch ms before which no PIN is looked at)}. A kiosk UI lock, not a security boundary.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct State {}

    /// Kernel lifecycle — starts the agent's loop (reads <home>/lock.yaml, follows the display session's Lock and Unlock, holds the sleep inhibitor). Returns {running}.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    pub struct Boot {}

    /// No args. Locks the screen; the agent's own view covers the page until `unlock`. Refused: unsupported (no PIN set), unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Lock {}

    /// args: pin (text, 4 to 12 digits). Opens the screen when the PIN is right; no effect when the screen is not locked or no PIN is set. After 5 wrong PINs in a row each further try waits 30 s, doubling to 15 min. Refused: wrong_pin, retry_later, bad_arg, busy, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Unlock {
        /// The PIN, text of 4 to 12 digits.
        #[schemars(schema_with = "secret_text")]
        pub pin: String,
    }

    /// args: new (text, 4 to 12 digits), old? (the current PIN; required when one is set). Refused: bad_arg, wrong_pin, retry_later, busy, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct SetPin {
        /// The new PIN, text of 4 to 12 digits.
        #[schemars(schema_with = "secret_text")]
        pub new: String,
        /// The current PIN; required when one is set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(schema_with = "secret_text")]
        pub old: Option<String>,
    }

    /// args: pin (the current PIN). Removes the PIN (and opens a locked screen); no effect when none is set. Refused: bad_arg, wrong_pin, retry_later, busy, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct ClearPin {
        /// The current PIN.
        #[schemars(schema_with = "secret_text")]
        pub pin: String,
    }

    /// args: minutes (whole number, 0 = off, at most 1440). The screen locks after that many minutes without `activity`. Refused: bad_arg, unavailable. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct SetAutoLock {
        /// Whole minutes, 0 = off, at most 1440.
        pub minutes: u64,
    }

    /// No args. The view's signal that a person is at the screen, taken at most once per 10 s; it moves the idle lock's deadline. Returns the state.
    #[derive(Debug, Deserialize, JsonSchema, Serialize)]
    #[serde(deny_unknown_fields)]
    pub struct Activity {}

    /// The fields a lock agent's record carries beside the ones every record has: none.
    #[derive(Debug, Deserialize, JsonSchema)]
    pub struct Record {}

    fantastic_kernel::record!(texts: super::SCHEMA_TEXTS; Record);

    fantastic_kernel::verbs! {
        texts: super::SCHEMA_TEXTS;
        "state" => State,
        "boot" => Boot,
        "lock" => Lock,
        "unlock" => Unlock,
        "set_pin" => SetPin,
        "clear_pin" => ClearPin,
        "set_auto_lock" => SetAutoLock,
        "activity" => Activity,
    }
}
use declared::Call as Verbs;

#[async_trait]
impl Handler for LockBundle {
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

    /// A PIN is recorded as `[secret]` only.
    fn payload_secret(&self, _payload: &Value) -> Vec<String> {
        ["pin", "new", "old"].map(str::to_string).to_vec()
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
            Verbs::Lock(a) => self.act(agent_id, "lock", &a).await,
            Verbs::Unlock(a) => self.act(agent_id, "unlock", &a).await,
            Verbs::SetPin(a) => self.act(agent_id, "set_pin", &a).await,
            Verbs::ClearPin(a) => self.act(agent_id, "clear_pin", &a).await,
            Verbs::SetAutoLock(a) => self.act(agent_id, "set_auto_lock", &a).await,
            Verbs::Activity(a) => self.act(agent_id, "activity", &a).await,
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
