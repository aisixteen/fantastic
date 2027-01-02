//! py_agent: real programs (python,
//! speaking the reference helper), each run by an agent created directly.

use super::*;
use fantastic_kernel::{Agent, Item};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;

/// The canonical reference helper a program imports (the bundle's own file).
const HELPER: &str = include_str!("../res/fantastic_agent.py");

const ECHO: &str = r#"import os, sys, time
import fantastic_agent as fa

def echo(p):
    fa.emit({"type": "echoed", "text": p.get("text")})
    return {"echo": p.get("text"), "pid": os.getpid()}

def die(p):
    sys.stderr.write("dying on purpose\n")
    sys.stderr.flush()
    os._exit(3)

def chatty(p):
    sys.stdout.write("x" * 300000)
    sys.stdout.flush()
    return {"chatted": True}

def slow(p):
    time.sleep(30)
    return {"late": True}

fa.serve({"echo": echo, "die": die, "slow": slow, "chatty": chatty})
"#;

fn none() -> Value {
    json!({"type": "object", "properties": {}, "additionalProperties": false})
}

fn verb(doc: &str, schema: Value) -> Value {
    json!({"doc": doc, "schema": schema})
}

/// The program's four verbs, as an agent's record declares them.
fn verbs() -> Value {
    json!({
        "echo": verb("Echoes the text. Returns {echo, pid}.", json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"], "additionalProperties": false})),
        "die": verb("The program exits.", none()),
        "slow": verb("Sleeps 30 s.", none()),
        "chatty": verb("Writes 300 kB to stdout.", none()),
    })
}

/// Write the program's folder `<tmp>/<name>/` with the helper and `program`.
fn folder_of(tmp: &TempDir, name: &str, program: &str) -> PathBuf {
    let folder = tmp.path().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("fantastic_agent.py"), HELPER).unwrap();
    std::fs::write(folder.join("agent.py"), program).unwrap();
    folder
}

/// The record fields that make an agent run `agent.py` in `folder` (the folder as the
/// test wrote it; [`create`] names it under the file agent's root, makes the two bridges
/// hands `inherit_env` to the exec agent, whose it is, and gives it the same `can`).
fn fields(folder: &Path, verbs: Value) -> Value {
    json!({
        "command": "python3",
        "args": ["agent.py"],
        "folder": folder.to_string_lossy(),
        "exec_bridge_id": "an_exec",
        "file_bridge_id": "a_files",
        "verbs": verbs,
        "inherit_env": ["PATH"],
    })
}

/// A kernel on disk (work folder = `tmp`) with the program agent and the two bundles it
/// goes through.
fn kernel_for(tmp: &TempDir) -> Arc<Kernel> {
    let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
        state_dir: tmp.path().join(".fantastic"),
        work_dir: tmp.path().to_path_buf(),
    });
    kernel
        .bundles
        .register(HANDLER_MODULE, PyAgentBundle::default());
    kernel.bundles.register(
        fantastic_exec_bridge::HANDLER_MODULE,
        fantastic_exec_bridge::ExecBridgeBundle,
    );
    kernel.bundles.register(
        fantastic_file::HANDLER_MODULE,
        fantastic_file::FileBundle::default(),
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
    kernel.set_root(root);
    kernel
}

async fn call(kernel: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(target), payload).with_timeout(20.0)],
    )
    .await
    .remove(0)
    .result
}

/// The folder `abs` as a path under the work folder.
fn under(kernel: &Kernel, abs: &str) -> String {
    let root = kernel.work_dir().unwrap();
    let rel = Path::new(abs).strip_prefix(&root).unwrap_or(Path::new(abs));
    rel.to_string_lossy().to_string()
}

/// Create program agent `id` with its two bridges as its children, in the one call: the
/// exec agent `<id>_exec` (its folder the program's, every command allowed, `inherit_env`
/// as `fields` names it, the program agent's own `can`, and the one line that lets it
/// answer its parent) and
/// the file agent `<id>_files` over the work folder.
async fn create(kernel: &Arc<Kernel>, id: &str, fields: Value) -> Value {
    let mut f = fields.as_object().unwrap().clone();
    let folder = f
        .get("folder")
        .and_then(Value::as_str)
        .map(|a| under(kernel, a));
    if let Some(rel) = &folder {
        f.insert("folder".into(), json!(rel));
    }
    // the program calls as the exec agent: it holds the same lines, under its parent's
    let mut can = f.get("can").cloned().unwrap_or_else(|| json!({}));
    can["$parent"] = json!({"call": ["result"]});
    let (exec, files) = (format!("{id}_exec"), format!("{id}_files"));
    let mut runner = json!({"id": exec, "handler_module": fantastic_exec_bridge::HANDLER_MODULE,
        "cwd": folder.unwrap_or_else(|| ".".to_string()), "allowed": [".*"], "can": can});
    if let Some(names) = f.remove("inherit_env") {
        runner["inherit_env"] = names;
    }
    for (field, bridge) in [("exec_bridge_id", &exec), ("file_bridge_id", &files)] {
        if f.contains_key(field) || f.contains_key("starter") {
            f.insert(field.into(), json!(bridge));
        }
    }
    f.insert(
        "agents".into(),
        json!([runner, {"id": files, "handler_module": fantastic_file::HANDLER_MODULE, "root": ".", "allow": ["."]}]),
    );
    create_raw(kernel, id, Value::Object(f)).await
}

/// `create_agent` of program agent `id` with `fields` as they are.
async fn create_raw(kernel: &Arc<Kernel>, id: &str, fields: Value) -> Value {
    let mut payload = json!({"type": "create_agent", "parent_id": "kernel_state", "handler_module": HANDLER_MODULE, "id": id});
    payload
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    call(kernel, "kernel_state", payload).await
}

/// An agent running `program` from its own folder, with `verbs`.
async fn spawn(
    kernel: &Arc<Kernel>,
    tmp: &TempDir,
    id: &str,
    program: &str,
    verbs: Value,
) -> Value {
    let folder = folder_of(tmp, id, program);
    create(kernel, id, fields(&folder, verbs)).await
}

async fn delete(kernel: &Arc<Kernel>, id: &str) {
    let _ = call(
        kernel,
        "kernel_state",
        json!({"type": "delete_agent", "id": id}),
    )
    .await;
}

fn alive(pid: i64) -> bool {
    // the kernel's own probe: kill(pid, 0) on unix, the process handle on Windows
    fantastic_kernel::lock::pid_alive(pid as u32)
}

async fn gone(pid: i64) -> bool {
    for _ in 0..50 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_runs_its_program_and_answers_the_records_verbs() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let r = spawn(&kernel, &tmp, "rs_e1", ECHO, verbs()).await;
    assert_eq!(r["id"], "rs_e1", "{r}");
    let watcher = AgentId::from("_t_watch");
    let mut rx = kernel.ensure_inbox(&watcher);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from("rs_e1"), watcher))
            .await
            .is_none()
    );
    let out = call(&kernel, "rs_e1", json!({"type": "echo", "text": "hi"})).await;
    assert_eq!(out["echo"], "hi", "{out}");
    assert_ne!(
        out["pid"].as_i64(),
        Some(i64::from(std::process::id() as i32))
    );
    let mut seen = false;
    for _ in 0..40 {
        if let Ok(Some(item)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            if item.payload["type"] == "echoed" && item.payload["text"] == "hi" {
                seen = true;
                break;
            }
        }
    }
    assert!(
        seen,
        "the program's emit must reach the instance's watchers"
    );
    let rf = call(&kernel, "rs_e1", json!({"type": "reflect"})).await;
    assert_eq!(rf["program"], "running", "{rf}");
    assert!(rf["security"].as_str().unwrap().contains("OS rights"));
    delete(&kernel, "rs_e1").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_records_verbs_are_the_agents_dynamic_verbs() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_d1", ECHO, verbs()).await;
    let d = call(
        &kernel,
        "rs_d1",
        json!({"type": "reflect", "tier": "oneliners"}),
    )
    .await;
    let echo = d["verbs"]["echo"].as_str().unwrap_or_default();
    assert!(echo.contains("Echoes the text"), "{d}");
    assert!(echo.contains("text"), "{d}");
    for verb in ["boot", "shutdown", "reflect", "die", "slow", "chatty"] {
        assert!(d["verbs"].get(verb).is_some(), "{verb}: {d}");
    }
    delete(&kernel, "rs_d1").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_program_that_serves_other_verbs_than_declared_stops_saying_so() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let mut v = verbs();
    v["extra"] = verb("Extra.", none());
    spawn(&kernel, &tmp, "rs_l1", ECHO, v).await;
    let out = call(&kernel, "rs_l1", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(out["reason"], "transport_closed", "{out}");
    assert!(
        out["error"].as_str().unwrap().contains("must match"),
        "{out}"
    );
    let rf = call(&kernel, "rs_l1", json!({"type": "reflect"})).await;
    assert_eq!(rf["program"], "stopped");
    assert!(rf["program_error"].as_str().unwrap().contains("must match"));
    delete(&kernel, "rs_l1").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exit_settles_the_call_and_nothing_respawns() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_m1", ECHO, verbs()).await;
    let out = call(&kernel, "rs_m1", json!({"type": "die"})).await;
    assert_eq!(out["reason"], "transport_closed", "{out}");
    assert!(
        out["error"].as_str().unwrap().contains("exited (code 3)"),
        "{out}"
    );
    // THE EXIT SETTLES AT ONCE (#1267): the program's last stderr line may come after
    // it, and is kept when it does. The test waits for that line, told as the tail's
    // change, not for the exit.
    let mut tail = run_of(&kernel, &AgentId::from("rs_m1"))
        .expect("the run")
        .stderr
        .subscribe();
    tokio::time::timeout(
        Duration::from_secs(20),
        tail.wait_for(|t| t.contains("dying on purpose")),
    )
    .await
    .expect("the stderr line came")
    .expect("the tail is kept");
    let rf = call(&kernel, "rs_m1", json!({"type": "reflect"})).await;
    assert!(
        rf["stderr_tail"]
            .as_str()
            .unwrap_or("")
            .contains("dying on purpose"),
        "{rf}"
    );
    let again = call(&kernel, "rs_m1", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(again["reason"], "transport_closed");
    assert!(
        again["hint"].as_str().unwrap().contains("nothing respawns"),
        "{again}"
    );
    delete(&kernel, "rs_m1").await;
}

/// A start the exec agent refuses (a bare command, and its record lets no PATH through)
/// leaves that refusal as the answer of every call, not the respawn hint: it names the
/// exec agent and the verb, and keeps the exec agent's reason and hint.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_start_is_what_a_call_answers() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_nb", ECHO);
    let mut f = fields(&folder, verbs());
    f.as_object_mut().unwrap().remove("inherit_env");
    create(&kernel, "rs_nb", f).await;
    let out = call(&kernel, "rs_nb", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(out["reason"], "missing_arg", "{out}");
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .starts_with("rs_nb: rs_nb_exec refused start: "),
        "{out}"
    );
    assert!(
        out["hint"].as_str().unwrap().contains("inherit_env"),
        "{out}"
    );
    let rf = call(&kernel, "rs_nb", json!({"type": "reflect"})).await;
    assert_eq!(rf["program"], "stopped", "{rf}");
    assert!(
        rf["program_error"]
            .as_str()
            .unwrap()
            .contains("refused start"),
        "{rf}"
    );
    let st = call(&kernel, "rs_nb_exec", json!({"type": "status"})).await;
    assert_eq!(st["jobs"], json!([]), "nothing runs: {st}");
    delete(&kernel, "rs_nb").await;
}

