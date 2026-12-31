//! The stdio backend against a FAKE ENGINE: this test binary run again as a child,
//! speaking the engine protocol from a script (no model). Each test writes the script
//! (the replies as token ids, the requests to crash on) and reads back the engine's log
//! (one `START` line per process, then every request line it read).

use super::*;
use fantastic_kernel::{Agent, Item};
use futures_util::StreamExt;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// The argument that makes this test binary a fake engine: `fake-engine=<script>`.
const ROLE: &str = "fake-engine=";

/// The model of every test: its dialect (`qwen3`) bundles a chat template.
const MODEL: &str = "qwen3-8b";

/// THE FAKE ENGINE. In a normal run it returns at once; run by [`engine_command`] it
/// serves the protocol and exits when its input ends (or when the script crashes it).
#[test]
fn fake_engine() {
    let Some(script) = std::env::args().find_map(|a| a.strip_prefix(ROLE).map(PathBuf::from))
    else {
        return;
    };
    let s: Value =
        serde_json::from_slice(&std::fs::read(&script).expect("the script")).expect("script json");
    let log = PathBuf::from(s["log"].as_str().expect("log"));
    let replies: Vec<Vec<u64>> = serde_json::from_value(s["replies"].clone()).expect("replies");
    let crash: Vec<usize> =
        serde_json::from_value(s.get("crash").cloned().unwrap_or(json!([]))).expect("crash");
    let append = |line: &str| {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .expect("log");
        writeln!(f, "{line}").expect("log write");
    };
    append("START");
    let mut out = std::io::stdout().lock();
    // start-up output before READY, as a real engine prints its load
    write!(out, "\nloading the fake engine\nREADY\n").expect("stdout");
    out.flush().expect("stdout");
    let stdin = std::io::stdin();
    for (n, line) in stdin.lock().lines().enumerate() {
        let line = line.expect("stdin");
        append(&line);
        let max_new: usize = line
            .split(' ')
            .nth(1)
            .and_then(|m| m.parse().ok())
            .expect("GEN <max_new>");
        let reply = &replies[n.min(replies.len() - 1)];
        for (i, id) in reply.iter().take(max_new).enumerate() {
            writeln!(out, "T {id}").expect("stdout");
            if i == 0 && crash.contains(&n) {
                out.flush().expect("stdout");
                std::process::exit(3);
            }
        }
        writeln!(out, "DONE").expect("stdout");
        out.flush().expect("stdout");
    }
    std::process::exit(0);
}

/// The command that starts a fake engine on `script`.
fn engine_command(script: &Path) -> Vec<String> {
    vec![
        std::env::current_exe()
            .expect("the test binary")
            .to_string_lossy()
            .to_string(),
        "tests::fake_engine".to_string(),
        "--exact".to_string(),
        "--nocapture".to_string(),
        "-q".to_string(),
        "--test-threads=1".to_string(),
        format!("{ROLE}{}", script.display()),
    ]
}

/// A byte-level tokenizer (one id per byte, no merges) with qwen's turn markers as
/// special tokens, saved in `dir`: every text round-trips exactly.
fn tokenizer_in(dir: &Path) -> (PathBuf, tokenizers::Tokenizer) {
    use tokenizers::models::bpe::{Vocab, BPE};
    use tokenizers::pre_tokenizers::byte_level::ByteLevel;
    let mut alphabet: Vec<char> = ByteLevel::alphabet().into_iter().collect();
    alphabet.sort_unstable();
    let vocab: Vocab = alphabet
        .iter()
        .enumerate()
        .map(|(i, c)| (c.to_string(), i as u32))
        .collect();
    let bpe = BPE::builder()
        .vocab_and_merges(vocab, Vec::new())
        .build()
        .expect("bpe");
    let mut tok = tokenizers::Tokenizer::new(bpe);
    tok.with_pre_tokenizer(Some(ByteLevel::default().add_prefix_space(false)));
    tok.with_decoder(Some(ByteLevel::default()));
    tok.add_special_tokens(&[
        tokenizers::AddedToken::from("<|im_start|>", true),
        tokenizers::AddedToken::from("<|im_end|>", true),
    ]);
    let path = dir.join("tokenizer.json");
    tok.save(&path, false).expect("save the tokenizer");
    (path, tok)
}

