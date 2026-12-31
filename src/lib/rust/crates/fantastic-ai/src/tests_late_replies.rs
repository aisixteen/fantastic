//! A LATE REPLY STARTS NO REQUEST while the calls of the newest answer are unanswered: the
//! model has gone on from the older answer, and a request over the late reply alone would ask
//! it again before it hears what it asked last. A child of `tests`, so it drives the harness.

use super::*;
use std::collections::HashMap;

fantastic_kernel::stand_in_verbs!(held_verbs {
    SendV "send" { text: String, client_id: Option<String>, msg: Option<i64>, stream_id: Option<String> }
});

/// What a test lets go of, by the text of the call that waits for it.
#[derive(Clone, Default)]
struct Gates(Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Notify>>>>);

impl Gates {
    fn of(&self, text: &str) -> Arc<tokio::sync::Notify> {
        let mut all = self.0.lock().unwrap();
        Arc::clone(all.entry(text.to_string()).or_default())
    }

    fn open(&self, text: &str) {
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

/// A chat that has asked for `old_a` and `old_b`, was told `old_a`, and answered with
/// `newest`; what it holds unread is `old_b`'s reply.
struct Rig {
    _tmp: TempDir,
    kernel: Arc<Kernel>,
    chat: AgentId,
    gates: Gates,
    script: Arc<MockScript>,
}

fn ask(text: &str) -> String {
    call_envelope("held", json!({"type": "send", "text": text}), None)
}

impl Rig {
    async fn new(tag: &str, newest: String) -> Self {
        let tmp = TempDir::new().unwrap();
        let gates = Gates::default();
        let theirs = Held(gates.clone());
        let kernel = base_kernel(&tmp, |k| k.bundles.register("held.tools", theirs)).await;
        let id = id_for(&tmp, tag);
        let file_id = format!("ff_{id}");
        add_file_bridge(&kernel, &file_id, &tmp.path().join(".fantastic")).await;
        let chat = add_backend(&kernel, &id, &file_id).await;
        let lines = json!({"$parent": {"call": ["*"]}, file_id: {"call": ["*"]},
            "cli": {"call": ["*"]}, MEMORY: {"call": ["*"]}, "held": {"call": ["*"]}});
        for change in [
            json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "held.tools", "id": "held"}),
            json!({"type": "update_agent", "id": chat.as_str(), "can": lines}),
        ] {
            let item = Item::new(AgentId::from("kernel_state"), change);
            let r = fantastic_kernel::test_support::send_settled(&kernel, vec![item]).await;
            assert!(r[0].result.get("error").is_none(), "{:?}", r[0].result);
        }
        let first = format!("{}{}", ask("old_a"), ask("old_b"));
        let done = || pass("finished");
        let passes = vec![pass(first), pass(newest), done(), done(), done()];
        let script = script(&chat, passes, Duration::ZERO);
        let rig = Self {
            _tmp: tmp,
            kernel,
            chat,
            gates,
            script,
        };
        rig.say("go").await;
        assert!(until_passes(&rig.script, 1).await);
        rig.gates.open("old_a");
        assert!(until_passes(&rig.script, 2).await);
        rig
    }

    async fn call(&self, payload: Value) -> Value {
        let item = Item::new(self.chat.clone(), payload);
        fantastic_kernel::test_support::send_settled(&self.kernel, vec![item])
            .await
            .remove(0)
            .result
    }

    async fn say(&self, text: &str) {
        let r = self
            .call(json!({"type": "send", "client_id": "cli", "text": text}))
            .await;
        assert_eq!(r["accepted"], json!(true), "{r}");
    }

    /// `old_b` answers now, and its reply is kept: stored, and no request goes out for it.
    async fn late(&self) {
        let state = crate::state::state_for(&self.kernel, &self.chat);
        // the newest answer is stored and its calls are out
        until_noted("the newest answer", &state.life_changed, || {
            let life = state.life.lock().unwrap();
            !life.running && self.script.passes_served() == 2
        })
        .await;
        self.gates.open("old_b");
        until_noted("the late reply", &state.life_changed, || {
            let life = state.life.lock().unwrap();
            (!life.running && life.unread.len() == 1) || self.script.passes_served() > 2
        })
        .await;
        assert_eq!(
            self.script.passes_served(),
            2,
            "a late reply started a request"
        );
    }