/// A `shutdown` call with no reason stops the program at that call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_without_a_reason_stops_the_program() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_n1", ECHO, verbs()).await;
    let first = call(&kernel, "rs_n1", json!({"type": "echo", "text": "a"})).await;
    assert_eq!(first["echo"], "a", "{first}");
    let a = kernel.resolve_target("rs_n1").unwrap();
    fantastic_kernel::test_support::bookkeeping(&kernel, &a, json!({"type": "shutdown"})).await;
    let after = call(&kernel, "rs_n1", json!({"type": "echo", "text": "b"})).await;
    assert_eq!(after["reason"], "transport_closed", "{after}");
    delete(&kernel, "rs_n1").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_kills_the_program() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_k1", ECHO, verbs()).await;
    let pid = call(&kernel, "rs_k1", json!({"type": "echo", "text": "x"})).await["pid"]
        .as_i64()
        .unwrap();
    delete(&kernel, "rs_k1").await;
    assert!(gone(pid).await, "program {pid} still alive after delete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_the_programs_task_kills_the_program() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_c1", ECHO, verbs()).await;
    let pid = call(&kernel, "rs_c1", json!({"type": "echo", "text": "x"})).await["pid"]
        .as_i64()
        .unwrap();
    let ps = call(&kernel, "kernel", json!({"type": "ps"})).await;
    let prog = ps["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["agent"] == "rs_c1" && t["verb"] == "program")
        .cloned()
        .unwrap();
    let _ = call(
        &kernel,
        "kernel",
        json!({"type": "cancel", "task_id": prog["id"]}),
    )
    .await;
    assert!(gone(pid).await, "program {pid} still alive after cancel");
    let out = call(&kernel, "rs_c1", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(out["reason"], "transport_closed", "{out}");
    assert!(
        out["error"].as_str().unwrap().contains("cancelled"),
        "{out}"
    );
    delete(&kernel, "rs_c1").await;
}

/// A create whose program settings do not hold is refused, naming the field.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_with_unusable_program_settings_is_refused() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_bad", ECHO);
    let good = fields(&folder, verbs());
    let cases = [
        ("command", "command: required"),
        ("folder", "folder: required"),
        ("exec_bridge_id", "exec_bridge_id: required — "),
        ("file_bridge_id", "file_bridge_id: required — "),
        ("verbs", "verbs: required"),
    ];
    for (drop, fragment) in cases {
        let mut f = good.clone();
        f.as_object_mut().unwrap().remove(drop);
        let r = create(&kernel, "rs_b1", f).await;
        assert_eq!(r["reason"], "invalid_meta", "{drop}: {r}");
        assert!(
            r["error"].as_str().unwrap().contains(fragment),
            "{drop}: {r}"
        );
    }
    // neither bridge named: one refusal says both, and what they are
    let mut f = rec(good.clone());
    f.remove("exec_bridge_id");
    f.remove("file_bridge_id");
    let r = create_raw(&kernel, "rs_b1", Value::Object(f)).await;
    let e = r["error"].as_str().unwrap_or_default();
    assert!(
        e.contains("exec_bridge_id, file_bridge_id: required — ")
            && e.contains("Create this agent first")
            && e.contains("its own `create_agent`"),
        "{r}"
    );
    assert!(!kernel.exists("rs_b1"));
    let mut f = good.clone();
    f["verbs"] = json!({});
    let r = create(&kernel, "rs_b1", f).await;
    assert!(
        r["error"].as_str().unwrap().contains("verbs: required"),
        "{r}"
    );
    // a verb the kernel answers (reflect…) cannot be the program's
    let mut f = good.clone();
    f["verbs"] = json!({"reflect": verb("d", json!({"type": "object"}))});
    let r = create(&kernel, "rs_b1", f).await;
    assert!(
        r["error"].as_str().unwrap().contains("reflect")
            && r["error"]
                .as_str()
                .unwrap()
                .contains("answered by the kernel"),
        "{r}"
    );
}

/// `args` is a list of texts: any other value is refused, by the record's declaration at the
/// create and by the start's own read of a record that is already there. None is no argument.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn args_that_are_no_list_of_texts_are_refused() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_args", ECHO);
    let good = fields(&folder, verbs());
    for args in [
        json!("agent.py"),
        json!(["agent.py", 7]),
        json!({"0": "agent.py"}),
    ] {
        let mut f = good.clone();
        f["args"] = args.clone();
        assert_eq!(
            Spec::of(&rec(f.clone())).err().as_deref(),
            Some("args: a list of strings"),
            "{args}"
        );
        let r = create(&kernel, "rs_args", f).await;
        assert_eq!(r["reason"], "bad_arg", "{args}: {r}");
        assert!(!kernel.exists("rs_args"), "{args}");
    }
    let argv = |args: Value| {
        let mut f = good.clone();
        f["args"] = args;
        Spec::of(&rec(f)).map(|s| s.argv)
    };
    assert_eq!(argv(Value::Null), Ok(vec!["python3".to_string()]));
    assert_eq!(
        argv(json!(["agent.py", "-v"])),
        Ok(["python3", "agent.py", "-v"].map(str::to_string).to_vec())
    );
}

/// A record already in the tree that names no program (it was never checked at a create):
/// its boot is refused naming the field, and every call answers with that refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_that_names_no_program_is_refused_at_its_boot() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_old", ECHO);
    let mut meta = rec(fields(&folder, verbs()));
    meta.remove("command");
    fantastic_kernel::test_support::register(
        &kernel,
        Agent::new(
            AgentId::from("rs_old"),
            Some(HANDLER_MODULE.to_string()),
            Some(AgentId::from("kernel_state")),
            meta,
            tmp.path().join(".fantastic").join("rs_old"),
            false,
        ),
    );
    let boot = call(&kernel, "rs_old", json!({"type": "boot"})).await;
    assert_eq!(boot["reason"], "missing_arg", "{boot}");
    assert!(
        boot["error"]
            .as_str()
            .unwrap()
            .starts_with("rs_old: command: required"),
        "{boot}"
    );
    let r = call(&kernel, "rs_old", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(r, boot);
    let r = call(&kernel, "rs_old", json!({"type": "reflect"})).await;
    assert_eq!(r["program"], "not started", "{r}");
}

/// An agent whose record names a renderer may declare no verbs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_renderer_agent_may_declare_no_verbs() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_pane", ECHO);
    let mut f = fields(&folder, json!({}));
    f["renderer"] = json!("renderer.js");
    let r = create(&kernel, "rs_pn1", f).await;
    assert_eq!(r["id"], "rs_pn1", "{r}");
    delete(&kernel, "rs_pn1").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chatty_program_does_not_block_on_its_own_output() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_ch1", ECHO, verbs()).await;
    let out = call(&kernel, "rs_ch1", json!({"type": "chatty"})).await;
    assert_eq!(out, json!({"chatted": true}), "{out}");
    delete(&kernel, "rs_ch1").await;
}

/// A call the program does not serve is refused by the agent's own entry, naming
/// what it answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_verb_is_refused_by_the_entry() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_s1", ECHO, verbs()).await;
    let out = call(&kernel, "rs_s1", json!({"type": "frob"})).await;
    assert_eq!(out["reason"], "unhandled", "{out}");
    assert_eq!(out["verb"], "frob", "{out}");
    for verb in ["echo", "die", "slow", "chatty"] {
        assert!(out["error"].as_str().unwrap().contains(verb), "{out}");
    }
    // `boot` takes no argument, `shutdown` only a reason: refused by name
    let out = call(&kernel, "rs_s1", json!({"type": "boot", "now": true})).await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
    assert_eq!(out["arg"], "now", "{out}");
    let out = call(&kernel, "rs_s1", json!({"type": "shutdown", "reason": 5})).await;
    assert_eq!(out["reason"], "bad_arg", "{out}");
    assert_eq!(out["arg"], "reason", "{out}");
    assert_eq!(Handler::verbs(&PyAgentBundle::default()).len(), 3);
    delete(&kernel, "rs_s1").await;
}

