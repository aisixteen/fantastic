//! The split: a chat completes through a provider agent it knows only by id.
use super::*;
use crate::provider::ProviderEvent;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use std::time::Duration;

/// A provider agent: `complete` streams the words of its record's `say`.
struct Echo;

struct Words(Vec<String>, crate::provider::ProviderReport);

#[async_trait]
impl Provider for Words {
    async fn chat(&self, _m: &[Value], _x: Option<i64>) -> Result<ProviderStream, ProviderError> {
        let toks: Vec<Result<ProviderEvent, ProviderError>> = self
            .0
            .iter()
            .map(|w| Ok(ProviderEvent::Token(w.clone())))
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
            Arc::new(Words(vec!["hel".into(), "lo".into()], report))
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
    request_with(rp, chat, None).await
}

/// [`request`] with this request's own `effort` (a helper's, #965).
async fn request_with(
    rp: &RemoteProvider,
    chat: &str,
    effort: Option<crate::record::Effort>,
) -> (String, Result<String, ProviderError>) {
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
            effort,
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

/// ONE PROVIDER, MANY CHATS (#632): each chat's request carries its own knobs, laid over the
/// provider's record for that pass only; a chat that names none sends none, and the
/// provider's record never stands in for one.
#[tokio::test]
async fn two_chats_on_one_provider_each_send_their_own_knobs() {
    let tmp = tempfile::TempDir::new().unwrap();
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
    let made = |id: &str, handler: &str, meta: Value| {
        fantastic_kernel::test_support::register(
            &k,
            fantastic_kernel::Agent::new(
                AgentId::from(id),
                Some(handler.into()),
                Some(root.id.clone()),
                meta.as_object().cloned().unwrap_or_default(),
                tmp.path().join(id),
                false,
            ),
        );
    };
    made("p", "knobbed.tools", json!({"temperature": 9.9}));
    let line = json!({"p": {"call": ["complete", "watch"]}});
    made(
        "a",
        "echo.tools",
        json!({"can": line, "temperature": 0.1, "max_tokens": 64}),
    );
    made(
        "b",
        "echo.tools",
        json!({"can": line, "temperature": 0.7, "stop": ["END"]}),
    );
    made("c", "echo.tools", json!({"can": line}));
    let mut seen = Vec::new();
    for chat in ["a", "b", "c"] {
        let rp = RemoteProvider::new(&k, &AgentId::from(chat), "p");
        request(&rp, chat).await.1.unwrap();
        seen.push(rp.model());
    }
    assert_eq!(
        seen,
        [
            "t=0.1 m=64 stop=- e=-",
            "t=0.7 m=- stop=[\"END\"] e=-",
            "t=- m=- stop=- e=-"
        ]
    );
}

/// A kernel with the knob-reporting provider agents `providers` and the echo agents
/// `chats` (id, record), each chat holding `complete` and `watch` on every provider.
fn knobbed_kernel(
    tmp: &tempfile::TempDir,
    providers: &[&str],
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
    for p in providers {
        fantastic_kernel::test_support::register(
            &k,
            fantastic_kernel::Agent::new(
                AgentId::from(*p),
                Some("knobbed.tools".into()),
                Some(root.id.clone()),
                Map::new(),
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

/// THE EFFORT RIDES THE CHAT (#965): a chat's effort is its own knob, so the request it
/// sends after its provider changed carries the same effort; a chat that sets none sends none.
#[tokio::test]
async fn a_chats_effort_survives_a_provider_switch() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = knobbed_kernel(
        &tmp,
        &["p1", "p2"],
        &[("a", json!({"effort": "high"})), ("n", json!({}))],
    );
    let mut seen = Vec::new();
    for provider in ["p1", "p2"] {
        let rp = RemoteProvider::new(&k, &AgentId::from("a"), provider);
        request(&rp, "a").await.1.unwrap();
        seen.push(rp.model());
    }
    assert_eq!(
        seen,
        ["t=- m=- stop=- e=\"high\"", "t=- m=- stop=- e=\"high\""]
    );
    let rp = RemoteProvider::new(&k, &AgentId::from("n"), "p1");
    request(&rp, "n").await.1.unwrap();
    assert_eq!(rp.model(), "t=- m=- stop=- e=-", "no effort, none sent");
}

/// A HELPER THINKS LITTLE (#965): in a chat whose effort is high, the chat's own request
/// carries high, and a summary helper's request, sent through the helper step
/// ([`crate::model_format::pass::drive`]), carries low.
#[tokio::test]
async fn a_summary_helper_carries_low_while_the_chats_pass_carries_its_own() {
    let tmp = tempfile::TempDir::new().unwrap();
    let k = knobbed_kernel(
        &tmp,
        &["p"],
        &[("a", json!({"effort": "high", "max_tokens": 64}))],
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
        "t=- m=64 stop=- e=\"low\"",
        "the helper's request"
    );
    request(&rp, "a").await.1.unwrap();
    assert_eq!(
        rp.model(),
        "t=- m=64 stop=- e=\"high\"",
        "the chat's next pass, its own again"
    );
    request_with(&rp, "a", Some(crate::record::Effort::Low))
        .await
        .1
        .unwrap();
    assert_eq!(
        rp.model(),
        "t=- m=64 stop=- e=\"low\"",
        "a request's own effort"
    );
}

/// THE OLD THINKING FIELDS ARE GONE (#965): a chat record write carrying one is refused,
/// naming it; `effort` takes our four levels and nothing else.
#[test]
fn a_chat_record_with_an_old_thinking_field_is_refused_naming_it() {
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
    ] {
        let r = check(json!({field: v}));
        assert!(
            r.as_ref().is_err_and(|e| e.to_string().contains(field)),
            "{field}: {r:?}"
        );
    }
    for e in ["low", "medium", "high", "max"] {
        assert!(check(json!({"effort": e})).is_ok(), "{e}");
    }
    assert!(check(json!({"effort": "xhigh"})).is_err_and(|e| e.to_string().contains("effort")));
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
        "chat",
        json!({"can": {"p": {"call": ["complete", "watch"]}, "q": {"call": ["complete", "watch"]}}}),
        tmp.path(),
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
            Arc::new(Words(toks, crate::provider::ProviderReport::default()))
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
