//! Boot the fantastic OS image in QEMU and check the system agents (Phase 4+9, #55).
//!
//!     fantastic-e2e e2e-system --image dist/os/fantastic-os_<v>.raw --arch x86-64|arm64 \
//!         --out os-e2e-system [--timeout 600] [--step 90] [--only system,network,audio,notifications,displays]
//!
//! `--timeout` bounds the boot, up to the kiosk's run file; `--step` bounds each later
//! wait. The steps are the issue's, in this order (`system` always runs first: the others
//! need its port):
//!
//! * `system` — the kiosk's home started the `system` canvas (`fantastic canvas` on the
//!   kiosk binary) as the user unit `fantastic-system.service`, not a session scope; the
//!   home lists it running with that pid; the six agents (power, network, audio, displays,
//!   notifications, lock) answer `reflect`
//! * `audio` — one default sink; `set_volume` and `set_mute` reach `wpctl`; a change made
//!   by `wpctl` itself arrives as a `state` event on a watch
//! * `network` — the QEMU ethernet is `activated` with a 10.0.2.x address; `deactivate` and
//!   `activate` reach NetworkManager and each makes a `state` event; with mac80211_hwsim in
//!   the guest kernel, the Wi-Fi fixture (`fantastic-ci`) is scanned, joined, and its
//!   password is in no state
//! * `notifications` — the agent owns org.freedesktop.Notifications (the busctl owner is its
//!   pid); a `Notify` call over the user bus shows as a `state` event
//! * `displays` — the state is either the outputs `wlr-randr` lists, or `available: false`
//!   with a `why`
//!
//! When the QEMU binary or the image is missing, it prints `SKIP e2e_system: <why>` and
//! exits 0 (a dev laptop without QEMU). The QEMU parts are [`super::qemu`]'s, shared with
//! [`super::boot`], whose run-file and home-state readers are reused.

use super::boot::{check_state, find_row, parse_run_file, RunFile, RUN_FILE};
use super::kclient::{ws_connect, CallError};
use super::qemu::{Guest, Vm, HOME_FORWARD, SYSTEM_FORWARD};
use super::{at, log, retrying, set_log_file, step, until, Args, Fail, Res, Watch};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

/// The kiosk's user.
pub const KIOSK_USER: &str = "fantastic";
/// The kiosk user's home.
pub const KIOSK_HOME: &str = "/home/fantastic";
/// The system canvas's folder.
pub const SYSTEM_DIR: &str = "/home/fantastic/system";
/// The system canvas's lock: the pid of the kernel that holds its folder.
pub const SYSTEM_LOCK: &str = "/home/fantastic/system/.fantastic/lock.yaml";
/// The system canvas's web host record: the port it serves on.
pub const SYSTEM_WEB: &str = "/home/fantastic/system/.fantastic/agents/web/agent.yaml";
/// The user unit the system canvas runs in.
pub const UNIT: &str = "fantastic-system.service";
/// The six system agents.
pub const AGENTS: [&str; 6] = [
    "power",
    "network",
    "audio",
    "displays",
    "notifications",
    "lock",
];
/// The steps, in order.
pub const STEPS: [&str; 5] = ["system", "audio", "network", "notifications", "displays"];
/// The Wi-Fi fixture's network.
pub const SSID: &str = "fantastic-ci";
/// Its password.
pub const PSK: &str = "fantastic-ci-psk";
/// The QEMU user network.
pub const SUBNET: &str = "10.0.2.0/24";

/// What the steps share: the system canvas's port and pid (its web record's and its lock's), set by `system`.
#[derive(Debug, Clone, Copy)]
pub struct Sys {
    /// The system canvas's kernel port in the guest.
    pub port: u16,
    /// Its pid.
    pub pid: i64,
}

// ── pure helpers (unit-tested) ───────────────────────────────────────────────

/// The last path element of `/proc/<pid>/cgroup` (cgroup v2: `0::/<path>`): the unit or scope.
///
/// # Errors
/// No cgroup v2 line.
pub fn parse_cgroup(text: &str) -> Result<String, String> {
    for line in text.lines() {
        let parts: Vec<&str> = line.splitn(3, ':').collect();
        if parts.len() == 3 && parts[0] == "0" && !parts[2].trim().is_empty() {
            return Ok(parts[2]
                .trim()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string());
        }
    }
    Err(format!("no cgroup v2 line in {text:?}"))
}

/// The system canvas's `(pid, port)` from its state folder's files: the pid its lock
/// (`lock.yaml`) names and the port its web host's record holds. `None` while the record holds
/// no port yet.
///
/// # Errors
/// A lock with no pid, or a port that is not one.
pub fn system_run(lock: &str, web: &str) -> Result<Option<(i64, u16)>, String> {
    let lock: Value =
        serde_yaml::from_str(lock).map_err(|e| format!("the lock {SYSTEM_LOCK}: {e}"))?;
    let pid = lock
        .get("pid")
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("the lock {SYSTEM_LOCK} names no pid: {lock}"))?;
    let web: Value =
        serde_yaml::from_str(web).map_err(|e| format!("the web record {SYSTEM_WEB}: {e}"))?;
    match web.get("port") {
        None | Some(Value::Null) => Ok(None),
        Some(p) => p
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0)
            .map(|port| Some((pid, port)))
            .ok_or_else(|| format!("the web record {SYSTEM_WEB}'s port is not one: {p}")),
    }
}

/// The process runs in the user's `fantastic-system.service` under `app.slice`: never in a
/// login `session-<n>.scope`.
#[must_use]
pub fn cgroup_is_unit(text: &str) -> bool {
    let Ok(unit) = parse_cgroup(text) else {
        return false;
    };
    let path = text
        .lines()
        .find(|l| l.starts_with("0::"))
        .map_or("", |l| l.splitn(3, ':').nth(2).unwrap_or("").trim());
    let re = regex::Regex::new(&format!(
        r"^/user\.slice/user-\d+\.slice/user@\d+\.service/app\.slice/{}$",
        regex::escape(UNIT)
    ))
    .expect("a regex");
    unit == UNIT && re.is_match(path)
}

/// `nmcli -t -f DEVICE,STATE device`: {device: state}.
#[must_use]
pub fn parse_nmcli_states(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once(':'))
        .map(|(d, s)| (d.trim().to_string(), s.trim().to_string()))
        .collect()
}

/// `wpctl get-volume`: `Volume: 0.30` or `Volume: 0.30 [MUTED]`.
///
/// # Errors
/// Any other text.
pub fn parse_wpctl(text: &str) -> Result<(f64, bool), String> {
    let re = regex::Regex::new(r"^\s*Volume:\s*([0-9]+(?:\.[0-9]+)?)(\s+\[MUTED\])?\s*$")
        .expect("a regex");
    let m = re
        .captures(text)
        .ok_or_else(|| format!("not a wpctl volume line: {text:?}"))?;
    Ok((
        m[1].parse()
            .map_err(|_| format!("not a wpctl volume line: {text:?}"))?,
        m.get(2).is_some(),
    ))
}