/// The ids of `text`.
fn ids(tok: &tokenizers::Tokenizer, text: &str) -> Vec<u32> {
    tok.encode(text, false).expect("encode").get_ids().to_vec()
}

/// A fake engine set up in `dir`: its script (`replies` as texts, `crash`: the requests
/// it exits on after one token), the log path and the tokenizer.
struct Fake {
    command: Vec<String>,
    log: PathBuf,
    tokenizer: PathBuf,
    tok: tokenizers::Tokenizer,
}

fn fake(dir: &Path, replies: &[&str], crash: &[usize]) -> Fake {
    let (tokenizer, tok) = tokenizer_in(dir);
    let log = dir.join("engine.log");
    let script = dir.join("script.json");
    let replies: Vec<Vec<u32>> = replies.iter().map(|r| ids(&tok, r)).collect();
    std::fs::write(
        &script,
        json!({"log": log, "replies": replies, "crash": crash}).to_string(),
    )
    .expect("script");
    Fake {
        command: engine_command(&script),
        log,
        tokenizer,
        tok,
    }
}

/// The engine's log lines.
fn log_of(f: &Fake) -> Vec<String> {
    std::fs::read_to_string(&f.log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// The request lines in the log.
fn requests(f: &Fake) -> Vec<String> {
    log_of(f)
        .into_iter()
        .filter(|l| l.starts_with("GEN "))
        .collect()
}

/// A provider over a fresh slot, with `extra` laid over the record.
fn provider_for(f: &Fake, slot: &Arc<tokio::sync::Mutex<Slot>>, extra: Value) -> Arc<dyn Provider> {
    let mut meta = Map::new();
    meta.insert("command".into(), json!(f.command));
    meta.insert("tokenizer".into(), json!(f.tokenizer));
    meta.insert("model".into(), json!(MODEL));
    meta.extend(extra.as_object().cloned().unwrap_or_default());
    let key: Arc<dyn KeySource> = Arc::new(fantastic_ai::credentials::ReadKey::new("", Ok(None)));
    build_provider_with(Arc::clone(slot), meta, key)
}

/// One pass's whole text, or its error.
async fn pass(p: &Arc<dyn Provider>, user: &str) -> Result<String, ProviderError> {
    let mut s = p
        .chat(&[json!({"role": "user", "content": user})], None)
        .await?;
    let mut out = String::new();
    while let Some(ev) = s.next().await {
        let ProviderEvent::Token(t) = ev?;
        out.push_str(&t);
    }
    Ok(out)
}

#[tokio::test]
async fn a_pass_sends_the_templated_prompt_ids_and_streams_the_raw_reply() {
    let tmp = TempDir::new().unwrap();
    let reply = "Hi <|im_end|> é";
    let f = fake(tmp.path(), &[reply], &[]);
    let slot = Arc::default();
    let p = provider_for(&f, &slot, json!({}));
    assert_eq!(
        pass(&p, "hello there").await.expect("a pass"),
        reply,
        "special tokens kept"
    );

    let reqs = requests(&f);
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    let words: Vec<&str> = reqs[0].split(' ').collect();
    assert_eq!(
        words[1],
        DEFAULT_PASS_TOKENS.to_string(),
        "no knob: the default bound"
    );
    let sent: Vec<u32> = words[2..]
        .iter()
        .map(|w| w.parse().expect("an id: no k=v without knobs"))
        .collect();
    let prompt = f.tok.decode(&sent, false).unwrap();
    let want = fantastic_ai::dialect::prompt::render(
        MODEL,
        None,
        &[json!({"role": "user", "content": "hello there"})],
    )
    .unwrap();
    assert_eq!(prompt, want, "the ids are the rendered prompt");
    assert!(
        sent.contains(&f.tok.token_to_id("<|im_start|>").unwrap()),
        "a turn marker is one special id"
    );

    let r = p.report();
    assert_eq!(r.prompt_tokens, Some(sent.len() as i64));
    assert_eq!(r.completion_tokens, Some(ids(&f.tok, reply).len() as i64));
    assert_eq!(r.stop_reason.as_deref(), Some("stop"));
}

#[tokio::test]
async fn the_providers_knobs_are_sent_as_pairs_and_the_bound_as_max_new() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["abcdef"], &[]);
    let slot = Arc::default();
    let knobs = json!({"temperature": 0.5, "top_k": 40, "seed": 7, "presence_penalty": 0.1, "max_tokens": 3});
    let p = provider_for(&f, &slot, knobs);
    assert_eq!(
        pass(&p, "go").await.unwrap(),
        "abc",
        "the engine stops at max_new"
    );
    assert_eq!(p.report().stop_reason.as_deref(), Some("max_tokens"));
    let req = &requests(&f)[0];
    assert!(
        req.starts_with("GEN 3 temperature=0.5 top_k=40 seed=7 "),
        "{req}"
    );
    assert!(
        !req.contains("presence_penalty"),
        "a knob outside SAMPLING is not sent: {req}"
    );

    // a side call's own bound wins over the chat's
    let mut s = p
        .chat(&[json!({"role": "user", "content": "go"})], Some(2))
        .await
        .unwrap();
    while s.next().await.is_some() {}
    assert!(requests(&f)[1].starts_with("GEN 2 "), "{:?}", requests(&f));
}

