//! The TASK TABLE — `ps` + `cancel`, the kernel's process table.
//!
//! The unit is a TASK (ONE in-flight dispatch), not an agent: `"<agent>:<n>"`
//! is a pid, and tasks form a TREE through the send chain (a `send` issued
//! inside a handler is a CHILD of that handler's task). `ps` reads the live
//! table; `cancel` kills a task AND ITS SUBTREE, like killing a process group.
//!
//! Both are SYSTEM verbs — baked into the substrate, answered natively by every
//! agent, in no bundle's verb map. So an AGENT can cancel another agent's work
//! (`agent_cancels_another_agents_task`) — that is the point: cancellation is a
//! property of the one primitive, not a UI feature bolted onto one bundle.
use crate::outcome::Item;

use super::*;
use crate::agent::Agent;
use crate::bundle::{BundleError, Handler, Reply};
use async_trait::async_trait;
use serde_json::Map;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

// ─── a test bundle: a handler that STAYS in flight + the on_cancel hook ───

/// What the test bundle records. `held` is a stand-in for a REAL resource (an
/// OS subprocess, a PTY): the slow handler takes it and only `on_cancel` gives
/// it back — aborting the future would leak it, which is the whole point of the
/// hook.
#[derive(Default)]
pub(crate) struct Shared {
    /// (agent, task_id, task_still_in_the_table_when_the_hook_ran)
    hooks: Mutex<Vec<(String, i64, bool)>>,
    /// Resources currently held, keyed by the task holding them.
    held: Mutex<HashSet<i64>>,
    /// How many times a counting handler actually RAN.
    runs: Mutex<usize>,
    /// When set, `on_cancel` answers `Err` instead of releasing the
    /// resource — exercises the "a hook that fails is logged and the kill
    /// still happens" path (`tasks.rs`'s `  [cancel] <id> bundle on_cancel
    /// raised: <e>` line).
    fail_on_cancel: std::sync::atomic::AtomicBool,
    /// A `slow` dispatch began: the event a test waits on (a stored permit, so one
    /// that began before the wait is not missed).
    slow_started: tokio::sync::Notify,
}

impl Shared {
    pub(crate) fn hook_log(&self) -> Vec<(String, i64, bool)> {
        self.hooks.lock().expect("hooks poisoned").clone()
    }
    pub(crate) fn run_count(&self) -> usize {
        *self.runs.lock().expect("runs poisoned")
    }
    pub(crate) fn held_ids(&self) -> HashSet<i64> {
        self.held.lock().expect("held poisoned").clone()
    }
    pub(crate) fn set_fail_on_cancel(&self, fail: bool) {
        self.fail_on_cancel
            .store(fail, std::sync::atomic::Ordering::SeqCst);
    }
}

struct SlowBundle {
    sh: Arc<Shared>,
}

crate::stand_in_verbs!(slowbundle_verbs { BoomV "boom" {  }, BootV "boot" {  }, ChainV "chain" { next: Option<String> }, ChainForkV "chain_fork" { next: Option<String> }, CountV "count" {  }, FastV "fast" {  }, FlakyV "flaky" { succeed_on: Option<i64> }, ForkV "fork" {  }, KillV "kill" { victim: Option<String> }, RaisedReplyV "raised_reply" {  }, ShutdownV "shutdown" {  }, SlowV "slow" { hold_ms: Option<i64> } });
#[async_trait]
impl Handler for SlowBundle {
    type Call = slowbundle_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn name(&self) -> &str {
        "slow"
    }
    fn verbs(&self) -> &'static [crate::Verb] {
        slowbundle_verbs::VERBS
    }
    fn record(&self) -> &'static crate::RecordDecl {
        crate::fixture_record!()
    }
    // DECLARES `shutdown` (in `verbs` above): that is what `shutdown_agents` selects
    // on, so the slow agent is one it tells.

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let payload = &call.payload();
        let verb = payload.get("type").and_then(Value::as_str).unwrap_or("");
        let reply = match verb {
            "boot" | "shutdown" => Value::Null,
            // `reflect_ms` on the record holds the reflect — what a deadline on a
            // whole-tree reflect has to cut short.
            "reflect" => {
                let ms = kernel
                    .agents
                    .get(agent_id)
                    .and_then(|a| a.meta.read().ok()?.get("reflect_ms")?.as_u64());
                if let Some(ms) = ms {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
                json!({
                    "id": agent_id.0,
                    "sentence": "slow test agent",
                })
            }
            // A RETURNED dict that merely carries `raised: true` — a relayed
            // peer's answer. Counted, so a retry would show.
            "raised_reply" => {
                *self.sh.runs.lock().expect("runs poisoned") += 1;
                json!({"error": "RuntimeError: on the peer", "raised": true})
            }
            // Returns immediately — the peer a batch uses to prove the slow item
            // did not serialize the fast one.
            "fast" => json!({"fast": true}),
            // A handler that PANICS. The kernel settles this as an outcome, so
            // the batch's other items are untouched and `send` returns normally.
            "boom" => panic!("kaput"),
            // Counts how many times the HANDLER actually ran under this id —
            // the only honest way to assert "exactly once".
            "count" => {
                let n = {
                    let mut g = self.sh.runs.lock().expect("runs poisoned");
                    *g += 1;
                    *g
                };
                json!({"run": n})
            }
            // Fails until the Nth run — the retry engine's canonical target.
            "flaky" => {
                let n = {
                    let mut g = self.sh.runs.lock().expect("runs poisoned");
                    *g += 1;
                    *g
                };
                let need = payload
                    .get("succeed_on")
                    .and_then(Value::as_u64)
                    .unwrap_or(3);
                if (n as u64) < need {
                    panic!("flaky miss {n}");
                }
                json!({"made_it": n})
            }
            // In flight until someone kills us (or the test ends). Takes the
            // "resource" for the duration — released ONLY by `on_cancel`.
            "slow" => {
                if let Some(t) = current_task() {
                    self.sh.held.lock().expect("held poisoned").insert(t.0);
                }
                self.sh.slow_started.notify_one();
                // `hold_ms` — a dispatch that really does settle, for the
                // shutdown quiet-phase twin. Default: outlives the test.
                let ms = payload
                    .get("hold_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(30_000);
                tokio::time::sleep(Duration::from_millis(ms)).await;
                json!({"finished": true}) // never reached in most of these tests
            }
            // A nested send — the callee's dispatch becomes a CHILD task of this one.
            "chain" => {
                let next = AgentId::from(payload.get("next").and_then(Value::as_str).unwrap_or(""));
                crate::test_support::send_settled(
                    kernel,
                    vec![Item::new(next, json!({"type": "slow"}))],
                )
                .await
                .remove(0)
                .result
            }
            // Work that OUTLIVES this dispatch: registered in the table, so `ps`
            // sees it and `cancel` can still reach it once the dispatch is gone.
            "fork" => {
                let sh = Arc::clone(&self.sh);
                let tid = kernel.spawn_task(agent_id, "job", async move {
                    if let Some(t) = current_task() {
                        sh.held.lock().expect("held poisoned").insert(t.0);
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                });
                json!({"task_id": tid.0})
            }
            // Fork long-lived work on a PEER, then stay in flight. The fork
            // outlives the `fork` dispatch and is re-parented to THIS task.
            "chain_fork" => {
                let next = AgentId::from(payload.get("next").and_then(Value::as_str).unwrap_or(""));
                let r = crate::test_support::send_settled(
                    kernel,
                    vec![Item::new(next, json!({"type": "fork"}))],
                )
                .await
                .remove(0)
                .result;
                tokio::time::sleep(Duration::from_secs(30)).await;
                r
            }
            // An AGENT cancelling another agent's work: discover via `ps`, then
            // `cancel`. Plain verbs — no bundle coupling.
            "kill" => {
                let victim = payload.get("victim").and_then(Value::as_str).unwrap_or("");
                let table = crate::test_support::send_settled(
                    kernel,
                    vec![Item::new(AgentId::from("kernel"), json!({"type": "ps"}))],
                )
                .await
                .remove(0)
                .result;
                let found = table["tasks"]
                    .as_array()
                    .and_then(|rows| {
                        rows.iter()
                            .find(|t| t["agent"] == json!(victim) && t["verb"] == json!("slow"))
                            .cloned()
                    })
                    .and_then(|t| t["id"].as_i64());
                match found {
                    None => json!({"error": "no victim task"}),
                    Some(task_id) => {
                        crate::test_support::send_settled(
                            kernel,
                            vec![Item::new(
                                AgentId::from("kernel"),
                                json!({"type": "cancel", "task_id": task_id}),
                            )],
                        )
                        .await
                        .remove(0)
                        .result
                    }
                }
            }
            other => json!({"error": format!("unknown verb {other:?}")}),
        };
        Ok(Some(reply))
    }

    /// The optional bundle hook — the SIGTERM half. Records that it ran BEFORE
    /// the abort (the task is still in the table here), which is the whole
    /// contract: a bundle gets to release real resources while its handler still
    /// exists.
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        let alive = kernel.tasks.contains(task_id);
        self.sh
            .hooks
            .lock()
            .expect("hooks poisoned")
            .push((agent_id.0.clone(), task_id.0, alive));
        self.sh
            .held
            .lock()
            .expect("held poisoned")
            .remove(&task_id.0);
        if self
            .sh
            .fail_on_cancel
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err("boom".into());
        }
        Ok(())
    }
}