/// `audio.state.sinks` has a sink, and exactly one is the default.
#[must_use]
pub fn one_default_sink(state: &Value) -> bool {
    match state["sinks"].as_array() {
        Some(s) if !s.is_empty() => {
            s.iter()
                .filter(|x| x.is_object() && truthy(&x["default"]))
                .count()
                == 1
        }
        _ => false,
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// An audio state that is `available` with exactly one default sink: a pw-dump read that
/// timed out on a slow guest leaves the last sinks beside `available: false`, which is not yet.
#[must_use]
pub fn audio_ready(state: &Value) -> bool {
    state.is_object() && state.get("available") != Some(&json!(false)) && one_default_sink(state)
}

/// The default sink's volume in an audio state, or `None`.
#[must_use]
pub fn default_volume(state: &Value) -> Option<f64> {
    state["sinks"]
        .as_array()?
        .iter()
        .find(|s| s.is_object() && truthy(&s["default"]))
        .and_then(|s| s["volume"].as_f64())
}

fn ip_bits(ip: &std::net::IpAddr) -> (u128, u32) {
    match ip {
        std::net::IpAddr::V4(a) => (u128::from(u32::from(*a)), 32),
        std::net::IpAddr::V6(a) => (u128::from(*a), 128),
    }
}

/// Some `a.b.c.d/n` of `cidrs` lies in `subnet`.
#[must_use]
pub fn ip4_in(cidrs: &Value, subnet: &str) -> bool {
    let parse = |s: &str| -> Option<(std::net::IpAddr, u32)> {
        let (a, n) = s.split_once('/').map_or((s, None), |(a, n)| (a, Some(n)));
        let ip: std::net::IpAddr = a.parse().ok()?;
        let bits = ip_bits(&ip).1;
        let n = match n {
            Some(n) => n.parse::<u32>().ok().filter(|n| *n <= bits)?,
            None => bits,
        };
        Some((ip, n))
    };
    let Some((net, plen)) = parse(subnet) else {
        return false;
    };
    let (nb, width) = ip_bits(&net);
    let keep = |v: u128| if plen == 0 { 0 } else { v >> (width - plen) };
    cidrs.as_array().is_some_and(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .filter_map(parse)
            .any(|(ip, _)| {
                let (b, w) = ip_bits(&ip);
                w == width && keep(b) == keep(nb)
            })
    })
}

/// `busctl call … Notify` prints `u <id>`; anything else is not a notification id.
///
/// # Errors
/// Any other text.
pub fn parse_notify_reply(text: &str) -> Result<u64, String> {
    let re = regex::Regex::new(r"^\s*u\s+(\d+)\s*$").expect("a regex");
    re.captures(text)
        .and_then(|m| m[1].parse().ok())
        .ok_or_else(|| format!("not a Notify reply (`u <id>`): {text:?}"))
}

/// The `access_points` entry for `ssid`.
#[must_use]
pub fn wifi_row(state: &Value, ssid: &str) -> Option<Value> {
    state["access_points"]
        .as_array()?
        .iter()
        .find(|ap| ap.is_object() && ap["ssid"] == ssid)
        .cloned()
}

/// Outputs listed, or `available: false` with a reason (never a bare unavailable).
#[must_use]
pub fn displays_ok(state: &Value) -> bool {
    if !state.is_object() {
        return false;
    }
    if truthy(&state["available"]) {
        return truthy(&state["outputs"]);
    }
    let why = &state["why"];
    truthy(why) && why.as_str().is_none_or(|w| !w.trim().is_empty())
}

/// The steps to run, in the issue's order, `system` first. Unknown names are refused.
///
/// # Errors
/// An unknown step name.
pub fn choose_steps(only: Option<&str>) -> Result<Vec<&'static str>, String> {
    let Some(only) = only.filter(|o| !o.is_empty()) else {
        return Ok(STEPS.to_vec());
    };
    let want: Vec<&str> = only
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let bad: Vec<&str> = want
        .iter()
        .copied()
        .filter(|s| !STEPS.contains(s))
        .collect();
    if !bad.is_empty() {
        return Err(format!(
            "unknown step {}: choose from {}",
            bad.join(", "),
            STEPS.join(", ")
        ));
    }
    Ok(STEPS
        .iter()
        .copied()
        .filter(|s| *s == "system" || want.contains(s))
        .collect())
}

/// Why the QEMU run cannot happen here, or `None`. `which` finds a binary on PATH.
#[must_use]
pub fn skip_reason(
    arch: &str,
    image: &Path,
    which: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<String> {
    let binary = if arch == "x86-64" {
        "qemu-system-x86_64"
    } else {
        "qemu-system-aarch64"
    };
    if which(binary).is_none() {
        return Some(format!("{binary} is not on PATH"));
    }
    if !image.is_file() {
        return Some(format!("no image at {}", image.display()));
    }
    None
}

fn which_on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(name))
            .find(|c| c.is_file())
    })
}

// ── the guest and the system canvas ──────────────────────────────────────────

async fn uid_of<G: Guest>(vm: &G) -> Res<String> {
    Ok(vm
        .sh(&format!("id -u {KIOSK_USER}"), 60.0)
        .await?
        .trim()
        .to_string())
}

/// `script` in the guest as the kiosk user, with its runtime dir (the user manager and the user bus).
pub async fn as_user<G: Guest>(vm: &G, script: &str, timeout: f64) -> Res<String> {
    let uid = uid_of(vm).await?;
    vm.sh(
        &format!(
            "runuser -u {KIOSK_USER} -- env XDG_RUNTIME_DIR=/run/user/{uid} sh -c {}",
            serde_json::to_string(script)?
        ),
        timeout,
    )
    .await
}

async fn run_as_user<G: Guest>(vm: &G, script: &str, timeout: f64) -> Res<(i64, String, String)> {
    vm.ga_run(&["/bin/sh", "-c", &format!("runuser -u {KIOSK_USER} -- env XDG_RUNTIME_DIR=/run/user/$(id -u {KIOSK_USER}) sh -c {}", serde_json::to_string(script)?)], timeout).await
}

/// A call to a system agent, through the system canvas's `user`.
async fn sys_call<G: Guest>(
    vm: &G,
    sys: &Sys,
    target: &str,
    payload: Value,
    timeout: f64,
) -> Res<Value> {
    let ty = payload["type"].as_str().unwrap_or("").to_string();
    vm.sys_call(sys.port, target, payload, timeout)
        .await
        .map_err(|e| fail!("{target} {ty}: {e}"))
}

