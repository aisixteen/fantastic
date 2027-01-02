//! The pass path of a pass and of its helpers (#766, spec 2.7 and H11): retries
//! inside the pass, and the task pass the harness's helpers make. The cases of the old
//! stream checker (`tests_stream_cut.rs`, #499) live here with their fixtures: a foreign
//! tag is no longer cut and corrected by the router, it fails the attempt and is
//! re-asked inside the pass.

use super::*;
use crate::agent_loop::{run_generation, GenFailure, Generation};
use crate::grammar::Grammar;
use crate::tests::{h_bad, qwen_text};

const KIND_QWEN: &str = "qwen3";
use crate::model_format::pass::Pass;
use futures_util::StreamExt;

/// A provider that answers every request with one canned text and logs what it was
/// sent.
struct Canned {
    answer: String,
    asked: std::sync::Mutex<Vec<Vec<Value>>>,
}

impl Canned {
    fn new(answer: &str) -> Arc<Self> {
        Arc::new(Self {
            answer: answer.to_string(),
            asked: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<Vec<Value>> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl Provider for Canned {
    async fn chat(
        &self,
        messages: &[Value],
        _max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        if let Some(stream) = crate::tests::about(messages) {
            return Ok(stream);
        }
        self.asked.lock().unwrap().push(messages.to_vec());
        let ev: Vec<Result<ProviderEvent, ProviderError>> =
            vec![Ok(ProviderEvent::Token(self.answer.clone()))];
        Ok(Box::pin(futures_util::stream::iter(ev)))
    }
    fn model(&self) -> String {
        "qwen3-8b".to_string()
    }
}

// H11
/// A task pass (the fold summarizer) sends its messages rendered for the pass's type,
/// asks the provider once, and gives its answer back as text: a native call in it is
/// never parsed, only the reasoning is stripped.
#[tokio::test]
async fn task_pass_not_parsed() {
    let call = call_envelope("probe", json!({"type": "say", "text": "hi"}), None);
    let asked = format!("go\non it\n{call}");
    let held = native_send("probe", json!({"type": "say"}));
    let answer = format!("<think>I will write {call}</think>TITLE\n\n{held}");

    // what the helper sends with no type of its own (the internal form)
    let plain = Canned::new(&answer);
    let plain_text = {
        let pass = Pass::for_test(plain.clone());
        crate::model_format::pass::settled(&pass, None, |p| {
            crate::strategies::summarize_reply(p, &asked)
        })
        .await
    };
    let internal = plain.asked();
    assert_eq!(internal.len(), 1);

    let provider = Canned::new(&answer);
    let state = crate::state::BackendState::new();
    let pass = Pass::typed_for_test(
        provider.clone(),
        Arc::clone(&state),
        KIND_QWEN,
        Some("qwen3-8b"),
    );
    let before = state.render_cache.stats();
    let text = crate::model_format::pass::settled(&pass, None, |p| {
        crate::strategies::summarize_reply(p, &asked)
    })
    .await;

    let asked = provider.asked();
    assert_eq!(asked.len(), 1, "the provider is called once");
    assert_eq!(asked[0].len(), internal[0].len());
    for (sent, was) in asked[0].iter().zip(&internal[0]) {
        assert_eq!(sent["role"], was["role"]);
        let was = was["content"].as_str().expect("text content");
        // a user row stays byte for byte; any other goes through the type's renderer
        let want = if was_role_user(&sent["role"]) {
            was.to_string()
        } else {
            qwen_text(was)
        };
        assert_eq!(
            sent["content"],
            json!(want),
            "each message mapped for the type"
        );
    }
    // the answer is plain text: the call form in it reaches the caller as written
    assert_eq!(text, format!("TITLE\n\n{held}"));
    assert_eq!(text, plain_text, "the type does not change the answer");
    assert_eq!(
        state.render_cache.stats(),
        before,
        "a task pass does not use the cache"
    );
}

// ─── the attempts of a pass (#766, 1.5 step 4; spec 2.7) ─────────────────────

const DONE: &str = r#"finished"#;
/// A foreign call tag: the `default` reader fails the attempt at it (#499's fixture).
use crate::dialect::written::{begun, closer, foreign, loop_token, opener, NATIVE_ID};
/// The model id of a `qwen` chat (`res/model_types.json`).
const QWEN: &str = "qwen3-8b";
/// A model id of the `default` type.
const PLAIN: &str = "test-model";

/// The assistant rows the agent's store holds, whole.
/// The ACCEPTED answers' rows: a pass's kept failed attempts (`kind: attempt`) aside.
async fn assistant_rows(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    store_rows(kernel, agent)
        .await
        .into_iter()
        .filter(|r| r["role"] == json!("assistant") && r["kind"] != json!("attempt"))
        .collect()
}

/// The kept failed attempts and their re-asks (`kind: attempt`), as role and content.
async fn attempt_rows(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    store_rows(kernel, agent)
        .await
        .into_iter()
        .filter(|r| r["kind"] == json!("attempt"))
        .map(|r| json!({"role": r["role"], "content": r["content"]}))
        .collect()
}

/// The `model_switched` trace rows of the agent's store.
async fn switches(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    store_rows(kernel, agent)
        .await
        .into_iter()
        .filter(|r| r["kind"] == json!("trace") && r["event"] == json!("model_switched"))
        .collect()
}

/// Every row the agent's store holds.
async fn store_rows(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    let res = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::memory::store_call(agent, kernel, json!({"type": "read"})),
    )
    .await
    .expect("store read");
    res["rows"].as_array().cloned().unwrap_or_default()
}

/// The assistant rows' text the agent's store holds.
async fn answers(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<String> {
    assistant_rows(kernel, agent)
        .await
        .iter()
        .filter_map(|r| r["content"].as_str().map(str::to_string))
        .collect()
}

async fn send_go(kernel: &Arc<Kernel>, backend: &AgentId) -> Value {
    crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(
                backend.clone(),
                json!({"type": "send", "text": "go", "client_id": "probe"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result
}

fn chars(text: impl AsRef<str>) -> Vec<ScriptEvent> {
    text.as_ref()
        .chars()
        .map(|c| ScriptEvent::Token(c.to_string()))
        .collect()
}

fn reflect() -> String {
    call_envelope("kernel", json!({"type": "reflect", "tree": "none"}), None)
}

/// The same `reflect`, as a `qwen` model writes it.
fn native_reflect() -> String {
    native_send("kernel", json!({"type": "reflect", "tree": "none"}))
}

/// A `send` as a `qwen` model writes it: its own block.
fn native_send(target: &str, payload: Value) -> String {
    crate::dialect::written::send(NATIVE_ID, target, payload)
}

/// The report the `json` dialect gives for the whole answer `text`, if any.
fn default_report(text: impl AsRef<str>) -> Option<String> {
    crate::model_format::read::read(text.as_ref(), crate::model_format::of("json")).bad
}

/// The report the `qwen3` dialect gives for the whole answer `text`, if any.
fn qwen_report(text: impl AsRef<str>) -> Option<String> {
    crate::model_format::read::read(text.as_ref(), crate::model_format::of("qwen3")).bad
}

/// Set a chat's record `model`, so its passes run under that model's type.
async fn set_model(kernel: &Arc<Kernel>, agent: &AgentId, model: &str) {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "model": model}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "update_agent refused: {r}");
}

/// Set a chat's `transport_retries`.
async fn set_transport_retries(kernel: &Arc<Kernel>, agent: &AgentId, n: i64) {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "transport_retries": n}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "update_agent refused: {r}");
}

/// A chat whose record and provider name a `qwen` model.
async fn mk_qwen(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId) {
    let (kernel, backend) = mk_kernel(tmp, tag).await;
    set_model(&kernel, &backend, QWEN).await;
    (kernel, backend)
}

/// Script `agent` and name the model its endpoint says served each pass.
fn script_as(agent: &AgentId, model: &str, passes: Vec<Vec<ScriptEvent>>) -> Arc<MockScript> {
    let s = script(agent, passes, Duration::ZERO);
    *s.model.lock().unwrap() = model.to_string();
    s
}

/// A watcher on `agent`'s events: tokens, statuses and parts, in order.
async fn watch(kernel: &Arc<Kernel>, agent: &AgentId) -> fantastic_kernel::inbox::InboxReceiver {
    let w = AgentId::from(format!("w_{}", agent.as_str()).as_str());
    let rx = kernel.ensure_inbox(&w);
    assert!(fantastic_kernel::send::as_operator(kernel.watch(agent, w))
        .await
        .is_none());
    rx
}

/// Events on `rx` until one matches `end` (included), bounded by 5 s.
async fn events_until(
    rx: &mut fantastic_kernel::inbox::InboxReceiver,
    end: impl Fn(&Value) -> bool,
) -> Vec<Value> {
    let mut out = Vec::new();
    // woken by each event; the timeout is only the failure bound
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(v) = rx.recv().await {
            let stop = end(&v.payload);
            out.push(v.into_payload());
            if stop {
                return;
            }
        }
    })
    .await;
    out
}

fn is_status(v: &Value, phase: &str) -> bool {
    v["type"] == json!("status") && v["phase"] == json!(phase)
}

/// A status that ends a call.
fn ends_call(v: &Value) -> bool {
    v["type"] == json!("status")
        && ["done", "failed", "stalled"].contains(&v["phase"].as_str().unwrap_or_default())
}

/// A provider for driving `run_generation` directly: it serves scripted attempts in
/// order, logs every request, names the model of the attempt it served last, and counts
/// the streams it served that were dropped before their end.
struct Steps {
    attempts: std::sync::Mutex<std::collections::VecDeque<Step>>,
    asked: std::sync::Mutex<Vec<Vec<Value>>>,
    model: std::sync::Mutex<String>,
    /// What the endpoint reported of the last attempt: its stop reason.
    stop: std::sync::Mutex<Option<String>>,
    dropped: Arc<std::sync::atomic::AtomicUsize>,
    /// Told whenever a stream of it is dropped.
    drop_noted: Arc<tokio::sync::Notify>,
}

/// One scripted attempt.
struct Step {
    tokens: Vec<String>,
    /// The model the endpoint names for it.
    model: &'static str,
    /// After its tokens the stream stays open: only a drop ends it.
    pending: bool,
    /// After its tokens the link fails.
    transport: bool,
    /// The stop reason the endpoint reports for it (`max_tokens`: stopped at the bound).
    stop: Option<&'static str>,
}

impl Step {
    fn says(text: impl AsRef<str>, model: &'static str) -> Self {
        Self {
            tokens: vec![text.as_ref().to_string()],
            model,
            pending: false,
            transport: false,
            stop: None,
        }
    }

