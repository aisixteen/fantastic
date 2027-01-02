//! NO CHAT STANDS STILL (#1519) with something to read, nor waits for what can never come: each
//! way a reply, the end of a job or an answer may be lost is driven here. A child of `tests`.

use super::tests_late_replies::{ask, words, Rig};
use super::*;

/// A call of `box` (`run`, `start`), of the shell line `line`; `secs`: its deadline.
fn shell(verb: &str, line: &str, secs: Option<f64>) -> String {
    let mut args = Map::new();
    args.insert("target_id".into(), json!("box"));
    if let Some(s) = secs {
        args.insert("timeout".into(), json!(s));
    }
    args.insert("payload".into(), json!({"type": verb, "command": line}));
    call_text("send", &args)
}

/// What `agent` answers the operator.
async fn told(kernel: &Arc<Kernel>, agent: &str, payload: Value) -> Value {
    let item = Item::new(AgentId::from(agent), payload);
    fantastic_kernel::test_support::send_settled(kernel, vec![item])
        .await
        .remove(0)
        .result
}

/// The jobs of `box`, as its `status` names them.
async fn jobs(rig: &Rig) -> Vec<Value> {
    let r = told(&rig.kernel, "box", json!({"type": "status"})).await;
    r["jobs"].as_array().cloned().unwrap_or_default()
}

/// Nothing is left to read and nothing is out.
async fn at_rest(rig: &Rig) {
    assert!(settle(&rig.kernel).await, "never quiet");
    let state = crate::state::state_for(&rig.kernel, &rig.chat);
    let life = state.life.lock().unwrap();
    assert!(life.unread.is_empty() && life.waits == 0 && life.open == 0 && !life.running);
}

/// The requests whose text holds `text`.
fn read_in(script: &Arc<MockScript>, text: &str) -> Vec<usize> {
    let all = script.requests.lock().unwrap();
    let holds = |m: &Vec<Value>| has(&Value::Array(m.clone()).to_string(), text);
    (0..all.len()).filter(|i| holds(&all[*i])).collect()
}

/// A request that holds `text` went out.
async fn until_read(script: &Arc<MockScript>, text: &str) {
    let found = |m: &[Value]| has(&Value::Array(m.to_vec()).to_string(), text);
    assert!(
        until_request(script, found).await,
        "{text:?} was never read"
    );
}

/// The next number of a fixed row of them (xorshift), under `n`.
fn next(seed: &mut u64, n: usize) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    usize::try_from(*seed % n as u64).unwrap()
}

/// 200 calls of one chat, made while others are out, answered in a random order and at random
/// moments (a fixed seed): every reply is stored and read once, no request goes out with nothing
/// new in it, and nothing is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_200_calls_in_any_order_every_reply_is_read_once() {
    const N: usize = 200;
    let mut dice = 1519_u64;
    let names: Vec<String> = (0..N).map(|i| format!("job_{i:03}")).collect();
    // each answer makes one to six new calls, until all are made; the later ones none
    let (mut made, mut at) = (Vec::new(), 0);
    while at < N {
        let to = (at + 1 + next(&mut dice, 6)).min(N);
        made.push(to);
        at = to;
    }
    let mut passes = Vec::new();
    let mut from = 0;
    for to in &made {
        passes.push(names[from..*to].iter().map(|n| ask(n)).collect::<String>());
        from = *to;
    }
    passes.extend(words(N));
    let rig = Rig::new("still_200", passes).await;
    let mut out: Vec<usize> = Vec::new();
    let (mut known, mut answered) = (0, 0);
    while answered < N {
        // what the answers so far asked for
        let served = rig.script.passes_served();
        let asked = made[served.min(made.len()) - 1];
        out.extend(known..asked);
        known = asked;
        if out.is_empty() {
            // all are answered: one is being read, and its answer asks for more
            assert!(until_passes(&rig.script, served + 1).await, "stands still");
            continue;
        }
        let i = next(&mut dice, out.len());
        let job = out.swap_remove(i);
        rig.gates.open(&names[job]);
        answered += 1;
        match next(&mut dice, 4) {
            // the next one comes with it, or a little later, or once this one is read
            0 | 1 => {}
            2 => {
                for _ in 0..next(&mut dice, 200) {
                    tokio::task::yield_now().await;
                }
            }
            _ => until_read(&rig.script, &format!("REPLY {}", names[job])).await,
        }
    }
    at_rest(&rig).await;
    let rows = reply_rows(&rig.kernel, &rig.chat).await;
    assert_eq!(rows.len(), N, "each reply is one row");
    let served = rig.script.passes_served();
    let mut first = std::collections::BTreeSet::from([0]);
    for n in &names {
        let reply = format!("REPLY {n}");
        let seen = read_in(&rig.script, &reply);
        assert!(!seen.is_empty(), "{n} was never read");
        first.insert(seen[0]);
        let last = rig.script.request(served - 1);
        assert_eq!(last.matches(&reply).count(), 1, "{n}");
    }
    assert_eq!(first.len(), served, "a request with nothing new in it");
}

