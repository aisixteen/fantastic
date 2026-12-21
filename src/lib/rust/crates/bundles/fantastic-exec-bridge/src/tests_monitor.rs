//! exec_bridge MONITORS: a match is sent with its
//! header and nothing else; `every` throttles and `tail` caps; the arguments are
//! checked; `cancel` and `unmonitor` end a monitor while its job keeps running; a
//! monitor ends with its job, delivering what waited.

use super::*;
use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{Agent, Item};
use serde_json::Map;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Records every message it is sent. Its `send` takes `client_id` as an AI agent's
/// does (#920: required) — the exec agent names itself as the client.
#[derive(Default, Clone)]
struct Ear(Arc<Mutex<Vec<(Instant, String)>>>);

fantastic_kernel::stand_in_verbs!(ear_verbs {
    SendV "send" { text: Option<String>, client_id: String },
});

#[async_trait]
impl Handler for Ear {
    type Call = ear_verbs::Call;
    fn name(&self) -> &str {
        "monitor_listener_probe"
    }
    fn man(&self) -> &'static str {
        "A test stand-in."
    }
    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        ear_verbs::VERBS
    }
    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }
    async fn handle(
        &self,
        id: &AgentId,
        call: Self::Call,
        _k: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            ear_verbs::Call::SendV(a) => {
                self.0
                    .lock()
                    .unwrap()
                    .push((Instant::now(), a.text.unwrap_or_default()));
                Ok(Some(json!({"ok": true})))
            }
            ear_verbs::Call::Reflect(_) => Ok(Some(
                json!({"id": id.as_str(), "sentence": "records what it is sent"}),
            )),
        }
    }
}

impl Ear {
    fn texts(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|(_, t)| t.clone())
            .collect()
    }
    fn stamps(&self) -> Vec<Instant> {
        self.0.lock().unwrap().iter().map(|(t, _)| *t).collect()
    }
}

/// Prints nothing until its GATE file exists: a monitor matches only the lines that
/// arrive after it is filed, so a test opens the gate ([`go`]) once its monitors
/// are in — never a race between the job's first lines and the `monitor` call.
const PRINTER: &str = "import os, sys, time\n\
n, gap, fatal, hold, gate = int(sys.argv[1]), float(sys.argv[2]), set(sys.argv[3].split(',')), float(sys.argv[4]), sys.argv[5]\n\
while not os.path.exists(gate):\n    time.sleep(0.005)\n\
for k in range(n):\n    print(('FATAL step %d' if str(k) in fatal else 'INFO step %d') % k, flush=True)\n    time.sleep(gap)\n\
time.sleep(hold)\n";

fn python() -> PathBuf {
    which::which("python3")
        .or_else(|_| which::which("python"))
        .expect("python on PATH")
}

async fn call(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

/// Per-test agent ids: the bundle's tables are process-wide (ONE KERNEL PER
/// PROCESS), and the tests run in parallel.
fn ids(tmp: &TempDir) -> (String, String) {
    let tag = tmp
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .replace('.', "_");
    (format!("runner_{tag}"), format!("ear_{tag}"))
}

async fn setup(tmp: &TempDir) -> (Arc<Kernel>, Ear) {
    let (runner, ear_id) = ids(tmp);
    let ear = Ear::default();
    let mut kernel = Kernel::new();
    kernel.bundles.register(HANDLER_MODULE, ExecBridgeBundle);
    kernel
        .bundles
        .register("monitor_listener_probe.tools", ear.clone());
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
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel",
        "id": ear_id, "handler_module": "monitor_listener_probe.tools"}),
    )
    .await;
    assert_eq!(r["id"], json!(ear_id), "{r}");
    let r = call(
        &kernel,
        "kernel_state",
        json!({"type": "create_agent", "parent_id": "kernel",
        "id": runner, "handler_module": HANDLER_MODULE,
        "cwd": tmp.path().to_string_lossy(), "inherit_env": ["PATH"], "allowed": [".*"],
        "can": {ear_id.clone(): {"call": ["send"]}}}),
    )
    .await;
    assert_eq!(r["id"], json!(runner), "{r}");
    (kernel, ear)
}

/// The file [`PRINTER`] waits for.
fn gate(tmp: &TempDir) -> PathBuf {
    tmp.path().join("printer.go")
}

/// Open the printer's gate: its output starts now.
fn go(tmp: &TempDir) {
    std::fs::write(gate(tmp), b"").expect("open the printer's gate");
}

