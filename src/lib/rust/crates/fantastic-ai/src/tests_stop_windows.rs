//! A stop, a pause, a forced message or the kernel's own stop that lands while a pass is
//! reading or writing its rows (#1318). The store here holds the call a test names until the
//! test lets it go, so each window is entered exactly.

use super::*;
use fantastic_kernel::test_support::send_settled;
use fantastic_ram_store::verbs::Call as StoreCall;
use fantastic_ram_store::RamStoreBundle;
use std::sync::Mutex;

const DONE: &str = r#"finished"#;

type Wanted = fn(&StoreCall) -> bool;

/// One call the store holds: `reached` once it is there, answered after `open`.
struct Held {
    wanted: Wanted,
    refuse: bool,
    /// The store does the call first and holds only its answer.
    done: bool,
    reached: tokio::sync::Notify,
    open: tokio::sync::Notify,
}

/// The calls the store will hold, each once.
#[derive(Default)]
struct Holds(Mutex<Vec<Arc<Held>>>);

impl Holds {
    fn add(&self, wanted: Wanted, refuse: bool, done: bool) -> Arc<Held> {
        let held = Arc::new(Held {
            wanted,
            refuse,
            done,
            reached: tokio::sync::Notify::new(),
            open: tokio::sync::Notify::new(),
        });
        self.0.lock().unwrap().push(Arc::clone(&held));
        held
    }

    /// The next call `wanted` picks is held.
    fn next(&self, wanted: Wanted) -> Arc<Held> {
        self.add(wanted, false, false)
    }

    /// The next call `wanted` picks is done, and its answer is held.
    fn answer_of(&self, wanted: Wanted) -> Arc<Held> {
        self.add(wanted, false, true)
    }

    /// The next call `wanted` picks is refused.
    fn refuse(&self, wanted: Wanted) {
        self.add(wanted, true, false).open.notify_one();
    }
}

impl Held {
    async fn reached(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.reached.notified())
            .await
            .expect("the held store call was never made");
    }
}

/// The RAM store behind [`Holds`].
struct HeldStore(RamStoreBundle, Arc<Holds>);

#[async_trait]
impl Handler for HeldStore {
    type Call = StoreCall;
    fn name(&self) -> &str {
        Handler::name(&self.0)
    }
    fn man(&self) -> &'static str {
        Handler::man(&self.0)
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        Handler::verbs(&self.0)
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        Handler::record(&self.0)
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        let held = {
            let mut holds = self.1 .0.lock().unwrap();
            let at = holds.iter().position(|h| (h.wanted)(&call));
            at.map(|i| holds.remove(i))
        };
        if let Some(h) = held {
            if h.done {
                let answer = Handler::handle(&self.0, agent_id, call, kernel).await;
                h.reached.notify_one();
                h.open.notified().await;
                return answer;
            }
            h.reached.notify_one();
            h.open.notified().await;
            if h.refuse {
                return Err("the store is full".into());
            }
        }
        Handler::handle(&self.0, agent_id, call, kernel).await
    }
}

/// Whether `call` writes a row whose field `key` is `value`.
fn writes(call: &StoreCall, key: &str, value: &str) -> bool {
    matches!(call, StoreCall::Append(a) if a.rows.iter().any(|r| r.rest.get(key) == Some(&json!(value))))
}

fn an_answer(call: &StoreCall) -> bool {
    writes(call, "role", "assistant")
}

fn a_stopped_row(call: &StoreCall) -> bool {
    writes(call, "kind", "stopped")
}

fn an_error_row(call: &StoreCall) -> bool {
    writes(call, "kind", "error")
}

fn a_pause_row(call: &StoreCall) -> bool {
    writes(call, "kind", "pause")
}

fn a_read(call: &StoreCall) -> bool {
    matches!(call, StoreCall::Read(_))
}

/// Whether `call` is a page of the boot's read of the chat's questions.
fn a_question_page(call: &StoreCall) -> bool {
    matches!(call, StoreCall::Read(r) if r.limit == Some(256))
}

async fn world(tmp: &TempDir, tag: &str) -> (Arc<Kernel>, AgentId, Arc<Holds>) {
    let holds = Arc::new(Holds::default());
    let store = HeldStore(RamStoreBundle::default(), Arc::clone(&holds));
    let kernel = base_kernel(tmp, |k| {
        k.bundles
            .register(fantastic_ram_store::HANDLER_MODULE, store);
    })
    .await;
    let id = id_for(tmp, tag);
    let file = format!("ff_{id}");
    add_file_bridge(&kernel, &file, &tmp.path().join(".fantastic")).await;
    let agent = add_backend(&kernel, &id, &file).await;
    (kernel, agent, holds)
}

async fn op(kernel: &Arc<Kernel>, agent: &AgentId, payload: Value) -> Value {
    send_settled(kernel, vec![Item::new(agent.clone(), payload)])
        .await
        .remove(0)
        .result
}

async fn say(kernel: &Arc<Kernel>, agent: &AgentId, text: &str) {
    let r = op(
        kernel,
        agent,
        json!({"type": "send", "text": text, "client_id": "t"}),
    )
    .await;
    // a paused agent holds it, any other accepts it
    let taken = r["accepted"] == json!(true) || r["paused"] == json!(true);
    assert!(taken, "{r}");
}

/// No pass of `agent` runs (it may hold messages, so it is not quiet).
async fn until_idle(kernel: &Arc<Kernel>, agent: &AgentId) {
    until_life(kernel, "no pass", agent, |l| !l.running && l.open == 0).await;
}