fn refused(reply: &Value) -> Option<String> {
    reply.get("error").map(|e| {
        e.as_str()
            .map_or_else(|| e.to_string(), ToString::to_string)
    })
}

async fn state_of<G: Guest>(vm: &G, sys: &Sys, agent: &str) -> Res<Value> {
    let r = sys_call(vm, sys, agent, json!({"type": "state"}), 10.0).await?;
    if let Some(e) = refused(&r) {
        return Err(fail!("{agent} state: {e}"));
    }
    if !r.is_object() {
        return Err(fail!("{agent} state: {r}"));
    }
    Ok(r)
}

/// Watch `src` over the system canvas's /canvas_ws/ws, run `act` (a guest action), and return
/// the first `event` payload from `src` that `matches` accepts.
///
/// # Errors
/// The action failed, the socket failed, or no event matched within `timeout` s.
pub async fn watch_events<A, M>(
    sys_port: u16,
    src: &str,
    act: A,
    timeout: f64,
    matches: M,
) -> Res<Value>
where
    A: Future<Output = Res<()>>,
    M: Fn(&Value) -> bool,
{
    let mut ws = ws_connect(
        sys_port,
        super::kclient::PAGE_WS,
        SYSTEM_FORWARD,
        None,
        None,
    )
    .await
    .map_err(|e| fail!("watch {src}: {e}"))?;
    ws.send(Message::Text(
        json!({"type": "watch", "src": src}).to_string(),
    ))
    .await
    .map_err(|e| fail!("watch {src}: {e}"))?;
    // the watch is LIVE before the action (an event before it is lost): a marker emitted on
    // `src` comes back on this socket once it is, never a beat (as `ws::WsWatcher`)
    let marker = crate::ws::token("watch-ready");
    ws.send(Message::Text(
        json!({"type": "emit", "target": src, "payload": {"type": marker}}).to_string(),
    ))
    .await
    .map_err(|e| fail!("watch {src}: {e}"))?;
    let live = async {
        while let Some(m) = ws.next().await {
            let Ok(Message::Text(t)) = m else { continue };
            let Ok(f) = serde_json::from_str::<Value>(&t) else {
                continue;
            };
            if f["type"] == "event" && f["payload"]["type"] == marker.as_str() {
                return true;
            }
        }
        false
    };
    if !tokio::time::timeout(Duration::from_secs(30), live)
        .await
        .unwrap_or(false)
    {
        return Err(fail!("watch {src}: the watch did not come live in 30 s"));
    }
    let mut act = Box::pin(act);
    let mut act_res: Option<Res<()>> = None;
    let end = Instant::now() + Duration::from_secs_f64(timeout);
    let found: Res<Value> = loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break Err(fail!(
                "no `state` event from `{src}` that matches within {timeout} s"
            ));
        }
        tokio::select! {
            r = &mut act, if act_res.is_none() => { act_res = Some(r); }
            m = tokio::time::timeout(left, ws.next()) => {
                let Ok(next) = m else { continue };
                let msg = match next {
                    None => break Err(fail!("watch {src}: the socket closed")),
                    Some(Err(e)) => break Err(fail!("watch {src}: {e}")),
                    Some(Ok(m)) => m,
                };
                let Message::Text(t) = msg else { continue };
                let Ok(frame) = serde_json::from_str::<Value>(&t) else { continue };
                let payload = &frame["payload"];
                if frame["type"] == "event" && frame["src"] == src && payload.is_object() && matches(payload) {
                    break Ok(payload.clone());
                }
            }
        }
    };
    let act_out = match act_res {
        Some(r) => r,
        None => act.await,
    };
    act_out?;
    found
}

// ── the steps ────────────────────────────────────────────────────────────────

async fn read_system_run<G: Guest>(vm: &G) -> Res<Option<(i64, u16)>> {
    let (code, lock, _) = vm.ga_run(&["/bin/cat", SYSTEM_LOCK], 60.0).await?;
    if code != 0 {
        return Ok(None);
    }
    let (code, web, _) = vm.ga_run(&["/bin/cat", SYSTEM_WEB], 60.0).await?;
    if code != 0 {
        return Ok(None);
    }
    system_run(&lock, &web).map_err(Fail)
}

async fn check_system<G: Guest>(vm: &G, home_port: u16, timeout: f64, step_s: f64) -> Res<Sys> {
    let (pid, port) = until(
        Some(vm),
        &format!("the system canvas's lock {SYSTEM_LOCK} and its web record's port {SYSTEM_WEB}"),
        || read_system_run(vm),
        timeout,
        1.0,
    )
    .await?;
    log(&format!(
        "system: the lock names pid {pid}, the web record port {port}"
    ));
    let (code, comm, _) = vm
        .ga_run(&["/bin/cat", &format!("/proc/{pid}/comm")], 60.0)
        .await?;
    if code != 0 || comm.trim() != "fantastic" {
        return Err(fail!(
            "/proc/{pid}/comm reads {:?}, not fantastic",
            comm.trim()
        ));
    }
    let (_, cg, _) = vm
        .ga_run(&["/bin/cat", &format!("/proc/{pid}/cgroup")], 60.0)
        .await?;
    if !cgroup_is_unit(&cg) {
        return Err(fail!(
            "pid {pid} runs in {:?}, not user@<uid>.service/app.slice/{UNIT}",
            cg.trim()
        ));
    }
    let active = as_user(
        vm,
        &format!("systemctl --user show -p ActiveState --value {UNIT}"),
        60.0,
    )
    .await?
    .trim()
    .to_string();
    if active != "active" {
        return Err(fail!("{UNIT} is {active:?}, not active"));
    }
    log(&format!(
        "system: pid {pid} is fantastic in {UNIT} (active)"
    ));

    vm.forward(port, SYSTEM_FORWARD).await?;
    let sys = Sys { port, pid };

    let running = || async {
        let l = match vm.home_call(home_port, json!({"type": "list"})).await {
            Ok(v) => v,
            Err(CallError::Transport(e)) => {
                retrying("home list", &e);
                return Ok(None);
            }
            Err(CallError::Fail(e)) => return Err(Fail(e)),
        };
        Ok(find_row(&check_state(&l)?, SYSTEM_DIR)
            .filter(|row| row["status"] == "running" && row["pid"] == pid))
    };
    until(
        Some(vm),
        &format!("home lists {SYSTEM_DIR} running with pid {pid}"),
        running,
        step_s,
        1.0,
    )
    .await?;
    for agent in AGENTS {
        let r = until(
            Some(vm),
            &format!("{agent} reflect"),
            || reflect(vm, &sys, agent),
            step_s,
            1.0,
        )
        .await?;
        if let Some(e) = refused(&r) {
            return Err(fail!("{agent} reflect refused: {e}"));
        }
    }
    log(&format!(
        "system: the home lists {SYSTEM_DIR} running as pid {pid}; {} answer reflect",
        AGENTS.join(", ")
    ));
    Ok(sys)
}