    /// An attempt the endpoint stopped at its output bound.
    fn cut(text: &str, model: &'static str) -> Self {
        Self {
            stop: Some("max_tokens"),
            ..Self::says(text, model)
        }
    }
}

/// Counts a drop.
struct DropFlag(
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<tokio::sync::Notify>,
);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.1.notify_one();
    }
}

impl Steps {
    fn new(steps: Vec<Step>) -> Arc<Self> {
        Arc::new(Self {
            attempts: std::sync::Mutex::new(steps.into_iter().collect()),
            asked: std::sync::Mutex::new(Vec::new()),
            model: std::sync::Mutex::new(String::new()),
            stop: std::sync::Mutex::new(None),
            dropped: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            drop_noted: Arc::new(tokio::sync::Notify::new()),
        })
    }

    fn asked(&self) -> Vec<Vec<Value>> {
        self.asked.lock().unwrap().clone()
    }

    fn dropped(&self) -> usize {
        self.dropped.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl Provider for Steps {
    async fn chat(
        &self,
        messages: &[Value],
        _max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        if let Some(stream) = crate::tests::about(messages) {
            return Ok(stream);
        }
        self.asked.lock().unwrap().push(messages.to_vec());
        let step = self
            .attempts
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Step::says(DONE, ""));
        if !step.model.is_empty() {
            *self.model.lock().unwrap() = step.model.to_string();
        }
        *self.stop.lock().unwrap() = step.stop.map(str::to_string);
        let mut evs: Vec<Result<ProviderEvent, ProviderError>> = step
            .tokens
            .into_iter()
            .map(|t| Ok(ProviderEvent::Token(t)))
            .collect();
        if step.transport {
            evs.push(Err(ProviderError::transport("link dropped")));
        }
        let head = futures_util::stream::iter(evs);
        if !step.pending {
            return Ok(Box::pin(head));
        }
        let flag = DropFlag(Arc::clone(&self.dropped), Arc::clone(&self.drop_noted));
        let tail = futures_util::stream::pending().map(move |e| {
            let _ = &flag;
            e
        });
        Ok(Box::pin(head.chain(tail)))
    }
    fn model(&self) -> String {
        self.model.lock().unwrap().clone()
    }
    fn report(&self) -> crate::provider::ProviderReport {
        crate::provider::ProviderReport {
            stop_reason: self.stop.lock().unwrap().clone(),
            ..Default::default()
        }
    }
    fn clear_stop_reason(&self) {
        *self.stop.lock().unwrap() = None;
    }
}

/// END THE PASS IN FLIGHT as a cancel does (#795: a pass is no future to drop): the
/// agent's `stop`, then until its request's settle has dropped the pass's view.
async fn stop_pass(kernel: &Arc<Kernel>, agent: &AgentId) {
    let _ = fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::verbs::stopped(agent, None, kernel),
    )
    .await;
    let st = crate::state::state_for(kernel, agent);
    until_noted(
        "the stopped pass to drop its view",
        &st.render_cache.released,
        || st.render_cache.stats().pins == 0,
    )
    .await;
    assert!(crate::tests::settle(kernel).await);
}

/// One generation of `agent` on `provider`, run as the agent, as `send` runs it.
async fn generate(
    kernel: &Arc<Kernel>,
    agent: &AgentId,
    provider: &Arc<Steps>,
) -> Result<Generation, GenFailure> {
    generate_for(kernel, agent, provider, "probe").await
}

/// [`generate`] over a message of `client`.
async fn generate_for(
    kernel: &Arc<Kernel>,
    agent: &AgentId,
    provider: &Arc<Steps>,
    client: &str,
) -> Result<Generation, GenFailure> {
    let p: Arc<dyn Provider> = Arc::clone(provider) as Arc<dyn Provider>;
    let state = crate::state::state_for(kernel, agent);
    fantastic_kernel::test_support::as_agent(
        agent.clone(),
        run_generation(&p, agent, &state, "go", kernel, client, CFG),
    )
    .await
}

/// The generation's answer text and whether it was cut; panics on anything else.
fn answered(g: Result<Generation, GenFailure>) -> (String, bool) {
    match g {
        Ok(Generation::Answered { text, cut, .. }) => (text, cut),
        Ok(Generation::Stopped { reason, .. }) => panic!("stopped: {reason}"),
        Err(_) => panic!("the generation failed"),
    }
}

// T1
/// A bad call, then a good one: one assistant row, from attempt 2; no stored row holds
/// attempt 1's text or its report; the router gets attempt 2's text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_leaves_no_trace() {
    let wrapped = native_reflect();
    let report = default_report(&wrapped).expect("the default reader fails it");
    for kind in ["default", KIND_QWEN] {
        let tmp = TempDir::new().unwrap();
        let (kernel, backend) = mk_kernel(&tmp, &format!("tr_t1_{kind}")).await;
        let (bad, good, done) = if kind == KIND_QWEN {
            set_model(&kernel, &backend, QWEN).await;
            (
                still_malformed(KIND_QWEN),
                native_reflect(),
                DONE.to_string(),
            )
        } else {
            (wrapped.clone(), reflect(), DONE.to_string())
        };
        let model = if kind == KIND_QWEN { QWEN } else { PLAIN };
        let s = script_as(&backend, model, vec![pass(&bad), pass(&good), pass(&done)]);
        send_go(&kernel, &backend).await;
        assert!(
            until_passes(&s, 3).await,
            "{kind}: the reply never came back"
        );
        assert!(
            crate::tests::settle(&kernel).await,
            "the agents never went quiet"
        );
        let rows = answers(&kernel, &backend).await;
        assert_eq!(rows[0], reflect(), "{kind}: {rows:?}");
        // the failed attempt and its report are kept as attempt rows (the cache holds them);
        // no other row carries them
        assert_eq!(attempt_rows(&kernel, &backend).await.len(), 2, "{kind}");
        for row in store_rows(&kernel, &backend)
            .await
            .into_iter()
            .filter(|r| r["kind"] != json!("attempt"))
        {
            let text = row["content"].as_str().unwrap_or_default();
            assert!(!text.contains(&opener(NATIVE_ID)), "{kind}: {row}");
            assert!(!text.contains(&report), "{kind}: {row}");
        }
        // the router got attempt 2's call: its reply is the next pass
        let next = s.request(2);
        assert!(next.contains("kernel reflect"), "{kind}: {next}");
    }
}

/// A malformed attempt of `kind` that the reader still refuses: for `default` a call
/// wrapped in a `qwen` block, for `qwen` a native call with a key beside `routing` and
/// `payload`.
fn still_malformed(kind: &str) -> String {
    if kind == KIND_QWEN {
        h_bad().to_string()
    } else {
        native_reflect()
    }
}

/// The report of `kind`'s reader for the whole answer `text`.
fn report_of(kind: &str, text: &str) -> String {
    if kind == KIND_QWEN {
        qwen_report(text)
    } else {
        default_report(text)
    }
    .expect("the reader fails it")
}

/// A `done` status whose reason is `cancelled`.
fn is_cancelled(v: &Value) -> bool {
    is_status(v, "done") && v["detail"]["reason"] == json!("cancelled")
}