/// `agent`'s memory holds a row with `key` = `value`: a write no pass waits for landed.
async fn until_stored(kernel: &Arc<Kernel>, agent: &AgentId, key: &str, value: &str) {
    for _ in 0..1000 {
        let head = crate::memory::cached_head(agent, kernel).unwrap_or_default();
        if head.iter().any(|r| r[key] == value) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("no row with {key} = {value}");
}

/// The stored rows of `agent` with `key` = `value`.
async fn rows_with(kernel: &Arc<Kernel>, agent: &AgentId, key: &str, value: &str) -> Vec<Value> {
    let rows = history_of(kernel, agent).await.expect("the history reads");
    rows.into_iter().filter(|r| r[key] == value).collect()
}

/// An answer that calls `peer`.
fn calls(peer: &AgentId) -> String {
    let payload = json!({"type": "send", "text": "work", "client_id": "t"});
    call_envelope(peer.as_str(), payload, Some("self"))
}

/// A stop while the answer row is being written: the row stays, once, the notice names the
/// call that did not go out, and it does not go out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_the_answer_is_stored_sends_none_of_its_calls() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_answer").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let _sa = script(
        &a,
        vec![pass(format!("on it {}", calls(&b)))],
        Duration::ZERO,
    );
    let sb = script(&b, vec![pass(DONE)], Duration::ZERO);
    let answer = holds.next(an_answer);
    say(&kernel, &a, "go").await;
    answer.reached().await;
    let r = op(&kernel, &a, json!({"type": "stop"})).await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    answer.open.notify_one();
    until_stored(&kernel, &a, "role", "assistant").await;
    assert!(settle(&kernel).await, "the agents never went quiet");
    assert_eq!(sb.passes_served(), 0, "a call of the stopped answer ran");
    let answers = rows_with(&kernel, &a, "role", "assistant").await;
    assert_eq!(answers.len(), 1, "the answer is stored once: {answers:?}");
    let stopped = rows_with(&kernel, &a, "kind", "stopped").await;
    assert_eq!(stopped[0]["parent"], answers[0]["id"]);
    let said = stopped[0]["content"].as_str().unwrap();
    assert!(
        said.contains(b.as_str()),
        "the unsent call is named: {said}"
    );
}

/// A forced message in the same window finds a finished answer: it is not marked as cut, its
/// call goes out, and the message is read next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forced_send_while_the_answer_is_stored_cuts_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_force").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let first = pass(format!("on it {}", calls(&b)));
    let sa = script(&a, vec![first, pass(DONE)], Duration::ZERO);
    let sb = script(&b, vec![pass(DONE)], Duration::ZERO);
    let answer = holds.next(an_answer);
    say(&kernel, &a, "go").await;
    answer.reached().await;
    let forced = json!({"type": "send", "text": "and this", "client_id": "t", "force": true});
    let r = op(&kernel, &a, forced).await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    answer.open.notify_one();
    assert!(settle(&kernel).await, "the agents never went quiet");
    assert_eq!(sb.passes_served(), 1, "the finished answer's call went out");
    assert!(sa.request(1).contains("and this"), "the message is read");
    let rows = history_of(&kernel, &a).await.unwrap();
    let cut = rows
        .iter()
        .filter_map(|r| r["content"].as_str())
        .any(|c| c.contains("cut off by a new message"));
    assert!(!cut, "a finished answer is not cut: {rows:?}");
}

/// A pass that gives up while the next one is starting does not take the next one's entry:
/// that pass and the message after it are both read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_that_gives_up_after_a_stop_leaves_the_next_pass_alone() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_giveup").await;
    let s = script(
        &a,
        vec![vec![ScriptEvent::HttpFail(404)], pass(DONE), pass(DONE)],
        Duration::ZERO,
    );
    let error = holds.next(an_error_row);
    say(&kernel, &a, "one").await;
    error.reached().await;
    let r = op(&kernel, &a, json!({"type": "stop"})).await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    // the next pass is at its second read, its entry set, while the first one gives up
    holds.next(a_read).open.notify_one();
    let gate = holds.next(a_read);
    say(&kernel, &a, "two").await;
    gate.reached().await;
    error.open.notify_one();
    until_stored(&kernel, &a, "kind", "error").await;
    // what the first pass does after its row; nothing tells when it is over
    tokio::time::sleep(Duration::from_millis(50)).await;
    gate.open.notify_one();
    assert!(
        settle(&kernel).await,
        "the agent counts as running for good"
    );
    say(&kernel, &a, "three").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 3);
}

/// A stop while a pass still reads its history ends that pass: the model is not asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_passes_first_read_ends_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_read").await;
    let s = script(&a, vec![pass(DONE)], Duration::ZERO);
    let read = holds.next(a_read);
    say(&kernel, &a, "go").await;
    read.reached().await;
    let r = op(&kernel, &a, json!({"type": "stop"})).await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    read.open.notify_one();
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 0, "the stopped pass asked the model");
}

/// A pause in the same window: the model is not asked, the message no request carried is
/// held, and the resume reads it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_during_a_passes_first_read_holds_its_message() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_pause").await;
    let s = script(&a, vec![pass(DONE)], Duration::ZERO);
    let read = holds.next(a_read);
    say(&kernel, &a, "go").await;
    read.reached().await;
    // the pause reads the head too: its own read is let through
    let r = op(&kernel, &a, json!({"type": "pause"})).await;
    assert_eq!(r, json!({"paused": true, "held": 1}));
    read.open.notify_one();
    until_idle(&kernel, &a).await;
    assert_eq!(s.passes_served(), 0, "the paused pass asked the model");
    let r = op(&kernel, &a, json!({"type": "resume"})).await;
    assert_eq!(r, json!({"resumed": true, "released": 1}));
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "one pass reads the held message");
}