async fn reflect<G: Guest>(vm: &G, sys: &Sys, agent: &str) -> Res<Option<Value>> {
    match vm
        .sys_call(sys.port, agent, json!({"type": "reflect"}), 10.0)
        .await
    {
        Ok(v) => Ok(Some(v)),
        Err(CallError::Transport(e)) => {
            retrying(&format!("{agent} reflect"), &e);
            Ok(None)
        }
        Err(CallError::Fail(e)) => Err(Fail(e)),
    }
}

async fn wpctl_volume<G: Guest>(vm: &G) -> Res<(f64, bool)> {
    parse_wpctl(
        as_user(vm, "wpctl get-volume @DEFAULT_AUDIO_SINK@", 60.0)
            .await?
            .trim(),
    )
    .map_err(Fail)
}

/// The default sink's (volume, muted), or `None` while wpctl has no default sink yet.
pub async fn wpctl_volume_or_none<G: Guest>(vm: &G) -> Option<(f64, bool)> {
    wpctl_volume(vm).await.ok()
}

/// What wpctl and the agent say now, for a failure message; never fails.
pub async fn audio_diag<G: Guest>(vm: &G, sys: &Sys) -> String {
    let wp = match as_user(vm, "wpctl get-volume @DEFAULT_AUDIO_SINK@", 60.0).await {
        Ok(o) => format!("{:?}", o.trim()),
        Err(e) => format!("{:?}", format!("wpctl failed: {e}")),
    };
    let agent = match state_of(vm, sys, "audio").await {
        Ok(s) => default_volume(&s).map_or_else(|| "None".to_string(), |v| format!("{v}")),
        Err(e) => format!("state failed: {e}"),
    };
    format!("wpctl says {wp}, audio.state default volume {agent}")
}

/// `send()`, then `check()` until it is truthy, sending again every `every` s.
///
/// WirePlumber restores its default route and volume as the sound card comes up, which can
/// overwrite a write made just before; the verbs are idempotent.
///
/// # Errors
/// A failing send or check, or the timeout.
pub async fn resend_until<T, S, SF, C, CF>(
    vm: Option<&dyn Watch>,
    what: &str,
    mut send: S,
    mut check: C,
    step_s: f64,
    every: f64,
    poll: f64,
) -> Res<T>
where
    S: FnMut() -> SF,
    SF: Future<Output = Res<()>>,
    C: FnMut() -> CF,
    CF: Future<Output = Res<Option<T>>>,
{
    let mut sent: Option<Instant> = None;
    let poll_fn = || {
        let due = sent.is_none_or(|t| t.elapsed().as_secs_f64() >= every);
        if due {
            sent = Some(Instant::now());
        }
        let s = due.then(&mut send);
        let c = check();
        async move {
            if let Some(s) = s {
                s.await?;
            }
            c.await
        }
    };
    until(vm, what, poll_fn, step_s, poll).await
}

/// `verb` with `args` to the audio agent, resent until `want` holds of what wpctl shows.
async fn settle<G: Guest>(
    vm: &G,
    sys: &Sys,
    step_s: f64,
    verb: &str,
    args: &Value,
    want: &(dyn Fn(Option<(f64, bool)>) -> bool + Sync),
    what: &str,
) -> Res<Option<(f64, bool)>> {
    let send = || {
        let mut payload = json!({"type": verb});
        if let (Some(o), Some(a)) = (payload.as_object_mut(), args.as_object()) {
            o.extend(a.clone());
        }
        async move {
            if let Some(e) = refused(&sys_call(vm, sys, "audio", payload, 10.0).await?) {
                return Err(fail!("audio {verb} refused: {e}"));
            }
            Ok(())
        }
    };
    let check = || async {
        let v = wpctl_volume_or_none(vm).await;
        Ok(want(v).then_some(v))
    };
    match resend_until(Some(vm), what, send, check, step_s, 5.0, 1.0).await {
        Ok(v) => Ok(v),
        Err(e) => {
            match as_user(vm, "wpctl status", 60.0).await {
                Ok(s) => log(&format!("audio: wpctl status:\n{s}")),
                Err(e2) => log(&format!("audio: wpctl status failed: {e2}")),
            }
            Err(fail!("{e} ({})", audio_diag(vm, sys).await))
        }
    }
}

async fn check_audio<G: Guest>(vm: &G, sys: &Sys, step_s: f64) -> Res<()> {
    let last: std::sync::Mutex<Value> = std::sync::Mutex::new(Value::Null);
    let ready = || async {
        let s = state_of(vm, sys, "audio").await?;
        *last.lock().expect("last") = s.clone();
        Ok(audio_ready(&s).then_some(s))
    };
    if let Err(e) = until(
        Some(vm),
        "audio.state is available with one default sink",
        ready,
        step_s,
        1.0,
    )
    .await
    {
        let shown: String = last
            .lock()
            .expect("last")
            .to_string()
            .chars()
            .take(400)
            .collect();
        return Err(fail!(
            "audio.state has no single default sink: {shown} ({e})"
        ));
    }
    until(
        Some(vm),
        "wpctl answers for the default sink",
        || async { Ok(wpctl_volume_or_none(vm).await) },
        step_s,
        1.0,
    )
    .await?;

    for (verb, args, want) in [
        ("set_volume", json!({"volume": 0.3}), (0.3, false)),
        ("set_mute", json!({"muted": true}), (0.3, true)),
    ] {
        let got = settle(
            vm,
            sys,
            step_s,
            verb,
            &args,
            &move |v| v == Some(want),
            &format!("wpctl shows {want:?}"),
        )
        .await?;
        log(&format!("audio: {verb} -> wpctl {got:?}"));
    }
    settle(
        vm,
        sys,
        step_s,
        "set_mute",
        &json!({"muted": false}),
        &|v| v.is_some_and(|v| !v.1),
        "wpctl unmuted",
    )
    .await?;
    let ev = watch_events(
        sys.port,
        "audio",
        async {
            as_user(vm, "wpctl set-volume @DEFAULT_AUDIO_SINK@ 0.5", 60.0)
                .await
                .map(|_| ())
        },
        15.0,
        |p| p["type"] == "state" && default_volume(&p["state"]) == Some(0.5),
    )
    .await?;
    log(&format!(
        "audio: a wpctl change arrived as a state event (volume {})",
        default_volume(&ev["state"]).map_or_else(|| "None".into(), |v| v.to_string())
    ));
    Ok(())
}

