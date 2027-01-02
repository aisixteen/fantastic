//! STREAMING PARTS: a model's
//! output streams to its addressees as parts — animation, never action; a
//! receiver can stop it; a cut pass leaves a marker on top of the context, never a
//! half answer.
//!
//! A child of `tests`, so it drives the same harness (a real `ram_store` named
//! `memory` under the root); the provider here streams each script entry in
//! 4-char chunks, optionally slowly.

use super::*;
use crate::stream_parts::{cut_marker, PartEvent, PartKind, PartSplitter};
use fantastic_kernel::test_support::{as_agent, grant};
use futures_util::StreamExt;
use std::collections::HashMap;

const CALL: &str = "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"type\":\"reflect\",\"bytes\":\"a </call> inside\"}}";
const DONE: &str = "finished";

// ─── the splitter ────────────────────────────────────────────────────────────

fn run(text: &str, n: usize) -> (Vec<PartEvent>, PartSplitter) {
    let mut sp = PartSplitter::new("ai");
    let mut ev = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    for chunk in chars.chunks(n) {
        ev.extend(sp.feed(&chunk.iter().collect::<String>()));
    }
    ev.extend(sp.finish());
    (ev, sp)
}

/// `(event, kind)` for every non-delta event.
fn shape(ev: &[PartEvent]) -> Vec<(&'static str, &'static str)> {
    ev.iter()
        .filter_map(|e| match e {
            PartEvent::Start(p) => Some(("start", p.kind.as_str())),
            PartEvent::End(p, _) => Some(("end", p.kind.as_str())),
            PartEvent::Abort(p, _) => Some(("abort", p.kind.as_str())),
            PartEvent::Delta(..) => None,
        })
        .collect()
}

/// The live stream shows TEXT only: prose and thinking are parts; a call is text in the
/// stream (calls run after the answer ends, and are read from the finished answer).
#[test]
fn parts_are_the_same_at_every_chunk_size() {
    let text = format!("hi <think>plan</think>ok {CALL} after {DONE}");
    for n in [1, 2, 5, text.chars().count()] {
        let (ev, sp) = run(&text, n);
        assert_eq!(
            shape(&ev),
            vec![
                ("start", "text"),
                ("end", "text"),
                ("start", "thinking"),
                ("end", "thinking"),
                ("start", "text"),
                ("end", "text")
            ],
            "{n}"
        );
        assert_eq!(sp.parts.len(), 3, "{n}");
        let shown: String = ev
            .iter()
            .filter_map(|e| match e {
                PartEvent::Delta(p, t) if p.kind == PartKind::Text => Some(t.as_str()),
                _ => None,
            })
            .collect();
        // the call's own bytes, `</call>` inside its JSON included, reach the stream whole
        assert!(shown.contains("a </call> inside"), "{n}: {shown}");
        assert!(shown.starts_with("hi "), "{n}: {shown}");
        assert!(shown.ends_with(DONE), "{n}: {shown}");
    }
}

#[test]
fn an_open_block_when_the_pass_ends_is_not_aborted_by_a_call() {
    // a cut call is prose in the stream: nothing opens, nothing aborts
    let (ev, _) = run(
        "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"x\"},\"type\":\"wr",
        3,
    );
    assert_eq!(
        shape(&ev),
        vec![("start", "text"), ("end", "text")],
        "{ev:?}"
    );
}

/// ONLY THE ANSWER ACTS: a call inside `<think>` streams as thinking.
#[test]
fn a_call_inside_a_thought_is_thinking_text() {
    let (ev, _) = run(&format!("<think>let me {DONE} then</think>"), 4);
    assert_eq!(shape(&ev), vec![("start", "thinking"), ("end", "thinking")]);
}

/// A THOUGHT WITH NO TEXT IS A THOUGHT (#973): the thinking part opens at `<think>`, so a
/// view shows it thinking before any text (or none) arrives, and ends at `</think>`.
#[test]
fn an_empty_thought_opens_and_ends_its_part() {
    let mut sp = PartSplitter::new("ai");
    assert_eq!(
        shape(&sp.feed("<think>")),
        vec![("start", "thinking")],
        "seen at the marker"
    );
    assert!(sp.in_think());
    let mut ev = sp.feed(&format!("</think>ok {DONE}"));
    ev.extend(sp.finish());
    assert_eq!(
        shape(&ev),
        vec![("end", "thinking"), ("start", "text"), ("end", "text")],
        "{ev:?}"
    );
    for n in [1, 3, 100] {
        let (ev, _) = run(&format!("<think></think>ok {DONE}"), n);
        assert_eq!(
            shape(&ev),
            vec![
                ("start", "thinking"),
                ("end", "thinking"),
                ("start", "text"),
                ("end", "text")
            ],
            "{n}"
        );
    }
}

