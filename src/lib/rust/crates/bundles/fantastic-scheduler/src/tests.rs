//! Unit tests for this bundle crate.
//!
//! All tests drive through `kernel.send`, with a `fantastic-file`
//! agent as the loader's discovered store. That exercises the real
//! wire path the scheduler uses in production, not a stub.

use super::*;
use fantastic_kernel::bundle::Handler;
use fantastic_kernel::Agent;
use fantastic_kernel::Item;
use serde_json::Map;
use std::path::PathBuf;
use tempfile::TempDir;

/// Per-test agent id, derived from its tempdir name (already unique by
/// `mktemp` semantics).
fn scheduler_id_for(tmp: &TempDir) -> String {
    format!(
        "sch_{}",
        tmp.path()
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
            .replace('.', "_")
    )
}

fn now() -> f64 {
    now_secs()
}

/// What a probe target saw when it was hit: when, and the scheduler's
/// persisted `schedules.yaml` at that instant (when a capture path is set).
type Seen = (f64, Option<Value>);

/// Every probe hit so far, keyed by probe agent id.
#[derive(Clone, Default)]
struct Hits(
    Arc<Mutex<HashMap<String, Seen>>>,
    /// How many times each probe was called (`hit` or `check`), by probe agent id.
    Arc<Mutex<HashMap<String, usize>>>,
    /// The messages still unread: `(probe, sender, payload)`.
    Arc<Mutex<Vec<(String, String, Value)>>>,
    /// The probes still booting: they cannot say yet what is unread.
    Arc<Mutex<Vec<String>>>,
);

impl Hits {
    fn count(&self, id: &str) -> usize {
        self.1.lock().unwrap().get(id).copied().unwrap_or(0)
    }
    fn counted(&self, id: &str) {
        *self.1.lock().unwrap().entry(id.to_string()).or_insert(0) += 1;
    }
    fn get(&self, id: &str) -> Option<Seen> {
        self.0.lock().unwrap().get(id).cloned()
    }
    fn has(&self, id: &str) -> bool {
        self.0.lock().unwrap().contains_key(id)
    }
    fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// A probe target: `hit` records when it ran (optionally blocking `block`
/// seconds) so the tests can measure the scheduler's fire discipline.
struct ProbeBundle {
    hits: Hits,
    capture: Option<PathBuf>,
}

fantastic_kernel::stand_in_verbs!(probe_verbs {
    HitV "hit" { block: Option<f64> },
    CheckV "check" { reply: Option<serde_json::Value>, block: Option<f64> },
    SendV "send" { text: Option<String>, client_id: String },
});

#[async_trait]
impl Handler for ProbeBundle {
    type Call = probe_verbs::Call;
    fn name(&self) -> &str {
        "sched_probe"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        probe_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    fn unread(
        &self,
        agent_id: &AgentId,
        from: &AgentId,
        payload: &Value,
        _kernel: &Kernel,
    ) -> Option<bool> {
        if self.hits.3.lock().unwrap().contains(&agent_id.to_string()) {
            return None;
        }
        let one = (agent_id.to_string(), from.to_string(), payload.clone());
        Some(self.hits.2.lock().unwrap().contains(&one))
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            probe_verbs::Call::Reflect(_) => Ok(Some(
                json!({"id": agent_id.as_str(), "sentence": "scheduler probe", "verbs": {}}),
            )),
            probe_verbs::Call::HitV(hit) => {
                let doc = self
                    .capture
                    .as_ref()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .and_then(|s| fantastic_kernel::yaml_io::load(&s).ok());
                self.hits
                    .0
                    .lock()
                    .unwrap()
                    .insert(agent_id.as_str().to_string(), (now(), doc));
                self.hits.counted(agent_id.as_str());
                if let Some(b) = hit.block {
                    tokio::time::sleep(Duration::from_secs_f64(b)).await;
                }
                Ok(Some(json!({"hit": agent_id.as_str()})))
            }
            // A CHECK: answers whatever `reply` it was given, after `block` seconds
            probe_verbs::Call::CheckV(c) => {
                self.hits.counted(agent_id.as_str());
                if let Some(b) = c.block {
                    tokio::time::sleep(Duration::from_secs_f64(b)).await;
                }
                Ok(Some(c.reply.unwrap_or(Value::Null)))
            }
            // AN AI'S ACCEPT, as ai-core answers it: the message is stored and
            // acked at once; its pass runs on, on its own, long after
            probe_verbs::Call::SendV(send) => {
                self.hits
                    .0
                    .lock()
                    .unwrap()
                    .insert(agent_id.as_str().to_string(), (now(), None));
                tokio::spawn(async {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                });
                Ok(Some(
                    json!({"accepted": true, "re": 7, "client_id": send.client_id}),
                ))
            }
        }
    }
}

/// A kernel with the loader's store (a file agent at `.fantastic`) and a
/// scheduler that fires against `kernel_state` (its $parent — no grant needed).
async fn mk_kernel(tmp: &TempDir) -> (Arc<Kernel>, AgentId) {
    let (kernel, sch, _hits) = mk_probed(tmp, &[], None, true).await;
    (kernel, sch)
}

/// A kernel with (optionally) the store, `probes` probe targets and a
/// scheduler (tick 0.1s) granted to call them — both sides of the deny-all
/// gate opened. `capture` makes every hit read that file.
async fn mk_probed(
    tmp: &TempDir,
    probes: &[&str],
    capture: Option<PathBuf>,
    with_store: bool,
) -> (Arc<Kernel>, AgentId, Hits) {
    let hits = Hits::default();
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(HANDLER_MODULE, SchedulerBundle);
    // THE ROOT LOADER serves `persist_blob`/`load_blob` now (they left the
    // kernel-verb set), so a kernel whose root answers them must have it.
    kernel.bundles.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    kernel
        .bundles
        .register("file_bridge.tools", fantastic_file::FileBundle::default());
    kernel.bundles.register(
        "sched_probe.tools",
        ProbeBundle {
            hits: hits.clone(),
            capture,
        },
    );
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some(fantastic_core::HANDLER_MODULE.to_string()),
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(Arc::clone(&root));
    let sch_id = scheduler_id_for(tmp);
    if with_store {
        let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
                AgentId::from("kernel_state"),
                json!({
                    "type":"create_agent",
                    "parent_id": "kernel",
                    "handler_module":"file_bridge.tools", "allow": ["."],
                    "id": format!("ff_{sch_id}"),
                    "root": tmp.path().join(".fantastic").to_string_lossy(),
                }),
            ), Item::new(AgentId::from("kernel_state"), json!({"type": "update_agent", "id": "kernel_state", "store_id": format!("ff_{sch_id}")}))])
            .await
            .remove(0)
            .result;
        assert!(r.get("error").is_none(), "store: {r}");
    }
    let mut can = Map::new();
    for p in probes {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel_state"),
                json!({
                    "type":"create_agent",
                    "parent_id": "kernel",
                    "handler_module":"sched_probe.tools",
                    "id": p,
                }),
            )],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "probe {p}: {r}");
        can.insert((*p).to_string(), json!({"call": ["*"]}));
    }
    // Nothing to wire: the scheduler persists THROUGH the loader.
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type":"create_agent",
                "parent_id": "kernel",
                "handler_module":HANDLER_MODULE,
                "id": sch_id,
                "can": can,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "scheduler: {r}");
    (kernel, AgentId::from(sch_id.as_str()), hits)
}

async fn schedule(
    kernel: &Arc<Kernel>,
    sch: &AgentId,
    target: &str,
    interval: u64,
    extra: Value,
) -> Value {
    let mut payload = json!({
        "type": "schedule",
        "target": target,
        "payload": {"type": "hit"},
        "interval_seconds": interval,
    });
    if let Some(obj) = extra.as_object() {
        for (k, v) in obj {
            if k == "hit" {
                payload["payload"]
                    .as_object_mut()
                    .unwrap()
                    .extend(v.as_object().cloned().unwrap_or_default());
            } else {
                payload[k] = v.clone();
            }
        }
    }
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(sch.clone(), payload)])
        .await
        .remove(0)
        .result
}

async fn wait_for(mut pred: impl FnMut() -> bool, secs: f64) -> bool {
    let deadline = now() + secs;
    while now() < deadline {
        if pred() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    pred()
}

/// Stop a scheduler's tick loop the way an operator would.
///
/// `shutdown` is NOT a verb — it answers
/// `scheduler: unknown type 'shutdown'`. The tick loop is a kernel TASK, so the way
/// to stop one is to cancel that task (or delete the agent, which does the same
/// through `on_delete`).
async fn stop_tick(kernel: &Arc<Kernel>, sch: &AgentId) {
    let ids: Vec<fantastic_kernel::TaskId> = kernel
        .tasks
        .rows()
        .iter()
        .filter(|r| r["verb"] == "tick_loop" && r["agent"] == sch.as_str())
        .filter_map(|r| r["id"].as_i64().map(fantastic_kernel::TaskId))
        .collect();
    for id in ids {
        kernel.cancel_task(&id).await;
    }
}

#[tokio::test]
async fn reflect_reports_state() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], sch.as_str());
    assert_eq!(r["paused"], false);
    // `create_agent` auto-fires boot (see
    // lifecycle::create_from_payload), so the tick loop is running by
    // reflect time.
    assert_eq!(r["running"], true);
}