// ─── the web side: the renderer's calls and the renderer ────────────────────────

/// A program with a web side: `ping` answers the renderer's payload back.
const WEB: &str = r#"import fantastic_agent as fa

def echo(p):
    return {"echo": p.get("text")}

def ping(p):
    fa.emit({"type": "pinged", "n": p.get("n")})
    return {"web": p}

fa.serve({"echo": echo, "ping": ping})
"#;

fn echo_ping() -> Value {
    json!({
        "echo": verb("Echoes the text. Returns {echo}.", json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"], "additionalProperties": false})),
        "ping": verb("Answers its payload back. Returns {web}.", json!({"type": "object", "properties": {"n": {"type": "integer"}}, "additionalProperties": false})),
    })
}

/// The renderer's `agent.call(payload)` is a call of the program's own verb, answered by
/// its handler; its declared arguments judge it before the program is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_renderers_call_is_the_programs_own_verb() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_w1", WEB, echo_ping()).await;
    let out = call(&kernel, "rs_w1", json!({"type": "ping", "n": 7})).await;
    assert_eq!(out, json!({"web": {"type": "ping", "n": 7}}), "{out}");
    let echo = call(&kernel, "rs_w1", json!({"type": "echo", "text": "a"})).await;
    assert_eq!(echo, json!({"echo": "a"}), "{echo}");
    // the declared shape: an argument it does not take never reaches the program
    let bad = call(&kernel, "rs_w1", json!({"type": "ping", "zz": 1})).await;
    assert!(bad.get("error").is_some(), "{bad}");
    delete(&kernel, "rs_w1").await;
}

fn rec(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

/// What the registered bundle draws for agent `id` now.
fn source(kernel: &Kernel, id: &str) -> Option<String> {
    let record = kernel.resolve_target(id).unwrap().record().meta;
    kernel
        .bundles
        .get(HANDLER_MODULE)
        .unwrap()
        .renderer(&record)
}

/// THE RENDERER'S FILE is the one the record names under the file agent's root: `folder`
/// and `renderer` joined. A name that leaves the folder (absolute, `..`), an empty one, a
/// record with no folder or no file agent names none.
#[test]
fn the_renderer_file_is_named_under_the_file_agents_root() {
    let of = |v: Value| redraw::Target::of(&rec(v)).map(|t| t.key());
    let full = |renderer: Value| {
        of(json!({"folder": "progs/a", "file_bridge_id": "fb", "renderer": renderer}))
    };
    assert_eq!(
        full(json!("renderer.js")).as_deref(),
        Some("fb\nprogs/a/renderer.js")
    );
    assert_eq!(
        full(json!("./web/r.js")).as_deref(),
        Some("fb\nprogs/a/web/r.js")
    );
    for p in ["../secret.js", "web/../../secret.js", "/etc/secret.js", ""] {
        assert!(full(json!(p)).is_none(), "{p} must not be read");
    }
    assert!(full(json!(5)).is_none());
    assert!(of(json!({"folder": "progs/a", "file_bridge_id": "fb"})).is_none());
    assert!(of(json!({"file_bridge_id": "fb", "renderer": "renderer.js"})).is_none());
    assert!(of(json!({"folder": "progs/a", "renderer": "renderer.js"})).is_none());
}

/// A record whose renderer file is missing, or that names none, draws nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_renderer_file_draws_nothing() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_rn", WEB);
    let mut f = fields(&folder, echo_ping());
    f["renderer"] = json!("gone.js");
    create(&kernel, "rs_rn", f).await;
    call(&kernel, "rs_rn", json!({"type": "echo", "text": "up"})).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(source(&kernel, "rs_rn").is_none());
    delete(&kernel, "rs_rn").await;
}

/// An agent's record names the renderer: the registered bundle reads it from the
/// agent's own record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_draws_the_renderer_its_record_names() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_dr1", WEB);
    std::fs::write(
        folder.join("renderer.js"),
        "export function mount(ctx) {}\n",
    )
    .unwrap();
    let mut f = fields(&folder, echo_ping());
    f["renderer"] = json!("renderer.js");
    create(&kernel, "rs_dr1", f).await;
    let record = kernel.resolve_target("rs_dr1").unwrap().record().meta;
    assert_eq!(record["renderer"], "renderer.js", "{record:?}");
    // read through the file agent, a moment after the boot
    wait_for(|| source(&kernel, "rs_dr1").is_some()).await;
    assert_eq!(
        source(&kernel, "rs_dr1").as_deref(),
        Some("export function mount(ctx) {}\n")
    );
    // the file agent read it: with its root elsewhere the same record draws nothing
    let up = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": "rs_dr1_files", "root": "rs_dr1/nowhere"}),
    )
    .await;
    assert!(up.get("error").is_none(), "{up}");
    std::fs::write(folder.join("renderer.js"), "export function mount(c) {}\n").unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_ne!(
        source(&kernel, "rs_dr1").as_deref(),
        Some("export function mount(c) {}\n"),
        "a file outside what the file agent serves is not read"
    );
    delete(&kernel, "rs_dr1").await;
}

/// A live agent's `update_agent {renderer}` (a coding agent's new renderer): the record
/// holds the new name and the bundle reads the new file, so the canvas's `redraw` (and a
/// reload) draws it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_updated_renderer_is_the_one_drawn() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_dr2", WEB);
    std::fs::write(
        folder.join("renderer.js"),
        "export function mount(ctx) { /* v1 */ }\n",
    )
    .unwrap();
    std::fs::write(
        folder.join("renderer_v2.js"),
        "export function mount(ctx) { /* v2 */ }\n",
    )
    .unwrap();
    let mut f = fields(&folder, echo_ping());
    f["renderer"] = json!("renderer.js");
    create(&kernel, "rs_dr2", f).await;
    let up = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": "rs_dr2", "renderer": "renderer_v2.js"}),
    )
    .await;
    assert_eq!(up["updated"], true, "{up}");
    let record = kernel.resolve_target("rs_dr2").unwrap().record().meta;
    assert_eq!(record["renderer"], "renderer_v2.js", "{record:?}");
    wait_for(|| source(&kernel, "rs_dr2").is_some_and(|t| t.contains("v2"))).await;
    delete(&kernel, "rs_dr2").await;
}

/// An agent born from a starter: its first boot writes the starter's files into its new
/// folder and its program settings on its own record, then runs the program.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_born_from_a_starter_writes_its_program_and_runs_it() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = tmp.path().join("programs").join("py_s1");
    let r = create(
        &kernel,
        "py_s1",
        json!({"starter": "python_agent", "folder": folder.to_string_lossy(), "inherit_env": ["PATH"]}),
    )
    .await;
    assert_eq!(r["id"], "py_s1", "{r}");
    // the first call, made while the files are still being written: it waits for the start
    let out = call(&kernel, "py_s1", json!({"type": "hello", "name": "s"})).await;
    assert_eq!(out["greeting"], "hello, s", "{out}");
    assert!(folder.join("agent.py").is_file());
    let meta = kernel.resolve_target("py_s1").unwrap().record().meta;
    assert_eq!(meta["command"], "python3");
    assert_eq!(meta["renderer"], "renderer.js");
    assert!(meta.get("can").is_none(), "a starter sets no grant");
    delete(&kernel, "py_s1").await;
    // a starter goes in a new folder only: one the file agent lists is refused
    let r = create(
        &kernel,
        "py_s1b",
        json!({"starter": "python_agent", "folder": folder.to_string_lossy(), "inherit_env": ["PATH"]}),
    )
    .await;
    assert_eq!(r["id"], "py_s1b", "{r}");
    let out = call(&kernel, "py_s1b", json!({"type": "reflect"})).await;
    wait_for(|| run_of(&kernel, &AgentId::from("py_s1b")).is_some_and(|r| r.stopped())).await;
    let out2 = call(&kernel, "py_s1b", json!({"type": "reflect"})).await;
    assert!(
        out2["program_error"]
            .as_str()
            .unwrap_or_default()
            .contains("already exists"),
        "{out} {out2}"
    );
    delete(&kernel, "py_s1b").await;
}

/// A starter that is not one py_agent ships, or no folder for it, is refused at the create.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_starter_or_no_folder_is_refused() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let r = create(
        &kernel,
        "py_s2",
        json!({"starter": "nope", "folder": tmp.path().join("x").to_string_lossy()}),
    )
    .await;
    assert!(
        r["error"]
            .as_str()
            .unwrap_or_default()
            .contains("python_agent"),
        "{r}"
    );
    let r = create(&kernel, "py_s3", json!({"starter": "python_agent"})).await;
    assert!(
        r["error"].as_str().unwrap_or_default().contains("folder"),
        "{r}"
    );
}

/// A starter with a `command` beside it would write no file and run a program that is not
/// there: it is refused at the create, and the agent it made keeps its own `command` later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_starter_with_a_command_is_refused_at_the_create() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = tmp.path().join("py_s4");
    let born = json!({"starter": "python_agent", "folder": folder.to_string_lossy(), "inherit_env": ["PATH"]});
    let mut both = born.clone();
    both["command"] = json!("python3");
    both["verbs"] = verbs();
    let r = create(&kernel, "py_s4", both).await;
    assert_eq!(r["reason"], "invalid_meta", "{r}");
    assert!(
        r["error"]
            .as_str()
            .unwrap_or_default()
            .contains("leave out `command`"),
        "{r}"
    );
    assert!(!kernel.exists("py_s4") && !folder.exists());
    create(&kernel, "py_s4", born).await;
    wait_for(|| {
        kernel
            .resolve_target("py_s4")
            .is_some_and(|a| a.record().meta.contains_key("command"))
    })
    .await;
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": "py_s4", "command": "python3", "args": ["agent.py"]}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    delete(&kernel, "py_s4").await;
}

