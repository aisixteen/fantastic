//! A JOB'S END MESSAGE AND ITS CHAIN (#961): a job a call of an ended chain started (a
//! stop, a clear, a previous incarnation) is kept as a `late` row when it ends and wakes
//! nothing; a job of the current chain — a pass that ended with `done` included — wakes
//! the agent as any message does.
//!
//! The exec agent here is a stand-in that does what `exec_bridge` does: `start` acks at
//! once with a `job_id`, and the job's end is ONE `send` to the starter, made as the
//! starter's own call (`fantastic-exec/src/jobs.rs` `send_exit`), whose text is
//! `[exec job N ended] {result}`. The test ends a job with the stand-in's `end`. A test
//! can hold the next `start`'s ack until it releases it.

use super::*;
use std::sync::Mutex;

const DONE: &str = r#"{"name":"done","arguments":{}}"#;
const JOBS: &str = "jobs";

fantastic_kernel::stand_in_verbs!(job_verbs {
    Start "start" { command: Option<String> },
    End "end" { job_id: i64 },
});

/// The jobs the stand-in started, in start order, each with who started it; the hold
/// the next `start`'s ack waits on, if a test set one; a permit per job started.
#[derive(Default)]
struct Started(
    Mutex<Vec<(i64, Option<fantastic_kernel::Asker>)>>,
    Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    tokio::sync::Notify,
);

/// An exec agent stand-in: `start` acks with a fresh `job_id`; `end` sends the job's
/// end message to its starter, as the starter's own call.
struct FakeExec(Arc<Started>);

#[async_trait]
impl fantastic_kernel::bundle::Handler for FakeExec {
    type Call = job_verbs::Call;
    fn man(&self) -> &'static str {
        "A job runner stand-in."
    }
    fn name(&self) -> &str {
        "jobs"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        job_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        Ok(Some(match call {
            job_verbs::Call::Start(_) => {
                let job = kernel.mint_id();
                self.0
                     .0
                    .lock()
                    .unwrap()
                    .push((job, fantastic_kernel::Asker::current()));
                self.0 .2.notify_one();
                let ack = json!({"job_id": job, "status": "running", "pty": false});
                let Some(hold) = self.0 .1.lock().unwrap().take() else {
                    return Ok(Some(ack));
                };
                // the ack settles once the test releases it
                let pid = kernel.defer().expect("a dispatch defers").pid();
                let k = Arc::clone(kernel);
                tokio::spawn(async move {
                    let _ = hold.await;
                    k.settle_deferred(
                        pid,
                        fantastic_kernel::Outcome::new(
                            Some(pid),
                            fantastic_kernel::Status::Completed,
                            ack,
                        ),
                    );
                });
                Value::Null
            }
            job_verbs::Call::End(a) => {
                let asker = self
                    .0
                     .0
                    .lock()
                    .unwrap()
                    .iter_mut()
                    .find(|(j, _)| *j == a.job_id)
                    .and_then(|(_, asker)| asker.take());
                let Some(asker) = asker else {
                    return Ok(Some(json!({"error": "no such job"})));
                };
                let starter = asker.id().cloned().expect("an agent started it");
                let result = json!({"job_id": a.job_id, "status": "exited", "exit_code": 0, "lines": ["bye"]});
                let text = format!("[exec job {} ended] {result}", a.job_id);
                let item = Item::new(
                    starter,
                    json!({"type": "send", "client_id": "cli", "text": text}),
                );
                // answered once the starter took the message (its ack): a test then waits
                // for what the message woke
                let d = kernel.defer().expect("a dispatch defers");
                let (k, id) = (Arc::clone(kernel), a.job_id);
                kernel
                    .call_for_then(&asker, item, move |o| async move {
                        let pid = d.pid();
                        let out = json!({"ended": id, "taken": o.result});
                        k.settle_deferred(
                            pid,
                            fantastic_kernel::Outcome::new(
                                Some(pid),
                                fantastic_kernel::Status::Completed,
                                out,
                            ),
                        );
                    })
                    .await;
                Value::Null
            }
            job_verbs::Call::Reflect(_) => json!({"id": agent_id.as_str(), "sentence": "jobs"}),
        }))
    }
}

