//! EVERY REPLY IS READ AT ONCE (#1519): a reply that comes starts a request when none runs, whatever
//! other calls are still out, of the same answer or of a newer one. A long call never holds back
//! what the chat has already. A child of `tests`, so it drives the harness.

use super::*;
use std::collections::HashMap;

fantastic_kernel::stand_in_verbs!(held_verbs {
    SendV "send" { text: String, client_id: Option<String>, msg: Option<i64>, stream_id: Option<String> }
});

/// What a test lets go of, by the text of the call that waits for it.
#[derive(Clone, Default)]
pub(super) struct Gates(Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Notify>>>>);

impl Gates {
    fn of(&self, text: &str) -> Arc<tokio::sync::Notify> {
        let mut all = self.0.lock().unwrap();
        Arc::clone(all.entry(text.to_string()).or_default())
    }

    pub(super) fn open(&self, text: &str) {
        self.of(text).notify_one();
    }
}

/// An agent that answers a `send` once the test opens its gate; a text that begins with
/// `ack` as an AI acks a message.
struct Held(Gates);

#[async_trait]
impl fantastic_kernel::bundle::Handler for Held {
    type Call = held_verbs::Call;
    fn man(&self) -> &'static str {
        "A test stand-in that answers when told."
    }
    fn name(&self) -> &str {
        "held"
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        held_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<fantastic_kernel::bundle::Reply, fantastic_kernel::bundle::BundleError> {
        Ok(Some(match call {
            held_verbs::Call::SendV(a) => {
                self.0.of(&a.text).notified().await;
                if a.text.starts_with("ack") {
                    json!({"accepted": true})
                } else {
                    json!({"reply": format!("REPLY {}", a.text)})
                }
            }
            held_verbs::Call::Reflect(_) => json!({"id": agent_id.as_str(), "sentence": "held"}),
        }))
    }
}

/// A chat and the agents its calls go to: `held`, and `box`, which runs commands. Each answer of
/// the model is the next of `passes`.
pub(super) struct Rig {
    _tmp: TempDir,
    pub(super) kernel: Arc<Kernel>,
    pub(super) chat: AgentId,
    pub(super) gates: Gates,
    pub(super) script: Arc<MockScript>,
}

pub(super) fn ask(text: &str) -> String {
    call_envelope("held", json!({"type": "send", "text": text}), None)
}

impl Rig {
    /// The chat was told `go`, and its first answer is out.
    pub(super) async fn new(tag: &str, passes: Vec<String>) -> Self {
        Self::of(tag, passes.into_iter().map(pass).collect()).await
    }