#[tokio::test]
async fn boot_succeeds_without_store_schedule_failfasts() {
    // Boot never needs a store: the tick loop starts; the first WRITE
    // surfaces the loader's error, and nothing lingers in the cache.
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, _hits) = mk_probed(&tmp, &[], None, false).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["running"], true, "{r}");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({
                "type": "schedule",
                "target": "kernel_state",
                "payload": {"type": "list_agents"},
                "interval_seconds": 5,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    let err = r["error"].as_str().unwrap_or_default();
    assert!(err.starts_with("scheduler.schedule:"), "{r}");
    assert!(err.contains("no store"), "{r}");
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(listed["schedules"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn schedule_persists_and_lists() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({
                "type": "schedule",
                "target": "kernel_state",
                "payload": {"type": "list_agents"},
                "interval_seconds": 5,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    let sid = r["schedule_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string();
    assert!(sid.starts_with("sch_"));
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    let schedules = listed["schedules"].as_array().unwrap();
    assert!(schedules.iter().any(|s| s["id"] == sid));
    // schedules.yaml exists on disk via the loader's store.
    assert!(tmp
        .path()
        .join(format!(".fantastic/agents/{}/schedules.yaml", sch))
        .exists());
}

#[tokio::test]
async fn schedule_requires_target_and_payload_type() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "interval_seconds": 5, "payload": {"type": "ping"}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], "missing_arg", "{r}");
    assert!(r["error"].as_str().unwrap().contains("target"), "{r}");
    let r2 = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "kernel_state"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r2["reason"], "missing_arg", "{r2}");
    assert!(r2["error"].as_str().unwrap().contains("payload"), "{r2}");
    // a call without a `type` is refused by name, by the declaration
    let r3 = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "kernel_state", "payload": {}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(
        r3["error"].as_str().unwrap().contains("payload.type"),
        "{r3}"
    );
    // an empty `type` is no verb: a rule the type cannot say
    let r4 = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "kernel_state", "payload": {"type": ""}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r4["reason"], "bad_arg", "{r4}");
    assert_eq!(r4["arg"], "payload.type", "{r4}");
}

#[tokio::test]
async fn schedule_rejects_a_bad_timeout() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    for bad_value in [json!(0), json!(-1), json!("0"), json!("soon"), json!(true)] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                sch.clone(),
                json!({
                    "type": "schedule",
                    "target": "kernel_state",
                    "payload": {"type": "list_agents"},
                    "fire_timeout": bad_value,
                }),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["reason"], "bad_arg", "{r}");
        assert_eq!(r["arg"], "fire_timeout", "{r}");
    }
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(listed["schedules"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn unschedule_removes() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({
                "type": "schedule",
                "target": "kernel_state",
                "payload": {"type": "list_agents"},
                "interval_seconds": 5,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    let sid = r["schedule_id"].as_str().unwrap().to_string();
    let removed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "unschedule", "schedule_id": sid}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(removed["removed"], true);
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(listed["schedules"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn pause_resume_flips_meta() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    // `fantastic_kernel::test_support::update(&kernel, id, paused=…)`: each flip publishes the `updated`
    // state event the root loader persists from.
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let _tap = kernel.add_state_subscriber(Arc::new(move |ev, _| {
        sink.lock().unwrap().push(ev.clone());
    }));
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "pause"}))],
    )
    .await
    .remove(0)
    .result;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["paused"], true);
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "resume"}))],
    )
    .await
    .remove(0)
    .result;
    let r2 = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r2["paused"], false);
    let flips = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|e| {
            e["agent_id"] == json!(sch.0)
                && e["kind"] == "updated"
                && e["changed"] == json!(["paused"])
        })
        .count();
    assert_eq!(flips, 2, "pause and resume each publish `updated`");
}

/// `tick_now` answers the fire's OUTCOME: `{type:'tick'}` sent to an AI agent,
/// which has no such verb, is a refusal `{fired:true}` alone would hide.
#[tokio::test]
async fn tick_now_reports_a_refused_fire() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({
                "type": "schedule",
                "target": "ghost",
                "payload": {"type": "tick"},
                "interval_seconds": 999_999,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    let sid = r["schedule_id"].as_str().unwrap().to_string();
    let fired = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "tick_now", "schedule_id": sid}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(fired["fired"], true, "{fired}");
    let said = if fired["error"].is_null() {
        fired["result"]["error"].clone()
    } else {
        fired["error"].clone()
    };
    assert!(said.to_string().contains("ghost"), "{fired}");
}

/// A FIRE TO AN AI SETTLES WITH ITS ACK (#795): the fire is a message; the AI's
/// accept is its settle, recorded in the history and answered by `tick_now`, and
/// nothing waits for the AI's pass. The stored payload names no client, which the AI's
/// `send` requires (#920): the fire names the scheduler.
#[tokio::test]
async fn a_fire_to_an_ai_settles_with_its_ack() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_ai"], None, true).await;
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "p_ai", "payload": {"type": "send", "text": "tick"},
                   "interval_seconds": 999_999}),
        )])
        .await
        .remove(0)
        .result;
    let sid = r["schedule_id"].as_str().unwrap().to_string();
    let t0 = std::time::Instant::now();
    let fired = tokio::time::timeout(
        Duration::from_secs(5),
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                sch.clone(),
                json!({"type": "tick_now", "schedule_id": sid}),
            )],
        ),
    )
    .await
    .expect("tick_now settles with the fire's ack")
    .remove(0)
    .result;
    assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
    assert_eq!(fired["fired"], true, "{fired}");
    assert_eq!(fired["result"]["accepted"], true, "{fired}");
    assert_eq!(fired["result"]["client_id"], sch.as_str(), "{fired}");
    assert!(
        hits.0.lock().unwrap().contains_key("p_ai"),
        "the message reached the AI"
    );
    let hist = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "history", "schedule_id": sid}),
        )],
    )
    .await
    .remove(0)
    .result;
    let entries = hist["entries"]
        .as_array()
        .or_else(|| hist["history"].as_array())
        .cloned()
        .unwrap_or_default();
    assert!(
        entries.iter().any(|e| e["result"]["accepted"] == true),
        "the history records the ack: {hist}"
    );
}

#[tokio::test]
async fn tick_now_fires_immediately_and_appends_history() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({
                "type": "schedule",
                "target": "kernel_state",
                "payload": {"type": "list_agents"},
                "interval_seconds": 999_999,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    let sid = r["schedule_id"].as_str().unwrap().to_string();
    let fired = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "tick_now", "schedule_id": sid}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(fired["fired"], true);
    // exactly one of the two: the target's answer, or why it did not answer
    assert!(
        fired.get("result").is_some() != fired.get("error").is_some(),
        "{fired}"
    );
    let hist = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "history", "limit": 10}),
        )],
    )
    .await
    .remove(0)
    .result;
    let entries = hist["history"].as_array().unwrap();
    assert!(!entries.is_empty());
    assert_eq!(entries[0]["target"], "kernel_state");
}

#[tokio::test]
async fn tick_loop_fires_due_schedule() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    // Schedule with a 0-interval (loop will fire on first tick).
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({
                "type": "schedule",
                "target": "kernel_state",
                "payload": {"type": "list_agents"},
                "interval_seconds": 1,
            }),
        )],
    )
    .await
    .remove(0)
    .result;
    let sid = r["schedule_id"].as_str().unwrap().to_string();
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    // the loop fires at the schedule's due time → wait ~1.5s for at least one fire.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    stop_tick(&kernel, &sch).await;
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    let sched = listed["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid)
        .unwrap()
        .clone();
    let run_count = sched["run_count"].as_u64().unwrap();
    assert!(
        run_count >= 1,
        "expected ≥1 fire after 1.5s, got run_count={run_count}",
    );
}

#[tokio::test]
async fn due_schedules_fire_as_one_concurrent_batch() {
    // Two due schedules; the FIRST one blocks 0.3s. Sequential firing would
    // start the second ≥0.3s after the first; one batch starts both together.
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_slow", "p_fast"], None, true).await;
    // BOTH DUE when the loop looks: it fires at each schedule's exact due time (no
    // tick to coalesce on), so the two are made due while the scheduler is paused,
    // and the resume wakes it to one batch.
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "pause"}))],
    )
    .await;
    let r1 = schedule(&kernel, &sch, "p_slow", 1, json!({"hit": {"block": 0.3}})).await;
    let r2 = schedule(&kernel, &sch, "p_fast", 1, json!({})).await;
    assert!(r1["schedule_id"].is_string(), "{r1}");
    assert!(r2["schedule_id"].is_string(), "{r2}");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "resume"}))],
    )
    .await;
    let both = wait_for(|| hits.has("p_slow") && hits.has("p_fast"), 3.0).await;
    stop_tick(&kernel, &sch).await;
    assert!(both, "both probes must be hit");
    let gap = hits.get("p_fast").unwrap().0 - hits.get("p_slow").unwrap().0;
    assert!(
        gap.abs() < 0.25,
        "not one batch: fast started {gap:.3}s after slow"
    );
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    for s in listed["schedules"].as_array().unwrap() {
        assert!(s["run_count"].as_u64().unwrap() >= 1, "{s}");
    }
}

#[tokio::test]
async fn a_slow_fire_does_not_delay_another_due_schedule() {
    // The loop hands each fire off and goes on (#722): while a fire to a slow
    // target is out, another schedule that comes due fires at its own time and its
    // `schedule_fired` is recorded when it settles, ahead of the slow one's.
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_slow", "p_fast"], None, true).await;
    let slow = schedule(&kernel, &sch, "p_slow", 1, json!({"hit": {"block": 5.0}})).await;
    let slow_id = slow["schedule_id"].as_str().unwrap().to_string();
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await;
    assert!(
        wait_for(|| hits.has("p_slow"), 3.0).await,
        "the slow probe was never hit"
    );
    // due one second after it is made, while the slow fire is still out
    let fast = schedule(&kernel, &sch, "p_fast", 1, json!({})).await;
    let fast_id = fast["schedule_id"].as_str().unwrap().to_string();
    let made = now();
    let fired = wait_for(|| hits.has("p_fast"), 3.0).await;
    let history = |sid: String| {
        let kernel = Arc::clone(&kernel);
        let sch = sch.clone();
        async move {
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(
                    sch,
                    json!({"type": "history", "schedule_id": sid}),
                )],
            )
            .await
            .remove(0)
            .result
        }
    };
    let mut recorded = false;
    for _ in 0..40 {
        if history(fast_id.clone()).await["count"]
            .as_u64()
            .unwrap_or(0)
            >= 1
        {
            recorded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let slow_history = history(slow_id).await;
    stop_tick(&kernel, &sch).await;
    assert!(fired, "the fast schedule waited on the slow fire");
    let at = hits.get("p_fast").unwrap().0;
    assert!(
        at - made < 2.0,
        "fast fired {:.3}s after it was made",
        at - made
    );
    assert!(recorded, "the fast fire was not recorded when it settled");
    assert_eq!(slow_history["count"], 0, "{slow_history}");
}

#[tokio::test]
async fn each_fire_of_one_batch_is_recorded_when_it_settles() {
    // Two schedules due in ONE tick (#722): the fast fire's `schedule_fired` is
    // recorded when the fast fire settles, while the slow fire of the same batch is
    // still out — not when the whole batch settles.
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_slow", "p_fast"], None, true).await;
    // both made due while paused, so the resume wakes the loop to one batch
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "pause"}))],
    )
    .await;
    let slow = schedule(&kernel, &sch, "p_slow", 1, json!({"hit": {"block": 4.0}})).await;
    let fast = schedule(&kernel, &sch, "p_fast", 1, json!({})).await;
    let slow_id = slow["schedule_id"].as_str().unwrap().to_string();
    let fast_id = fast["schedule_id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "resume"}))],
    )
    .await;
    let both = wait_for(|| hits.has("p_slow") && hits.has("p_fast"), 3.0).await;
    let count = |sid: String| {
        let kernel = Arc::clone(&kernel);
        let sch = sch.clone();
        async move {
            fantastic_kernel::test_support::send_settled(
                &kernel,
                vec![Item::new(
                    sch,
                    json!({"type": "history", "schedule_id": sid}),
                )],
            )
            .await
            .remove(0)
            .result["count"]
                .as_u64()
                .unwrap_or(0)
        }
    };
    let mut recorded = false;
    for _ in 0..30 {
        if count(fast_id.clone()).await >= 1 {
            recorded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let slow_count = count(slow_id).await;
    stop_tick(&kernel, &sch).await;
    assert!(both, "both probes must be hit");
    let gap = hits.get("p_fast").unwrap().0 - hits.get("p_slow").unwrap().0;
    assert!(
        gap.abs() < 0.25,
        "not one batch: fast started {gap:.3}s after slow"
    );
    assert!(
        recorded,
        "the fast fire waited on the slow fire of its batch to be recorded"
    );
    assert_eq!(slow_count, 0, "the slow fire settled early");
}

#[tokio::test]
async fn next_run_is_persisted_before_the_fire() {
    // The probe reads schedules.yaml the moment it is hit: the store must
    // already hold the bumped run_count/next_run (persist-BEFORE-fire).
    let tmp = TempDir::new().unwrap();
    let sch_id = scheduler_id_for(&tmp);
    let capture = tmp
        .path()
        .join(format!(".fantastic/agents/{sch_id}/schedules.yaml"));
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_cap"], Some(capture), true).await;
    let r = schedule(&kernel, &sch, "p_cap", 1, json!({})).await;
    let sid = r["schedule_id"].as_str().unwrap().to_string();
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await;
    let hit = wait_for(|| hits.has("p_cap"), 3.0).await;
    stop_tick(&kernel, &sch).await;
    assert!(hit, "probe must be hit");
    let (at, doc) = hits.get("p_cap").unwrap();
    let doc = doc.expect("store had no schedules.yaml at fire time");
    let rec = doc
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid)
        .cloned()
        .unwrap();
    assert_eq!(rec["run_count"], 1, "{rec}");
    assert!(
        rec["next_run"].as_f64().unwrap() > at - 0.5,
        "{rec} at {at}"
    );
}

