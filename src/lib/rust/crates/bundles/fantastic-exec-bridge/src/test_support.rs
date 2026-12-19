//! FOR TESTS (this crate's and its dependents'): driving `start`, which acks at once
//! with the job id (#839).

use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};
use std::sync::Arc;

/// The job a `start` ran, as `status` shows it right after the ack (`job_id`, `status`,
/// `pty`, ...; `announced`: the ack). A refused start is its refusal.
pub async fn started(kernel: &Arc<Kernel>, a: &AgentId, payload: Value) -> Value {
    let ack =
        fantastic_kernel::test_support::send_settled(kernel, vec![Item::new(a.clone(), payload)])
            .await
            .remove(0)
            .result;
    if ack.get("job_id").is_none() {
        return ack;
    }
    let st = fantastic_kernel::test_support::send_settled(
        kernel,
        vec![Item::new(
            a.clone(),
            json!({"type": "status", "job_id": ack["job_id"]}),
        )],
    )
    .await
    .remove(0)
    .result;
    let mut job = st["jobs"][0].clone();
    job["announced"] = ack;
    job
}