// ─── harness ───────────────────────────────────────────────────

pub(crate) fn mk_kernel(sh: Arc<Shared>) -> Arc<Kernel> {
    let mut kernel = Kernel::new();
    kernel.bundles.register("slow.tools", SlowBundle { sh });
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    kernel
}

pub(crate) async fn mk_agent(kernel: &Arc<Kernel>, id: &str) -> AgentId {
    mk_agent_grant(kernel, id, Value::Null).await
}

/// Create a slow agent holding `can` (the line shape: `{target: {call: [..]}}`, …).
/// A `chain` send to a SIBLING needs a line, so the chain tests give one; the
/// target keeps no list of callers.
pub(crate) async fn mk_agent_grant(kernel: &Arc<Kernel>, id: &str, can: Value) -> AgentId {
    let mut payload = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "slow.tools", "id": id});
    if !can.is_null() {
        payload["can"] = can;
    }
    let r = crate::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel_state"), payload)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], json!(id), "create_agent failed: {r}");
    AgentId::from(id)
}

/// The `ps` reply rows — through the VERB, like any caller.
async fn rows(kernel: &Arc<Kernel>) -> Vec<Value> {
    let r = crate::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from("kernel"), json!({"type": "ps"}))],
    )
    .await
    .remove(0)
    .result;
    r["tasks"].as_array().cloned().unwrap_or_default()
}

async fn row_for(kernel: &Arc<Kernel>, agent: &AgentId, verb: &str) -> Option<Value> {
    rows(kernel)
        .await
        .into_iter()
        .find(|t| t["agent"] == json!(agent.0) && t["verb"] == json!(verb))
}

async fn cancel(kernel: &Arc<Kernel>, task_id: i64) -> Value {
    crate::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "cancel", "task_id": task_id}),
        )],
    )
    .await
    .remove(0)
    .result
}