async fn printer(k: &Arc<Kernel>, tmp: &TempDir, n: u32, gap: f64, fatal: &str, hold: f64) -> i64 {
    let (rn, _) = ids(tmp);
    // the start's ack names the job at once (#839)
    let r = fantastic_kernel::test_support::send_settled(
        k,
        vec![fantastic_kernel::Item::new(
            AgentId::from(rn.as_str()),
            json!({"type": "start", "command": python().to_string_lossy(),
        "args": ["-c", PRINTER, n.to_string(), gap.to_string(),
                 if fatal.is_empty() { "-" } else { fatal }, hold.to_string(),
                 gate(tmp).to_string_lossy()]}),
        )],
    )
    .await
    .remove(0)
    .result;
    r["job_id"].as_i64().unwrap_or_else(|| panic!("{r}"))
}

async fn until(pred: impl Fn() -> bool, secs: f64, what: &str) {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        if pred() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} never held within {secs}s");
}

async fn stop_all(k: &Arc<Kernel>, rn: &str) {
    let _ = call(k, rn, json!({"type": "stop"})).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_match_is_sent_with_its_header_and_nothing_else() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let jid = printer(&k, &tmp, 6, 0.05, "2,4", 5.0).await;
    let r = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en,
        "match": "FATAL", "label": "w fatal"}),
    )
    .await;
    let mid = r["monitor_id"].as_i64().unwrap_or_else(|| panic!("{r}"));
    go(&tmp);
    assert_eq!(
        r,
        json!({"monitor_id": mid, "job_id": jid, "notify": en, "match": "FATAL",
        "every": null, "tail": 100, "label": "w fatal"})
    );
    until(
        || {
            ear.texts()
                .iter()
                .map(|t| t.matches("FATAL").count())
                .sum::<usize>()
                >= 2
        },
        6.0,
        "two FATALs",
    )
    .await;
    let joined = ear.texts().join("\n");
    assert!(
        joined.contains("FATAL step 2") && joined.contains("FATAL step 4"),
        "{joined}"
    );
    assert!(!joined.contains("INFO"), "only matching lines are sent");
    let first = ear.texts()[0].clone();
    assert!(
        first.starts_with(&format!(
            "[monitor {mid} · job {jid} · from the operator's call "
        )),
        "{first}"
    );
    assert!(
        first.lines().next().unwrap().contains("\"w fatal\""),
        "{first}"
    );
    stop_all(&k, &rn).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_throttles_and_tail_caps() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    // ~4 s of output once the gate opens: a window holds more than `tail` lines
    // however slow the runner's sleeps are
    let jid = printer(&k, &tmp, 400, 0.01, "", 5.0).await;
    let r = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en,
        "every": 0.4, "tail": 2}),
    )
    .await;
    assert!(r["monitor_id"].is_i64(), "{r}");
    go(&tmp);
    // waited ON the deliveries, not on a clock: a loaded runner starts the
    // printer late, and a fixed sleep then sees too little of its output
    until(
        || {
            ear.stamps().len() >= 2
                && ear
                    .texts()
                    .iter()
                    .any(|t| t.contains("earlier lines dropped"))
        },
        8.0,
        "two deliveries, one cut by tail",
    )
    .await;
    let stamps = ear.stamps();
    // the THROTTLE is the gap between deliveries; how many there are follows from
    // how long the printer took, which a loaded runner stretches
    assert!(stamps.len() >= 2, "{} deliveries", stamps.len());
    for w in stamps.windows(2) {
        assert!(
            w[1].duration_since(w[0]).as_secs_f64() >= 0.35,
            "{stamps:?}"
        );
    }
    for t in ear.texts() {
        let lines = t
            .lines()
            .skip(1)
            .filter(|l| l.starts_with("INFO") || l.starts_with("FATAL"))
            .count();
        assert!(lines <= 2, "{t}");
    }
    assert!(
        ear.texts()
            .iter()
            .any(|t| t.contains("earlier lines dropped")),
        "tail cut something"
    );
    stop_all(&k, &rn).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_match_every_is_required_and_args_are_checked() {
    let tmp = TempDir::new().unwrap();
    let (k, _ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let jid = printer(&k, &tmp, 1, 0.01, "", 3.0).await;
    let cases = [
        (json!({"notify": en}), "missing_arg", "match | every"),
        (
            json!({"notify": en, "match": "(", "every": 1}),
            "bad_arg",
            "match",
        ),
        (
            json!({"notify": en, "match": "x", "every": 0}),
            "bad_arg",
            "every",
        ),
        (
            json!({"notify": en, "match": "x", "tail": 0}),
            "bad_arg",
            "tail",
        ),
        (json!({"match": "x"}), "missing_arg", "notify"),
        (
            json!({"notify": "nobody", "match": "x"}),
            "not_found",
            "notify",
        ),
    ];
    for (extra, reason, arg) in cases {
        let mut p = json!({"type": "monitor", "job_id": jid});
        for (key, v) in extra.as_object().unwrap() {
            p[key] = v.clone();
        }
        let r = call(&k, &rn, p.clone()).await;
        assert!(r["reason"] == reason && r["arg"] == arg, "{p}: {r}");
    }
    let r = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": 999_999, "notify": en, "match": "x"}),
    )
    .await;
    assert_eq!(r["reason"], "not_found", "{r}");
    stop_all(&k, &rn).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_and_unmonitor_end_a_monitor_and_the_job_keeps_running() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let jid = printer(&k, &tmp, 400, 0.02, "", 2.0).await;
    let a = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en,
        "match": "INFO", "label": "a"}),
    )
    .await["monitor_id"]
        .as_i64()
        .unwrap();
    let b = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en,
        "match": "INFO", "label": "b"}),
    )
    .await["monitor_id"]
        .as_i64()
        .unwrap();
    go(&tmp);
    let listed = call(&k, &rn, json!({"type": "monitors"})).await;
    let ids: Vec<i64> = listed["monitors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["monitor_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 2, "{listed}");
    assert!(ids.contains(&a) && ids.contains(&b), "{listed}");
    let ps = call(&k, "kernel", json!({"type": "ps"})).await;
    let monitor_tasks: Vec<i64> = ps["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["verb"] == "monitor")
        .map(|t| t["id"].as_i64().unwrap())
        .collect();
    assert!(
        monitor_tasks.contains(&a) && monitor_tasks.contains(&b),
        "{ps}"
    );
    until(
        || {
            ear.texts().iter().any(|t| t.contains("\"a\""))
                && ear.texts().iter().any(|t| t.contains("\"b\""))
        },
        6.0,
        "both deliver",
    )
    .await;
    let out = call(&k, "kernel", json!({"type": "cancel", "task_id": a})).await;
    assert_eq!(out["cancelled"], true, "{out}");
    let out = call(&k, &rn, json!({"type": "unmonitor", "monitor_id": b})).await;
    assert_eq!(out, json!({"unmonitored": true, "monitor_id": b}));
    // both monitors gone, and no delivery of theirs still in flight (each is its
    // own `monitor_notify` task): waited on that state, not on time
    let mut settled = false;
    for _ in 0..250 {
        let listed = call(&k, &rn, json!({"type": "monitors"})).await;
        let ps = call(&k, "kernel", json!({"type": "ps"})).await;
        let in_flight = ps["tasks"]
            .as_array()
            .is_some_and(|t| t.iter().any(|t| t["verb"] == "monitor_notify"));
        if listed["monitors"] == json!([]) && !in_flight {
            settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        settled,
        "the monitors never left, or a delivery stayed in flight"
    );
    let before = ear.texts().len();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        ear.texts().len(),
        before,
        "nothing more is sent after the cancel"
    );
    let st = call(&k, &rn, json!({"type": "status", "job_id": jid})).await;
    assert_eq!(
        st["jobs"][0]["status"], "running",
        "cancelling a monitor never touches its job"
    );
    stop_all(&k, &rn).await;
    let r = call(&k, &rn, json!({"type": "unmonitor", "monitor_id": a})).await;
    assert_eq!(r["reason"], "not_found", "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_monitor_ends_with_its_job_delivering_what_waited() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let jid = printer(&k, &tmp, 3, 0.01, "1", 0.3).await;
    let r = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en, "every": 30}),
    )
    .await;
    assert!(r["monitor_id"].is_i64(), "{r}");
    // its output starts only now that the monitor is filed: it sees every line
    go(&tmp);
    // each delivery is its own call (#795): no order across them, so both are awaited
    until(
        || {
            let t = ear.texts();
            t.iter().any(|t| t.contains("job ended")) && t.join("\n").contains("FATAL step 1")
        },
        5.0,
        "the first match and the final delivery at job end",
    )
    .await;
    // the monitor is gone once its final delivery is out: wait on that state, not on time
    let mut listed = call(&k, &rn, json!({"type": "monitors"})).await;
    for _ in 0..250 {
        if listed["monitors"] == json!([]) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        listed = call(&k, &rn, json!({"type": "monitors"})).await;
    }
    assert_eq!(listed["monitors"], json!([]), "{listed}");
}