/// A kernel with the mock AI, a peer AI, and the job runner stand-in `jobs` the AI holds
/// a line on.
async fn with_jobs(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId, AgentId, Arc<Started>) {
    let started = Arc::new(Started::default());
    let s2 = Arc::clone(&started);
    let kernel = base_kernel(tmp, move |k| k.bundles.register("jobs.tools", FakeExec(s2))).await;
    let backend_id = id_for(tmp, tag);
    let file_id = format!("ff_{backend_id}");
    add_file_bridge(&kernel, &file_id, &tmp.path().join(".fantastic")).await;
    let backend = add_backend(&kernel, &backend_id, &file_id).await;
    let peer = add_peer(&kernel, tmp, &backend).await;
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
        AgentId::from("kernel_state"),
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "jobs.tools", "id": JOBS}),
    )])
    .await;
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
        AgentId::from("kernel_state"),
        json!({
            "type": "update_agent",
            "id": backend.as_str(),
            "can": {"$parent": {"call": ["*"]}, file_id: {"call": ["*"]}, "cli": {"call": ["*"]}, MEMORY: {"call": ["*"]}, peer.as_str(): {"call": ["*"]}, JOBS: {"call": ["*"]}},
        }),
    )])
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    (kernel, backend, peer, started)
}

/// A `start` call to the stand-in, its reply going to `reply_to`.
fn start(reply_to: &str) -> String {
    call_envelope(
        JOBS,
        json!({"type": "start", "command": "make"}),
        Some(reply_to),
    )
}

/// The id of the `n`th job the stand-in started.
fn job(started: &Started, n: usize) -> i64 {
    started.0.lock().unwrap()[n].0
}

/// One operator call to `target`, its reply.
async fn op(kernel: &Arc<Kernel>, target: &AgentId, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(target.clone(), payload)])
        .await
        .remove(0)
        .result
}

/// Job `id` ends: its end message reaches its starter; then every agent goes quiet.
async fn end(kernel: &Arc<Kernel>, id: i64) {
    let r = op(
        kernel,
        &AgentId::from(JOBS),
        json!({"type": "end", "job_id": id}),
    )
    .await;
    assert_eq!(r["ended"], json!(id), "{r}");
    assert!(settle(kernel).await, "the agents never went quiet");
}

/// The contents of `agent`'s `late` rows.
async fn late_rows(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<String> {
    history_of(kernel, agent)
        .await
        .expect("the history reads")
        .iter()
        .filter(|r| r["kind"] == "late")
        .filter_map(|r| r["content"].as_str().map(str::to_string))
        .collect()
}

/// The head of job `id`'s end message.
fn ended(id: i64) -> String {
    format!("[exec job {id} ended]")
}

/// A pass that starts a job (its reply wakes the next pass), and that next pass, held at
/// its request, then STOPPED. Returns the script.
async fn start_then_stop(
    kernel: &Arc<Kernel>,
    backend: &AgentId,
    more: Vec<Vec<ScriptEvent>>,
) -> Arc<MockScript> {
    let mut passes = vec![pass(start("self")), pass(DONE)];
    passes.extend(more);
    let s = script(backend, passes, Duration::ZERO);
    let first = s.hold_next();
    let _ = op(
        kernel,
        backend,
        json!({"type": "send", "text": "build it", "client_id": "o"}),
    )
    .await;
    assert!(until_passes(&s, 1).await, "the first pass never started");
    // the gate of the first pass is spent: hold the second, which the start's reply wakes
    let second = s.hold_next();
    first.notify_one();
    assert!(until_passes(&s, 2).await, "the start's reply woke no pass");
    let r = op(kernel, backend, json!({"type": "stop"})).await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    second.notify_one();
    assert!(settle(kernel).await, "the agents never went quiet");
    s
}

/// A pass starts a job, is stopped, the job ends: the end message is stored as `late`
/// and no pass follows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_of_a_stopped_chain_ends_late_and_wakes_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobstop").await;
    let s = start_then_stop(&kernel, &backend, vec![pass(DONE)]).await;
    let id = job(&started, 0);
    end(&kernel, id).await;
    assert_eq!(s.passes_served(), 2, "the stopped worker went on working");
    let late = late_rows(&kernel, &backend).await;
    assert!(late.iter().any(|c| c.contains(&ended(id))), "{late:?}");
}

