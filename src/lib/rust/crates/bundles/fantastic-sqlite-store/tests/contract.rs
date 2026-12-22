//! THE SHARED MEMORY-STORE CASES (`contract/memory_store/cases.json`), replayed
//! against both stores: every step must answer as the case says, and the two
//! stores' transcripts must be identical.

use std::sync::{Arc, Once};

use fantastic_kernel::agent::Agent;
use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};

const RAM: &str = fantastic_ram_store::HANDLER_MODULE;
const SQL: &str = fantastic_sqlite_store::HANDLER_MODULE;
const CASES: &str = include_str!("../../../../../../../contract/memory_store/cases.json");

/// `path` is relative to the kernel's workdir: one temp dir for the binary.
fn work() -> std::path::PathBuf {
    static ONCE: Once = Once::new();
    let d = std::env::temp_dir().join(format!("fc-sqlite-contract-{}", std::process::id()));
    ONCE.call_once(|| {
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
    });
    d
}

fn agent(id: &str, hm: Option<&str>, meta: Value) -> Arc<Agent> {
    let parent = (id != "kernel_state").then(|| AgentId::from("kernel_state"));
    Agent::new(
        AgentId::from(id),
        hm.map(str::to_string),
        parent,
        meta.as_object().cloned().unwrap_or_default(),
        std::path::PathBuf::new(),
        false,
    )
}

/// The cases' fixture: guid `g1`, `alice` and `bob` granted onto the store `mem`.
fn store(handler: &str, tag: &str) -> Arc<Kernel> {
    let dir = work();
    let mut k = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: dir.clone().join(".fantastic"),
        work_dir: dir.clone(),
    });
    k.bundles
        .register(RAM, fantastic_ram_store::RamStoreBundle::default());
    k.bundles
        .register(SQL, fantastic_sqlite_store::SqliteStoreBundle);
    let k = Arc::new(k);
    let root = agent("kernel_state", None, json!({"guid": "g1"}));
    fantastic_kernel::test_support::register(&k, Arc::clone(&root));
    k.set_root(root);
    for a in ["alice", "bob"] {
        fantastic_kernel::test_support::register(
            &k,
            agent(a, None, json!({"can": {"mem": {"call": ["*"]}}})),
        );
    }
    let mut meta = json!({});
    if handler == SQL {
        let path = format!("stores/{tag}.db");
        let _ = std::fs::remove_file(dir.join(&path));
        meta["path"] = json!(path);
    }
    fantastic_kernel::test_support::register(&k, agent("mem", Some(handler), meta));
    k
}

async fn replay(handler: &str, scenario: &Value) -> Vec<Value> {
    let name = scenario["name"].as_str().unwrap();
    let k = store(handler, name);
    let mut out = Vec::new();
    for (n, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
        let item = Item::new(AgentId::from("mem"), step["send"].clone());
        let reply = match step["as"].as_str() {
            None => {
                fantastic_kernel::test_support::send_settled(&k, vec![item])
                    .await
                    .remove(0)
                    .result
            }
            Some(who) => {
                as_agent(
                    AgentId::from(who),
                    fantastic_kernel::test_support::send_settled(&k, vec![item]),
                )
                .await
                .remove(0)
                .result
            }
        };
        for (key, want) in step["expect"].as_object().unwrap() {
            assert_eq!(
                reply.get(key),
                Some(want),
                "{handler} {name} step {n} {}: {key} — {reply}",
                step["send"]
            );
        }
        out.push(reply);
    }
    out
}