#[tokio::test]
async fn a_schedule_timeout_bounds_its_fire() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, _hits) = mk_probed(&tmp, &["p_hang"], None, true).await;
    let r = schedule(
        &kernel,
        &sch,
        "p_hang",
        60,
        json!({"fire_timeout": 0.1, "hit": {"block": 2.0}}),
    )
    .await;
    let sid = r["schedule_id"].as_str().unwrap().to_string();
    assert_eq!(r["schedule"]["fire_timeout"], 0.1, "{r}");
    let t0 = now();
    let fired = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "tick_now", "schedule_id": sid}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(fired["fired"], true, "{fired}");
    assert!(
        now() - t0 < 1.5,
        "fire was not bounded by the schedule timeout"
    );
    let h = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "history", "schedule_id": sid}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(h["count"], 1, "{h}");
    let err = h["history"][0]["error"].as_str().unwrap_or_default();
    assert!(err.contains("timed_out"), "{h}");
}

#[tokio::test]
async fn non_int_args_are_bad_arg_refusals() {
    // A present-but-wrong number is a TYPO, not a new default:
    // `interval_seconds: "60"` must never schedule hourly what the caller wrote
    // as per-minute.
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, _hits) = mk_probed(&tmp, &["p_x"], None, true).await;
    for bad_value in [
        json!("1.5"),
        json!(1.5),
        json!(true),
        json!(null),
        json!(0),
        json!(-1),
        json!([60]),
    ] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                sch.clone(),
                json!({
                    "type": "schedule", "target": "p_x", "payload": {"type": "hit"},
                    "interval_seconds": bad_value.clone(),
                }),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["reason"], json!("bad_arg"), "{bad_value}: {r}");
        assert_eq!(r["arg"], json!("interval_seconds"), "{bad_value}: {r}");
    }
    // Nothing was scheduled by a refused call.
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(listed["schedules"], json!([]), "{listed}");
    // ABSENT still takes the documented default (60s), and is NOT refused.
    let ok = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "p_x", "payload": {"type": "hit"}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(ok["schedule"]["interval_seconds"], json!(60), "{ok}");

    for bad_value in [
        json!("all"),
        json!(2.0),
        json!(true),
        json!(null),
        json!(0),
        json!(100000),
    ] {
        let h = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                sch.clone(),
                json!({"type": "history", "limit": bad_value.clone()}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(h["reason"], json!("bad_arg"), "{bad_value}: {h}");
        assert_eq!(h["arg"], json!("limit"), "{bad_value}: {h}");
    }
    // a `limit` above 500 is refused by the declared maximum (in the loop above).
    // ABSENT `limit` is the default page, not a refusal.
    let h = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "history"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(
        h.get("history").is_some() && h.get("reason").is_none(),
        "{h}"
    );
}

#[tokio::test]
async fn schedule_refuses_a_non_object_payload() {
    // #136 — `payload: [1]` can never carry a `type`; say so as an ARG error.
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, _hits) = mk_probed(&tmp, &["p_x"], None, true).await;
    for bad_value in [json!([1]), json!("hit"), json!(7)] {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                sch.clone(),
                json!({"type": "schedule", "target": "p_x", "payload": bad_value.clone()}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["reason"], json!("bad_arg"), "{bad_value}: {r}");
        assert_eq!(r["arg"], json!("payload"), "{bad_value}: {r}");
    }
}

#[tokio::test]
async fn an_idle_scheduler_never_wakes_and_a_change_wakes_it() {
    // No idle wakeups: with nothing to wait for the loop
    // waits on a change; a schedule, or the record's own `paused` flipped by
    // update_agent, wakes it.
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_idle"], None, true).await;
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    // no schedule: nothing fires, and nothing is read on a timer
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "p_idle", "payload": {"type": "hit"}, "interval_seconds": 1}),
        )])
        .await
        .remove(0)
        .result;
    assert!(r.get("schedule_id").is_some(), "{r}");
    assert!(
        wait_for(|| hits.has("p_idle"), 3.0).await,
        "a schedule woke nothing"
    );
    let up = |paused: bool| {
        Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": sch.as_str(), "paused": paused}),
        )
    };
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![up(true)]).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    hits.clear();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!hits.has("p_idle"), "fired while paused");
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![up(false)]).await;
    assert!(
        wait_for(|| hits.has("p_idle"), 3.0).await,
        "an update_agent resume woke nothing"
    );
    stop_tick(&kernel, &sch).await;
}

// ─── exact texts and layouts ──────────────────────────────────

/// `reflect` renders every declared verb, in declaration order, with its arguments.
#[tokio::test]
async fn reflect_renders_every_declared_verb() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    let verbs = r["verbs"].as_object().expect("verbs block");
    for name in [
        "boot",
        "schedule",
        "unschedule",
        "list",
        "pause",
        "resume",
        "tick_now",
        "history",
    ] {
        assert!(verbs.contains_key(name), "{name} missing: {r}");
    }
    // the nine declared (`boot` and `shutdown` among them), and the `reflect` every agent answers
    assert_eq!(verbs.len(), 10, "{r}");
    let unschedule = verbs["unschedule"].as_str().unwrap();
    assert!(
        unschedule.starts_with("args: schedule_id:string of at least 1 character(s) (req)"),
        "{unschedule}"
    );
    let schedule = verbs["schedule"].as_str().unwrap();
    assert!(
        schedule.contains("interval_seconds:int >= 1 (default 60)"),
        "{schedule}"
    );
    assert!(schedule.contains("fire_timeout:number"), "{schedule}");
    let history = verbs["history"].as_str().unwrap();
    assert!(
        history.contains("limit:int >= 1 <= 500 (default 100)"),
        "{history}"
    );
}

/// Refusals quote with `quote_str`.
#[tokio::test]
async fn refusal_text_quotes_values_with_quote_str() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "tick_now", "schedule_id": "nope"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["error"], "schedule 'nope' not found");
    // An id that is no text is refused by name.
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "tick_now", "schedule_id": 7}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "schedule_id", "{r}");
}

/// `boot` is idempotent and says only `{running:true}`; a caller cannot
/// branch on whether it was the first.
#[tokio::test]
async fn boot_twice_replies_running_only() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    for _ in 0..2 {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(sch.clone(), json!({"type": "boot"}))],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r, json!({"running": true}), "{r}");
    }
    stop_tick(&kernel, &sch).await;
}

/// A call with a fault is refused by the declaration, naming the argument.
#[tokio::test]
async fn schedule_faults_are_named_by_the_declaration() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let call = |p: Value| {
        let kernel = Arc::clone(&kernel);
        let sch = sch.clone();
        async move {
            fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(sch, p)])
                .await
                .remove(0)
                .result
        }
    };
    let r = call(json!({"type": "schedule", "interval_seconds": "hourly",
                        "target": "kernel_state", "payload": {"type": "ping"}}))
    .await;
    assert_eq!(r["arg"], "interval_seconds", "{r}");
    let r = call(json!({"type": "schedule", "target": "kernel_state", "payload": [1]})).await;
    assert_eq!(r["arg"], "payload", "{r}");
    let r = call(json!({"type": "schedule", "payload": {"type": "ping"}})).await;
    assert_eq!(r["reason"], "missing_arg", "{r}");
    assert!(r["error"].as_str().unwrap().contains("target"), "{r}");
    // a target is text: a number is refused, not stored
    let r = call(json!({"type": "schedule", "target": 7, "payload": {"type": "ping"}})).await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "target", "{r}");
    // an argument the verb does not take is refused by name
    let r = call(json!({"type": "schedule", "target": "kernel_state",
                        "payload": {"type": "ping"}, "in": 20}))
    .await;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    assert_eq!(r["arg"], "in", "{r}");
}

/// `timeout` is stored AS SENT: an int `5` stays `5`, it does not become
/// `5.0` on its way through an `f64`.
#[tokio::test]
async fn an_int_timeout_stays_an_int() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "kernel_state",
                   "payload": {"type": "list_agents"}, "fire_timeout": 5}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["schedule"]["fire_timeout"], json!(5), "{r}");
    assert!(r["schedule"]["fire_timeout"].is_i64(), "{r}");
}

/// `schedule_id` is text with at least one character; anything else is refused by name.
#[tokio::test]
async fn schedule_id_must_be_text() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let call = |p: Value| {
        let kernel = Arc::clone(&kernel);
        let sch = sch.clone();
        async move {
            fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(sch, p)])
                .await
                .remove(0)
                .result
        }
    };
    for verb in ["unschedule", "tick_now", "pause", "resume", "history"] {
        // an explicit `null` is an argument left out: only the required verbs refuse it
        let nulls = matches!(verb, "unschedule" | "tick_now");
        for wrong in [json!(""), json!(null), json!(0), json!(7)] {
            if wrong.is_null() && !nulls {
                continue;
            }
            let r = call(json!({"type": verb, "schedule_id": wrong.clone()})).await;
            assert!(
                ["bad_arg", "missing_arg"].contains(&r["reason"].as_str().unwrap_or("")),
                "{verb} {wrong}: {r}"
            );
            assert_eq!(r["arg"], "schedule_id", "{verb} {wrong}: {r}");
        }
    }
    for verb in ["unschedule", "tick_now"] {
        let r = call(json!({"type": verb})).await;
        assert_eq!(r["reason"], "missing_arg", "{verb}: {r}");
    }
    // absent on pause is the WHOLE-SCHEDULER form
    let r = call(json!({"type": "pause"})).await;
    assert_eq!(r["scheduler_id"], sch.as_str(), "{r}");
}

