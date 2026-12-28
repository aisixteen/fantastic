//! The split: a chat completes through a provider agent it knows only by id.
use super::*;
use crate::provider::ProviderEvent;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use std::time::Duration;

/// A provider agent: `complete` streams the words of its record's `say`.
struct Echo;

struct Words(
    Vec<String>,
    crate::provider::ProviderReport,
    Option<ProviderError>,
);

#[async_trait]
impl Provider for Words {
    async fn chat(&self, _m: &[Value], _x: Option<i64>) -> Result<ProviderStream, ProviderError> {
        let toks: Vec<Result<ProviderEvent, ProviderError>> = self
            .0
            .iter()
            .map(|w| Ok(ProviderEvent::Token(w.clone())))
            .chain(self.2.clone().map(Err))
            .collect();
        Ok(Box::pin(futures_util::stream::iter(toks)))
    }
    fn model(&self) -> String {
        "echo-1".into()
    }
    fn report(&self) -> crate::provider::ProviderReport {
        self.1.clone()
    }
}

mod provider_verbs {
    use crate::declared::{Complete, Models, SetDefaultModel};
    fantastic_kernel::verbs! {
        texts: fantastic_kernel::test_support::NO_TEXTS;
        "complete" => Complete,
        "models" => Models,
        "set_default_model" => SetDefaultModel,
    }
}

#[async_trait]
impl Handler for Echo {
    type Call = provider_verbs::Call;
    fn name(&self) -> &str {
        "echo"
    }
    fn man(&self) -> &'static str {
        "A provider stand-in that streams a fixed answer."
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
        // the record's `cache_read` / `cache_write` are what the endpoint reports
        let build = |m: Map<String, Value>| -> Arc<dyn Provider> {
            let report = crate::provider::ProviderReport {
                prompt_tokens: Some(100),
                completion_tokens: Some(5),
                cache_read: m.get("cache_read").and_then(Value::as_i64),
                cache_write: m.get("cache_write").and_then(Value::as_i64),
                stop_reason: None,
            };
            // its `cut`: the pass fails with it once the counts are reported
            let cut = m
                .get("cut")
                .and_then(Value::as_str)
                .map(ProviderError::raised)
                // its `limit`: the answer stopped at the output bound, and the pass fails
                // with it as a cut main pass fails
                .or_else(|| {
                    let cut = m.get("limit").and_then(Value::as_str)?;
                    Some(ProviderError::raised(cut).cut())
                })
                // its `busy`: the endpoint answers 429 with that `Retry-After`
                .or_else(|| {
                    let after = m.get("busy").and_then(Value::as_str)?;
                    Some(
                        ProviderError::raised("busy")
                            .for_status(429)
                            .stated_wait(Some(after)),
                    )
                });
            Arc::new(Words(vec!["hel".into(), "lo".into()], report, cut))
        };
        use provider_verbs::Call;
        Ok(Some(match call {
            Call::Reflect(_) => json!({"id": id.as_str()}),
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
            Call::Models(_) => {
                crate::remote_provider::models_verb(
                    id,
                    kernel,
                    None,
                    NO_LIVE,
                    crate::steps::deferred(kernel),
                )
                .await;
                Value::Null
            }
            Call::SetDefaultModel(a) => {
                crate::remote_provider::set_default_verb(
                    id,
                    &a,
                    kernel,
                    crate::steps::deferred(kernel),
                )
                .await;
                Value::Null
            }
        }))
    }
}

fn agent(
    k: &Arc<Kernel>,
    root: &Arc<fantastic_kernel::Agent>,
    id: &str,
    meta: Value,
    dir: &std::path::Path,
) {
    let a = fantastic_kernel::Agent::new(
        AgentId::from(id),
        Some("echo.tools".into()),
        Some(root.id.clone()),
        meta.as_object().cloned().unwrap_or_default(),
        dir.join(id),
        false,
    );
    fantastic_kernel::test_support::register(k, a);
}

/// What a live view of a request was shown.
struct Shown(std::sync::Mutex<String>);