/// A MISSING `folder` is named, not the program that is there: its file agent has none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_folder_is_named_not_the_command() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let gone = tmp.path().join("no_such_dir");
    create(&kernel, "py_gone", fields(&gone, verbs())).await;
    let r = call(&kernel, "py_gone", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(r["reason"], "not_found", "{r}");
    let e = r["error"].as_str().unwrap_or_default();
    assert!(
        e.starts_with("py_gone: py_gone_files refused list: "),
        "{r}"
    );
    assert!(e.contains("no_such_dir") && !e.contains("python3"), "{r}");
}

/// Waits until `held`; the test fails after 10 s.
async fn wait_for(held: impl Fn() -> bool) {
    for _ in 0..200 {
        if held() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not in 10 s");
}

/// A RENDERER WRITTEN AFTER THE AGENT IS THERE is announced as an update of its `renderer`,
/// with its program running or not, its folder there or not: once for each new text, and
/// never for a text it already had.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_renderer_file_is_told_as_a_change_of_the_record() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&told);
    kernel.add_state_subscriber(Arc::new(move |ev: &Value, _| {
        if ev["kind"] == "updated" && ev["changed"] == json!(["renderer"]) {
            let id = ev["agent_id"].as_str().unwrap_or_default();
            seen.lock().unwrap().push(id.to_string());
        }
    }));
    let of = |id: &str| told.lock().unwrap().iter().filter(|x| *x == id).count();
    // one whose program cannot start (no such folder yet), one that runs
    let late = tmp.path().join("deep").join("late");
    let mut f = fields(&late, verbs());
    f["renderer"] = json!("renderer.js");
    create(&kernel, "py_late", f).await;
    let runs = folder_of(&tmp, "py_runs", ECHO);
    std::fs::write(runs.join("renderer.js"), "// 0\n").unwrap();
    let mut f = fields(&runs, verbs());
    f["renderer"] = json!("renderer.js");
    create(&kernel, "py_runs", f).await;
    call(&kernel, "py_runs", json!({"type": "echo", "text": "up"})).await;

    std::fs::create_dir_all(&late).unwrap();
    std::fs::write(late.join("renderer.js"), "// 1\n").unwrap();
    std::fs::write(runs.join("renderer.js"), "// 1\n").unwrap();
    wait_for(|| of("py_late") == 1 && of("py_runs") == 1).await;

    // the same text again, and another file: nothing to draw
    std::fs::write(runs.join("renderer.js"), "// 1\n").unwrap();
    std::fs::write(runs.join("agent.py"), ECHO).unwrap();
    // saved the way an editor does, a new file renamed over the old
    std::fs::write(runs.join("new.js"), "// 2\n").unwrap();
    std::fs::rename(runs.join("new.js"), runs.join("renderer.js")).unwrap();
    wait_for(|| of("py_runs") == 2).await;

    // a program started again follows the same file once
    call(
        &kernel,
        "py_runs",
        json!({"type": "shutdown", "reason": "again"}),
    )
    .await;
    call(&kernel, "py_runs", json!({"type": "boot"})).await;
    std::fs::write(runs.join("renderer.js"), "// 3\n").unwrap();
    wait_for(|| of("py_runs") == 3).await;
    delete(&kernel, "py_runs").await;
    delete(&kernel, "py_late").await;
}

/// `restart: true`: a program that exits on its own is started again after the backoff
/// (1 s, then 2 s), and answers again from a new process; deleting the agent while it
/// waits starts nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_program_with_restart_true_is_started_again_after_it_exits() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_r1", ECHO);
    let mut f = fields(&folder, verbs());
    f["restart"] = json!(true);
    create(&kernel, "rs_r1", f).await;
    let echo = |k: Arc<Kernel>| async move {
        call(&k, "rs_r1", json!({"type": "echo", "text": "x"})).await
    };
    let first = echo(Arc::clone(&kernel)).await["pid"]
        .as_i64()
        .expect("first pid");
    let out = call(&kernel, "rs_r1", json!({"type": "die"})).await;
    assert_eq!(out["reason"], "transport_closed", "{out}");
    let refused = echo(Arc::clone(&kernel)).await;
    assert!(
        refused["hint"]
            .as_str()
            .unwrap_or("")
            .contains("restart: true"),
        "{refused}"
    );
    let mut second = None;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Some(p) = echo(Arc::clone(&kernel)).await["pid"].as_i64() {
            second = Some(p);
            break;
        }
    }
    let second = second.expect("the program was never started again");
    assert_ne!(second, first, "a new process");
    assert!(gone(first).await, "the first process is gone");
    // the second quick exit waits 2 s; `restart: false` set inside the wait starts nothing
    let _ = call(&kernel, "rs_r1", json!({"type": "die"})).await;
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": "rs_r1", "restart": false}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    tokio::time::sleep(Duration::from_millis(2_600)).await;
    let stopped = |k: &Arc<Kernel>, id: &str| {
        run_of(k, &AgentId::from(id)).is_none_or(|r| *r.phase.borrow() == Phase::Stopped)
    };
    assert!(
        stopped(&kernel, "rs_r1"),
        "nothing started after restart: false"
    );
    // deleting the agent inside the wait starts nothing
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": "rs_r1", "restart": true}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    delete(&kernel, "rs_r1").await;
    let mut f = fields(&folder, verbs());
    f["restart"] = json!(true);
    create(&kernel, "rs_r2", f.clone()).await;
    let _ = call(&kernel, "rs_r2", json!({"type": "die"})).await;
    delete(&kernel, "rs_r2").await;
    tokio::time::sleep(Duration::from_millis(1_600)).await;
    assert!(
        run_of(&kernel, &AgentId::from("rs_r2")).is_none(),
        "nothing started after delete"
    );
    // an agent created again under the id inside the wait is never started by the old run's wait
    create(&kernel, "rs_r3", f).await;
    let p3 = echo_pid(&kernel, "rs_r3").await;
    let _ = call(&kernel, "rs_r3", json!({"type": "die"})).await;
    delete(&kernel, "rs_r3").await;
    let mut g = fields(&folder, verbs());
    g["restart"] = json!(false);
    create(&kernel, "rs_r3", g).await;
    let p3b = echo_pid(&kernel, "rs_r3").await;
    assert_ne!(p3, p3b);
    tokio::time::sleep(Duration::from_millis(1_600)).await;
    assert_eq!(
        echo_pid(&kernel, "rs_r3").await,
        p3b,
        "the new agent's program is the one its create started"
    );
}

/// A restart that cannot start the program says so on the agent's inbox, with the refusal,
/// and tries again after the next backoff: a record put right by then runs again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_that_fails_is_told_and_tried_again() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_rf", ECHO);
    let mut f = fields(&folder, verbs());
    f["restart"] = json!(true);
    create(&kernel, "rs_rf", f).await;
    let first = echo_pid(&kernel, "rs_rf").await;
    let watcher = AgentId::from("_t_watch_rf");
    let mut rx = kernel.ensure_inbox(&watcher);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from("rs_rf"), watcher))
            .await
            .is_none()
    );
    let set = |command: String| {
        let kernel = Arc::clone(&kernel);
        async move {
            let r = call(
                &kernel,
                "kernel_state",
                json!({"type": "update_agent", "id": "rs_rf", "command": command}),
            )
            .await;
            assert!(r.get("error").is_none(), "{r}");
        }
    };
    let absent = tmp.path().join("no_such_program");
    set(absent.to_string_lossy().to_string()).await;
    call(&kernel, "rs_rf", json!({"type": "die"})).await;
    let mut told = Vec::new();
    while told.last().is_none_or(|e: &Value| e["phase"] != "running") {
        let item = tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .unwrap_or_else(|_| panic!("no further status after {told:?}"))
            .expect("the inbox is open");
        if item.payload["type"] != "status" {
            continue;
        }
        told.push(Value::clone(&item.payload));
        if item.payload["reason"] == "restart failed" {
            set("python3".to_string()).await;
        }
    }
    assert_eq!(told.len(), 5, "{told:?}");
    assert_eq!(told[0]["reason"], "exited", "{told:?}");
    assert_eq!(
        (&told[1]["phase"], &told[1]["attempt"]),
        (&json!("restarting"), &json!(1)),
        "{told:?}"
    );
    assert_eq!(told[2]["phase"], "stopped", "{told:?}");
    assert_eq!(told[2]["error"]["reason"], "transport_error", "{told:?}");
    assert!(
        told[2]["error"]["error"]
            .as_str()
            .unwrap()
            .contains("no_such_program"),
        "{told:?}"
    );
    assert_eq!(
        (&told[3]["attempt"], &told[3]["in_seconds"]),
        (&json!(2), &json!(2)),
        "{told:?}"
    );
    assert_ne!(echo_pid(&kernel, "rs_rf").await, first);
    delete(&kernel, "rs_rf").await;
}

async fn echo_pid(k: &Arc<Kernel>, id: &str) -> i64 {
    let r = call(k, id, json!({"type": "echo", "text": "x"})).await;
    r["pid"].as_i64().unwrap_or_else(|| panic!("{id}: {r}"))
}

/// A LONG-LIVED PROGRAM keeps talking while a call is in flight: a background thread of
/// the program emits and sends into the kernel while the worker thread is inside a slow
/// call (a gateway that keeps receiving events while it answers a verb).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_programs_own_thread_emits_and_sends_while_a_call_is_in_flight() {
    const GATEWAY: &str = r#"import threading, time
import fantastic_agent as fa

