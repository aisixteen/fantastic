//! THE DRIVER: one task per agent runs a pure ViewModel against its OS port.
//! Events in (OS reads, OS changes, intents, ticks), effects run through the
//! port, and after a `reduce` that changed the state a `{type: "state", state}`
//! goes to the agent itself (`kernel.emit`), so its watchers see it. At most one
//! such emit per 100 ms per agent, always the latest state.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use fantastic_kernel::{AgentId, Kernel, TaskId};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch, Mutex};
use tokio::time::Instant;

/// The debounce of `state` emits.
pub const DEBOUNCE: Duration = Duration::from_millis(100);
/// How often the ViewModel is told the time.
pub const TICK: Duration = Duration::from_secs(5);

/// A ViewModel, as the driver sees it.
pub trait Machine: Send + 'static {
    type Event: Send + 'static;
    type Effect: Send + 'static;
    /// The only mutation.
    fn reduce(&mut self, ev: Self::Event) -> Vec<Self::Effect>;
    /// What the views draw: the `state` reply.
    fn state(&self) -> Value;
    /// The first event of a boot: read everything.
    fn start() -> Self::Event;
    fn tick(now_ms: u64) -> Self::Event;
    /// A verb as an intent event; `None` when the agent has no such verb.
    fn intent(verb: &str, args: &Value) -> Option<Self::Event>;
}

/// What running one effect came to.
pub enum Step<E> {
    /// Events to feed back (a read's answer, a failure as `Unavailable`).
    Events(Vec<E>),
    /// The effect is a refusal of the verb in flight.
    Refused { reason: String, message: String },
}

/// A ViewModel's OS side.
#[async_trait]
pub trait Port<M: Machine>: Send + Sync + 'static {
    async fn run(&self, effect: M::Effect) -> Step<M::Event>;
    /// OS-side changes, until the port is dropped.
    fn changes(&self) -> mpsc::Receiver<M::Event>;
    /// The agent is deleted and its loop has ended: give back what the port took of the machine.
    async fn stop(&self) {}
}

struct Inner<M: Machine> {
    vm: M,
    port: Arc<dyn Port<M>>,
}

/// One running agent.
pub struct Driver<M: Machine> {
    inner: Mutex<Inner<M>>,
    state: watch::Sender<Value>,
}

/// The refusal a reply carries: `{error, reason}`.
pub fn refusal(reason: &str, message: &str) -> Value {
    json!({"error": message, "reason": reason})
}

