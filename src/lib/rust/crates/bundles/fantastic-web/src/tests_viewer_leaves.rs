//! A VIEWER THAT LEAVES HOLDS NO TERMINAL JOB (#1317). A terminal job's reader pauses
//! once a viewer that acked is 100,000 characters behind. A socket that watched the
//! agent and then goes — a page closed, a connection lost — is a watcher the kernel
//! drops, and the job reads on to its end. Another watcher of the agent stays the
//! whole time, so it is the leaving that frees the job, not an agent nobody watches.

use super::*;
use futures_util::SinkExt;
use tokio_tungstenite::tungstenite::Message as TMessage;

/// Waits for a line on its terminal, then prints 500,000 characters and `LAST`.
pub(super) const GATED_FLOOD: &str =
    "read go; /usr/bin/head -c 500000 /dev/zero | /usr/bin/tr '\\000' x; echo; echo LAST";

/// `payload` to agent `id`, as the operator; its result.
pub(super) async fn ask(kernel: &Arc<Kernel>, id: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(AgentId::from(id), payload)],
    )
    .await
    .remove(0)
    .result
}

/// [`GATED_FLOOD`] started on a terminal of `term`; its job.
pub(super) async fn start_flood(kernel: &Arc<Kernel>, term: &str) -> Value {
    let started = fantastic_exec_bridge::test_support::started(
        kernel,
        &AgentId::from(term),
        json!({"type": "start", "command": "/bin/sh", "args": ["-c", GATED_FLOOD],
               "pty": {"cols": 80, "rows": 24}}),
    )
    .await;
    assert_eq!(started["pty"], json!(true), "{started}");
    started["job_id"].clone()
}

/// A watcher of `term` that takes its stream and never acks, for as long as the test runs.
pub(super) async fn stays(kernel: &Arc<Kernel>, term: &str) {
    let w = AgentId::from("stays_unacked");
    let mut rx = kernel.ensure_inbox(&w);
    assert!(
        fantastic_kernel::send::as_operator(kernel.watch(&AgentId::from(term), w))
            .await
            .is_none()
    );
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
}

/// The flood let go, then until the viewer's backlog has paused `job`'s reader.
pub(super) async fn flood_until_paused(kernel: &Arc<Kernel>, term: &str, job: &Value) {
    ask(
        kernel,
        term,
        json!({"type": "write", "job_id": job, "data": "go\n"}),
    )
    .await;
    let end = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let st = ask(
            kernel,
            term,
            json!({"type": "ack", "job_id": job, "chars": 0}),
        )
        .await;
        if st["paused"] == json!(true) {
            return;
        }
        assert!(tokio::time::Instant::now() < end, "not paused: {st}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `job` reaches its end by itself, with the last line it printed.
pub(super) async fn reads_on_to_its_end(kernel: &Arc<Kernel>, term: &str, job: &Value, way: &str) {
    let end = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let st = ask(kernel, term, json!({"type": "status", "job_id": job})).await;
        if st["jobs"][0]["status"] != json!("running") {
            assert_eq!(st["jobs"][0]["status"], json!("done"), "{way}: {st}");
            break;
        }
        assert!(
            tokio::time::Instant::now() < end,
            "{way}: the job is still held: {st}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let t = ask(
        kernel,
        term,
        json!({"type": "tail", "job_id": job, "lines": 2}),
    )
    .await;
    let last = t["lines"].as_array().is_some_and(|ls| {
        ls.iter()
            .any(|l| l["line"].as_str().is_some_and(|t| t.contains("LAST")))
    });
    assert!(last, "{way}: the end of the output was not read");
}

/// A socket watches the terminal, acks once and falls behind; the job pauses. The
/// socket then goes, closed by its page or simply lost, and the job reads on.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_socket_that_goes_frees_the_terminal_job_its_backlog_paused() {
    for way in ["closed", "lost"] {
        let tmp = TempDir::new().unwrap();
        let web = format!("web_vl_{way}");
        let (kernel, port) = super::binary_path::stage(&tmp, &web).await;
        stays(&kernel, "term").await;
        let job = start_flood(&kernel, "term").await;
        let (mut ws, _) =
            tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/{web}/ws"))
                .await
                .expect("ws connect");
        ws.send(TMessage::Text(
            json!({"type": "watch", "src": "term"}).to_string(),
        ))
        .await
        .unwrap();
        // the viewer's first ack, on the same socket after its watch: the grace ends
        ws.send(TMessage::Text(
            json!({"type": "call", "id": "a1", "target": "term",
                   "payload": {"type": "ack", "job_id": job, "chars": 0}})
            .to_string(),
        ))
        .await
        .unwrap();
        let acked = super::ws_answer(&mut ws, &json!("a1")).await.0;
        assert_eq!(
            acked["data"],
            json!({"unacked": 0, "paused": false}),
            "{way}: {acked}"
        );
        // it reads nothing more: what the job prints stays unacked
        flood_until_paused(&kernel, "term", &job).await;
        if way == "closed" {
            ws.close(None).await.unwrap();
        }
        drop(ws);
        reads_on_to_its_end(&kernel, "term", &job, way).await;
    }
}