/// Poll until `f` holds (the handler is in flight), or fail the test.
async fn wait_until<F: Fn() -> bool>(what: &str, f: F) {
    for _ in 0..300 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Wait until `agent`'s `verb` dispatch shows up in the table, then return its id.
async fn wait_for_task(kernel: &Arc<Kernel>, agent: &AgentId, verb: &str) -> i64 {
    for _ in 0..300 {
        if let Some(row) = row_for(kernel, agent, verb).await {
            return row["id"].as_i64().expect("task id");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {agent}'s {verb} task");
}

// ─── ps: the live table + the send TREE ────────────────────────

#[tokio::test]
async fn ps_shows_the_tree_of_a_nested_send() {
    // A `send` issued INSIDE a handler is a CHILD of that handler's task. `ps`
    // shows both rows with the parent link, so a caller sees who spawned what.
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent_grant(&kernel, "slow_a", json!({"slow_b": {"call": ["*"]}})).await;
    let b = mk_agent(&kernel, "slow_b").await;

    let caller = tokio::spawn({
        let k = Arc::clone(&kernel);
        let a = a.clone();
        async move {
            crate::test_support::send_settled(
                &k,
                vec![Item::new(a, json!({"type": "chain", "next": "slow_b"}))],
            )
            .await
            .remove(0)
            .result
        }
    });
    wait_for_task(&kernel, &b, "slow").await;

    let parent = row_for(&kernel, &a, "chain").await.expect("a's chain row");
    let child = row_for(&kernel, &b, "slow").await.expect("b's slow row");

    // A TASK ID IS A MESSAGE ID — the one counter's number, positive and
    // ascending: one number naming one thing in `ps`, `cancel`, the ledger, a
    // reply tag and the message log is worth more than a number that hides its
    // order.
    for row in [&parent, &child] {
        assert!(row["id"].as_i64().expect("id") > 0);
    }
    // The tree: b's dispatch is a child of a's dispatch. a's caller is the test
    // task — not a dispatch — so a's task is a root (init-owned).
    assert_eq!(child["parent"], parent["id"]);
    assert_eq!(parent["parent"], Value::Null);
    let keys: HashSet<&str> = parent
        .as_object()
        .expect("row object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        HashSet::from(["id", "agent", "parent", "verb", "started_at"])
    );
    assert!(parent["started_at"].is_f64(), "started_at is a float clock");
    // `ps` shows its own row too (it IS a dispatch) — the table is honest.
    assert!(rows(&kernel).await.iter().any(|t| t["verb"] == json!("ps")));

    caller.abort();
}

// ─── cancel: the subtree dies, the caller learns ───────────────

#[tokio::test]
async fn cancel_kills_the_whole_subtree() {
    // Cancelling A's task kills A AND the B dispatch A is blocked on — children
    // first, like killing a process group. The blocked caller's `send` RESOLVES
    // to {"cancelled": true}; it never raises.
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent_grant(&kernel, "slow_a", json!({"slow_b": {"call": ["*"]}})).await;
    let b = mk_agent(&kernel, "slow_b").await;

    let caller = tokio::spawn({
        let k = Arc::clone(&kernel);
        let a = a.clone();
        async move {
            crate::test_support::send_settled(
                &k,
                vec![Item::new(a, json!({"type": "chain", "next": "slow_b"}))],
            )
            .await
            .remove(0)
            .result
        }
    });
    let b_task = wait_for_task(&kernel, &b, "slow").await;
    let a_task = wait_for_task(&kernel, &a, "chain").await;

    let r = cancel(&kernel, a_task).await;
    assert_eq!(r["cancelled"], json!(true));
    // Leaves-up: the child is killed before the parent that awaits it.
    assert_eq!(r["killed"], json!([b_task, a_task]));

    // The subtree is GONE from the table.
    let live: HashSet<i64> = rows(&kernel)
        .await
        .iter()
        .filter_map(|t| t["id"].as_i64())
        .collect();
    assert!(
        !live.contains(&a_task) && !live.contains(&b_task),
        "{live:?}"
    );

    // The blocked caller gets the cancellation as a REPLY, not a panic.
    let reply = tokio::time::timeout(Duration::from_secs(2), caller)
        .await
        .expect("caller must resolve")
        .expect("caller must not panic");
    assert_eq!(reply, json!({"cancelled": true}));

    // The on_cancel hook ran for BOTH agents, each with its own task id, and in
    // both cases BEFORE the abort (the task was still live in the table).
    let log = sh.hook_log();
    assert_eq!(
        log.iter()
            .map(|(agent, tid, _)| (agent.as_str(), *tid))
            .collect::<Vec<_>>(),
        vec![(b.0.as_str(), b_task), (a.0.as_str(), a_task)],
    );
    assert!(
        log.iter().all(|(_, _, alive)| *alive),
        "hooks ran pre-abort"
    );
}

#[tokio::test]
async fn cancel_unknown_or_finished_task_is_honest() {
    // An unknown id — and an id that already finished — cancel NOTHING, and say
    // so: {"cancelled": false, "killed": []}. No pretending, no panic.
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "slow_a").await;

    // An id the counter never handed out: nothing to kill, and it says so.
    let r = cancel(&kernel, 999_999).await;
    assert_eq!(r, json!({"cancelled": false, "killed": []}));

    // A task id that WAS live and is now finished (we just cancelled it).
    let caller = tokio::spawn({
        let k = Arc::clone(&kernel);
        let a = a.clone();
        async move {
            crate::test_support::send_settled(&k, vec![Item::new(a, json!({"type": "slow"}))])
                .await
                .remove(0)
                .result
        }
    });
    let task_id = wait_for_task(&kernel, &a, "slow").await;
    let first = cancel(&kernel, task_id).await;
    assert_eq!(first["cancelled"], json!(true));
    let reply = tokio::time::timeout(Duration::from_secs(2), caller)
        .await
        .expect("caller must resolve")
        .expect("caller must not panic");
    assert_eq!(reply, json!({"cancelled": true}));

    let again = cancel(&kernel, task_id).await;
    assert_eq!(again, json!({"cancelled": false, "killed": []}));

    // A malformed call fails LOUD; it does not report a phantom success.
    let bad = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "cancel"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(bad["error"].is_string(), "expected an error: {bad}");
    assert!(bad.get("cancelled").is_none());

    // a float is neither an int nor a string: refused by the declaration (bad_arg,
    // naming the argument), never an honest {cancelled:false}.
    for f in [json!(3.5), json!(3.0)] {
        let r = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel"),
                json!({"type": "cancel", "task_id": f}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["reason"], "bad_arg", "task_id={f}: {r}");
        assert_eq!(r["arg"], "task_id");
    }
}

// ─── ps (a line on the root) and cancel (none): own tasks and those below ───

/// A slow agent created by the operator under `parent`.
async fn mk_child(kernel: &Arc<Kernel>, id: &str, parent: &str) -> AgentId {
    let r = crate::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": parent,
                   "handler_module": "slow.tools", "id": id}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], json!(id), "create_agent failed: {r}");
    AgentId::from(id)
}

/// The line on the root that `ps` takes (#1295): every agent below that reads the task
/// table holds it.
fn ps_line() -> Value {
    json!({"kernel_state": {"call": ["ps"]}})
}

/// Send `payload` to the kernel as `agent`.
async fn kernel_as(kernel: &Arc<Kernel>, agent: &AgentId, payload: Value) -> Value {
    let k = Arc::clone(kernel);
    crate::test_support::as_agent(agent.clone(), async move {
        crate::test_support::send_settled(&k, vec![Item::new(AgentId::from("kernel"), payload)])
            .await
            .remove(0)
            .result
    })
    .await
}

/// Start a `slow` dispatch on `agent` as the operator, and wait for its task.
async fn start_slow(
    kernel: &Arc<Kernel>,
    agent: &AgentId,
) -> (tokio::task::JoinHandle<Value>, i64) {
    let caller = tokio::spawn({
        let k = Arc::clone(kernel);
        let v = agent.clone();
        async move {
            crate::test_support::send_settled(&k, vec![Item::new(v, json!({"type": "slow"}))])
                .await
                .remove(0)
                .result
        }
    });
    let task = wait_for_task(kernel, agent, "slow").await;
    (caller, task)
}

#[tokio::test]
async fn ps_and_cancel_reach_own_tasks_and_those_below() {
    // An agent wields `ps` with its line on the root and `cancel` with none: the
    // killer's own handler finds its child's task through `ps` and cancels it.
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let killer = mk_agent_grant(&kernel, "slow_killer", ps_line()).await;
    let victim = mk_child(&kernel, "slow_victim", "slow_killer").await;
    let (caller, victim_task) = start_slow(&kernel, &victim).await;

    let r = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            killer,
            json!({"type": "kill", "victim": victim.0}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["cancelled"], json!(true), "{r}");
    assert_eq!(r["killed"], json!([victim_task]));

    let live: HashSet<i64> = rows(&kernel)
        .await
        .iter()
        .filter_map(|t| t["id"].as_i64())
        .collect();
    assert!(!live.contains(&victim_task));
    let reply = tokio::time::timeout(Duration::from_secs(2), caller)
        .await
        .expect("caller must resolve")
        .expect("caller must not panic");
    assert_eq!(reply, json!({"cancelled": true}));
}