/// `paused` on the record is a bool; any other value is refused at the write.
#[tokio::test]
async fn paused_record_field_is_a_bool() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": sch.as_str(), "paused": "no"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], "bad_arg", "{r}");
    let r = reflect_reply(&sch, &kernel);
    assert_eq!(r["paused"], false, "{r}");
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": sch.as_str(), "paused": true}),
        )],
    )
    .await;
    let r = reflect_reply(&sch, &kernel);
    assert_eq!(r["paused"], true, "{r}");
}

/// The sidecar bytes are a block YAML sequence,
/// indent 2, key order kept, unicode verbatim (`allow_unicode`).
#[tokio::test]
async fn schedules_sidecar_is_a_block_yaml_sequence() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "córe",
                   "payload": {"type": "list_agents"}}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r["schedule_id"].is_string(), "{r}");
    let body = std::fs::read_to_string(
        tmp.path()
            .join(format!(".fantastic/agents/{}/schedules.yaml", sch.as_str())),
    )
    .expect("schedules.yaml");
    assert!(body.starts_with("- id: "), "{body}");
    assert!(body.contains("\n  target: córe\n"), "{body}");
    assert!(
        body.contains("\n  payload:\n    type: list_agents\n"),
        "{body}"
    );
}

/// `delete_agent` evicts the process schedule cache
/// (`on_delete`): an agent recreated under the same id in the same
/// process starts empty instead of inheriting its predecessor's schedules.
#[tokio::test]
async fn recreated_scheduler_drops_the_process_cache() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            sch.clone(),
            json!({"type": "schedule", "target": "kernel_state", "payload": {"type": "list_agents"}}),
        )])
        .await
        .remove(0)
        .result;
    let sid = r["schedule_id"].clone();
    assert!(sid.is_string(), "{r}");
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": sch.as_str()}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        schedulers(&kernel).cache().get(&sch).map(Vec::len),
        None,
        "delete evicts the process cache"
    );
}

/// A non-`completed` fire reads `<status>: <detail>`, and no detail reads the status
/// alone. `completed` keeps `error` null even when the reply itself carries an
/// `error` key: the STATUS is the verdict.
#[test]
fn cancelled_fire_error_reads_the_status() {
    assert_eq!(
        fire_outcome(Status::Cancelled, Value::Null),
        (Value::Null, json!("cancelled"))
    );
    assert_eq!(
        fire_outcome(Status::Cancelled, json!({})),
        (Value::Null, json!("cancelled"))
    );
    assert_eq!(
        fire_outcome(Status::TimedOut, json!({"error": "gone"})),
        (Value::Null, json!("timed_out: gone"))
    );
    // A non-object result is its JSON text.
    assert_eq!(
        fire_outcome(Status::Failed, json!([1, "x"])),
        (Value::Null, json!("failed: [1,\"x\"]"))
    );
    // `completed` carries the reply through and leaves `error` null.
    assert_eq!(
        fire_outcome(Status::Completed, json!({"error": "domain said no"})),
        (json!({"error": "domain said no"}), Value::Null)
    );
}

/// The RAM cache is updated BEFORE the persist, so a tick whose write failed
/// keeps its bumped `run_count`/`next_run` and does not re-fire on the next sweep.
///
/// Warming the cache only on success would make the opposite true: every sweep
/// would re-read the stale list, re-fire the same schedule and fail to persist
/// again, forever.
#[tokio::test]
async fn failed_tick_persist_does_not_refire_next_tick() {
    let tmp = TempDir::new().unwrap();
    // NO STORE: every `persist_blob` fails, which is the point.
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_np"], None, false).await;
    schedulers(&kernel).cache().insert(
        sch.clone(),
        vec![json!({
            "id": "sch_fixed",
            "target": "p_np",
            "payload": {"type": "hit"},
            "interval_seconds": 60,
            "created_at": now() - 120.0,
            "next_run": now() - 1.0,
            "run_count": 0,
            "paused": false,
        })],
    );
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(wait_for(|| hits.has("p_np"), 3.0).await, "never fired");
    // Let time go by: the schedule must not re-fire before its interval.
    tokio::time::sleep(Duration::from_millis(600)).await;
    stop_tick(&kernel, &sch).await;
    let listed = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "list"}))],
    )
    .await
    .remove(0)
    .result;
    let s = listed["schedules"][0].clone();
    assert_eq!(
        s["run_count"], 1,
        "the failed persist re-fired the tick: {s}"
    );
    assert!(
        s["next_run"].as_f64().unwrap_or(0.0) > now(),
        "next_run was not kept: {s}"
    );
}

/// The other half — `tick_now` ROLLS THE CACHE BACK when its persist fails
/// (it decrements `run_count` by hand), while `pause` keeps its change.
#[tokio::test]
async fn a_failed_persist_rolls_back_tick_now_but_not_pause() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, _hits) = mk_probed(&tmp, &["p_rb"], None, false).await;
    schedulers(&kernel).cache().insert(
        sch.clone(),
        vec![json!({
            "id": "sch_rb",
            "target": "p_rb",
            "payload": {"type": "hit"},
            "interval_seconds": 60,
            "created_at": now(),
            "next_run": now() + 60.0,
            "run_count": 0,
            "paused": false,
        })],
    );
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "tick_now", "schedule_id": "sch_rb"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r["error"].is_string(), "the persist must fail: {r}");
    assert_eq!(
        schedulers(&kernel).cache()[&sch][0]["run_count"],
        0,
        "tick_now must roll its bump back"
    );
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "pause", "schedule_id": "sch_rb"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r["error"].is_string(), "the persist must fail: {r}");
    assert_eq!(
        schedulers(&kernel).cache()[&sch][0]["paused"],
        true,
        "pause keeps its change on a failed persist"
    );
}

/// The per-schedule pause/resume reply leads with the FLAG,
/// then the id.
#[tokio::test]
async fn pause_reply_leads_with_the_flag() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "pause", "schedule_id": "nope"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        r.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["paused", "schedule_id"]
    );
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            sch.clone(),
            json!({"type": "resume", "schedule_id": "nope"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        r.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["resumed", "schedule_id"]
    );
}

/// A failed tick persist and a failed history append each print a bare
/// line, not the
/// old `tracing` text. Captured through the injected writer the fix introduces.
#[tokio::test]
async fn a_failed_persist_prints_a_bare_line() {
    let tmp = TempDir::new().unwrap();
    // NO STORE: every `persist_blob` fails, which is the point.
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_log"], None, false).await;
    // Swap the stderr writer for a buffer. Parallel tests may write into it too,
    // so every assertion is scoped to THIS scheduler's id.
    *LOG_SINK.lock() = Some(Vec::new());
    schedulers(&kernel).cache().insert(
        sch.clone(),
        vec![json!({
            "id": "sch_log",
            "target": "p_log",
            "payload": {"type": "hit"},
            "interval_seconds": 60,
            "created_at": now() - 120.0,
            "next_run": now() - 1.0,
            "run_count": 0,
            "paused": false,
        })],
    );
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await
    .remove(0)
    .result;
    assert!(wait_for(|| hits.has("p_log"), 3.0).await, "never fired");
    // The history append runs after the fire — give it a sweep to land.
    tokio::time::sleep(Duration::from_millis(300)).await;
    stop_tick(&kernel, &sch).await;
    let lines: Vec<String> = LOG_SINK
        .lock()
        .take()
        .unwrap_or_default()
        .into_iter()
        .filter(|l| l.contains(sch.as_str()))
        .collect();
    let persist = lines
        .iter()
        .find(|l| l.starts_with(&format!("scheduler {sch}: persist failed: ")))
        .unwrap_or_else(|| panic!("no persist line in {lines:?}"));
    assert!(persist.contains("no store"), "{persist}");
    let history = lines
        .iter()
        .find(|l| l.starts_with(&format!("scheduler {sch}: history persist failed: ")))
        .unwrap_or_else(|| panic!("no history line in {lines:?}"));
    assert!(history.contains("no store"), "{history}");
}

/// A fire carries the stored `fire_timeout` as the item's timeout; none stored, none set.
#[tokio::test]
async fn a_fire_carries_the_stored_timeout() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let item = fire_item(
        &sch,
        &kernel,
        &json!({"target": "t", "payload": {"type": "x"}, "fire_timeout": 5}),
    );
    assert_eq!(item.timeout, Some(5.0));
    let item = fire_item(
        &sch,
        &kernel,
        &json!({"target": "t", "payload": {"type": "x"}, "fire_timeout": null}),
    );
    assert!(item.timeout.is_none());
}

/// An unknown verb is refused by the agent's own entry, naming what it answers; the
/// raw `type` is echoed.
#[tokio::test]
async fn unknown_type_is_refused_by_the_entry() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "frob"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["reason"], "unhandled", "{r}");
    assert_eq!(r["verb"], "frob", "{r}");
    let text = r["error"].as_str().unwrap();
    for verb in [
        "schedule",
        "unschedule",
        "list",
        "pause",
        "resume",
        "tick_now",
        "history",
    ] {
        assert!(text.contains(verb), "{text}");
    }
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({}))],
    )
    .await
    .remove(0)
    .result;
    // no `type` at all is refused before any agent is asked
    assert_eq!(r["reason"], "missing_arg", "{r}");
    assert_eq!(r["arg"], "payload.type", "{r}");
}

/// A schedule id is
/// `sch_` + 6 LOWERCASE hex, random per schedule.
#[tokio::test]
async fn schedule_ids_are_sch_and_token_hex_3() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..8 {
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                sch.clone(),
                json!({"type": "schedule", "target": "kernel_state",
                       "payload": {"type": "list_agents"}, "interval_seconds": 3600}),
            )],
        )
        .await
        .remove(0)
        .result;
        let sid = r["schedule_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"))
            .to_string();
        let tail = sid.strip_prefix("sch_").unwrap_or_else(|| panic!("{sid}"));
        assert_eq!(tail.len(), 6, "{sid}");
        assert!(
            tail.chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{sid}"
        );
        seen.insert(sid);
    }
    assert_eq!(seen.len(), 8, "ids repeat: {seen:?}");
}