/// A malformed attempt, then a good one (the first GPU run, #766): the events the e2e
/// harness reads are `retrying` with the error, then `streaming`, then `done` with
/// reason `ok`; no `failed`, no cancel. Exactly two requests, the second carrying the
/// re-ask pair; the stored answer is attempt 2's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_then_reask_completes() {
    for kind in ["default", KIND_QWEN] {
        let tmp = TempDir::new().unwrap();
        let (kernel, backend) = mk_kernel(&tmp, &format!("tr_reask_{kind}")).await;
        let bad = still_malformed(kind);
        // a text with no call is a right answer, for either type
        let good = DONE.to_string();
        if kind == KIND_QWEN {
            set_model(&kernel, &backend, QWEN).await;
        }
        let report = report_of(kind, &bad);
        let model = if kind == KIND_QWEN { QWEN } else { PLAIN };
        let s = script_as(&backend, model, vec![pass(&bad), pass(&good)]);
        let mut rx = watch(&kernel, &backend).await;
        send_go(&kernel, &backend).await;
        let evs = events_until(&mut rx, |v| is_status(v, "done")).await;
        let retry = evs
            .iter()
            .position(|v| is_status(v, "retrying"))
            .unwrap_or_else(|| panic!("{kind}: no retrying status: {evs:#?}"));
        let d = &evs[retry]["detail"];
        assert_eq!(d["attempt"], json!(1), "{kind}: {d}");
        assert_eq!(d["kind"], json!("call"), "{kind}: {d}");
        assert_eq!(
            d["error"],
            json!(report.lines().next().unwrap_or_default()),
            "{kind}: {d}"
        );
        let streaming = evs[retry..]
            .iter()
            .position(|v| is_status(v, "streaming"))
            .map(|i| retry + i)
            .unwrap_or_else(|| panic!("{kind}: no streaming after the retry: {evs:#?}"));
        let done = evs
            .iter()
            .position(|v| is_status(v, "done"))
            .unwrap_or_else(|| panic!("{kind}: the call never ended: {evs:#?}"));
        assert!(retry < streaming && streaming < done, "{kind}: {evs:#?}");
        assert_eq!(
            evs[done]["detail"]["reason"],
            json!("ok"),
            "{kind}: {:?}",
            evs[done]
        );
        assert!(
            !evs.iter()
                .any(|v| is_status(v, "failed") || is_cancelled(v)),
            "{kind}: {evs:#?}"
        );
        assert!(
            crate::tests::settle(&kernel).await,
            "the agents never went quiet"
        );
        assert_eq!(s.passes_served(), 2, "{kind}");
        let view = s.request_messages(0);
        let n = view.len();
        let a2 = s.request_messages(1);
        assert_eq!(a2[..n], view[..], "{kind}: attempt 2 starts with the view");
        assert_eq!(
            a2[n..],
            [
                json!({"role": "assistant", "content": bad}),
                json!({"role": "user", "content": report}),
            ][..],
            "{kind}"
        );
        assert_eq!(answers(&kernel, &backend).await, vec![good], "{kind}");
    }
}

/// Every attempt malformed: `CALL_RETRIES` `retrying` statuses, each with its error,
/// then the harness stop ends the call `failed` with reason `gave_up` and the stop's
/// reason as its error; no cancel. Exactly `1 + CALL_RETRIES` requests; the stored
/// answer is the `stop` call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_malformed_gives_up() {
    let n = 1 + crate::constants::CALL_RETRIES;
    for kind in ["default", KIND_QWEN] {
        let tmp = TempDir::new().unwrap();
        let (kernel, backend) = mk_kernel(&tmp, &format!("tr_giveup_{kind}")).await;
        let bad = still_malformed(kind);
        if kind == KIND_QWEN {
            set_model(&kernel, &backend, QWEN).await;
        }
        let wording = crate::model_format::texts::STOP_REASON;
        let reason = crate::model_format::fill(wording, &[("n", &n.to_string())]);
        let model = if kind == KIND_QWEN { QWEN } else { PLAIN };
        let s = script_as(&backend, model, (0..8).map(|_| pass(&bad)).collect());
        let mut rx = watch(&kernel, &backend).await;
        send_go(&kernel, &backend).await;
        let evs = events_until(&mut rx, |v| is_status(v, "failed")).await;
        let retries: Vec<&Value> = evs.iter().filter(|v| is_status(v, "retrying")).collect();
        assert_eq!(
            retries.len(),
            crate::constants::CALL_RETRIES,
            "{kind}: {evs:#?}"
        );
        for (i, r) in retries.iter().enumerate() {
            assert_eq!(r["detail"]["attempt"], json!(i + 1), "{kind}: {r}");
            assert_eq!(r["detail"]["kind"], json!("call"), "{kind}: {r}");
            assert!(
                r["detail"]["error"].as_str().is_some_and(|e| !e.is_empty()),
                "{kind}: {r}"
            );
        }
        let st = evs.last().expect("an event");
        assert!(is_status(st, "failed"), "{kind}: {evs:#?}");
        assert_eq!(st["detail"]["reason"], json!("gave_up"), "{kind}: {st}");
        assert_eq!(st["detail"]["error"], json!(reason), "{kind}: {st}");
        assert!(!evs.iter().any(is_cancelled), "{kind}: {evs:#?}");
        assert!(
            crate::tests::settle(&kernel).await,
            "the agents never went quiet"
        );
        assert_eq!(s.passes_served(), n, "{kind}");
        let mut args = Map::new();
        args.insert("reason".to_string(), json!(reason));
        assert_eq!(
            answers(&kernel, &backend).await,
            vec![crate::tests::call_text("stop", &args)],
            "{kind}"
        );
    }
}

// T2
/// The re-ask request is the typed view, then per failed attempt its raw text without
/// thinking as the assistant and its report, in the type's wording, as the user;
/// attempt 3 carries both pairs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reask_shape() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t2").await;
    let first = format!("<think>I will use my native tool.</think>{}", foreign());
    let second = native_reflect();
    let third = "<think>now right</think>Done.";
    let s = script_as(
        &backend,
        PLAIN,
        vec![pass(&first), pass(&second), pass(third)],
    );
    send_go(&kernel, &backend).await;
    assert!(until_passes(&s, 3).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    let view = s.request_messages(0);
    let n = view.len();
    let r1 = default_report(&first).expect("attempt 1 is bad");
    let r2 = default_report(&second).expect("attempt 2 is bad");
    let pair1 = [
        json!({"role": "assistant", "content": foreign()}),
        json!({"role": "user", "content": r1}),
    ];
    let pair2 = [
        json!({"role": "assistant", "content": second}),
        json!({"role": "user", "content": r2}),
    ];
    let a2 = s.request_messages(1);
    assert_eq!(a2[..n], view[..], "attempt 2 starts with the view");
    assert_eq!(a2[n..], pair1[..]);
    let a3 = s.request_messages(2);
    assert_eq!(a3[..n], view[..]);
    assert_eq!(a3[n..n + 2], pair1[..]);
    assert_eq!(a3[n + 2..], pair2[..]);
    let all = Value::Array(a3).to_string();
    assert!(!all.contains("native tool"), "{all}");
    assert!(!all.contains("<think>"), "{all}");
    // THE ATTEMPTS STAY: both re-ask pairs are kept as rows, byte for byte as they were sent
    let kept: Vec<Value> = pair1.iter().chain(pair2.iter()).cloned().collect();
    assert_eq!(attempt_rows(&kernel, &backend).await, kept);
    let rows = assistant_rows(&kernel, &backend).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0]["content"],
        json!("Done.")
    );
    assert_eq!(rows[0]["thinking"], json!("now right"));
}

// T13
/// Reasoning in a failed attempt is in no re-ask's assistant message; the stored row's
/// `thinking` is the accepted attempt's (#499's fixture: thinking, then a foreign tag).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_thinking() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t13").await;
    let mut first = chars(&format!(
        "<think>I will use my native tool.</think>{}",
        foreign()
    ));
    first.extend((0..2000).map(|_| ScriptEvent::Token(loop_token())));
    let s = script_as(
        &backend,
        PLAIN,
        vec![
            first,
            pass(format!("<think>the end</think>{DONE}")),
        ],
    );
    send_go(&kernel, &backend).await;
    assert!(until_passes(&s, 2).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    let reask = s.request_messages(1);
    let n = reask.len();
    assert_eq!(reask[n - 2]["role"], json!("assistant"));
    let raw = reask[n - 2]["content"].as_str().unwrap_or_default();
    assert!(raw.contains("Sending."), "{raw}");
    assert!(!raw.contains("native tool"), "{raw}");
    assert!(!raw.contains("<think>"), "{raw}");
    let rows = assistant_rows(&kernel, &backend).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["content"], json!(DONE));
    assert_eq!(rows[0]["thinking"], json!("the end"));
}

// T3
/// Attempt 1 writes a good call then a bad one: the good call runs (once), the bad one is
/// told back alone, and the next answer writes only the fixed one (#1252).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_attempt_dispatches_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "tr_t3").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let fb = script(&b, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    let call_b = call_envelope(b.as_str(), json!({"type": "send", "text": "hi"}), None);
    let s = script_as(
        &a,
        PLAIN,
        vec![
            pass(format!(
                "{call_b}\n{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"kernel\"}},\"type\":\"ps\",\"extra\":1}}}}"
            )),
            pass(reflect()),
            pass(DONE),
        ],
    );
    send_go(&kernel, &a).await;
    assert!(until_passes(&s, 3).await, "the replies never came back");
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(
        fb.passes_served(),
        1,
        "the peer ran once: attempt 1's good call"
    );
    let replies = crate::tests::reply_rows(&kernel, &a).await;
    assert_eq!(
        replies
            .iter()
            .filter(|r| r.contains("kernel reflect"))
            .count(),
        1,
        "{replies:#?}"
    );
}