#[tokio::test]
async fn ps_lists_no_task_outside_the_callers_tree() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let killer = mk_agent_grant(&kernel, "slow_killer", ps_line()).await;
    let stranger = mk_agent(&kernel, "slow_stranger").await;
    let (caller, task) = start_slow(&kernel, &stranger).await;

    // its `ps` does not show a sibling's task, so its kill finds nothing
    let table = kernel_as(&kernel, &killer, json!({"type": "ps"})).await;
    let rows_seen = table["tasks"].as_array().cloned().expect("ps answers");
    assert!(
        rows_seen.iter().all(|t| t["agent"] == json!(killer.0)),
        "{rows_seen:?}"
    );
    // a cancel by id of a task outside its tree answers as an unknown one
    let r = kernel_as(&kernel, &killer, json!({"type": "cancel", "task_id": task})).await;
    assert_eq!(r, json!({"cancelled": false, "killed": []}));
    assert!(rows(&kernel).await.iter().any(|t| t["id"] == json!(task)));
    caller.abort();
}

#[tokio::test]
async fn ps_nulls_a_parent_task_of_a_hidden_agent() {
    // slow_a (outside the viewer's tree) chains into slow_b (below the viewer):
    // the viewer sees b's task, and its parent — a's task — as null.
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let viewer = mk_agent_grant(&kernel, "slow_viewer", ps_line()).await;
    let b = mk_child(&kernel, "slow_b", "slow_viewer").await;
    let a = mk_agent_grant(&kernel, "slow_a", json!({"slow_b": {"call": ["*"]}})).await;
    let caller = tokio::spawn({
        let k = Arc::clone(&kernel);
        let a = a.clone();
        async move {
            crate::test_support::send_settled(
                &k,
                vec![Item::new(a, json!({"type": "chain", "next": "slow_b"}))],
            )
            .await
            .remove(0)
            .result
        }
    });
    wait_for_task(&kernel, &b, "slow").await;
    let operator_row = row_for(&kernel, &b, "slow").await.expect("b's slow row");
    assert!(
        operator_row["parent"].is_i64(),
        "the operator sees the parent"
    );
    let table = kernel_as(&kernel, &viewer, json!({"type": "ps"})).await;
    let seen = table["tasks"].as_array().cloned().expect("ps answers");
    let row = seen
        .iter()
        .find(|t| t["agent"] == json!(b.0) && t["verb"] == json!("slow"))
        .unwrap_or_else(|| panic!("the viewer sees its child's task: {seen:?}"));
    assert_eq!(row["parent"], Value::Null, "{row}");
    assert!(seen.iter().all(|t| t["agent"] != json!(a.0)), "{seen:?}");
    caller.abort();
}

#[tokio::test]
async fn service_tasks_show_to_the_operator_only() {
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let agent = mk_agent_grant(&kernel, "slow_a", ps_line()).await;
    let live = kernel.spawn_keepalive_task(
        &AgentId::from("kernel_state"),
        "persist_writer",
        std::future::pending::<()>(),
    );
    assert!(rows(&kernel).await.iter().any(|t| t["id"] == json!(live.0)));
    // an agent's ps never lists it, and its cancel never reaches it
    let table = kernel_as(&kernel, &agent, json!({"type": "ps"})).await;
    assert!(
        table["tasks"]
            .as_array()
            .expect("ps answers")
            .iter()
            .all(|t| t["id"] != json!(live.0)),
        "{table}"
    );
    let r = kernel_as(
        &kernel,
        &agent,
        json!({"type": "cancel", "task_id": live.0}),
    )
    .await;
    assert_eq!(r, json!({"cancelled": false, "killed": []}));
    assert!(kernel.tasks.contains(&live));
}

#[tokio::test]
async fn cancel_by_name_resolves_only_names_the_caller_started() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let owner = mk_agent(&kernel, "slow_owner").await;
    let other = mk_agent(&kernel, "slow_other").await;
    let target = mk_child(&kernel, "slow_target", "slow_other").await;
    // slow_other starts a named execution on its own child
    let started = tokio::spawn({
        let k = Arc::clone(&kernel);
        let other = other.clone();
        let t = target.clone();
        async move {
            crate::test_support::as_agent(other, async move {
                crate::test_support::send_settled(
                    &k,
                    vec![Item::new(t, json!({"type": "slow"})).with_id("job-x")],
                )
                .await
                .remove(0)
                .result
            })
            .await
        }
    });
    wait_for_task(&kernel, &target, "slow").await;
    // the owner (who did not start it) names it: unresolved
    let r = kernel_as(
        &kernel,
        &owner,
        json!({"type": "cancel", "task_id": "job-x"}),
    )
    .await;
    assert_eq!(r, json!({"cancelled": false, "killed": []}));
    // its originator resolves it and cancels its own child's work
    let r = kernel_as(
        &kernel,
        &other,
        json!({"type": "cancel", "task_id": "job-x"}),
    )
    .await;
    assert_eq!(r["cancelled"], json!(true), "{r}");
    let _ = tokio::time::timeout(Duration::from_secs(2), started).await;
}

// ─── on_cancel: the reliability hook ───────────────────────────

#[tokio::test]
async fn on_cancel_hook_runs_and_releases_its_resource() {
    // Aborting a future frees NO real resource. The slow handler TAKES one and
    // never gives it back on its own — only the hook does. Cancel must therefore
    // leave nothing held (this is the orphaned-subprocess class of bug).
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "slow_a").await;

    let caller = tokio::spawn({
        let k = Arc::clone(&kernel);
        let a = a.clone();
        async move {
            crate::test_support::send_settled(&k, vec![Item::new(a, json!({"type": "slow"}))])
                .await
                .remove(0)
                .result
        }
    });
    let task_id = wait_for_task(&kernel, &a, "slow").await;
    wait_until("the resource to be held", || {
        sh.held_ids().contains(&task_id)
    })
    .await;

    let r = cancel(&kernel, task_id).await;
    assert_eq!(r["cancelled"], json!(true));

    assert!(
        sh.held_ids().is_empty(),
        "on_cancel must release the resource: {:?}",
        sh.held_ids()
    );
    let log = sh.hook_log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, a.0);
    assert_eq!(log[0].1, task_id);
    assert!(log[0].2, "the hook ran BEFORE the abort");
    let _ = tokio::time::timeout(Duration::from_secs(2), caller).await;
}

#[tokio::test]
async fn on_cancel_failure_prints_a_log_line() {
    // The kernel prints `  [cancel] <id> bundle on_cancel raised:
    // <e>`, and cancel is not refusable:
    // the abort still happens even though the hook errored. (The line
    // itself is reviewed by inspection — see the note on the state-
    // subscriber twin about capturing process stdout under parallel tests.)
    let sh = Arc::new(Shared::default());
    sh.set_fail_on_cancel(true);
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "slow_a").await;

    let caller = tokio::spawn({
        let k = Arc::clone(&kernel);
        let a = a.clone();
        async move {
            crate::test_support::send_settled(&k, vec![Item::new(a, json!({"type": "slow"}))])
                .await
                .remove(0)
                .result
        }
    });
    let task_id = wait_for_task(&kernel, &a, "slow").await;
    wait_until("the resource to be held", || {
        sh.held_ids().contains(&task_id)
    })
    .await;

    let r = cancel(&kernel, task_id).await;
    assert_eq!(
        r["cancelled"],
        json!(true),
        "a raising hook does not block the abort"
    );
    // The hook DID run (it clears `held` before returning its Err) — the
    // failure is in its RETURN, not in whether it ran.
    assert!(sh.held_ids().is_empty());
    let _ = tokio::time::timeout(Duration::from_secs(2), caller).await;
}