    /// [`Self::new`], each answer given as its events.
    pub(super) async fn of(tag: &str, passes: Vec<Vec<ScriptEvent>>) -> Self {
        let tmp = TempDir::new().unwrap();
        let gates = Gates::default();
        let theirs = Held(gates.clone());
        let kernel = base_kernel(&tmp, |k| {
            k.bundles.register("held.tools", theirs);
            k.bundles.register(
                fantastic_exec_bridge::HANDLER_MODULE,
                fantastic_exec_bridge::ExecBridgeBundle,
            );
        })
        .await;
        let id = id_for(&tmp, tag);
        let file_id = format!("ff_{id}");
        add_file_bridge(&kernel, &file_id, &tmp.path().join(".fantastic")).await;
        let chat = add_backend(&kernel, &id, &file_id).await;
        let lines = json!({"$parent": {"call": ["*"]}, file_id: {"call": ["*"]},
            "cli": {"call": ["*"]}, MEMORY: {"call": ["*"]}, "held": {"call": ["*"]},
            "box": {"call": ["*"]}});
        for change in [
            json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "held.tools", "id": "held"}),
            json!({"type": "create_agent", "parent_id": "kernel", "id": "box",
                "handler_module": fantastic_exec_bridge::HANDLER_MODULE,
                "cwd": tmp.path().to_string_lossy(), "allowed": [".*"], "inherit_env": ["PATH"]}),
            json!({"type": "update_agent", "id": chat.as_str(), "can": lines}),
        ] {
            let item = Item::new(AgentId::from("kernel_state"), change);
            let r = fantastic_kernel::test_support::send_settled(&kernel, vec![item]).await;
            assert!(r[0].result.get("error").is_none(), "{:?}", r[0].result);
        }
        let script = script(&chat, passes, Duration::ZERO);
        let rig = Self {
            _tmp: tmp,
            kernel,
            chat,
            gates,
            script,
        };
        rig.say("go").await;
        rig.request(1, &["go"]).await;
        rig
    }

    pub(super) async fn call(&self, payload: Value) -> Value {
        let item = Item::new(self.chat.clone(), payload);
        fantastic_kernel::test_support::send_settled(&self.kernel, vec![item])
            .await
            .remove(0)
            .result
    }

    pub(super) async fn say(&self, text: &str) {
        let r = self
            .call(json!({"type": "send", "client_id": "cli", "text": text}))
            .await;
        assert_eq!(r["accepted"], json!(true), "{r}");
    }

    /// The `n`-th request (from 1) went out and holds each of `texts`, and its answer is stored.
    pub(super) async fn request(&self, n: usize, texts: &[&str]) {
        assert!(until_passes(&self.script, n).await, "no request {n}");
        let request = self.script.request(n - 1);
        for t in texts {
            assert!(request.contains(t), "{t} is not in request {n}: {request}");
        }
        let state = crate::state::state_for(&self.kernel, &self.chat);
        until_noted("its answer", &state.life_changed, || {
            !state.life.lock().unwrap().running
        })
        .await;
    }

    /// Nothing is left: every call is answered, every reply read, in `n` requests.
    pub(super) async fn ends_after(&self, n: usize) {
        assert!(settle(&self.kernel).await);
        let state = crate::state::state_for(&self.kernel, &self.chat);
        let life = state.life.lock().unwrap();
        assert!(life.unread.is_empty() && life.waits == 0 && !life.running);
        drop(life);
        assert_eq!(self.script.passes_served(), n);
    }

    pub(super) fn waits(&self) -> bool {
        crate::life::waits(&self.kernel, &self.chat)
    }
}

pub(super) fn words(n: usize) -> Vec<String> {
    vec!["noted".to_string(); n]
}

/// The chat stood still with results in hand: it asked for two things, went on from the first
/// reply with a LONG call, and the second reply came. It is read now, not when the long call ends.
#[tokio::test]
async fn a_reply_to_an_older_call_is_read_while_a_newer_long_one_runs() {
    let mut passes = vec![format!("{}{}", ask("quick_a"), ask("quick_b")), ask("long")];
    passes.extend(words(2));
    let rig = Rig::new("late_long", passes).await;
    rig.gates.open("quick_a");
    rig.request(2, &["REPLY quick_a"]).await;
    rig.gates.open("quick_b");
    rig.request(3, &["REPLY quick_b"]).await;
    assert!(
        rig.waits(),
        "the long call is still out, and the chat says so"
    );
    rig.gates.open("long");
    rig.request(4, &["REPLY long"]).await;
    rig.ends_after(4).await;
}

/// Six calls in one answer, one of them long: each of the five quick replies is read as it comes,
/// and the long one's wakes the chat at the end.
#[tokio::test]
async fn of_six_calls_the_quick_ones_are_read_while_the_long_one_runs() {
    let quick = ["get", "status", "history", "list", "reflect"];
    let first = quick.iter().map(|t| ask(t)).collect::<String>() + &ask("run");
    let mut passes = vec![first];
    passes.extend(words(6));
    let rig = Rig::new("late_six", passes).await;
    for (i, t) in quick.iter().enumerate() {
        rig.gates.open(t);
        rig.request(i + 2, &[&format!("REPLY {t}")]).await;
        assert!(rig.waits());
    }
    rig.gates.open("run");
    rig.request(7, &["REPLY run"]).await;
    rig.ends_after(7).await;
}

/// Each answer makes a new long call, as a model that never stops: what comes back from any of
/// them, in any order, is read at once.
#[tokio::test]
async fn replies_in_any_order_are_each_read_at_once() {
    const N: usize = 12;
    let names: Vec<String> = (0..N).map(|i| format!("job_{i:02}")).collect();
    // the first answer makes two calls, each later one a new call, the last ones none
    let mut passes = vec![ask(&names[0]) + &ask(&names[1])];
    passes.extend(names[2..].iter().map(|n| ask(n)));
    passes.extend(words(2));
    let rig = Rig::new("late_order", passes).await;
    let mut out = vec![0, 1];
    let mut read = Vec::new();
    for n in 0..N {
        // of those out: the newest, the oldest, the one in the middle, in turn
        let i = [out.len() - 1, 0, out.len() / 2][n % 3];
        let job = out.remove(i);
        rig.gates.open(&names[job]);
        rig.request(n + 2, &[&format!("REPLY {}", names[job])])
            .await;
        read.push(job);
        if n + 2 < N {
            out.push(n + 2);
        }
    }
    read.sort_unstable();
    assert_eq!(read, (0..N).collect::<Vec<_>>());
    rig.ends_after(N + 1).await;
}