#[test]
fn the_cut_marker_is_a_marker_not_a_half_answer() {
    let m = cut_marker(
        "said this <think>hidden</think>{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"x\"},",
        "model stopped generating",
    );
    assert_eq!(
        m.lines().collect::<Vec<_>>(),
        vec![
            "[model stopped generating]",
            "said this",
            "[a send call to x was not sent]"
        ]
    );
    assert_eq!(
        cut_marker("<think>hmm", "stopped by rx"),
        "[stopped by rx while thinking]"
    );
}

// ─── through an AI agent ─────────────────────────────────────────────────────

const SLOW: &str = "slow_backend.tools";

/// One agent's scripted passes, each streamed chunk by chunk.
struct SlowScript {
    scripts: std::sync::Mutex<std::collections::VecDeque<String>>,
    step: std::sync::Mutex<Duration>,
    requests: std::sync::Mutex<Vec<Vec<Value>>>,
    /// Fired when a request is served and when a chunk is sent: the tests wake on these
    /// events instead of polling a clock.
    progress: tokio::sync::Notify,
    /// How many chunks the provider has streamed, all passes.
    chunks: std::sync::atomic::AtomicUsize,
    /// The endpoint reports that it stopped at its output bound.
    bound: std::sync::atomic::AtomicBool,
}

impl SlowScript {
    fn new(scripts: std::collections::VecDeque<String>, step: Duration) -> Self {
        Self {
            scripts: std::sync::Mutex::new(scripts),
            step: std::sync::Mutex::new(step),
            requests: std::sync::Mutex::new(Vec::new()),
            progress: tokio::sync::Notify::new(),
            chunks: std::sync::atomic::AtomicUsize::new(0),
            bound: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn requests(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn request(&self, n: usize) -> Vec<Value> {
        self.requests.lock().unwrap()[n].clone()
    }
}

static SLOW_SCRIPTS: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Arc<SlowScript>>>> =
    std::sync::OnceLock::new();

fn slow_scripts() -> std::sync::MutexGuard<'static, HashMap<String, Arc<SlowScript>>> {
    SLOW_SCRIPTS
        .get_or_init(|| std::sync::Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
}

fn slow(agent: &AgentId, scripts: &[&str], step: Duration) -> Arc<SlowScript> {
    let s = Arc::new(SlowScript::new(
        scripts.iter().map(|t| (*t).to_string()).collect(),
        step,
    ));
    slow_scripts().insert(agent.as_str().to_string(), Arc::clone(&s));
    s
}

struct SlowProvider(Arc<SlowScript>);

#[async_trait]
impl Provider for SlowProvider {
    async fn chat(
        &self,
        messages: &[Value],
        _max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        if let Some(stream) = crate::tests::about(messages) {
            return Ok(stream);
        }
        self.0.requests.lock().unwrap().push(messages.to_vec());
        self.0.progress.notify_waiters();
        let text = self
            .0
            .scripts
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| DONE.to_string());
        let script = Arc::clone(&self.0);
        let chars: Vec<char> = text.chars().collect();
        let chunks: Vec<String> = chars.chunks(4).map(|c| c.iter().collect()).collect();
        Ok(Box::pin(futures_util::stream::iter(chunks).then(
            move |c| {
                let script = Arc::clone(&script);
                async move {
                    // the step is read per chunk: a test may speed the stream up midway
                    let step = *script.step.lock().unwrap();
                    if !step.is_zero() {
                        tokio::time::sleep(step).await;
                    }
                    script
                        .chunks
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    script.progress.notify_waiters();
                    Ok(ProviderEvent::Token(c))
                }
            },
        )))
    }
    fn model(&self) -> String {
        "stub".into()
    }
    fn report(&self) -> crate::provider::ProviderReport {
        let bound = self.0.bound.load(std::sync::atomic::Ordering::SeqCst);
        crate::provider::ProviderReport {
            stop_reason: bound.then(|| "max_tokens".to_string()),
            ..Default::default()
        }
    }
}

struct SlowBundle;

#[async_trait]
impl Handler for SlowBundle {
    crate::tests_decl::chat_decls!();
    fn name(&self) -> &str {
        "slow_backend"
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        // An unscripted agent (its `boot` at create) serves DONE passes. The script is
        // the one registered WHEN THE PASS STARTS: a pass may start outside a call to
        // the bundle, after a test scripted it anew.
        let me = agent_id.as_str().to_string();
        let script_now = move || {
            Arc::clone(slow_scripts().entry(me.clone()).or_insert_with(|| {
                Arc::new(SlowScript::new(
                    std::collections::VecDeque::new(),
                    Duration::ZERO,
                ))
            }))
        };
        let reply = verbs::handle(
            agent_id,
            call,
            kernel,
            CFG,
            move |_| Arc::new(SlowProvider(script_now())) as Arc<dyn Provider>,
            || json!({"id": "slow_backend"}),
        )
        .await?;
        Ok(Some(reply))
    }
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &fantastic_kernel::TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        verbs::on_delete(agent_id, kernel).await;
        Ok(())
    }
}

async fn slow_kernel(tmp: &TempDir) -> Arc<Kernel> {
    base_kernel(tmp, |k| k.bundles.register(SLOW, SlowBundle)).await
}

/// An AI agent on the shared memory store, granted `cli`.
async fn make_ai(kernel: &Arc<Kernel>, id: &str) -> AgentId {
    make_ai_as(kernel, id, SLOW).await
}

/// [`make_ai`] over the bundle `module` names.
async fn make_ai_as(kernel: &Arc<Kernel>, id: &str, module: &str) -> AgentId {
    let memory =
        fantastic_ram_store::test_support::memory_meta(kernel, id, json!({"cli": {"call": ["*"]}}))
            .await;
    let mut create = json!({
        "type": "create_agent",
        "parent_id": "kernel",
        "handler_module": module,
        "id": id,
        "model": "stub",
        "context_window": 32768,
    });
    for (k, v) in memory {
        create[k] = v;
    }
    let r = call(kernel, "kernel_state", create).await;
    assert_eq!(r["id"], json!(id), "{r}");
    AgentId::from(id)
}

async fn ram_store(kernel: &Arc<Kernel>, id: &str) {
    let r = call(
        kernel,
        "kernel_state",
        json!({
            "type": "create_agent",
            "parent_id": "kernel_state",
            "handler_module": fantastic_ram_store::HANDLER_MODULE,
            "id": id,
        }),
    )
    .await;
    assert_eq!(r["id"], json!(id), "{r}");
}

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload)],
    )
    .await
    .remove(0)
    .result
}

