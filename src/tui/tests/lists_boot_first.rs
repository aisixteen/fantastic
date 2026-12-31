//! A chat paused before a restart is `paused` in the agent list after it (#714): the shell boots
//! the agent list first (#871: the sidebar's child `agents`), so its tap on the kernel's state
//! stream hears the `paused` each chat says at its own boot when its store says paused.
//!
//! The chat sits directly under the root with an id that sorts before `sidebar`, in a tree with
//! no order file (`children.yaml`: one written before the loader kept the children's order), so
//! the disk walk registers it in name order, ahead of the stock tree's agent list: only the boot
//! order puts the list ahead of it.
//!
//! Its own integration binary: the bundles clamp against the process cwd and the user home is
//! an env var, both process-global (see `boot_kernel_public.rs`).

use std::path::PathBuf;
use std::sync::Arc;

use fantastic_kernel::{AgentId, Item, Kernel};
use fantastic_tui::{boot_kernel, seed_dir_with, stop_kernel};
use serde_json::{json, Value};

const CHAT: &str = "c714";

/// A chat on a provider whose model nobody serves: pause and resume never call the model.
/// The stock tree seeds the sidebar and its lists.
const BLUEPRINT: &str = "\
agents:
  - id: c714
    handler_module: ai_chat.tools
    provider_id: p714
    memory_store_id: memory
    can:
      memory: {call: [append, read]}
      p714: {call: [\"*\"]}
  - id: p714
    handler_module: vllm_backend.tools
    endpoint: http://127.0.0.1:9/v1
    model: stub
";

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fc-lists-first-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn call(k: &Arc<Kernel>, to: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(to), payload)])
        .await
        .remove(0)
        .result
}

/// The phases the agent list holds once it holds one for `CHAT` (the tap publishes off the call
/// that emitted), or what it holds after 2 s.
///
/// Without the phase of the shipped `lead`: its setup speaks first in a fresh tree.
async fn phase_of(k: &Arc<Kernel>) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        last = call(k, "agents", json!({"type": "reflect"})).await["phases"].clone();
        if let Some(m) = last.as_object_mut() {
            m.remove("lead");
        }
        if last.get(CHAT).is_some() {
            return last;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    last
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_paused_before_a_restart_is_paused_in_the_agent_list_after_it() {
    let home = folder("home");
    std::env::set_var("FANTASTIC_HOME", &home);
    let dir = folder("dir");
    assert_eq!(
        seed_dir_with(&dir.join(".fantastic"), &[BLUEPRINT]),
        Ok(true)
    );
    std::env::set_current_dir(&dir).unwrap();
    let state = dir.join(".fantastic");
    // no order file: the walk reads the root's children in name order
    std::fs::remove_file(state.join(fantastic_kernel::persistence::ORDER_FILE)).unwrap();

    let k = booted(
        &state,
        &dir,
        &[],
        None,
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .expect("boots");
    let order = k.agent_ids();
    let at = |id: &str| {
        order
            .iter()
            .position(|a| a.as_str() == id)
            .unwrap_or_else(|| panic!("`{id}` hydrated"))
    };
    assert!(
        at(CHAT) < at("agents"),
        "the chat is registered ahead of the agent list: {order:?}"
    );
    let r = call(&k, CHAT, json!({"type": "pause"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        phase_of(&k).await,
        json!({CHAT: "paused"}),
        "paused while running"
    );
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;

    let k = booted(
        &state,
        &dir,
        &[],
        None,
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .expect("boots again");
    assert_eq!(
        phase_of(&k).await,
        json!({CHAT: "paused"}),
        "the agent list heard the chat's boot"
    );
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;

    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    for p in [&dir, &home] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// [`boot_kernel`], its start taken: the kernel once it is up and its agents booted, or why
/// not (#920: the boot does not wait; this test is the host that takes the message).
async fn booted(
    state: &std::path::Path,
    work: &std::path::Path,
    extras: &[fantastic_tui::Extra],
    port: Option<u16>,
    bind: Option<String>,
    served: fantastic_tui::Done<Result<(), String>>,
) -> Result<std::sync::Arc<fantastic_kernel::Kernel>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(
        move |r: Result<std::sync::Arc<fantastic_kernel::Kernel>, String>| async move {
            let _ = tx.send(r);
        },
    );
    boot_kernel(state, work, extras, port, bind, started, served).await;
    tokio::time::timeout(std::time::Duration::from_secs(120), rx)
        .await
        .expect("started (hang guard)")
        .expect("started once")
}