// ─── long-lived work: init-adoption + reachable by cancel ──────

#[tokio::test]
async fn forked_work_outlives_its_dispatch_and_is_adopted_by_its_grandparent() {
    // Work can OUTLIVE the dispatch that spawned it (a job, a pump). The bundle
    // registers it with `kernel.spawn_task`, so `ps` sees it; when the dispatch
    // that forked it dies, the job is RE-PARENTED to that dispatch's parent
    // (init-adoption, exactly like Linux) — which is what makes "cancel the
    // message" also kill the jobs that message spawned.
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent_grant(&kernel, "slow_a", json!({"slow_b": {"call": ["*"]}})).await;
    let b = mk_agent(&kernel, "slow_b").await;

    let caller = tokio::spawn({
        let k = Arc::clone(&kernel);
        let a = a.clone();
        async move {
            crate::test_support::send_settled(
                &k,
                vec![Item::new(
                    a,
                    json!({"type": "chain_fork", "next": "slow_b"}),
                )],
            )
            .await
            .remove(0)
            .result
        }
    });
    let a_task = wait_for_task(&kernel, &a, "chain_fork").await;
    let job = wait_for_task(&kernel, &b, "job").await;

    // The `fork` dispatch that spawned the job is GONE (it replied at once) —
    // but the job lives on, re-parented to the task that forked it.
    for _ in 0..300 {
        if row_for(&kernel, &b, "fork").await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(row_for(&kernel, &b, "fork").await.is_none(), "fork retired");
    let job_row = row_for(&kernel, &b, "job").await.expect("job row");
    assert_eq!(job_row["parent"], json!(a_task), "init-adoption");

    // Killing the OUTER task reaches the forked job through the adopted link.
    let r = cancel(&kernel, a_task).await;
    assert_eq!(r["cancelled"], json!(true));
    assert_eq!(r["killed"], json!([job, a_task]));
    assert!(
        sh.held_ids().is_empty(),
        "the job's on_cancel must release it: {:?}",
        sh.held_ids()
    );
    let reply = tokio::time::timeout(Duration::from_secs(2), caller)
        .await
        .expect("caller must resolve")
        .expect("caller must not panic");
    assert_eq!(reply, json!({"cancelled": true}));
}

// ─── the substrate's own verbs: the root's verb docs, never a bundle's ──────

#[tokio::test]
async fn kernel_verbs_are_the_roots_verb_docs_only() {
    // `ps`/`cancel` and the tree verbs belong to no bundle — they are the
    // SUBSTRATE's own, answered by the root alone, and READ as the root's verb
    // docs (`reflect` with `tier`/`verb`/`part`); no reflect carries a
    // `kernel_verbs` key, and an agent below the root lists none of them.
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "slow_a").await;
    for target in [AgentId::from("kernel"), a.clone()] {
        let r = crate::test_support::send_settled(
            &kernel,
            vec![Item::new(target.clone(), json!({"type": "reflect"}))],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("kernel_verbs").is_none(), "{target}: {r}");
    }
    let below = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            a.clone(),
            json!({"type": "reflect", "part": "docs"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(below["verbs"].get("cancel").is_none(), "{below}");
    let one = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "reflect", "part": "docs"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(one["tier"], json!("oneliners"), "{one}");
    assert!(
        one["verbs"]["cancel"]
            .as_str()
            .unwrap()
            .starts_with("args: task_id:int|string (req) — Kills that task"),
        "{one}"
    );
    assert!(
        one["verbs"].get("get").is_none(),
        "`get` is not a kernel verb"
    );
    let detailed = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "reflect", "verb": "cancel", "tier": "detailed"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(detailed["verbs"].as_object().unwrap().len(), 1);
    assert!(detailed["verbs"]["cancel"]
        .as_str()
        .unwrap()
        .contains("SUBTREE"));
}

#[tokio::test]
async fn shutdown_agents_tells_every_agent_and_then_refuses_new_roots() {
    // THE POINT OF A GRACEFUL STOP. An agent must get the chance to persist
    // what matters before the process goes — so it is TOLD, its tools still
    // work, and only then does the door close. A stop that just killed tasks
    // would lose exactly the state the shutdown exists to save.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let a = mk_agent(&kernel, "sd_a").await;
    let b = mk_agent(&kernel, "sd_b").await;
    let out = kernel.shutdown_agents().await;
    assert_eq!(out["drained"], true, "{out}");
    let shut = out["shut"].as_array().expect("shut is a list").clone();
    for id in [&a, &b] {
        assert!(
            shut.iter().any(|s| s.as_str() == Some(id.as_str())),
            "every agent that ADVERTISES `shutdown` is told: {id} missing from {out}"
        );
    }
    assert!(kernel.draining(), "the drain flag holds after the verb");

    // A NEW ROOT IS REFUSED — and refused BEFORE it costs an id. An agent
    // send, not an operator one: the operator's control surface is how the stop
    // is watched and finished, so it is never what the drain closes.
    let peer = mk_agent(&kernel, "sd_peer").await;
    let out = crate::test_support::as_agent(
        AgentId::from("kernel_state"),
        crate::test_support::send_settled(&kernel, vec![Item::new(peer, json!({"type": "chain"}))]),
    )
    .await
    .remove(0);
    assert_eq!(out.status, crate::outcome::Status::Failed, "{out:?}");
    assert_eq!(
        out.result.get("reason").and_then(Value::as_str),
        Some(crate::refusal::DRAINING),
        "a new root while draining is refused, coded: {}",
        out.result
    );
    assert!(out.pid.is_none(), "and refused before it costs an id");
}

#[tokio::test]
async fn the_shutdown_agents_verb_tells_a_grandchild() {
    // Telling is kernel bookkeeping (the handler run directly, ungated), so every
    // advertising agent is told at ANY depth. Through the kernel verb the
    // dispatch runs AS THE ROOT, whose grant reaches no one — gated, a
    // grandchild would be refused and never told.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let p = mk_agent(&kernel, "sd_parent").await;
    let r = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "create_agent", "parent_id": p.as_str(),
                   "handler_module": "slow.tools", "id": "sd_grandchild"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["id"], "sd_grandchild", "{r}");
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "shutdown_agents"}),
        )],
    )
    .await
    .remove(0)
    .result;
    let shut = out["shut"].as_array().expect("shut is a list");
    assert!(
        shut.iter().any(|s| s == "sd_grandchild"),
        "the grandchild was not told: {out}"
    );
}

