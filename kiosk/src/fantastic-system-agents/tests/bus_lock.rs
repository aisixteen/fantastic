//! `sys::linux::lock` against a fake logind (`support/logind.rs`, with the
//! user's `Display` set), through the real bundle in a real in-memory kernel.
//! `<home>` is a temp dir.

#![cfg(target_os = "linux")]

#[path = "support/bus.rs"]
mod bus;
#[path = "support/logind.rs"]
mod logind;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    AgentId, BundleRegistry, Item, Kernel,
};
use fantastic_system_agents::lock::{LockBundle, HANDLER_MODULE};
use fantastic_system_agents::sys::linux::LinuxLock;
use serde_json::{json, Value};

const PIN: &str = "2468";

/// A temp `<home>`, removed on drop.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let dir =
            std::env::temp_dir().join(format!("fantastic_lock_bus_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

async fn state_where(k: &Arc<Kernel>, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..200 {
        last = op(k, "lock", json!({"type": "state"})).await;
        if ok(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never saw: {what}; the last state: {last}");
}

/// How many sleep inhibitors the agent holds.
fn inhibitors(logind: &logind::Logind) -> usize {
    let held = logind.inhibitors();
    held.iter()
        .filter(|(what, who)| what == "sleep" && who == "fantastic")
        .count()
}

struct World {
    _bus: bus::Bus,
    logind: logind::Logind,
    _home: Home,
    k: Arc<Kernel>,
}

/// logind with the kiosk user (uid 1000) in session `c1`, its `Display`; the
/// agent on it with the PIN `2468` set.
async fn world(name: &str) -> World {
    let bus = bus::Bus::start();
    let logind = logind::Logind::start(&bus).await;
    logind.add_session("c1").await;
    logind.set_display("c1").await;
    let home = Home::new(name);
    let mut reg = BundleRegistry::new();
    reg.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    reg.register(
        HANDLER_MODULE,
        LockBundle::with_port(Arc::new(LinuxLock::with_home(bus.connect().await, &home.0))),
    );
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().unwrap().id.0.clone();
    let r = op(&k, &root, json!({"type": "create_agent", "parent_id": root, "id": "lock", "handler_module": HANDLER_MODULE})).await;
    assert!(r.get("error").is_none(), "{r}");
    state_where(&k, "available", |s| s["available"] == true).await;
    let r = op(&k, "lock", json!({"type": "set_pin", "new": PIN})).await;
    assert_eq!(r["has_pin"], true, "{r}");
    // the PIN is in lock.yaml, hashed, private
    let text = std::fs::read_to_string(home.0.join("lock.yaml")).unwrap();
    assert!(text.contains("$argon2id$") && !text.contains(PIN), "{text}");
    World {
        _bus: bus,
        logind,
        _home: home,
        k,
    }
}

#[ignore = "needs dbus-daemon: cargo test -p fantastic-system-agents -- --ignored"]
#[tokio::test(flavor = "multi_thread")]
async fn an_emitted_lock_locks() {
    let w = world("lock").await;
    // `loginctl lock-session` is the session's `Lock` signal
    w.logind.lock("c1").await;
    let s = state_where(&w.k, "locked", |s| s["locked"] == true).await;
    assert_eq!(s["has_pin"], true, "{s}");
    // and the agent mirrors it into the session's LockedHint
    let hints = w.logind.locked_hints("c1");
    let last = *hints.last().expect("SetLockedHint was called");
    assert!(last, "{hints:?}");
}

#[ignore = "needs dbus-daemon: cargo test -p fantastic-system-agents -- --ignored"]
#[tokio::test(flavor = "multi_thread")]
async fn unlock_with_the_right_pin_unlocks_and_calls_set_locked_hint_false() {
    let w = world("unlock").await;
    w.logind.lock("c1").await;
    state_where(&w.k, "locked", |s| s["locked"] == true).await;
    let r = op(&w.k, "lock", json!({"type": "unlock", "pin": "0000"})).await;
    assert_eq!(r["reason"], "wrong_pin", "{r}");
    assert_eq!(r["failures"], Value::Null, "a refusal is not a state: {r}");
    let r = op(&w.k, "lock", json!({"type": "unlock", "pin": PIN})).await;
    assert_eq!(
        (r["locked"].clone(), r["failures"].clone()),
        (json!(false), json!(0)),
        "{r}"
    );
    let hints = w.logind.locked_hints("c1");
    let last = *hints.last().expect("SetLockedHint was called");
    assert!(!last, "the last SetLockedHint is false: {hints:?}");
    // the PIN survives a restart of the agent: a new one reads has_pin from lock.yaml
}

#[ignore = "needs dbus-daemon: cargo test -p fantastic-system-agents -- --ignored"]
#[tokio::test(flavor = "multi_thread")]
async fn five_wrong_pins_set_retry_at_ms() {
    let w = world("wrong").await;
    let r = op(&w.k, "lock", json!({"type": "lock"})).await;
    assert_eq!(r["locked"], true, "{r}");
    for n in 1..=4 {
        let r = op(&w.k, "lock", json!({"type": "unlock", "pin": "1111"})).await;
        assert_eq!(r["reason"], "wrong_pin", "try {n}: {r}");
    }
    let s = op(&w.k, "lock", json!({"type": "state"})).await;
    assert_eq!(
        (s["failures"].clone(), s["retry_at_ms"].clone()),
        (json!(4), Value::Null)
    );
    let r = op(&w.k, "lock", json!({"type": "unlock", "pin": "1111"})).await;
    assert_eq!(r["reason"], "wrong_pin", "{r}");
    let s = op(&w.k, "lock", json!({"type": "state"})).await;
    assert_eq!(s["failures"], 5, "{s}");
    let retry = s["retry_at_ms"].as_u64().expect("retry_at_ms is set");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(
        retry > now && retry <= now + 31_000,
        "30 s from now: {retry} vs {now}"
    );
    // even the right PIN waits
    let r = op(&w.k, "lock", json!({"type": "unlock", "pin": PIN})).await;
    assert_eq!(r["reason"], "retry_later", "{r}");
}

#[ignore = "needs dbus-daemon: cargo test -p fantastic-system-agents -- --ignored"]
#[tokio::test(flavor = "multi_thread")]
async fn prepare_for_sleep_true_locks_and_releases_the_inhibitor() {
    let w = world("sleep").await;
    assert_eq!(
        inhibitors(&w.logind),
        1,
        "the agent holds a sleep inhibitor"
    );
    w.logind.prepare_for_sleep(true).await;
    state_where(&w.k, "locked for the sleep", |s| s["locked"] == true).await;
    for _ in 0..100 {
        if inhibitors(&w.logind) == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(inhibitors(&w.logind), 0, "released, so sleep proceeds");
    // waking takes a new one
    w.logind.prepare_for_sleep(false).await;
    for _ in 0..100 {
        if inhibitors(&w.logind) == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no new inhibitor after PrepareForSleep(false)");
}

#[ignore = "needs dbus-daemon: cargo test -p fantastic-system-agents -- --ignored"]
#[tokio::test(flavor = "multi_thread")]
async fn a_new_display_moves_the_subscription() {
    let w = world("display").await;
    w.logind.add_session("c2").await;
    w.logind.set_display("c2").await;
    // a Lock on the new session locks (the signal is sent until the agent has moved)
    let mut locked = false;
    for _ in 0..60 {
        w.logind.lock("c2").await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        if op(&w.k, "lock", json!({"type": "state"})).await["locked"] == true {
            locked = true;
            break;
        }
    }
    assert!(
        locked,
        "a Lock on the new display session never reached the agent"
    );
    let r = op(&w.k, "lock", json!({"type": "unlock", "pin": PIN})).await;
    assert_eq!(r["locked"], false, "{r}");
    // the old session is no longer followed
    w.logind.lock("c1").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let s = op(&w.k, "lock", json!({"type": "state"})).await;
    assert_eq!(
        s["locked"], false,
        "a Lock on the old session is ignored: {s}"
    );
}