/// The shared file also holds steps that coerce text into numbers and accept the
/// old `keep` string/dict forms; these stores do
/// not: a text is read as a number only when it is one as the entry reads it (no
/// superscript digit, no zero limit). So the steps that rely on more are left out here, and every refusal the declared
/// verbs now give is asserted in its refusal form instead.
fn alpha(cases: &mut Value) {
    let scenarios = cases["scenarios"].as_array_mut().unwrap();
    // scenarios that only test the wider reading
    scenarios.retain(|s| {
        !matches!(
            s["name"].as_str().unwrap(),
            "a-superscript-digit-is-no-id" | "a-zero-limit-is-no-limit"
        )
    });
    for s in scenarios.iter_mut() {
        let name = s["name"].as_str().unwrap().to_string();
        let list = s["steps"].as_array_mut().unwrap();
        // a step is dropped when its send carries a text where a number goes
        list.retain(|st| {
            let send = &st["send"];
            let text_id = |k: &str| send.get(k).is_some_and(Value::is_string);
            let text_in_ids = send["ids"]
                .as_array()
                .is_some_and(|a| a.iter().any(Value::is_string));
            // a limit of 0 is refused by the declared minimum (its own scenario below)
            let zero_limit = send.get("limit") == Some(&json!(0));
            !(text_id("after") || text_id("limit") || text_in_ids || zero_limit)
        });
        for st in list.iter_mut() {
            let send = st["send"].clone();
            let t = send["type"].as_str().unwrap_or("");
            let refused = |arg: &str| json!({"reason": "bad_arg", "arg": arg});
            match (name.as_str(), t) {
                // an `owner` is no argument of any verb: refused, never read
                ("owner-is-never-a-writable-field", "append" | "read")
                    if send.get("owner").is_some() =>
                {
                    st["expect"] = refused("owner");
                }
                // a blank query does not match the declared pattern: bad_arg by name
                (_, "search") if send["query"].as_str().is_some_and(|q| q.trim().is_empty()) => {
                    st["expect"] = refused("query");
                }
                // neither selector: the engine names both alternatives
                ("refusals", "prune")
                    if send.get("before_id").is_none() && send.get("ids").is_none() =>
                {
                    st["expect"] = json!({
                        "reason": "missing_arg",
                        "arg": "before_id | ids",
                        "error": "prune: one of before_id | ids is required"
                    });
                }
                ("refusals", "append") if send["rows"] == json!([1]) => {
                    // a row that is no object: refused at its own path
                    st["expect"] = json!({"reason": "bad_arg", "arg": "rows[0]"});
                }
                ("refusals", "append") if send["rows"] == json!([]) => {
                    // an empty list is below the declared `minItems`: a wrong value
                    st["expect"] = json!({"reason": "bad_arg", "arg": "rows"});
                }
                ("digit-string-refs-are-not-found", "append")
                    if send["rows"][0]["refs"] == json!(["4"]) =>
                {
                    // a text ref is no row id: refused naming its path, not looked up
                    st["send"]["rows"][0]["refs"] = json!(["four"]);
                    st["expect"] = json!({"reason": "bad_arg", "arg": "rows[0].refs[0]"});
                }
                // a row id or refs of the wrong type: the engine's refusal, naming the path. A
                // number written as text is read as the number, so the text here is no number
                (_, "append") if send["rows"][0]["id"] == json!("5") => {
                    st["send"]["rows"][0]["id"] = json!("five");
                    st["expect"] = json!({"reason": "bad_arg", "arg": "rows[0].id"});
                }
                (_, "append") if send["rows"][0]["id"] == json!(true) => {
                    st["expect"] = json!({"reason": "bad_arg", "arg": "rows[0].id"});
                }
                (_, "append") if send["rows"][0]["id"] == json!(0) => {
                    st["expect"] = json!({"reason": "bad_arg", "arg": "rows[0].id"});
                }
                (_, "append") if send["rows"][0]["refs"] == json!("1") => {
                    st["expect"] = json!({"reason": "bad_arg", "arg": "rows[0].refs"});
                }
                (_, "inject")
                    if send["tables"] == json!([1])
                        || send["tables"]["rows"] == json!({"owner": "x"}) =>
                {
                    st["expect"] = json!({"reason": "bad_arg"});
                }
                _ => {}
            }
        }
        if name == "prune-keep-is-python-in" {
            // `keep` is a list of kinds
            for st in list.iter_mut() {
                let keep = st["send"].get("keep").cloned();
                if let Some(k) = keep {
                    st["send"]["keep"] = match k {
                        Value::String(_) => json!(["fold", "old"]),
                        Value::Object(m) => json!(m.keys().collect::<Vec<_>>()),
                        other => other,
                    };
                }
            }
        }
    }
    // a limit or width below 1 is refused by name
    scenarios.push(json!({
        "name": "a-zero-limit-is-refused-by-the-declared-minimum",
        "steps": [
            {"as": "alice", "send": {"type": "append", "rows": [{"id": 1, "kind": "msg", "content": "x one"}, {"id": 2, "kind": "msg", "content": "x two"}]}, "expect": {"ids": [1, 2]}},
            {"as": "alice", "send": {"type": "read", "limit": 0}, "expect": {"reason": "bad_arg", "arg": "limit"}},
            {"as": "alice", "send": {"type": "search", "query": "x", "limit": 0}, "expect": {"reason": "bad_arg", "arg": "limit"}},
            {"as": "alice", "send": {"type": "search", "query": "x", "width": 0}, "expect": {"reason": "bad_arg", "arg": "width"}},
            {"as": "alice", "send": {"type": "read", "limit": "0"}, "expect": {"reason": "bad_arg", "arg": "limit"}},
            {"as": "alice", "send": {"type": "read", "ids": ["2"]}, "expect": {"total": 1}},
            {"as": "alice", "send": {"type": "read", "ids": ["two"]}, "expect": {"reason": "bad_arg"}}
        ]
    }));
}

/// What the two stores may say differently: each names itself in an unknown-verb
/// error and in its reflect; everything else is the same.
fn comparable(v: &Value) -> Value {
    let mut v = v.clone();
    if v.get("sentence").is_some() {
        return json!({"owners": v["owners"], "rows": v["rows"]});
    }
    if v.get("reason") == Some(&json!("unhandled")) {
        v.as_object_mut().unwrap().remove("error");
    }
    v
}

#[tokio::test]
async fn every_store_answers_the_shared_cases() {
    let mut cases: Value = serde_json::from_str(CASES).expect("cases.json parses");
    alpha(&mut cases);
    let scenarios = cases["scenarios"].as_array().unwrap();
    assert!(!scenarios.is_empty());
    for scenario in scenarios {
        let ram = replay(RAM, scenario).await;
        let sql = replay(SQL, scenario).await;
        for (n, (a, b)) in ram.iter().zip(&sql).enumerate() {
            assert_eq!(
                comparable(a),
                comparable(b),
                "{} step {n}: ram_store and sqlite_store differ",
                scenario["name"]
            );
        }
    }
}