#[async_trait]
impl crate::provider::Live for Shown {
    async fn token(&self, t: &str) {
        self.0.lock().unwrap().push_str(t);
    }
}

/// ONE REQUEST OF `chat` AS A MESSAGE ([`RemoteProvider::begin`]), as `chat`: what its
/// live view was shown, and the whole answer its settle carried (or why it failed).
async fn request(rp: &RemoteProvider, chat: &str) -> (String, Result<String, ProviderError>) {
    let live = Arc::new(Shown(std::sync::Mutex::new(String::new())));
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<String, ProviderError>>();
    let done: crate::provider::Done = Box::new(move |r| {
        Box::pin(async move {
            let _ = tx.send(r);
        })
    });
    fantastic_kernel::test_support::as_agent(AgentId::from(chat), async {
        rp.begin(
            vec![json!({"role": "user", "content": "hi"})],
            None,
            (Duration::from_secs(30), 30.0),
            Arc::clone(&live) as Arc<dyn crate::provider::Live>,
            done,
            Box::new(|_| {}),
        )
        .await;
    })
    .await;
    let whole = tokio::time::timeout(Duration::from_secs(20), rx)
        .await
        .expect("the request settled")
        .expect("done ran");
    let shown = live.0.lock().unwrap().clone();
    (shown, whole)
}

#[tokio::test]
async fn a_chat_completes_through_its_provider_agent_by_id() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("echo.tools", Echo);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    agent(&k, &root, "p", json!({}), tmp.path());
    agent(
        &k,
        &root,
        "chat",
        json!({"can": {"p": {"call": ["complete", "watch"]}}}),
        tmp.path(),
    );
    let rp = RemoteProvider::new(&k, &AgentId::from("chat"), "p");
    let (shown, whole) = request(&rp, "chat").await;
    assert_eq!(whole.unwrap(), "hello", "the settle's whole answer");
    assert_eq!(shown, "hello", "the provider's tokens, in order");
    assert_eq!(rp.model(), "echo-1", "the model the provider reported");
}

/// A provider stand-in whose reported model names the knobs its pass was built with.
struct Knobbed;