def pump():
    n = 0
    while True:
        n += 1
        r = fa.send("kernel_state", {"type": "reflect"})
        fa.emit({"type": "tick", "n": n, "sent": isinstance(r, dict) and "error" not in r})
        time.sleep(0.2)

def wait2(p):
    time.sleep(2)
    return {"waited": True}

threading.Thread(target=pump, daemon=True).start()
fa.serve({"wait2": wait2})
"#;
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_g1", GATEWAY);
    let mut f = fields(&folder, json!({"wait2": verb("Sleeps 2 s.", none())}));
    f["can"] = json!({"kernel_state": {"call": ["reflect"]}});
    create(&kernel, "rs_g1", f).await;
    let watcher = AgentId::from("_t_watch_g");
    let mut rx = kernel.ensure_inbox(&watcher);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from("rs_g1"), watcher))
            .await
            .is_none()
    );
    let k = Arc::clone(&kernel);
    let slow = tokio::spawn(async move { call(&k, "rs_g1", json!({"type": "wait2"})).await });
    let mut ticks = Vec::new();
    while !slow.is_finished() {
        if let Ok(Some(item)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            if item.payload["type"] == "tick" && !slow.is_finished() {
                ticks.push(item.payload.clone());
            }
        }
    }
    assert_eq!(slow.await.unwrap()["waited"], json!(true));
    assert!(
        ticks.len() >= 3,
        "emits while the call was in flight: {ticks:?}"
    );
    assert!(
        ticks.iter().all(|t| t["sent"] == json!(true)),
        "each send was answered while the call was in flight: {ticks:?}"
    );
    delete(&kernel, "rs_g1").await;
}

/// CONCURRENT CALLS: with `serve(handlers, concurrency=2)` a quick call is answered
/// while a slow one runs; with the default (one at a time) it waits behind it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serve_with_concurrency_answers_a_quick_call_while_a_slow_one_runs() {
    const PROG: &str = r#"import sys, time
import fantastic_agent as fa

done = []

def slow(p):
    fa.emit({"type": "slow_started"})
    time.sleep(2)
    done.append(1)
    return {"slow": True}

def quick(p):
    return {"quick": True, "slow_done": bool(done)}

fa.serve({"slow": slow, "quick": quick}, concurrency=int(sys.argv[1]))
"#;
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let vs =
        json!({"slow": verb("Sleeps 2 s.", none()), "quick": verb("Answers at once.", none())});
    for (id, n, quick_first) in [("rs_c2", "2", true), ("rs_c1", "1", false)] {
        let folder = folder_of(&tmp, id, PROG);
        let mut f = fields(&folder, vs.clone());
        f["args"] = json!(["agent.py", n]);
        create(&kernel, id, f).await;
        let watcher = AgentId::from(format!("_t_watch_{id}"));
        let mut rx = kernel.ensure_inbox(&watcher);
        assert!(
            fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from(id), watcher))
                .await
                .is_none()
        );
        let k = Arc::clone(&kernel);
        let slow = tokio::spawn(async move { call(&k, id, json!({"type": "slow"})).await });
        // the program has taken `slow` once its handler announces it started
        let started = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(item) = rx.recv().await {
                    if item.payload["type"] == "slow_started" {
                        break;
                    }
                }
            }
        })
        .await;
        assert!(
            started.is_ok(),
            "{id}: the program never took the slow call"
        );
        let quick = call(&kernel, id, json!({"type": "quick"})).await;
        assert_eq!(quick["quick"], json!(true), "{quick}");
        assert_eq!(
            quick["slow_done"],
            json!(!quick_first),
            "{id}: the quick call answered before the slow one ended: {quick_first}"
        );
        assert_eq!(slow.await.unwrap()["slow"], json!(true));
        delete(&kernel, id).await;
    }
}

/// WATCH FROM A PROGRAM: `fa.watch(src, handler)` runs the handler for each event
/// of `src`; `fa.unwatch(src)` stops it; a watch the grants refuse hands the handler
/// the refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_program_watches_another_agents_events_and_unwatches() {
    const WATCHER: &str = r#"import fantastic_agent as fa

def seen(p):
    fa.emit({"type": "seen", "payload": p})

def start(p):
    fa.watch(p["src"], seen)
    return {"watching": p["src"]}

def stop(p):
    fa.unwatch(p["src"])
    return {"stopped": p["src"]}