/// A registered reader of `src`'s traffic.
async fn watcher(
    kernel: &Arc<Kernel>,
    src: &str,
    id: &str,
) -> fantastic_kernel::inbox::InboxReceiver {
    let rx = kernel.ensure_inbox(&AgentId::from(id));
    assert!(fantastic_kernel::send::as_operator(
        kernel.watch(&AgentId::from(src), AgentId::from(id))
    )
    .await
    .is_none());
    rx
}

/// Every `part_*` event queued on the reader so far.
fn drain_parts(rx: &mut fantastic_kernel::inbox::InboxReceiver) -> Vec<Value> {
    let mut out = Vec::new();
    while let Some(v) = rx.try_recv() {
        if v.payload
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.starts_with("part_"))
        {
            out.push(v.into_payload());
        }
    }
    out
}

fn types(evs: &[Value]) -> Vec<String> {
    evs.iter()
        .map(|e| e["type"].as_str().unwrap_or_default().to_string())
        .collect()
}

async fn until_requests(s: &Arc<SlowScript>, n: usize) {
    until_progress(s, |s| s.requests() >= n, &format!("{n} requests")).await;
}

/// Wait until the provider has streamed `n` chunks (some text is out).
async fn until_chunks(s: &Arc<SlowScript>, n: usize) {
    until_progress(
        s,
        |s| s.chunks.load(std::sync::atomic::Ordering::SeqCst) >= n,
        &format!("{n} chunks"),
    )
    .await;
}

/// Wake on each request and chunk until `done`; the bound only FAILS a hang.
async fn until_progress(s: &Arc<SlowScript>, done: impl Fn(&SlowScript) -> bool, what: &str) {
    let wait = async {
        loop {
            // register before the check, so a request landing between them is not lost
            let woken = s.progress.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            if done(s) {
                return;
            }
            woken.await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(60), wait)
        .await
        .is_err()
    {
        panic!("timed out waiting for {what}: {} requests", s.requests());
    }
}

/// The last assistant message handed to the model in pass `n`.
fn last_assistant(s: &Arc<SlowScript>, n: usize) -> String {
    s.request(n)
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .and_then(|m| m["content"].as_str())
        .expect("an assistant message")
        .to_string()
}

/// The model is stopped at its output bound mid-call: the call is NOT dispatched, and the
/// conversation's newest assistant row is the cut marker, which the next message's
/// pass sees.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_stopped_at_its_bound_in_a_block_leaves_the_marker_on_top() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_cut")).await;
    ram_store(&kernel, "notes").await;
    grant(&kernel, ai.as_str(), "notes", json!({"call": ["*"]}));
    let mut rx = watcher(&kernel, ai.as_str(), "w_cut").await;
    let open_call =
        "going\n{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"type\":\"refl";
    let fp = slow(&ai, &[open_call, DONE], Duration::ZERO);
    fp.bound.store(true, std::sync::atomic::Ordering::SeqCst);
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    // a cut pass ends: the next message's pass sees the marker (#795, nothing re-asks
    // it). Sent once the first pass is over: one sent while it reads would be its own
    assert!(crate::tests::settle(&kernel).await);
    // the next answer ends of itself, not at the bound
    fp.bound.store(false, std::sync::atomic::Ordering::SeqCst);
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "next"}),
    )
    .await;
    until_requests(&fp, 2).await;
    // the second pass ends before its parts are read
    assert!(crate::tests::settle(&kernel).await);
    let marker = last_assistant(&fp, 1);
    assert_eq!(
        marker.lines().collect::<Vec<_>>(),
        vec![
            "[model stopped generating]",
            "going",
            "[a send call to notes was not sent]",
        ],
        "{marker}"
    );
    let seen = types(&drain_parts(&mut rx));
    assert_eq!(
        seen.first().map(String::as_str),
        Some("part_start"),
        "{seen:?}"
    );
    assert_eq!(
        seen.last().map(String::as_str),
        Some("part_end"),
        "{seen:?}"
    );
    // nothing was dispatched to notes: no reply came back for it
    let nxt = fp.request(1);
    let last = nxt.last().unwrap()["content"].to_string();
    assert!(!last.contains("reflect"), "{last}");
}

