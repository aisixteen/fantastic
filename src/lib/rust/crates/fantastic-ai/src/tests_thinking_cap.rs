//! THE THINKING CAP PER PASS (#782, #860): a chat pass is capped at half its `max_tokens`,
//! and not at all when it names none ([`crate::record::thinking_cap`]); a server that
//! cannot enforce it is cut by the harness on the stream, and the chat re-asks once for the
//! answer.

use super::*;
use crate::grammar::Grammar;
use crate::think::ThinkMeter;
use futures_util::StreamExt;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What the thinker answers after its thinking: a call, so the answer stands (#795).
const ANSWER: &str = "the answer";

fn cap(meta: Value) -> Option<i64> {
    crate::record::thinking_cap(meta.as_object().unwrap())
}

/// A pass whose chat names no `max_tokens` has no cap: none is sent and the harness cuts
/// nothing (#860).
#[test]
fn a_pass_with_no_max_tokens_has_no_cap() {
    assert_eq!(cap(json!({})), None);
    assert_eq!(cap(json!({"max_tokens": null})), None);
}

/// The cap is half a chat's own `max_tokens`, with no upper bound, so it sits below it and
/// can fire.
#[test]
fn the_cap_is_half_of_max_tokens() {
    for m in [4000_i64, 8192, 16384, 20000, 65536, 262_144] {
        let b = cap(json!({"max_tokens": m})).unwrap();
        assert!(b < m, "max_tokens={m}: cap {b}");
        assert_eq!(b, m / 2);
    }
    assert_eq!(cap(json!({"max_tokens": 65536})), Some(32768));
    assert_eq!(cap(json!({"max_tokens": 3})), Some(1));
    assert_eq!(cap(json!({"max_tokens": 1})), None);
}

#[test]
fn the_meter_counts_only_thinking_and_reads_a_split_marker() {
    let think_open = crate::grammar::Grammar::shipped().think_open();
    // 2 tokens = 8 characters of thinking
    let mut m = ThinkMeter::new(Grammar::shipped(), 2);
    assert!(!m.feed("answer text long before any thinking at all"));
    assert!(!m.feed("<thi"));
    assert!(!m.feed("nk>abcd"));
    assert!(m.is_open());
    assert!(!m.feed("efgh"), "exactly at the cap");
    assert!(!m.feed("</th"));
    assert!(
        !m.feed("ink> the answer goes on and on and on and on"),
        "the answer is no thinking"
    );
    assert!(!m.is_open());
    assert!(
        m.feed("<think>more thinking"),
        "a second span adds to the first"
    );
    let mut m = ThinkMeter::new(Grammar::shipped(), 1);
    assert!(m.feed(&format!("{think_open}é is not a byte, it is one character")));
}

// ── a provider that thinks without bound ──────────────────────────────────────

/// A pass: `<think>`, then `n` chunks of one token of thinking each, then the answer;
/// `pulled` counts the chunks its streams were read for.
struct Thinker {
    enforces: bool,
    /// Thinks with no text (#973): `<think>`, then, past any cap (`n` of 100), nothing
    /// until the request is dropped; else `</think>` and the answer.
    hidden: bool,
    answer: String,
    n: usize,
    pulled: Arc<AtomicUsize>,
}

#[async_trait]
impl Provider for Thinker {
    async fn chat(&self, _m: &[Value], _x: Option<i64>) -> Result<ProviderStream, ProviderError> {
        let think_open = crate::grammar::Grammar::shipped().think_open();
        let think_close = crate::grammar::Grammar::shipped().think_close();
        if self.hidden {
            let opened =
                futures_util::stream::iter([Ok(ProviderEvent::Token(think_open.to_string()))]);
            if self.n >= 100 {
                return Ok(Box::pin(opened.chain(futures_util::stream::pending())));
            }
            let rest =
                [think_close.to_string(), self.answer.clone()].map(|t| Ok(ProviderEvent::Token(t)));
            return Ok(Box::pin(opened.chain(futures_util::stream::iter(rest))));
        }
        let mut toks = vec![think_open.to_string()];
        toks.extend(std::iter::repeat_n("abcd".to_string(), self.n));
        toks.push(think_close.to_string());
        toks.push(self.answer.clone());
        let pulled = Arc::clone(&self.pulled);
        Ok(Box::pin(futures_util::stream::iter(toks).map(move |t| {
            pulled.fetch_add(1, Ordering::SeqCst);
            Ok(ProviderEvent::Token(t))
        })))
    }
    fn model(&self) -> String {
        "think-1".into()
    }
    fn enforces_thinking_budget(&self) -> bool {
        self.enforces
    }
}

/// The thinker's provider agent: `enforces` and `runaway` (how many passes think past any
/// cap before one answers) come from its record.
struct ThinkerProvider;

/// The passes each thinker agent served, by id.
fn served() -> &'static std::sync::Mutex<std::collections::HashMap<String, usize>> {
    static SERVED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, usize>>> =
        std::sync::OnceLock::new();
    SERVED.get_or_init(Default::default)
}