fa.serve({"start": start, "stop": stop})
"#;
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let src_folder = folder_of(&tmp, "rs_src", ECHO);
    create(&kernel, "rs_src", fields(&src_folder, verbs())).await;
    let src_arg = json!({"type": "object", "properties": {"src": {"type": "string"}}, "required": ["src"], "additionalProperties": false});
    let w_folder = folder_of(&tmp, "rs_w", WATCHER);
    let mut f = fields(
        &w_folder,
        json!({"start": verb("Watch src.", src_arg.clone()), "stop": verb("Unwatch src.", src_arg)}),
    );
    f["can"] = json!({"rs_src": {"call": ["*"]}});
    create(&kernel, "rs_w", f).await;
    let watcher = AgentId::from("_t_watch_w");
    let mut rx = kernel.ensure_inbox(&watcher);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from("rs_w"), watcher))
            .await
            .is_none()
    );
    let seen = |rx: &mut fantastic_kernel::inbox::InboxReceiver| {
        let mut out = Vec::new();
        while let Some(item) = rx.try_recv() {
            if item.payload["type"] == "seen" {
                out.push(item.payload["payload"].clone());
            }
        }
        out
    };
    assert_eq!(
        call(&kernel, "rs_w", json!({"type": "start", "src": "rs_src"})).await["watching"],
        "rs_src"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _ = call(&kernel, "rs_src", json!({"type": "echo", "text": "one"})).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let got = seen(&mut rx);
    assert!(
        got.iter()
            .any(|p| p["type"] == "echoed" && p["text"] == "one"),
        "the handler saw src's event: {got:?}"
    );
    assert_eq!(
        call(&kernel, "rs_w", json!({"type": "stop", "src": "rs_src"})).await["stopped"],
        "rs_src"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _ = call(&kernel, "rs_src", json!({"type": "echo", "text": "two"})).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let got = seen(&mut rx);
    assert!(
        !got.iter().any(|p| p["text"] == "two"),
        "nothing after unwatch: {got:?}"
    );
    // no grant on the source: the handler gets the refusal
    let _ = call(
        &kernel,
        "rs_w",
        json!({"type": "start", "src": "kernel_state"}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let got = seen(&mut rx);
    assert!(
        got.iter().any(|p| p.get("error").is_some()),
        "the refusal reached the handler: {got:?}"
    );
    delete(&kernel, "rs_w").await;
    delete(&kernel, "rs_src").await;
}

/// A call that arrives while the program stops is answered `transport_closed`, as every
/// call in flight is: the stop answers what waits once, so no call may start to wait after
/// it. A call entering the run's table of waiting calls and a stop race here; whichever
/// order they take, the call is refused at the table or its answer is there once the stop
/// is done.
#[test]
fn a_call_that_arrives_while_the_program_stops_is_answered() {
    use std::sync::atomic::AtomicBool;
    let id = AgentId::from("rs_race");
    for round in 0..2000 {
        let run = Run::new();
        run.phase.send_replace(Phase::Running);
        let go = AtomicBool::new(false);
        let entered = std::thread::scope(|s| {
            let call = s.spawn(|| {
                while !go.load(Ordering::SeqCst) {
                    std::hint::spin_loop();
                }
                enter(&id, &run)
            });
            s.spawn(|| {
                while !go.load(Ordering::SeqCst) {
                    std::hint::spin_loop();
                }
                stop_run(&run, "the program stopped".to_string());
            });
            go.store(true, Ordering::SeqCst);
            call.join().unwrap()
        });
        let answer = match entered {
            Err(refused) => refused,
            Ok((_, mut rx)) => rx.try_recv().unwrap_or_else(|_| {
                panic!("round {round}: the call waits for an answer no one gives")
            }),
        };
        assert_eq!(
            answer["reason"], "transport_closed",
            "round {round}: {answer}"
        );
        assert!(run.pending.lock().unwrap().is_empty(), "round {round}");
    }
}

/// A handler's answer that cannot be sent is answered as its error, and the program goes on.
#[tokio::test]
async fn an_answer_that_cannot_be_sent_is_told_and_the_next_call_runs() {
    let program = r#"import fantastic_agent as fa
BAD = {
    "set": {1},
    "nan": float("nan"),
    "wide": 2 ** 64,
    "surrogate": "\udc80",
    "long": "x" * (16 * 1024 * 1024),
}
def bad(p):
    return {"value": BAD[p["of"]]}
def lost(p):
    raise OSError(BAD["surrogate"])
fa.serve({"bad": bad, "lost": lost, "ok": lambda p: {"ok": 2 ** 63 - 1}})
"#;
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let of = json!({"type": "object", "properties": {"of": {"type": "string"}}, "required": ["of"], "additionalProperties": false});
    let verbs = json!({
        "bad": verb("Answers what cannot be sent.", of),
        "lost": verb("Raises.", none()),
        "ok": verb("Answers.", none()),
    });
    let r = spawn(&kernel, &tmp, "py_bad", program, verbs).await;
    assert!(r.get("error").is_none(), "{r}");
    for (of, why) in [
        ("set", "TypeError"),
        ("nan", "ValueError"),
        ("wide", "outside int64"),
        ("surrogate", "UnicodeEncodeError"),
        ("long", "exceeds 16 MiB"),
    ] {
        let r = call(&kernel, "py_bad", json!({"type": "bad", "of": of})).await;
        let error = r["error"].as_str().unwrap_or_default();
        assert!(
            error.contains("bad raised") && error.contains(why),
            "{of}: {error}"
        );
    }
    let r = call(&kernel, "py_bad", json!({"type": "lost"})).await;
    assert!(
        r["error"]
            .as_str()
            .unwrap_or_default()
            .contains("lost raised OSError"),
        "{r}"
    );
    let r = call(&kernel, "py_bad", json!({"type": "ok"})).await;
    assert_eq!(r["ok"], json!(i64::MAX), "{r}");
    delete(&kernel, "py_bad").await;
}

/// THE PROGRAM IS A JOB OF THE EXEC AGENT ITS RECORD NAMES (#935): the exec agent's own
/// job list (`status`) shows it, so its settings (allowed commands, folder) hold for it;
/// stopping the program ends that job.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_program_is_a_job_of_the_exec_agent_the_record_names() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_j1", ECHO);
    let r = create(&kernel, "rs_j1", fields(&folder, verbs())).await;
    assert_eq!(r["id"], "rs_j1", "{r}");
    let out = call(&kernel, "rs_j1", json!({"type": "echo", "text": "hi"})).await;
    assert_eq!(out["echo"], "hi", "{out}");
    let st = call(&kernel, "rs_j1_exec", json!({"type": "status"})).await;
    let jobs = st["jobs"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        jobs.len(),
        1,
        "the program runs as a job of its exec agent: {st}"
    );
    assert_eq!(jobs[0]["status"], "running", "{st}");
    let pid = out["pid"].as_i64().unwrap();
    let a = kernel.resolve_target("rs_j1").unwrap();
    fantastic_kernel::test_support::bookkeeping(&kernel, &a, json!({"type": "shutdown"})).await;
    assert!(gone(pid).await, "program {pid} still alive after shutdown");
    delete(&kernel, "rs_j1").await;
}

/// THE EXEC AGENT'S ALLOWED LIST holds for the program: a command it does not allow is
/// not started, and the call answers the exec agent's refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_the_exec_agent_does_not_allow_is_not_started() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_al", ECHO);
    let mut f = rec(fields(&folder, verbs()));
    f.insert("folder".into(), json!("rs_al"));
    f.insert("exec_bridge_id".into(), json!("rs_al_exec"));
    f.insert("file_bridge_id".into(), json!("rs_al_files"));
    f.remove("inherit_env");
    f.insert(
        "agents".into(),
        json!([
            {"id": "rs_al_exec", "handler_module": fantastic_exec_bridge::HANDLER_MODULE,
             "cwd": "rs_al", "allowed": ["^ls .*"], "shell": false, "inherit_env": ["PATH"],
             "can": {"$parent": {"call": ["result"]}}},
            {"id": "rs_al_files", "handler_module": fantastic_file::HANDLER_MODULE, "root": ".", "allow": ["."]},
        ]),
    );
    let r = create_raw(&kernel, "rs_al", Value::Object(f)).await;
    assert_eq!(r["id"], "rs_al", "{r}");
    let out = call(&kernel, "rs_al", json!({"type": "echo", "text": "x"})).await;
    assert!(
        out["error"]
            .as_str()
            .unwrap_or_default()
            .starts_with("rs_al: rs_al_exec refused start: "),
        "{out}"
    );
    let st = call(&kernel, "rs_al_exec", json!({"type": "status"})).await;
    assert_eq!(st["jobs"], json!([]), "{st}");
    delete(&kernel, "rs_al").await;
}

/// NO BRIDGE, NO PROGRAM: a record naming an exec agent that is not there, or one with no
/// line to answer it, starts nothing and says what is missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_bridge_or_line_is_named() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_nx", ECHO);
    let mut f = rec(fields(&folder, verbs()));
    f.insert("folder".into(), json!("rs_nx"));
    f.remove("inherit_env");
    f.insert("exec_bridge_id".into(), json!("no_such_exec"));
    f.insert("file_bridge_id".into(), json!("no_such_files"));
    create_raw(&kernel, "rs_nx", Value::Object(f.clone())).await;
    let out = call(&kernel, "rs_nx", json!({"type": "echo", "text": "x"})).await;
    let e = out["error"].as_str().unwrap_or_default();
    assert!(
        e.ends_with("it waits for no_such_exec, no_such_files: no such agent"),
        "{out}"
    );
    delete(&kernel, "rs_nx").await;
    // the exec agent is there, its `can` holds no `result` line on the program agent
    f.insert("exec_bridge_id".into(), json!("rs_nx_exec"));
    f.insert("file_bridge_id".into(), json!("rs_nx_files"));
    f.insert(
        "agents".into(),
        json!([{"id": "rs_nx_exec", "handler_module": fantastic_exec_bridge::HANDLER_MODULE,
                "cwd": "rs_nx", "allowed": [".*"], "inherit_env": ["PATH"]},
               {"id": "rs_nx_files", "handler_module": fantastic_file::HANDLER_MODULE,
                "root": ".", "allow": ["."]}]),
    );
    create_raw(&kernel, "rs_nx", Value::Object(f)).await;
    let out = call(&kernel, "rs_nx", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(out["reason"], "unauthorized", "{out}");
    assert_eq!(
        out["error"],
        "rs_nx: rs_nx_exec holds no line to answer it — its `can` needs rs_nx: call [result]",
        "{out}"
    );
    let st = call(&kernel, "rs_nx_exec", json!({"type": "status"})).await;
    assert_eq!(st["jobs"], json!([]), "{st}");
    delete(&kernel, "rs_nx").await;
}

/// ONE AGENT PER CALL: the agent is made first and waits; it names the two that are not there,
/// in its reflect, to a call and in its view, and starts and draws by itself when the second one
/// is made, whichever comes first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_waits_for_the_two_it_goes_through_and_starts_when_they_are_made() {
    for (id, files_first) in [("rs_w1", true), ("rs_w2", false)] {
        let tmp = TempDir::new().unwrap();
        let kernel = kernel_for(&tmp);
        let folder = folder_of(&tmp, id, ECHO);
        std::fs::write(folder.join("renderer.js"), "// drawn").unwrap();
        let (exec, files) = (format!("{id}_x"), format!("{id}_f"));
        let mut f = rec(fields(&folder, verbs()));
        f.remove("inherit_env");
        f.insert("folder".into(), json!(id));
        f.insert("renderer".into(), json!("renderer.js"));
        f.insert("exec_bridge_id".into(), json!(exec));
        f.insert("file_bridge_id".into(), json!(files));
        let r = create_raw(&kernel, id, Value::Object(f)).await;
        assert_eq!(r["id"], id, "{r}");
        let out = call(&kernel, id, json!({"type": "echo", "text": "x"})).await;
        assert_eq!(out["reason"], "unknown_agent", "{out}");
        assert_eq!(
            out["error"],
            format!("{id}: it does not run yet, it waits for {exec}, {files}: no such agent")
        );
        let hint = out["hint"].as_str().unwrap();
        for said in [
            &*exec,
            &*files,
            "exec_bridge.tools",
            "file_bridge.tools",
            "`create_agent`",
        ] {
            assert!(hint.contains(said), "`{said}` is said: {hint}");
        }
        let me = call(&kernel, id, json!({"type": "reflect"})).await;
        let why = me["program_error"].as_str().unwrap();
        assert!(
            why.contains(&exec) && why.contains("`create_agent`"),
            "{me}"
        );
        wait_for(|| {
            source(&kernel, id).is_some_and(|v| v.contains(&format!("waits for {exec}, {files}")))
        })
        .await;

        let runner = json!({"type": "create_agent", "parent_id": id, "id": exec, "cwd": id,
            "handler_module": fantastic_exec_bridge::HANDLER_MODULE, "allowed": [".*"],
            "inherit_env": ["PATH"], "can": {id: {"call": ["result"]}}});
        let server = json!({"type": "create_agent", "parent_id": id, "id": files, "root": ".",
            "handler_module": fantastic_file::HANDLER_MODULE, "allow": ["."]});
        let (one, two, left) = if files_first {
            (server, runner, &exec)
        } else {
            (runner, server, &files)
        };
        let r = call(&kernel, "kernel_state", one).await;
        assert!(r.get("error").is_none(), "{r}");
        let waits = format!("{id}: it does not run yet, it waits for {left}: no such agent");
        let told = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let out = call(&kernel, id, json!({"type": "echo", "text": "x"})).await;
                if out["error"] == waits.as_str() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        told.await
            .expect("the one still missing is named (hang guard)");
        let r = call(&kernel, "kernel_state", two).await;
        assert!(r.get("error").is_none(), "{r}");
        wait_for(|| {
            run_of(&kernel, &AgentId::from(id)).is_some_and(|r| *r.phase.borrow() == Phase::Running)
        })
        .await;
        echo_pid(&kernel, id).await;
        wait_for(|| source(&kernel, id).as_deref() == Some("// drawn")).await;
        delete(&kernel, id).await;
    }
}

/// THE WRONG ORDER: two agents that stand beside it and that it holds no line on. It is made,
/// says each verb it may not call and that two made under it need none, and starts once its
/// record names such two.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_with_no_line_on_the_two_says_so_and_starts_with_two_of_its_own() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    beside(&kernel, &tmp, "rs_wo", json!({})).await;
    let out = call(&kernel, "rs_wo", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(out["reason"], "unauthorized", "{out}");
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .contains("start, watch, stop"),
        "{out}"
    );
    assert!(
        out["hint"]
            .as_str()
            .unwrap()
            .contains("make both under rs_wo"),
        "{out}"
    );
    for made in [
        json!({"type": "create_agent", "parent_id": "rs_wo", "id": "own_x", "cwd": "rs_wo",
               "handler_module": fantastic_exec_bridge::HANDLER_MODULE, "allowed": [".*"],
               "inherit_env": ["PATH"], "can": {"rs_wo": {"call": ["result"]}}}),
        json!({"type": "create_agent", "parent_id": "rs_wo", "id": "own_f", "root": ".",
               "handler_module": fantastic_file::HANDLER_MODULE, "allow": ["."]}),
        json!({"type": "update_agent", "id": "rs_wo", "exec_bridge_id": "own_x",
               "file_bridge_id": "own_f"}),
    ] {
        let r = call(&kernel, "kernel_state", made).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    wait_for(|| {
        run_of(&kernel, &AgentId::from("rs_wo"))
            .is_some_and(|r| *r.phase.borrow() == Phase::Running)
    })
    .await;
    echo_pid(&kernel, "rs_wo").await;
    delete(&kernel, "rs_wo").await;
}