/// The provider reports the output bound and the answer is prose with no call (#1359): the
/// prose is never taken as the answer that ends the work. The row is the cut marker, as for
/// a call cut at the bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prose_cut_at_the_bound_is_a_cut_marker_and_never_the_answer() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_cut_prose")).await;
    let fp = slow(&ai, &["The first half of a sentence that", DONE], Duration::ZERO);
    fp.bound.store(true, std::sync::atomic::Ordering::SeqCst);
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert!(crate::tests::settle(&kernel).await);
    assert_eq!(fp.requests(), 1, "a cut answer is not asked again");
    fp.bound.store(false, std::sync::atomic::Ordering::SeqCst);
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "next"}),
    )
    .await;
    until_requests(&fp, 2).await;
    assert!(crate::tests::settle(&kernel).await);
    let marker = last_assistant(&fp, 1);
    assert_eq!(
        marker.lines().collect::<Vec<_>>(),
        vec![
            "[model stopped generating]",
            "The first half of a sentence that",
        ],
        "{marker}"
    );
}

/// A stream that never sends a byte is stopped like any other: `stop` closes the
/// pass, and `status` reports `generating: false` straight after (#177).
#[tokio::test]
async fn stop_during_a_stalled_stream_clears_generating() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_stall")).await;
    ram_store(&kernel, "rx").await;
    grant(&kernel, "rx", ai.as_str(), json!({"call": ["*"]}));
    // the first chunk never comes: the stream is stalled until the stop
    let fp = slow(&ai, &["never"], Duration::from_secs(600));
    let k = Arc::clone(&kernel);
    let target = ai.clone();
    let pass_task = tokio::spawn(async move {
        crate::tests::settled(
            &k,
            fantastic_kernel::test_support::send_settled(
                &k,
                vec![Item::new(
                    target,
                    json!({"type": "send", "text": "go", "client_id": "tab"}),
                )],
            ),
        )
        .await
        .remove(0)
    });
    until_requests(&fp, 1).await;
    let before = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "status"}))],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(before["generating"], json!(true), "{before}");
    let out = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "stop"}))],
        ),
    )
    .await
    .remove(0);
    assert_eq!(out.result, json!({"stopped": true}), "{:?}", out.result);
    let after = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "status"}))],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(after["generating"], json!(false), "{after}");
    // the message was acked when it was stored (#795): the stop ends the pass, not the send
    assert_eq!(pass_task.await.unwrap().result["accepted"], json!(true));
    // the stopped notice: the pass keeps its message, and a user row of kind
    // `stopped` says who stopped it — no bare marker is stored as an answer
    let rows = conversation(&kernel, &ai).await;
    let notice = rows
        .iter()
        .find(|r| r["kind"] == json!("stopped"))
        .and_then(|r| r["content"].as_str())
        .unwrap_or_default();
    assert!(
        notice.starts_with("[your pass was stopped by rx"),
        "{rows:#?}"
    );
    assert!(
        rows.iter().any(|r| r["content"] == json!("go")),
        "{rows:#?}"
    );
}

/// The SAME provider, behind a bundle whose cancel hook does not close the pass —
/// the kernel's cancel walk reaches the task and kills it, but the pass is left
/// open for `stop` to close (#177).
const SLOW_DEAF: &str = "slow_backend_deaf.tools";

struct DeafBundle;

#[async_trait]
impl Handler for DeafBundle {
    crate::tests_decl::chat_decls!();
    fn name(&self) -> &str {
        "slow_backend_deaf"
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Handler::handle(&SlowBundle, agent_id, call, kernel).await
    }
}