fn served_by(id: &str) -> usize {
    served().lock().unwrap().get(id).copied().unwrap_or(0)
}

#[async_trait]
impl Handler for ThinkerProvider {
    type Call = provider_verbs::Call;
    fn name(&self) -> &str {
        "thinker"
    }
    fn man(&self) -> &'static str {
        "A provider stand-in that thinks long before it answers."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        provider_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &crate::tests_decl::any::RECORD
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let id_key = id.as_str().to_string();
        let build = move |m: Map<String, Value>| -> Arc<dyn Provider> {
            let runaway = m
                .get("runaway")
                .and_then(Value::as_u64)
                .map_or(0, |n| usize::try_from(n).unwrap());
            let nth = {
                let mut all = served().lock().unwrap();
                let n = all.entry(id_key.clone()).or_default();
                *n += 1;
                *n - 1
            };
            Arc::new(Thinker {
                enforces: m.get("enforces").and_then(Value::as_bool).unwrap_or(false),
                hidden: m.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                answer: ANSWER.into(),
                n: if nth < runaway { 100 } else { 3 },
                pulled: Arc::default(),
            })
        };
        use provider_verbs::Call;
        Ok(Some(match call {
            Call::Complete(a) => {
                crate::remote_provider::complete_verb(
                    id,
                    a,
                    kernel,
                    None,
                    None,
                    move |m, _key, _usage| build(m),
                    crate::steps::deferred(kernel),
                )
                .await;
                Value::Null
            }
            _ => json!({"id": id.as_str()}),
        }))
    }
}

/// The provider agent `p` the direct `complete` tests run as: its record's `max_tokens` is
/// 20 (#632: the knobs are the provider's), so its passes think at most 10 tokens.
fn provider_p(kernel: &Arc<Kernel>, tmp: &TempDir) {
    provider_with(kernel, tmp, "p", json!({"max_tokens": 20}));
}

/// A thinker provider `id` whose record is `meta` (#632: its knobs are its own).
fn provider_with(kernel: &Arc<Kernel>, tmp: &TempDir, id: &str, meta: Value) {
    fantastic_kernel::test_support::register(
        kernel,
        fantastic_kernel::Agent::new(
            AgentId::from(id),
            Some("thinker.tools".into()),
            None,
            meta.as_object().cloned().unwrap_or_default(),
            tmp.path().join(id),
            false,
        ),
    );
}

/// THE SCRIPTED STREAM THAT THINKS PAST THE BUDGET, through `complete`: the pass stops
/// being read at the cap, its thinking span is closed and its stop reason says why; a
/// server that enforces the budget itself is read whole; a side call is bounded by its
/// own `max_tokens`.
#[tokio::test]
async fn complete_cuts_a_thinking_past_the_budget() {
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |k| {
        k.bundles.register("thinker.tools", ThinkerProvider)
    })
    .await;
    provider_p(&kernel, &tmp);
    // a provider whose record names no max_tokens
    provider_with(&kernel, &tmp, "p0", json!({}));
    let run_on = |who: &'static str, args: Value, enforces: bool| {
        let kernel = Arc::clone(&kernel);
        async move {
            let a: crate::declared::Complete = serde_json::from_value(args).unwrap();
            let pulled = Arc::new(AtomicUsize::new(0));
            let p: Arc<dyn Provider> = Arc::new(Thinker {
                enforces,
                hidden: false,
                answer: "ok".into(),
                n: 100,
                pulled: Arc::clone(&pulled),
            });
            let r = crate::remote_provider::complete(&AgentId::from(who), &a, &kernel, p).await;
            (r, pulled.load(Ordering::SeqCst))
        }
    };
    let run = |args: Value, enforces: bool| run_on("p", args, enforces);
    let msgs = json!([{"role": "user", "content": "hi"}]);
    // a provider whose max_tokens is 20 thinks at most 10 tokens
    let (r, pulled) = run(json!({"messages": msgs, "rid": "r1"}), false).await;
    assert_eq!(r["stop_reason"], json!(crate::think::THINKING_CUT), "{r}");
    assert!(
        pulled <= 13,
        "the request is dropped at the cap: {pulled} chunks read"
    );
    let (r, pulled) = run(json!({"messages": msgs, "rid": "r2"}), true).await;
    assert_eq!(r["stop_reason"], Value::Null, "{r}");
    assert_eq!(pulled, 103, "an enforcing server's stream is read whole");
    let (r, pulled) = run(
        json!({"messages": msgs, "rid": "r3", "max_tokens": 2000}),
        false,
    )
    .await;
    assert_eq!(
        (r["stop_reason"].clone(), pulled),
        (Value::Null, 103),
        "a side call: {r}"
    );
    let (r, pulled) = run_on("p0", json!({"messages": msgs, "rid": "r4"}), false).await;
    assert_eq!(
        (r["stop_reason"].clone(), pulled),
        (Value::Null, 103),
        "no max_tokens, no cap: {r}"
    );
}