/// A STARTER WAITS TOO: its files are written when the two it goes through are there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_starter_waits_for_the_two_it_goes_through() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let born = json!({"starter": "python_agent", "folder": "born",
                      "exec_bridge_id": "sw_x", "file_bridge_id": "sw_f"});
    let r = create_raw(&kernel, "rs_sw", born).await;
    assert_eq!(r["id"], "rs_sw", "{r}");
    for made in [
        json!({"type": "create_agent", "parent_id": "rs_sw", "id": "sw_f", "root": ".",
               "handler_module": fantastic_file::HANDLER_MODULE, "allow": ["."]}),
        json!({"type": "create_agent", "parent_id": "rs_sw", "id": "sw_x", "cwd": "born",
               "handler_module": fantastic_exec_bridge::HANDLER_MODULE, "allowed": [".*"],
               "inherit_env": ["PATH"], "can": {"rs_sw": {"call": ["result"]}}}),
    ] {
        let r = call(&kernel, "kernel_state", made).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    wait_for(|| {
        run_of(&kernel, &AgentId::from("rs_sw"))
            .is_some_and(|r| *r.phase.borrow() == Phase::Running)
    })
    .await;
    assert!(tmp.path().join("born/agent.py").exists());
    delete(&kernel, "rs_sw").await;
}

/// `result` IS TAKEN ONLY FROM THE EXEC AGENT THE RECORD NAMES: sent by anyone else it is
/// refused and answers no call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn result_is_taken_only_from_the_exec_agent_the_record_names() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_rs", ECHO);
    create(&kernel, "rs_rs", fields(&folder, verbs())).await;
    let _ = call(&kernel, "rs_rs", json!({"type": "echo", "text": "up"})).await;
    let k = Arc::clone(&kernel);
    let slow = tokio::spawn(async move { call(&k, "rs_rs", json!({"type": "slow"})).await });
    let run = run_of(&kernel, &AgentId::from("rs_rs")).unwrap();
    wait_for(|| !run.pending.lock().unwrap().is_empty()).await;
    let rid = run.pending.lock().unwrap().keys().next().cloned().unwrap();
    // the operator, and so any agent that is not the exec agent
    let forged = call(
        &kernel,
        "rs_rs",
        json!({"type": "result", "rid": rid, "result": {"forged": true}}),
    )
    .await;
    assert_eq!(forged["reason"], "unauthorized", "{forged}");
    assert!(!slow.is_finished(), "a forged answer settles no call");
    assert!(
        run.pending.lock().unwrap().contains_key(&rid),
        "the call still waits for the program's own answer"
    );
    delete(&kernel, "rs_rs").await;
    assert_eq!(slow.await.unwrap()["reason"], "transport_closed");
}

/// ONE EXEC AGENT RUNS ONE PROGRAM: a second program agent naming an exec agent that
/// already runs one starts nothing there and says whose program it runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exec_agent_that_runs_a_program_takes_no_second_one() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_x1", ECHO);
    create(&kernel, "rs_x1", fields(&folder, verbs())).await;
    let first = echo_pid(&kernel, "rs_x1").await;
    let mut f = rec(fields(&folder, verbs()));
    f.insert("folder".into(), json!("rs_x1"));
    f.remove("inherit_env");
    f.insert("exec_bridge_id".into(), json!("rs_x1_exec"));
    f.insert("file_bridge_id".into(), json!("rs_x1_files"));
    create_raw(&kernel, "rs_x2", Value::Object(f)).await;
    let out = call(&kernel, "rs_x2", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(
        out["error"],
        "rs_x2: rs_x1_exec already runs the program of rs_x1 — one exec agent runs one program",
        "{out}"
    );
    let st = call(&kernel, "rs_x1_exec", json!({"type": "status"})).await;
    assert_eq!(st["jobs"].as_array().map(Vec::len), Some(1), "{st}");
    assert_eq!(
        echo_pid(&kernel, "rs_x1").await,
        first,
        "the first one goes on"
    );
    delete(&kernel, "rs_x2").await;
    delete(&kernel, "rs_x1").await;
}

/// THE HOST STOPS (its `shutdown` round): a call in flight is answered that the kernel
/// stopped, and the program is gone with its exec agent's jobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_stop_answers_the_call_in_flight_and_ends_the_program() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_hs", ECHO);
    create(&kernel, "rs_hs", fields(&folder, verbs())).await;
    let pid = echo_pid(&kernel, "rs_hs").await;
    let k = Arc::clone(&kernel);
    let slow = tokio::spawn(async move { call(&k, "rs_hs", json!({"type": "slow"})).await });
    let run = run_of(&kernel, &AgentId::from("rs_hs")).unwrap();
    wait_for(|| !run.pending.lock().unwrap().is_empty()).await;
    kernel.shutdown_agents().await;
    let out = tokio::time::timeout(Duration::from_secs(10), slow)
        .await
        .expect("the call in flight is answered")
        .unwrap();
    assert_eq!(out["reason"], "transport_closed", "{out}");
    assert_eq!(out["error"], "rs_hs: the kernel stopped", "{out}");
    assert!(gone(pid).await, "program {pid} still alive after the stop");
}

/// A `job_done` SOMEONE SENDS TO THE EXEC AGENT IS NOT ITS WORD: a watcher is shown the
/// calls made to the agent it watches, so the program agent asks the exec agent whether
/// the job ended. The program goes on, and its real end is still taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_done_sent_to_the_exec_agent_does_not_end_the_program() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_fj", ECHO);
    create(&kernel, "rs_fj", fields(&folder, verbs())).await;
    let pid = echo_pid(&kernel, "rs_fj").await;
    let st = call(&kernel, "rs_fj_exec", json!({"type": "status"})).await;
    let job = st["jobs"][0]["job_id"].clone();
    let forged = call(
        &kernel,
        "rs_fj_exec",
        json!({"type": "job_done", "job_id": job, "exit_code": 0, "ok": true}),
    )
    .await;
    assert_eq!(forged["reason"], "unhandled", "{forged}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let rf = call(&kernel, "rs_fj", json!({"type": "reflect"})).await;
    assert_eq!(rf["program"], "running", "{rf}");
    assert_eq!(echo_pid(&kernel, "rs_fj").await, pid);
    let out = call(&kernel, "rs_fj", json!({"type": "die"})).await;
    assert!(
        out["error"]
            .as_str()
            .unwrap_or_default()
            .contains("exited (code 3)"),
        "{out}"
    );
    delete(&kernel, "rs_fj").await;
}

/// THE HOST'S LAST WALK ALONE (`on_shutdown`, after the `shutdown` round): a call still in
/// flight then is answered that the kernel stopped. The walk frees nothing of the
/// program's here: its process is its exec agent's job, and ends by that agent's own hook.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_walk_of_a_host_stop_answers_the_call_in_flight() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let folder = folder_of(&tmp, "rs_hw", ECHO);
    create(&kernel, "rs_hw", fields(&folder, verbs())).await;
    echo_pid(&kernel, "rs_hw").await;
    let k = Arc::clone(&kernel);
    let slow = tokio::spawn(async move { call(&k, "rs_hw", json!({"type": "slow"})).await });
    let id = AgentId::from("rs_hw");
    let run = run_of(&kernel, &id).unwrap();
    wait_for(|| !run.pending.lock().unwrap().is_empty()).await;
    Handler::on_shutdown(&PyAgentBundle::default(), &id, &kernel)
        .await
        .unwrap();
    let out = tokio::time::timeout(Duration::from_secs(2), slow)
        .await
        .expect("the call in flight is answered")
        .unwrap();
    assert_eq!(out["reason"], "transport_closed", "{out}");
    assert_eq!(out["error"], "rs_hw: the kernel stopped", "{out}");
    delete(&kernel, "rs_hw").await;
}

/// Program agent `id` beside its two bridges (`<id>_x`, `<id>_f`), none below another: it
/// goes through them by the lines `can` alone. Booted once the exec agent may answer it.
async fn beside(kernel: &Arc<Kernel>, tmp: &TempDir, id: &str, can: Value) {
    let folder = folder_of(tmp, id, ECHO);
    let (exec, files) = (format!("{id}_x"), format!("{id}_f"));
    for made in [
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": exec, "cwd": id,
               "handler_module": fantastic_exec_bridge::HANDLER_MODULE,
               "allowed": [".*"], "inherit_env": ["PATH"]}),
        json!({"type": "create_agent", "parent_id": "kernel_state", "id": files, "root": ".",
               "handler_module": fantastic_file::HANDLER_MODULE, "allow": ["."]}),
    ] {
        let r = call(kernel, "kernel_state", made).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    let mut f = rec(fields(&folder, verbs()));
    f.remove("inherit_env");
    f.insert("folder".into(), json!(id));
    f.insert("exec_bridge_id".into(), json!(exec));
    f.insert("file_bridge_id".into(), json!(files));
    f.insert("can".into(), can);
    let r = create_raw(kernel, id, Value::Object(f)).await;
    assert_eq!(r["id"], id, "{r}");
    let line = json!({"type": "update_agent", "id": exec, "can": {id: {"call": ["result"]}}});
    let r = call(kernel, "kernel_state", line).await;
    assert!(r.get("error").is_none(), "{r}");
    // the line may have started it already: a boot then changes nothing
    wait_for(|| {
        run_of(kernel, &AgentId::from(id)).is_some_and(|r| *r.phase.borrow() != Phase::Starting)
    })
    .await;
    call(kernel, id, json!({"type": "boot"})).await;
}