/// `stop` reaches a stream the kernel's cancel did not close (#177): the pass is
/// closed by `stop` itself — `generating` goes false, the aborted marker is stored,
/// and the stream is gone, so the FIFO lock is free for the next send at once.
#[tokio::test]
async fn stop_closes_a_stalled_pass_the_kernel_cancel_did_not_reach() {
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |k| k.bundles.register(SLOW_DEAF, DeafBundle)).await;
    let ai = make_ai_as(&kernel, &id_for(&tmp, "sp_deaf"), SLOW_DEAF).await;
    ram_store(&kernel, "rx").await;
    grant(&kernel, "rx", ai.as_str(), json!({"call": ["*"]}));
    let fp = slow(&ai, &["never"], Duration::from_secs(600));
    let k = Arc::clone(&kernel);
    let target = ai.clone();
    let pass_task = tokio::spawn(async move {
        crate::tests::settled(
            &k,
            fantastic_kernel::test_support::send_settled(
                &k,
                vec![Item::new(
                    target,
                    json!({"type": "send", "text": "go", "client_id": "tab"}),
                )],
            ),
        )
        .await
        .remove(0)
    });
    until_requests(&fp, 1).await;
    let out = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "stop"}))],
        ),
    )
    .await
    .remove(0);
    assert_eq!(out.result, json!({"stopped": true}), "{:?}", out.result);
    let after = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "status"}))],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(after["generating"], json!(false), "{after}");
    let rows = conversation(&kernel, &ai).await;
    assert!(
        rows.iter().any(|r| r["kind"] == json!("stopped")
            && r["content"]
                .as_str()
                .is_some_and(|c| c.starts_with("[your pass was stopped by rx"))),
        "{rows:#?}"
    );
    // the stream is gone: the next send runs at once, not behind the 600s stall
    *fp.step.lock().unwrap() = Duration::ZERO;
    let next = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                ai.clone(),
                json!({"type": "send", "text": "after", "client_id": "tab"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert!(next.get("raised").is_none(), "{next}");
    // the send is acked when stored: the pass's request follows, after the audit write (#942)
    until_requests(&fp, 2).await;
    assert_eq!(fp.requests(), 2, "the next send ran its own pass");
    let _ = pass_task.await;
}

/// A pass woken by a tool reply (#177) — the shape `deliver_reply` gives it: the
/// send runs as a dispatch row nested under a `deliver_reply` task. Stalled, then
/// stopped. The kernel's cancel reaches it: `stop` closes the pass through the
/// walk's `on_cancel` and needs no fallback. The pass ends, the marker is stored,
/// `status` reads `generating: false`, and the next send runs at once.
#[tokio::test]
async fn stop_reaches_a_reply_woken_pass() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_reply")).await;
    ram_store(&kernel, "rx").await;
    grant(&kernel, "rx", ai.as_str(), json!({"call": ["*"]}));
    let fp = slow(&ai, &["never"], Duration::from_secs(600));
    let k = Arc::clone(&kernel);
    let target = ai.clone();
    let born = crate::route::Born::of(&kernel, ai.as_str());
    // the reply is the agent's own arrival, delivered in its task
    as_agent(ai.clone(), async {
        kernel.spawn_task(&ai, "deliver_reply", async move {
            crate::route::deliver(
                &k,
                &target,
                target.as_str(),
                "tool reply",
                "tab",
                born,
                false,
                true,
            )
            .await;
        });
    })
    .await;
    until_requests(&fp, 1).await;
    let out = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "stop"}))],
        ),
    )
    .await
    .remove(0);
    assert_eq!(out.result, json!({"stopped": true}), "{:?}", out.result);
    let after = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "status"}))],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(after["generating"], json!(false), "{after}");
    let rows = conversation(&kernel, &ai).await;
    assert!(
        rows.iter().any(|r| r["kind"] == json!("stopped")
            && r["content"]
                .as_str()
                .is_some_and(|c| c.starts_with("[your pass was stopped by rx"))),
        "{rows:#?}"
    );
    *fp.step.lock().unwrap() = Duration::ZERO;
    let next = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                ai.clone(),
                json!({"type": "send", "text": "after", "client_id": "tab"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert!(next.get("raised").is_none(), "{next}");
    // the send is acked when stored: the pass's request follows, after the audit write (#942)
    until_requests(&fp, 2).await;
    assert_eq!(fp.requests(), 2, "the next send ran its own pass");
}

/// THE ABORT ARM (#177). The kernel's cancel does NOT find the pass: the task id
/// its in-flight entry records is not in the task table, so `cancel_task` answers
/// `{cancelled:false}` and runs no `on_cancel`. `stop` then closes the pass itself,
/// fires the generation's abort, and the send returns `{cancelled:true}` from its
/// abort arm — its provider stream dropped, the FIFO lock released — so the next
/// send runs at once.
#[tokio::test]
async fn stop_aborts_a_send_the_kernel_cancel_does_not_find() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_abort_arm")).await;
    ram_store(&kernel, "rx").await;
    grant(&kernel, "rx", ai.as_str(), json!({"call": ["*"]}));
    let fp = slow(&ai, &["never"], Duration::from_secs(600));
    let k = Arc::clone(&kernel);
    let target = ai.clone();
    let pass_task = tokio::spawn(async move {
        crate::tests::settled(
            &k,
            fantastic_kernel::test_support::send_settled(
                &k,
                vec![Item::new(
                    target,
                    json!({"type": "send", "text": "go", "client_id": "tab"}),
                )],
            ),
        )
        .await
        .remove(0)
    });
    until_requests(&fp, 1).await;
    // a task id the kernel's table never held: the kernel cancel cannot find it
    const UNKNOWN_TASK: &str = "9000000001";
    {
        let state = crate::state::state_for(&kernel, &ai);
        let mut cur = state.current_meta.lock().expect("current poisoned");
        cur.as_mut().expect("a pass in flight").task_id = Some(UNKNOWN_TASK.to_string());
    }
    let out = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "stop"}))],
        ),
    )
    .await
    .remove(0);
    assert_eq!(out.result, json!({"stopped": true}), "{:?}", out.result);
    // the message was acked when it was stored (#795); the stop's abort ended the pass
    let pass_out = pass_task.await.expect("the pass task");
    assert_eq!(
        pass_out.result["accepted"],
        json!(true),
        "{:?}",
        pass_out.result
    );
    let after = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "status"}))],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(after["generating"], json!(false), "{after}");
    let rows = conversation(&kernel, &ai).await;
    assert!(
        rows.iter().any(|r| r["kind"] == json!("stopped")
            && r["content"]
                .as_str()
                .is_some_and(|c| c.starts_with("[your pass was stopped by rx"))),
        "{rows:#?}"
    );
    *fp.step.lock().unwrap() = Duration::ZERO;
    let next = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                ai.clone(),
                json!({"type": "send", "text": "after", "client_id": "tab"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert!(next.get("raised").is_none(), "{next}");
    // the send is acked when stored: the pass's request follows, after the audit write (#942)
    until_requests(&fp, 2).await;
    assert_eq!(fp.requests(), 2, "the next send ran its own pass");
}

/// One thread, as one event loop: the stop lands between two chunks.
#[tokio::test]
async fn a_receiver_stops_the_stream_and_the_pass_keeps_a_marker() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_stop")).await;
    ram_store(&kernel, "rx").await;
    grant(&kernel, "rx", ai.as_str(), json!({"call": ["*"]}));
    let mut w = watcher(&kernel, ai.as_str(), "w_stop").await;
    let long = "partial words ".repeat(200);
    let fp = slow(&ai, &[&long, DONE], Duration::from_millis(10));
    // the send dispatch lasts as long as the stream: run it, stop it mid-way
    let k = Arc::clone(&kernel);
    let target = ai.clone();
    let pass_task = tokio::spawn(async move {
        crate::tests::settled(
            &k,
            fantastic_kernel::test_support::send_settled(
                &k,
                vec![Item::new(
                    target,
                    json!({"type": "send", "text": "go", "client_id": "tab"}),
                )],
            ),
        )
        .await
        .remove(0)
    });
    until_chunks(&fp, 4).await; // "partial words" has streamed
    let out = as_agent(
        "rx",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "stop"}))],
        ),
    )
    .await
    .remove(0);
    assert_eq!(out.result, json!({"stopped": true}), "{:?}", out.result);
    // the message was acked when it was stored (#795): the stop ends the pass, not the send
    assert_eq!(pass_task.await.unwrap().result["accepted"], json!(true));
    let seen = types(&drain_parts(&mut w));
    assert_eq!(
        seen.last().map(String::as_str),
        Some("part_abort"),
        "{seen:?}"
    );
    // the next pass sees what it was asked and the marker — never the half answer
    *fp.step.lock().unwrap() = Duration::ZERO;
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "again"}),
    )
    .await;
    until_requests(&fp, 2).await;
    let nxt = fp.request(1);
    assert!(
        nxt.iter().any(|m| m["role"] == "user"
            && m["content"].as_str().is_some_and(|c| c.contains("go"))),
        "{nxt:?}"
    );
    let answer = last_assistant(&fp, 1);
    // the fake provider keeps streaming during the sleep: the visible text is a run
    // of "partial words", never the bare marker; the stopped notice follows it.
    assert!(answer.starts_with("partial words"), "{answer}");
}