// T4, T9 (status half in tests_stopped.rs)
/// Every attempt bad: the provider is called exactly `1 + CALL_RETRIES` times and never
/// again in that send; the pass ends `Stopped`, its reply the stored `stop` call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_after_n() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t4").await;
    let s = script_as(&backend, PLAIN, (0..8).map(|_| pass(foreign())).collect());
    let reply = send_go(&kernel, &backend).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    let n = 1 + crate::constants::CALL_RETRIES;
    assert_eq!(s.passes_served(), n);
    assert!(reply["re"].as_i64().is_some(), "{reply}");
    let response = crate::tests::last_answer(&kernel, &backend).await;
    assert!(response.starts_with("{\"name\":\"stop\""), "{reply}");
    let reason = crate::model_format::fill(
        crate::model_format::texts::STOP_REASON,
        &[("n", &n.to_string())],
    );
    assert!(response.contains(&reason), "{reply}");

    // the same through `run_generation`: `Generation::Stopped`
    let tmp2 = TempDir::new().unwrap();
    let (kernel2, backend2) = mk_kernel(&tmp2, "tr_t4b").await;
    let steps = Steps::new((0..8).map(|_| Step::says(foreign(), PLAIN)).collect());
    match generate(&kernel2, &backend2, &steps).await {
        Ok(Generation::Stopped { reason: r, .. }) => assert_eq!(r, reason),
        _ => panic!("not stopped"),
    }
    assert_eq!(steps.asked().len(), n);
}

// T5
/// A failed attempt: status `retrying {attempt, of, error, kind: "call"}` first, then its
/// open parts abort with the reason `malformed`. A transport rerun's status has no `kind`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_marks_then_aborts() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t5").await;
    let _s = script_as(&backend, PLAIN, vec![chars(foreign()), pass(DONE)]);
    let mut rx = watch(&kernel, &backend).await;
    send_go(&kernel, &backend).await;
    let evs = events_until(&mut rx, ends_call).await;
    let retry = evs
        .iter()
        .position(|v| is_status(v, "retrying"))
        .expect("a retrying status");
    let abort = evs
        .iter()
        .position(|v| v["type"] == json!("part_abort") && v["reason"] == json!("malformed"))
        .expect("the open text part aborts");
    assert!(retry < abort, "{evs:#?}");
    let detail = &evs[retry]["detail"];
    let report = default_report(&foreign()).expect("bad");
    assert_eq!(detail["attempt"], json!(1));
    assert_eq!(detail["of"], json!(crate::constants::CALL_RETRIES));
    assert_eq!(detail["kind"], json!("call"));
    assert_eq!(
        detail["error"],
        json!(report.lines().next().unwrap_or_default())
    );

    // a transport rerun keeps today's three keys, no `kind`
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t5b").await;
    set_transport_retries(&kernel, &backend, 1).await;
    let _s = script_as(
        &backend,
        PLAIN,
        vec![
            vec![ScriptEvent::TransportFail("connect failed".into())],
            pass(DONE),
        ],
    );
    let mut rx = watch(&kernel, &backend).await;
    send_go(&kernel, &backend).await;
    let evs = events_until(&mut rx, ends_call).await;
    let retry = evs
        .iter()
        .find(|v| is_status(v, "retrying"))
        .expect("a retrying status");
    assert!(retry["detail"].get("kind").is_none(), "{retry}");
    assert_eq!(retry["detail"]["of"], json!(1));
}

// T6
/// A transport error mid-attempt and mid-re-ask: today's path, the pass is rerun whole
/// from attempt 1; no stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transport_error_unchanged() {
    // mid-attempt
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t6a").await;
    set_transport_retries(&kernel, &backend, 1).await;
    let s = script_as(
        &backend,
        PLAIN,
        vec![
            vec![
                ScriptEvent::Token("partial".into()),
                ScriptEvent::TransportFail("connect failed".into()),
            ],
            pass(DONE),
        ],
    );
    let reply = send_go(&kernel, &backend).await;
    assert_eq!(s.passes_served(), 2);
    assert!(s.request(1).contains("[retry 1/1]"), "{}", s.request(1));
    assert_eq!(
        crate::tests::last_answer(&kernel, &backend).await,
        DONE,
        "{reply}"
    );

    // mid-re-ask: the rerun starts at attempt 1, with no re-ask pair of the earlier run
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t6b").await;
    set_transport_retries(&kernel, &backend, 1).await;
    let s = script_as(
        &backend,
        PLAIN,
        vec![
            pass(foreign()),
            vec![ScriptEvent::TransportFail("connect failed".into())],
            pass(DONE),
        ],
    );
    let reply = send_go(&kernel, &backend).await;
    assert_eq!(s.passes_served(), 3);
    let rerun = s.request(2);
    assert!(rerun.contains("[retry 1/1]"), "{rerun}");
    assert!(
        !rerun.contains(crate::grammar::Grammar::shipped().call_open()),
        "{rerun}"
    );
    let report = default_report(&foreign()).expect("bad");
    assert!(
        !s.request_messages(2)
            .iter()
            .any(|m| m["content"] == json!(report)),
        "{rerun}"
    );
    assert_eq!(
        crate::tests::last_answer(&kernel, &backend).await,
        DONE,
        "{reply}"
    );
}

// T7
/// A re-ask answered with prose only is the pass's answer (#1359): it ends the work, and no
/// third request is sent. One answered with nothing or with reasoning only fails the pass
/// (`empty_retries: 0`). Either way the first attempt and its report stay as `attempt` rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_callless_answer_to_a_reask_ends_the_pass() {
    for (i, (answer, text)) in [
        ("", None),
        ("<think>only a thought</think>", None),
        ("just prose", Some("just prose")),
    ]
    .into_iter()
    .enumerate()
    {
        let tmp = TempDir::new().unwrap();
        let (kernel, backend) = mk_kernel(&tmp, &format!("tr_t7_{i}")).await;
        crate::tests::never_ask_again(&kernel, &backend).await;
        let s = script_as(
            &backend,
            PLAIN,
            vec![pass(foreign()), pass(answer), pass(DONE)],
        );
        send_go(&kernel, &backend).await;
        assert!(until_passes(&s, 2).await, "{answer:?}: no second attempt");
        assert!(
            crate::tests::settle(&kernel).await,
            "the agents never went quiet"
        );
        assert_eq!(s.passes_served(), 2, "{answer:?}: asked a third time");
        let report = default_report(foreign()).expect("bad");
        let attempts = attempt_rows(&kernel, &backend).await;
        assert_eq!(attempts.len(), 2, "{answer:?}: {attempts:#?}");
        assert_eq!(attempts[1]["content"], json!(report), "{answer:?}");
        let said = answers(&kernel, &backend).await;
        let rows = store_rows(&kernel, &backend).await;
        let empty = crate::model_format::texts::EMPTY_ANSWER.trim_end_matches('.');
        let failed = rows.iter().any(|r| {
            r["kind"] == json!("error") && r["content"].as_str().unwrap_or("").contains(empty)
        });
        match text {
            Some(t) => {
                assert_eq!(said, vec![t.to_string()], "{answer:?}");
                assert!(!failed, "{answer:?}: {rows:#?}");
            }
            None => {
                assert!(said.is_empty(), "{answer:?}: {said:?}");
                assert!(failed, "{answer:?}: {rows:#?}");
            }
        }
    }
}

// T8, K41 (cancel)
/// The chat's `stop` or a cancel during a re-ask: the generation is dropped, no
/// answer row comes from it (the wrong answer and its note stay as `attempt` rows), no pin is
/// left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_reask() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_t8").await;
    let s = script_as(
        &backend,
        QWEN,
        vec![
            pass(h_bad()),
            vec![ScriptEvent::Stall {
                idle: Duration::from_secs(30),
                endpoint: "slow".into(),
            }],
        ],
    );
    let k = Arc::clone(&kernel);
    let b = backend.clone();
    let send = tokio::spawn(async move { send_go(&k, &b).await });
    assert!(until_passes(&s, 2).await, "the re-ask never started");
    let table = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel"), json!({"type": "ps"}))],
    )
    .await
    .remove(0)
    .result;
    let task_id = table["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .filter(|t| t["agent"] == json!(backend.as_str()) && t["verb"] == json!("complete"))
        .filter_map(|t| t["id"].as_i64())
        .max()
        .expect("the pass's request in `ps`");
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel"),
            json!({"type": "cancel", "task_id": task_id}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["cancelled"], json!(true), "{r}");
    let reply = send.await.expect("send join");
    assert_eq!(reply["accepted"], json!(true), "{reply}");
    let report = qwen_report(h_bad()).expect("bad for qwen");
    for row in store_rows(&kernel, &backend).await {
        let text = row["content"].as_str().unwrap_or_default();
        let sent = text.contains(&h_bad()) || text.contains(&report);
        assert_eq!(sent, row["kind"] == json!("attempt"), "{row}");
    }
    assert!(
        !store_rows(&kernel, &backend)
            .await
            .iter()
            .any(|r| r["kind"] == json!("trace")),
        "a cancelled pass writes no trace row"
    );
    let stats = crate::state::state_for(&kernel, &backend)
        .render_cache
        .stats();
    assert_eq!(stats.pins, 0);
    assert_eq!(s.passes_served(), 2, "no request after the cancel");
}

// T12
/// All attempts run inside one send ceiling: a slow second attempt ends the send with
/// today's timeout reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retries_share_the_ceiling() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t12").await;
    set_root_timeout(&kernel, json!(0.4));
    let s = script_as(
        &backend,
        PLAIN,
        vec![
            pass(foreign()),
            vec![ScriptEvent::Stall {
                idle: Duration::from_secs(5),
                endpoint: "slow".into(),
            }],
        ],
    );
    let started = std::time::Instant::now();
    let reply = send_go(&kernel, &backend).await;
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(s.passes_served(), 2);
    assert_eq!(reply["accepted"], json!(true), "{reply}");
    let errors = crate::tests::error_rows(&kernel, &backend).await;
    assert!(
        errors
            .iter()
            .any(|e| e.contains("send: timeout after 0.4s")),
        "one ceiling for the pass, its attempts within it: {errors:?}"
    );
}

