//! WHERE THE SIX AGENTS LIVE, proved on a booted folder: one of each under the sidebar, the
//! page's leg calls them and nothing on a canvas does.
//!
//! Its own integration binary: the user home and the bus addresses are env vars.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fantastic_kernel::outcome::Item;
use fantastic_kernel::test_support::{as_agent, settled};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

/// The page's column, the page's leg, the leg's host, a canvas: each found by its bundle.
const SIDEBAR: &str = "sidebar.tools";
const LEG: &str = "web_ws.tools";
const HOST: &str = "web.tools";
const CANVAS: &str = "canvas.tools";
const LOCK: &str = "lock.tools";
const PIN: &str = "739164820517";

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiosk-placement-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The kernel of `dir`, seeded as the binary seeds it.
async fn booted(dir: &Path) -> Arc<Kernel> {
    let state = dir.join(".fantastic");
    assert_eq!(
        fantastic_tui::seed_dir_with(&state, &[fantastic_kiosk::BLUEPRINT]),
        Ok(true)
    );
    let (tx, rx) = tokio::sync::oneshot::channel();
    fantastic_tui::boot_kernel(
        &state,
        dir,
        &[fantastic_kiosk::register],
        None,
        None,
        fantastic_tui::done(move |r| async move {
            let _ = tx.send(r);
        }),
        fantastic_tui::done(|_| async {}),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(120), rx)
        .await
        .expect("started (hang guard)")
        .expect("started once")
        .expect("the kiosk's folder boots")
}

fn all(k: &Kernel, bundle: &str) -> Vec<AgentId> {
    fantastic_tui::find::by_bundle(k, bundle)
        .into_iter()
        .map(|id| AgentId::from(id.as_str()))
        .collect()
}

/// The one agent of `bundle`.
fn one(k: &Kernel, bundle: &str) -> AgentId {
    match all(k, bundle).as_slice() {
        [id] => id.clone(),
        many => panic!("{bundle}: {many:?}"),
    }
}

/// `payload` to `target` as `caller`'s call: its reply.
async fn call(k: &Arc<Kernel>, caller: &AgentId, target: &AgentId, payload: Value) -> Value {
    let items = vec![Item::new(target.clone(), payload)];
    let mut out = as_agent(caller.clone(), settled(k, items)).await;
    out.remove(0).result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_reaches_the_six_and_nothing_on_a_canvas_does() {
    let home = folder("home");
    std::env::set_var("FANTASTIC_HOME", &home);
    // no bus: this test never reaches the machine's own services
    std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent/system");
    std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/session");
    let dir = folder("dir");
    let k = booted(&dir).await;
    let (sidebar, leg, host, lock) = (one(&k, SIDEBAR), one(&k, LEG), one(&k, HOST), one(&k, LOCK));

    // one of each, under the sidebar; the page's leg may call every verb its view calls
    for module in fantastic_kiosk::HANDLER_MODULES {
        let id = one(&k, module);
        let record = k.resolve_target(&id.0).unwrap().record();
        assert_eq!(
            record.parent_id.as_deref(),
            Some(sidebar.0.as_str()),
            "{module}"
        );
        for verb in fantastic_system_agents::verbs(module) {
            assert!(
                k.may_call(&leg, verb, &id),
                "{leg:?} calls {verb} of {id:?}"
            );
        }
        let state = call(&k, &leg, &id, json!({"type": "state"})).await;
        assert!(state.get("error").is_none(), "{module}: {state}");
        assert!(state["available"].is_boolean(), "{module}: {state}");
    }

    // every canvas's page draws the sidebar, so the lock's view is mounted on it
    let canvases = all(&k, CANVAS);
    assert!(!canvases.is_empty());
    for c in &canvases {
        let record = k.resolve_target(&c.0).unwrap().record();
        assert_eq!(
            record.meta.get("sidebar_id"),
            Some(&json!(sidebar.0)),
            "{c:?}"
        );
    }

    // an AI agent the page makes on a canvas
    let made = call(
        &k,
        &leg,
        &canvases[0],
        json!({"type": "create", "record": {"handler_module": "ai_chat.tools"}}),
    )
    .await;
    let ai = AgentId::from(
        made["id"]
            .as_str()
            .unwrap_or_else(|| panic!("no AI: {made}")),
    );

    // who may open the screen or change the PIN: the page's leg, its host, and the agents
    // above the lock; no other agent of the tree
    let root = k.root().unwrap().id.clone();
    for verb in ["lock", "unlock", "set_pin", "clear_pin", "set_auto_lock"] {
        let mut who: Vec<AgentId> = k
            .agent_ids()
            .into_iter()
            .filter(|a| *a != lock && k.may_call(a, verb, &lock))
            .collect();
        who.sort_by(|a, b| a.0.cmp(&b.0));
        let mut want = vec![root.clone(), sidebar.clone(), host.clone(), leg.clone()];
        want.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(who, want, "{verb}");
    }
    for module in fantastic_kiosk::HANDLER_MODULES {
        let id = one(&k, module);
        for verb in fantastic_system_agents::verbs(module) {
            assert!(!k.may_call(&ai, verb, &id), "the AI calls {verb} of {id:?}");
        }
    }
    for payload in [
        json!({"type": "unlock", "pin": PIN}),
        json!({"type": "state"}),
    ] {
        let refused = call(&k, &ai, &lock, payload).await;
        assert_eq!(refused["reason"], "unknown_agent", "{refused}");
    }

    fantastic_tui::stop_kernel(&k, Duration::from_secs(5)).await;
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}