/// A message that arrives while a pause writes the stopped pass's row starts no pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_during_a_pauses_writes_is_held() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_pausing").await;
    let s = script(&a, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    let _held = s.hold_next();
    say(&kernel, &a, "one").await;
    assert!(until_passes(&s, 1).await, "the pass never asked");
    let row = holds.next(a_stopped_row);
    let (k, me) = (Arc::clone(&kernel), a.clone());
    let pause = tokio::spawn(async move { op(&k, &me, json!({"type": "pause"})).await });
    row.reached().await;
    say(&kernel, &a, "two").await;
    row.open.notify_one();
    let r = pause.await.unwrap();
    assert_eq!(r, json!({"paused": true, "held": 1}));
    until_idle(&kernel, &a).await;
    assert_eq!(s.passes_served(), 1, "a pass ran on a paused agent");
}

/// A pause whose row the store refused still holds the agent, and the resume releases it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_with_no_row_is_resumed() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_norow").await;
    let s = script(&a, vec![pass(DONE)], Duration::ZERO);
    holds.refuse(a_pause_row);
    let r = op(&kernel, &a, json!({"type": "pause"})).await;
    assert!(r.get("error").is_some(), "{r}");
    say(&kernel, &a, "go").await;
    let r = op(&kernel, &a, json!({"type": "resume"})).await;
    assert_eq!(r, json!({"resumed": true, "released": 1}));
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1);
}

/// A clear of a paused chat keeps the pause in the new thread: a boot reads it there, and
/// the resume releases the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_agent_is_still_paused_after_a_clear() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, _) = world(&tmp, "sw_clear").await;
    let s = script(&a, vec![pass(DONE)], Duration::ZERO);
    op(&kernel, &a, json!({"type": "pause", "reason": "lunch"})).await;
    // a pause row has no role: the head holds it, the conversation does not
    let paused = || {
        let head = crate::memory::cached_head(&a, &kernel).expect("a head");
        let row = head.into_iter().rev().find(|r| r["kind"] == "pause");
        row.expect("a pause row")
    };
    let was = paused();
    let r = op(&kernel, &a, json!({"type": "context_clear"})).await;
    assert!(r.get("error").is_none(), "{r}");
    let now = paused();
    op(&kernel, &a, json!({"type": "boot"})).await;
    say(&kernel, &a, "go").await;
    until_idle(&kernel, &a).await;
    assert_eq!(s.passes_served(), 0, "the boot lost the pause");
    for key in ["paused_since", "reason"] {
        assert_eq!(now[key], was[key], "{key}");
    }
    let r = op(&kernel, &a, json!({"type": "resume"})).await;
    assert_eq!(r["resumed"], json!(true), "{r}");
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert!(s.passes_served() > 0, "the resume released nothing");
}

/// THE KERNEL STOPS with a call of the agent and another agent's pass in flight: the call's
/// reply is stored in the chat that made it, and the cut pass leaves no row that would say
/// its message was read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kernel_stop_keeps_a_calls_reply_and_leaves_a_cut_passes_message_unread() {
    let tmp = TempDir::new().unwrap();
    let kernel = base_kernel(&tmp, |k| k.bundles.register("sleeper.tools", Sleeper)).await;
    let id = id_for(&tmp, "sw_drain");
    let file = format!("ff_{id}");
    add_file_bridge(&kernel, &file, &tmp.path().join(".fantastic")).await;
    let a = add_backend(&kernel, &id, &file).await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let slow = json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "sleeper.tools", "id": "slow"});
    op(&kernel, &AgentId::from("kernel_state"), slow).await;
    let line = json!({"call": ["*"]});
    let can =
        json!({"$parent": line, file.as_str(): line, "cli": line, MEMORY: line, "slow": line});
    let grant = json!({"type": "update_agent", "id": a.as_str(), "can": can});
    op(&kernel, &AgentId::from("kernel_state"), grant).await;
    let work = json!({"type": "send", "text": "work", "ms": 3_600_000});
    let _sa = script(
        &a,
        vec![pass(call_envelope("slow", work, Some("self")))],
        Duration::ZERO,
    );
    let sb = script(&b, vec![pass(DONE)], Duration::ZERO);
    let _held = sb.hold_next();
    say(&kernel, &a, "go").await;
    until_life(&kernel, "the call to be out", &a, |l| {
        l.open > 0 && !l.running
    })
    .await;
    say(&kernel, &b, "a question").await;
    assert!(until_passes(&sb, 1).await, "the peer's pass never asked");
    kernel.shutdown_within(Duration::from_millis(50)).await;
    // the head holds what the store took
    let head = crate::memory::cached_head(&a, &kernel).expect("a head");
    let told = head
        .iter()
        .filter_map(|r| r["content"].as_str())
        .any(|c| c.starts_with("[reply to ") && c.contains("slow send"));
    assert!(told, "the call's outcome is not in the chat: {head:?}");
    let head = crate::memory::cached_head(&b, &kernel).expect("a head");
    assert_eq!(
        head.last().unwrap()["content"]
            .as_str()
            .map(|c| c.contains("a question")),
        Some(true),
        "a row closed the message no answer came to: {head:?}"
    );
}

fn a_reply(call: &StoreCall) -> bool {
    matches!(call, StoreCall::Append(a) if a.rows.iter().any(|r| {
        r.rest.get("role") == Some(&json!("user"))
            && r.rest["content"].as_str().is_some_and(|c| c.starts_with("[reply to "))
    }))
}