/// The end is delivered when nothing waits any more (issue 64): the
/// first match goes at once and nothing waits behind it, so the job's end is still
/// delivered — once, as the header alone. Lines fed "at once" are NO burst here:
/// on a multi-threaded runtime the monitor's task may drain after the first line,
/// so this feeds one line and waits for it.
/// The ordering after the stop is pinned by waiting on state, not on time: the end
/// delivery seen, then the monitor gone (its `run` ended after its one final
/// delivery), and only then is the count asserted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_end_is_delivered_when_nothing_waits_any_more() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let jid = printer(&k, &tmp, 0, 0.0, "", 30.0).await;
    let r = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en, "every": 30}),
    )
    .await;
    let mid = r["monitor_id"].as_i64().unwrap_or_else(|| panic!("{r}"));
    let owner = AgentId::from(rn.as_str());
    fantastic_exec::monitor::feed_line(&k, &owner, TaskId(jid), "INFO step 0");
    until(|| ear.texts().len() == 1, 5.0, "the first delivery").await;
    assert!(ear.texts()[0].contains("INFO step 0"), "{:?}", ear.texts());
    let _ = call(&k, &rn, json!({"type": "stop"})).await;
    until(
        || ear.texts().iter().any(|t| t.contains("job ended")),
        5.0,
        "the final delivery at job end",
    )
    .await;
    let mut gone = false;
    for _ in 0..250 {
        let listed = call(&k, &rn, json!({"type": "monitors"})).await;
        if listed["monitors"] == json!([]) {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone, "the monitor never left");
    let texts = ear.texts();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(
        texts[1].starts_with(&format!("[monitor {mid} · job {jid} · "))
            && texts[1].ends_with(" · job ended]"),
        "{texts:?}"
    );
}