#[async_trait]
impl Handler for Knobbed {
    type Call = provider_verbs::Call;
    fn name(&self) -> &str {
        "knobbed"
    }
    fn man(&self) -> &'static str {
        "A provider stand-in that reports the knobs of its pass."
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
        struct Named(String);
        #[async_trait]
        impl Provider for Named {
            async fn chat(
                &self,
                _m: &[Value],
                _x: Option<i64>,
            ) -> Result<ProviderStream, ProviderError> {
                Ok(Box::pin(futures_util::stream::iter(vec![Ok(
                    ProviderEvent::Token("ok".into()),
                )])))
            }
            fn model(&self) -> String {
                self.0.clone()
            }
        }
        let build = |m: Map<String, Value>| -> Arc<dyn Provider> {
            let knob = |k: &str| {
                m.get(k)
                    .map_or_else(|| "-".to_string(), ToString::to_string)
            };
            Arc::new(Named(format!(
                "t={} m={} stop={} e={}",
                knob("temperature"),
                knob("max_tokens"),
                knob("stop"),
                knob("effort")
            )))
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

/// ONE PROVIDER, MANY CHATS (#632): the request knobs are the provider's own, loaded from
/// its settings: every chat on it sends with them, and a provider that names none sends none.
#[tokio::test]
async fn every_chat_on_a_provider_sends_with_the_providers_own_knobs() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = knobbed_kernel(
        &tmp,
        &[
            (
                "p",
                json!({"temperature": 0.1, "max_tokens": 64, "stop": ["END"]}),
            ),
            ("q", json!({})),
        ],
        &[("a", json!({})), ("b", json!({}))],
    );
    let mut seen = Vec::new();
    for (chat, provider) in [("a", "p"), ("b", "p"), ("a", "q")] {
        let rp = RemoteProvider::new(&k, &AgentId::from(chat), provider);
        request(&rp, chat).await.1.unwrap();
        seen.push(rp.model());
    }
    assert_eq!(
        seen,
        [
            "t=0.1 m=64 stop=[\"END\"] e=-",
            "t=0.1 m=64 stop=[\"END\"] e=-",
            "t=- m=- stop=- e=-"
        ]
    );
}

/// A kernel with the knob-reporting provider agents `providers` (id, record) and the echo agents
/// `chats` (id, record), each chat holding `complete` and `watch` on every provider.
fn knobbed_kernel(
    tmp: &tempfile::TempDir,
    providers: &[(&str, Value)],
    chats: &[(&str, Value)],
) -> Arc<Kernel> {
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("knobbed.tools", Knobbed);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    let mut line = Map::new();
    for (p, meta) in providers {
        fantastic_kernel::test_support::register(
            &k,
            fantastic_kernel::Agent::new(
                AgentId::from(*p),
                Some("knobbed.tools".into()),
                Some(root.id.clone()),
                meta.as_object().cloned().unwrap_or_default(),
                tmp.path().join(p),
                false,
            ),
        );
        line.insert((*p).to_string(), json!({"call": ["complete", "watch"]}));
    }
    for (id, meta) in chats {
        let mut meta = meta.clone();
        meta["can"] = Value::Object(line.clone());
        agent(&k, &root, id, meta, tmp.path());
    }
    k
}

/// THE EFFORT IS THE PROVIDER'S (#965, #632): a chat switched to another provider sends
/// that provider's effort; a provider that sets none sends none.
#[tokio::test]
async fn a_chats_request_carries_the_effort_of_the_provider_it_is_on() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = knobbed_kernel(
        &tmp,
        &[("p1", json!({"effort": "high"})), ("p2", json!({}))],
        &[("a", json!({}))],
    );
    let mut seen = Vec::new();
    for provider in ["p1", "p2"] {
        let rp = RemoteProvider::new(&k, &AgentId::from("a"), provider);
        request(&rp, "a").await.1.unwrap();
        seen.push(rp.model());
    }
    assert_eq!(seen, ["t=- m=- stop=- e=\"high\"", "t=- m=- stop=- e=-"]);
}

/// A HELPER'S REQUEST (#632): a summary helper, sent through the helper step
/// ([`crate::model_format::pass::drive`]), goes to the same provider and carries its knobs,
/// like the chat's own pass.
#[tokio::test]
async fn a_summary_helper_carries_the_providers_knobs() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = knobbed_kernel(
        &tmp,
        &[("p", json!({"effort": "high", "max_tokens": 64}))],
        &[("a", json!({}))],
    );
    let chat = AgentId::from("a");
    let rp = Arc::new(RemoteProvider::new(&k, &chat, "p"));
    request(&rp, "a").await.1.unwrap();
    assert_eq!(rp.model(), "t=- m=64 stop=- e=\"high\"", "the chat's pass");
    let state = crate::state::state_for(&k, &chat);
    let meta = crate::helpers::agent_meta(&chat, &k);
    let pass = crate::model_format::pass::Pass::with_model(
        Arc::clone(&rp) as Arc<dyn Provider>,
        &chat,
        &state,
        &meta,
        Some("m".into()),
        None,
    );
    let rows = vec![json!({"role": "user", "id": 1, "content": "go"})];
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let (kk, me) = (Arc::clone(&k), chat.clone());
    fantastic_kernel::test_support::as_agent(chat.clone(), async move {
        crate::model_format::pass::drive(
            kk,
            me,
            pass,
            Some(tx),
            move |p, _| crate::strategies::summarize(p, &rows, None).map(|(text, _)| text),
            |mut tx, _pass, text| async move {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(text);
                }
            },
        )
        .await;
    })
    .await;
    let text = tokio::time::timeout(Duration::from_secs(20), rx)
        .await
        .expect("the helper settled")
        .expect("it ran");
    assert_eq!(text, "ok", "the helper's answer");
    assert_eq!(
        rp.model(),
        "t=- m=64 stop=- e=\"high\"",
        "the helper's request"
    );
}