/// The store refuses a finished answer once, then the reply to its call once: each is
/// written when the store takes rows again, the call goes out once and the model reads what
/// it brought.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_and_a_reply_the_store_refused_are_stored_once_it_takes_rows() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_full").await;
    let mut patch = Map::new();
    patch.insert("memory_store_id".to_string(), json!(MEMORY));
    fantastic_kernel::test_support::update(&kernel, &kernel.root().unwrap().id, patch);
    assert_eq!(kernel.start(false).await["started"], json!(true));
    let read = json!({"type": "read", "path": "alpha.txt"});
    let call = call_envelope("no_such_agent", read, Some("self"));
    let s = script(&a, vec![pass(call), pass(DONE)], Duration::ZERO);
    holds.refuse(an_answer);
    holds.refuse(a_reply);
    say(&kernel, &a, "go").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert!(holds.0.lock().unwrap().is_empty(), "both were refused");
    assert_eq!(s.passes_served(), 2, "the reply woke the next pass");
    assert!(s.request(1).contains("[reply to "), "{}", s.request(1));
    let answers = rows_with(&kernel, &a, "role", "assistant").await;
    assert_eq!(answers.len(), 2, "{answers:?}");
}

/// The store is slow with the first of three replies (#1519): the other two wait behind it, and
/// all three are read once it is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replies_behind_a_slow_write_are_all_read() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_slow").await;
    let three: String = (0..3)
        .map(|i| call_envelope(&format!("nobody_{i}"), json!({"type": "read"}), None))
        .collect();
    let passes = vec![pass(three), pass(DONE), pass(DONE), pass(DONE)];
    let s = script(&a, passes, Duration::ZERO);
    let slow = holds.next(a_reply);
    say(&kernel, &a, "go").await;
    slow.reached().await;
    assert_eq!(s.passes_served(), 1, "nothing is stored yet");
    slow.open.notify_one();
    assert!(settle(&kernel).await, "the agent never went quiet");
    let last = s.request(s.passes_served() - 1);
    for i in 0..3 {
        let reply = format!("nobody_{i} read");
        assert_eq!(last.matches(&reply).count(), 1, "{reply}: {last}");
    }
}

/// The store refuses the end of a job of the chat once (#1519): the end is written when the store
/// takes rows again, and wakes the chat, which waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_jobs_end_the_store_refused_is_stored_once_it_takes_rows() {
    fn an_end(call: &StoreCall) -> bool {
        matches!(call, StoreCall::Append(a) if a.rows.iter().any(|r| {
            let text = r.rest.get("content").and_then(Value::as_str);
            text.is_some_and(|c| c.starts_with("[exec job 7 ended]"))
        }))
    }
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_job_end").await;
    let mut patch = Map::new();
    patch.insert("memory_store_id".to_string(), json!(MEMORY));
    fantastic_kernel::test_support::update(&kernel, &kernel.root().unwrap().id, patch);
    assert_eq!(kernel.start(false).await["started"], json!(true));
    let s = script(&a, vec![pass(DONE)], Duration::ZERO);
    holds.refuse(an_end);
    let end = json!({"type": "send", "text": "[exec job 7 ended] {}", "client_id": "box"});
    // as the exec agent sends it: the chat's own call
    let r = fantastic_kernel::test_support::as_agent(
        a.clone(),
        fantastic_kernel::test_support::settled(&kernel, vec![Item::new(a.clone(), end)]),
    )
    .await
    .remove(0)
    .result;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert!(holds.0.lock().unwrap().is_empty(), "it was refused once");
    assert_eq!(s.passes_served(), 1, "the chat waits for ever: {r}");
    assert!(s.request(0).contains("[exec job 7 ended]"));
    assert_eq!(r["accepted"], json!(true), "{r}");
}

/// A message comes while a boot reads the store, and the store refuses that read (#1519): the boot
/// is refused, the message is read all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_came_during_a_refused_boot_is_read() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_boot_no").await;
    let s = script(&a, vec![pass(DONE)], Duration::ZERO);
    let read = holds.add(a_read, true, false);
    let boot = tokio::spawn({
        let (k, a) = (Arc::clone(&kernel), a.clone());
        async move { op(&k, &a, json!({"type": "boot"})).await }
    });
    read.reached().await;
    say(&kernel, &a, "are you there").await;
    read.open.notify_one();
    let r = boot.await.unwrap();
    assert!(r.get("error").is_some(), "{r}");
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "the message waits for ever");
    assert!(s.request(0).contains("are you there"));
}

/// What `restore_unread` puts back over `rows`, as places in `rows`.
async fn unread_after(tag: &str, rows: &[(Value, Option<usize>)]) -> Vec<usize> {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, tag).await;
    let mut ids = Vec::new();
    for (row, parent) in rows {
        let mut row = row.clone();
        row["parent"] = json!(parent.map(|p| ids[p]));
        ids.push(put_row(&kernel, &a, row).await);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (k, me) = (Arc::clone(&kernel), a.clone());
    fantastic_kernel::test_support::as_agent(a.clone(), async move {
        crate::life::restore_unread(&k, &me, tx, |tx, r| async move {
            let _ = tx.send(r.map(|_| ()));
        })
        .await;
    })
    .await;
    rx.await.unwrap().expect("the store reads");
    let state = crate::state::state_for(&kernel, &a);
    let life = state.life.lock().unwrap();
    life.unread
        .iter()
        .map(|u| ids.iter().position(|id| *id == u.row_id).unwrap())
        .collect()
}

/// At a boot a message that came in while the last ended pass worked is unread: that pass's
/// answer, error or stopped row was written after it and names what the pass read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_finds_the_messages_a_later_row_of_an_older_pass_hides() {
    let user = |text: &str| json!({"role": "user", "content": text});
    let of = |kind: &str| json!({"role": "user", "kind": kind, "content": kind});
    let said = json!({"role": "assistant", "content": "so far"});
    let ends = [
        vec![(said.clone(), Some(0))],
        vec![(of("error"), Some(0))],
        vec![(of("stopped"), Some(0))],
        // a stopped pass that had said something: the notice stands under that row
        vec![(said, Some(0)), (of("stopped"), Some(3))],
    ];
    for (i, end) in ends.into_iter().enumerate() {
        let mut rows = vec![
            (user("read"), None),
            (of("recall"), None),
            (user("came in meanwhile"), None),
        ];
        rows.extend(end);
        assert_eq!(unread_after(&format!("sw_boot{i}"), &rows).await, [2]);
    }
}

