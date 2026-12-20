//! A kernel's `relay_connector` leg, as two probes wire it (E118 against a stub relay, E274
//! against a real `relayd`): the password ref on `creds`, the leg `rly` created, booted, and
//! polled up. One owner for the wiring; the probes keep their own relays and their checks.

use super::poll;
use crate::host::HostKernel;
use crate::value::{short, truthy};
use crate::verdict::Checks;
use crate::Result;
use serde_json::{json, Value};
use std::time::Duration;

/// The leg's id on every kernel.
pub const LEG: &str = "rly";

async fn send(k: &HostKernel, target: &str, payload: Value) -> Result<Value> {
    Ok(k.send_timeout(target, payload, Duration::from_secs(60))
        .await?
        .data)
}

/// The leg's lines: its credential store, and — when `serving` — the `fb` it serves
/// to the other kernel. Without the `fb` line a tunneled call to `fb` is refused.
#[must_use]
pub fn lines(serving: bool) -> serde_json::Value {
    if serving {
        json!({"creds": {"call": ["get"]}, "fb": {"call": ["*"]}})
    } else {
        json!({"creds": {"call": ["get"]}})
    }
}

/// Put the relay's password ref on `creds` (bound to the relay's `127.0.0.1:<relay_port>`, the value read
/// from the env var `pw_var`), create the `relay_connector` leg `rly` under `rest` as the guid `me` with
/// partner `other` (its own `can` lines: `get` on `creds`, every verb on `fb`), and boot it.
///
/// # Errors
/// A transport failure; a refusal is a failed check.
pub async fn attach_leg(
    k: &HostKernel,
    relay_port: u16,
    me: &str,
    other: &str,
    pw_var: &str,
    c: &mut Checks,
) -> Result<()> {
    let u = send(
        k,
        &k.root_id.clone(),
        json!({"type": "update_agent", "id": "creds",
               "refs": {"relay": {"host": format!("127.0.0.1:{relay_port}"), "env": {"password": pw_var}}}}),
    )
    .await?;
    c.need(
        u["updated"] == true,
        format!(":{} relay ref on creds: {}", k.port, short(&u, 240)),
    );
    let create = json!({"type": "create_agent", "parent_id": "rest", "handler_module": "relay_connector.tools", "id": LEG, "transport": "relay",
        "relay_url": format!("ws://127.0.0.1:{relay_port}"), "guid": me, "partner_guid": other,
        "credentials": {"store": "creds", "ref": "relay"}, "heartbeat": 0, "reconnect": 1,
        "can": lines(true)});
    let rec = send(k, &k.root_id.clone(), create).await?;
    c.need(
        rec["id"] == LEG,
        format!(":{} create {LEG} ({me}): {}", k.port, short(&rec, 240)),
    );
    let b = send(k, LEG, json!({"type": "boot"})).await?;
    c.need(
        !truthy(&b["error"]),
        format!(":{} {LEG} boot: {}", k.port, short(&b, 240)),
    );
    Ok(())
}

/// Poll the leg's `connected` flag up (or down, with `want` false) for `bound`; the last reflect.
///
/// # Errors
/// A transport failure.
pub async fn leg_is(k: &HostKernel, want: bool, bound: Duration) -> Result<(bool, Value)> {
    let hit = poll(bound, Duration::from_millis(200), || async {
        Ok((send(k, LEG, json!({"type": "reflect"})).await?["connected"] == want).then_some(()))
    })
    .await?;
    Ok((
        hit.is_some(),
        send(k, LEG, json!({"type": "reflect"})).await?,
    ))
}