/// Per-agent state. Two schedulers of the same kind
/// share nothing (schedules, tick loop); `delete_agent` stops the deleted one's
/// tick loop and frees its slot, and the survivor keeps running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_schedulers_share_nothing_and_delete_frees_only_its_own() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp).await;
    let b = AgentId::from(format!("{}_b", a.as_str()).as_str());
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel",
                   "handler_module": HANDLER_MODULE, "id": b.as_str()}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    let ask = |who: AgentId, payload: Value| {
        let kernel = Arc::clone(&kernel);
        async move {
            fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(who, payload)])
                .await
                .remove(0)
                .result
        }
    };
    let r = ask(
        a.clone(),
        json!({"type": "schedule", "target": "kernel_state",
               "payload": {"type": "list_agents"}, "interval_seconds": 3600}),
    )
    .await;
    assert!(r["schedule_id"].is_string(), "{r}");
    assert_eq!(
        ask(a.clone(), json!({"type": "list"})).await["schedules"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        ask(b.clone(), json!({"type": "list"})).await["schedules"],
        json!([])
    );
    assert_eq!(
        ask(a.clone(), json!({"type": "reflect"})).await["running"],
        json!(true)
    );
    assert_eq!(
        ask(b.clone(), json!({"type": "reflect"})).await["running"],
        json!(true)
    );
    let loops = |who: &AgentId| {
        kernel
            .tasks
            .rows()
            .iter()
            .filter(|r| r["verb"] == "tick_loop" && r["agent"] == who.as_str())
            .count()
    };
    assert_eq!(loops(&a), 1);
    assert_eq!(loops(&b), 1);
    let gone = ask(
        AgentId::from("kernel_state"),
        json!({"type": "delete_agent", "id": a.as_str()}),
    )
    .await;
    assert!(gone.get("error").is_none(), "{gone}");
    assert_eq!(
        loops(&a),
        0,
        "delete stopped the deleted scheduler's tick loop"
    );
    assert_eq!(loops(&b), 1, "the survivor keeps ticking");
    assert_eq!(
        ask(b.clone(), json!({"type": "reflect"})).await["running"],
        json!(true)
    );
    assert!(
        schedulers(&kernel).cache().get(&a).is_none(),
        "the deleted one's cache is gone"
    );
    stop_tick(&kernel, &b).await;
}

#[test]
fn stored_schedule_fields_are_read_strictly() {
    let good = json!({"target": "t", "payload": {"type": "x"}, "next_run": 1.5, "interval_seconds": 60, "run_count": 0});
    assert!(check_stored(&good).is_ok());
    for (key, bad) in [
        ("target", json!(7)),
        ("next_run", json!("soon")),
        ("interval_seconds", Value::Null),
        ("run_count", json!(-1)),
        ("payload", json!("x")),
    ] {
        let mut s = good.clone();
        s[key] = bad;
        assert!(
            check_stored(&s).is_err(),
            "{key} wrongly typed must be refused"
        );
    }
    let mut missing = good.clone();
    missing.as_object_mut().unwrap().remove("run_count");
    assert!(check_stored(&missing).is_err());
}

/// THE SCHEDULER PUBLISHES WHAT CHANGED on its own inbox — a schedule made, removed, paused,
/// resumed, and each run (`schedule_fired`) — what its views re-read `list`/`history` on.
/// A removal of an unknown id publishes nothing.
#[tokio::test]
async fn schedule_changes_and_runs_are_published_on_its_inbox() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let mut rx = kernel.ensure_inbox(&sch);
    let send = |p: Value| {
        let kernel = Arc::clone(&kernel);
        let sch = sch.clone();
        async move {
            fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(sch, p)])
                .await
                .remove(0)
                .result
        }
    };
    let made = send(json!({"type": "schedule", "target": "kernel_state", "payload": {"type": "list_agents"}, "interval_seconds": 999_999})).await;
    let sid = made["schedule_id"].as_str().unwrap().to_string();
    send(json!({"type": "pause", "schedule_id": sid})).await;
    send(json!({"type": "resume", "schedule_id": sid})).await;
    send(json!({"type": "tick_now", "schedule_id": sid})).await;
    send(json!({"type": "unschedule", "schedule_id": "sch_000000"})).await;
    send(json!({"type": "unschedule", "schedule_id": sid})).await;
    let mut got = Vec::new();
    while let Some(item) = rx.try_recv() {
        let kind = item.payload["type"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if matches!(
            kind.as_str(),
            "scheduled" | "paused" | "resumed" | "schedule_fired" | "unscheduled"
        ) {
            assert_eq!(item.payload["schedule_id"], json!(sid), "{}", item.payload);
            got.push(kind);
        }
    }
    assert_eq!(
        got,
        [
            "scheduled",
            "paused",
            "resumed",
            "schedule_fired",
            "unscheduled"
        ]
    );
}

// ─── the web side: its renderer ─────────────────────

async fn ask(kernel: &Arc<Kernel>, sch: &AgentId, p: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(sch.clone(), p)])
        .await
        .remove(0)
        .result
}

#[test]
fn renderer_is_declared() {
    let src = Handler::renderer(&SchedulerBundle, &Map::new()).expect("a renderer");
    assert!(src.contains("export function mount(ctx)"), "{src}");
    assert!(
        src.contains("call({ type: \"list\" })"),
        "it calls its own verbs: {src}"
    );
}

#[tokio::test]
async fn reflect_has_no_view() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let r = ask(&kernel, &sch, json!({"type": "reflect"})).await;
    assert!(r.get("view").is_none(), "{r}");
}

#[tokio::test]
async fn a_new_scheduler_lists_no_schedules() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let out = ask(&kernel, &sch, json!({"type": "list"})).await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(out["schedules"], json!([]), "{out}");
}

/// The scheduler's ratatui view draws the jobs and their last runs, and a row's Enter
/// asks that job's history into the last-runs block.
#[test]
fn scheduler_ratatui_view_draws_jobs_and_last_runs() {
    let source = fantastic_kernel::bundle::Handler::ratatui(
        &crate::SchedulerBundle,
        &serde_json::Map::new(),
    )
    .expect("a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("jobs".into(), serde_json::json!({"schedules": [{"id": "job_1", "target": "agent_a", "payload": {"type": "ping"}, "interval_seconds": 30, "run_count": 4, "paused": false}]}));
    replies.insert("last".into(), serde_json::json!({"history": [{"schedule_id": "job_1", "ts": 1000.5, "result": "pong_ok", "error": null}]}));
    let text = fantastic_ratatui::render_lines(&view, &replies, 100, 20).join("\n");
    for want in ["job_1", "agent_a", "ping", "30", "pong_ok"] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
    let enter = view
        .block("jobs")
        .and_then(|b| b.enter.as_ref())
        .expect("jobs has an enter");
    assert_eq!(
        (enter.verb.as_str(), enter.into.as_deref()),
        ("history", Some("last"))
    );
    let row = serde_json::json!({"id": "job_1"});
    let args = fantastic_ratatui::fill_row(&serde_json::Value::Object(enter.args.clone()), &row);
    assert_eq!(args["schedule_id"], "job_1");
}

/// THE NEXT DAILY FIRE: the first `at` strictly after the given time, in UTC and in a
/// zone that keeps daylight saving (Kyiv is UTC+2 in winter, UTC+3 in summer).
#[test]
fn next_at_is_the_next_wall_clock_time_in_its_zone() {
    // 2026-01-15T06:00:00Z
    let winter = 1_768_456_800.0;
    assert_eq!(
        next_at("07:30", None, winter).unwrap(),
        winter + 5_400.0,
        "later the same UTC day"
    );
    assert_eq!(
        next_at("05:00", None, winter).unwrap(),
        winter + 82_800.0,
        "passed today: tomorrow"
    );
    assert_eq!(
        next_at("06:00", None, winter).unwrap(),
        winter + 86_400.0,
        "strictly after: never now"
    );
    // 09:00 in Kyiv in January is 07:00Z
    assert_eq!(
        next_at("09:00", Some("Europe/Kyiv"), winter).unwrap(),
        winter + 3_600.0
    );
    // 2026-07-15T06:00:00Z: 09:00 in Kyiv in July is 06:00Z, so strictly after is the next day
    let summer = 1_784_095_200.0;
    assert_eq!(
        next_at("09:00", Some("Europe/Kyiv"), summer).unwrap(),
        summer + 86_400.0
    );
    for bad in ["7:30", "24:00", "07:60", "0730", "ab:cd"] {
        assert!(next_at(bad, None, winter).is_err(), "{bad}");
    }
    assert!(next_at("07:30", Some("Mars/Olympus"), winter).is_err());
    for bad in ["+7:30", "07:+5", "7:30", "07:3", " 7:30", "07:30 "] {
        assert!(next_at(bad, None, 0.0).is_err(), "{bad} is refused");
    }
}

/// A DAILY SCHEDULE is stored with its `at` and `tz`, and its first `next_run` is the next
/// `at`; a bad `at`, or a `tz` with no `at`, is refused and stores nothing.
#[tokio::test]
async fn schedule_at_a_daily_time() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let call = |payload: Value| {
        let (k, s) = (Arc::clone(&kernel), sch.clone());
        async move {
            fantastic_kernel::test_support::send_settled(&k, vec![Item::new(s, payload)])
                .await
                .remove(0)
                .result
        }
    };
    let before = now();
    let r = call(
        json!({"type": "schedule", "target": "kernel_state", "payload": {"type": "list_agents"},
                        "at": "07:30", "tz": "Europe/Kyiv"}),
    )
    .await;
    let s = &r["schedule"];
    assert_eq!(
        (s["at"].clone(), s["tz"].clone()),
        (json!("07:30"), json!("Europe/Kyiv")),
        "{r}"
    );
    let next = s["next_run"].as_f64().unwrap();
    assert!(next > before && next <= before + 86_400.0 + 1.0, "{r}");
    assert_eq!(
        next,
        next_at(
            "07:30",
            Some("Europe/Kyiv"),
            s["created_at"].as_f64().unwrap()
        )
        .unwrap(),
        "{r}"
    );
    let utc = call(json!({"type": "schedule", "target": "kernel_state", "payload": {"type": "list_agents"}, "at": "23:59"})).await;
    assert_eq!(utc["schedule"]["tz"], json!("UTC"), "{utc}");
    let bad = call(json!({"type": "schedule", "target": "kernel_state", "payload": {"type": "list_agents"}, "at": "25:00"})).await;
    assert_eq!(bad["reason"], "bad_arg", "{bad}");
    let lone = call(json!({"type": "schedule", "target": "kernel_state", "payload": {"type": "list_agents"}, "tz": "UTC"})).await;
    assert_eq!(lone["reason"], "bad_arg", "{lone}");
    let listed = call(json!({"type": "list"})).await;
    assert_eq!(listed["schedules"].as_array().unwrap().len(), 2, "{listed}");
}