// T14
/// A native call whose body arrives slowly: the answer is read once, when it is whole, and
/// the stored answer holds the internal call once, none of the dialect's own text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_call_emits_once() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_t14").await;
    let internal = call_envelope(
        "kernel",
        json!({"type": "reflect", "bytes": "a long body\nline two"}),
        None,
    );
    let sent = native_send(
        "kernel",
        json!({"type": "reflect", "bytes": "a long body\nline two"}),
    );
    let steps = Steps::new(vec![Step::says(&sent, QWEN)]);
    let (text, _) = answered(generate(&kernel, &backend, &steps).await);
    assert_eq!(
        crate::tool_parse::calls_of(Grammar::shipped(), &text).len(),
        1,
        "{text}"
    );
    assert!(text.contains(&internal), "{text}");
    assert!(!text.contains(&opener(NATIVE_ID)), "{text}");
}

// T15, S7, S18
/// A call cut by the token limit is no malformed call: the provider is called once, the
/// stored row is the cut marker naming every call of the pass as not sent, nothing is
/// dispatched (default and qwen; qwen with a complete call before the cut one).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_call_is_cut() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_s7").await;
    let open = r#"{"name":"send","arguments":{"routing":{"target_id":"kernel"},"type":"#;
    let steps = Steps::new(vec![Step::cut(open, PLAIN)]);
    let (_, cut) = answered(generate(&kernel, &backend, &steps).await);
    assert!(cut);
    assert_eq!(steps.asked().len(), 1, "no retry for a cut");
    let rows = answers(&kernel, &backend).await;
    assert!(
        rows[0].starts_with("[model stopped generating]"),
        "{rows:?}"
    );
    assert!(
        rows[0].contains("[a send call to kernel was not sent]"),
        "{rows:?}"
    );
    assert!(!rows[0].contains("<call"), "{rows:?}");
}

/// A call the model left open BELOW the token limit is malformed (#1306): it is told so and
/// asked again, and the second answer is the pass's; a whole call beside the open one does
/// not run from the first answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_left_open_below_the_limit_is_asked_again() {
    let whole = r#"{"name":"send","arguments":{"routing":{"target_id":"notes"},"type":"read"}}"#;
    let open = r#"{"name":"send","arguments":{"routing":{"target_id":"kernel"},"type":"#;
    for (i, first) in [open.to_string(), format!("{whole}\n{open}")]
        .iter()
        .enumerate()
    {
        for stop in [None, Some("stop"), Some("end_turn")] {
            let tmp = TempDir::new().unwrap();
            let (kernel, backend) = mk_kernel(&tmp, "tr_1306").await;
            let steps = Steps::new(vec![
                Step {
                    stop,
                    ..Step::says(first, PLAIN)
                },
                Step::says(DONE, PLAIN),
            ]);
            let (text, cut) = answered(generate(&kernel, &backend, &steps).await);
            assert!(!cut, "{i} {stop:?}: no cut below the limit");
            assert_eq!(steps.asked().len(), 2, "{i} {stop:?}: asked again");
            assert_eq!(text, DONE, "{i} {stop:?}");
            let told = attempt_rows(&kernel, &backend).await;
            let said = told.last().expect("the re-ask is kept")["content"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(said.contains("a call is cut off"), "{i} {stop:?}: {said}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn qwen_cut_no_retry() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_t15").await;
    let whole = native_send("kernel", json!({"type": "reflect"}));
    let cut_at = whole.find("\"type\"").expect("its verb");
    let steps = Steps::new(vec![Step::cut(&whole[..cut_at], QWEN)]);
    let (_, cut) = answered(generate(&kernel, &backend, &steps).await);
    assert!(cut);
    assert_eq!(steps.asked().len(), 1, "no retry for a cut");
    let rows = answers(&kernel, &backend).await;
    assert!(
        rows[0].starts_with("[model stopped generating]"),
        "{rows:?}"
    );
    assert!(
        rows[0].contains("[a send call to kernel was not sent]"),
        "{rows:?}"
    );
}

/// A native answer cut at the bound after a whole call (owner, 2026-12-03): the whole call
/// is kept and dispatched, the cut one is listed as not sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cut_lists_every_call() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_s18").await;
    let first = native_send("notes", json!({"type": "read"}));
    let second = native_send("kernel", json!({"type": "reflect"}));
    let cut_at = second.find("\"type\"").expect("its verb");
    let text = format!("{first}\n{}", &second[..cut_at]);
    let steps = Steps::new(vec![Step::cut(&text, QWEN)]);
    let (_, cut) = answered(generate(&kernel, &backend, &steps).await);
    assert!(cut, "the pass is cut");
    assert_eq!(steps.asked().len(), 1);
    let rows = answers(&kernel, &backend).await;
    // the whole call is kept as a call (it is dispatched), only the cut one is not sent
    assert!(
        rows[0].starts_with("[model stopped generating]"),
        "{rows:?}"
    );
    assert!(
        rows[0].contains("{\"name\":\"send\"") && rows[0].contains("\"target_id\":\"notes\""),
        "{rows:?}"
    );
    assert!(
        !rows[0].contains("[a send call to notes was not sent]"),
        "{rows:?}"
    );
    assert!(
        rows[0].contains("[a send call to kernel was not sent]"),
        "{rows:?}"
    );
}

// T16
/// No cut streak is left: nine passes in a row that each needed a retry and then
/// answered go on; no give-up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_cut_streak() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "tr_t16").await;
    let mut passes = Vec::new();
    for _ in 0..9 {
        passes.push(pass(foreign()));
        passes.push(pass(reflect()));
    }
    passes.push(pass(DONE));
    let total = passes.len();
    let s = script_as(&a, PLAIN, passes);
    let mut rx = rebind_backend_inbox(&kernel, &a);
    send_go(&kernel, &a).await;
    assert!(until_passes(&s, total).await, "the chain stalled");
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    assert_eq!(s.passes_served(), total);
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        assert!(
            !(is_status(&p, "failed") && p["detail"]["reason"] == json!("gave_up")),
            "{p}"
        );
    }
}

// T19
/// `default` streams live, so a `Bad` known only at the stream's end follows tokens the
/// caller already has: they are not taken back. The order is attempt 1's tokens, the
/// `retrying` marker, the parts' aborts, attempt 2's tokens. The stored answer holds
/// nothing of the discarded attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streamed_then_bad_is_marked() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "tr_t19").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let fb = script(&b, vec![pass(DONE)], Duration::ZERO);
    // a terminated envelope that does not parse: known only at the stream's end
    let bad = "Working.\n{\"name\":\"send\",\"arguments\":{\"routing\":{\"reply_to\":\"self\"},\"type\":\"reflect\"}}\nmore";
    assert!(default_report(bad).is_some());
    let _s = script_as(&a, PLAIN, vec![chars(bad), chars(DONE)]);
    let mut rx = watch(&kernel, &a).await;
    let _ = crate::tests::settled(
        &kernel,
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                a.clone(),
                json!({"type": "send", "text": "go", "client_id": "tab1"}),
            )],
        ),
    )
    .await;
    let evs = events_until(&mut rx, ends_call).await;
    let retry = evs
        .iter()
        .position(|v| is_status(v, "retrying"))
        .expect("a retrying status");
    assert_eq!(evs[retry]["detail"]["kind"], json!("call"));
    assert_eq!(evs[retry]["detail"]["attempt"], json!(1));
    let before: String = evs[..retry]
        .iter()
        .filter(|v| v["type"] == json!("token"))
        .filter_map(|v| v["text"].as_str())
        .collect();
    assert_eq!(before, bad, "attempt 1's tokens, none taken back");
    let abort = evs
        .iter()
        .position(|v| v["type"] == json!("part_abort") && v["reason"] == json!("malformed"))
        .expect("an abort");
    assert!(retry < abort, "{evs:#?}");
    let first_after = retry
        + evs[retry..]
            .iter()
            .position(|v| v["type"] == json!("token"))
            .expect("attempt 2's tokens");
    assert!(abort < first_after, "{evs:#?}");
    let after: String = evs[retry..]
        .iter()
        .filter(|v| v["type"] == json!("token"))
        .filter_map(|v| v["text"].as_str())
        .collect();
    assert_eq!(after, DONE);
    // the stored answer is the accepted attempt's, nothing of attempt 1
    let answer = crate::tests::last_answer(&kernel, &a).await;
    assert_eq!(answer, DONE, "{answer}");
    let _ = (&fb, &b);
}

// T20
/// A transport error after one failed attempt: the rerun starts at attempt 1, with no
/// pin held and no re-ask pair of the earlier run in its request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rerun_restarts_attempts() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_t20").await;
    set_transport_retries(&kernel, &backend, 1).await;
    // a stored history, so the qwen cache holds entries
    let s = script_as(&backend, QWEN, vec![pass(DONE)]);
    send_go(&kernel, &backend).await;
    assert!(until_passes(&s, 1).await);
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    let s = script_as(
        &backend,
        QWEN,
        vec![
            pass(h_bad()),
            vec![ScriptEvent::TransportFail("connect failed".into())],
            pass(h_bad()),
        ],
    );
    send_go(&kernel, &backend).await;
    assert!(until_passes(&s, 3).await);
    let report = qwen_report(h_bad()).expect("bad for qwen");
    let rerun = s.request_messages(2);
    assert!(
        !rerun.iter().any(|m| m["content"] == json!(report)),
        "{rerun:?}"
    );
    assert!(
        !rerun.iter().any(|m| m["content"] == json!(h_bad())),
        "{rerun:?}"
    );
    assert_eq!(
        crate::state::state_for(&kernel, &backend)
            .render_cache
            .stats()
            .pins,
        0
    );
}