/// A pass starts a job and is not stopped: the end message wakes the next pass, which
/// reads it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_of_the_current_chain_wakes_the_next_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobnow").await;
    let s = script(
        &backend,
        vec![pass(start("self")), pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    let _ = settled(
        &kernel,
        op(
            &kernel,
            &backend,
            json!({"type": "send", "client_id": "cli", "text": "build it"}),
        ),
    )
    .await;
    assert_eq!(s.passes_served(), 2);
    let id = job(&started, 0);
    end(&kernel, id).await;
    assert_eq!(s.passes_served(), 3, "the job's end woke no pass");
    assert!(
        has(&s.request(2), &ended(id)),
        "the pass did not read the end"
    );
    assert!(
        late_rows(&kernel, &backend).await.is_empty(),
        "a live chain's job was kept late"
    );
}

/// A pass starts a job and ends with `done`: `done` does not end the chain, so the end
/// message wakes the next pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_of_a_pass_that_ended_with_done_wakes_the_next_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobdone").await;
    let s = script(
        &backend,
        vec![pass(format!("{}\n{DONE}", start("null"))), pass(DONE)],
        Duration::ZERO,
    );
    let _ = settled(
        &kernel,
        op(
            &kernel,
            &backend,
            json!({"type": "send", "client_id": "cli", "text": "build it"}),
        ),
    )
    .await;
    assert_eq!(s.passes_served(), 1);
    let id = job(&started, 0);
    end(&kernel, id).await;
    assert_eq!(s.passes_served(), 2, "the job's end woke no pass");
    assert!(
        late_rows(&kernel, &backend).await.is_empty(),
        "a done pass's job was kept late"
    );
}

/// A job started before `context_clear` ends after it: `late`, no pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_started_before_a_clear_ends_late() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobclear").await;
    let s = script(
        &backend,
        vec![pass(format!("{}\n{DONE}", start("null"))), pass(DONE)],
        Duration::ZERO,
    );
    let _ = settled(
        &kernel,
        op(
            &kernel,
            &backend,
            json!({"type": "send", "client_id": "cli", "text": "build it"}),
        ),
    )
    .await;
    let r = op(
        &kernel,
        &backend,
        json!({"type": "context_clear", "why": "next task"}),
    )
    .await;
    assert!(r.get("cleared").is_some(), "{r}");
    let id = job(&started, 0);
    end(&kernel, id).await;
    assert_eq!(s.passes_served(), 1, "the old thread's job woke a pass");
    let late = late_rows(&kernel, &backend).await;
    assert!(late.iter().any(|c| c.contains(&ended(id))), "{late:?}");
}

/// A job whose `start` acks only after a `context_clear` landed (the routing decided
/// before the clear): the job is the old thread's, so its end is `late` and wakes no pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_whose_start_acks_after_a_clear_ends_late() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobclearack").await;
    let (release, hold) = tokio::sync::oneshot::channel();
    *started.1.lock().unwrap() = Some(hold);
    let s = script(
        &backend,
        vec![pass(format!("{}\n{DONE}", start("null"))), pass(DONE)],
        Duration::ZERO,
    );
    let _ = op(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "build it"}),
    )
    .await;
    let begun = tokio::time::timeout(Duration::from_secs(60), started.2.notified()).await;
    assert!(begun.is_ok(), "the job never started");
    let r = op(
        &kernel,
        &backend,
        json!({"type": "context_clear", "why": "next task"}),
    )
    .await;
    assert!(r.get("cleared").is_some(), "{r}");
    release.send(()).expect("the start still waits for its ack");
    assert!(settle(&kernel).await, "the agents never went quiet");
    let id = job(&started, 0);
    end(&kernel, id).await;
    assert_eq!(s.passes_served(), 1, "the old thread's job woke a pass");
    let late = late_rows(&kernel, &backend).await;
    assert!(late.iter().any(|c| c.contains(&ended(id))), "{late:?}");
}