#[tokio::test]
async fn a_stop_string_ends_the_text_and_the_next_request_reads_the_rest_off() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["one STOP two", "three"], &[]);
    let slot = Arc::default();
    let p = provider_for(&f, &slot, json!({"stop": ["STOP"]}));
    assert_eq!(pass(&p, "a").await.unwrap(), "one ");
    assert_eq!(p.report().stop_reason.as_deref(), Some("stop"));
    // the first reply's tail (" two" and its DONE) is still in the pipe: read off, not streamed
    assert_eq!(pass(&p, "b").await.unwrap(), "three");
    assert_eq!(
        log_of(&f).iter().filter(|l| *l == "START").count(),
        1,
        "one engine for both"
    );
}

#[tokio::test]
async fn a_dropped_stream_leaves_its_reply_owed_to_the_next_request() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["first reply", "second"], &[]);
    let slot = Arc::default();
    let p = provider_for(&f, &slot, json!({}));
    let mut s = p
        .chat(&[json!({"role": "user", "content": "a"})], None)
        .await
        .unwrap();
    let ProviderEvent::Token(t) = s.next().await.unwrap().unwrap();
    assert_eq!(t, "f");
    drop(s); // a cancelled pass
    assert_eq!(pass(&p, "b").await.unwrap(), "second");
}

#[tokio::test]
async fn an_engine_that_exits_mid_reply_fails_the_pass_as_the_link() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["xy"], &[0]);
    let slot = Arc::default();
    let p = provider_for(&f, &slot, json!({}));
    let err = pass(&p, "a").await.unwrap_err();
    assert!(
        err.is_transient() && err.message.contains("exited mid-reply"),
        "{}",
        err.message
    );
    assert!(
        slot.lock().await.session.is_none(),
        "the dead engine is dropped"
    );
}

#[tokio::test]
async fn a_restarted_engine_serves_the_next_pass() {
    let tmp = TempDir::new().unwrap();
    // the first process crashes on its second request; the new one answers its first
    let f = fake(tmp.path(), &["ok", "xy"], &[1]);
    let slot = Arc::default();
    let p = provider_for(&f, &slot, json!({}));
    assert_eq!(pass(&p, "a").await.unwrap(), "ok");
    assert!(pass(&p, "b").await.is_err());
    assert_eq!(pass(&p, "c").await.unwrap(), "ok");
    assert_eq!(log_of(&f).iter().filter(|l| *l == "START").count(), 2);
}