/// Every line a program agent needs on two bridges that are not below it.
fn all_lines(id: &str) -> Value {
    json!({
        format!("{id}_x"): {"call": ["watch", "start", "stop", "status", "tail", "call"]},
        format!("{id}_f"): {"call": ["list"]},
    })
}

/// A `slow` call in flight on `id`, once the program holds it.
async fn slow_call(kernel: &Arc<Kernel>, id: &'static str) -> tokio::task::JoinHandle<Value> {
    let k = Arc::clone(kernel);
    let slow = tokio::spawn(async move { call(&k, id, json!({"type": "slow"})).await });
    let run = run_of(kernel, &AgentId::from(id)).unwrap();
    wait_for(|| !run.pending.lock().unwrap().is_empty()).await;
    slow
}

/// THE PROGRAM'S JOB CANCELLED ON THE EXEC AGENT (`cancel` of the job) is an end like any
/// other: the call in flight is answered, and the program agent says it stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_job_answers_the_call_in_flight() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_cj", ECHO, verbs()).await;
    let pid = echo_pid(&kernel, "rs_cj").await;
    let slow = slow_call(&kernel, "rs_cj").await;
    let st = call(&kernel, "rs_cj_exec", json!({"type": "status"})).await;
    let job = st["jobs"][0]["job_id"].clone();
    let c = call(&kernel, "kernel", json!({"type": "cancel", "task_id": job})).await;
    assert_eq!(c["cancelled"], true, "{c}");
    let out = tokio::time::timeout(Duration::from_secs(10), slow)
        .await
        .expect("the call in flight is answered")
        .unwrap();
    assert_eq!(out["reason"], "transport_closed", "{out}");
    assert!(out["error"].as_str().unwrap().contains("exited"), "{out}");
    assert!(gone(pid).await, "program {pid} still alive after cancel");
    delete(&kernel, "rs_cj").await;
}

/// THE EXEC AGENT DELETED WHILE THE PROGRAM RUNS: the program ends with it, the call in
/// flight is answered and names it, and a boot starts nothing in another way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_exec_agent_ends_the_program_and_says_so() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    beside(&kernel, &tmp, "rs_dx", all_lines("rs_dx")).await;
    let pid = echo_pid(&kernel, "rs_dx").await;
    let slow = slow_call(&kernel, "rs_dx").await;
    delete(&kernel, "rs_dx_x").await;
    let out = tokio::time::timeout(Duration::from_secs(10), slow)
        .await
        .expect("the call in flight is answered")
        .unwrap();
    assert_eq!(out["reason"], "transport_closed", "{out}");
    assert!(out["error"].as_str().unwrap().contains("rs_dx_x"), "{out}");
    assert!(gone(pid).await, "program {pid} outlives its exec agent");
    call(&kernel, "rs_dx", json!({"type": "boot"})).await;
    let out = call(&kernel, "rs_dx", json!({"type": "echo", "text": "x"})).await;
    assert!(
        out["error"]
            .as_str()
            .unwrap_or_default()
            .ends_with("it waits for rs_dx_x: no such agent"),
        "{out}"
    );
    delete(&kernel, "rs_dx").await;
}

/// THE FILE AGENT DELETED: a program that runs goes on; the next start is refused and names
/// it, and nothing is started.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_file_agent_refuses_the_start() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    beside(&kernel, &tmp, "rs_df", all_lines("rs_df")).await;
    let pid = echo_pid(&kernel, "rs_df").await;
    delete(&kernel, "rs_df_f").await;
    assert_eq!(echo_pid(&kernel, "rs_df").await, pid);
    let a = kernel.resolve_target("rs_df").unwrap();
    fantastic_kernel::test_support::bookkeeping(&kernel, &a, json!({"type": "shutdown"})).await;
    assert!(gone(pid).await);
    call(&kernel, "rs_df", json!({"type": "boot"})).await;
    let out = call(&kernel, "rs_df", json!({"type": "echo", "text": "x"})).await;
    assert!(
        out["error"]
            .as_str()
            .unwrap_or_default()
            .ends_with("it waits for rs_df_f: no such agent"),
        "{out}"
    );
    let st = call(&kernel, "rs_df_x", json!({"type": "status"})).await;
    let live = |j: &Value| j["status"] == "running";
    assert!(!st["jobs"].as_array().unwrap().iter().any(live), "{st}");
    delete(&kernel, "rs_df").await;
}

/// A LINE THE RUN NEEDS IS MISSING: the start is refused before anything runs and names the
/// verbs, so no program runs that could not be stopped, or whose end would not be known.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_line_on_a_bridge_is_named_before_the_start() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    let can = json!({"rs_ln_x": {"call": ["watch", "start", "call"]},
                     "rs_ln_f": {"call": ["list"]}});
    beside(&kernel, &tmp, "rs_ln", can).await;
    let out = call(&kernel, "rs_ln", json!({"type": "echo", "text": "x"})).await;
    assert_eq!(out["reason"], "unauthorized", "{out}");
    assert_eq!(
        out["error"],
        "rs_ln: it may not call stop, status, tail on rs_ln_x — its `can` needs rs_ln_x: \
         call [stop, status, tail]",
        "{out}"
    );
    let st = call(&kernel, "rs_ln_x", json!({"type": "status"})).await;
    assert_eq!(st["jobs"], json!([]), "{st}");
    delete(&kernel, "rs_ln").await;
}

/// THE RECORD NAMES ANOTHER EXEC AGENT WHILE THE PROGRAM RUNS: the program still answers its
/// calls, as the exec agent that runs it; the new one counts from the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_program_answers_after_the_record_names_another_exec_agent() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    spawn(&kernel, &tmp, "rs_mv", ECHO, verbs()).await;
    let pid = echo_pid(&kernel, "rs_mv").await;
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "update_agent", "id": "rs_mv", "exec_bridge_id": "elsewhere"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(echo_pid(&kernel, "rs_mv").await, pid);
    delete(&kernel, "rs_mv").await;
}

/// DELETED WHILE ITS START IS ON THE WAY, and a refused start before it is tried again at that
/// moment: the delete waits for the job of the first all the same, and stops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_tried_again_during_a_delete_does_not_hide_the_one_on_its_way() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    beside(&kernel, &tmp, "rs_dt", all_lines("rs_dt")).await;
    let id = AgentId::from("rs_dt");
    let meta = kernel.resolve_target("rs_dt").unwrap().record().meta;
    for n in 0..12 {
        // the line below starts it after its update was answered: until then a call is refused
        let mut said = Value::Null;
        for _ in 0..200 {
            said = call(&kernel, "rs_dt", json!({"type": "echo", "text": "x"})).await;
            if said["pid"].is_i64() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(said["pid"].is_i64(), "{n}: {said}");
        let run = run_of(&kernel, &id).unwrap();
        // as if the exec agent had not answered the start yet
        let job = run.job.send_replace(Job::Asked);
        // the start tried again: at once when the delete has stopped the run
        let (k, me) = (Arc::clone(&kernel), id.clone());
        let again = tokio::task::spawn_blocking(move || while claim(&k, &me).is_none() {});
        let k = Arc::clone(&kernel);
        let gone = tokio::spawn(async move { delete(&k, "rs_dt").await });
        again.await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let early = gone.is_finished();
        run.job.send_replace(job);
        gone.await.unwrap();
        assert!(
            !early,
            "{n}: the delete did not wait for the start on its way"
        );
        assert!(run_of(&kernel, &id).is_none(), "{n}");
        let r = create_raw(&kernel, "rs_dt", Value::Object(meta.clone())).await;
        assert_eq!(r["id"], "rs_dt", "{r}");
        let line = json!({"type": "update_agent", "id": "rs_dt_x", "can": {"rs_dt": {"call": ["result"]}}});
        call(&kernel, "kernel_state", line).await;
    }
}

/// DELETED WHILE ITS START IS ON THE WAY to an exec agent that stays: no program is left
/// running there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_deleted_while_it_starts_leaves_no_program() {
    let tmp = TempDir::new().unwrap();
    let kernel = kernel_for(&tmp);
    beside(&kernel, &tmp, "rs_ds", all_lines("rs_ds")).await;
    echo_pid(&kernel, "rs_ds").await;
    let id = AgentId::from("rs_ds");
    let meta = kernel.resolve_target("rs_ds").unwrap().record().meta;
    for pause in 0..12u64 {
        delete(&kernel, "rs_ds").await;
        assert!(run_of(&kernel, &id).is_none());
        let r = create_raw(&kernel, "rs_ds", Value::Object(meta.clone())).await;
        assert_eq!(r["id"], "rs_ds", "{r}");
        // the delete took the exec agent's line on this id with it
        let line = json!({"type": "update_agent", "id": "rs_ds_x", "can": {"rs_ds": {"call": ["result"]}}});
        // and the line starts it
        call(&kernel, "kernel_state", line).await;
        tokio::time::sleep(Duration::from_millis(pause * 2)).await;
    }
    delete(&kernel, "rs_ds").await;
    let mut st = Value::Null;
    for _ in 0..100 {
        st = call(&kernel, "rs_ds_x", json!({"type": "status"})).await;
        let jobs = st["jobs"].as_array().unwrap();
        if jobs.iter().all(|j| j["exit_code"].is_i64()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("a program outlives its deleted agent: {st}");
}