#[tokio::test]
async fn stop_with_nothing_in_flight_says_so() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_idle")).await;
    slow(&ai, &[], Duration::ZERO);
    let out = call(&kernel, ai.as_str(), json!({"type": "stop"})).await;
    assert_eq!(out, json!({"stopped": false}));
}

/// `rows` is the agent's in-memory head, as held, no transform: its rows, paged by row
/// id; a head not in memory yet is loaded by the first read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rows_is_a_view_of_what_the_agent_holds() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_rows")).await;
    ram_store(&kernel, "viewer").await;
    grant(&kernel, "viewer", ai.as_str(), json!({"call": ["rows"]}));
    let rows = |payload: Value| {
        let k = Arc::clone(&kernel);
        let target = ai.clone();
        async move {
            as_agent(
                "viewer",
                fantastic_kernel::test_support::send_settled(&k, vec![Item::new(target, payload)]),
            )
            .await
            .remove(0)
            .result
        }
    };
    let cold = rows(json!({"type": "rows"})).await;
    assert_eq!(
        cold,
        json!({"rows": [], "next": null, "total": 0}),
        "{cold}"
    );
    let fp = slow(
        &ai,
        &[r#"{"name":"nope","arguments":{}}"#, DONE],
        Duration::ZERO,
    );
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "hi"}),
    )
    .await;
    until_requests(&fp, 2).await;
    // the broken attempt is re-asked inside the pass (#795) and its rows land after the
    // second request starts: wait until the head holds the whole pass — hi, the end — so
    // the two reads below page one settled head (each `rows` call is atomic; two
    // calls are not one snapshot)
    assert!(
        crate::tests::settle(&kernel).await,
        "the agent never went quiet"
    );
    let settled = rows(json!({"type": "rows"})).await;
    // hi, the broken attempt and its re-ask (kept, `kind: attempt`), the answer
    assert_eq!(settled["total"], json!(4), "{settled}");
    let page = rows(json!({"type": "rows", "limit": 1})).await;
    let rest = rows(json!({"type": "rows", "after": page["next"]})).await;
    let total = page["total"].as_u64().expect("a total");
    assert!(total >= 2, "{page}");
    assert_eq!(page["rows"][0]["role"], json!("user"), "{page}");
    assert!(
        page["rows"][0]["content"]
            .as_str()
            .is_some_and(|c| c.contains("hi")),
        "{page}"
    );
    let n = |v: &Value| v["rows"].as_array().map_or(0, Vec::len) as u64;
    assert_eq!(n(&page) + n(&rest), total, "{page} {rest}");
    assert_eq!(rest["next"], Value::Null, "{rest}");
    // a new process holds no head before its first pass: the first read loads it
    crate::memory::mem(&kernel)
        .heads
        .lock()
        .unwrap()
        .remove(ai.as_str());
    let loaded = rows(json!({"type": "rows"})).await;
    assert_eq!(loaded, settled, "the stored conversation");
    // an ungranted caller is refused by the gate: the unknown answer
    ram_store(&kernel, "stranger").await;
    let out = as_agent(
        "stranger",
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(ai.clone(), json!({"type": "rows"}))],
        ),
    )
    .await
    .remove(0);
    assert_eq!(
        out.result,
        fantastic_kernel::test_support::unknown_to(&kernel, "stranger", ai.as_str()),
        "{:?}",
        out.result
    );
}