#[tokio::test]
async fn a_second_shutdown_agents_answers_the_same_and_shuts_nothing_new() {
    // IDEMPOTENT. An operator watching a stop will call it twice; the second
    // call must not be a second teardown.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let first = kernel.shutdown_agents().await;
    let second = kernel.shutdown_agents().await;
    assert_eq!(first["drained"], second["drained"]);
    assert_eq!(
        second["cancelled"].as_array().map(Vec::len),
        Some(0),
        "nothing new to cancel the second time: {second}"
    );
}

#[tokio::test]
async fn operator_only_verbs_refuse_every_agent_caller() {
    // A CHILD MAY NOT STOP THE TREE. Sent to any agent but the root, a kernel verb
    // is `not_here`; sent to the root by an agent, a process verb is refused before
    // anything runs: they are the in-process operator's alone.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let child = AgentId::from("sd_child");
    let _ = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({
                "type": "create_agent", "parent_id": "kernel_state",
                "handler_module": "slow.tools", "id": child.as_str(),
            }),
        )],
    )
    .await;
    let out = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(child.clone(), json!({"type": "shutdown_agents"}))],
    )
    .await
    .remove(0)
    .result;
    // THE ROUTER REFUSES IT FIRST: a coded `not_here` naming the verb and where
    // to send it.
    assert_eq!(
        out.get("reason").and_then(Value::as_str),
        Some("not_here"),
        "a child must be refused: {out}"
    );
    for verb in ["kernel_start", "shutdown_agents", "kernel_stop"] {
        let r = kernel_as(&kernel, &child, json!({"type": verb})).await;
        assert_eq!(
            r,
            crate::refusal::refusal(
                crate::refusal::NOT_ALLOWED,
                format!("{verb}: operator only")
            ),
            "{verb}"
        );
    }
    assert!(!kernel.draining(), "a refused call drains nothing");
}

#[tokio::test]
async fn a_stop_through_a_leg_is_refused() {
    // A remote operator's stop arrives through a leg, which sends it as itself: an
    // agent caller, refused the same way.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let leg = mk_agent(&kernel, "slow_leg").await;
    for verb in ["kernel_stop", "shutdown_agents"] {
        let r = kernel_as(&kernel, &leg, json!({"type": verb})).await;
        assert_eq!(r["reason"], json!("not_allowed"), "{verb}: {r}");
    }
    assert!(!kernel.draining());
}

#[tokio::test]
async fn a_keepalive_loop_is_neither_waited_for_nor_cancelled() {
    // THE PERSISTER MUST OUTLIVE THE STOP. It is the thing that writes what the
    // `shutdown` dispatches just produced; waiting for it would never return, and
    // cancelling it would drop the very rows the shutdown was for.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let live = kernel.spawn_keepalive_task(
        &AgentId::from("kernel_state"),
        "persist_writer",
        std::future::pending::<()>(),
    );
    assert!(
        kernel.tasks.pending(&[]).iter().all(|t| *t != live),
        "a keepalive task is not pending work"
    );
    let out = kernel.shutdown_agents().await;
    assert!(
        !out["cancelled"]
            .as_array()
            .expect("cancelled is a list")
            .iter()
            .any(|v| v.as_i64() == Some(live.0)),
        "the keepalive loop must survive the stop: {out}"
    );
    assert!(kernel.tasks.contains(&live), "and still be running");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forked_service_loop_is_not_waited_for_but_is_cancelled() {
    // `Kernel.shutdown_agents`: the quiet wait ignores `_keepalive` AND
    // `_forked`. A forked service loop (a PTY reader, a subprocess pump) never
    // ends, so waiting for one spent the WHOLE `QUIET_TIMEOUT` on every stop
    // and then cancelled it anyway. The cancel step still takes it — unlike a
    // keepalive, a fork does not outlive the stop.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let live = kernel.spawn_task(
        &AgentId::from("kernel_state"),
        "pty_reader",
        std::future::pending::<()>(),
    );
    assert!(
        kernel
            .tasks
            .pending_dispatches(&[])
            .iter()
            .all(|t| *t != live),
        "a forked loop is not a pending DISPATCH"
    );
    assert!(
        kernel.tasks.pending(&[]).contains(&live),
        "but it IS pending work the cancel step reaches"
    );
    let t0 = std::time::Instant::now();
    let out = kernel.shutdown_agents().await;
    let took = t0.elapsed();
    assert!(
        took < Duration::from_secs(1),
        "the quiet phase must not wait on a forked loop (QUIET_TIMEOUT), took {took:?}"
    );
    assert!(
        out["cancelled"]
            .as_array()
            .expect("cancelled is a list")
            .iter()
            .any(|v| v.as_i64() == Some(live.0)),
        "the cancel step still takes it: {out}"
    );
    assert!(!kernel.tasks.contains(&live), "and it is gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_quiet_phase_still_waits_for_a_real_in_flight_dispatch() {
    // THE OTHER HALF. Ignoring forks must not turn the graceful stop into a
    // kill: a dispatch actually running is waited for, and settles rather than
    // appearing in `cancelled`.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let a = mk_agent(&kernel, "sd_hold").await;
    let k = Arc::clone(&kernel);
    let running = tokio::spawn(async move {
        crate::test_support::send_settled(
            &k,
            vec![Item::new(a, json!({"type": "slow", "hold_ms": 400}))],
        )
        .await
        .remove(0)
    });
    while kernel.tasks.pending_dispatches(&[]).is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let t0 = std::time::Instant::now();
    let out = kernel.shutdown_agents().await;
    let took = t0.elapsed();
    assert!(
        took >= Duration::from_millis(300),
        "the quiet phase waits for in-flight work, took only {took:?}"
    );
    assert!(
        took < Duration::from_secs(9),
        "and it stops waiting once the work settles, well inside QUIET_TIMEOUT: {took:?}"
    );
    assert_eq!(
        out["cancelled"].as_array().map(Vec::len),
        Some(0),
        "a dispatch that settled is not cancelled: {out}"
    );
    let done = running.await.expect("the dispatch task joined");
    assert_eq!(done.status, crate::outcome::Status::Completed, "{done:?}");
}

/// A stop lets a pass finish: work that outlasts the interactive 10 s window is waited for,
/// not cancelled, up to the quiesce limit (15 s). Run on a paused clock.
#[tokio::test(start_paused = true)]
async fn a_pass_longer_than_ten_seconds_finishes_inside_the_stop() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "sd_long").await;
    let k = Arc::clone(&kernel);
    let running = tokio::spawn(async move {
        crate::test_support::send_settled(
            &k,
            vec![Item::new(a, json!({"type": "slow", "hold_ms": 13_000}))],
        )
        .await
        .remove(0)
    });
    // the dispatch began: its event, not a poll
    sh.slow_started.notified().await;
    let out = kernel.shutdown_agents().await;
    assert_eq!(
        out["cancelled"].as_array().map(Vec::len),
        Some(0),
        "nothing was cancelled: {out}"
    );
    let done = running.await.expect("the dispatch task joined");
    assert_eq!(done.status, crate::outcome::Status::Completed, "{done:?}");
}

