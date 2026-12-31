//! `sys::linux::power` against a fake UPower and a fake logind (`support/`) on
//! one private daemon, driven through the real bundle in a real in-memory kernel.

#![cfg(target_os = "linux")]

#[path = "support/bus.rs"]
mod bus;
#[path = "support/logind.rs"]
mod logind;
#[path = "support/upower.rs"]
mod upower;

use std::sync::Arc;
use std::time::Duration;

use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    AgentId, BundleRegistry, Item, Kernel,
};
use fantastic_system_agents::power::{PowerBundle, HANDLER_MODULE};
use fantastic_system_agents::sys::linux::LinuxPower;
use serde_json::{json, Value};

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

async fn state_where(k: &Arc<Kernel>, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..200 {
        let s = op(k, "power", json!({"type": "state"})).await;
        if ok(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never saw: {what}");
}

#[ignore = "needs dbus-daemon: cargo test -p fantastic-system-agents -- --ignored"]
#[tokio::test(flavor = "multi_thread")]
async fn power_reads_follows_and_acts_on_a_fake_bus() {
    let bus = bus::Bus::start();
    // a 50 % discharging battery
    let upower = upower::UPower::start(&bus, 50.0).await;
    let logind = logind::Logind::start(&bus).await;

    let mut reg = BundleRegistry::new();

    reg.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    reg.register(
        HANDLER_MODULE,
        PowerBundle::with_port(Arc::new(LinuxPower::new(bus.connect().await))),
    );
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().unwrap().id.0.clone();
    let r = op(&k, &root, json!({"type": "create_agent", "parent_id": root, "id": "power", "handler_module": HANDLER_MODULE})).await;
    assert!(r.get("error").is_none(), "{r}");

    let s = state_where(&k, "the 50 % battery", |s| s["battery"]["percent"] == 50.0).await;
    assert_eq!(s["battery"]["state"], "discharging", "{s}");
    assert_eq!(s["can"]["suspend"], "yes", "{s}");

    // a change on the bus reaches a watcher as a `state` event within a second
    let w = AgentId::from("watcher");
    let mut rx = k.ensure_inbox(&w);
    assert!(fantastic_kernel::send::as_operator(async {
        k.watch(&AgentId::from("power"), w).await
    })
    .await
    .is_none());
    upower.set_percentage(40.0).await;
    let start = std::time::Instant::now();
    loop {
        let item = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("a state event within 1 s")
            .expect("inbox open");
        if item.payload["type"] == "state" && item.payload["state"]["battery"]["percent"] == 40.0 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "no 40 % state within 1 s"
        );
    }

    // suspend reaches logind as Suspend(false)
    let r = op(&k, "power", json!({"type": "suspend"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert_eq!(
        logind.suspends(),
        vec![false],
        "one call, interactive is false"
    );

    // CanSuspend = na: the next read refuses suspend
    logind.set_can_suspend("na");
    upower.set_percentage(39.0).await;
    state_where(&k, "can.suspend = na", |s| s["can"]["suspend"] == "na").await;
    let r = op(&k, "power", json!({"type": "suspend"})).await;
    assert_eq!(r["reason"], "unsupported", "{r}");
}
