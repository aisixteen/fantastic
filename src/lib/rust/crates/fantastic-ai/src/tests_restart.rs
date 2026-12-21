//! #726: a chain in flight across a kernel restart. Everything is records: the
//! first kernel dies with a chain mid-flight (the lead's call to a slow NON-AI peer out
//! (a send to an AI is acked at once and never cut, #795), the
//! lead's pass over an asker's message held at its request); a second kernel boots on
//! what the first one flushed. The calls that died are dead letters, every agent they concern
//! is told once at its boot, and the lead's chain goes on from there.

use super::*;
use crate::grammar::Grammar;

const DONE: &str = "{\"name\":\"done\",\"arguments\":{}}";
const RECALL: &str = "You are rebuilding your own working context";

/// A call to `target`, its reply back to self.
fn send_call(target: &str, text: &str, ms: Option<u64>) -> String {
    let mut payload = json!({"type": "send", "text": text});
    if let Some(m) = ms {
        payload["ms"] = json!(m);
    }
    crate::dialect::render_one(
        Grammar::shipped(),
        &crate::dialect::Call {
            name: "send".into(),
            arguments: json!({"routing": {"target_id": target, "reply_to": "self"}, "payload": payload}),
        },
    )
}

/// The ids of one world: the lead, its slow peer, the asker.
struct Ids {
    lead: AgentId,
    slow: AgentId,
    asker: AgentId,
}

/// One kernel on `tmp`: the lead, `slow` and `asker`, each with its leg, each may
/// send to the others, the root naming the memory store. Not started. `next_id`:
/// where the id counter goes on (the root record's bound, in a real reboot).
async fn world(tmp: &TempDir, next_id: Option<i64>) -> (Arc<Kernel>, Ids) {
    // the counter goes on BEFORE anything is minted, as a real reboot's load does:
    // an id minted below it would name a row the store already holds, and the
    // store refuses the whole batch, so no settle would ever be released
    let kernel = base_kernel(tmp, |k| {
        k.bundles.register("sleeper.tools", Sleeper);
        if let Some(n) = next_id {
            let mut meta = Map::new();
            meta.insert("next_id".to_string(), json!(n));
            k.restore_counter(&meta);
        }
    })
    .await;
    let lead = id_for(tmp, "rs");
    let ids = Ids {
        slow: AgentId::from(format!("{lead}_slow")),
        asker: AgentId::from(format!("{lead}_asker")),
        lead: AgentId::from(lead),
    };
    let all = [ids.lead.clone(), ids.slow.clone(), ids.asker.clone()];
    // the slow peer is the slow non-AI stand-in
    let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
            AgentId::from("kernel_state"),
            json!({"type": "create_agent", "parent_id": "kernel", "handler_module": "sleeper.tools", "id": ids.slow.as_str()}),
        )])
        .await
        .remove(0)
        .result;
    assert!(r.get("error").is_none(), "{r}");
    for a in all.iter().filter(|a| **a != ids.slow) {
        let leg = format!("ff_{a}");
        add_file_bridge(
            &kernel,
            &leg,
            &tmp.path().join(".fantastic").join(a.as_str()),
        )
        .await;
        add_backend(&kernel, a.as_str(), &leg).await;
    }
    for a in all.iter().filter(|a| **a != ids.slow) {
        let line = json!({"call": ["*"]});
        let mut can = json!({"$parent": line, "cli": line, MEMORY: line});
        can[format!("ff_{a}")] = line.clone();
        for o in all.iter().filter(|o| *o != a) {
            can[o.as_str()] = line.clone();
        }
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "update_agent", "id": a.as_str(), "can": can}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "{r}");
    }
    let mut patch = Map::new();
    patch.insert("memory_store_id".to_string(), json!(MEMORY));
    fantastic_kernel::test_support::update(&kernel, &kernel.root().unwrap().id, patch);
    (kernel, ids)
}

/// The text of the last message of a request.
fn last(msgs: &[Value]) -> String {
    msgs.last()
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
        .to_string()
}