/// Run a schedule `target` hit behind `only_if` (the `chk` probe asked `check_payload`)
/// for ~1.6s and say whether `tgt` was hit.
async fn only_if_fires(check_target: &str, check_payload: Value) -> bool {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "chk"], None, true).await;
    let r = schedule(
        &kernel,
        &sch,
        "tgt",
        1,
        json!({"only_if": {"target": check_target, "payload": check_payload}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await;
    let fired = wait_for(|| hits.has("tgt"), 1.8).await;
    stop_tick(&kernel, &sch).await;
    fired
}

#[tokio::test]
async fn only_if_true_fires() {
    assert!(
        only_if_fires(
            "chk",
            json!({"type": "check", "reply": {"tasks": [{"id": 1}]}})
        )
        .await
    );
    assert!(only_if_fires("chk", json!({"type": "check", "reply": [1]})).await);
    assert!(only_if_fires("chk", json!({"type": "check", "reply": {"ok": true}})).await);
}

#[tokio::test]
async fn only_if_false_does_not_fire() {
    assert!(!only_if_fires("chk", json!({"type": "check", "reply": {"tasks": []}})).await);
    assert!(!only_if_fires("chk", json!({"type": "check", "reply": {"ok": false}})).await);
    assert!(!only_if_fires("chk", json!({"type": "check"})).await);
}

#[tokio::test]
async fn only_if_error_does_not_fire() {
    assert!(!only_if_fires("chk", json!({"type": "no_such_verb"})).await);
    assert!(!only_if_fires("chk", json!({"type": "check", "reply": {"error": "boom"}})).await);
}

#[tokio::test]
async fn a_schedule_without_only_if_still_fires() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt"], None, true).await;
    let r = schedule(&kernel, &sch, "tgt", 1, json!({})).await;
    assert!(r.get("error").is_none(), "{r}");
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(sch.clone(), json!({"type": "boot"}))],
    )
    .await;
    assert!(wait_for(|| hits.has("tgt"), 1.8).await);
    stop_tick(&kernel, &sch).await;
}

/// #1205: A DAILY SCHEDULE KEEPS ITS WALL-CLOCK TIME: one made up late (its time was hours ago,
/// as after a reboot) is next due at its own `at`, not a day after the late fire.
#[tokio::test]
async fn a_daily_schedule_fired_late_is_next_due_at_its_own_time() {
    let tz = "Europe/Kyiv";
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_day"], None, true).await;
    // about twelve hours from now, so a day after the fire is far from it
    #[allow(clippy::cast_possible_truncation)]
    let half_day = jiff::Timestamp::from_second(now() as i64 + 43_200).unwrap();
    let at = half_day
        .to_zoned(jiff::tz::TimeZone::get(tz).unwrap())
        .strftime("%H:%M")
        .to_string();
    schedulers(&kernel).cache().insert(
        sch.clone(),
        vec![json!({
            "id": "sch_day",
            "target": "p_day",
            "payload": {"type": "hit"},
            "interval_seconds": 86_400,
            "at": at,
            "tz": tz,
            "created_at": now() - 200_000.0,
            "next_run": now() - 43_000.0,
            "run_count": 0,
            "paused": false,
        })],
    );
    boot(&kernel, &sch).await;
    assert!(wait_for(|| hits.has("p_day"), 3.0).await, "never fired");
    stop_tick(&kernel, &sch).await;
    let s = ask(&kernel, &sch, json!({"type": "list"})).await["schedules"][0].clone();
    assert_eq!(s["run_count"], 1, "one late fire: {s}");
    assert_eq!(
        s["next_run"].as_f64().unwrap(),
        next_at(&at, Some(tz), now()).unwrap(),
        "{s}"
    );
}

/// `n` stored schedules of the probe `target`, ids `sch_old0`, `sch_old1`, …, due at `next_run`.
fn stored(n: usize, target: &str, next_run: f64) -> Vec<Value> {
    (0..n)
        .map(|i| {
            json!({
                "id": format!("sch_old{i}"),
                "target": target,
                "payload": {"type": "hit"},
                "interval_seconds": 3600,
                "created_at": now(),
                "next_run": next_run,
                "run_count": 0,
                "paused": false,
            })
        })
        .collect()
}

/// Every call at the same moment, each a task of its own; their replies, in order.
async fn at_once(kernel: &Arc<Kernel>, sch: &AgentId, calls: Vec<Value>) -> Vec<Value> {
    let start = Arc::new(tokio::sync::Barrier::new(calls.len()));
    let tasks: Vec<_> = calls
        .into_iter()
        .map(|p| {
            let (k, s, start) = (Arc::clone(kernel), sch.clone(), Arc::clone(&start));
            tokio::spawn(async move {
                start.wait().await;
                ask(&k, &s, p).await
            })
        })
        .collect();
    let mut out = Vec::new();
    for t in tasks {
        out.push(t.await.expect("a call"));
    }
    out
}

/// A `schedule` call of an hourly fire.
fn hourly(target: &str) -> Value {
    json!({"type": "schedule", "target": target, "payload": {"type": "hit"}, "interval_seconds": 3600})
}

/// The schedules by id, as `list` gives them; the stored file must hold the very same.
async fn listed_and_stored(
    kernel: &Arc<Kernel>,
    sch: &AgentId,
    round: usize,
) -> HashMap<String, Value> {
    let listed = ask(kernel, sch, json!({"type": "list"})).await["schedules"].clone();
    let raw = file_read(sch, kernel, SCHEDULES_BLOB)
        .await
        .expect("a read")
        .expect("a file");
    let file = yaml_io::load(&raw).expect("yaml");
    assert_eq!(
        file, listed,
        "round {round}: the stored file is not the list"
    );
    listed
        .as_array()
        .expect("a list")
        .iter()
        .map(|s| (s["id"].as_str().unwrap().to_string(), s.clone()))
        .collect()
}

/// The rounds of each race below: one round alone can go well by chance.
const ROUNDS: usize = 12;

/// SCHEDULES MADE AT THE SAME MOMENT ARE ALL KEPT (#1316): every id a call was answered
/// with is in `list` and in the stored file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedules_made_at_once_are_all_kept() {
    for round in 0..ROUNDS {
        let tmp = TempDir::new().unwrap();
        let (kernel, sch, _hits) = mk_probed(&tmp, &["p_race"], None, true).await;
        let made = at_once(&kernel, &sch, vec![hourly("p_race"); 48]).await;
        let kept = listed_and_stored(&kernel, &sch, round).await;
        for r in &made {
            let id = r["schedule_id"].as_str().expect("an id");
            assert!(kept.contains_key(id), "round {round}: {id} is lost");
        }
        assert_eq!(kept.len(), made.len(), "round {round}");
    }
}

/// The same while the timer's own tick writes its due schedules (#1316): the new ones are
/// kept, and each due one fired once and says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_made_during_a_tick_is_kept_and_so_is_the_tick() {
    for round in 0..ROUNDS {
        let tmp = TempDir::new().unwrap();
        let (kernel, sch, _hits) = mk_probed(&tmp, &["p_race"], None, true).await;
        let old = stored(24, "p_race", now() - 1.0);
        schedulers(&kernel).cache().insert(sch.clone(), old.clone());
        let mut calls = vec![hourly("p_race"); 48];
        calls.insert(24, json!({"type": "boot"}));
        let mut made = at_once(&kernel, &sch, calls).await;
        assert_eq!(made.remove(24)["running"], true);
        let ticked = || {
            let st = schedulers(&kernel);
            let cache = st.cache();
            let of = |id: &Value| cache[&sch].iter().find(|s| &s["id"] == id).cloned();
            old.iter()
                .all(|o| of(&o["id"]).is_some_and(|s| s["run_count"] == 1))
        };
        assert!(
            wait_for(ticked, 5.0).await,
            "round {round}: the tick is lost"
        );
        // the list says so before the file does: the tick has written once its turn is free
        drop(change_turn(&sch, &kernel).await);
        stop_tick(&kernel, &sch).await;
        let kept = listed_and_stored(&kernel, &sch, round).await;
        for r in &made {
            let id = r["schedule_id"].as_str().expect("an id");
            assert!(kept.contains_key(id), "round {round}: {id} is lost");
        }
        assert_eq!(kept.len(), made.len() + old.len(), "round {round}");
    }
}

/// The same beside `unschedule`, `pause`, `resume` and `tick_now` (#1316): each change
/// that was answered stands, whatever ran beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_change_made_at_once_stands() {
    for round in 0..ROUNDS {
        let tmp = TempDir::new().unwrap();
        let (kernel, sch, _hits) = mk_probed(&tmp, &["p_race"], None, true).await;
        // eight each to remove, to pause, to resume and to run now
        let mut old = stored(32, "p_race", now() + 3600.0);
        for s in &mut old[16..24] {
            s["paused"] = json!(true);
        }
        schedulers(&kernel).cache().insert(sch.clone(), old);
        let verbs = ["unschedule", "pause", "resume", "tick_now"];
        let calls = (0..32)
            .flat_map(|i| {
                let change = json!({"type": verbs[i / 8], "schedule_id": format!("sch_old{i}")});
                [change, hourly("p_race")]
            })
            .collect();
        let replies = at_once(&kernel, &sch, calls).await;
        let kept = listed_and_stored(&kernel, &sch, round).await;
        for (i, pair) in replies.chunks(2).enumerate() {
            let flag = ["removed", "paused", "resumed", "fired"][i / 8];
            assert_eq!(pair[0][flag], true, "round {round}: {}", pair[0]);
            let id = format!("sch_old{i}");
            let s = kept.get(&id);
            let stands = match i / 8 {
                0 => s.is_none(),
                1 => s.is_some_and(|s| s["paused"] == true),
                2 => s.is_some_and(|s| s["paused"] == false),
                _ => s.is_some_and(|s| s["run_count"] == 1),
            };
            assert!(
                stands,
                "round {round}: {} of {id} is lost: {s:?}",
                verbs[i / 8]
            );
            let made = pair[1]["schedule_id"].as_str().expect("an id");
            assert!(kept.contains_key(made), "round {round}: {made} is lost");
        }
        assert_eq!(kept.len(), 24 + 32, "round {round}");
    }
}

// ─── what cannot be written, fired or deferred ─────────────────────

/// Under a root that is no `kernel_state` loader there is nowhere to write: `schedule` is
/// refused naming why and leaves no phantom, and the history reads empty.
#[tokio::test]
async fn a_root_that_is_no_loader_keeps_no_schedule() {
    let tmp = TempDir::new().unwrap();
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, SchedulerBundle);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
    kernel.set_root(root);
    let sch = AgentId::from("sch_no_loader");
    let made = ask(
        &kernel,
        &AgentId::from("kernel_state"),
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": sch.as_str()}),
    )
    .await;
    assert_eq!(made["id"], sch.as_str(), "{made}");
    let r = ask(&kernel, &sch, hourly("kernel_state")).await;
    assert_eq!(
        r,
        json!({"error": format!("scheduler.schedule: {}", TEXTS.text("no_store"))})
    );
    let listed = ask(&kernel, &sch, json!({"type": "list"})).await;
    assert_eq!(listed["schedules"], json!([]), "{listed}");
    let history = ask(&kernel, &sch, json!({"type": "history"})).await;
    assert_eq!(history["count"], 0, "{history}");
    stop_tick(&kernel, &sch).await;
}