/// A monitor is refused once its job's end went out: the end was handed
/// to the job's monitors while its process still reads alive — a monitor filed then
/// would never be told, so `monitor` refuses it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_monitor_is_refused_once_its_jobs_end_went_out() {
    let tmp = TempDir::new().unwrap();
    let (k, _ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let jid = printer(&k, &tmp, 0, 0.0, "", 30.0).await;
    let key = (AgentId::from(rn.as_str()), TaskId(jid));
    // the pump's own mark, made while the process is still alive (not reaped yet)
    fantastic_exec::jobs::jobs(&k)
        .lock()
        .get_mut(&key)
        .expect("the job row")
        .monitors_closed = true;
    assert!(fantastic_exec::jobs::alive(
        &fantastic_exec::jobs::jobs(&k).lock()[&key]
    ));
    let r = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en, "every": 30}),
    )
    .await;
    assert_eq!(
        (r["reason"].as_str(), r["arg"].as_str()),
        (Some("bad_arg"), Some("job_id")),
        "{r}"
    );
    let listed = call(&k, &rn, json!({"type": "monitors"})).await;
    assert_eq!(listed["monitors"], json!([]), "{listed}");
    stop_all(&k, &rn).await;
}

/// A refused delivery ends the monitor and `monitors` says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_delivery_ends_the_monitor_and_monitors_says_why() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let mut inbox = k.ensure_inbox(&AgentId::from(rn.as_str()));
    // Parallel tests may write into the sink too: every read is scoped to THIS runner.
    *fantastic_exec::monitor::LOG_SINK.lock().unwrap() = Some(Vec::new());
    let r = call(
        &k,
        "kernel_state",
        // the runner's line on the ear goes: its next delivery is refused
        json!({"type": "update_agent", "id": rn, "can": {}}),
    )
    .await;
    assert_eq!(r["updated"], json!(true), "{r}");
    let jid = printer(&k, &tmp, 30, 0.05, "", 5.0).await;
    let r = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": jid, "notify": en, "match": "INFO"}),
    )
    .await;
    let mid = r["monitor_id"].as_i64().unwrap_or_else(|| panic!("{r}"));
    go(&tmp);
    let listed = || async { call(&k, &rn, json!({"type": "monitors"})).await["monitors"].clone() };
    let mut rows = Value::Null;
    for _ in 0..300 {
        rows = listed().await;
        if rows[0]["status"] == json!("dead") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let m = &rows[0];
    assert_eq!(rows.as_array().map(Vec::len), Some(1), "{rows}");
    assert_eq!(m["monitor_id"], json!(mid), "{m}");
    assert_eq!(m["status"], json!("dead"), "{m}");
    assert!(
        m["error"]
            .as_str()
            // a denial is the unknown answer
            .is_some_and(|e| e.contains(&format!("no agent '{en}'"))),
        "{m}"
    );
    assert_eq!(m["delivered"], json!(0), "{m}");
    assert!(ear.texts().is_empty());
    // loud: the event on the bridge's inbox ...
    let mut dead = Vec::new();
    // the event lands right after the status flips: wait for it, then drain the rest
    while dead.is_empty() {
        let it = tokio::time::timeout(Duration::from_secs(3), inbox.recv())
            .await
            .expect("no monitor_dead event within 3s")
            .expect("inbox closed");
        if it.payload["type"] == json!("monitor_dead") {
            dead.push(it.into_payload());
        }
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Some(it) = inbox.try_recv() {
        if it.payload["type"] == json!("monitor_dead") {
            dead.push(it.into_payload());
        }
    }
    assert_eq!(
        dead,
        vec![
            json!({"type": "monitor_dead", "monitor_id": mid, "job_id": jid,
            "notify": en, "reason": "unknown_agent", "error": m["error"]})
        ],
    );
    // ... and the warning line
    let lines: Vec<String> = fantastic_exec::monitor::LOG_SINK
        .lock()
        .unwrap()
        .take()
        .unwrap_or_default()
        .into_iter()
        .filter(|l| l.starts_with(&format!("exec_bridge {rn}: ")))
        .collect();
    let want =
        format!("exec_bridge {rn}: monitor {mid} (job {jid}) dead — {en} refused the delivery: ");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with(&want) && l.contains(&format!("no agent '{en}'"))),
        "{lines:?}"
    );
    // dead stays dead: later output is not sent
    tokio::time::sleep(Duration::from_millis(300)).await;
    let rows = listed().await;
    assert_eq!(rows[0]["status"], json!("dead"), "{rows}");
    assert_eq!(rows[0]["delivered"], json!(0), "{rows}");
    let r = call(&k, &rn, json!({"type": "unmonitor", "monitor_id": mid})).await;
    assert_eq!(r, json!({"unmonitored": true, "monitor_id": mid}));
    assert_eq!(listed().await, json!([]));
    stop_all(&k, &rn).await;
}