/// An ai_chat on the thinker agent `id`: `extra` lays over its record. The provider's
/// record carries `provider` (`enforces`, `runaway`).
async fn chat_on_thinker(
    tmp: &TempDir,
    id: &str,
    extra: Value,
    provider: Value,
) -> (Arc<Kernel>, AgentId) {
    // a chat id of its own: ai-core keeps per-agent state process-wide
    let chat = format!("chat_{id}");
    let kernel = base_kernel(tmp, |k| {
        k.bundles.register("thinker.tools", ThinkerProvider);
        k.bundles.register(
            crate::chat::test_chat::HANDLER_MODULE,
            crate::chat::test_chat::TestChat,
        );
    })
    .await;
    let mut p = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "thinker.tools", "id": id});
    for (k, v) in provider.as_object().unwrap() {
        p[k] = v.clone();
    }
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), p)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], id, "{made}");
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        &chat,
        json!({"cli": {"call": ["*"]}, id: {"call": ["complete", "watch"]}}),
    )
    .await;
    let mut create = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "ai_chat.tools",
                            "id": chat, "provider_id": id, "model": "thinker-model", "context_window": 32768,
                            // one thinker says one thing: nothing is asked about it (#1527)
                            "empty_retries": 0});
    for (k, v) in memory {
        create[k] = v;
    }
    for (k, v) in extra.as_object().unwrap() {
        create[k] = v.clone();
    }
    let made = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(made["id"], json!(chat), "{made}");
    (kernel, AgentId::from(chat.as_str()))
}

async fn retries(kernel: &Arc<Kernel>, chat: &AgentId) -> Vec<Value> {
    traces(kernel, chat, "retry").await
}