// T21
/// Every attempt bad and every run failing on the link once more: at most
/// `(1 + transport_retries) x 2 x (1 + CALL_RETRIES)` requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_count_is_bounded() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_t21").await;
    let retries = 1usize;
    set_transport_retries(&kernel, &backend, retries as i64).await;
    // the endpoint names a default model: a failed qwen attempt restarts the
    // sequence under `default`, where the foreign tag fails again
    let mut passes = Vec::new();
    for run in 0..=retries {
        passes.push(pass(h_bad()));
        passes.push(pass(foreign()));
        passes.push(pass(foreign()));
        if run < retries {
            passes.push(vec![
                ScriptEvent::Token(foreign().into()),
                ScriptEvent::TransportFail("connect failed".into()),
            ]);
        } else {
            passes.push(pass(foreign()));
        }
    }
    passes.extend((0..20).map(|_| pass(foreign())));
    let s = script_as(&backend, PLAIN, passes);
    send_go(&kernel, &backend).await;
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    let bound = (1 + retries) * 2 * (1 + crate::constants::CALL_RETRIES);
    assert!(
        s.passes_served() <= bound,
        "{} > {bound}",
        s.passes_served()
    );
    assert_eq!(
        s.passes_served(),
        (1 + retries) * (2 + crate::constants::CALL_RETRIES)
    );
}

// T22
/// The chat's `stop` or a cancel while an attempt streams drops the provider's stream
/// with the generation: the `complete` call ends with it (`RemoteProvider` drops the call
/// future and unwatches with its stream).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drop_cancels_complete() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t22").await;
    let steps = Steps::new(vec![
        Step::says(foreign(), PLAIN),
        Step {
            tokens: vec!["still ".into()],
            model: PLAIN,
            pending: true,
            transport: false,
            stop: None,
        },
    ]);
    let run = generate(&kernel, &backend, &steps);
    // absence window: no event can show nothing happened
    let r = tokio::time::timeout(Duration::from_millis(500), run).await;
    assert!(r.is_err(), "the attempt never ends on its own");
    stop_pass(&kernel, &backend).await;
    assert_eq!(steps.asked().len(), 2, "the re-ask was streaming");
    // the stream is dropped by the task that held it: wait for the drop, not a clock
    until_noted("the stream to be dropped", &steps.drop_noted, || {
        steps.dropped() >= 1
    })
    .await;
    assert_eq!(steps.dropped(), 1, "its stream went with the generation");
    assert_eq!(
        crate::state::state_for(&kernel, &backend)
            .render_cache
            .stats()
            .pins,
        0
    );
}

// T23
/// A failed attempt is read whole, once its answer is finished (#854): the live stream
/// shows its text, the re-ask pair holds the attempt as written, then the report.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_attempt_read_unseen() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_t23").await;
    let mut first = pass(begun("I will send."));
    first.extend((0..500).map(|_| ScriptEvent::Token(loop_token())));
    let s = script_as(&backend, PLAIN, vec![first, pass(DONE)]);
    let mut rx = watch(&kernel, &backend).await;
    send_go(&kernel, &backend).await;
    let evs = events_until(&mut rx, ends_call).await;
    assert_eq!(s.passes_served(), 2);
    assert!(!evs.is_empty());
    let reask = s.request_messages(1);
    let n = reask.len();
    assert_eq!(reask[n - 2]["role"], json!("assistant"));
    assert!(
        reask[n - 2]["content"]
            .as_str()
            .is_some_and(|c| c.starts_with(&begun("I will send."))),
        "the attempt as written: {:?}",
        reask[n - 2]
    );
    assert!(
        reask[n - 1]["content"]
            .as_str()
            .is_some_and(|c| c.starts_with('[')),
        "the report: {:?}",
        reask[n - 1]
    );
}

// M16
/// A failed attempt whose reply names a model of another type: no re-ask pair from it;
/// the sequence restarts once under the new type, and the restarted request holds no
/// call form of the old type (both directions). A second such reply does not restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reply_type_restarts_once() {
    let tmp = TempDir::new().unwrap();
    // qwen -> default
    let (kernel, backend) = mk_qwen(&tmp, "tr_m16a").await;
    let steps = Steps::new(vec![Step::says(h_bad(), PLAIN), Step::says(DONE, PLAIN)]);
    let (text, _) = answered(generate(&kernel, &backend, &steps).await);
    assert_eq!(text, DONE);
    let asked = steps.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].len(), asked[0].len(), "no re-ask pair");
    let restarted = Value::Array(asked[1].clone()).to_string();
    assert!(!restarted.contains(&opener(NATIVE_ID)), "{restarted}");
    assert!(!restarted.contains(&closer(NATIVE_ID)), "{restarted}");
    let sw = switches(&kernel, &backend).await;
    assert_eq!(sw.len(), 1, "{sw:?}");
    assert_eq!(
        (&sw[0]["from"], &sw[0]["to"]),
        (&json!(KIND_QWEN), &json!("json"))
    );

    // default -> qwen
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_m16b").await;
    let steps = Steps::new(vec![
        Step::says(foreign(), QWEN),
        Step::says(native_reflect(), QWEN),
    ]);
    let (text, _) = answered(generate(&kernel, &backend, &steps).await);
    // the qwen reader writes the call as `render_call` does (1.4)
    assert_eq!(text, reflect());
    let asked = steps.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].len(), asked[0].len(), "no re-ask pair");
    let sw = switches(&kernel, &backend).await;
    assert_eq!(sw.len(), 1, "{sw:?}");
    assert_eq!(
        (&sw[0]["from"], &sw[0]["to"]),
        (&json!("json"), &json!(KIND_QWEN))
    );

    // a second such reply in the same pass does not restart again
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_m16c").await;
    let steps = Steps::new(vec![
        Step::says(h_bad(), PLAIN),
        Step::says(foreign(), QWEN),
        Step::says(DONE, QWEN),
    ]);
    let (text, _) = answered(generate(&kernel, &backend, &steps).await);
    assert_eq!(text, DONE);
    let asked = steps.asked();
    assert_eq!(asked.len(), 3);
    assert_eq!(
        asked[2].len(),
        asked[1].len() + 2,
        "a re-ask, not a restart"
    );
    assert_eq!(asked[2][..asked[1].len()], asked[1][..]);
    assert_eq!(
        switches(&kernel, &backend).await.len(),
        1,
        "one restart traced"
    );
}

// K36
/// A failed attempt and its re-ask do not touch the cache: its entries equal those of a
/// pass with no retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_leaves_cache() {
    let mut stats = Vec::new();
    for (tag, retry) in [("tr_k36a", false), ("tr_k36b", true)] {
        let tmp = TempDir::new().unwrap();
        let (kernel, backend) = mk_qwen(&tmp, tag).await;
        let first = Steps::new(vec![Step::says(DONE, QWEN)]);
        answered(generate(&kernel, &backend, &first).await);
        let mut second = Vec::new();
        if retry {
            second.push(Step::says(DONE, QWEN));
        }
        second.push(Step::says(DONE, QWEN));
        let second = Steps::new(second);
        answered(generate(&kernel, &backend, &second).await);
        let st = crate::state::state_for(&kernel, &backend)
            .render_cache
            .stats();
        assert_eq!(st.pins, 0, "{tag}");
        stats.push((st.entries, st.bytes, st.counted));
    }
    assert_eq!(stats[0], stats[1]);
}

// K37
/// A cancelled pass: the entries it inserted stay and equal a fresh render of their
/// rows; the kept chain is the last finished pass's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_keeps_pure_entries() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_k37").await;
    let first = Steps::new(vec![Step::says(DONE, QWEN)]);
    answered(generate(&kernel, &backend, &first).await);
    let state = crate::state::state_for(&kernel, &backend);
    let cache = &state.render_cache;
    let chain = cache.chain(KIND_QWEN);
    let hanging = Steps::new(vec![Step {
        tokens: vec!["thinking it over".into()],
        model: QWEN,
        pending: true,
        transport: false,
        stop: None,
    }]);
    let r = tokio::time::timeout(
        Duration::from_millis(400),
        generate(&kernel, &backend, &hanging),
    )
    .await;
    assert!(r.is_err(), "the pass was cancelled");
    stop_pass(&kernel, &backend).await;
    assert_eq!(
        cache.chain(KIND_QWEN),
        chain,
        "the kept chain is the finished pass's"
    );
    let st = cache.stats();
    assert_eq!(st.pins, 0);
    let rows = store_rows(&kernel, &backend).await;
    for (kind, id) in &st.keys {
        let row = rows
            .iter()
            .find(|r| r["id"].as_i64() == Some(*id))
            .expect("an entry names a stored row");
        let fresh = qwen_text(row["content"].as_str().unwrap_or(""));
        assert_eq!(cache.rendered(kind, *id), Some(fresh), "row {id}");
    }
}