async fn nmcli_states<G: Guest>(vm: &G) -> Res<std::collections::HashMap<String, String>> {
    Ok(parse_nmcli_states(
        &as_user(vm, "nmcli -t -f DEVICE,STATE device", 60.0).await?,
    ))
}

fn device(state: &Value, kind: &str) -> Option<Value> {
    state["devices"]
        .as_array()?
        .iter()
        .find(|d| d["kind"] == kind)
        .cloned()
}

async fn expect_ok<G: Guest>(vm: &G, sys: &Sys, agent: &str, payload: Value) -> Res<Value> {
    let ty = payload["type"].as_str().unwrap_or("").to_string();
    let r = sys_call(vm, sys, agent, payload, 30.0).await?;
    if let Some(e) = refused(&r) {
        return Err(fail!("{agent} {ty} refused: {e}"));
    }
    Ok(r)
}

async fn check_network<G: Guest>(vm: &G, sys: &Sys, step_s: f64) -> Res<()> {
    let wired = || async {
        let st = state_of(vm, sys, "network").await?;
        let d = device(&st, "ethernet");
        let ok = d
            .as_ref()
            .is_some_and(|d| d["state"] == "activated" && ip4_in(&d["ip4"], SUBNET))
            && (st["state"] == "connected_site" || st["state"] == "connected_global");
        Ok(ok.then(|| (st, d.unwrap_or(Value::Null))))
    };
    let (st, eth) = until(
        Some(vm),
        &format!("network.state: an activated ethernet in {SUBNET}, connected"),
        wired,
        step_s,
        1.0,
    )
    .await?;
    let iface = eth["iface"].as_str().unwrap_or("").to_string();
    log(&format!(
        "network: {iface} activated {}, {}",
        eth["ip4"], st["state"]
    ));
    let known_list = st["known"].as_array().cloned().unwrap_or_default();
    let known = known_list
        .iter()
        .find(|k| k["kind"] == "ethernet" || k["kind"] == "802-3-ethernet")
        .or_else(|| known_list.first())
        .cloned();
    let Some(known) = known else {
        let shown: String = st.to_string().chars().take(400).collect();
        return Err(fail!(
            "network.state has no saved connection to activate again: {shown}"
        ));
    };

    let ev = watch_events(
        sys.port,
        "network",
        async {
            expect_ok(
                vm,
                sys,
                "network",
                json!({"type": "deactivate", "iface": iface}),
            )
            .await
            .map(|_| ())
        },
        10.0,
        |p| p["type"] == "state",
    )
    .await?;
    log(&format!(
        "network: deactivate made a state event ({})",
        ev["state"]["state"]
    ));
    let iface_ref = &iface;
    until(
        Some(vm),
        &format!("nmcli says {iface} disconnected"),
        || async {
            Ok((nmcli_states(vm)
                .await?
                .get(iface_ref.as_str())
                .map(String::as_str)
                == Some("disconnected"))
            .then_some(()))
        },
        10.0,
        1.0,
    )
    .await?;
    expect_ok(
        vm,
        sys,
        "network",
        json!({"type": "activate", "uuid": known["uuid"]}),
    )
    .await?;
    until(
        Some(vm),
        &format!("{iface} activated again"),
        || async {
            Ok((nmcli_states(vm)
                .await?
                .get(iface_ref.as_str())
                .map(String::as_str)
                == Some("connected"))
            .then_some(()))
        },
        30.0,
        1.0,
    )
    .await?;
    until(
        Some(vm),
        "network.state: activated again",
        || async {
            Ok(device(&state_of(vm, sys, "network").await?, "ethernet")
                .filter(|d| d["state"] == "activated"))
        },
        30.0,
        1.0,
    )
    .await?;
    log(&format!(
        "network: activate {} brought {iface} back",
        known["uuid"]
    ));
    check_wifi(vm, sys, step_s).await
}

async fn check_wifi<G: Guest>(vm: &G, sys: &Sys, step_s: f64) -> Res<()> {
    let (code, _, _) = vm
        .ga_run(&["/sbin/modinfo", "mac80211_hwsim"], 60.0)
        .await?;
    if code != 0 {
        log("SKIP network/wifi: no mac80211_hwsim in the guest kernel");
        return Ok(());
    }
    expect_ok(vm, sys, "network", json!({"type": "scan"})).await?;
    let ap = until(
        Some(vm),
        &format!("access point {SSID} (wpa-psk)"),
        || async {
            Ok(wifi_row(&state_of(vm, sys, "network").await?, SSID)
                .filter(|a| a["security"] == "wpa-psk"))
        },
        step_s,
        1.0,
    )
    .await?;
    log(&format!(
        "network: wifi scan found {SSID} ({}, {}%)",
        ap["security"], ap["strength"]
    ));
    expect_ok(
        vm,
        sys,
        "network",
        json!({"type": "connect", "ssid": SSID, "password": PSK}),
    )
    .await?;
    let seen: std::sync::Mutex<Vec<String>> = std::sync::Mutex::default();
    let joined = || async {
        let st = state_of(vm, sys, "network").await?;
        seen.lock().expect("seen").push(st.to_string());
        Ok(device(&st, "wifi").filter(|d| d["state"] == "activated"))
    };
    let d = until(Some(vm), "wlan0 activated", joined, 30.0, 1.0).await?;
    if d["iface"] != "wlan0" {
        return Err(fail!("the Wi-Fi device is {}, not wlan0", d["iface"]));
    }
    let seen = seen.lock().expect("seen");
    if seen.iter().any(|s| s.contains(PSK)) {
        return Err(fail!("the Wi-Fi password appears in a network state"));
    }
    log(&format!(
        "network: wifi joined {SSID} on wlan0; the password is in none of {} states",
        seen.len()
    ));
    Ok(())
}