/// The chat's trace rows of `event`.
async fn traces(kernel: &Arc<Kernel>, chat: &AgentId, event: &str) -> Vec<Value> {
    let chat = chat.clone();
    let all = fantastic_kernel::test_support::as_agent(
        chat.clone(),
        crate::memory::store_call(&chat, kernel, json!({"type": "read", "kinds": ["trace"]})),
    )
    .await
    .expect("store read");
    all["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r["event"] == json!(event))
        .collect()
}

/// THE HARNESS CUT, end to end: the chat's pass thinks past its cap on a server that
/// cannot enforce it; the harness ends the thinking, the chat re-asks once with the
/// "answer now" note, logs a `retry`, and the second pass's answer is the pass's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_thinking_is_re_asked_once_and_answers() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = chat_on_thinker(
        &tmp,
        "thinker_once",
        json!({}),
        json!({"max_tokens": 20, "runaway": 1}),
    )
    .await;
    let r = crate::tests::settled(
        &kernel,
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                chat.clone(),
                json!({"type": "send", "client_id": "cli", "text": "hi"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        json!(crate::tests::last_answer(&kernel, &chat).await),
        json!(ANSWER),
        "{r}"
    );
    let retries = retries(&kernel, &chat).await;
    assert_eq!(retries.len(), 1, "{retries:?}");
    let note = crate::model_format::NOTICE_THINKING_CUT.replace("{budget}", "10");
    assert_eq!(retries[0]["error"], json!(note), "{retries:?}");
    assert_eq!(retries[0]["attempt"], json!(1));
    // the answer after the cut is text with no call (#1359): it ends the work, unasked
    assert_eq!(served_by("thinker_once"), 2, "{r}");
}

/// A second cut in the same pass stops it: the re-ask is once, never the call retries'.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_cut_stops_the_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = chat_on_thinker(
        &tmp,
        "thinker_twice",
        json!({}),
        json!({"max_tokens": 20, "runaway": 99}),
    )
    .await;
    let r = crate::tests::settled(
        &kernel,
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                chat.clone(),
                json!({"type": "send", "client_id": "cli", "text": "hi"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_ne!(
        json!(crate::tests::last_answer(&kernel, &chat).await),
        json!(ANSWER),
        "{r}"
    );
    assert_eq!(
        served_by("thinker_twice"),
        2,
        "two passes, then the stop: {r}"
    );
    assert_eq!(retries(&kernel, &chat).await.len(), 2);
    let stops = traces(&kernel, &chat, "stop").await;
    let why = crate::model_format::STOP_REASON_THINKING.replace("{budget}", "10");
    assert_eq!(stops.len(), 1, "{stops:?}");
    assert_eq!(stops[0]["reason"], json!(why), "{stops:?}");
}

/// A server that enforces the budget is never cut: the pass streams whole and answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_enforcing_server_is_not_cut() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = chat_on_thinker(
        &tmp,
        "thinker_enforced",
        json!({}),
        json!({"max_tokens": 20, "runaway": 1, "enforces": true}),
    )
    .await;
    let r = crate::tests::settled(
        &kernel,
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                chat.clone(),
                json!({"type": "send", "client_id": "cli", "text": "hi"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        json!(crate::tests::last_answer(&kernel, &chat).await),
        json!(ANSWER),
        "{r}"
    );
    assert!(retries(&kernel, &chat).await.is_empty());
}

// ── hidden thinking (#973) ────────────────────────────────────────────────────

/// A span with no text is metered by its time: the budget's tokens at
/// [`crate::constants::HIDDEN_THINKING_TOKENS_PER_SEC`]; text in the span stops its clock,
/// and the time of every textless span of the pass adds up.
#[tokio::test(start_paused = true)]
async fn the_meter_keeps_the_time_of_a_span_with_no_text() {
    let think_open = crate::grammar::Grammar::shipped().think_open();
    let think_close = crate::grammar::Grammar::shipped().think_close();
    use std::time::Duration;
    let budget = 100_i64;
    #[allow(clippy::cast_precision_loss)]
    let cap =
        Duration::from_secs_f64(budget as f64 / crate::constants::HIDDEN_THINKING_TOKENS_PER_SEC);
    let mut m = ThinkMeter::new(Grammar::shipped(), budget);
    assert_eq!(m.hidden_left(), None, "no span open");
    assert!(!m.feed(think_open));
    assert_eq!(m.hidden_left(), Some(cap));
    tokio::time::advance(cap / 4).await;
    assert!(!m.feed(think_close));
    assert_eq!(m.hidden_left(), None, "closed");
    assert!(!m.feed(&format!("an answer {think_open}")));
    assert_eq!(
        m.hidden_left(),
        Some(cap - cap / 4),
        "a second span adds to the first"
    );
    tokio::time::advance(cap).await;
    assert_eq!(m.hidden_left(), Some(Duration::ZERO), "past the cap");
    // a span with text is counted by its characters, never by its clock
    let mut m = ThinkMeter::new(Grammar::shipped(), budget);
    m.feed(think_open);
    m.feed("a thought");
    assert_eq!(m.hidden_left(), None);
    tokio::time::advance(cap * 2).await;
    assert!(!m.feed(" goes on"), "under the characters' cap");
}

/// THE SCRIPTED HIDDEN THINKING through `complete`: a span that opens and streams nothing
/// is cut once it stayed open the cap's time; its span is closed and the stop reason
/// says why. A server that enforces the budget is not timed.
#[tokio::test]
async fn complete_cuts_a_hidden_thinking_held_past_the_cap() {
    let think_open = crate::grammar::Grammar::shipped().think_open();
    let think_close = crate::grammar::Grammar::shipped().think_close();
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |k| {
        k.bundles.register("thinker.tools", ThinkerProvider)
    })
    .await;
    provider_p(&kernel, &tmp);
    let a: crate::declared::Complete = serde_json::from_value(
        json!({"messages": [{"role": "user", "content": "hi"}], "rid": "h1"}),
    )
    .unwrap();
    let p: Arc<dyn Provider> = Arc::new(Thinker {
        enforces: false,
        hidden: true,
        answer: ANSWER.into(),
        n: 100,
        pulled: Arc::default(),
    });
    // a cap of 10 tokens is 0.2 s at 50 tokens a second
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        crate::remote_provider::complete(&AgentId::from("p"), &a, &kernel, p),
    )
    .await
    .expect("the hidden thinking is cut, not waited out");
    assert_eq!(r["stop_reason"], json!(crate::think::THINKING_CUT), "{r}");
    assert_eq!(
        r["text"],
        json!(format!("{think_open}{think_close}")),
        "{r}"
    );
    let p: Arc<dyn Provider> = Arc::new(Thinker {
        enforces: false,
        hidden: true,
        answer: ANSWER.into(),
        n: 3,
        pulled: Arc::default(),
    });
    let r = crate::remote_provider::complete(&AgentId::from("p"), &a, &kernel, p).await;
    assert_eq!(r["stop_reason"], Value::Null, "{r}");
    assert_eq!(
        r["text"],
        json!(format!("{think_open}{think_close}{ANSWER}")),
        "{r}"
    );
}

