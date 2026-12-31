//! Boot the fantastic OS image in QEMU and check the kiosk (Phase 9, #54).
//!
//!     fantastic-e2e boot-check --image dist/os/fantastic-os_<v>.raw --arch x86-64|arm64 \
//!         --out os-check [--timeout 600] [--step 90]
//!
//! `--timeout` bounds the boot, up to the app's run file; `--step` bounds each later
//! wait. What it proves, in order (the steps are numbered as in the issue):
//!
//! 3. the run file names a live `fantastic-app`, whose environment has SHELL (the home
//!    starts each canvas in the login shell's environment); logind has a `wayland` session
//!    on seat0/tty1, active; the app announced its home
//! 4. the home kernel's loopback port, forwarded out of the guest
//! 5. the kernel answers `home` `list` over /canvas_ws/ws (`fantastic.home` v1)
//! 7. the screen shows something (QMP screendump, not uniform)
//! 8. a canvas started from the kiosk runs on the bundled sidecar, and the screen changes
//!    when its page slides in
//! 9. SIGTERM to the app: the kiosk comes back by itself, the canvas keeps its pid and is
//!    adopted, and 5 and 7 pass again
//!
//! The QEMU parts ([`Vm`], the channels, the /canvas_ws/ws client) are [`super::qemu`]'s, shared
//! with [`super::system`].

use super::kclient::CallError;
use super::qemu::{Guest, Vm, HOME_FORWARD};
use super::{at, log, retrying, set_log_file, step, until, Args, Fail, Res};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The kiosk's user.
pub const KIOSK_USER: &str = "fantastic";
/// The kiosk user's home.
pub const KIOSK_HOME: &str = "/home/fantastic";
/// The app's run file, in the guest.
pub const RUN_FILE: &str = "/home/fantastic/.fantastic/app/home.yaml";
/// The canvas this check opens.
pub const CANVAS_DIR: &str = "/home/fantastic/boot-check";
/// The first screen of a canvas-less kiosk differs from a canvas page by at least this.
pub const MIN_CHANGED: f64 = 0.01;
/// How long the canvas page gets to slide in before its screenshot, in s.
pub const SLIDE_SECS: u64 = 5;

// ── pure helpers (unit-tested) ───────────────────────────────────────────────

/// Every RGB pixel equal to the first (a blank screen).
///
/// # Errors
/// Bytes that are not whole RGB pixels.
pub fn is_uniform(pixels: &[u8]) -> Result<bool, String> {
    if !pixels.len().is_multiple_of(3) || pixels.is_empty() {
        return Err(format!("{} bytes are not RGB pixels", pixels.len()));
    }
    Ok(pixels.chunks(3).all(|p| p == &pixels[..3]))
}

/// An image: width, height, RGB pixels.
pub type Image = (usize, usize, Vec<u8>);

/// The fraction of pixels that differ between two same-sized images.
///
/// # Errors
/// Images of different sizes.
pub fn changed_fraction(a: &Image, b: &Image) -> Result<f64, String> {
    if (a.0, a.1) != (b.0, b.1) {
        return Err(format!(
            "images differ in size: ({}, {}) vs ({}, {})",
            a.0, a.1, b.0, b.1
        ));
    }
    let changed =
        a.2.chunks(3)
            .zip(b.2.chunks(3))
            .filter(|(x, y)| x != y)
            .count();
    Ok(changed as f64 / (a.0 * a.1) as f64)
}

/// The app's run file: `{pid, port, url}`.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFile {
    /// The app's pid.
    pub pid: i64,
    /// The home kernel's port.
    pub port: u16,
    /// The home's url.
    pub url: String,
}

/// `{pid, port, url}` from the app's flat run file; all three keys required.
///
/// # Errors
/// A missing key, a non-number, or a url that is not the loopback port's.
pub fn parse_run_file(text: &str) -> Result<RunFile, String> {
    let mut out: HashMap<&str, String> = HashMap::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if !["pid", "port", "url"].contains(&k) {
            continue;
        }
        let mut v = v.trim_start_matches(' ').trim().to_string();
        let b = v.as_bytes();
        if b.len() >= 2 && b[0] == b[b.len() - 1] && (b[0] == b'\'' || b[0] == b'"') {
            v = v[1..v.len() - 1].to_string();
        }
        out.insert(k, v);
    }
    let missing: Vec<&str> = ["pid", "port", "url"]
        .into_iter()
        .filter(|k| out.get(k).is_none_or(String::is_empty))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the run file has no {}: {text:?}",
            missing.join(", ")
        ));
    }
    let (Ok(pid), Ok(port)) = (out["pid"].parse::<i64>(), out["port"].parse::<u16>()) else {
        return Err(format!("the run file's pid/port are not numbers: {text:?}"));
    };
    if !out["url"].starts_with(&format!("http://127.0.0.1:{port}/")) {
        return Err(format!(
            "the run file's url {:?} is not http://127.0.0.1:{port}/…",
            out["url"]
        ));
    }
    Ok(RunFile {
        pid,
        port,
        url: out["url"].clone(),
    })
}