fn a_notice(call: &StoreCall) -> bool {
    writes(call, "kind", "notice")
}

/// The rows a boot of `agent` finds unread, by their text.
async fn unread_at_boot(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<String> {
    op(kernel, agent, json!({"type": "boot"})).await;
    let state = crate::state::state_for(kernel, agent);
    let life = state.life.lock().unwrap();
    life.unread.iter().map(|u| u.text.clone()).collect()
}

/// A pass ended right after it stored a notice of its own: a boot finds the message that came
/// in while the pass worked, never that notice, and wakes nobody for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_does_not_wake_on_a_notice_of_the_ended_pass() {
    let tmp = TempDir::new().unwrap();
    // the link retry's notice, its pass paused before it reads again
    let (kernel, a, holds) = world(&tmp, "sw_retry").await;
    let id = a.as_str();
    let retries = json!({"type": "update_agent", "id": id, "transport_retries": 1});
    op(&kernel, &AgentId::from("kernel_state"), retries).await;
    let fail = vec![ScriptEvent::HttpFail(503)];
    let s = script(&a, vec![fail], Duration::ZERO);
    let gate = s.hold_next();
    say(&kernel, &a, "go").await;
    assert!(until_passes(&s, 1).await, "the pass never asked");
    say(&kernel, &a, "came in meanwhile").await;
    let again = holds.next(a_read);
    gate.notify_one();
    again.reached().await;
    let r = op(&kernel, &a, json!({"type": "pause"})).await;
    assert_eq!(r, json!({"paused": true, "held": 1}));
    again.open.notify_one();
    assert_eq!(rows_with(&kernel, &a, "kind", "notice").await.len(), 1);
    let unread = unread_at_boot(&kernel, &a).await;
    assert_eq!(unread.len(), 1, "{unread:?}");
    assert!(unread[0].contains("came in meanwhile"), "{unread:?}");

    // the wake notice over a message that came in before the last answer, its pass stopped
    // while that notice is written
    let (kernel, a, holds) = world(&tmp, "sw_wake").await;
    let s = script(&a, vec![pass(DONE)], Duration::ZERO);
    let gate = s.hold_next();
    say(&kernel, &a, "go").await;
    assert!(until_passes(&s, 1).await, "the pass never asked");
    say(&kernel, &a, "came in meanwhile").await;
    let notice = holds.next(a_notice);
    gate.notify_one();
    notice.reached().await;
    let r = op(&kernel, &a, json!({"type": "stop"})).await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    notice.open.notify_one();
    until_stored(&kernel, &a, "kind", "notice").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    op(&kernel, &a, json!({"type": "boot"})).await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(s.passes_served(), 1, "the boot woke the stopped agent");
}

/// A read of the rows after the newest one that crosses a drop of the cached history does
/// not leave the agent with those rows alone (#1319).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_that_crosses_a_forgotten_head_loses_no_history() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_head").await;
    let s = script(&a, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    say(&kernel, &a, "FIRST WORDS").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    let read = holds.next(a_read);
    let (k, me) = (Arc::clone(&kernel), a.clone());
    let reading = tokio::spawn(async move { history_of(&k, &me).await });
    read.reached().await;
    crate::memory::forget_head(&a, &kernel);
    read.open.notify_one();
    let rows = reading.await.unwrap().unwrap();
    assert!(
        rows.iter().any(|r| r["content"] == "FIRST WORDS"),
        "the read itself is short: {rows:?}"
    );
    say(&kernel, &a, "and then").await;
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert!(
        s.request(1).contains("FIRST WORDS"),
        "the history is gone: {}",
        s.request(1)
    );
}

/// A message that comes while a `context_clear` writes its row is the old thread's, and so is
/// the pass it wakes (#1319): the pass ends with it and answers nothing in the new thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_woken_while_a_clear_is_written_ends_with_the_old_thread() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_clear").await;
    let s = script(&a, vec![pass("Noted."), pass(DONE)], Duration::ZERO);
    let gate = s.hold_next();
    let clear = holds.next(|c| writes(c, "kind", "clear"));
    let (k, me) = (Arc::clone(&kernel), a.clone());
    let clearing = tokio::spawn(async move { op(&k, &me, json!({"type": "context_clear"})).await });
    clear.reached().await;
    say(&kernel, &a, "the old task").await;
    assert!(until_passes(&s, 1).await, "the pass never asked");
    clear.open.notify_one();
    let r = clearing.await.unwrap();
    assert!(r.get("cleared").is_some(), "{r}");
    gate.notify_one();
    assert!(settle(&kernel).await, "the agent never went quiet");
    let rows = history_of(&kernel, &a).await.unwrap();
    assert!(
        !rows.iter().any(|r| r["content"] == "Noted."),
        "the old thread's answer is in the new one: {rows:?}"
    );
}