/// What comes while an empty answer is asked again is read after it; so it is when every answer is
/// empty and the request fails.
#[tokio::test]
async fn a_reply_that_comes_while_an_empty_answer_is_asked_again_is_read() {
    for empties in [1, 3, 9] {
        let mut passes = vec![ask("first") + &ask("second")];
        passes.extend(vec![String::new(); empties]);
        passes.extend(words(3));
        let rig = Rig::new(&format!("still_empty_{empties}"), passes).await;
        let held = rig.script.hold_next();
        rig.gates.open("first");
        assert!(until_passes(&rig.script, 2).await);
        rig.gates.open("second");
        let state = crate::state::state_for(&rig.kernel, &rig.chat);
        until_noted("the second is stored", &state.life_changed, || {
            state.life.lock().unwrap().unread.len() == 1
        })
        .await;
        held.notify_one();
        until_read(&rig.script, "REPLY second").await;
        at_rest(&rig).await;
    }
}

/// A request that fails, one that is cut by the endpoint, and one whose line drops: what came
/// meanwhile wakes the next, which has what the failed one was to answer too.
#[tokio::test]
async fn a_reply_that_comes_while_a_request_fails_is_read_by_the_next() {
    for (tag, end) in [
        ("http", ScriptEvent::HttpFail(400)),
        ("line", ScriptEvent::TransportFail("gone".into())),
        ("cut", ScriptEvent::Cut("cut".into())),
    ] {
        let passes = vec![
            pass(ask("first") + &ask("second")),
            vec![end],
            pass("noted"),
            pass("noted"),
        ];
        let rig = Rig::of(&format!("still_fail_{tag}"), passes).await;
        let held = rig.script.hold_next();
        rig.gates.open("first");
        assert!(until_passes(&rig.script, 2).await);
        rig.gates.open("second");
        let state = crate::state::state_for(&rig.kernel, &rig.chat);
        until_noted("the second is stored", &state.life_changed, || {
            state.life.lock().unwrap().unread.len() == 1
        })
        .await;
        held.notify_one();
        until_read(&rig.script, "REPLY second").await;
        at_rest(&rig).await;
        let last = rig.script.request(rig.script.passes_served() - 1);
        assert!(last.contains("REPLY first"), "{tag}: {last}");
    }
}

/// A forced message cuts the answer that read one reply while another came: all three are read.
#[tokio::test]
async fn a_forced_message_loses_no_reply() {
    let mut passes = vec![ask("first") + &ask("second") + &ask("third")];
    passes.extend(words(4));
    let rig = Rig::new("still_force", passes).await;
    let held = rig.script.hold_next();
    rig.gates.open("first");
    assert!(until_passes(&rig.script, 2).await);
    rig.gates.open("second");
    let forced = json!({"type": "send", "client_id": "cli", "text": "now this", "force": true});
    let r = rig.call(forced).await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    held.notify_one();
    rig.gates.open("third");
    until_read(&rig.script, "REPLY third").await;
    at_rest(&rig).await;
    let last = rig.script.request(rig.script.passes_served() - 1);
    for t in ["REPLY first", "REPLY second", "now this", "REPLY third"] {
        assert!(last.contains(t), "{t}: {last}");
    }
}

/// A `run` past its deadline: the chat hears of it, and its command is dead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_past_its_deadline_is_told_and_leaves_no_command() {
    let passes = vec![shell("run", "sleep 300", Some(1.0)), "noted".into()];
    let rig = Rig::new("still_deadline", passes).await;
    assert!(until_passes(&rig.script, 2).await, "the chat never heard");
    at_rest(&rig).await;
    let last = rig.script.request(1);
    assert!(last.contains("hit its 1.0s deadline"), "{last}");
    let left = jobs(&rig).await;
    let running = left.iter().any(|j| j["status"] == json!("running"));
    assert!(!running, "{left:?}");
}