/// Past the quiesce limit what remains is cancelled and settled (a hang does not hold the stop).
#[tokio::test(start_paused = true)]
async fn work_past_the_quiesce_limit_is_cancelled() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "sd_hang").await;
    let k = Arc::clone(&kernel);
    let running = tokio::spawn(async move {
        crate::test_support::send_settled(
            &k,
            vec![Item::new(a, json!({"type": "slow", "hold_ms": 600_000}))],
        )
        .await
        .remove(0)
    });
    // the dispatch began: its event, not a poll
    sh.slow_started.notified().await;
    let t0 = tokio::time::Instant::now();
    let out = kernel.shutdown_agents().await;
    let took = t0.elapsed();
    assert!(
        took >= crate::kernel::QUIET_TIMEOUT && took < crate::kernel::STOP_BUDGET,
        "{took:?}"
    );
    assert!(
        out["cancelled"].as_array().is_some_and(|c| !c.is_empty()),
        "{out}"
    );
    let done = running.await.expect("joined");
    assert_eq!(done.status, crate::outcome::Status::Cancelled, "{done:?}");
}

/// #1153: an INTERACTIVE quit gives running calls [`crate::kernel::INTERACTIVE_QUIET`], then
/// hurries: what remains is cancelled and settled, well before the full quiesce limit.
#[tokio::test(start_paused = true)]
async fn an_interactive_quit_waits_the_short_quiet_then_hurries() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "sd_quit").await;
    let k = Arc::clone(&kernel);
    let running = tokio::spawn(async move {
        crate::test_support::send_settled(
            &k,
            vec![Item::new(a, json!({"type": "slow", "hold_ms": 60_000}))],
        )
        .await
        .remove(0)
    });
    // the dispatch began: its event, not a poll
    sh.slow_started.notified().await;
    let t0 = tokio::time::Instant::now();
    let out = kernel.drain_within(crate::kernel::INTERACTIVE_QUIET).await;
    let took = t0.elapsed();
    assert!(
        took >= crate::kernel::INTERACTIVE_QUIET
            && took < crate::kernel::INTERACTIVE_QUIET + Duration::from_secs(6),
        "the short quiet, then the settle: {took:?}"
    );
    assert!(
        out["cancelled"].as_array().is_some_and(|c| !c.is_empty()),
        "{out}"
    );
    let done = running.await.expect("joined");
    assert_eq!(done.status, crate::outcome::Status::Cancelled, "{done:?}");
}

/// #1153: a call that ends inside the interactive quiet finishes; it is not cancelled.
#[tokio::test(start_paused = true)]
async fn a_call_shorter_than_the_interactive_quiet_finishes_at_a_quit() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "sd_short").await;
    let k = Arc::clone(&kernel);
    let running = tokio::spawn(async move {
        crate::test_support::send_settled(
            &k,
            vec![Item::new(a, json!({"type": "slow", "hold_ms": 5_000}))],
        )
        .await
        .remove(0)
    });
    // the dispatch began: its event, not a poll
    sh.slow_started.notified().await;
    let out = kernel.drain_within(crate::kernel::INTERACTIVE_QUIET).await;
    assert_eq!(
        out["cancelled"].as_array().map(Vec::len),
        Some(0),
        "nothing was cancelled: {out}"
    );
    let done = running.await.expect("the dispatch task joined");
    assert_eq!(done.status, crate::outcome::Status::Completed, "{done:?}");
}

// ── a fork is a message ────────────────────────────────────────────────

/// The end of a fork writes no row: whoever asked for it is told, once the fork is out of the
/// table; a call's end is not told there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_end_of_a_fork_is_told_and_a_calls_is_not() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "forker").await;
    let mut ends = kernel.tasks.fork_ends();
    let _ = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(a.clone(), json!({"type": "reflect"}))],
    )
    .await;
    let (go, wait) = tokio::sync::oneshot::channel::<()>();
    let id = kernel.spawn_task(&a, "handing_on", async move {
        let _ = wait.await;
    });
    assert!(ends.try_recv().is_err(), "nothing forked has ended");
    go.send(()).expect("the fork waits");
    let told = tokio::time::timeout(std::time::Duration::from_secs(5), ends.recv())
        .await
        .expect("told in time");
    assert_eq!(told, Some((a, "handing_on".to_string())));
    assert!(!kernel.tasks.pending(&[]).contains(&id), "its row is gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_task_writes_a_task_row() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let a = mk_agent(&kernel, "forker").await;
    let r = crate::test_support::send_settled(
        &kernel,
        vec![Item::new(a.clone(), json!({"type": "fork"}))],
    )
    .await
    .remove(0);
    let forked = r.result["task_id"].as_i64().expect("a forked task id");
    // THE TASK ID IS THE ROW ID: the fork took its number from the store by
    // writing the row, not from the counter behind the store's back.
    let row = kernel.rows.get_one(forked).expect("the task row");
    assert_eq!(row["kind"], json!("task"));
    assert_eq!(row["verb"], json!("job"));
    assert_eq!(row["agent"], json!("forker"));
    assert_eq!(
        row["parent"].as_i64(),
        r.pid.map(TaskId::get),
        "parent = the dispatch that forked it"
    );
    assert_eq!(
        row.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["kind", "verb", "parent", "id", "agent", "ts"],
        "the key order: the row as written, then what the store adds"
    );
    // …and it sits on the forking agent's list, beside its `call` rows.
    let mine = crate::test_support::rows_about(&kernel, &a);
    let kinds: Vec<&str> = mine
        .iter()
        .filter_map(|r| r.get("kind").and_then(Value::as_str))
        .collect();
    // the `fork` call, then the fork — the child's `boot` is kernel bookkeeping
    // (run directly, no call row).
    assert_eq!(kinds, vec!["call", "task"]);
}

/// A task whose parent has already ended keeps NAMING it — never dropped to
/// `None`: a task put outside every subtree cannot
/// be reached by `cancel` on the caller that forked it, and `ps` would answer
/// `parent: null` instead of naming the dispatch that spawned it.
#[tokio::test]
async fn a_task_keeps_a_parent_that_has_already_ended() {
    let sh = Arc::new(Shared::default());
    let kernel = mk_kernel(Arc::clone(&sh));
    let agent = mk_agent_grant(&kernel, "forker", json!({})).await;
    let handle = crate::tasks::TaskHandle::new();

    let dead = crate::tasks::TaskId(kernel.mint_id());
    // The forking dispatch ended before the work it forked registered itself —
    // the shape a bundle's long-lived loop has (the scheduler tick, a pty
    // reader): the parent id is real, the parent task is gone.
    assert!(!kernel.tasks.contains(&dead), "never registered");

    let forked = crate::tasks::TaskId(kernel.mint_id());
    kernel
        .tasks
        .register(&forked, &agent, "tick_loop", Some(dead), handle);

    let row = kernel
        .tasks
        .rows()
        .into_iter()
        .find(|r| r["id"] == json!(forked.get()))
        .expect("the forked task is in ps");
    assert_eq!(
        row["parent"],
        json!(dead.get()),
        "the id survives the parent — `null` would put it outside every subtree"
    );
    // And it is therefore NOT a root, so the shutdown sweep leaves it to the
    // subtree it belongs to (the `roots only` skip).
    assert!(!kernel.tasks.is_root(&forked));
}