#[tokio::test]
async fn a_changed_command_replaces_the_engine() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["one"], &[]);
    let slot = Arc::default();
    assert_eq!(
        pass(&provider_for(&f, &slot, json!({})), "a")
            .await
            .unwrap(),
        "one"
    );
    let mut other = f.command.clone();
    other.push("an-extra-filter".to_string());
    assert_eq!(
        pass(&provider_for(&f, &slot, json!({"command": other})), "b")
            .await
            .unwrap(),
        "one"
    );
    assert_eq!(log_of(&f).iter().filter(|l| *l == "START").count(), 2);
}

#[tokio::test]
async fn a_program_that_does_not_exist_is_refused_naming_it() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["x"], &[]);
    let slot = Arc::default();
    let missing = tmp
        .path()
        .join("no-such-engine")
        .to_string_lossy()
        .to_string();
    let p = provider_for(&f, &slot, json!({"command": [missing]}));
    let err = pass(&p, "a").await.unwrap_err();
    assert!(
        err.message.contains("did not start") && err.message.contains("no-such-engine"),
        "{}",
        err.message
    );
    assert_eq!(
        err.permanent_code(),
        Some(fantastic_kernel::refusal::NOT_FOUND)
    );
}

#[tokio::test]
async fn a_model_with_no_bundled_template_is_refused_before_the_engine() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["x"], &[]);
    let slot = Arc::default();
    let p = provider_for(&f, &slot, json!({"model": "some-unknown-model"}));
    let err = pass(&p, "a").await.unwrap_err();
    assert!(err.message.contains("no chat template"), "{}", err.message);
    assert!(log_of(&f).is_empty(), "no engine was started");
}

#[tokio::test]
async fn a_missing_field_is_named() {
    for (field, extra) in [
        ("command", json!({"command": []})),
        ("tokenizer", json!({"tokenizer": ""})),
        ("model", json!({"model": null})),
    ] {
        let tmp = TempDir::new().unwrap();
        let f = fake(tmp.path(), &["x"], &[]);
        let p = provider_for(&f, &Arc::default(), extra);
        let err = pass(&p, "a").await.unwrap_err();
        assert!(
            err.message.contains(&format!("`{field}` is required")),
            "{field}: {}",
            err.message
        );
    }
}

#[tokio::test]
async fn an_unreadable_tokenizer_is_refused_naming_it() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["x"], &[]);
    let bad = tmp.path().join("missing.json");
    let p = provider_for(&f, &Arc::default(), json!({"tokenizer": bad}));
    let err = pass(&p, "a").await.unwrap_err();
    assert!(err.message.contains("missing.json"), "{}", err.message);
}

// ── through the kernel ──────────────────────────────────────────────

/// A kernel with a file agent, a memory store and a stdio backend over `f`.
async fn mk_kernel(tmp: &TempDir, f: &Fake) -> (Arc<Kernel>, AgentId) {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel.bundles.register(
        fantastic_ai_core::chat_bundle::HANDLER_MODULE,
        fantastic_ai_core::chat_bundle::AiChatBundle,
    );
    kernel.bundles.register(HANDLER_MODULE, StdioBackendBundle);
    kernel
        .bundles
        .register("file_bridge.tools", fantastic_file::FileBundle::default());
    kernel.bundles.register(
        fantastic_ram_store::HANDLER_MODULE,
        fantastic_ram_store::RamStoreBundle::default(),
    );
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
    kernel.set_root(Arc::clone(&root));
    let backend_id = "sb_test";
    let file_id = "ff_sb_test";
    let _ = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
        AgentId::from("kernel_state"),
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "file_bridge.tools", "allow": ["."],
               "id": file_id, "root": tmp.path().join(".fantastic").to_string_lossy()}),
    )])
    .await;
    let memory = fantastic_ram_store::test_support::memory_meta(
        &kernel,
        backend_id,
        json!({ file_id: {"call": ["*"]}, "cli": {"call": ["*"]} }),
    )
    .await;
    let mut create = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
                            "id": backend_id, "command": f.command, "tokenizer": f.tokenizer, "model": MODEL});
    for (k, v) in memory {
        create[k] = v;
    }
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from("kernel_state"), create)],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    (kernel, AgentId::from(backend_id))
}