/// `home` `list`'s answer: a `fantastic.home` v1 state, with no error.
///
/// # Errors
/// Anything else.
pub fn check_state(data: &Value) -> Res<Value> {
    if !data.is_object() {
        return Err(fail!("home list answered {data}, not a state"));
    }
    if let Some(e) = data.get("error") {
        return Err(fail!("home list answered an error: {e}"));
    }
    if (&data["type"], &data["protocol"], &data["version"])
        != (&json!("state"), &json!("fantastic.home"), &json!(1))
    {
        return Err(fail!(
            "home list answered type/protocol/version {}/{}/{}",
            data["type"],
            data["protocol"],
            data["version"]
        ));
    }
    Ok(data.clone())
}

/// The row of `path` in a home state.
#[must_use]
pub fn find_row(state: &Value, path: &str) -> Option<Value> {
    state["rows"]
        .as_array()?
        .iter()
        .find(|r| r["path"] == path)
        .cloned()
}

/// `systemctl show` / `loginctl show-session` output: `Key=value` lines.
#[must_use]
pub fn parse_props(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// The kiosk's logind session: wayland, user class, seat0, tty1, active.
///
/// # Errors
/// Any key that is not as wanted.
pub fn check_session(props: &HashMap<String, String>) -> Res<()> {
    let want = [
        ("Type", "wayland"),
        ("Class", "user"),
        ("Seat", "seat0"),
        ("TTY", "tty1"),
        ("Active", "yes"),
    ];
    let bad: Vec<String> = want
        .iter()
        .filter(|(k, v)| props.get(*k).map(String::as_str) != Some(*v))
        .map(|(k, _)| format!("{k:?}: {:?}", props.get(*k)))
        .collect();
    if bad.is_empty() {
        Ok(())
    } else {
        Err(fail!(
            "the logind session is {{{}}}, wanted {want:?}",
            bad.join(", ")
        ))
    }
}

/// The app's SHELL: the home cannot start a canvas without it.
///
/// # Errors
/// A SHELL that is not `/bin/bash`.
pub fn check_shell(environ: &HashMap<String, String>) -> Res<String> {
    match environ.get("SHELL").map(String::as_str) {
        Some("/bin/bash") => Ok("/bin/bash".into()),
        other => Err(fail!(
            "the app's SHELL is {}, not /bin/bash (the home cannot start a canvas without it)",
            other.map_or_else(|| "None".to_string(), |s| format!("{s:?}"))
        )),
    }
}

/// `/proc/<pid>/environ`: NUL-separated `NAME=value`.
#[must_use]
pub fn parse_environ(raw: &[u8]) -> HashMap<String, String> {
    raw.split(|b| *b == 0)
        .filter_map(|item| {
            let i = item.iter().position(|b| *b == b'=')?;
            Some((
                String::from_utf8_lossy(&item[..i]).into_owned(),
                String::from_utf8_lossy(&item[i + 1..]).into_owned(),
            ))
        })
        .collect()
}

// ── the steps ────────────────────────────────────────────────────────────────

/// The app's run file, or `None` while the guest has none.
async fn read_run_file<G: Guest>(vm: &G) -> Res<Option<RunFile>> {
    let (code, out, _) = vm.ga_run(&["/bin/cat", RUN_FILE], 60.0).await?;
    if code == 0 {
        Ok(Some(parse_run_file(&out).map_err(Fail)?))
    } else {
        Ok(None)
    }
}

/// The run file's url, through the forward: 200 and the Home document.
async fn wait_page<G: Guest>(vm: &G, run: &RunFile, step_s: f64) -> Res<()> {
    let path = run
        .url
        .splitn(4, '/')
        .nth(3)
        .map_or_else(|| "/".to_string(), |p| format!("/{p}"));
    until(
        Some(vm),
        &format!(
            "GET {} through the forward (200, data-page=\"home\")",
            run.url
        ),
        || async {
            Ok(vm
                .page_served(run.port, &path, "data-page=\"home\"")
                .await
                .then_some(()))
        },
        step_s,
        1.0,
    )
    .await
}

/// `home list`, retried over a transport error.
async fn listed<G: Guest>(vm: &G, port: u16) -> Res<Option<Value>> {
    match vm.home_call(port, json!({"type": "list"})).await {
        Ok(v) => Ok(Some(v)),
        Err(CallError::Transport(e)) => {
            retrying("home list", &e); // the forward or the kernel is not up yet
            Ok(None)
        }
        Err(CallError::Fail(e)) => Err(Fail(e)),
    }
}

/// Step 5: `home` `list` over /canvas_ws/ws answers a `fantastic.home` v1 state.
pub async fn check_kernel<G: Guest>(vm: &G, run: &RunFile, step_s: f64) -> Res<Value> {
    let got = until(
        Some(vm),
        "home list over /canvas_ws/ws",
        || listed(vm, run.port),
        step_s,
        1.0,
    )
    .await?;
    let state = check_state(&got)?;
    log(&format!(
        "step 5: home list answers fantastic.home v1 (seq {}, {} rows)",
        state["seq"],
        state["rows"].as_array().map_or(0, Vec::len)
    ));
    Ok(state)
}

/// Step 7: the screen is not uniform (and kept as <name>.ppm / .png).
pub async fn check_screen<G: Guest>(vm: &G, name: &str) -> Res<Image> {
    let img = vm.screendump(name).await?;
    if is_uniform(&img.2).map_err(Fail)? {
        return Err(fail!(
            "{name}: the screen is one uniform colour ({}x{})",
            img.0,
            img.1
        ));
    }
    log(&format!(
        "step 7: {name} is {}x{}, not uniform",
        img.0, img.1
    ));
    Ok(img)
}

async fn comm<G: Guest>(vm: &G, pid: i64) -> Res<String> {
    let (code, out, _) = vm
        .ga_run(&["/bin/cat", &format!("/proc/{pid}/comm")], 60.0)
        .await?;
    Ok(if code == 0 {
        out.trim().to_string()
    } else {
        format!("(no process {pid})")
    })
}

/// Step 3.2-3.4: the process, SHELL, the logind session, the app's own lines.
async fn check_session_and_app<G: Guest>(vm: &G, run: &RunFile, step_s: f64) -> Res<()> {
    let pid = run.pid;
    let c = comm(vm, pid).await?;
    if c != "fantastic-app" {
        return Err(fail!("/proc/{pid}/comm reads {c:?}, not fantastic-app"));
    }
    // The home starts each canvas in the login environment its $SHELL prints: a system
    // unit with User= gets SHELL from passwd (useradd --shell /bin/bash).
    let (code, raw, _) = vm
        .ga_run(&["/bin/cat", &format!("/proc/{pid}/environ")], 60.0)
        .await?;
    if code != 0 {
        return Err(fail!("/proc/{pid}/environ unreadable"));
    }
    let shell = check_shell(&parse_environ(raw.as_bytes()))?;
    log(&format!(
        "step 3: pid {pid} is fantastic-app with SHELL={shell}"
    ));

    let sid = vm
        .sh(
            &format!("loginctl show-user {KIOSK_USER} -p Display --value"),
            60.0,
        )
        .await?
        .trim()
        .to_string();
    if sid.is_empty() {
        return Err(fail!("logind: {KIOSK_USER} has no display session"));
    }
    let props = parse_props(
        &vm.sh(
            &format!("loginctl show-session {sid} -p Type -p Class -p Seat -p TTY -p Active"),
            60.0,
        )
        .await?,
    );
    check_session(&props)?;
    log(&format!("step 3: logind session {sid}: {props:?}"));

    let announced = || async {
        let journal = vm.sh("journalctl -b -o cat --no-pager", 60.0).await?;
        let has = |l: &str| journal.lines().any(|x| x == l);
        Ok((has(&format!("fantastic-app: the home: {}", run.url))
            && has("fantastic-app: the backdrop: none"))
        .then_some(()))
    };
    until(
        Some(vm),
        "the journal's `fantastic-app: the home:` and `the backdrop: none` lines",
        announced,
        step_s,
        1.0,
    )
    .await?;
    log("step 3: the app announced its home and its backdrop");
    Ok(())
}

fn transport_as_fail(what: &str, e: CallError) -> Fail {
    fail!("{what}: {e}")
}

/// Step 8: a canvas opened from the kiosk runs on the sidecar; the screen follows.
pub async fn check_canvas<G: Guest>(
    vm: &G,
    run: &RunFile,
    home_img: &Image,
    step_s: f64,
) -> Res<i64> {
    vm.sh(
        &format!("runuser -u {KIOSK_USER} -- mkdir -p {CANVAS_DIR}"),
        60.0,
    )
    .await?;
    let opened = vm
        .home_call(run.port, json!({"type": "open", "paths": [CANVAS_DIR]}))
        .await
        .map_err(|e| transport_as_fail(&format!("home open {CANVAS_DIR}"), e))?;
    if let Some(e) = opened.get("error") {
        return Err(fail!("home open refused {CANVAS_DIR}: {e}"));
    }
    let running = || async {
        let Some(l) = listed(vm, run.port).await? else {
            return Ok(None);
        };
        Ok(find_row(&check_state(&l)?, CANVAS_DIR)
            .filter(|row| row["status"] == "running" && row["pid"].is_i64()))
    };
    let row = until(
        Some(vm),
        &format!("{CANVAS_DIR} listed running with a pid"),
        running,
        step_s,
        1.0,
    )
    .await?;
    let pid = row["pid"].as_i64().unwrap_or(0);
    let c = comm(vm, pid).await?;
    if c != "fantastic" {
        return Err(fail!(
            "the canvas pid {pid}'s comm is {c:?}, not fantastic (the app's sidecar)"
        ));
    }
    log(&format!(
        "step 8: {CANVAS_DIR} runs as pid {pid} (fantastic, the sidecar)"
    ));
    // NO EVENT: the screen's slide-in is pixels; the screendump after it is the read
    tokio::time::sleep(Duration::from_secs(SLIDE_SECS)).await;
    let img = vm.screendump("screen-canvas").await?;
    let frac = changed_fraction(home_img, &img).map_err(Fail)?;
    if frac < MIN_CHANGED {
        return Err(fail!("screen-canvas differs from screen-home in {:.2}% of its pixels, wanted at least {:.0}%", frac * 100.0, MIN_CHANGED * 100.0));
    }
    log(&format!(
        "step 8: the screen changed with the canvas page: {:.1}% of the pixels",
        frac * 100.0
    ));
    Ok(pid)
}

async fn restarts<G: Guest>(vm: &G) -> Res<i64> {
    let props = parse_props(
        &vm.sh("systemctl show -p NRestarts fantastic-kiosk.service", 60.0)
            .await?,
    );
    props
        .get("NRestarts")
        .and_then(|n| n.trim().parse().ok())
        .ok_or_else(|| fail!("systemctl show answered no NRestarts: {props:?}"))
}

/// Step 9: SIGTERM to the app; the kiosk, the canvas and the page checks come back.
pub async fn check_restart<G: Guest>(
    vm: &G,
    run: &RunFile,
    canvas_pid: i64,
    step_s: f64,
) -> Res<()> {
    at("9, restart");
    let n0 = restarts(vm).await?;
    vm.sh(&format!("kill -TERM {}", run.pid), 60.0).await?;
    log(&format!(
        "step 9: SIGTERM to the app (pid {}); NRestarts was {n0}",
        run.pid
    ));

    let renewed = || async { Ok(read_run_file(vm).await?.filter(|r| r.pid != run.pid)) };
    let new = until(
        Some(vm),
        "a new run file (another pid) after SIGTERM",
        renewed,
        step_s,
        1.0,
    )
    .await?;
    let n1 = restarts(vm).await?;
    if n1 != n0 + 1 {
        return Err(fail!("NRestarts is {n1}, wanted {}", n0 + 1));
    }
    if vm
        .ga_run(
            &["/bin/sh", "-c", &format!("test ! -e /proc/{}", run.pid)],
            60.0,
        )
        .await?
        .0
        != 0
    {
        return Err(fail!("the old app (pid {}) is still there", run.pid));
    }
    let c = comm(vm, new.pid).await?;
    if c != "fantastic-app" {
        return Err(fail!(
            "the new pid {}'s comm is {c:?}, not fantastic-app",
            new.pid
        ));
    }
    log(&format!(
        "step 9: the kiosk came back: pid {}, NRestarts {n1}",
        new.pid
    ));

    at("9, after the restart: 4");
    vm.forward(new.port, HOME_FORWARD).await?;
    wait_page(vm, &new, step_s).await?;
    at("9, after the restart: 5");
    check_kernel(vm, &new, step_s).await?;
    at("9, after the restart: canvas adopted");
    // the canvas outlived the kiosk (KillUserProcesses=no), and the new app adopted it
    let l = vm
        .home_call(new.port, json!({"type": "list"}))
        .await
        .map_err(|e| transport_as_fail("home list after the restart", e))?;
    let state = check_state(&l)?;
    let row = find_row(&state, CANVAS_DIR);
    if !row
        .as_ref()
        .is_some_and(|r| r["status"] == "running" && r["pid"] == canvas_pid)
    {
        return Err(fail!(
            "after the restart {CANVAS_DIR} is {}, wanted running with pid {canvas_pid}",
            row.map_or_else(|| "None".to_string(), |r| r.to_string())
        ));
    }
    log(&format!(
        "step 9: the canvas still runs as pid {canvas_pid}, adopted by the new app"
    ));
    at("9, after the restart: 7");
    check_screen(vm, "screen-restart").await?;
    Ok(())
}

/// Step 10, on failure only: what the guest says, kept beside the screenshots.
async fn diagnostics(vm: &Vm) {
    let scripts: [(&str, String); 9] = [
        ("journal.txt", "journalctl -b --no-pager".into()),
        ("kiosk.txt", "systemctl status fantastic-kiosk --no-pager".into()),
        ("sessions.txt", "loginctl list-sessions --no-pager".into()),
        ("home.txt", format!("ls -laR {KIOSK_HOME}/.fantastic/app")),
        ("canvas-logs.txt", format!("tail -n +1 {KIOSK_HOME}/.fantastic/logs/* {CANVAS_DIR}/.fantastic/logs/*")),
        // what is still alive, and where it waits: step 9 found the run file gone
        // but cage up and no restart, with nothing in the journal to say why
        ("processes.txt", "ps -eo pid,ppid,stat,wchan:32,etime,args --forest".into()),
        ("cgroups.txt", "systemd-cgls --no-pager; loginctl session-status --no-pager".into()),
        // who still holds a connection to cage (its Wayland socket's peers)
        (
            "sockets.txt",
            "ss -xp; for p in $(pgrep -f 'cage|fantastic'); do [ \"$p\" = $$ ] && continue; echo \"== $p $(tr '\\0' ' ' < /proc/$p/cmdline)\"; ls -l /proc/$p/fd; done".into(),
        ),
        (
            "stacks.txt",
            "for p in $(pgrep -f 'fantastic-app|WebKit|cage'); do [ \"$p\" = $$ ] && continue; echo \"== $p $(tr '\\0' ' ' < /proc/$p/cmdline)\"; grep -E '^(State|Threads|SigCgt|SigBlk|SigPnd|ShdPnd):' /proc/$p/status; for t in /proc/$p/task/*; do echo \"-- $t $(cat $t/comm) $(cat $t/wchan)\"; done; done".into(),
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

async fn run_check(vm: &Vm, timeout: f64, step_s: f64) -> Res<()> {
    at("1");
    log("step 1: starting QEMU");
    vm.start(false)?;
    at("2");
    log("step 2: waiting for the guest agent");
    vm.wait_agent(timeout).await?;
    log("step 2: the guest agent answers");

    at("3");
    let run = until(
        Some(vm),
        &format!("the run file {RUN_FILE}"),
        || read_run_file(vm),
        timeout,
        1.0,
    )
    .await?;
    log(&format!("step 3: run file: {run:?}"));
    check_session_and_app(vm, &run, step_s).await?;

    at("4");
    vm.forward(run.port, HOME_FORWARD).await?;
    wait_page(vm, &run, step_s).await?;
    log("step 4: the Home document is served through the forward");
    at("5");
    check_kernel(vm, &run, step_s).await?;
    at("7");
    let home_img = check_screen(vm, "screen-home").await?;

    at("8");
    let canvas_pid = check_canvas(vm, &run, &home_img, step_s).await?;
    check_restart(vm, &run, canvas_pid, step_s).await
}

/// `fantastic-e2e boot-check …`: 0 on PASS, 1 on a failed step, 2 on a bad command line or image.
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    let parsed = Args::parse(
        "boot-check",
        argv,
        &["image", "arch", "out", "timeout", "step"],
    )
    .and_then(|a| {
        Ok((
            PathBuf::from(a.need("image")?),
            a.choice("arch", &["x86-64", "arm64"])?,
            PathBuf::from(a.need("out")?),
            a.num("timeout", 600.0)?,
            a.num("step", 90.0)?,
        ))
    });
    let (image, arch, out, timeout, step_s) = match parsed {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if !image.is_file() {
        eprintln!("boot_check: no image at {}", image.display());
        return 2;
    }
    super::run(async move {
        if let Err(e) = std::fs::create_dir_all(&out) {
            eprintln!("boot-check: {}: {e}", out.display());
            return 2;
        }
        set_log_file(out.join("boot_check.log"));
        let abs = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let vm = Vm::new(&abs(&image), &arch, &abs(&out));
        let r = run_check(&vm, timeout, step_s).await;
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
    use super::super::Watch;
    use super::*;
    use std::sync::Mutex;

    fn px(v: &[u8]) -> Vec<u8> {
        v.to_vec()
    }

    #[test]
    fn a_uniform_screen() {
        assert!(is_uniform(&[0x10, 0x20, 0x30].repeat(5)).unwrap());
        assert!(is_uniform(&[0, 0, 0]).unwrap());
        assert!(
            !is_uniform(&[[0x10, 0x20, 0x30].repeat(4), vec![0x10, 0x20, 0x31]].concat()).unwrap(),
            "one odd pixel"
        );
        assert!(
            is_uniform(&[]).is_err() && is_uniform(&[0, 0]).is_err(),
            "whole pixels"
        );
    }

    #[test]
    fn the_changed_fraction() {
        let a: Image = (2, 2, [0u8; 12].to_vec());
        assert_eq!(changed_fraction(&a, &a).unwrap(), 0.0);
        let one: Image = (2, 2, [vec![0u8; 11], vec![1]].concat());
        assert_eq!(changed_fraction(&a, &one).unwrap(), 0.25);
        assert_eq!(
            changed_fraction(&a, &(2, 2, [255u8; 12].to_vec())).unwrap(),
            1.0
        );
        // pixels, not bytes
        let (a, b): (Image, Image) = ((1, 2, px(&[0; 6])), (1, 2, px(&[1, 2, 3, 0, 0, 0])));
        assert_eq!(changed_fraction(&a, &b).unwrap(), 0.5);
        assert!(
            changed_fraction(&(1, 1, px(&[0; 3])), &(2, 1, px(&[0; 6]))).is_err(),
            "sizes must match"
        );
    }

    #[test]
    fn a_run_file() {
        assert_eq!(
            parse_run_file("pid: 4242\nport: 8123\nurl: http://127.0.0.1:8123/\n").unwrap(),
            RunFile {
                pid: 4242,
                port: 8123,
                url: "http://127.0.0.1:8123/".into()
            }
        );
    }

    #[test]
    fn a_bad_run_file_is_refused() {
        for text in [
            "port: 1\nurl: http://127.0.0.1:1/\n",
            "pid: 1\nurl: http://127.0.0.1:1/\n",
            "pid: 1\nport: 1\n",
            "",
            "pid: 1\nport: 1\nurl:\n",
            "pid: x\nport: 1\nurl: http://127.0.0.1:1/\n",
        ] {
            assert!(parse_run_file(text).is_err(), "{text:?}");
        }
        for url in [
            "http://localhost:1/",
            "http://127.0.0.1:2/",
            "https://127.0.0.1:1/",
            "http://127.0.0.1:1",
        ] {
            assert!(
                parse_run_file(&format!("pid: 1\nport: 1\nurl: {url}\n")).is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn a_home_state() {
        let state = json!({"type": "state", "protocol": "fantastic.home", "version": 1, "seq": 3, "rows": []});
        assert_eq!(check_state(&state).unwrap(), state);
        for bad in [
            Value::Null,
            json!("x"),
            json!({"error": "no"}),
            json!({"type": "state", "protocol": "fantastic.home", "version": 1, "error": "x"}),
            json!({"type": "state", "protocol": "fantastic.home", "version": 2}),
            json!({"type": "state", "protocol": "other", "version": 1}),
            json!({"type": "reply", "protocol": "fantastic.home", "version": 1}),
        ] {
            assert!(check_state(&bad).is_err(), "{bad}");
        }
        let state = json!({"rows": [{"path": "/a", "status": "stopped"}, {"path": "/b", "status": "running", "pid": 5}]});
        assert_eq!(find_row(&state, "/b").unwrap()["pid"], 5);
        assert!(find_row(&state, "/c").is_none() && find_row(&json!({}), "/a").is_none());
    }

    fn good() -> HashMap<String, String> {
        [
            ("Type", "wayland"),
            ("Class", "user"),
            ("Seat", "seat0"),
            ("TTY", "tty1"),
            ("Active", "yes"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    #[test]
    fn the_guest_props_session_and_environ() {
        let p = parse_props("Type=wayland\nTTY=tty1\nNRestarts=2\nnoise\nA=b=c\n");
        assert_eq!(
            (
                p["Type"].as_str(),
                p["TTY"].as_str(),
                p["NRestarts"].as_str(),
                p["A"].as_str()
            ),
            ("wayland", "tty1", "2", "b=c")
        );
        assert!(!p.contains_key("noise"));
        check_session(&good()).unwrap();
        let mut extra = good();
        extra.insert("Extra".into(), "x".into());
        check_session(&extra).unwrap();
        for (k, v) in [
            ("Type", "tty"),
            ("Class", "greeter"),
            ("Seat", "seat1"),
            ("TTY", "tty2"),
            ("Active", "no"),
        ] {
            let mut g = good();
            g.insert(k.into(), v.into());
            assert!(check_session(&g).is_err(), "{k}");
        }
        let mut g = good();
        g.remove("TTY");
        assert!(check_session(&g).is_err(), "a missing key");

        let env = parse_environ(
            b"HOME=/home/fantastic\0SHELL=/bin/bash\0PATH=/usr/bin:/bin\0EMPTY=\0junk\0",
        );
        assert_eq!(env["SHELL"], "/bin/bash");
        assert_eq!(env["EMPTY"], "");
        assert!(!env.contains_key("junk"));
        assert!(!parse_environ(b"HOME=/\0").contains_key("SHELL"));
    }

    #[test]
    fn the_shell() {
        let env = |k: &str, v: &str| HashMap::from([(k.to_string(), v.to_string())]);
        assert_eq!(
            check_shell(&env("SHELL", "/bin/bash")).unwrap(),
            "/bin/bash"
        );
        assert!(check_shell(&env("HOME", "/home/fantastic"))
            .unwrap_err()
            .0
            .contains("SHELL is None"));
        assert!(check_shell(&env("SHELL", "/bin/sh"))
            .unwrap_err()
            .0
            .contains("SHELL is \"/bin/sh\""));
    }

    #[tokio::test]
    async fn the_step_main_names() {
        let _g = super::super::test_serial().await;
        at("9, restart");
        assert_eq!(step(), "9, restart");
        at("0");
    }

    // ── the steps, against a stub guest ──────────────────────────────────────

    type HomeFn = Box<dyn Fn(usize) -> Result<Value, CallError> + Send + Sync>;

    /// The Vm calls the steps make, answered without QEMU.
    struct Stub {
        restarts: Mutex<Vec<String>>,
        forwarded: Mutex<Vec<u16>>,
        forwarders: Mutex<HashMap<u16, u64>>,
        home: HomeFn,
        calls: Mutex<usize>,
        comm: String,
        new_run: Option<String>,
        old_gone: bool,
        screens: Mutex<usize>,
    }

    impl Stub {
        fn new(home: HomeFn) -> Self {
            Self {
                restarts: Mutex::new(vec!["0".into(), "1".into()]),
                forwarded: Mutex::default(),
                forwarders: Mutex::default(),
                home,
                calls: Mutex::new(0),
                comm: "fantastic-app".into(),
                new_run: Some("pid: 11\nport: 4001\nurl: http://127.0.0.1:4001/\n".into()),
                old_gone: true,
                screens: Mutex::new(0),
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
            if last == RUN_FILE {
                return Ok(match &self.new_run {
                    Some(t) => (0, t.clone(), String::new()),
                    None => (1, String::new(), String::new()),
                });
            }
            if last.ends_with("/comm") {
                return Ok((0, self.comm.clone(), String::new()));
            }
            if last.starts_with("test ! -e") {
                return Ok((i64::from(!self.old_gone), String::new(), String::new()));
            }
            if last.contains("NRestarts") {
                return Ok((
                    0,
                    format!("NRestarts={}", self.restarts.lock().unwrap().remove(0)),
                    String::new(),
                ));
            }
            Ok((0, String::new(), String::new()))
        }

        async fn ga_spawn(&self, _argv: &[&str]) -> Res<u64> {
            Ok(1)
        }

        fn forwarders(&self) -> &Mutex<HashMap<u16, u64>> {
            &self.forwarders
        }

        async fn forward(&self, port: u16, via: u16) -> Res<()> {
            assert_eq!(via, HOME_FORWARD, "the boot check forwards the home");
            self.forwarded.lock().unwrap().push(port);
            Ok(())
        }

        async fn send_keys(&self, _q: &[&str]) -> Res<()> {
            Ok(())
        }

        async fn screendump(&self, _name: &str) -> Res<Image> {
            *self.screens.lock().unwrap() += 1;
            Ok((1, 1, vec![0, 0, 0]))
        }

        async fn home_call(&self, _port: u16, _payload: Value) -> Result<Value, CallError> {
            let n = {
                let mut c = self.calls.lock().unwrap();
                *c += 1;
                *c
            };
            (self.home)(n)
        }

        async fn page_served(&self, _port: u16, _path: &str, _marker: &str) -> bool {
            true
        }
    }

    fn run() -> RunFile {
        RunFile {
            pid: 10,
            port: 4000,
            url: "http://127.0.0.1:4000/".into(),
        }
    }

    fn refuses() -> HomeFn {
        Box::new(|_| Err(CallError::Transport("ConnectionRefusedError: down".into())))
    }

    fn listing(pid: i64) -> HomeFn {
        Box::new(move |_| {
            Ok(
                json!({"type": "state", "protocol": "fantastic.home", "version": 1, "seq": 4, "rows": [{"path": CANVAS_DIR, "status": "running", "pid": pid}]}),
            )
        })
    }

    #[tokio::test]
    async fn a_protocol_error_is_not_yet_served() {
        // the page check treats a half-closed connection as not yet served (kclient's test);
        // here the wait takes the first `false` and goes on to the `true`
        struct Flaky(Mutex<usize>, Stub);
        impl Watch for Flaky {
            fn alive(&self) -> Res<()> {
                Ok(())
            }
        }
        impl Guest for Flaky {
            async fn ga_run(&self, a: &[&str], t: f64) -> Res<(i64, String, String)> {
                self.1.ga_run(a, t).await
            }
            async fn ga_spawn(&self, a: &[&str]) -> Res<u64> {
                self.1.ga_spawn(a).await
            }
            fn forwarders(&self) -> &Mutex<HashMap<u16, u64>> {
                self.1.forwarders()
            }
            async fn send_keys(&self, q: &[&str]) -> Res<()> {
                self.1.send_keys(q).await
            }
            async fn screendump(&self, n: &str) -> Res<Image> {
                self.1.screendump(n).await
            }
            async fn page_served(&self, _p: u16, _path: &str, _m: &str) -> bool {
                let mut n = self.0.lock().unwrap();
                *n += 1;
                *n > 1
            }
        }
        let f = Flaky(Mutex::new(0), Stub::new(refuses()));
        wait_page(&f, &run(), 5.0).await.unwrap();
        assert_eq!(*f.0.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn an_open_refused_by_the_transport_names_the_call() {
        let vm = Stub::new(refuses());
        let e = check_canvas(&vm, &run(), &(1, 1, vec![0, 0, 0]), 5.0)
            .await
            .unwrap_err();
        assert!(
            e.0.starts_with("home open ") && e.0.contains("ConnectionRefusedError"),
            "{e}"
        );
    }

    #[tokio::test]
    async fn a_list_after_the_restart_names_the_call() {
        let _g = super::super::test_serial().await;
        // check_kernel's list answers; the adoption list after it is refused
        let vm = Stub::new(Box::new(|n| {
            if n == 1 {
                listing(99)(1)
            } else {
                Err(CallError::Transport("ConnectionRefusedError: down".into()))
            }
        }));
        let e = check_restart(&vm, &run(), 99, 5.0).await.unwrap_err();
        assert!(
            e.0.starts_with("home list after the restart: ")
                && e.0.contains("ConnectionRefusedError"),
            "{e}"
        );
        assert_eq!(*vm.forwarded.lock().unwrap(), [4001]);
    }

    #[tokio::test]
    async fn the_restart_count_must_rise_by_one() {
        let _g = super::super::test_serial().await;
        let mut vm = Stub::new(refuses());
        vm.restarts = Mutex::new(vec!["0".into(), "0".into()]);
        let e = check_restart(&vm, &run(), 99, 5.0).await.unwrap_err();
        assert!(e.0.contains("NRestarts is 0, wanted 1"), "{e}");
    }

    #[tokio::test]
    async fn the_canvas_must_be_adopted_with_the_same_pid() {
        let _g = super::super::test_serial().await;
        let vm = Stub::new(listing(5));
        let e = check_restart(&vm, &run(), 99, 5.0).await.unwrap_err();
        assert!(
            e.0.contains("after the restart") && e.0.contains("wanted running with pid 99"),
            "{e}"
        );
        assert_eq!(*vm.screens.lock().unwrap(), 0, "the screen is not tried");
        let vm = Stub::new(listing(99));
        // the screen the stub dumps is uniform: the last step is the one to refuse it
        let e = check_restart(&vm, &run(), 99, 5.0).await.unwrap_err();
        assert!(e.0.contains("uniform"), "{e}");
        assert_eq!(*vm.screens.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn the_old_app_must_be_gone() {
        let _g = super::super::test_serial().await;
        let mut vm = Stub::new(listing(99));
        vm.old_gone = false;
        let e = check_restart(&vm, &run(), 99, 5.0).await.unwrap_err();
        assert!(e.0.contains("the old app (pid 10) is still there"), "{e}");
    }

    #[tokio::test]
    async fn the_new_pid_must_be_fantastic_app() {
        let _g = super::super::test_serial().await;
        let mut vm = Stub::new(listing(99));
        vm.comm = "bash".into();
        let e = check_restart(&vm, &run(), 99, 5.0).await.unwrap_err();
        assert!(
            e.0.contains("the new pid 11's comm is \"bash\", not fantastic-app"),
            "{e}"
        );
    }
}