/// A `context_recall` beside a pass is refused, as a `context_fold` is; one of a paused agent
/// keeps the reply it holds unread whole in the view it writes (#1318).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recall_moves_no_view_under_a_pass_and_cuts_no_unread_reply() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, _) = world(&tmp, "sw_recall").await;
    let s = script(&a, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    let gate = s.hold_next();
    say(&kernel, &a, "one").await;
    assert!(until_passes(&s, 1).await, "the pass never asked");
    let recall = json!({"type": "context_recall", "dry": true});
    let beside = op(&kernel, &a, recall.clone()).await;
    gate.notify_one();
    assert!(settle(&kernel).await, "the agent never went quiet");
    op(&kernel, &a, json!({"type": "pause"})).await;
    let reply = "[reply to 1 · notes read · \"notes\"]\nheld back";
    say(&kernel, &a, reply).await;
    let paused = op(&kernel, &a, recall).await;
    assert!(paused["kept"].as_i64() > Some(0), "{paused}");
    let held = rows_with(&kernel, &a, "content", reply).await;
    let view = crate::memory::cached_view(&a, &kernel).expect("a view");
    let mut listed = view["ids"].as_array().unwrap().iter();
    let res = listed
        .rfind(|e| e["id"] == held[0]["id"])
        .map(|e| &e["res"]);
    let seen = (&beside["reason"], res);
    assert_eq!(seen, (&json!("locked"), Some(&json!("full"))));
}

/// A message that arrives while a forced one still cuts the reply starts no pass of its own:
/// one pass reads both once the cut is written (#1318).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_during_a_cut_is_read_with_the_forced_one() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_cut").await;
    let going = vec![ScriptEvent::Token("half".to_string()), ScriptEvent::Hang];
    let s = script(&a, vec![going, pass(DONE), pass(DONE)], Duration::ZERO);
    say(&kernel, &a, "one").await;
    let st = crate::state::state_for(&kernel, &a);
    let written = || {
        let cur = st.current_meta.lock().unwrap();
        cur.as_ref().is_some_and(|c| c.text_so_far == "half")
    };
    while !written() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let cut = holds.next(an_answer);
    let (k, me) = (Arc::clone(&kernel), a.clone());
    let forced = json!({"type": "send", "text": "forced", "client_id": "t", "force": true});
    let forcing = tokio::spawn(async move { op(&k, &me, forced).await });
    cut.reached().await;
    say(&kernel, &a, "meanwhile").await;
    // time for a pass that must not start to ask the model
    tokio::time::sleep(Duration::from_millis(200)).await;
    cut.open.notify_one();
    let r = forcing.await.unwrap();
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(
        s.passes_served(),
        2,
        "the forced message was answered twice"
    );
    let next = s.request(1);
    assert!(
        next.contains("forced") && next.contains("meanwhile"),
        "{next}"
    );
}

/// The wrong answers of a pass and their notes stay as rows however the pass ends: a failure,
/// a cancel of its request, a stop, a forced message (#1318).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_that_ends_early_keeps_its_wrong_answers() {
    const WRONG: &str = r#"{"name":"nope","arguments":{}}"#;
    let tmp = TempDir::new().unwrap();
    let hang = || vec![ScriptEvent::Hang];
    for (how, then, end) in [
        (
            "fail",
            vec![vec![ScriptEvent::Fail("boom".into())]],
            "error",
        ),
        ("cancel", vec![hang()], "stopped"),
        ("stop", vec![hang()], "stopped"),
        ("force", vec![hang(), pass(DONE)], ""),
    ] {
        let (kernel, a, _) = world(&tmp, &format!("sw_wrong_{how}")).await;
        let passes = std::iter::once(pass(WRONG)).chain(then).collect();
        let s = script(&a, passes, Duration::ZERO);
        say(&kernel, &a, "go").await;
        assert!(until_passes(&s, 2).await, "{how}: never asked again");
        let st = crate::state::state_for(&kernel, &a);
        match how {
            "cancel" => {
                let task = loop {
                    let id = st
                        .current_meta
                        .lock()
                        .unwrap()
                        .as_ref()
                        .unwrap()
                        .task_id
                        .clone();
                    if let Some(id) = id {
                        break fantastic_kernel::TaskId(id.parse().unwrap());
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                };
                kernel.cancel_task(&task).await;
            }
            "stop" => {
                op(&kernel, &a, json!({"type": "stop"})).await;
            }
            "force" => {
                let text = json!({"type": "send", "text": "now", "client_id": "t", "force": true});
                op(&kernel, &a, text).await;
            }
            _ => {}
        }
        assert!(settle(&kernel).await, "{how}: never went quiet");
        let rows = history_of(&kernel, &a).await.unwrap();
        let kinds: Vec<_> = rows
            .iter()
            .map(|r| r["kind"].as_str().unwrap_or(""))
            .collect();
        let at = kinds.iter().position(|k| *k == "attempt");
        let at = at.unwrap_or_else(|| panic!("{how}: the wrong answer is gone: {rows:?}"));
        assert_eq!(rows[at]["content"], WRONG, "{how}");
        let after = &kinds[at + 1..];
        assert_eq!(
            after.iter().filter(|k| **k == "attempt").count(),
            1,
            "{how}"
        );
        if !end.is_empty() {
            assert_eq!(after, ["attempt", end], "{how}");
        }
    }
}

/// #1356: an agent made again under a deleted id starts clean while the store still removes the
/// old one's rows: what its boot reads, and what a page asks of it, come after them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_made_again_while_its_old_rows_go_starts_clean() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "again").await;
    say(&kernel, &a, "old words").await;
    until_idle(&kernel, &a).await;
    op(&kernel, &a, json!({"type": "pause"})).await;
    say(&kernel, &a, "never read").await;
    assert!(crate::pause::held(&kernel, &a) && crate::life::has_unread(&kernel, &a));
    let prune = holds.next(|c| matches!(c, StoreCall::Prune(_)));
    let gone = json!({"type": "delete_agent", "id": a.as_str()});
    let out = op(&kernel, &AgentId::from("kernel"), gone).await;
    assert_eq!(out["deleted"], true, "{out}");
    prune.reached().await;
    let made = tokio::spawn({
        let (kernel, a) = (Arc::clone(&kernel), a.clone());
        async move {
            add_backend(&kernel, a.as_str(), &format!("ff_{a}")).await;
            let history = op(&kernel, &a, json!({"type": "history"})).await;
            let found = op(&kernel, &a, json!({"type": "grep", "query": "old words"})).await;
            (history, found)
        }
    });
    // what would not wait has its answer by now
    tokio::time::sleep(Duration::from_millis(300)).await;
    prune.open.notify_one();
    let (history, found) = made.await.unwrap();
    assert_eq!(history["total"], 0, "{history}");
    assert_eq!(found["total"], 0, "{found}");
    assert!(!crate::pause::held(&kernel, &a), "it is not paused");
    assert!(!crate::life::has_unread(&kernel, &a), "nothing is unread");
    say(&kernel, &a, "new words").await;
    until_idle(&kernel, &a).await;
    let read = op(&kernel, &a, json!({"type": "history"})).await;
    assert!(!read.to_string().contains("old words"), "{read}");
    assert!(read.to_string().contains("new words"), "{read}");
}