/// [`fantastic_ai_core::pair_chat`], plus the chat's line on the test memory store.
async fn pair_chat(kernel: &Arc<Kernel>, provider: &AgentId) -> AgentId {
    let chat = fantastic_ai_core::pair_chat(kernel, provider).await;
    fantastic_kernel::test_support::grant(
        kernel,
        chat.as_str(),
        fantastic_ram_store::test_support::MEMORY,
        json!({"call": ["*"]}),
    );
    chat
}

/// The chat's newest assistant row.
async fn last_answer(kernel: &Arc<Kernel>, chat: &AgentId) -> String {
    let r = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(chat.clone(), json!({"type": "rows"}))],
    )
    .await
    .remove(0)
    .result;
    r["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .rev()
        .find(|r| r["role"] == "assistant")
        .and_then(|r| r["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_completes_through_the_engine_and_reads_its_native_call() {
    let tmp = TempDir::new().unwrap();
    // qwen3's own call form: the pass ends on the model's `stop`
    let call = fantastic_ai::dialect::Call {
        name: "stop".into(),
        arguments: json!({"reason": "nothing to do"}),
    };
    let answer = format!(
        "Hello{}",
        fantastic_ai::dialect::by_id("qwen3")
            .write(fantastic_ai::dialect::Say::Calls(&[call]))
            .expect("writes")
    );
    let f = fake(tmp.path(), &[&answer], &[]);
    let (kernel, backend) = mk_kernel(&tmp, &f).await;
    let chat = pair_chat(&kernel, &backend).await;
    let ack = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            chat.clone(),
            json!({"type": "send", "text": "hi", "client_id": "c"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(ack["accepted"], json!(true), "{ack}");
    assert!(
        fantastic_ai::state::settle(&kernel, Duration::from_secs(20)).await,
        "the agents never went quiet"
    );
    let last = last_answer(&kernel, &chat).await;
    assert!(last.starts_with("Hello"), "{last:?}");
    assert_eq!(requests(&f).len(), 1, "one pass: the stop call ends it");
}

#[tokio::test]
async fn reflect_names_the_engine_and_that_effort_is_ignored() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["x"], &[]);
    let (kernel, backend) = mk_kernel(&tmp, &f).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(backend, json!({"type": "reflect"}))],
    )
    .await
    .remove(0)
    .result;
    assert_eq!(r["sentence"], MAN);
    assert_eq!(r["command"], json!(f.command));
    assert_eq!(r["tokenizer"], json!(f.tokenizer));
    assert_eq!(r["effort"], effort_ignored());
    assert_eq!(r["model"], MODEL);
}

#[tokio::test]
async fn a_record_without_a_command_is_refused_at_the_write() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["x"], &[]);
    let (kernel, backend) = mk_kernel(&tmp, &f).await;
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": backend.as_str(), "command": []}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_some(), "an empty command is refused: {r}");
}

#[tokio::test]
async fn deleting_the_agent_drops_its_engine() {
    let tmp = TempDir::new().unwrap();
    let f = fake(tmp.path(), &["x"], &[]);
    let (kernel, backend) = mk_kernel(&tmp, &f).await;
    let slot = slot_of(&kernel, &backend);
    let p = provider_for(&f, &slot, json!({}));
    assert_eq!(pass(&p, "a").await.unwrap(), "x");
    assert!(slot.lock().await.session.is_some(), "the engine is kept");
    drop((p, slot));
    let _ = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "delete_agent", "id": backend.as_str()}),
        )],
    )
    .await;
    assert!(
        !shared(&kernel)
            .slots
            .lock()
            .unwrap()
            .contains_key(backend.as_str()),
        "the slot (and with it the engine) is gone"
    );
}

/// The provider's view for the page: the one every backend ships, told what this one needs.
#[test]
fn renderer_is_declared() {
    let source = fantastic_kernel::bundle::Handler::renderer(
        &crate::StdioBackendBundle,
        &serde_json::Map::new(),
    )
    .expect("a renderer");
    assert!(
        source.contains("export function providerShape("),
        "{source}"
    );
    assert!(source
        .ends_with("export const mount = mountWith([\"command\",\"tokenizer\",\"model\"]);\n"));
}