// ─── the match: draft ↔ final message ────────────────────────────────────────

/// The in-flight entry holds the live splitter: a `status` snapshot never
/// carries it (it is bookkeeping, and not JSON).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_during_a_stream_is_json() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_st")).await;
    let words = "words ".repeat(300);
    let fp = slow(&ai, &[&words, DONE], Duration::from_millis(10));
    let k = Arc::clone(&kernel);
    let target = ai.clone();
    let pass_task = tokio::spawn(async move {
        crate::tests::settled(
            &k,
            fantastic_kernel::test_support::send_settled(
                &k,
                vec![Item::new(
                    target,
                    json!({"type": "send", "client_id": "cli", "text": "go"}),
                )],
            ),
        )
        .await
        .remove(0)
    });
    until_chunks(&fp, 1).await;
    let out = call(&kernel, ai.as_str(), json!({"type": "status"})).await;
    serde_json::to_string(&out).expect("a status is JSON");
    assert!(
        out.get("current")
            .and_then(Value::as_object)
            .is_none_or(|c| !c.contains_key("parts")),
        "{out}"
    );
    // the assertions are made: let the rest of the stream out at once
    *fp.step.lock().unwrap() = Duration::ZERO;
    pass_task.await.unwrap();
}

/// Only a successful generation dispatches: a pass that wrote
/// a complete call and was then stopped at its bound with another open sends NEITHER, and the
/// marker names both as not sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_pass_sends_nothing_not_even_its_closed_calls() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_all")).await;
    ram_store(&kernel, "notes").await;
    grant(&kernel, ai.as_str(), "notes", json!({"call": ["*"]}));
    let done_one = "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"type\":\"reflect\"}}";
    let open_two =
        "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"type\":\"refl";
    let pass = format!("{done_one} then {open_two}");
    let fp = slow(&ai, &[&pass, DONE], Duration::ZERO);
    fp.bound.store(true, std::sync::atomic::Ordering::SeqCst);
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert!(crate::tests::settle(&kernel).await);
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "next"}),
    )
    .await;
    until_requests(&fp, 2).await;
    let marker = last_assistant(&fp, 1);
    assert_eq!(
        marker.lines().collect::<Vec<_>>(),
        vec![
            "[model stopped generating]",
            "then",
            "[a send call to notes was not sent]",
            "[a send call to notes was not sent]",
        ],
        "{marker}"
    );
    // nothing reached notes: no reply came back for the closed call either
    let nxt = fp.request(1);
    let last = nxt.last().unwrap()["content"].to_string();
    assert!(!last.contains("[reply to"), "{last}");
}