/// `subagent {fork: true}` of `a` under the id `to`, sent on a task of its own.
fn a_fork(kernel: &Arc<Kernel>, a: &AgentId, to: &AgentId) -> tokio::task::JoinHandle<Value> {
    let ask = json!({"type": "subagent", "fork": true, "id": to.as_str()});
    let (kernel, a) = (Arc::clone(kernel), a.clone());
    tokio::spawn(async move { op(&kernel, &a, ask).await })
}

/// #1356: a page reads a fork before the store has its copied rows: the fork's conversation has
/// them all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fork_read_before_its_copy_is_stored_has_the_copied_rows() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "forked").await;
    say(&kernel, &a, "old words").await;
    until_idle(&kernel, &a).await;
    let copy = holds.next(|c| matches!(c, StoreCall::CopyRows(_)));
    let fork = AgentId::from(id_for(&tmp, "early").as_str());
    let made = a_fork(&kernel, &a, &fork);
    copy.reached().await;
    let page = op(&kernel, &fork, json!({"type": "history"})).await;
    assert_eq!(page["total"], 0, "{page}");
    copy.open.notify_one();
    let made = made.await.unwrap();
    assert!(made["copied"].as_i64().unwrap_or(0) > 0, "{made}");
    say(&kernel, &fork, "new words").await;
    until_idle(&kernel, &fork).await;
    let read = op(&kernel, &fork, json!({"type": "history"})).await;
    assert!(read.to_string().contains("new words"), "{read}");
    assert!(read.to_string().contains("old words"), "{read}");
}

/// #1356: a fork placed under an id deleted a moment ago keeps the rows it copied: those of the
/// agent before it go first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fork_under_a_deleted_id_keeps_the_copied_rows() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "origin").await;
    let id = id_for(&tmp, "reused");
    let reused = add_backend(&kernel, &id, &format!("ff_{a}")).await;
    for (agent, text) in [(&a, "old words"), (&reused, "their words")] {
        say(&kernel, agent, text).await;
        until_idle(&kernel, agent).await;
    }
    let prune = holds.next(|c| matches!(c, StoreCall::Prune(_)));
    let gone = json!({"type": "delete_agent", "id": id});
    let out = op(&kernel, &AgentId::from("kernel"), gone).await;
    assert_eq!(out["deleted"], true, "{out}");
    prune.reached().await;
    let made = a_fork(&kernel, &a, &reused);
    // what would not wait is stored by now
    tokio::time::sleep(Duration::from_millis(300)).await;
    prune.open.notify_one();
    let made = made.await.unwrap();
    assert!(made["copied"].as_i64().unwrap_or(0) > 0, "{made}");
    if let Some(purged) = crate::memory::purging(&reused, &kernel) {
        purged.await;
    }
    crate::memory::forget_head(&reused, &kernel);
    let read = op(&kernel, &reused, json!({"type": "history"})).await;
    assert!(read.to_string().contains("old words"), "{read}");
    assert!(!read.to_string().contains("their words"), "{read}");
}

/// #1356: a provider made again under a deleted id reads no setting the one before kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_made_again_reads_no_setting_of_the_one_before() {
    let tmp = TempDir::new().unwrap();
    let (kernel, p, holds) = world(&tmp, "provider").await;
    let kept = |kernel: &Arc<Kernel>| {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (kernel, p) = (Arc::clone(kernel), p.clone());
        tokio::spawn(async move {
            let read = crate::remote_provider::kept_usage(&p, &kernel, tx, |tx, v| async move {
                let _ = tx.send(v);
            });
            fantastic_kernel::test_support::as_agent(p.clone(), read).await;
            rx.await.expect("the read ran its next step")
        })
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let usage = json!({"total": {"requests": 7}});
    let keep = crate::remote_provider::keep_usage(&p, &kernel, &usage, tx, |tx, r| async move {
        let _ = tx.send(r);
    });
    fantastic_kernel::test_support::as_agent(p.clone(), keep).await;
    rx.await.unwrap().unwrap();
    assert_eq!(kept(&kernel).await.unwrap(), Some(usage));
    let prune = holds.next(|c| matches!(c, StoreCall::Prune(_)));
    let gone = json!({"type": "delete_agent", "id": p.as_str()});
    let out = op(&kernel, &AgentId::from("kernel"), gone).await;
    assert_eq!(out["deleted"], true, "{out}");
    prune.reached().await;
    let made = tokio::spawn({
        let (kernel, p) = (Arc::clone(&kernel), p.clone());
        async move { add_backend(&kernel, p.as_str(), &format!("ff_{p}")).await }
    });
    while kernel.resolve_target(p.as_str()).is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let read = kept(&kernel);
    // what would not wait has its answer by now
    tokio::time::sleep(Duration::from_millis(300)).await;
    prune.open.notify_one();
    assert_eq!(read.await.unwrap(), None);
    made.await.unwrap();
}