/// After a stop, a new `send` from another agent wakes the agent as any message does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_stop_a_peers_send_still_wakes_the_agent() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, peer, _) = with_jobs(&tmp, "jobpeer").await;
    let s = start_then_stop(&kernel, &backend, vec![pass(DONE)]).await;
    let target = backend.clone();
    let k = Arc::clone(&kernel);
    let out = fantastic_kernel::test_support::as_agent(peer, async move {
        fantastic_kernel::test_support::settled(
            &k,
            vec![Item::new(
                target,
                json!({"type": "send", "client_id": "cli", "text": "check-in"}),
            )],
        )
        .await
        .remove(0)
        .result
    })
    .await;
    assert_eq!(out["accepted"], json!(true), "{out}");
    assert!(settle(&kernel).await, "the agents never went quiet");
    assert_eq!(s.passes_served(), 3, "the peer's message woke no pass");
    assert!(
        has(&s.request(2), "check-in"),
        "the pass did not read the peer's message"
    );
}

/// Two jobs: one started by a chain a stop ended, one by the chain after it. The first
/// ends late and wakes nothing; the second wakes the next pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn of_two_jobs_only_the_new_chains_wakes() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobtwo").await;
    let _ = start_then_stop(&kernel, &backend, Vec::new()).await;
    // the new chain: its own script, whatever the stopped pass left unserved
    let s = script(
        &backend,
        vec![pass(format!("{}\n{DONE}", start("null"))), pass(DONE)],
        Duration::ZERO,
    );
    let _ = settled(
        &kernel,
        op(
            &kernel,
            &backend,
            json!({"type": "send", "text": "again", "client_id": "o"}),
        ),
    )
    .await;
    assert_eq!(s.passes_served(), 1, "the new message woke no pass");
    let (old, new) = (job(&started, 0), job(&started, 1));
    end(&kernel, old).await;
    assert_eq!(s.passes_served(), 1, "the stopped chain's job woke a pass");
    end(&kernel, new).await;
    assert_eq!(s.passes_served(), 2, "the new chain's job woke no pass");
    assert!(
        has(&s.request(1), &ended(new)),
        "the pass did not read the new job's end"
    );
    let late = late_rows(&kernel, &backend).await;
    assert!(late.iter().any(|c| c.contains(&ended(old))), "{late:?}");
    assert!(!late.iter().any(|c| c.contains(&ended(new))), "{late:?}");
}

/// A job that ends after the agent's restart (a `boot`: a new incarnation) was started by
/// the previous incarnation's chain: `late`, no pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_that_ends_after_a_restart_is_late() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobboot").await;
    let s = script(
        &backend,
        vec![pass(format!("{}\n{DONE}", start("null"))), pass(DONE)],
        Duration::ZERO,
    );
    let _ = settled(
        &kernel,
        op(
            &kernel,
            &backend,
            json!({"type": "send", "client_id": "cli", "text": "build it"}),
        ),
    )
    .await;
    let _ = settled(&kernel, op(&kernel, &backend, json!({"type": "boot"}))).await;
    let id = job(&started, 0);
    end(&kernel, id).await;
    assert_eq!(
        s.passes_served(),
        1,
        "the previous incarnation's job woke a pass"
    );
    let late = late_rows(&kernel, &backend).await;
    assert!(late.iter().any(|c| c.contains(&ended(id))), "{late:?}");
}

/// #1327: a started job answered its call at once, so while it runs no call is out: the
/// last `done` says none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_job_is_no_call_that_is_out() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobout").await;
    let _s = script(&backend, vec![pass(start("self")), pass(DONE)], Duration::ZERO);
    let mut rx = kernel.ensure_inbox(&backend);
    let _ = op(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "build it"}),
    )
    .await;
    assert!(settle(&kernel).await, "the agents never went quiet");
    assert_eq!(started.0.lock().unwrap().len(), 1, "the job runs");
    let mut last = Value::Null;
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        if p["type"] == json!("status") && p["phase"] == json!("done") {
            last = p;
        }
    }
    assert_eq!(last["detail"]["reason"], json!("ok"), "{last}");
    assert_eq!(last["detail"]["calls_out"], json!(0), "{last}");
}