/// The arguments of an act verb's typed call, as the payload object the machine reads
/// (no `type`).
pub fn args(call: &impl serde::Serialize) -> Value {
    serde_json::to_value(call).expect("a declared verb's arguments serialize")
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl<M: Machine> Driver<M> {
    /// Start the agent's loop (`kernel.spawn_task(id, name, …)`): the returned
    /// task id is what `on_delete` cancels.
    pub fn start(
        kernel: &Arc<Kernel>,
        id: &AgentId,
        task_name: &str,
        vm: M,
        port: Arc<dyn Port<M>>,
    ) -> (Arc<Self>, TaskId) {
        let (state, _) = watch::channel(vm.state());
        let drv = Arc::new(Driver {
            inner: Mutex::new(Inner { vm, port }),
            state,
        });
        let changes = drv.inner.try_lock().expect("fresh").port.changes();
        let task = kernel.spawn_task(
            id,
            task_name,
            run_loop(Arc::clone(&drv), Arc::clone(kernel), id.clone(), changes),
        );
        (drv, task)
    }

    /// The agent is deleted and its loop has ended: its port gives back what it took.
    pub async fn stop(&self) {
        let port = Arc::clone(&self.inner.lock().await.port);
        port.stop().await;
    }

    /// The state object, as the `state` verb answers it.
    pub async fn state(&self) -> Value {
        self.inner.lock().await.vm.state()
    }

    /// A verb: the state after its effects ran, or the refusal.
    pub async fn intent(&self, verb: &str, args: &Value) -> Value {
        let Some(ev) = M::intent(verb, args) else {
            return refusal("unhandled", &crate::text("unknown_verb", &[("verb", verb)]));
        };
        let refusal_of = self.feed(ev).await;
        match refusal_of {
            Some((reason, message)) => refusal(&reason, &message),
            None => self.state().await,
        }
    }

    /// Reduce one event and everything it asks for. The first refusal is returned.
    async fn feed(&self, ev: M::Event) -> Option<(String, String)> {
        let mut inner = self.inner.lock().await;
        let port = Arc::clone(&inner.port);
        let mut queue = std::collections::VecDeque::from([ev]);
        let mut refused = None;
        while let Some(ev) = queue.pop_front() {
            for effect in inner.vm.reduce(ev) {
                match port.run(effect).await {
                    Step::Events(v) => queue.extend(v),
                    Step::Refused { reason, message } => {
                        refused.get_or_insert((reason, message));
                    }
                }
            }
        }
        let now = inner.vm.state();
        drop(inner);
        self.state.send_if_modified(|v| {
            if *v == now {
                false
            } else {
                *v = now;
                true
            }
        });
        refused
    }
}

/// The running agents of a bundle: each one's driver and its loop's task.
pub type Running<M> =
    std::sync::Mutex<std::collections::HashMap<AgentId, (Arc<Driver<M>>, TaskId)>>;

/// Start agent `id`'s driver and keep it in `running`. The port may have taken its time to come:
/// an agent deleted meanwhile, or started by another boot, starts no second loop. Whether it runs.
pub fn enter<M: Machine>(
    running: &Running<M>,
    kernel: &Arc<Kernel>,
    id: &AgentId,
    task_name: &str,
    vm: M,
    port: Arc<dyn Port<M>>,
) -> bool {
    // the delete marks the agent before its `on_delete` asks for this lock: it finds the entry, or
    // the mark is seen here
    let mut running = running.lock().expect("running poisoned");
    if fantastic_kernel::lifecycle::deleted(kernel, id) {
        return false;
    }
    running
        .entry(id.clone())
        .or_insert_with(|| Driver::start(kernel, id, task_name, vm, port));
    true
}

async fn run_loop<M: Machine>(
    drv: Arc<Driver<M>>,
    kernel: Arc<Kernel>,
    id: AgentId,
    mut changes: mpsc::Receiver<M::Event>,
) {
    let mut seen = drv.state.subscribe();
    seen.mark_unchanged();
    drv.feed(M::start()).await;
    let mut tick = tokio::time::interval(TICK);
    tick.tick().await;
    let (mut open, mut due): (bool, Option<Instant>) = (true, None);
    loop {
        tokio::select! {
            ev = changes.recv(), if open => match ev {
                Some(ev) => { drv.feed(ev).await; }
                None => open = false,
            },
            _ = tick.tick() => { drv.feed(M::tick(now_ms())).await; }
            _ = seen.changed() => {
                // marked seen here, so the wake is not repeated; the emit reads the latest
                seen.borrow_and_update();
                if due.is_none() {
                    due = Some(Instant::now() + DEBOUNCE);
                }
            }
            _ = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                due = None;
                let state = seen.borrow().clone();
                kernel.emit(&id, json!({"type": "state", "state": state})).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};

    struct Quiet;
    impl Machine for Quiet {
        type Event = ();
        type Effect = ();
        fn reduce(&mut self, (): ()) -> Vec<()> {
            vec![]
        }
        fn state(&self) -> Value {
            json!({})
        }
        fn start() {}
        fn tick(_now_ms: u64) {}
        fn intent(_verb: &str, _args: &Value) -> Option<()> {
            None
        }
    }
    #[async_trait]
    impl Port<Quiet> for Quiet {
        async fn run(&self, (): ()) -> Step<()> {
            Step::Events(vec![])
        }
        fn changes(&self) -> mpsc::Receiver<()> {
            mpsc::channel(1).1
        }
    }

    /// A boot waits for its port; the agent may be deleted, or booted again, meanwhile.
    #[tokio::test]
    async fn a_boot_that_waited_starts_no_loop_for_a_deleted_agent_and_no_second_one() {
        let mut reg = fantastic_kernel::BundleRegistry::new();
        for module in [fantastic_core::HANDLER_MODULE, "quiet.tools"] {
            reg.register(module, fantastic_core::KernelStateBundle::default());
        }
        let k = Arc::clone(
            &bootstrap(reg, BootstrapOptions::in_memory())
                .expect("boots")
                .kernel,
        );
        let root = k.root().unwrap().id.clone();
        let op = |payload: Value| {
            let item = fantastic_kernel::Item::new(root.clone(), payload);
            let k = Arc::clone(&k);
            async move {
                let r = fantastic_kernel::test_support::send_settled(&k, vec![item]).await;
                assert!(r[0].result.get("error").is_none(), "{}", r[0].result);
            }
        };
        op(json!({"type": "create_agent", "parent_id": root.0, "id": "one", "handler_module": "quiet.tools"})).await;
        let running = std::sync::Mutex::new(std::collections::HashMap::new());
        let id = AgentId::from("one");
        let boot = || enter(&running, &k, &id, "quiet_loop", Quiet, Arc::new(Quiet));
        assert!(boot() && boot());
        let (_, task) = running.lock().unwrap().remove(&id).expect("one loop");
        k.cancel_task(&task).await;
        op(json!({"type": "delete_agent", "id": "one"})).await;
        assert!(!boot(), "a deleted agent does not run");
        assert!(running.lock().unwrap().is_empty());
    }
}