fn the_second_message(call: &StoreCall) -> bool {
    matches!(call, StoreCall::Append(a) if a.rows.iter().any(|r| r.rest.get("content").and_then(Value::as_str).is_some_and(|c| c.contains("second message"))))
}

/// #1424: a message stored just before a pass reads the history is in that pass's request, though
/// the store's answer to the write is not here yet. It is read, once: no pass follows for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_a_pass_read_before_its_write_was_answered_wakes_no_pass() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_landing").await;
    let s = script(&a, vec![pass(DONE), pass(DONE)], Duration::ZERO);
    let _held = s.hold_next();
    let read = holds.next(a_read);
    say(&kernel, &a, "first message").await;
    read.reached().await;
    let written = holds.answer_of(the_second_message);
    let second = tokio::spawn({
        let (k, a) = (Arc::clone(&kernel), a.clone());
        async move { say(&k, &a, "second message").await }
    });
    written.reached().await;
    read.open.notify_one();
    assert!(until_passes(&s, 1).await, "the pass never asked");
    assert!(s.request(0).contains("second message"), "{}", s.request(0));
    written.open.notify_one();
    second.await.unwrap();
    _held.notify_one();
    assert!(settle(&kernel).await, "the agent never went quiet");
    assert_eq!(
        s.passes_served(),
        1,
        "a pass ran for a message already read"
    );
}

/// #1424: while a chat boots it cannot say what it holds unread; once its boot read the store it
/// can.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_booting_chat_does_not_say_yet_what_is_unread() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_unread").await;
    let _s = script(&a, vec![pass(DONE)], Duration::ZERO);
    let (job, me) = (
        json!({"type": "send", "text": "the job", "client_id": "job"}),
        AgentId::from("kernel_state"),
    );
    op(&kernel, &a, json!({"type": "pause"})).await;
    fantastic_kernel::test_support::as_agent(me.clone(), op(&kernel, &a, job.clone())).await;
    let unread = || crate::chat::unread(&a, &me, &job, &kernel);
    assert_eq!(unread(), Some(true));
    let read = holds.next(a_read);
    let boot = tokio::spawn({
        let (k, a) = (Arc::clone(&kernel), a.clone());
        async move { op(&k, &a, json!({"type": "boot"})).await }
    });
    read.reached().await;
    assert_eq!(unread(), None, "the boot has not read the store yet");
    read.open.notify_one();
    boot.await.unwrap();
    assert_eq!(unread(), Some(true), "still held after the boot");
}

/// A chat with one question open in its stored history, and its boot begun: the store has read
/// the history for it and holds the answer. Returns the question's `re`, the held read and the boot's run.
async fn booting_with_a_question(
    kernel: &Arc<Kernel>,
    a: &AgentId,
    holds: &Holds,
) -> (i64, Arc<Held>, tokio::task::JoinHandle<Value>) {
    // the boot of its creation is over: it would tell the state made below that all is read
    op(kernel, a, json!({"type": "inquiries"})).await;
    let ask = json!({"type": "inquiry", "text": "which?", "reply_client_id": "c1"});
    let q = fantastic_kernel::test_support::as_agent(a.clone(), op(kernel, a, ask)).await;
    let re = q["re"].as_i64().expect("the question's re");
    let tag = crate::route::header::reply_head(
        crate::grammar::Grammar::shipped(),
        &re.to_string(),
        (a.as_str(), "inquiry"),
        None,
        None,
        None,
    );
    let row = json!({"role": "user", "parent": null, "content": format!("{tag}\n{q}"),
                     "attributes": {"source": a.as_str(), "ts": 100.0}});
    put_row(kernel, a, row).await;
    // a new process: what the chat held in memory is gone
    crate::state::drop_state(kernel, a);
    let read = holds.answer_of(a_question_page);
    let boot = tokio::spawn({
        let (k, a) = (Arc::clone(kernel), a.clone());
        async move { op(&k, &a, json!({"type": "boot"})).await }
    });
    read.reached().await;
    (re, read, boot)
}

/// Asked for its questions while it boots, a chat answers once it read them from its history,
/// not that it has none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_booting_chat_names_its_open_questions_once_it_read_them() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_asked").await;
    let (re, read, boot) = booting_with_a_question(&kernel, &a, &holds).await;
    let asked = tokio::spawn({
        let (k, a) = (Arc::clone(&kernel), a.clone());
        async move { op(&k, &a, json!({"type": "inquiries"})).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    read.open.notify_one();
    let r = asked.await.unwrap();
    assert_eq!(r["inquiries"][0]["re"], json!(re), "{r}");
    boot.await.unwrap();
}

/// An answer that comes while the chat boots closes its question, and a second one is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_a_booting_chat_closes_its_question() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a, holds) = world(&tmp, "sw_answer").await;
    let _s = script(&a, vec![pass(DONE)], Duration::ZERO);
    let (re, read, boot) = booting_with_a_question(&kernel, &a, &holds).await;
    let answer = |text: &str| {
        let (k, a) = (Arc::clone(&kernel), a.clone());
        let send = json!({"type": "send", "text": text, "client_id": "tab", "re": re});
        tokio::spawn(fantastic_kernel::test_support::as_agent(
            AgentId::from("kernel_state"),
            async move { op(&k, &a, send).await },
        ))
    };
    let first = answer("blue");
    tokio::time::sleep(Duration::from_millis(50)).await;
    read.open.notify_one();
    let r = first.await.unwrap();
    assert_eq!(r["accepted"], json!(true), "{r}");
    boot.await.unwrap();
    assert_eq!(crate::asked::held(&kernel, &a), Vec::<Value>::new());
    let r = answer("red").await.unwrap();
    assert_eq!(r["reason"], json!("not_found"), "{r}");
}