/// A stopped pass that started no job: the next message wakes the agent, and nothing is
/// kept late.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_pass_with_no_jobs_leaves_the_next_message_to_wake() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, _) = with_jobs(&tmp, "jobnone").await;
    let s = script(&backend, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    let gate = s.hold_next();
    let _ = op(
        &kernel,
        &backend,
        json!({"type": "send", "text": "one", "client_id": "o"}),
    )
    .await;
    assert!(until_passes(&s, 1).await, "the first pass never started");
    let r = op(&kernel, &backend, json!({"type": "stop"})).await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    gate.notify_one();
    assert!(settle(&kernel).await, "the agents never went quiet");
    let _ = settled(
        &kernel,
        op(
            &kernel,
            &backend,
            json!({"type": "send", "text": "two", "client_id": "o"}),
        ),
    )
    .await;
    assert_eq!(s.passes_served(), 2, "the next message woke no pass");
    assert!(
        late_rows(&kernel, &backend).await.is_empty(),
        "a message was kept late"
    );
}

/// A PAUSE IS NO STOP (#1318): a job of a pass the pause ended is held when it ends, and the
/// resume wakes one pass that reads its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_that_ends_while_its_agent_is_paused_is_read_after_the_resume() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend, _, started) = with_jobs(&tmp, "jobpause").await;
    let s = script(
        &backend,
        vec![pass(start("self")), pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    let first = s.hold_next();
    let go = json!({"type": "send", "text": "build it", "client_id": "o"});
    let _ = op(&kernel, &backend, go).await;
    assert!(until_passes(&s, 1).await, "the first pass never started");
    let _second = s.hold_next();
    first.notify_one();
    assert!(until_passes(&s, 2).await, "the start's reply woke no pass");
    let r = op(&kernel, &backend, json!({"type": "pause"})).await;
    assert_eq!(r["paused"], json!(true), "{r}");
    let id = job(&started, 0);
    let r = op(
        &kernel,
        &AgentId::from(JOBS),
        json!({"type": "end", "job_id": id}),
    )
    .await;
    assert_eq!(r["taken"]["paused"], json!(true), "{r}");
    assert_eq!(s.passes_served(), 2, "a paused agent runs no pass");
    let r = op(&kernel, &backend, json!({"type": "resume"})).await;
    assert_eq!(r, json!({"resumed": true, "released": 1}));
    assert!(settle(&kernel).await, "the agents never went quiet");
    assert_eq!(s.passes_served(), 3, "one pass reads the end");
    assert!(s.request(2).contains(&ended(id)));
    assert!(late_rows(&kernel, &backend).await.is_empty());
}

/// A reply to a call made before `context_clear` is the old thread's (#1319): `late`, no pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_that_crosses_a_clear_is_late() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = with_sleeper(&tmp, "replyclear").await;
    let call = call_envelope(
        "sleeper",
        json!({"type": "send", "text": "nap", "ms": 1000}),
        Some("self"),
    );
    let s = script(
        &backend,
        vec![pass(format!("{call}\n{DONE}")), pass(DONE)],
        Duration::ZERO,
    );
    let _ = op(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "call it"}),
    )
    .await;
    until_life(&kernel, "the call is out", &backend, |l| {
        !l.running && l.open > 0
    })
    .await;
    let r = op(
        &kernel,
        &backend,
        json!({"type": "context_clear", "why": "next task"}),
    )
    .await;
    assert!(r.get("cleared").is_some(), "{r}");
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "the old thread's reply woke a pass");
    let late = late_rows(&kernel, &backend).await;
    assert!(late.iter().any(|c| c.contains("slept")), "{late:?}");
}

/// The agent's own `context_clear`: its reply is read in the new thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reply_to_an_agents_own_clear_wakes_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "ownclear").await;
    let clear = call_envelope(
        backend.as_str(),
        json!({"type": "context_clear", "why": "next task"}),
        Some("self"),
    );
    let s = script(&backend, vec![pass(clear), pass(DONE)], Duration::ZERO);
    let _ = op(
        &kernel,
        &backend,
        json!({"type": "send", "client_id": "cli", "text": "clear yourself"}),
    )
    .await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 2, "the clear's reply woke nothing");
    assert!(late_rows(&kernel, &backend).await.is_empty());
}