/// A record that is not live is placed by walking the loader's stored tree, and a walk that
/// leaves the state folder raises: the write is refused with its text and lands nowhere.
#[tokio::test]
async fn a_write_whose_place_leaves_the_state_folder_is_refused() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let outside = tmp.path().join("outside");
    let agents = tmp.path().join(".fantastic").join("agents");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("agent.yaml"), "id: probe_out\n").unwrap();
    std::fs::create_dir_all(&agents).unwrap();
    fantastic_kernel::test_support::symlink(&outside, agents.join("evil")).unwrap();
    assert_eq!(
        file_write(&AgentId::from("ghost"), &kernel, SCHEDULES_BLOB, "[]").await,
        Err(json!({"error": "ValueError: fs: path 'agents/evil/agent.yaml' escapes root"}))
    );
    assert!(!outside.join(SCHEDULES_BLOB).exists());
    assert!(!agents.join("ghost").exists());
    // a live scheduler has its own place and needs no walk
    assert_eq!(
        file_write(&sch, &kernel, SCHEDULES_BLOB, "[]").await,
        Ok(())
    );
    stop_tick(&kernel, &sch).await;
}

/// A stored schedule that is not the declared shape is never fired by hand: `tick_now` says
/// what is wrong with it and its count stays.
#[tokio::test]
async fn tick_now_refuses_a_wrongly_shaped_stored_schedule() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_shape"], None, true).await;
    let mut rows = stored(1, "p_shape", now() + 3600.0);
    rows[0]["interval_seconds"] = json!("hourly");
    schedulers(&kernel)
        .cache()
        .insert(sch.clone(), rows.clone());
    let r = ask(
        &kernel,
        &sch,
        json!({"type": "tick_now", "schedule_id": "sch_old0"}),
    )
    .await;
    let e = r["error"].as_str().unwrap_or_default();
    assert!(
        e.starts_with("tick_now: stored schedule is wrongly shaped: "),
        "{r}"
    );
    assert!(r.get("fired").is_none(), "{r}");
    assert!(!hits.has("p_shape"));
    assert_eq!(schedulers(&kernel).cache()[&sch], rows);
    stop_tick(&kernel, &sch).await;
}

/// `pause` of the whole scheduler and `tick_now` answer with a later settle, so each needs
/// an execution to defer. Outside one they are refused: the scheduler is not paused and
/// nothing fires.
#[tokio::test]
async fn a_verb_that_cannot_defer_is_refused_and_nothing_fires() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["p_nd"], None, true).await;
    let made = ask(&kernel, &sch, hourly("p_nd")).await;
    let sid = made["schedule_id"].as_str().expect("an id").to_string();
    let r = set_paused(&sch, None, &kernel, "pause", "paused", true).await;
    assert_eq!(r["reason"], fantastic_kernel::refusal::BAD_ARG, "{r}");
    assert!(r.get("paused").is_none(), "{r}");
    let r = tick_now_reply(&sch, &sid, &kernel).await;
    assert_eq!(r["reason"], fantastic_kernel::refusal::BAD_ARG, "{r}");
    assert!(r.get("fired").is_none(), "{r}");
    let reflected = ask(&kernel, &sch, json!({"type": "reflect"})).await;
    assert_eq!(reflected["paused"], false, "{reflected}");
    // a fire made after them is the first one recorded
    let fired = ask(
        &kernel,
        &sch,
        json!({"type": "tick_now", "schedule_id": sid}),
    )
    .await;
    assert_eq!(fired["fired"], true, "{fired}");
    assert!(hits.has("p_nd"));
    let history = ask(&kernel, &sch, json!({"type": "history"})).await;
    assert_eq!(history["count"], 1, "{history}");
    stop_tick(&kernel, &sch).await;
}

// ── team #447: a stop during a check, a run still going, a failed check, a failed read ──

async fn boot(kernel: &Arc<Kernel>, sch: &AgentId) {
    let _ = ask(kernel, sch, json!({"type": "boot"})).await;
}

/// A 1 s schedule of a `hit` on `tgt` behind a check on `chk` that says yes after `block`
/// seconds; the loop started. Its schedule id.
async fn slow_check(kernel: &Arc<Kernel>, sch: &AgentId, block: f64, reply: Value) -> String {
    let r = schedule(
        kernel,
        sch,
        "tgt",
        1,
        json!({"only_if": {"target": "chk", "payload": {"type": "check", "reply": reply, "block": block}}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    boot(kernel, sch).await;
    r["schedule_id"].as_str().expect("an id").to_string()
}

/// C1: what lands while a schedule's check is in flight is honoured when the check settles:
/// a pause of the schedule, its removal and a pause of the whole scheduler each stop the fire.
#[tokio::test]
async fn a_pause_an_unschedule_or_a_scheduler_pause_during_a_check_stops_the_fire() {
    for stop in ["pause", "unschedule", "pause_all"] {
        let tmp = TempDir::new().unwrap();
        let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "chk"], None, true).await;
        let sid = slow_check(&kernel, &sch, 0.8, json!({"ok": true})).await;
        assert!(
            wait_for(|| hits.count("chk") == 1, 3.0).await,
            "{stop}: no check"
        );
        let call = match stop {
            "pause" => json!({"type": "pause", "schedule_id": sid}),
            "unschedule" => json!({"type": "unschedule", "schedule_id": sid}),
            _ => json!({"type": "pause"}),
        };
        let r = ask(&kernel, &sch, call).await;
        assert!(r.get("error").is_none(), "{stop}: {r}");
        // the check says yes 0.8 s after it started; the next tick is paused or gone
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!hits.has("tgt"), "{stop}: the fire went out after the stop");
        assert_eq!(hits.count("chk"), 1, "{stop}: a check after the stop");
        stop_tick(&kernel, &sch).await;
    }
}

/// C1, the control: with no stop the same slow check fires.
#[tokio::test]
async fn a_slow_check_that_says_yes_fires() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "chk"], None, true).await;
    slow_check(&kernel, &sch, 0.8, json!({"ok": true})).await;
    assert!(wait_for(|| hits.has("tgt"), 4.0).await, "never fired");
    stop_tick(&kernel, &sch).await;
}

/// What a scheduler's folder holds: each file's name and text, sorted; empty when it is gone.
fn files_of(tmp: &TempDir, sch: &AgentId) -> Vec<(String, String)> {
    let dir = tmp.path().join(format!(".fantastic/agents/{sch}"));
    let mut out: Vec<(String, String)> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().to_string(),
                        std::fs::read_to_string(e.path()).unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// C1: a scheduler deleted while its check is in flight fires nothing when the check settles
/// (a yes, then an error reply); the cut check is not recorded and nothing of it is written
/// after the delete.
#[tokio::test]
async fn a_scheduler_deleted_during_a_check_fires_nothing_and_leaves_no_file() {
    for reply in [json!({"ok": true}), json!({"error": "boom"})] {
        let tmp = TempDir::new().unwrap();
        let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "chk"], None, true).await;
        slow_check(&kernel, &sch, 0.8, reply.clone()).await;
        assert!(wait_for(|| hits.count("chk") == 1, 3.0).await, "no check");
        let gone = ask(
            &kernel,
            &AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": sch.as_str()}),
        )
        .await;
        assert!(gone.get("error").is_none(), "{gone}");
        let left = files_of(&tmp, &sch);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!hits.has("tgt"), "{reply}: a deleted scheduler fired");
        assert_eq!(
            files_of(&tmp, &sch),
            left,
            "{reply}: written after the delete"
        );
        assert!(
            left.iter().all(|(name, _)| name != HISTORY_BLOB),
            "{reply}: the cut check is in a deleted scheduler's history: {left:?}"
        );
        assert!(
            !schedulers(&kernel).cache().contains_key(&sch),
            "{reply}: its schedules are back in RAM"
        );
    }
}

/// A scheduler deleted while its fire is in flight: the cut fire is not recorded and the late
/// settle writes nothing of it.
#[tokio::test]
async fn a_scheduler_deleted_during_a_fire_leaves_no_file() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt"], None, true).await;
    let r = schedule(&kernel, &sch, "tgt", 1, json!({"hit": {"block": 0.8}})).await;
    assert!(r.get("error").is_none(), "{r}");
    boot(&kernel, &sch).await;
    assert!(wait_for(|| hits.count("tgt") == 1, 3.0).await, "no fire");
    let gone = ask(
        &kernel,
        &AgentId::from("kernel_state"),
        json!({"type": "delete_agent", "id": sch.as_str()}),
    )
    .await;
    assert!(gone.get("error").is_none(), "{gone}");
    let left = files_of(&tmp, &sch);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(files_of(&tmp, &sch), left, "written after the delete");
    assert!(
        left.iter().all(|(name, _)| name != HISTORY_BLOB),
        "the cut fire is in a deleted scheduler's history: {left:?}"
    );
}

/// C2: a schedule that is due while its own check has not settled is skipped: its `next_run`
/// moves on, nothing is sent and the run count stays; the first tick after the settle checks
/// again. A second schedule of the same scheduler is not held by it.
#[tokio::test]
async fn a_schedule_due_while_its_check_runs_is_skipped() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "chk", "other"], None, true).await;
    let r = schedule(&kernel, &sch, "other", 1, json!({})).await;
    assert!(r.get("error").is_none(), "{r}");
    // the check starts at 1 s and says no at 3.5 s; the ticks of 2 s and 3 s are due meanwhile
    let sid = slow_check(&kernel, &sch, 2.5, json!({"ok": false})).await;
    tokio::time::sleep(Duration::from_millis(3300)).await;
    assert_eq!(hits.count("chk"), 1, "a second check beside the first");
    assert!(hits.count("other") >= 2, "the other schedule was held");
    let listed = ask(&kernel, &sch, json!({"type": "list"})).await;
    let mine = listed["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid.as_str())
        .expect("the schedule")
        .clone();
    assert_eq!(mine["run_count"], 1, "a skipped tick is no run: {mine}");
    assert!(
        mine["next_run"].as_f64().unwrap() > now(),
        "a skipped tick moves next_run: {mine}"
    );
    assert!(
        wait_for(|| hits.count("chk") == 2, 2.5).await,
        "no check after the first settled"
    );
    assert!(!hits.has("tgt"), "the check said no");
    stop_tick(&kernel, &sch).await;
}

/// C2: the same for a fire that has not settled (a target that takes 2.5 s, due every 1 s).
#[tokio::test]
async fn a_schedule_due_while_its_fire_runs_is_skipped() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt"], None, true).await;
    let r = schedule(&kernel, &sch, "tgt", 1, json!({"hit": {"block": 2.5}})).await;
    assert!(r.get("error").is_none(), "{r}");
    boot(&kernel, &sch).await;
    tokio::time::sleep(Duration::from_millis(3300)).await;
    assert_eq!(hits.count("tgt"), 1, "a second fire beside the first");
    assert!(
        wait_for(|| hits.count("tgt") == 2, 2.5).await,
        "no fire after the first settled"
    );
    stop_tick(&kernel, &sch).await;
}