    /// The third request, once it went out: whether it holds each of `texts`.
    async fn third(&self, texts: &[&str]) {
        assert!(until_passes(&self.script, 3).await, "no third request");
        let request = self.script.request(2);
        for t in texts {
            assert!(request.contains(t), "{t} is not in {request}");
        }
    }
}

/// The late reply is read with the first reply to a newer call, in one request.
#[tokio::test]
async fn a_late_reply_is_read_with_the_first_newer_one() {
    let rig = Rig::new("late_with", format!("{}{}", ask("new_c"), ask("new_d"))).await;
    rig.late().await;
    rig.gates.open("new_c");
    rig.third(&["REPLY old_b", "REPLY new_c"]).await;
    // the pass that read them made no call: the last reply starts the next one at once
    rig.gates.open("new_d");
    assert!(until_passes(&rig.script, 4).await);
    assert!(rig.script.request(3).contains("REPLY new_d"));
    assert!(settle(&rig.kernel).await);
    assert_eq!(rig.script.passes_served(), 4);
}

/// A message of a person is a reason to start, and the late reply goes with it.
#[tokio::test]
async fn a_message_does_not_wait_for_the_newer_calls() {
    let rig = Rig::new("late_said", ask("new_c")).await;
    rig.late().await;
    rig.say("and now?").await;
    rig.third(&["REPLY old_b", "and now?"]).await;
    rig.gates.open("new_c");
    assert!(settle(&rig.kernel).await);
    assert_eq!(rig.script.passes_served(), 4);
}

/// Newer calls that end with nothing to read (an ack) hold the late reply no longer.
#[tokio::test]
async fn a_late_reply_is_read_once_the_newer_calls_ended_with_acks() {
    let rig = Rig::new("late_acks", format!("{}{}", ask("ack1"), ask("ack2"))).await;
    rig.late().await;
    rig.gates.open("ack1");
    let state = crate::state::state_for(&rig.kernel, &rig.chat);
    until_noted("the first ack", &state.life_changed, || {
        state.life.lock().unwrap().open == 1
    })
    .await;
    assert_eq!(rig.script.passes_served(), 2, "one newer call is still out");
    rig.gates.open("ack2");
    rig.third(&["REPLY old_b"]).await;
    assert!(settle(&rig.kernel).await);
    assert_eq!(rig.script.passes_served(), 3);
}

/// A newer call whose reply goes nowhere holds nothing back.
#[tokio::test]
async fn a_call_that_asks_for_no_reply_holds_no_late_reply_back() {
    let nobody = json!({"type": "send", "text": "nobody"});
    let nowhere = call_envelope("held", nobody, Some("null"));
    let rig = Rig::new("late_null", nowhere).await;
    rig.gates.open("old_b");
    rig.third(&["REPLY old_b"]).await;
    rig.gates.open("nobody");
    assert!(settle(&rig.kernel).await);
}

/// A stop with nothing to stop, a pause and a resume change nothing: the late reply still
/// waits for the newer one.
#[tokio::test]
async fn a_resumed_chat_still_waits_for_the_newer_call() {
    let rig = Rig::new("late_pause", ask("new_c")).await;
    rig.late().await;
    for verb in ["stop", "pause", "resume"] {
        let r = rig.call(json!({"type": verb})).await;
        assert!(r.get("error").is_none(), "{verb}: {r}");
    }
    assert_eq!(rig.script.passes_served(), 2);
    rig.gates.open("new_c");
    rig.third(&["REPLY old_b", "REPLY new_c"]).await;
    assert!(settle(&rig.kernel).await);
}

/// The calls of a chat deleted meanwhile end without a trace of it.
#[tokio::test]
async fn a_deleted_chat_is_not_brought_back_by_its_calls() {
    let rig = Rig::new("late_gone", ask("new_c")).await;
    rig.late().await;
    let gone = json!({"type": "delete_agent", "id": rig.chat.as_str()});
    let item = Item::new(AgentId::from("kernel_state"), gone);
    let r = fantastic_kernel::test_support::send_settled(&rig.kernel, vec![item]).await;
    assert_eq!(r[0].result["deleted"], json!(true), "{:?}", r[0].result);
    rig.gates.open("new_c");
    assert!(settle(&rig.kernel).await);
    assert!(crate::state::existing(&rig.kernel, &rig.chat).is_none());
    assert_eq!(rig.script.passes_served(), 2);
}