/// A model that writes two pieces at once and then pauses: both are shown, the second one
/// without waiting for a third (#1424).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_leaves_no_text_unseen() {
    use crate::events::{PartPublisher, PassParts};
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_pause")).await;
    let mut rx = watcher(&kernel, ai.as_str(), "w_pause").await;
    let parts = Arc::new(tokio::sync::Mutex::new(PassParts {
        splitter: PartSplitter::new(ai.as_str()),
        publisher: PartPublisher::new(Arc::clone(&kernel), ai.clone(), "cli".into(), None),
    }));
    as_agent(ai.as_str(), async {
        PassParts::show(&parts, "the first words ").await;
        PassParts::show(&parts, "and the rest of the line").await;
    })
    .await;
    let mut shown = String::new();
    for _ in 0..40 {
        for ev in drain_parts(&mut rx) {
            shown.push_str(ev["text"].as_str().unwrap_or_default());
        }
        if shown.ends_with("the line") {
            break;
        }
        tokio::time::sleep(PartPublisher::BATCH).await;
    }
    assert_eq!(shown, "the first words and the rest of the line");
}

/// Deltas go to the addressee's inbox only: the state stream
/// carries a part's lifecycle — start / end / abort — never a delta.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deltas_never_reach_the_state_stream() {
    let tmp = TempDir::new().unwrap();
    let kernel = slow_kernel(&tmp).await;
    let ai = make_ai(&kernel, &id_for(&tmp, "sp_q")).await;
    ram_store(&kernel, "notes").await;
    grant(&kernel, ai.as_str(), "notes", json!({"call": ["*"]}));
    let mut rx = watcher(&kernel, ai.as_str(), "w_q").await;
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let tap = Arc::clone(&seen);
    let _sub = kernel.add_state_subscriber(Arc::new(move |ev: &Value, _| {
        tap.lock().unwrap().push(ev.clone());
    }));
    let said = format!("checking\n{CALL}");
    let fp = slow(&ai, &[said.as_str(), DONE], Duration::ZERO);
    call(
        &kernel,
        ai.as_str(),
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    until_requests(&fp, 2).await;
    // The second request is served while the second pass already streams: its
    // `part_start` may be in the inbox. Judge the first pass's part, up to its end.
    let mut inbox = types(&drain_parts(&mut rx));
    let first_end = inbox
        .iter()
        .position(|t| t == "part_end")
        .expect("a part_end");
    inbox.truncate(first_end + 1);
    assert!(inbox.iter().any(|t| t == "part_delta"), "{inbox:?}");
    assert_eq!(
        inbox.first().map(String::as_str),
        Some("part_start"),
        "{inbox:?}"
    );
    assert_eq!(
        inbox.last().map(String::as_str),
        Some("part_end"),
        "{inbox:?}"
    );
    let on_stream: std::collections::BTreeSet<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| e["payload"]["type"].as_str())
        .filter(|t| t.starts_with("part_"))
        .map(str::to_string)
        .collect();
    assert_eq!(
        on_stream,
        ["part_end", "part_start"].map(String::from).into(),
        "{on_stream:?}"
    );
}

#[test]
fn stop_rows_with_nothing_said_has_no_answer() {
    let (shown, notice) = crate::stream_parts::stop_rows("", "rx");
    assert_eq!(shown, None);
    assert_eq!(notice, "[your pass was stopped by rx before you answered]");
}

#[test]
fn stop_rows_while_thinking() {
    let open = "\u{3c}think>hmm";
    let (shown, notice) = crate::stream_parts::stop_rows(open, "rx");
    assert_eq!(shown, None);
    assert_eq!(notice, "[your pass was stopped by rx while thinking]");
}

#[test]
fn stop_rows_keeps_the_partial_text() {
    let (shown, notice) = crate::stream_parts::stop_rows("partial words", "rx");
    assert_eq!(shown, Some("partial words".to_string()));
    assert_eq!(notice, "[your pass was stopped by rx]");
}