/// THE OLD THINKING FIELDS ARE GONE (#965), AND THE KNOBS LIVE ON THE PROVIDER (#632): a
/// chat record write carrying one is refused, naming it.
#[test]
fn a_chat_record_with_a_knob_or_an_old_thinking_field_is_refused_naming_it() {
    let check = |fields: Value| {
        fantastic_kernel::verbs::check_record(
            "update_agent",
            "ai_chat",
            fields.as_object().unwrap(),
            &fantastic_kernel::declared::record::RECORD,
            &crate::chat::RECORD,
        )
    };
    for (field, v) in [
        ("reasoning_effort", json!("high")),
        ("thinking_token_budget", json!(8000)),
        ("effort", json!("high")),
        ("temperature", json!(0.5)),
        ("max_tokens", json!(64)),
    ] {
        let r = check(json!({field: v}));
        assert!(
            r.as_ref().is_err_and(|e| e.to_string().contains(field)),
            "{field}: {r:?}"
        );
    }
}

#[tokio::test]
async fn a_chat_without_the_grant_is_refused_by_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("echo.tools", Echo);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    agent(&k, &root, "p", json!({}), tmp.path());
    agent(&k, &root, "chat", json!({}), tmp.path());
    let rp = RemoteProvider::new(&k, &AgentId::from("chat"), "p");
    let r = match request(&rp, "chat").await.1 {
        Err(e) => e.message,
        Ok(_) => String::new(),
    };
    assert!(r.contains("cannot watch provider `p`"), "{r}");
}

/// A CHAT'S WATCH IS ITS OWN KERNEL'S: two kernels in one process with the same chat
/// and provider ids share nothing. While kernel A's chat (granted) holds its live
/// watch, kernel B's chat (not granted) is still refused by name — the watch made
/// through A's grant never serves B (the cause of the flaky
/// `a_chat_without_the_grant_is_refused_by_name` beside
/// `a_chat_completes_through_its_provider_agent_by_id`).
#[tokio::test]
async fn a_chats_watch_is_its_own_kernels() {
    let boot = |tmp: &tempfile::TempDir, granted: bool| {
        let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: tmp.path().join(".fantastic"),
            work_dir: tmp.path().to_path_buf(),
        });
        k.bundles.register("echo.tools", Echo);
        let k = Arc::new(k);
        let root = fantastic_kernel::Agent::new(
            AgentId::from("kernel_state"),
            None,
            None,
            Map::new(),
            tmp.path().join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&k, Arc::clone(&root));
        k.set_root(Arc::clone(&root));
        agent(&k, &root, "p", json!({}), tmp.path());
        let can = if granted {
            json!({"can": {"p": {"call": ["complete", "watch"]}}})
        } else {
            json!({})
        };
        agent(&k, &root, "twin_chat", can, tmp.path());
        k
    };
    let (ta, tb) = (
        tempfile::TempDir::new().unwrap(),
        tempfile::TempDir::new().unwrap(),
    );
    let (a, b) = (boot(&ta, true), boot(&tb, false));
    let chat = AgentId::from("twin_chat");
    let (_, whole) = request(&RemoteProvider::new(&a, &chat, "p"), "twin_chat").await;
    assert_eq!(
        whole.unwrap(),
        "hello",
        "A's chat streams through A's grant"
    );
    let r = match request(&RemoteProvider::new(&b, &chat, "p"), "twin_chat")
        .await
        .1
    {
        Err(e) => e.message,
        Ok(t) => format!("answered {t:?}"),
    };
    assert!(
        r.contains("cannot watch provider `p`"),
        "B's chat is refused, A's watch is not B's: {r}"
    );
    forget_watch(&chat, &a).await;
}

