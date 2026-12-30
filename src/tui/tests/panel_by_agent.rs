//! AN AGENT OF THE CANVAS MAKES A PANEL (#1325) on the shipped blueprint: a program agent goes
//! through an exec agent and a file agent, and one that may not call them is not made, since its
//! view would stay empty and only the kernel's log would say why. The way the refusal names, all
//! three in one `create_agent`, works with the lines an agent on a canvas holds.
//!
//! Its own integration binary: the bundles clamp against the process cwd and the user home
//! is an env var, both process-global (see `boot_kernel_public.rs`).

use std::sync::Arc;

use fantastic_kernel::{AgentId, Item, Kernel};
use fantastic_tui::{boot_kernel, seed_dir_with, stop_kernel};
use serde_json::{json, Value};

const AI: &str = "maker";
const VIEW: &str = "export function mount(ctx) { ctx.root.textContent = 'drawn'; }";

fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("fc-panel-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The shipped tree of `dir`, up and its agents booted.
async fn boot(dir: &std::path::Path) -> Arc<Kernel> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(move |r: Result<Arc<Kernel>, String>| async move {
        let _ = tx.send(r);
    });
    let served = fantastic_tui::done(|_| async {});
    boot_kernel(
        &dir.join(".fantastic"),
        dir,
        &[],
        None,
        None,
        started,
        served,
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(60), rx)
        .await
        .expect("started (hang guard)")
        .expect("started once")
        .expect("boots")
}

/// One call as the operator (`None`) or as the agent `by`, settled.
async fn call(k: &Arc<Kernel>, by: Option<&str>, to: &str, payload: Value) -> Value {
    let item = Item::new(AgentId::from(to), payload).with_timeout(20.0);
    let mut out = match by {
        Some(a) => {
            let sent = fantastic_kernel::test_support::settled(k, vec![item]);
            fantastic_kernel::test_support::as_agent(a, sent).await
        }
        None => fantastic_kernel::test_support::send_settled(k, vec![item]).await,
    };
    out.remove(0).result
}

/// The program agent `id`, whose `renderer` lies in `folder`.
fn panel(id: &str, exec: &str, files: &str) -> Value {
    json!({"id": id, "handler_module": "py_agent.tools", "command": "python3",
           "args": ["-c", "pass"], "verbs": {}, "folder": ".", "renderer": "view.js",
           "exec_bridge_id": exec, "file_bridge_id": files})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_of_the_canvas_makes_a_panel_whose_view_is_drawn() {
    std::env::set_var("FANTASTIC_HOME", folder("home"));
    let dir = folder("dir");
    assert_eq!(seed_dir_with(&dir.join(".fantastic"), &[]), Ok(true));
    std::env::set_current_dir(&dir).unwrap();
    std::fs::write(dir.join("view.js"), VIEW).unwrap();
    let k = boot(&dir).await;
    // an agent under the canvas with the canvas lines a chat there is given
    let what = json!({"file_bridge.tools": {"*": "*"}, "exec_bridge.tools": {"*": "*"},
                      "py_agent.tools": {"*": "*"}});
    let made = call(&k, None, "kernel", json!({"type": "create_agent", "parent_id": "canvas_root",
        "id": AI, "handler_module": "ai_chat.tools", "memory_store_id": "memory",
        "can": {"canvas_root": {"call": ["create", "state"], "create": {"who": ["*"], "what": what}}}}))
    .await;
    assert_eq!(made["id"], AI, "{made}");

    // ONE BY ONE: the two bridges, then the panel that names them
    let create = |record: Value| json!({"type": "create", "record": record});
    for record in [
        json!({"id": "a_files", "handler_module": "file_bridge.tools", "root": ".", "allow": ["."]}),
        json!({"id": "a_exec", "handler_module": "exec_bridge.tools", "cwd": ".",
               "allowed": [".*"], "inherit_env": ["PATH"]}),
    ] {
        let r = call(&k, Some(AI), "canvas_root", create(record)).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    let r = call(
        &k,
        Some(AI),
        "canvas_root",
        create(panel("a", "a_exec", "a_files")),
    )
    .await;
    let hint = r["hint"].as_str().unwrap_or_default();
    assert!(hint.contains("`create_agent` of `kernel`"), "{r}");
    let why = r["error"].as_str().unwrap();
    for line in ["a_exec", "start", "a_files", "read_stream", "watch_path"] {
        assert!(why.contains(line), "`{line}` is named: {why}");
    }
    assert!(k.resolve_target("a").is_none(), "nothing is made");

    // ALL THREE IN ONE CALL
    let mut one = panel("b", "b_exec", "b_files");
    one["type"] = json!("create_agent");
    one["parent_id"] = json!("canvas_root");
    one["meta"] = json!({"x": 700, "y": 40, "w": 300, "h": 200});
    one["agents"] = json!([
        {"id": "b_exec", "handler_module": "exec_bridge.tools", "cwd": ".", "allowed": [".*"],
         "inherit_env": ["PATH"], "can": {"b": {"call": ["result"]}}},
        {"id": "b_files", "handler_module": "file_bridge.tools", "root": ".", "allow": ["."]},
    ]);
    let r = call(&k, Some(AI), "kernel", one).await;
    assert_eq!(r["id"], "b", "{r}");
    // its view is the file's text, read through its own file agent
    let drawn = async {
        loop {
            let view = k.resolve_target("b").and_then(|b| {
                k.bundles
                    .get(b.handler_module.as_deref()?)?
                    .renderer(&b.record().meta)
            });
            if view.is_some_and(|v| v.contains("drawn")) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), drawn)
        .await
        .expect("the view is drawn (hang guard)");
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
}