/// Answer a ping.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PingV {}

mod per_instance_verbs {
    use super::PingV;
    static TEXTS: crate::texts::Texts = crate::texts::Texts::new("@@ verb.ping\nAnswer a ping.\n");
    crate::verbs! {
        texts: TEXTS;
        dynamic;
        "ping" => PingV,
    }
}

/// DYNAMIC VERBS:
/// the docs of an agent read its own table when its bundle names one: a bundle
/// whose agents serve different verbs declares them per agent instance
/// (`dynamic_verbs`); the verb docs of its `reflect` render them beside the builtin
/// ones.
#[tokio::test]
async fn verb_docs_of_an_agent_render_its_dynamic_verbs_beside_the_bundles_own() {
    struct PerInstance;
    #[async_trait]
    impl Handler for PerInstance {
        type Call = per_instance_verbs::Call;
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn name(&self) -> &str {
            "per_instance_probe"
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            per_instance_verbs::VERBS
        }
        fn dynamic_verbs(&self, agent: &Agent, _kernel: &crate::Kernel) -> Vec<crate::DynVerb> {
            if agent.id.as_str() == "plain" {
                return Vec::new();
            }
            vec![crate::DynVerb::new(
                format!("own_{}", agent.id.as_str()),
                "Only mine. A second sentence.",
                json!({"type": "object",
                        "properties": {"x": {"type": "integer", "description": "The x."}},
                        "required": ["x"]})
                .as_object()
                .expect("an object"),
            )]
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            id: &AgentId,
            call: Self::Call,
            kernel: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            let _ = (id, kernel, call);
            Ok(Some(json!({"ok": true})))
        }
    }
    let mut kernel = Kernel::new();
    kernel.bundles.register("per_instance_probe", PerInstance);
    let kernel = Arc::new(kernel);
    let root = Agent::new(
        AgentId::from("kernel_state"),
        Some("per_instance_probe".into()),
        None,
        Map::new(),
        PathBuf::new(),
        false,
    );
    kernel.register(Arc::clone(&root));
    kernel.set_root(root);
    for id in ["a1", "a2", "plain"] {
        kernel.register(Agent::new(
            AgentId::from(id),
            Some("per_instance_probe".into()),
            Some(AgentId::from("kernel_state")),
            Map::new(),
            PathBuf::new(),
            false,
        ));
    }
    let send = |target: &'static str, p: Value| {
        let k = Arc::clone(&kernel);
        async move {
            crate::test_support::send_settled(&k, vec![Item::new(AgentId::from(target), p)])
                .await
                .remove(0)
                .result
        }
    };
    let docs = |of: &'static str, extra: Value| {
        let mut p = json!({"type": "reflect", "tree": "none", "part": "docs"});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            p[k] = v;
        }
        send(of, p)
    };
    // an agent with a dynamic verb: the bundle's verb, the common ones, then its own
    let a1 = docs("a1", json!({})).await;
    let names: Vec<&str> = a1["verbs"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(names, ["ping", "reflect", "own_a1"], "{a1}");
    assert_eq!(a1["verbs"]["ping"], "No args — Answer a ping", "{a1}");
    assert_eq!(
        a1["verbs"]["own_a1"], "args: x:int (req) — Only mine",
        "{a1}"
    );
    // the ROOT answers the kernel's verbs too, as its reflect lists them
    let root_docs = docs("kernel_state", json!({"verb": "create_agent"})).await;
    assert!(
        root_docs["verbs"]["create_agent"].is_string(),
        "{root_docs}"
    );
    // the detailed tier of one dynamic verb: the whole doc, then each argument
    let a2 = docs("a2", json!({"tier": "detailed", "verb": "own_a2"})).await;
    assert_eq!(
        a2["verbs"],
        json!({"own_a2": "Only mine. A second sentence.\n\nargs:\n  x:int (req) — The x."}),
        "{a2}"
    );
    // an agent with none shows the bundle's and the common ones only
    let plain = docs("plain", json!({})).await;
    assert!(plain["verbs"].get("ping").is_some(), "{plain}");
    assert!(plain["verbs"].get("own_plain").is_none(), "{plain}");
    assert!(
        plain["verbs"]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with("own_")),
        "{plain}"
    );
    // another agent's dynamic verb is not this agent's
    let gone = docs("a1", json!({"verb": "own_a2"})).await;
    assert_eq!(gone["reason"], "bad_arg", "{gone}");
    assert!(gone["hint"].as_str().unwrap().contains("own_a1"), "{gone}");
    // a plain `reflect` renders the same one-line rows
    let r = send("a2", json!({"type": "reflect"})).await;
    assert_eq!(r["verbs"]["own_a2"], "args: x:int (req) — Only mine", "{r}");
    // the agent's own entry checks a call to a dynamic verb with the shared engine
    assert_eq!(
        send("a1", json!({"type": "own_a1", "x": 3})).await,
        json!({"ok": true})
    );
    assert_eq!(
        send("a1", json!({"type": "own_a1", "x": "3"})).await,
        json!({"ok": true})
    );
    let r = send("a1", json!({"type": "own_a1", "x": "three"})).await;
    assert_eq!(
        r["error"], "own_a1: argument 'x' must be int, got text \"three\"",
        "{r}"
    );
    let r = send("a1", json!({"type": "own_a2", "x": 3})).await;
    assert_eq!(r["reason"], "unhandled", "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hurried_stop_does_not_wait_for_in_flight_work() {
    // A second stop signal: the quiet wait ends at once and the running dispatch is
    // cancelled instead of waited for.
    let kernel = mk_kernel(Arc::new(Shared::default()));
    let a = mk_agent(&kernel, "sd_hurry").await;
    let k = Arc::clone(&kernel);
    let running = tokio::spawn(async move {
        crate::test_support::send_settled(
            &k,
            vec![Item::new(a, json!({"type": "slow", "hold_ms": 5000}))],
        )
        .await
        .remove(0)
    });
    while kernel.tasks.pending_dispatches(&[]).is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    kernel.hurry_shutdown();
    let t0 = std::time::Instant::now();
    let out = kernel.shutdown_agents().await;
    assert!(
        t0.elapsed() < Duration::from_secs(3),
        "a hurried stop does not wait: {:?}",
        t0.elapsed()
    );
    assert!(
        out["cancelled"].as_array().is_some_and(|c| !c.is_empty()),
        "the running dispatch is cancelled: {out}"
    );
    let done = running.await.expect("the dispatch task joined");
    assert_eq!(done.status, crate::outcome::Status::Cancelled, "{done:?}");
}