async fn check_notifications<G: Guest>(vm: &G, sys: &Sys, step_s: f64) -> Res<()> {
    let st = until(
        Some(vm),
        "notifications.state.server owned",
        || async {
            Ok(Some(state_of(vm, sys, "notifications").await?).filter(|s| s["server"] == "owned"))
        },
        step_s,
        1.0,
    )
    .await?;
    let pid = sys.pid;
    let status = as_user(
        vm,
        "busctl --user status org.freedesktop.Notifications",
        60.0,
    )
    .await?;
    let owner = status
        .lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| *k == "PID")
        .map(|(_, v)| v.to_string());
    if owner.as_deref() != Some(&pid.to_string()) {
        return Err(fail!(
            "org.freedesktop.Notifications is owned by pid {}, not the canvas pid {pid}",
            owner.unwrap_or_else(|| "None".into())
        ));
    }
    log(&format!(
        "notifications: the name is owned by pid {pid} ({})",
        st["server"]
    ));
    let id: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);
    let notify = async {
        let out = as_user(
            vm,
            "busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications Notify susssasa{sv}i e2e 0 '' e2e-summary e2e-body 0 0 5000",
            60.0,
        )
        .await?;
        *id.lock().expect("id") = Some(parse_notify_reply(&out).map_err(Fail)?);
        Ok(())
    };
    let ev = watch_events(sys.port, "notifications", notify, 3.0, |p| {
        p["type"] == "state"
            && p["state"]["items"]
                .as_array()
                .is_some_and(|i| i.iter().any(|n| n["summary"] == "e2e-summary"))
    })
    .await?;
    log(&format!(
        "notifications: Notify returned id {} and the state event shows it ({} items)",
        id.lock().expect("id").unwrap_or(0),
        ev["state"]["items"].as_array().map_or(0, Vec::len)
    ));
    Ok(())
}