/// Twenty jobs that end at once, before or after their start is answered: each end is read, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_ends_of_twenty_jobs_are_each_read_once() {
    let starts: String = (0..20)
        .map(|i| shell("start", &format!("echo end_{i:02}_"), None))
        .collect();
    let mut passes = vec![starts];
    passes.extend(words(45));
    let rig = Rig::new("still_jobs", passes).await;
    let ends = |m: &[Value]| {
        Value::Array(m.to_vec())
            .to_string()
            .matches(" ended]")
            .count()
            >= 20
    };
    assert!(until_request(&rig.script, ends).await, "an end is missing");
    at_rest(&rig).await;
    let last = rig.script.request(rig.script.passes_served() - 1);
    for j in jobs(&rig).await {
        let head = format!("[exec job {} ended]", j["job_id"]);
        assert_eq!(last.matches(&head).count(), 1, "{head}");
    }
}

/// The agent that runs a chat's commands is deleted meanwhile: the end of its job and the reply
/// of its `run` both come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chat_hears_of_its_commands_when_their_agent_is_deleted() {
    let both = shell("start", "sleep 300", None) + &shell("run", "sleep 301", Some(200.0));
    let mut passes = vec![both];
    passes.extend(words(4));
    let rig = Rig::new("still_gone_box", passes).await;
    until_read(&rig.script, "job_id").await;
    let up = async {
        while jobs(&rig).await.len() < 2 {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), up)
        .await
        .expect("both commands run");
    let r = told(
        &rig.kernel,
        "kernel_state",
        json!({"type": "delete_agent", "id": "box"}),
    )
    .await;
    assert_eq!(r["deleted"], json!(true), "{r}");
    until_read(&rig.script, " ended]").await;
    until_read(&rig.script, "box run").await;
    at_rest(&rig).await;
}

/// The question `text` of an agent to `to`.
fn question(to: &AgentId, text: &str) -> String {
    call_envelope(to.as_str(), json!({"type": "inquiry", "text": text}), None)
}

fn answer(text: &str) -> String {
    let mut args = Map::new();
    args.insert("answer".into(), json!(text));
    call_text("inquiry_answer", &args)
}

/// An agent asked a question is deleted before it answered: its asker is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_asker_hears_that_the_agent_it_asked_was_deleted() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "still_asked").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let passes = vec![pass(question(&b, "ship?")), pass("noted"), pass("noted")];
    let asker = script(&a, passes, Duration::ZERO);
    let asked = script(&b, vec![pass("I will look")], Duration::ZERO);
    let go = json!({"type": "send", "client_id": "cli", "text": "go"});
    told(&kernel, a.as_str(), go).await;
    assert!(until_passes(&asked, 1).await);
    assert!(settle(&kernel).await);
    let before = asker.passes_served();
    let gone = json!({"type": "delete_agent", "id": b.as_str()});
    let r = told(&kernel, "kernel_state", gone).await;
    assert_eq!(r["deleted"], json!(true), "{r}");
    assert!(
        until_passes(&asker, before + 1).await,
        "the asker waits for ever"
    );
    assert!(settle(&kernel).await);
    assert_eq!(asker.passes_served(), before + 1);
    let last = asker.request(before);
    assert!(last.contains(&format!("{b} inquiry")), "{last}");
    assert!(last.contains(&format!("no agent '{b}'")), "{last}");
    let state = crate::state::existing(&kernel, &b);
    assert!(state.is_none(), "the deleted agent was brought back");
}

/// The agent that asked is gone when the answer comes: the one that answers is told, and rests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_an_agent_that_is_gone_is_told_to_the_one_that_gives_it() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "still_gone_asker").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let passes = vec![pass(question(&b, "ship?")), pass("noted")];
    script(&a, passes, Duration::ZERO);
    let asked = script(&b, vec![pass(answer("yes")), pass("noted")], Duration::ZERO);
    let held = asked.hold_next();
    let go = json!({"type": "send", "client_id": "cli", "text": "go"});
    told(&kernel, a.as_str(), go).await;
    assert!(until_passes(&asked, 1).await);
    let gone = json!({"type": "delete_agent", "id": a.as_str()});
    told(&kernel, "kernel_state", gone).await;
    held.notify_one();
    assert!(settle(&kernel).await);
    let rows = history_of(&kernel, &b).await.unwrap();
    let why = rows.iter().any(|r| {
        r["kind"] == "notice"
            && r["content"]
                .as_str()
                .is_some_and(|c| c.contains(a.as_str()))
    });
    assert!(why, "{rows:#?}");
}