// ---- #839: `start` acks at once; the exit is its own message to the starter ----

/// The starter (`ear`) calls `start` on the runner: the ack comes at once, with the job.
async fn start_as(
    k: &Arc<Kernel>,
    tmp: &TempDir,
    program: &str,
    pty: bool,
) -> (Value, std::time::Duration) {
    let (rn, en) = ids(tmp);
    fantastic_kernel::test_support::grant(
        k,
        &en,
        &rn,
        json!({"call": ["start", "write", "status", "tail"]}),
    );
    let mut payload = json!({"type": "start", "command": python().to_string_lossy(), "args": ["-u", "-c", program]});
    if pty {
        payload["pty"] = json!({"cols": 80, "rows": 24});
    }
    let t0 = Instant::now();
    let ack = fantastic_kernel::test_support::as_agent(
        en.as_str(),
        fantastic_kernel::test_support::settled(
            k,
            vec![Item::new(AgentId::from(rn.as_str()), payload)],
        ),
    )
    .await
    .remove(0)
    .result;
    (ack, t0.elapsed())
}

/// The exit message the starter heard: `[exec job N ended] {json}`, the json parsed.
fn exit_message(ear: &Ear, jid: i64) -> Option<Value> {
    let head = format!("[exec job {jid} ended] ");
    ear.texts().iter().find_map(|t| {
        t.strip_prefix(&head)
            .and_then(|j| serde_json::from_str(j).ok())
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_acks_at_once_and_its_exit_reaches_the_starter_with_code_and_tail() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (ack, took) = start_as(
        &k,
        &tmp,
        "import sys, time; time.sleep(0.8); print('bye'); sys.exit(4)",
        false,
    )
    .await;
    let jid = ack["job_id"].as_i64().unwrap_or_else(|| panic!("{ack}"));
    assert_eq!(ack["status"], "running", "{ack}");
    assert!(
        took < Duration::from_millis(600),
        "the ack waited for the job: {took:?}"
    );
    assert!(
        exit_message(&ear, jid).is_none(),
        "the exit arrived before the job ended"
    );
    until(
        || exit_message(&ear, jid).is_some(),
        20.0,
        "the exit message",
    )
    .await;
    let m = exit_message(&ear, jid).unwrap();
    assert_eq!(m["exit_code"], 4, "{m}");
    assert_ne!(m["status"], "running", "{m}");
    assert!(m["lines"].to_string().contains("bye"), "{m}");
    assert_eq!(
        ear.texts()
            .iter()
            .filter(|t| t.starts_with("[exec job"))
            .count(),
        1,
        "ONE message"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_on_a_running_job_ends_it_and_the_starter_hears_it() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, _) = ids(&tmp);
    let (ack, _) = start_as(&k, &tmp, "import time; time.sleep(60)", false).await;
    let jid = ack["job_id"].as_i64().unwrap_or_else(|| panic!("{ack}"));
    let st = call(&k, &rn, json!({"type": "status", "job_id": jid})).await;
    assert_eq!(st["jobs"][0]["status"], "running", "{st}");
    let r = call(&k, "kernel", json!({"type": "cancel", "task_id": jid})).await;
    assert!(r.get("error").is_none(), "{r}");
    until(
        || exit_message(&ear, jid).is_some(),
        20.0,
        "the exit message after cancel",
    )
    .await;
    assert_ne!(exit_message(&ear, jid).unwrap()["status"], "running");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_on_a_running_job_reaches_it_and_shows_in_the_exit_message() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, _) = ids(&tmp);
    let (ack, _) = start_as(
        &k,
        &tmp,
        "print('ready', flush=True); l = input(); print('got ' + l)",
        true,
    )
    .await;
    let jid = ack["job_id"].as_i64().unwrap_or_else(|| panic!("{ack}"));
    let r = call(
        &k,
        &rn,
        json!({"type": "write", "job_id": jid, "data": "steered\n"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    until(
        || exit_message(&ear, jid).is_some(),
        20.0,
        "the exit message after steer",
    )
    .await;
    assert!(exit_message(&ear, jid).unwrap()["lines"]
        .to_string()
        .contains("got steered"));
}

/// A job that ends at once — before or just after the ack — is told exactly ONCE.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_that_ends_at_once_gives_exactly_one_message() {
    for _ in 0..5 {
        let tmp = TempDir::new().unwrap();
        let (k, ear) = setup(&tmp).await;
        let (ack, _) = start_as(&k, &tmp, "print('quick')", false).await;
        let jid = ack["job_id"].as_i64().unwrap_or_else(|| panic!("{ack}"));
        until(
            || exit_message(&ear, jid).is_some(),
            20.0,
            "the exit message",
        )
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let n = ear
            .texts()
            .iter()
            .filter(|t| t.starts_with("[exec job"))
            .count();
        assert_eq!(n, 1, "{:?}", ear.texts());
        assert!(exit_message(&ear, jid).unwrap()["lines"]
            .to_string()
            .contains("quick"));
    }
}

/// An operator's `start` has no inbox to tell: it acks, and no message goes anywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operator_start_gives_no_message() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, _) = ids(&tmp);
    let r = call(&k, &rn, json!({"type": "start", "command": python().to_string_lossy(), "args": ["-u", "-c", "print('x')"]})).await;
    let jid = r["job_id"].as_i64().unwrap_or_else(|| panic!("{r}"));
    until(
        || {
            jobs::jobs(&k)
                .lock()
                .iter()
                .any(|((o, id), j)| o.as_str() == rn && id.get() == jid && !jobs::alive(j))
        },
        20.0,
        "the job to end",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(ear.texts().is_empty(), "{:?}", ear.texts());
}

/// `stop` on a running job ends it and the starter hears it, as `cancel` does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_on_a_running_job_ends_it_and_the_starter_hears_it() {
    let tmp = TempDir::new().unwrap();
    let (k, ear) = setup(&tmp).await;
    let (rn, _) = ids(&tmp);
    let (ack, _) = start_as(&k, &tmp, "import time; time.sleep(60)", false).await;
    let jid = ack["job_id"].as_i64().unwrap_or_else(|| panic!("{ack}"));
    let r = call(&k, &rn, json!({"type": "stop", "job_id": jid})).await;
    assert!(r.get("error").is_none(), "{r}");
    until(
        || exit_message(&ear, jid).is_some(),
        20.0,
        "the exit message after stop",
    )
    .await;
    assert_ne!(exit_message(&ear, jid).unwrap()["status"], "running");
}

// ---- #1290: status, job_started and monitors name the agent whose call started each ----

/// A job started and a monitor filed by an agent's call name it as their `starter` (the
/// short and the full `status` rows, the `job_started` event, the `monitors` rows); the
/// operator's are `null`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_job_started_and_monitors_name_the_starter() {
    let tmp = TempDir::new().unwrap();
    let (k, _ear) = setup(&tmp).await;
    let (rn, en) = ids(&tmp);
    let mut inbox = k.ensure_inbox(&AgentId::from(rn.as_str()));
    fantastic_kernel::test_support::grant(
        &k,
        &en,
        &rn,
        json!({"call": ["start", "monitor", "status", "monitors"]}),
    );
    let as_ear = |payload: Value| {
        let (k, en, rn) = (Arc::clone(&k), en.clone(), rn.clone());
        async move {
            fantastic_kernel::test_support::as_agent(
                en.as_str(),
                fantastic_kernel::test_support::settled(
                    &k,
                    vec![Item::new(AgentId::from(rn.as_str()), payload)],
                ),
            )
            .await
            .remove(0)
            .result
        }
    };
    let sleep = |s: &str| json!({"type": "start", "command": python().to_string_lossy(), "args": ["-u", "-c", format!("import time; time.sleep({s})")]});
    let ack = as_ear(sleep("30")).await;
    let jid = ack["job_id"].as_i64().unwrap_or_else(|| panic!("{ack}"));
    let mine = call(&k, &rn, sleep("30")).await;
    let op = mine["job_id"].as_i64().unwrap_or_else(|| panic!("{mine}"));
    // the announcement names who started it
    let mut started = Map::new();
    while started.len() < 2 {
        let it = tokio::time::timeout(Duration::from_secs(5), inbox.recv())
            .await
            .expect("a job_started within 5s")
            .expect("inbox closed");
        if it.payload["type"] == json!("job_started") {
            let id = it.payload["job_id"].to_string();
            started.insert(id, it.payload["starter"].clone());
        }
    }
    assert_eq!(started[&jid.to_string()], json!(en), "{started:?}");
    assert_eq!(started[&op.to_string()], Value::Null, "{started:?}");
    // the short rows and the full row
    let rows = call(&k, &rn, json!({"type": "status"})).await["jobs"].clone();
    let starter_of = |id: i64| {
        rows.as_array()
            .and_then(|a| a.iter().find(|j| j["job_id"] == json!(id)))
            .map(|j| j["starter"].clone())
    };
    assert_eq!(starter_of(jid), Some(json!(en)), "{rows}");
    assert_eq!(starter_of(op), Some(Value::Null), "{rows}");
    let full = call(&k, &rn, json!({"type": "status", "job_id": jid})).await;
    assert_eq!(full["jobs"][0]["starter"], json!(en), "{full}");
    // a monitor filed by the agent's call, and one by the operator
    let m = as_ear(json!({"type": "monitor", "job_id": jid, "notify": en, "match": "x"})).await;
    let mid = m["monitor_id"].as_i64().unwrap_or_else(|| panic!("{m}"));
    let o = call(
        &k,
        &rn,
        json!({"type": "monitor", "job_id": op, "notify": en, "match": "x"}),
    )
    .await;
    let oid = o["monitor_id"].as_i64().unwrap_or_else(|| panic!("{o}"));
    let mons = call(&k, &rn, json!({"type": "monitors"})).await["monitors"].clone();
    let mon_starter = |id: i64| {
        mons.as_array()
            .and_then(|a| a.iter().find(|x| x["monitor_id"] == json!(id)))
            .map(|x| x["starter"].clone())
    };
    assert_eq!(mon_starter(mid), Some(json!(en)), "{mons}");
    assert_eq!(mon_starter(oid), Some(Value::Null), "{mons}");
    stop_all(&k, &rn).await;
}