// K41
/// A pass cancelled, failed on the link, or ended by the harness stop while it holds
/// pins: none is left once its guard dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pins_released_on_drop() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_qwen(&tmp, "tr_k41").await;
    let first = Steps::new(vec![Step::says(DONE, QWEN)]);
    answered(generate(&kernel, &backend, &first).await);
    let pins = || {
        crate::state::state_for(&kernel, &backend)
            .render_cache
            .stats()
            .pins
    };

    // cancelled
    let hanging = Steps::new(vec![Step {
        tokens: vec![],
        model: QWEN,
        pending: true,
        transport: false,
        stop: None,
    }]);
    let r = tokio::time::timeout(
        Duration::from_millis(300),
        generate(&kernel, &backend, &hanging),
    )
    .await;
    assert!(r.is_err());
    stop_pass(&kernel, &backend).await;
    assert_eq!(pins(), 0, "cancelled");

    // failed on the link
    let link = Steps::new(vec![Step {
        tokens: vec!["par".into()],
        model: QWEN,
        pending: false,
        transport: true,
        stop: None,
    }]);
    assert!(matches!(
        generate(&kernel, &backend, &link).await,
        Err(GenFailure::Provider(_))
    ));
    assert_eq!(pins(), 0, "link failure");

    // the harness stop
    let bad = Steps::new((0..4).map(|_| Step::says(h_bad(), QWEN)).collect());
    assert!(matches!(
        generate(&kernel, &backend, &bad).await,
        Ok(Generation::Stopped { .. })
    ));
    assert_eq!(pins(), 0, "harness stop");
}

// ─── the cases of the old stream checker (#499), same fixtures ──────────────

/// `text`, a call begun in another form, then thousands of looping tokens: the attempt fails at
/// the tag, the rest is read unseen, nothing of it is stored, the report reaches the
/// re-ask, and the pass ends in a blink.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_looping_foreign_tag_is_reasked() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "rt_cut_loop").await;
    let mut first = pass(begun("I will send."));
    first.extend((0..5000).map(|_| ScriptEvent::Token(loop_token())));
    let s = script(
        &backend,
        vec![first, pass(r#"finished"#)],
        Duration::ZERO,
    );
    let started = std::time::Instant::now();
    send_go(&kernel, &backend).await;
    assert!(
        until_passes(&s, 2).await,
        "the re-ask never reached the model"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    let rows = answers(&kernel, &backend).await;
    assert_eq!(rows, vec![DONE.to_string()], "{rows:?}");
    let seen = s.request(1);
    let written = serde_json::to_string(&begun("I will send.")).unwrap();
    assert!(seen.contains(written.trim_matches('"')), "{seen}");
}

/// A correct call is never failed, even delivered a char at a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_correct_call_stream_is_not_cut() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "rt_cut_ok").await;
    let text = "Done soon.";
    let s = script(&backend, vec![chars(text)], Duration::ZERO);
    send_go(&kernel, &backend).await;
    assert!(until_passes(&s, 1).await);
    let rows = answers(&kernel, &backend).await;
    assert_eq!(rows[0], text, "{rows:?}");
    assert_eq!(s.passes_served(), 1);
}

/// A quoted complete call inside an argument is text, not foreign (#543).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quoted_call_in_an_argument_is_not_cut() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "rt_cut_quoted").await;
    let text = "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"probe\"},\"type\":\"say\",\"text\":{\"call\":\"\"}}}";
    let s = script(
        &backend,
        vec![chars(text), pass(r#"finished"#)],
        Duration::ZERO,
    );
    send_go(&kernel, &backend).await;
    assert!(until_passes(&s, 1).await);
    let rows = answers(&kernel, &backend).await;
    assert_eq!(rows[0], text, "{rows:?}");
}

/// A foreign tag inside thinking is not failed (thinking is excluded); prose that only
/// mentions the word invoke is not failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thinking_and_prose_are_not_cut() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "rt_cut_think").await;
    let text = &format!(
        "<think>maybe {} is it</think>I should invoke the done call.\n{DONE}",
        crate::dialect::written::opener(crate::dialect::XML_ID)
    );
    let s = script(&backend, vec![chars(text)], Duration::ZERO);
    send_go(&kernel, &backend).await;
    assert!(until_passes(&s, 1).await);
    let rows = answers(&kernel, &backend).await;
    assert_eq!(
        rows[0],
        format!("I should invoke the done call.\n{DONE}"),
        "{rows:?}"
    );
    assert_eq!(s.passes_served(), 1);
}

/// The harness stop reaches the sender: a peer's `inquiry` to a chat whose every attempt
/// is foreign is answered `<agent>'s pass failed: <the stop's reason>` (`close_inquiry`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_harness_stop_is_told_to_the_asker() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "rt_cut_ask").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let ask = call_envelope(a.as_str(), json!({"type": "inquiry", "text": "go"}), None);
    let fb = script(
        &b,
        vec![
            pass(ask),
            pass(r#"finished"#),
            pass(r#"finished"#),
        ],
        Duration::ZERO,
    );
    let s = script(
        &a,
        (0..12).map(|_| pass(foreign())).collect(),
        Duration::ZERO,
    );
    let _ = crate::tests::settled(
        &kernel,
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                b.clone(),
                json!({"type": "send", "text": "ask", "client_id": "probe"}),
            )],
        ),
    )
    .await;
    assert!(until_passes(&fb, 3).await, "the asker never got the answer");
    assert!(
        crate::tests::settle(&kernel).await,
        "the agents never went quiet"
    );
    let n = 1 + crate::constants::CALL_RETRIES;
    assert_eq!(s.passes_served(), n);
    let reason = crate::model_format::fill(
        crate::model_format::texts::STOP_REASON,
        &[("n", &n.to_string())],
    );
    let seen = fb.request(2);
    assert!(seen.contains(&reason), "{seen}");
    let told = crate::route::pass_failed(&a, &reason);
    assert_eq!(told, format!("{}'s pass failed: {reason}", a.as_str()));
    assert!(
        seen.contains(&told),
        "the asker is told the pass failed, not the bare give-up: {seen}"
    );
}

fn was_role_user(role: &serde_json::Value) -> bool {
    role == "user"
}

// ─── slips (#1252) ────────────────────────────────────────────────────────────────

/// A good call and a broken one: the good one runs, the broken one is a slip.
fn slip() -> String {
    format!(
        "{}\n{{\"name\":\"send\",\"arguments\":{{oops}}}}",
        reflect()
    )
}

/// One driven pass of `client` answering `text` (model `model`).
async fn one_pass(
    kernel: &Arc<Kernel>,
    agent: &AgentId,
    client: &str,
    text: &str,
    model: &'static str,
) -> (Arc<Steps>, Result<Generation, GenFailure>) {
    let steps = Steps::new(vec![Step::says(text, model)]);
    let g = generate_for(kernel, agent, &steps, client).await;
    (steps, g)
}

/// The slips of one client count toward `CALL_RETRIES` apart from another's: a's two slips
/// do not stop b's first one, and b's clean answer does not reset a's count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slips_count_per_client() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_sl_c").await;
    for client in ["a", "a", "b"] {
        answered(one_pass(&kernel, &backend, client, &slip(), PLAIN).await.1);
    }
    answered(one_pass(&kernel, &backend, "b", DONE, PLAIN).await.1);
    match one_pass(&kernel, &backend, "a", &slip(), PLAIN).await.1 {
        Ok(Generation::Stopped { reason, .. }) => assert!(
            reason.contains("attempts in a row wrote malformed calls"),
            "{reason}"
        ),
        _ => panic!("a's third slip in a row stops its pass"),
    }
}

/// A mark left behind a call that ran lost nothing: it is told, and any number of such answers
/// in a row stops no pass. A broken call after them counts from one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mark_left_behind_a_call_that_ran_stops_no_pass() {
    // a model whose block holds our object as it is
    const FRAMED: &str = "global.amazon.ergo-1.0";
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_sl_m").await;
    set_model(&kernel, &backend, FRAMED).await;
    let id = crate::dialect::for_model(FRAMED, None).id;
    let good =
        crate::dialect::written::send(id, "kernel", json!({"type": "reflect", "tree": "none"}));
    let end = closer(id);
    let end = &end[end.rfind('<').expect("the closer")..];
    let marked = good.replacen(end, &format!("}}{end}"), 1);
    let broken = format!("{good}\n{}", good.replacen("target_id\"", "target_id", 1));
    let read = |t: &str| crate::model_format::read::read(t, crate::model_format::of(id));
    assert!(read(&marked).slips.is_some() && !read(&marked).lost);
    assert!(read(&broken).slips.is_some() && read(&broken).lost);
    for _ in 0..crate::constants::CALL_RETRIES + 2 {
        answered(one_pass(&kernel, &backend, "a", &marked, FRAMED).await.1);
    }
    for _ in 0..crate::constants::CALL_RETRIES {
        answered(one_pass(&kernel, &backend, "a", &broken, FRAMED).await.1);
    }
    assert!(matches!(
        one_pass(&kernel, &backend, "a", &broken, FRAMED).await.1,
        Ok(Generation::Stopped { .. })
    ));
}