/// The first request whose last message holds `needle`, waited for.
async fn asked(s: &Arc<MockScript>, needle: &str) -> String {
    let has = |m: &[Value]| last(m).contains(needle);
    if crate::tests::until_request(s, has).await {
        let reqs = s.requests.lock().unwrap();
        return reqs
            .iter()
            .map(|m| last(m))
            .find(|t| t.contains(needle))
            .expect("a request");
    }
    panic!(
        "no request carried {needle:?}: {:?}",
        s.requests
            .lock()
            .unwrap()
            .iter()
            .map(|m| last(m))
            .collect::<Vec<_>>()
    );
}

/// The first life: the lead's call to `slow` is out (slow is mid-pass), and the
/// asker's message is stored at the lead (acked at once, #795), its pass held at the
/// request. Returns what the store holds then,
/// and where the id counter goes on.
async fn first_life(tmp: &TempDir) -> (Value, i64) {
    let (kernel, ids) = world(tmp, None).await;
    assert_eq!(kernel.start(false).await["started"], json!(true));
    // the lead's call to the slow peer (an hour of sleep) outlives this kernel
    let sl = script(
        &ids.lead,
        vec![pass(send_call(ids.slow.as_str(), "work", Some(3_600_000)))],
        Duration::ZERO,
    );
    let _sa = script(
        &ids.asker,
        vec![pass(send_call(ids.lead.as_str(), "question", None))],
        Duration::ZERO,
    );
    // no settle: the lead's call stays open
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            ids.lead.clone(),
            json!({"type": "send", "text": "start the work", "client_id": "o"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    crate::tests::until_life(&kernel, "the lead's call to be out", &ids.lead, |l| {
        l.open > 0
    })
    .await;
    // the lead's next request is held: the asker's message wakes a pass that never ends
    let _held = sl.hold_next();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            ids.asker.clone(),
            json!({"type": "send", "text": "ask the lead", "client_id": "o"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    assert!(
        until_passes(&sl, 2).await,
        "the asker's message woke no pass of the lead"
    );
    // what reached the store is all the next life has
    kernel.flush_executions().await;
    let tables = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(MEMORY), json!({"type": "dump"}))],
    )
    .await
    .remove(0)
    .result["tables"]
        .clone();
    (tables, kernel.mint_id() + 1)
}

#[test]
fn a_chain_cut_by_a_restart_is_told_as_dead_letters_and_goes_on() {
    let tmp = TempDir::new().unwrap();
    // THE FIRST PROCESS: its runtime is dropped with the chain in flight, so none of
    // its tasks runs again and no hook runs (a kill, not a stop).
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (tables, next_id) = rt.block_on(first_life(&tmp));
    drop(rt);
    // ...and its RAM is gone with it: that state lived on its kernel.

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        // THE SECOND PROCESS, on the same records
        let (kernel, ids) = world(&tmp, Some(next_id)).await;
        let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
                AgentId::from(MEMORY),
                json!({"type": "inject", "tables": tables}),
            )])
            .await
            .remove(0)
            .result;
        assert!(r.get("error").is_none(), "{r}");
        let answer = |on_notice: String| {
            move |msgs: &[Value]| -> Option<String> {
                let t = last(msgs);
                if t.trim_start().starts_with(RECALL) {
                    Some(r#"{"expand": [], "why": "fine"}"#.to_string())
                } else if t.contains("[restart]") {
                    Some(on_notice.clone())
                } else {
                    Some(format!("ANSWERED {DONE}"))
                }
            }
        };
        let sl = script(&ids.lead, Vec::new(), Duration::ZERO);
        let sa = script(&ids.asker, Vec::new(), Duration::ZERO);
        // the lead resends what it still needs; the others are done
        *sl.responder.lock().unwrap() = Some(Box::new({
            let resend = send_call(ids.slow.as_str(), "work again", Some(10));
            let on = answer(resend);
            move |msgs: &[Value]| {
                if last(msgs).contains("ANSWERED") {
                    Some(DONE.to_string())
                } else {
                    on(msgs)
                }
            }
        }));
        *sa.responder.lock().unwrap() = Some(Box::new(answer(DONE.to_string())));
        assert_eq!(kernel.start(true).await["started"], json!(true));

        // the start settled the cut calls; a settle row waits for its call row to be stored, so
        // the ledger tells them failed (outcome unknown) once the held rows are flushed (as the first life's
        // dump waits for its flush)
        kernel.flush_executions().await;
        // THE LEDGER: the call that died is a dead letter, nothing is in flight; the
        // asker's message to the lead was acked at once, so it is no dead letter
        let entries = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(
                AgentId::from("kernel_state"),
                json!({"type": "ledger", "limit": 1000}),
            )])
            .await
            .remove(0)
            .result["executions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let cut: Vec<&Value> = entries
            .iter()
            .filter(|e| e["status"] == json!("failed"))
            .collect();
        let work = cut
            .iter()
            .find(|e| e["target"] == json!(ids.slow.as_str()))
            .and_then(|e| e["id"].as_i64())
            .unwrap_or_else(|| panic!("a cut call to {}: {entries:?}", ids.slow));
        assert!(
            !cut.iter().any(|e| e["target"] == json!(ids.lead.as_str())),
            "the asker's message was acked, never cut: {cut:?}"
        );
        assert!(
            cut.iter().all(|e| e["outcome"]["error"]
                == json!(fantastic_kernel::executions::cut_by_restart())),
            "{cut:?}"
        );

        // THE LEAD is told its call's outcome is unknown
        let told = asked(&sl, "[restart]").await;
        assert!(
            told.contains(&format!(
                "[reply to {work} \u{b7} {} send] outcome unknown: it may have run, and its result was not stored \u{2192} dead letter {work}; resend or drop",
                ids.slow
            )),
            "{told}"
        );
        // THE ASKER's message is not lost: stored and acked, the boot's pass reads it
        assert!(
            crate::tests::until_request(&sl, |m| Value::Array(m.to_vec()).to_string().contains("question")).await,
            "the lead never read the asker's message"
        );

        // THE CHAIN GOES ON: the lead's resend is answered and reaches it
        let back = asked(&sl, "slept").await;
        assert!(back.contains(&format!("{} send", ids.slow)), "{back}");
        // nothing of the asker was cut, so nothing tells it
        assert!(settle(&kernel).await, "the agents never went quiet");
        assert_eq!(sa.passes_served(), 0, "the asker is told nothing");

        // TOLD ONCE: a reboot of the lead tells it nothing again
        let before = sl.passes_served();
        let r = fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(ids.lead.clone(), json!({"type": "boot"}))])
            .await
            .remove(0);
        assert!(r.result.get("error").is_none(), "{}", r.result);
        assert!(settle(&kernel).await, "the agents never went quiet");
        assert_eq!(sl.passes_served(), before, "no second notice");
    });
}