/// #1441: a schedule that is due while its target has not read the last message is skipped, its
/// check too: `next_run` moves on and the run count stays. Another schedule goes on, `tick_now`
/// still fires, and once the message is read the next slot fires.
#[tokio::test]
async fn a_schedule_due_while_its_message_is_unread_is_skipped() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "chk", "other"], None, true).await;
    let unread = (
        "tgt".to_string(),
        sch.to_string(),
        json!({"type": "hit", "block": 0.0}),
    );
    hits.2.lock().unwrap().push(unread.clone());
    let yes = json!({"target": "chk", "payload": {"type": "check", "reply": {"ok": true}}});
    let r = schedule(
        &kernel,
        &sch,
        "tgt",
        1,
        json!({"payload": unread.2, "only_if": yes}),
    )
    .await;
    let sid = r["schedule_id"].as_str().expect("an id").to_string();
    let r = schedule(&kernel, &sch, "other", 1, json!({})).await;
    assert!(r.get("error").is_none(), "{r}");
    boot(&kernel, &sch).await;
    assert!(
        wait_for(|| hits.count("other") >= 2, 5.0).await,
        "the other schedule was held"
    );
    assert_eq!(
        (hits.count("tgt"), hits.count("chk")),
        (0, 0),
        "sent or checked with its last message unread"
    );
    let listed = ask(&kernel, &sch, json!({"type": "list"})).await;
    let mine = listed["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid.as_str())
        .expect("the schedule")
        .clone();
    assert_eq!(mine["run_count"], 0, "a skipped slot is no run: {mine}");
    let r = ask(
        &kernel,
        &sch,
        json!({"type": "tick_now", "schedule_id": sid}),
    )
    .await;
    assert_eq!(r["fired"], true, "{r}");
    assert_eq!(hits.count("tgt"), 1, "tick_now fires whatever is unread");
    hits.2.lock().unwrap().clear();
    assert!(
        wait_for(|| hits.count("tgt") >= 2, 3.0).await,
        "no fire after the message was read"
    );
    stop_tick(&kernel, &sch).await;
}

/// #1424: after a restart the target may still be booting when a schedule is due, and cannot say
/// whether it holds the last message. Nothing is sent and the slot is not lost: the schedule stays
/// due and fires as soon as the target can say no.
#[tokio::test]
async fn a_schedule_due_while_its_target_boots_waits_and_keeps_its_slot() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "other"], None, true).await;
    hits.3.lock().unwrap().push("tgt".to_string());
    let r = schedule(&kernel, &sch, "tgt", 1, json!({})).await;
    let sid = r["schedule_id"].as_str().expect("an id").to_string();
    let r = schedule(&kernel, &sch, "other", 1, json!({})).await;
    assert!(r.get("error").is_none(), "{r}");
    boot(&kernel, &sch).await;
    assert!(
        wait_for(|| hits.count("other") >= 2, 5.0).await,
        "the other schedule was held"
    );
    assert_eq!(hits.count("tgt"), 0, "sent before the target could say");
    let listed = ask(&kernel, &sch, json!({"type": "list"})).await;
    let mine = listed["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid.as_str())
        .expect("the schedule")
        .clone();
    assert_eq!(mine["run_count"], 0, "{mine}");
    assert!(
        mine["next_run"].as_f64().unwrap() <= now(),
        "its slot went by: {mine}"
    );
    hits.3.lock().unwrap().clear();
    assert!(
        wait_for(|| hits.count("tgt") >= 1, 0.8).await,
        "no fire once the target could say"
    );
    stop_tick(&kernel, &sch).await;
}

/// C3: a check that is refused (the scheduler holds no line on its target), one whose verb the
/// target does not answer and one that answers an error are each in `history`, an entry of the
/// fire's shape whose `error` is the `only_if_failed` text.
#[tokio::test]
async fn a_refused_or_failed_check_is_in_the_history() {
    for case in ["refused", "no_such_verb", "error_reply"] {
        let tmp = TempDir::new().unwrap();
        let (kernel, sch, hits) = mk_probed(&tmp, &["tgt", "chk"], None, true).await;
        let check = match case {
            "refused" => {
                assert!(fantastic_kernel::test_support::revoke(
                    &kernel,
                    sch.as_str(),
                    "chk"
                ));
                json!({"type": "check", "reply": {"ok": true}})
            }
            "no_such_verb" => json!({"type": "no_such_verb"}),
            _ => json!({"type": "check", "reply": {"error": "boom"}}),
        };
        let r = schedule(
            &kernel,
            &sch,
            "tgt",
            3600,
            json!({"only_if": {"target": "chk", "payload": check}}),
        )
        .await;
        let sid = r["schedule_id"].as_str().expect("an id").to_string();
        // due now: one tick, one check
        schedulers(&kernel)
            .cache()
            .get_mut(&sch)
            .expect("its schedules")[0]["next_run"] = json!(now() - 1.0);
        boot(&kernel, &sch).await;
        let mut history = json!(null);
        for _ in 0..40 {
            history = ask(&kernel, &sch, json!({"type": "history"})).await;
            if history["count"] == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(history["count"], 1, "{case}: {history}");
        let e = &history["history"][0];
        let said = TEXTS.render(
            "only_if_failed",
            &[("scheduler", sch.as_str()), ("schedule", &sid), ("why", "")],
        );
        assert!(
            e["error"]
                .as_str()
                .is_some_and(|t| t.starts_with(&said) && t.len() > said.len()),
            "{case}: {e}"
        );
        assert_eq!(
            (
                &e["type"],
                &e["schedule_id"],
                &e["scheduler_id"],
                &e["target"]
            ),
            (
                &json!("schedule_fired"),
                &json!(sid),
                &json!(sch.as_str()),
                &json!("tgt")
            ),
            "{case}: {e}"
        );
        assert_eq!(e["payload"], json!({"type": "hit"}), "{case}: {e}");
        assert!(
            e["result"].is_null() && e["ts"].is_number() && e["duration_ms"].is_number(),
            "{case}: {e}"
        );
        assert!(!hits.has("tgt"), "{case}: it fired");
        stop_tick(&kernel, &sch).await;
    }
}

/// What a check on an exec agent's `run` says: its reply's one array is `lines`, so a command
/// that printed nothing is "no" and one that printed a line is "yes", whatever its exit code.
#[test]
fn an_exec_run_reply_is_yes_when_the_command_printed() {
    let reply = |lines: Value, exit: i64| {
        json!({"job_id": 3, "status": "exited", "lines": lines, "printed": 0, "dropped": 0,
               "origin": "x", "exit_code": exit})
    };
    assert!(!check_passes(&reply(json!([]), 0)));
    assert!(!check_passes(&reply(json!([]), 1)));
    assert!(check_passes(&reply(
        json!([{"n": 1, "text": "coverage 91.2"}]),
        0
    )));
    assert!(check_passes(&reply(
        json!([{"n": 1, "text": "coverage 91.2"}]),
        1
    )));
}

/// The bytes of a scheduler's sidecar on disk.
fn sidecar(tmp: &TempDir, sch: &AgentId, name: &str) -> PathBuf {
    tmp.path().join(format!(".fantastic/agents/{sch}/{name}"))
}

/// A READ THAT FAILS IS NOT "NO SCHEDULES": with the saved file unreadable, `list` says so and
/// `schedule` is refused, so the file is not replaced by a list of the new schedule alone; once
/// it reads again the saved schedule is listed.
#[tokio::test]
async fn a_failed_read_of_the_schedules_does_not_lead_to_an_overwrite() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch) = mk_kernel(&tmp).await;
    let made = ask(&kernel, &sch, hourly("kernel_state")).await;
    let sid = made["schedule_id"].as_str().expect("an id").to_string();
    let path = sidecar(&tmp, &sch, SCHEDULES_BLOB);
    let good = std::fs::read(&path).expect("the saved file");
    // as after a restart: nothing in RAM; and the file does not read (not UTF-8)
    schedulers(&kernel).cache().remove(&sch);
    let mut bad = vec![0xff];
    bad.extend_from_slice(&good);
    std::fs::write(&path, &bad).unwrap();
    let listed = ask(&kernel, &sch, json!({"type": "list"})).await;
    assert!(
        listed["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("scheduler.list: load_blob:")),
        "{listed}"
    );
    let second = ask(&kernel, &sch, hourly("kernel_state")).await;
    assert!(
        second["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("scheduler.schedule: load_blob:")),
        "{second}"
    );
    for call in [
        json!({"type": "pause", "schedule_id": sid}),
        json!({"type": "unschedule", "schedule_id": sid}),
        json!({"type": "tick_now", "schedule_id": sid}),
    ] {
        let r = ask(&kernel, &sch, call.clone()).await;
        assert!(r.get("error").is_some(), "{call}: {r}");
    }
    assert_eq!(std::fs::read(&path).unwrap(), bad, "the file was replaced");
    // it reads again: the failure was not kept as an empty list
    std::fs::write(&path, &good).unwrap();
    let listed = ask(&kernel, &sch, json!({"type": "list"})).await;
    assert_eq!(listed["schedules"][0]["id"], sid.as_str(), "{listed}");
    stop_tick(&kernel, &sch).await;
}

/// The same for the history: a fire recorded while the event file does not read leaves the
/// file as it is, and `history` says the read failed.
#[tokio::test]
async fn a_failed_read_of_the_history_does_not_lead_to_an_overwrite() {
    let tmp = TempDir::new().unwrap();
    let (kernel, sch, _hits) = mk_probed(&tmp, &["tgt"], None, true).await;
    let made = schedule(&kernel, &sch, "tgt", 3600, json!({})).await;
    let sid = made["schedule_id"].as_str().expect("an id").to_string();
    let fired = ask(
        &kernel,
        &sch,
        json!({"type": "tick_now", "schedule_id": sid}),
    )
    .await;
    assert_eq!(fired["fired"], true, "{fired}");
    let path = sidecar(&tmp, &sch, HISTORY_BLOB);
    let mut bad = vec![0xff];
    bad.extend_from_slice(&std::fs::read(&path).expect("the event file"));
    std::fs::write(&path, &bad).unwrap();
    let fired = ask(
        &kernel,
        &sch,
        json!({"type": "tick_now", "schedule_id": sid}),
    )
    .await;
    assert_eq!(fired["fired"], true, "{fired}");
    assert_eq!(std::fs::read(&path).unwrap(), bad, "the file was replaced");
    let history = ask(&kernel, &sch, json!({"type": "history"})).await;
    assert!(
        history["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("scheduler.history: load_blob:")),
        "{history}"
    );
    stop_tick(&kernel, &sch).await;
}