/// What comes while a request runs is read by the next one, together: nothing is left unread.
#[tokio::test]
async fn replies_that_come_together_are_all_read() {
    const N: usize = 20;
    let names: Vec<String> = (0..N).map(|i| format!("job_{i:02}")).collect();
    let mut passes = vec![names.iter().map(|n| ask(n)).collect::<String>() + &ask("long")];
    passes.extend(words(N + 1));
    let rig = Rig::new("late_burst", passes).await;
    for n in &names {
        rig.gates.open(n);
    }
    let state = crate::state::state_for(&rig.kernel, &rig.chat);
    until_noted("only the long call is out", &state.life_changed, || {
        let life = state.life.lock().unwrap();
        life.open == 1 && life.unread.is_empty() && !life.running
    })
    .await;
    let last = rig.script.request(rig.script.passes_served() - 1);
    for n in &names {
        assert!(last.contains(&format!("REPLY {n}")), "{n} was not read");
    }
    assert!(rig.waits());
    let before = rig.script.passes_served();
    rig.gates.open("long");
    rig.request(before + 1, &["REPLY long"]).await;
    rig.ends_after(before + 1).await;
}

/// A newer call that ends with an ack has nothing to read, and starts no request of its own.
#[tokio::test]
async fn an_ack_starts_no_request_and_holds_no_reply() {
    let mut passes = vec![ask("quick") + &ask("other"), ask("ack")];
    passes.extend(words(1));
    let rig = Rig::new("late_ack", passes).await;
    rig.gates.open("quick");
    rig.request(2, &["REPLY quick"]).await;
    rig.gates.open("other");
    rig.request(3, &["REPLY other"]).await;
    rig.gates.open("ack");
    rig.ends_after(3).await;
}

/// A paused chat keeps what comes, and reads it once it is resumed, the long call still out.
#[tokio::test]
async fn a_resumed_chat_reads_what_came_while_a_long_call_runs() {
    let mut passes = vec![ask("quick_a") + &ask("quick_b"), ask("long")];
    passes.extend(words(2));
    let rig = Rig::new("late_pause", passes).await;
    rig.gates.open("quick_a");
    rig.request(2, &["REPLY quick_a"]).await;
    let r = rig.call(json!({"type": "pause"})).await;
    assert!(r.get("error").is_none(), "{r}");
    rig.gates.open("quick_b");
    let state = crate::state::state_for(&rig.kernel, &rig.chat);
    until_noted("the reply kept", &state.life_changed, || {
        state.life.lock().unwrap().unread.len() == 1
    })
    .await;
    assert_eq!(rig.script.passes_served(), 2, "paused");
    let r = rig.call(json!({"type": "resume"})).await;
    assert!(r.get("error").is_none(), "{r}");
    rig.request(3, &["REPLY quick_b"]).await;
    rig.gates.open("long");
    rig.request(4, &["REPLY long"]).await;
    rig.ends_after(4).await;
}

/// The calls of a chat deleted meanwhile end without a trace of it.
#[tokio::test]
async fn a_deleted_chat_is_not_brought_back_by_its_calls() {
    let rig = Rig::new("late_gone", vec![ask("long")]).await;
    let gone = json!({"type": "delete_agent", "id": rig.chat.as_str()});
    let item = Item::new(AgentId::from("kernel_state"), gone);
    let r = fantastic_kernel::test_support::send_settled(&rig.kernel, vec![item]).await;
    assert_eq!(r[0].result["deleted"], json!(true), "{:?}", r[0].result);
    rig.gates.open("long");
    assert!(settle(&rig.kernel).await);
    assert!(crate::state::existing(&rig.kernel, &rig.chat).is_none());
    assert_eq!(rig.script.passes_served(), 1);
}