/// A kernel with a `ram_store` and a provider `p` (`with_store`: granted it).
async fn kernel_with_provider(tmp: &tempfile::TempDir, with_store: bool) -> Arc<Kernel> {
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("echo.tools", Echo);
    k.bundles.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    let meta = if with_store {
        Value::Object(fantastic_ram_store::test_support::memory_meta(&k, "p", json!({})).await)
    } else {
        json!({})
    };
    agent(&k, &root, "p", meta, tmp.path());
    k
}

/// The provider's kept usage, its read run to its end ([`kept_usage`]).
async fn kept(p: &AgentId, k: &Arc<Kernel>) -> Option<Value> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    kept_usage(p, k, tx, |tx, v| async move {
        let _ = tx.send(v);
    })
    .await;
    rx.await.expect("the read ran its next step")
}

/// The provider's usage kept, its write run to its end ([`keep_usage`]).
async fn keep(p: &AgentId, k: &Arc<Kernel>, usage: &Value) -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    keep_usage(p, k, usage, tx, |tx, r| async move {
        let _ = tx.send(r);
    })
    .await;
    rx.await.expect("the write ran its next step")
}

#[tokio::test]
async fn a_providers_usage_is_kept_in_its_store_and_the_newest_wins() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel_with_provider(&tmp, true).await;
    let p = AgentId::from("p");
    fantastic_kernel::test_support::as_agent(p.clone(), async {
        assert_eq!(kept(&p, &k).await, None, "nothing kept yet");
        let first = json!({"total": {"requests": 1}, "by_model": {}, "by_agent": {}});
        keep(&p, &k, &first).await.unwrap();
        assert_eq!(kept(&p, &k).await, Some(first));
        let second = json!({"total": {"requests": 2}, "by_model": {}, "by_agent": {}});
        keep(&p, &k, &second).await.unwrap();
        assert_eq!(kept(&p, &k).await, Some(second), "the newest row wins");
    })
    .await;
}

#[tokio::test]
async fn a_provider_without_a_store_keeps_no_usage_and_does_not_fail() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = kernel_with_provider(&tmp, false).await;
    let p = AgentId::from("p");
    assert_eq!(kept(&p, &k).await, None);
    keep(&p, &k, &json!({"total": {}})).await.unwrap();
    assert_eq!(kept(&p, &k).await, None);
}

#[tokio::test]
async fn a_remote_providers_cache_counts_reach_the_chats_report_and_absent_ones_stay_absent() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("echo.tools", Echo);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    agent(
        &k,
        &root,
        "p",
        json!({"cache_read": 600, "cache_write": 300}),
        tmp.path(),
    );
    agent(&k, &root, "q", json!({}), tmp.path());
    agent(
        &k,
        &root,
        "cut",
        json!({"cache_read": 60, "cut": "cut at max_tokens"}),
        tmp.path(),
    );
    agent(
        &k,
        &root,
        "chat",
        json!({"can": {"p": {"call": ["complete", "watch"]}, "q": {"call": ["complete", "watch"]},
                       "cut": {"call": ["complete", "watch"]}}}),
        tmp.path(),
    );
    // a failed pass's counts cross too (#1321)
    let rp = RemoteProvider::new(&k, &AgentId::from("chat"), "cut");
    let e = request(&rp, "chat").await.1.expect_err("the pass failed");
    assert_eq!(e.message, "cut at max_tokens");
    let r = rp.report();
    assert_eq!(
        (r.prompt_tokens, r.completion_tokens, r.cache_read),
        (Some(100), Some(5), Some(60)),
        "a failed pass"
    );
    for (provider, cache) in [("p", (Some(600), Some(300))), ("q", (None, None))] {
        let rp = RemoteProvider::new(&k, &AgentId::from("chat"), provider);
        request(&rp, "chat").await.1.unwrap();
        let r = rp.report();
        assert_eq!((r.cache_read, r.cache_write), cache, "{provider}");
        assert_eq!(
            (r.prompt_tokens, r.completion_tokens),
            (Some(100), Some(5)),
            "{provider}"
        );
    }
}