/// The slip past the limit stops the pass and nothing of its answer runs: its retry and
/// stop events tell the bad block as unran, never that the other calls ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_slip_past_the_limit_is_told_as_unran() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_sl_u").await;
    for _ in 0..crate::constants::CALL_RETRIES {
        answered(one_pass(&kernel, &backend, "a", &slip(), PLAIN).await.1);
    }
    assert!(matches!(
        one_pass(&kernel, &backend, "a", &slip(), PLAIN).await.1,
        Ok(Generation::Stopped { .. })
    ));
    let stops: Vec<Value> = store_rows(&kernel, &backend)
        .await
        .into_iter()
        .filter(|r| r["kind"] == json!("trace") && r["event"] == json!("stop"))
        .collect();
    assert_eq!(stops.len(), 1, "{stops:?}");
    let errors = stops[0]["errors"].to_string();
    assert!(
        errors.contains("[malformed call — nothing ran]"),
        "{errors}"
    );
    assert!(!errors.contains("the other calls ran"), "{errors}");
}

/// The slip past the limit in a reply naming a model of another type: the harness stop
/// stands; the sequence does not restart under the new type.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retyped_reply_keeps_the_slip_stop() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_sl_r").await;
    for _ in 0..crate::constants::CALL_RETRIES {
        answered(one_pass(&kernel, &backend, "a", &slip(), PLAIN).await.1);
    }
    let steps = Steps::new(vec![Step::says(&slip(), QWEN), Step::says(DONE, QWEN)]);
    let g = generate_for(&kernel, &backend, &steps, "a").await;
    assert!(
        matches!(g, Ok(Generation::Stopped { .. })),
        "the stop is lost"
    );
    assert_eq!(steps.asked().len(), 1, "no restart");
    assert!(switches(&kernel, &backend).await.is_empty());
}

/// A thinking cut on an answer with a slip: the answer is re-asked whole for the cut, and
/// the re-ask tells the bad block too, as unran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thinking_cut_beside_a_slip_tells_the_bad_block() {
    let tmp = TempDir::new().unwrap();
    let (kernel, backend) = mk_kernel(&tmp, "tr_sl_t").await;
    let steps = Steps::new(vec![
        Step {
            stop: Some(crate::think::THINKING_CUT),
            ..Step::says(&slip(), PLAIN)
        },
        Step::says(DONE, PLAIN),
    ]);
    let (text, _) = answered(generate(&kernel, &backend, &steps).await);
    assert_eq!(text, DONE);
    let asked = steps.asked();
    assert_eq!(asked.len(), 2);
    let why = asked[1]
        .last()
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(why.contains("[malformed call — nothing ran]"), "{why}");
    assert!(!why.contains("the other calls ran"), "{why}");
}

// ─── an answer cut at the output limit (#1320) ──────────────────────────────────────

/// The error a provider fails a cut main pass with.
const CUT: &str = "mock_backend: the pass was cut at max_tokens=64 (finish_reason=length) — it did not finish; raise the chat's max_tokens, or lower its effort";

/// A chat of the `form` call form whose first answer is `text`, cut at the output limit;
/// every later pass is `done`. Its script, its rows (traces left out) and its statuses
/// (`phase`, `detail`), once it went quiet.
async fn cut_answer(
    tmp: &TempDir,
    form: &str,
    text: &str,
) -> (Arc<MockScript>, Vec<Value>, Vec<(String, Value)>) {
    let (kernel, a) = mk_kernel(tmp, "tr_cut").await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": a.as_str(), "call_form": form}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    let done = DONE.to_string();
    let s = script_as(
        &a,
        PLAIN,
        vec![
            vec![
                ScriptEvent::Token(text.to_string()),
                ScriptEvent::Cut(CUT.to_string()),
            ],
            pass(done.clone()),
            pass(done),
        ],
    );
    let mut rx = watch(&kernel, &a).await;
    send_go(&kernel, &a).await;
    assert!(crate::tests::settle(&kernel).await);
    let rows = store_rows(&kernel, &a)
        .await
        .into_iter()
        .filter(|r| r["kind"] != json!("trace"))
        .collect();
    let mut statuses = Vec::new();
    while let Some(v) = rx.try_recv() {
        let p = v.into_payload();
        if p["type"] == json!("status") {
            let phase = p["phase"].as_str().unwrap_or_default().to_string();
            statuses.push((phase, p["detail"].clone()));
        }
    }
    (s, rows, statuses)
}

/// A whole `reflect` call and the start of a second one, as a chat of `form` writes them.
fn whole_and_open(form: &str) -> (String, String) {
    let whole =
        crate::dialect::written::send(form, "kernel", json!({"type": "reflect", "tree": "none"}));
    let second = crate::dialect::written::send(form, "kernel", json!({"type": "reflect"}));
    let open = second[..second.len() * 2 / 3].to_string();
    (whole, open)
}

/// AN ANSWER CUT AT THE OUTPUT LIMIT WITH A FINISHED CALL IN IT (#1320): the text stays,
/// the finished call runs, the half-written one is named as not sent, and the agent goes
/// on when the reply arrives. No error row, nothing asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_answer_runs_its_finished_call_and_the_agent_goes_on() {
    let tmp = TempDir::new().unwrap();
    let (whole, open) = whole_and_open("xml");
    let (s, rows, statuses) = cut_answer(&tmp, "xml", &format!("{whole}\n{open}")).await;
    assert_eq!(s.passes_served(), 2, "the reply's pass ran: {rows:#?}");
    let kinds: Vec<&Value> = rows.iter().map(|r| &r["kind"]).collect();
    assert!(
        !kinds.contains(&&json!("error")) && !kinds.contains(&&json!("attempt")),
        "{rows:#?}"
    );
    let answer = rows
        .iter()
        .find(|r| r["role"] == json!("assistant"))
        .and_then(|r| r["content"].as_str())
        .expect("the answer's row");
    assert!(
        answer.contains("reflect"),
        "the finished call stays: {answer}"
    );
    assert!(
        answer.contains("was not sent"),
        "the cut call is named: {answer}"
    );
    let reply = rows.iter().any(|r| {
        r["content"]
            .as_str()
            .is_some_and(|c| c.starts_with("[reply to"))
    });
    assert!(reply, "the finished call's reply arrived: {rows:#?}");
    assert!(
        statuses.iter().all(|(phase, _)| phase != "failed"),
        "{statuses:?}"
    );
}

/// AN ANSWER CUT AT THE OUTPUT LIMIT THAT DISPATCHED NOTHING (#1320): the pass ends failed
/// with the provider's cut error, never done and never asked again; what was written so
/// far is kept as an `attempt` row above the error row, which is the cut error alone. The
/// json form runs nothing beside a half-written call, so its finished call does not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_answer_that_dispatched_nothing_fails_and_keeps_its_text() {
    let (whole, open) = whole_and_open("xml");
    let (json_whole, json_open) = whole_and_open("json");
    let cases = [
        ("a call left half written", "xml", open.clone(), &open[..20]),
        (
            "prose only",
            "xml",
            "I will now write the file and".to_string(),
            "write the file",
        ),
        (
            "json: a finished call beside a half-written one",
            "json",
            format!("{json_whole}\n{json_open}"),
            "reflect",
        ),
    ];
    let _ = whole;
    for (name, form, text, kept) in cases {
        let tmp = TempDir::new().unwrap();
        let (s, rows, statuses) = cut_answer(&tmp, form, &text).await;
        assert_eq!(s.passes_served(), 1, "{name}: asked again: {rows:#?}");
        let at = |f: &dyn Fn(&Value) -> bool| rows.iter().position(f);
        let attempt = at(&|r| r["kind"] == json!("attempt") && r["role"] == json!("assistant"))
            .unwrap_or_else(|| panic!("{name}: no attempt row: {rows:#?}"));
        let error = at(&|r| r["kind"] == json!("error"))
            .unwrap_or_else(|| panic!("{name}: no error row: {rows:#?}"));
        assert!(attempt < error, "{name}: {rows:#?}");
        let stored = rows[attempt]["content"].as_str().unwrap_or_default();
        assert!(stored.contains(kept), "{name}: {stored}");
        assert_eq!(rows[error]["content"], json!(CUT), "{name}");
        assert_eq!(
            rows.iter()
                .filter(|r| r["role"] == json!("assistant"))
                .count(),
            1,
            "{name}: only the attempt: {rows:#?}"
        );
        let (last, detail) = statuses.last().expect("a status");
        assert_eq!(last, "failed", "{name}: {statuses:?}");
        assert_eq!(detail["error"], json!(CUT), "{name}");
        assert!(
            statuses.iter().all(|(p, _)| p != "done"),
            "{name}: {statuses:?}"
        );
    }
}

/// A CUT INSIDE THE THINKING, nothing written outside it (#1320): the pass fails with the
/// cut error as it did, and no row of the thinking is stored: the error row alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_inside_the_thinking_stores_the_error_row_alone() {
    let tmp = TempDir::new().unwrap();
    let thinking = format!(
        "{}let me think on and on",
        crate::grammar::Grammar::shipped().think_open()
    );
    let (s, rows, statuses) = cut_answer(&tmp, "xml", &thinking).await;
    assert_eq!(s.passes_served(), 1, "{rows:#?}");
    assert!(
        rows.iter().all(|r| r["role"] != json!("assistant")),
        "{rows:#?}"
    );
    let error = rows
        .iter()
        .find(|r| r["kind"] == json!("error"))
        .and_then(|r| r["content"].as_str())
        .expect("the error row");
    assert!(
        error.contains(CUT) && error.contains("No answer was stored"),
        "{error}"
    );
    assert_eq!(statuses.last().map(|(p, _)| p.as_str()), Some("failed"));
}