/// A pass with no cap (its provider names no `max_tokens`, #860) has no clock either: a span
/// that opens and streams nothing is never cut by the harness.
#[tokio::test(start_paused = true)]
async fn a_hidden_thinking_with_no_cap_is_not_timed() {
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |k| {
        k.bundles.register("thinker.tools", ThinkerProvider)
    })
    .await;
    let a: crate::declared::Complete = serde_json::from_value(
        json!({"messages": [{"role": "user", "content": "hi"}], "rid": "h2"}),
    )
    .unwrap();
    let p: Arc<dyn Provider> = Arc::new(Thinker {
        enforces: false,
        hidden: true,
        answer: ANSWER.into(),
        n: 100,
        pulled: Arc::default(),
    });
    // the paused clock runs past any cap's time (a cap of 8192 tokens is about 164 s)
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(300),
        crate::remote_provider::complete(&AgentId::from("p"), &a, &kernel, p),
    )
    .await;
    if let Ok(r) = r {
        assert_ne!(r["stop_reason"], json!(crate::think::THINKING_CUT), "{r}");
    }
}

/// THE HARNESS CUT OF A HIDDEN THINKING, end to end: the chat's pass opens a thought and
/// streams nothing past its cap's time; it is cut and re-asked once, and the second pass's
/// answer is the pass's. No thinking text is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_thinking_past_the_cap_is_re_asked_once_and_answers() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = chat_on_thinker(
        &tmp,
        "thinker_hidden_once",
        json!({}),
        json!({"max_tokens": 20, "runaway": 1, "hidden": true}),
    )
    .await;
    let r = crate::tests::settled(
        &kernel,
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                chat.clone(),
                json!({"type": "send", "client_id": "cli", "text": "hi"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_eq!(
        json!(crate::tests::last_answer(&kernel, &chat).await),
        json!(ANSWER),
        "{r}"
    );
    let retries = retries(&kernel, &chat).await;
    assert_eq!(retries.len(), 1, "{retries:?}");
    let note = crate::model_format::NOTICE_THINKING_CUT.replace("{budget}", "10");
    assert_eq!(retries[0]["error"], json!(note), "{retries:?}");
    assert_eq!(served_by("thinker_hidden_once"), 2);
    let all = fantastic_kernel::test_support::as_agent(
        chat.clone(),
        crate::memory::store_call(&chat, &kernel, json!({"type": "read"})),
    )
    .await
    .expect("store read");
    let rows = all["rows"].as_array().cloned().unwrap_or_default();
    let answer = rows
        .iter()
        .rev()
        .find(|r| r["role"] == json!("assistant"))
        .expect("an assistant row");
    assert_eq!(answer["content"], json!(ANSWER), "{answer}");
    // no thinking TEXT is stored; the row says the pass thought: `thinking` present and EMPTY (#973, option C)
    assert_eq!(answer.get("thinking"), Some(&json!("")), "{answer}");
}

/// A second hidden cut in the same pass stops it, as a second counted cut does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_hidden_cut_stops_the_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, chat) = chat_on_thinker(
        &tmp,
        "thinker_hidden_twice",
        json!({}),
        json!({"max_tokens": 20, "runaway": 99, "hidden": true}),
    )
    .await;
    let r = crate::tests::settled(
        &kernel,
        fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                chat.clone(),
                json!({"type": "send", "client_id": "cli", "text": "hi"}),
            )],
        ),
    )
    .await
    .remove(0)
    .result;
    assert_ne!(
        json!(crate::tests::last_answer(&kernel, &chat).await),
        json!(ANSWER),
        "{r}"
    );
    assert_eq!(
        served_by("thinker_hidden_twice"),
        2,
        "two passes, then the stop: {r}"
    );
    assert_eq!(retries(&kernel, &chat).await.len(), 2);
    let stops = traces(&kernel, &chat, "stop").await;
    let why = crate::model_format::STOP_REASON_THINKING.replace("{budget}", "10");
    assert_eq!(stops.len(), 1, "{stops:?}");
    assert_eq!(stops[0]["reason"], json!(why), "{stops:?}");
}