/// A FAILED PASS KEEPS ITS CLASS ACROSS `complete`: the provider's reply names it in
/// `reason`, the chat's side reads it back — a refused key stays permanent, the link
/// stays transient, a pass's own failure stays a pass's.
#[test]
fn a_failed_pass_keeps_its_class_across_complete() {
    use crate::provider::ErrorClass;
    use fantastic_kernel::refusal::{DISABLED, UNAUTHORIZED};
    for e in [
        ProviderError::raised("vllm: answered HTTP 401").for_status(401),
        ProviderError::raised("vllm: answered HTTP 404").for_status(404),
        ProviderError::raised("vllm: answered HTTP 503").for_status(503),
        ProviderError::raised("vllm: answered HTTP 400").for_status(400),
        ProviderError::permanent("fm: unavailable", DISABLED),
        crate::credentials::CredentialError("creds/vllm: no agent".into()).into(),
    ] {
        let reply = failed("c~1", &e);
        let back = settle(&reply, &Mutex::default(), &Mutex::default()).expect_err("a failed pass");
        assert_eq!(back.class, e.class, "{reply}");
        assert_eq!(back.message, e.message);
    }
    assert_eq!(
        failed("c~1", &ProviderError::raised("x").for_status(401))["reason"],
        json!(UNAUTHORIZED)
    );
    assert_eq!(
        settle(&json!({"error": "x"}), &Mutex::default(), &Mutex::default())
            .expect_err("failed")
            .class,
        ErrorClass::Pass
    );
}

/// A live view that takes its time over each token: under it the reader's small
/// inbox fills, and the stream waits for it.
struct SlowLive(std::sync::Mutex<String>);

#[async_trait]
impl crate::provider::Live for SlowLive {
    async fn token(&self, t: &str) {
        tokio::time::sleep(Duration::from_millis(2)).await;
        self.0.lock().unwrap().push_str(t);
    }
}

/// A provider agent that streams `n` tokens of its record's `say`, then its `tail`.
struct Many;

#[async_trait]
impl Handler for Many {
    type Call = provider_verbs::Call;
    fn name(&self) -> &str {
        "many"
    }
    fn man(&self) -> &'static str {
        "A provider stand-in that streams many tokens."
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
        let build = |_m: Map<String, Value>| -> Arc<dyn Provider> {
            let mut toks: Vec<String> = (0..400).map(|i| format!("w{i} ")).collect();
            toks.push("{\"name\":\"done\",\"arguments\":{}}".into());
            Arc::new(Words(
                toks,
                crate::provider::ProviderReport::default(),
                None,
            ))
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

/// THE ROUTE READS THE SETTLED TEXT, NOT THE STREAM (#795): the provider's `complete`
/// reply carries the whole answer; a live view so slow that its inbox stays full
/// lags behind the stream, and the answer read from the settle is still whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_route_reads_the_settled_text_not_the_stream() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("many.tools", Many);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    let a = fantastic_kernel::Agent::new(
        AgentId::from("p"),
        Some("many.tools".into()),
        Some(root.id.clone()),
        Map::new(),
        tmp.path().join("p"),
        false,
    );
    fantastic_kernel::test_support::register(&k, a);
    agent(
        &k,
        &root,
        "chat",
        json!({"can": {"p": {"call": ["complete", "watch"]}}}),
        tmp.path(),
    );
    let rp = RemoteProvider::new(&k, &AgentId::from("chat"), "p");
    let live = Arc::new(SlowLive(std::sync::Mutex::new(String::new())));
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<String, ProviderError>>();
    let done: crate::provider::Done = Box::new(move |r| {
        Box::pin(async move {
            let _ = tx.send(r);
        })
    });
    let (ltx, lrx) = tokio::sync::oneshot::channel();
    fantastic_kernel::test_support::as_agent(AgentId::from("chat"), async {
        rp.begin(
            vec![json!({"role": "user", "content": "hi"})],
            None,
            (Duration::from_secs(30), 30.0),
            Arc::clone(&live) as Arc<dyn crate::provider::Live>,
            done,
            Box::new(move |pid| {
                let _ = ltx.send(pid);
            }),
        )
        .await
    })
    .await;
    lrx.await.expect("the request is out");
    let whole = tokio::time::timeout(Duration::from_secs(20), rx)
        .await
        .expect("the request settled")
        .expect("done ran")
        .expect("an answer");
    let mut want: String = (0..400).map(|i| format!("w{i} ")).collect();
    want.push_str("{\"name\":\"done\",\"arguments\":{}}");
    assert_eq!(whole, want, "the settle's text is the whole answer");
    let shown = live.0.lock().unwrap().clone();
    // the live view lost nothing: what it showed so far is the answer's head
    assert!(
        want.starts_with(&shown),
        "the live view skipped tokens: {shown}"
    );
}

