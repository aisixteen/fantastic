//! `sys::linux::network` against a fake NetworkManager
//! (`support/network_manager.rs`) on a private daemon, driven through the real
//! bundle in a real in-memory kernel.

#![cfg(target_os = "linux")]

#[path = "support/bus.rs"]
mod bus;
#[path = "support/network_manager.rs"]
mod network_manager;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use fantastic_kernel::{
    bootstrap::{bootstrap, BootstrapOptions},
    AgentId, BundleRegistry, Item, Kernel,
};
use fantastic_system_agents::network::{NetworkBundle, HANDLER_MODULE};
use fantastic_system_agents::sys::linux::LinuxNetwork;
use network_manager::{AccessPoint, NetworkManager, Settings};
use serde_json::{json, Value};
use zbus::zvariant::{OwnedValue, Value as V};

async fn op(k: &Arc<Kernel>, target: &str, payload: Value) -> Value {
    fantastic_kernel::test_support::send_settled(k, vec![Item::new(AgentId::from(target), payload)])
        .await
        .remove(0)
        .result
}

async fn state_where(k: &Arc<Kernel>, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..200 {
        last = op(k, "network", json!({"type": "state"})).await;
        if ok(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never saw: {what}; the last state: {last}");
}

/// A saved Wi-Fi connection's settings.
fn wifi_settings(id: &str, uuid: &str, ssid: &[u8]) -> Settings {
    let owned = |v: V<'_>| OwnedValue::try_from(v).unwrap();
    let section = |keys: Vec<(&str, V<'_>)>| {
        let keys = keys.into_iter();
        keys.map(|(k, v)| (k.to_string(), owned(v))).collect()
    };
    HashMap::from([
        (
            "connection".to_string(),
            section(vec![
                ("id", id.into()),
                ("uuid", uuid.into()),
                ("type", "802-11-wireless".into()),
            ]),
        ),
        (
            "802-11-wireless".to_string(),
            section(vec![("ssid", ssid.to_vec().into())]),
        ),
    ])
}

#[ignore = "needs dbus-daemon: cargo test -p fantastic-system-agents -- --ignored"]
#[tokio::test(flavor = "multi_thread")]
async fn network_reads_classifies_connects_and_forgets_on_a_fake_bus() {
    let bus = bus::Bus::start();
    let nm = NetworkManager::start(&bus).await;

    // 1. an ethernet device, a Wi-Fi device, three APs (open, WPA2, SAE) and a
    //    saved connection for the SAE one
    nm.add_ethernet("enp0s2").await;
    let wifi = nm.add_wifi("wlan0").await;
    let ap = |ssid, strength, flags, rsn_flags| AccessPoint {
        ssid,
        strength,
        flags,
        wpa_flags: 0,
        rsn_flags,
    };
    nm.add_access_point(ap("cafe", 80, 0, 0)).await;
    let psk = nm.add_access_point(ap("home", 70, 1, 0x188)).await;
    nm.add_access_point(ap("safe", 60, 1, 0x408)).await;
    let known = nm
        .add_connection(wifi_settings("safe-conn", "uuid-safe", b"safe"))
        .await;

    let mut reg = BundleRegistry::new();

    reg.register(
        fantastic_core::HANDLER_MODULE,
        fantastic_core::KernelStateBundle::default(),
    );
    reg.register(
        HANDLER_MODULE,
        NetworkBundle::with_port(Arc::new(LinuxNetwork::new(bus.connect().await))),
    );
    let k = Arc::clone(
        &bootstrap(reg, BootstrapOptions::in_memory())
            .expect("boots")
            .kernel,
    );
    let root = k.root().unwrap().id.0.clone();
    let r = op(&k, &root, json!({"type": "create_agent", "parent_id": root, "id": "network", "handler_module": HANDLER_MODULE})).await;
    assert!(r.get("error").is_none(), "{r}");

    // 2. the state reads right, and the security is classified
    let s = state_where(&k, "three access points", |s| {
        s["access_points"].as_array().is_some_and(|a| a.len() == 3)
    })
    .await;
    let devs: Vec<(&str, &str, &str)> = s["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["iface"].as_str().unwrap(),
                d["kind"].as_str().unwrap(),
                d["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(devs.contains(&("enp0s2", "ethernet", "activated")), "{s}");
    assert!(devs.contains(&("wlan0", "wifi", "disconnected")), "{s}");
    let aps: Vec<(&str, &str, bool)> = s["access_points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["ssid"].as_str().unwrap(),
                a["security"].as_str().unwrap(),
                a["known"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        aps,
        vec![
            ("cafe", "open", false),
            ("home", "wpa-psk", false),
            ("safe", "sae", true)
        ]
    );
    assert_eq!(s["known"][0]["uuid"], "uuid-safe", "{s}");

    // 3. connect to the unknown WPA2 AP: AddAndActivateConnection with the tree
    let r = op(
        &k,
        "network",
        json!({"type": "connect", "ssid": "home", "password": "correct horse"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let made = nm.added();
    assert_eq!(made.len(), 1, "{made:?}");
    let (tree, device, on) = &made[0];
    assert_eq!(device, &wifi);
    let text = |section: &str, key: &str| {
        String::try_from(tree[section][key].try_clone().unwrap()).unwrap()
    };
    assert_eq!(text("connection", "type"), "802-11-wireless");
    assert_eq!(text("connection", "id"), "home");
    assert_eq!(text("802-11-wireless", "mode"), "infrastructure");
    assert_eq!(text("802-11-wireless-security", "key-mgmt"), "wpa-psk");
    assert_eq!(text("802-11-wireless-security", "psk"), "correct horse");
    let ssid: Vec<u8> = tree["802-11-wireless"]["ssid"]
        .try_clone()
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(ssid, b"home");
    let perms: Vec<String> = tree["connection"]["permissions"]
        .try_clone()
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(
        perms,
        vec![format!(
            "user:{}",
            fantastic_system_agents::sys::user_name()
        )]
    );
    assert_eq!(on, &psk, "the AP's path is the specific object");

    // ... to the known one: ActivateConnection, no new connection
    let r = op(&k, "network", json!({"type": "connect", "ssid": "safe"})).await;
    assert!(r.get("error").is_none(), "{r}");
    let activated = nm.activated();
    assert_eq!(activated.len(), 1, "{activated:?}");
    assert_eq!(activated[0].0, known);
    assert_eq!(activated[0].1, wifi);
    assert_eq!(nm.added().len(), 1);

    // 4. forget deletes it
    let r = op(
        &k,
        "network",
        json!({"type": "forget", "uuid": "uuid-safe"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    // the fake drops the object on Delete: the connection is gone from the list
    // (the one `connect` made stays: the fake saves what it is given)
    let s = state_where(&k, "the connection forgotten", |s| {
        s["known"]
            .as_array()
            .is_some_and(|k| !k.iter().any(|c| c["uuid"] == "uuid-safe"))
    })
    .await;
    assert!(
        s["known"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "home"),
        "{s}"
    );
}