/// Two chats ask each other at the same moment, and each waits for the other: both answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_chats_that_ask_each_other_both_get_their_answer() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "still_two").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let of = |me: &AgentId, other: &AgentId| {
        let s = script(me, Vec::new(), Duration::ZERO);
        let (ask, yes) = (question(other, "ready?"), answer(&format!("yes from {me}")));
        let asked = format!("[inquiry from {other}");
        let once = std::sync::atomic::AtomicBool::new(false);
        // the first request asks; the one that reads the other's question answers it
        *s.responder.lock().unwrap() = Some(Box::new(move |m: &[Value]| {
            let all = Value::Array(m.to_vec()).to_string();
            let first = !all.contains("inquiry]");
            let mut said = String::new();
            if first && !all.contains(&json_text(&ask)) {
                said += &ask;
            }
            if all.contains(&asked) && !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                said += &yes;
            }
            Some(if said.is_empty() {
                "noted".into()
            } else {
                said
            })
        }));
        s
    };
    let (sa, sb) = (of(&a, &b), of(&b, &a));
    let go = json!({"type": "send", "client_id": "cli", "text": "go"});
    let (ra, rb) = tokio::join!(
        told(&kernel, a.as_str(), go.clone()),
        told(&kernel, b.as_str(), go)
    );
    assert!(ra["accepted"] == json!(true) && rb["accepted"] == json!(true));
    until_read(&sa, &format!("yes from {b}")).await;
    until_read(&sb, &format!("yes from {a}")).await;
    assert!(settle(&kernel).await);
}

/// An agent answers its question twice, and another agent's question comes before the second
/// answer: that one is not for it, and its asker gets the answer to its own question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_answer_does_not_go_to_a_question_that_is_not_read_yet() {
    let tmp = TempDir::new().unwrap();
    let (kernel, a) = mk_kernel(&tmp, "still_second").await;
    let b = add_peer(&kernel, &tmp, &a).await;
    let c = add_peer(&kernel, &tmp, &b).await;
    // `add_peer` gave the one asked lines for `c` in place of those for `a`: it holds both
    let all = json!({"call": ["*"]});
    let ff = format!("ff_{b}");
    let can =
        json!({"$parent": all, ff: all, "cli": all, MEMORY: all, a.as_str(): all, c.as_str(): all});
    let both = json!({"type": "update_agent", "id": b.as_str(), "can": can});
    told(&kernel, "kernel_state", both).await;
    let ask = |text: &str| vec![pass(question(&b, text)), pass("noted"), pass("noted")];
    let first = script(&a, ask("ship?"), Duration::ZERO);
    let second = script(&c, ask("paint?"), Duration::ZERO);
    let twice = answer("yes, ship") + &answer("ship it today");
    let passes = vec![pass(twice), pass(answer("paint it blue")), pass("noted")];
    let asked = script(&b, passes, Duration::ZERO);
    let held = asked.hold_next();
    let go = json!({"type": "send", "client_id": "cli", "text": "go"});
    told(&kernel, a.as_str(), go.clone()).await;
    assert!(until_passes(&asked, 1).await);
    told(&kernel, c.as_str(), go).await;
    assert!(until_passes(&second, 2).await);
    held.notify_one();
    until_read(&first, "yes, ship").await;
    until_read(&second, "paint it blue").await;
    assert!(settle(&kernel).await);
    let all: String = (0..second.passes_served())
        .map(|i| second.request(i))
        .collect();
    assert!(!all.contains("ship it today"), "{all}");
}

/// An agent asked a question ended its answer with text, or was stopped; a message of the person
/// wakes it, and it answers then: its asker, which waits, gets the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_answered_after_another_message_reaches_its_asker() {
    for stop in [false, true] {
        let tmp = TempDir::new().unwrap();
        let (kernel, a) = mk_kernel(&tmp, &format!("still_later_{stop}")).await;
        let b = add_peer(&kernel, &tmp, &a).await;
        let passes = vec![pass(question(&b, "ship?")), pass("noted"), pass("noted")];
        let asker = script(&a, passes, Duration::ZERO);
        let passes = vec![pass("later"), pass(answer("yes, ship")), pass("noted")];
        let asked = script(&b, passes, Duration::ZERO);
        let held = asked.hold_next();
        let say = |text: &str| json!({"type": "send", "client_id": "cli", "text": text});
        told(&kernel, a.as_str(), say("go")).await;
        assert!(until_passes(&asked, 1).await);
        if stop {
            let r = told(&kernel, b.as_str(), json!({"type": "stop"})).await;
            assert_eq!(r["stopped"], json!(true), "{r}");
        }
        held.notify_one();
        assert!(settle(&kernel).await);
        assert_eq!(asker.passes_served(), 2, "no answer yet");
        told(&kernel, b.as_str(), say("go on")).await;
        assert!(settle(&kernel).await);
        assert_eq!(asker.passes_served(), 3, "the asker waits for ever");
        assert!(asker.request(2).contains("yes, ship"));
    }
}