/// THE CHAT'S ONE WATCH (#795): a chat watches its provider once, at its first request,
/// and keeps that watch across requests — never one reader per pass. Each request's
/// tokens still reach its own live view, and the watch ends with the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chat_keeps_one_watch_on_its_provider_across_requests() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("echo.tools", Echo);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    agent(&k, &root, "p1w", json!({}), tmp.path());
    agent(
        &k,
        &root,
        "chat1w",
        json!({"can": {"p1w": {"call": ["complete", "watch"]}}}),
        tmp.path(),
    );
    let chat = AgentId::from("chat1w");
    let provider = AgentId::from("p1w");
    let mut first: Option<AgentId> = None;
    for round in 0..2 {
        let rp = RemoteProvider::new(&k, &chat, "p1w");
        let live = Arc::new(SlowLive(std::sync::Mutex::new(String::new())));
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<String, ProviderError>>();
        let done: crate::provider::Done = Box::new(move |r| {
            Box::pin(async move {
                let _ = tx.send(r);
            })
        });
        let (ltx, lrx) = tokio::sync::oneshot::channel();
        fantastic_kernel::test_support::as_agent(chat.clone(), async {
            rp.begin(
                vec![json!({"role": "user", "content": "hi"})],
                None,
                (Duration::from_secs(30), 30.0),
                Arc::clone(&live) as Arc<dyn crate::provider::Live>,
                done,
                Box::new(move |pid| {
                    let _ = ltx.send(pid);
                }),
            )
            .await
        })
        .await;
        lrx.await.expect("the request is out");
        let whole = tokio::time::timeout(Duration::from_secs(20), rx)
            .await
            .expect("the request settled")
            .expect("done ran")
            .expect("an answer");
        assert_eq!(whole, "hello", "round {round}");
        assert_eq!(
            live.0.lock().unwrap().as_str(),
            "hello",
            "round {round}: its own tokens"
        );
        assert!(
            k.has_watchers(&provider).await,
            "round {round}: the chat still watches"
        );
        let reader = chat_watches(&k)
            .lock()
            .unwrap()
            .get(&chat)
            .map(|w| w.reader.clone());
        assert!(reader.is_some(), "round {round}: the watch is the chat's");
        match &first {
            None => first = reader,
            Some(f) => assert_eq!(reader.as_ref(), Some(f), "one reader across requests"),
        }
    }
    forget_watch(&chat, &k).await;
    assert!(
        !k.has_watchers(&provider).await,
        "the watch ends with the chat"
    );
}

/// `models` with no list on the record and no API to ask (#1320): the record's own `model`;
/// a record that names none is told so, never answered with an empty list.
#[tokio::test]
async fn models_answers_the_records_model_and_says_when_there_is_none() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::new();
    k.bundles.register("echo.tools", Echo);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    agent(&k, &root, "named", json!({"model": "m-own"}), tmp.path());
    agent(&k, &root, "bare", json!({}), tmp.path());
    let mut got = Vec::new();
    for id in ["named", "bare"] {
        let item = Item::new(AgentId::from(id), json!({"type": "models"}));
        got.push(
            fantastic_kernel::test_support::send_settled(&k, vec![item])
                .await
                .remove(0)
                .result,
        );
    }
    assert_eq!(got[0], json!({"models": ["m-own"], "default": null}));
    assert_eq!(got[1]["reason"], json!("not_found"), "{}", got[1]);
    assert!(
        got[1]["error"]
            .as_str()
            .is_some_and(|e| e.contains("`model`")),
        "{}",
        got[1]
    );
}