async fn check_displays<G: Guest>(vm: &G, sys: &Sys, step_s: f64) -> Res<()> {
    let st = until(
        Some(vm),
        "displays.state",
        || async { Ok(Some(state_of(vm, sys, "displays").await?)) },
        step_s,
        1.0,
    )
    .await?;
    if !displays_ok(&st) {
        let shown: String = st.to_string().chars().take(400).collect();
        return Err(fail!(
            "displays.state is neither outputs nor `available: false` with a why: {shown}"
        ));
    }
    if truthy(&st["available"]) {
        let (code, out, err) = run_as_user(vm, "WAYLAND_DISPLAY=wayland-0 wlr-randr", 60.0).await?;
        let listed: Vec<&str> = out
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with(' '))
            .collect();
        if code != 0 || listed.is_empty() {
            return Err(fail!(
                "wlr-randr lists no output (exit {code}): {} {}",
                out.trim(),
                err.trim()
            ));
        }
        let names: Vec<String> = st["outputs"]
            .as_array()
            .map(|o| {
                o.iter()
                    .map(|x| x["name"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default();
        let firsts: Vec<&str> = listed
            .iter()
            .filter_map(|l| l.split_whitespace().next())
            .collect();
        if !names.iter().any(|n| firsts.contains(&n.as_str())) {
            return Err(fail!(
                "displays.state outputs {names:?} are none of wlr-randr's {listed:?}"
            ));
        }
        log(&format!(
            "displays: {} output(s) {names:?}, wlr-randr agrees",
            names.len()
        ));
    } else {
        log(&format!(
            "displays: unavailable, with a why: {}",
            st["why"].as_str().unwrap_or("")
        ));
    }
    Ok(())
}

// ── the run ──────────────────────────────────────────────────────────────────

/// On failure only: what the guest says, kept beside the logs.
async fn diagnostics(vm: &Vm) {
    let uid = format!("$(id -u {KIOSK_USER})");
    let user = format!("runuser -u {KIOSK_USER} -- env XDG_RUNTIME_DIR=/run/user/{uid}");
    let scripts: [(&str, String); 4] = [
        ("journal.txt", "journalctl -b --no-pager".into()),
        (
            "system-status.txt",
            format!("{user} systemctl --user status fantastic-system --no-pager"),
        ),
        (
            "system-journal.txt",
            format!("{user} journalctl --user -u fantastic-system --no-pager"),
        ),
        (
            "system-logs.txt",
            format!("tail -n +1 {SYSTEM_DIR}/.fantastic/logs/*"),
        ),
    ];
    for (name, script) in scripts {
        match vm.ga_run(&["/bin/sh", "-c", &script], 60.0).await {
            Ok((_, out, err)) => {
                if let Err(e) = std::fs::write(vm.out.join(name), format!("{out}{err}")) {
                    log(&format!("diagnostics: {name}: {e}"));
                }
            }
            Err(e) => log(&format!("diagnostics: {name}: {e}")),
        }
    }
}

async fn read_home_run<G: Guest>(vm: &G) -> Res<Option<RunFile>> {
    let (code, out, _) = vm.ga_run(&["/bin/cat", RUN_FILE], 60.0).await?;
    if code == 0 {
        Ok(Some(parse_run_file(&out).map_err(Fail)?))
    } else {
        Ok(None)
    }
}

async fn run_check(vm: &Vm, steps: &[&str], timeout: f64, step_s: f64) -> Res<()> {
    at("boot");
    log("starting QEMU (with a sound card)");
    vm.start(true)?;
    vm.wait_agent(timeout).await?;
    log("the guest agent answers");
    let run = until(
        Some(vm),
        &format!("the kiosk's run file {RUN_FILE}"),
        || read_home_run(vm),
        timeout,
        1.0,
    )
    .await?;
    vm.forward(run.port, HOME_FORWARD).await?;
    log(&format!("the home: {run:?}"));
    let mut sys: Option<Sys> = None;
    for name in steps {
        at(name);
        log(&format!("step {name}"));
        if *name == "system" {
            sys = Some(check_system(vm, run.port, timeout, step_s).await?);
            continue;
        }
        let sys = sys
            .as_ref()
            .ok_or_else(|| fail!("the `system` step did not run"))?;
        match *name {
            "audio" => check_audio(vm, sys, step_s).await?,
            "network" => check_network(vm, sys, step_s).await?,
            "notifications" => check_notifications(vm, sys, step_s).await?,
            _ => check_displays(vm, sys, step_s).await?,
        }
    }
    Ok(())
}

/// `fantastic-e2e e2e-system …`: 0 on PASS or SKIP, 1 on a failed step, 2 on a bad command line.
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    main_with(argv, &which_on_path)
}

/// [`main`] with the PATH search given (a test's).
#[must_use]
pub fn main_with(argv: &[String], which: &dyn Fn(&str) -> Option<PathBuf>) -> i32 {
    let parsed = Args::parse(
        "e2e-system",
        argv,
        &["image", "arch", "out", "timeout", "step", "only"],
    )
    .and_then(|a| {
        Ok((
            PathBuf::from(a.need("image")?),
            a.choice("arch", &["x86-64", "arm64"])?,
            PathBuf::from(a.need("out")?),
            a.num("timeout", 600.0)?,
            a.num("step", 90.0)?,
            a.opt("only"),
        ))
    });
    let (image, arch, out, timeout, step_s, only) = match parsed {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let steps = match choose_steps(only.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("e2e_system: {e}");
            return 2;
        }
    };
    if let Some(why) = skip_reason(&arch, &image, which) {
        println!("SKIP e2e_system: {why}");
        return 0;
    }
    super::run(async move {
        if let Err(e) = std::fs::create_dir_all(&out) {
            eprintln!("e2e-system: {}: {e}", out.display());
            return 2;
        }
        set_log_file(out.join("e2e_system.log"));
        let abs = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let vm = Vm::new(&abs(&image), &arch, &abs(&out));
        let r = run_check(&vm, &steps, timeout, step_s).await;
        if let Err(e) = &r {
            log(&format!("FAIL at step {}: {e}", step()));
            diagnostics(&vm).await;
        }
        vm.quit().await;
        if r.is_ok() {
            log("PASS");
            0
        } else {
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const USER_CG: &str =
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/fantastic-system.service\n";

    #[test]
    fn the_system_canvas_is_read_off_its_lock_and_web_record() {
        assert_eq!(
            system_run(
                "pid: 4242\n",
                "id: web\nhandler_module: web.tools\nport: 8123\n"
            ),
            Ok(Some((4242, 8123)))
        );
        // a record the first boot has not written its port to yet
        assert_eq!(system_run("pid: 4242\n", "id: web\n"), Ok(None));
        assert!(
            system_run("{}\n", "port: 8123\n").is_err(),
            "a lock with no pid"
        );
        for port in ["0", "x", "70000"] {
            assert!(
                system_run("pid: 1\n", &format!("port: {port}\n")).is_err(),
                "{port}"
            );
        }
    }

    #[test]
    fn the_cgroup_accepts_only_the_user_unit() {
        assert!(cgroup_is_unit(USER_CG));
        assert_eq!(parse_cgroup(USER_CG).unwrap(), "fantastic-system.service");
        for bad in [
            "0::/user.slice/user-1000.slice/session-3.scope\n",
            "0::/system.slice/fantastic-system.service\n",
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/other.service\n",
            "garbage",
            "",
        ] {
            assert!(!cgroup_is_unit(bad), "{bad:?}");
        }
    }

    #[test]
    fn wpctl_volume_and_mute() {
        assert_eq!(parse_wpctl("Volume: 0.30\n").unwrap(), (0.3, false));
        assert_eq!(parse_wpctl("Volume: 0.30 [MUTED]\n").unwrap(), (0.3, true));
        assert!(parse_wpctl("nothing").is_err());
    }

    #[test]
    fn nmcli_states_parse() {
        let s = parse_nmcli_states("enp0s2:connected\nlo:unmanaged\n");
        assert_eq!(
            (s["enp0s2"].as_str(), s["lo"].as_str(), s.len()),
            ("connected", "unmanaged", 2)
        );
        assert!(parse_nmcli_states("").is_empty());
    }

    #[test]
    fn a_notify_reply_is_u_id() {
        assert_eq!(parse_notify_reply("u 7\n").unwrap(), 7);
        for bad in ["", "s 7", "u", "u x", "Call failed: no such name"] {
            assert!(parse_notify_reply(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn audio_ready_needs_available_and_one_default_sink() {
        let sink = json!({"default": true});
        assert!(audio_ready(&json!({"available": true, "sinks": [sink]})));
        assert!(audio_ready(&json!({"sinks": [sink]})));
        assert!(!audio_ready(
            &json!({"available": false, "why": "pw-dump took longer than 5 s", "sinks": [sink]})
        ));
        assert!(!audio_ready(&json!({"available": true, "sinks": []})));
        assert!(!audio_ready(&Value::Null));
    }

    #[test]
    fn one_default_sink_counts_exactly_one() {
        let sink = |d: bool| json!({"id": 1, "default": d});
        assert!(!one_default_sink(&json!({"sinks": []})));
        assert!(!one_default_sink(
            &json!({"sinks": [sink(true), sink(true)]})
        ));
        assert!(!one_default_sink(&json!({"sinks": [sink(false)]})));
        assert!(!one_default_sink(&json!({})));
        assert!(one_default_sink(
            &json!({"sinks": [sink(false), sink(true)]})
        ));
    }

    #[test]
    fn the_default_volume_reads_the_default_sink() {
        let st =
            json!({"sinks": [{"default": false, "volume": 1.0}, {"default": true, "volume": 0.5}]});
        assert_eq!(default_volume(&st), Some(0.5));
        assert_eq!(default_volume(&json!({"sinks": []})), None);
    }

    #[test]
    fn ip4_in_checks_the_subnet() {
        assert!(ip4_in(&json!(["10.0.2.15/24"]), "10.0.2.0/24"));
        assert!(!ip4_in(&json!(["192.168.1.5/24"]), "10.0.2.0/24"));
        assert!(!ip4_in(&json!([]), "10.0.2.0/24"));
        assert!(!ip4_in(&json!(["nonsense"]), "10.0.2.0/24"));
        assert!(!ip4_in(&Value::Null, "10.0.2.0/24"));
        assert!(
            ip4_in(&json!(["10.0.2.255/24"]), "10.0.2.0/24")
                && !ip4_in(&json!(["10.0.3.1/24"]), "10.0.2.0/24")
        );
    }

    #[test]
    fn a_wifi_row_finds_the_ssid_with_security() {
        let st = json!({"access_points": [{"ssid": "other", "security": "open"}, {"ssid": "fantastic-ci", "security": "wpa-psk"}]});
        assert_eq!(
            wifi_row(&st, "fantastic-ci").unwrap()["security"],
            "wpa-psk"
        );
        assert!(
            wifi_row(&st, "missing").is_none() && wifi_row(&json!({}), "fantastic-ci").is_none()
        );
    }

    #[test]
    fn displays_ok_accepts_outputs_or_a_why_and_refuses_a_bare_unavailable() {
        assert!(displays_ok(
            &json!({"available": true, "outputs": [{"name": "Virtual-1"}]})
        ));
        assert!(!displays_ok(&json!({"available": true, "outputs": []})));
        assert!(displays_ok(
            &json!({"available": false, "why": "no wlr-randr"})
        ));
        assert!(!displays_ok(&json!({"available": false})));
        assert!(!displays_ok(&json!({"available": false, "why": "  "})));
        assert!(!displays_ok(&Value::Null));
    }

    #[test]
    fn choose_steps_orders_validates_and_puts_system_first() {
        assert_eq!(
            choose_steps(None).unwrap(),
            ["system", "audio", "network", "notifications", "displays"]
        );
        assert_eq!(
            choose_steps(Some("displays,audio")).unwrap(),
            ["system", "audio", "displays"]
        );
        assert_eq!(choose_steps(Some("system")).unwrap(), ["system"]);
        assert!(choose_steps(Some("audio,bogus")).is_err());
    }

    // ── a stub guest: scripted shell, scripted agent state ───────────────────

    type ShFn = Box<dyn Fn(&str) -> Res<String> + Send + Sync>;
    type StateFn = Box<dyn Fn() -> Result<Value, CallError> + Send + Sync>;

    struct Stub {
        sh: ShFn,
        state: StateFn,
        forwarders: Mutex<std::collections::HashMap<u16, u64>>,
    }

    impl Stub {
        fn new(
            sh: impl Fn(&str) -> Res<String> + Send + Sync + 'static,
            state: impl Fn() -> Result<Value, CallError> + Send + Sync + 'static,
        ) -> Self {
            Self {
                sh: Box::new(sh),
                state: Box::new(state),
                forwarders: Mutex::default(),
            }
        }
    }

    impl Watch for Stub {
        fn alive(&self) -> Res<()> {
            Ok(())
        }
    }

    impl Guest for Stub {
        async fn ga_run(&self, argv: &[&str], _t: f64) -> Res<(i64, String, String)> {
            let last = argv.last().copied().unwrap_or("");
            if last.starts_with("id -u") {
                return Ok((0, "1000".into(), String::new()));
            }
            match (self.sh)(last) {
                Ok(o) => Ok((0, o, String::new())),
                Err(e) => Err(e),
            }
        }
        async fn ga_spawn(&self, _a: &[&str]) -> Res<u64> {
            Ok(1)
        }
        fn forwarders(&self) -> &Mutex<std::collections::HashMap<u16, u64>> {
            &self.forwarders
        }
        async fn send_keys(&self, _q: &[&str]) -> Res<()> {
            Ok(())
        }
        async fn screendump(&self, _n: &str) -> Res<(usize, usize, Vec<u8>)> {
            Ok((1, 1, vec![0; 3]))
        }
        async fn sys_call(
            &self,
            _port: u16,
            _target: &str,
            _payload: Value,
            _t: f64,
        ) -> Result<Value, CallError> {
            (self.state)()
        }
    }

    const SYS: Sys = Sys { port: 1, pid: 2 };

    #[tokio::test]
    async fn resend_until_sends_again_when_the_check_stays_false() {
        let (sends, polls) = (Mutex::new(0), Mutex::new(0));
        let got = resend_until(
            None,
            "x",
            || async {
                *sends.lock().unwrap() += 1;
                Ok(())
            },
            || async {
                *polls.lock().unwrap() += 1;
                Ok((*polls.lock().unwrap() > 6).then_some("ok"))
            },
            60.0,
            0.05,
            0.02,
        )
        .await
        .unwrap();
        assert_eq!(got, "ok");
        assert!(*sends.lock().unwrap() > 1);
    }

    #[tokio::test]
    async fn resend_until_sends_once_when_the_first_check_passes() {
        let sends = Mutex::new(0);
        let got = resend_until(
            None,
            "x",
            || async {
                *sends.lock().unwrap() += 1;
                Ok(())
            },
            || async { Ok(Some("yes")) },
            60.0,
            5.0,
            0.02,
        )
        .await
        .unwrap();
        assert_eq!((got, *sends.lock().unwrap()), ("yes", 1));
    }

    #[tokio::test]
    async fn resend_until_fails_naming_what_after_the_timeout() {
        let sends = Mutex::new(0);
        let e = resend_until::<(), _, _, _, _>(
            None,
            "the thing",
            || async {
                *sends.lock().unwrap() += 1;
                Ok(())
            },
            || async { Ok(None) },
            0.3,
            0.05,
            0.02,
        )
        .await
        .unwrap_err();
        assert!(
            e.0.contains("not within") && e.0.contains("the thing"),
            "{e}"
        );
        assert!(*sends.lock().unwrap() >= 2);
    }

    #[tokio::test]
    async fn the_audio_diagnostic_names_the_wpctl_line_and_survives_a_failing_wpctl() {
        let vm = Stub::new(
            |s| {
                if s.contains("wpctl get-volume") {
                    Ok("Volume: 0.40".into())
                } else {
                    Ok(String::new())
                }
            },
            || Ok(json!({"sinks": [{"default": true, "volume": 0.4}]})),
        );
        let out = audio_diag(&vm, &SYS).await;
        assert!(out.contains("Volume: 0.40") && out.contains("0.4"), "{out}");
        let vm = Stub::new(
            |_| Err(fail!("exit 2")),
            || Ok(json!({"sinks": [{"default": true, "volume": 0.4}]})),
        );
        assert!(audio_diag(&vm, &SYS).await.contains("exit 2"));
    }

    #[tokio::test]
    async fn wpctl_volume_or_none_is_none_when_wpctl_fails_and_parsed_otherwise() {
        let vm = Stub::new(
            |s| {
                if s.contains("wpctl") {
                    Ok("Volume: 0.30 [MUTED]\n".into())
                } else {
                    Ok(String::new())
                }
            },
            || Ok(json!({})),
        );
        assert_eq!(wpctl_volume_or_none(&vm).await, Some((0.3, true)));
        let vm = Stub::new(|_| Err(fail!("exit 1")), || Ok(json!({})));
        assert_eq!(wpctl_volume_or_none(&vm).await, None);
    }

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn main_skips_with_exit_zero_when_qemu_or_the_image_is_missing() {
        let d = std::env::temp_dir().join(format!("e2e-system-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let image = d.join("x.raw");
        std::fs::write(&image, b"").unwrap();
        let out = d.join("out");
        let (img, outs) = (
            image.to_str().unwrap().to_string(),
            out.to_str().unwrap().to_string(),
        );
        let rc = main_with(
            &argv(&["--image", &img, "--arch", "x86-64", "--out", &outs]),
            &|_| None,
        );
        assert_eq!(rc, 0);
        assert_eq!(
            skip_reason("x86-64", &image, &|_| None).unwrap(),
            "qemu-system-x86_64 is not on PATH"
        );
        let gone = d.join("none.raw");
        let rc = main_with(
            &argv(&[
                "--image",
                gone.to_str().unwrap(),
                "--arch",
                "x86-64",
                "--out",
                &outs,
            ]),
            &|_| Some(PathBuf::from("/usr/bin/q")),
        );
        assert_eq!(rc, 0);
        assert!(
            skip_reason("x86-64", &gone, &|_| Some(PathBuf::from("/usr/bin/q")))
                .unwrap()
                .starts_with("no image at")
        );
        assert_eq!(
            skip_reason("arm64", &image, &|b| (b == "qemu-system-aarch64")
                .then(|| PathBuf::from("/q"))),
            None
        );
        assert!(!out.exists(), "a skip leaves nothing behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn main_refuses_an_unknown_step() {
        assert_eq!(
            main_with(
                &argv(&["--image", "x", "--arch", "arm64", "--out", "y", "--only", "nope"]),
                &|_| None
            ),
            2
        );
    }
}