/// #1153: the first life of the unread case: a message is stored at the asker and acked,
/// its pass held at the request, and nothing is in flight to anyone: no call is cut by the kill.
async fn unread_life(tmp: &TempDir) -> (Value, i64) {
    let (kernel, ids) = world(tmp, None).await;
    assert_eq!(kernel.start(false).await["started"], json!(true));
    let sa = script(&ids.asker, Vec::new(), Duration::ZERO);
    let _held = sa.hold_next();
    let r = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(
            ids.asker.clone(),
            json!({"type": "send", "text": "a question never read", "client_id": "o"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("error").is_none(), "{r}");
    assert!(until_passes(&sa, 1).await, "the message woke no pass");
    kernel.flush_executions().await;
    let tables = fantastic_kernel::test_support::send_settled(
        &kernel,
        vec![Item::new(AgentId::from(MEMORY), json!({"type": "dump"}))],
    )
    .await
    .remove(0)
    .result["tables"]
        .clone();
    (tables, kernel.mint_id() + 1)
}

/// An agent with a message stored and unread at the kill, and no call cut, is told of the
/// restart too; an agent with nothing in flight and nothing unread is not.
#[test]
fn an_agent_with_an_unread_message_at_the_kill_is_told_of_the_restart() {
    let tmp = TempDir::new().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (tables, next_id) = rt.block_on(unread_life(&tmp));
    drop(rt);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (kernel, ids) = world(&tmp, Some(next_id)).await;
        let r = fantastic_kernel::test_support::send_settled(
            &kernel,
            vec![Item::new(
                AgentId::from(MEMORY),
                json!({"type": "inject", "tables": tables}),
            )],
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "{r}");
        let answer = |msgs: &[Value]| -> Option<String> {
            if last(msgs).trim_start().starts_with(RECALL) {
                Some(r#"{"expand": [], "why": "fine"}"#.to_string())
            } else {
                Some(DONE.to_string())
            }
        };
        let sa = script(&ids.asker, Vec::new(), Duration::ZERO);
        *sa.responder.lock().unwrap() = Some(Box::new(answer));
        let sl = script(&ids.lead, Vec::new(), Duration::ZERO);
        *sl.responder.lock().unwrap() = Some(Box::new(answer));
        assert_eq!(kernel.start(true).await["started"], json!(true));
        let told = asked(&sa, "[restart]").await;
        assert!(
            told.contains("1 message(s) to you had arrived and were not read yet"),
            "{told}"
        );
        assert!(settle(&kernel).await, "the agents never went quiet");
        assert_eq!(
            sl.passes_served(),
            0,
            "the lead had nothing in flight and nothing unread: told nothing"
        );
    });
}

/// #1318: killed after an answer was stored and before its calls went out: nothing in the
/// store says they were made, so the agent is told and goes on. An answer whose call was
/// answered, by an ack even, is not told, nor one whose calls bring no reply back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_whose_calls_left_no_trace_is_told_after_the_restart() {
    let payload = json!({"type": "send", "text": "work"});
    let made = call_envelope("w1", payload.clone(), None);
    let ack = "[reply to 7 \u{b7} w1 send]\n{\"accepted\":true}";
    let world = |tag: &'static str, said: String, after: Option<&'static str>| async move {
        let tmp = TempDir::new().unwrap();
        // the rows below are an earlier process's: under the bound this one loads
        let kernel = base_kernel(&tmp, |k| {
            let mut meta = Map::new();
            meta.insert("next_id".to_string(), json!(1000));
            k.restore_counter(&meta);
        })
        .await;
        let id = id_for(&tmp, tag);
        let file = format!("ff_{id}");
        add_file_bridge(&kernel, &file, &tmp.path().join(".fantastic")).await;
        let a = add_backend(&kernel, &id, &file).await;
        let s = script(&a, Vec::new(), Duration::ZERO);
        *s.responder.lock().unwrap() = Some(Box::new(|msgs: &[Value]| {
            let recall = last(msgs).trim_start().starts_with(RECALL);
            let picked = r#"{"expand": [], "why": "fine"}"#;
            Some(if recall { picked } else { DONE }.to_string())
        }));
        let at = |id: i64, mut row: Value| {
            row["id"] = json!(id);
            row
        };
        put_row(
            &kernel,
            &a,
            at(10, json!({"role": "user", "content": "go"})),
        )
        .await;
        let answer = json!({"role": "assistant", "parent": 10, "content": said});
        put_row(&kernel, &a, at(11, answer)).await;
        if let Some(text) = after {
            put_row(
                &kernel,
                &a,
                at(12, json!({"role": "user", "content": text})),
            )
            .await;
        }
        let boot = json!({"type": "boot"});
        fantastic_kernel::test_support::send_settled(&kernel, vec![Item::new(a.clone(), boot)])
            .await;
        assert!(settle(&kernel).await, "the agent never went quiet");
        let requests = s.requests.lock().unwrap();
        requests.iter().map(|m| last(m)).collect::<Vec<_>>()
    };
    let asked = world("rt_unheard", made.clone(), None).await;
    let told = asked
        .iter()
        .filter(|m| m.contains("Your last answer made 1 call(s)"));
    assert_eq!(told.count(), 1, "one pass reads the notice: {asked:?}");
    let asked = world("rt_heard", made, Some(ack)).await;
    assert!(asked.is_empty(), "the call was answered: {asked:?}");
    let asked = world("rt_quiet", call_envelope("w1", payload, Some("null")), None).await;
    assert!(asked.is_empty(), "no reply was to come: {asked:?}");
}