/// THE WAIT A SERVER STATED CROSSES THE `complete` REPLY (#1320): the chat's error carries
/// the seconds beside the link class; a failure whose answer stated none carries none.
#[tokio::test]
async fn a_stated_wait_reaches_the_chat_with_the_failed_reply() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("echo.tools", Echo);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    agent(&k, &root, "busy", json!({"busy": "40"}), tmp.path());
    agent(&k, &root, "odd", json!({"busy": "soon"}), tmp.path());
    agent(&k, &root, "cut", json!({"cut": "it broke"}), tmp.path());
    agent(
        &k,
        &root,
        "chat",
        json!({"can": {"busy": {"call": ["complete", "watch"]}, "odd": {"call": ["complete", "watch"]},
                       "cut": {"call": ["complete", "watch"]}}}),
        tmp.path(),
    );
    for (provider, transient, stated) in [
        ("busy", true, Some(40)),
        ("odd", true, None),
        ("cut", false, None),
    ] {
        let rp = RemoteProvider::new(&k, &AgentId::from("chat"), provider);
        let e = request(&rp, "chat").await.1.expect_err("the pass failed");
        assert_eq!(
            (e.is_transient(), e.retry_after),
            (transient, stated),
            "{provider}: {e}"
        );
    }
}

/// THE TEXT OF AN ANSWER CUT AT THE OUTPUT BOUND CROSSES THE `complete` REPLY (#1320): the
/// provider's failed reply carries what the model had written, and the chat's error holds
/// it; any other failure carries none.
#[tokio::test]
async fn a_cut_answers_text_reaches_the_chat_with_the_failed_reply() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    k.bundles.register("echo.tools", Echo);
    let k = Arc::new(k);
    let root = fantastic_kernel::Agent::new(
        AgentId::from("kernel_state"),
        None,
        None,
        Map::new(),
        tmp.path().join(".fantastic"),
        false,
    );
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(Arc::clone(&root));
    agent(
        &k,
        &root,
        "limit",
        json!({"limit": "cut at the bound"}),
        tmp.path(),
    );
    agent(&k, &root, "cut", json!({"cut": "it broke"}), tmp.path());
    agent(
        &k,
        &root,
        "chat",
        json!({"can": {"limit": {"call": ["complete", "watch"]}, "cut": {"call": ["complete", "watch"]}}}),
        tmp.path(),
    );
    for (provider, text) in [("limit", Some("hello")), ("cut", None)] {
        let rp = RemoteProvider::new(&k, &AgentId::from("chat"), provider);
        let e = request(&rp, "chat").await.1.expect_err("the pass failed");
        assert_eq!(e.text.as_deref(), text, "{provider}: {e}");
    }
    // the cut is the stop reason the chat reads its answer by
    let rp = RemoteProvider::new(&k, &AgentId::from("chat"), "limit");
    let _ = request(&rp, "chat").await;
    assert_eq!(rp.report().stop_reason.as_deref(), Some("max_tokens"));
}

/// A `complete` REFUSED FOR HAVING NO MODEL (#1320): a provider whose record holds a `model`
/// is told that it is not used for this and which field to set; one with none reads the
/// refusal as it was.
#[test]
fn a_no_model_refusal_says_the_records_model_is_not_used() {
    let plain = "complete: no model — the chat names none, this provider has no default_model, and its server names none (why)";
    assert_eq!(super::no_model(&Map::new(), "why"), plain);
    let empty = json!({"model": ""}).as_object().cloned().unwrap();
    assert_eq!(super::no_model(&empty, "why"), plain);
    let named = json!({"model": "m1"}).as_object().cloned().unwrap();
    assert_eq!(
        super::no_model(&named, "why"),
        format!("{plain}; its `model` is not used for this: set `default_model`")
    );
}
