//! Smoke-test the fantastic server's image under docker or podman (Phase 12, #158).
//!
//!     fantastic-e2e container-check --engine docker|podman --image TAG \
//!         --arch amd64|arm64 --out DIR [--step 90] [--stop 30]
//!
//! It runs the image with its state on named volumes, the port mapped to loopback
//! only, and checks, in order (the steps are numbered as in the issue):
//!
//! 1. start: the container runs, and its page answers through the port map. The image's
//!    HEALTHCHECK passes too: docker waits for `healthy`, podman runs the check once
//! 2. the kernel answers: the main canvas reflects over the page's socket, `/canvas_ws/ws`
//! 3. a canvas page loads: its document and its bundle
//! 4. a terminal runs a command: a PTY job runs the login shell, which evaluates
//!    `echo smoke-$((6*7))` and prints `smoke-42` (the typed line does not match).
//!    The same shell writes a marker under $FANTASTIC_HOME first (the state volume)
//! 5. stop: SIGTERM, orderly: the container exits 0 within the stop timeout
//! 6. restart: a new container on the same volumes answers, the agents step 4 made
//!    are still there (the /work volume), and the marker is still there (the
//!    $FANTASTIC_HOME volume)
//!
//! The port map is an identity map: the host port is FANTASTIC_PORT, so the browser's
//! `localhost:<port>` is the URL a user opens. The server binds 0.0.0.0 (`--host`, which
//! sets only its listener), and the Host guard judges by its loopback identity, so it
//! admits `localhost:<port>`. The checks send the Host and Origin a browser at that URL
//! sends.
//!
//! Each container's output is kept in --out (`<name>.log`) before it is removed.

use super::kclient::{page_call, page_served, CallError};
use super::{at, log, retrying, set_log_file, step, until, Args, Fail, Res};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The canvas page's routes, as the image serves them (the page's own kernel).
pub const CANVAS_PAGE: &str = "/canvas_page/file/index.html";
/// The canvas page's entry module.
pub const CANVAS_BOOT: &str = "/canvas_page/file/client/boot.js";
/// The canvas page's title.
pub const CANVAS_TITLE: &str = "Aisixteen Fantastic · canvas";
/// The root agent's id: the kernel's own verbs (a create) go to it.
pub const ROOT: &str = "kernel_state";
/// The main canvas of the stock tree: a page's cells are made on it.
pub const CANVAS: &str = "canvas_root";
/// The terminal agent's id.
pub const TERM_ID: &str = "smoke_term";
/// The line the terminal's shell evaluates.
pub const SMOKE_LINE: &str = "echo smoke-$((6*7))\n";
/// What the shell prints for it.
pub const SMOKE_OUTPUT: &str = "smoke-42";
/// A file the terminal writes under $FANTASTIC_HOME (the state volume), read back after the restart.
pub const HOME_MARKER: &str = "smoke-state";
/// The marker's text.
pub const HOME_MARKER_TEXT: &str = "kept";
/// The state volume's mount.
pub const STATE_DIR: &str = "/home/fantastic/.fantastic";
/// The canvas folder's mount.
pub const WORK_DIR: &str = "/work";

// ── pure helpers (unit-tested) ───────────────────────────────────────────────

/// The Host a browser sends at the port map: `localhost:<port>`, a loopback spelling
/// the guard admits on the server's port (its loopback identity, `fantastic-web`'s origin.rs).
#[must_use]
pub fn authority_for(port: u16) -> String {
    format!("localhost:{port}")
}

/// The Origin a browser page sends on its websocket: the page's own origin.
#[must_use]
pub fn origin_for(port: u16) -> String {
    format!("http://{}", authority_for(port))
}

/// `<engine> run`: detached, the port mapped to loopback ONLY (never published on a
/// public interface: the canvas has terminals) as an identity map, FANTASTIC_PORT set
/// to the same port, and the two state volumes named.
///
/// # Errors
/// An engine that is neither docker nor podman.
pub fn run_argv(
    engine: &str,
    image: &str,
    name: &str,
    port: u16,
    state: &str,
    work: &str,
) -> Result<Vec<String>, String> {
    if engine != "docker" && engine != "podman" {
        return Err(format!("engine must be docker or podman, got {engine:?}"));
    }
    let s = |x: &str| x.to_string();
    Ok(vec![
        s(engine),
        s("run"),
        s("--detach"),
        s("--name"),
        s(name),
        s("--publish"),
        format!("127.0.0.1:{port}:{port}"),
        s("--env"),
        format!("FANTASTIC_PORT={port}"),
        s("--volume"),
        format!("{state}:{STATE_DIR}"),
        s("--volume"),
        format!("{work}:{WORK_DIR}"),
        s(image),
    ])
}

/// `stop` is orderly when the container exits 0 before the engine's timeout: a
/// SIGKILL is 137, and a stop that ran out the clock was killed, not stopped.
///
/// # Errors
/// A nonzero exit, or a stop at or past the timeout.
pub fn stop_verdict(exit_code: i64, elapsed: f64, timeout: f64) -> Res<String> {
    if exit_code != 0 {
        return Err(fail!(
            "the container exited {exit_code} on stop (0 is an orderly exit; 137 is SIGKILL)"
        ));
    }
    if elapsed >= timeout {
        return Err(fail!(
            "the stop took {elapsed:.1} s, at or past its {timeout} s timeout"
        ));
    }
    Ok(format!("exited 0 after {elapsed:.1} s"))
}

/// `inspect --format {{.State.ExitCode}}`: one integer.
///
/// # Errors
/// Anything else.
pub fn parse_exit_code(text: &str) -> Res<i64> {
    text.trim().parse().map_err(|_| {
        fail!(
            "the container's exit code is {:?}, not a number",
            text.trim()
        )
    })
}

/// Whether the shell printed the EXPANSION. The typed line reads `smoke-$((6*7))`,
/// so `smoke-42` can only come from the shell having run it.
#[must_use]
pub fn terminal_printed(output: &str) -> bool {
    output.contains(SMOKE_OUTPUT)
}

/// The shell line that writes the marker into the state volume. It names
/// $FANTASTIC_HOME, so a shell without that variable writes to / and fails.
#[must_use]
pub fn home_marker_line() -> String {
    format!("echo {HOME_MARKER_TEXT} > \"$FANTASTIC_HOME/{HOME_MARKER}\"\n")
}

/// Whether a read of the marker (`cat`) is the text the shell wrote.
#[must_use]
pub fn marker_kept(text: &str) -> bool {
    text.trim() == HOME_MARKER_TEXT
}

/// Whether docker's `{{.State.Health.Status}}` says the image's HEALTHCHECK passed.
/// `unhealthy` is a failure: the check ran and failed. Any other status is still waiting.
///
/// # Errors
/// `unhealthy`.
pub fn health_ready(status: &str) -> Res<bool> {
    if status == "unhealthy" {
        return Err(fail!("the image's HEALTHCHECK reports unhealthy"));
    }
    Ok(status == "healthy")
}

/// A free port on loopback now (the engine maps it; a race is the one-off cost).
///
/// # Panics
/// No loopback port can be bound.
#[must_use]
pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a loopback port")
        .port()
}

// ── the engine ───────────────────────────────────────────────────────────────

/// The engine's answer to one command.
pub struct Out {
    /// Its exit code.
    pub code: i32,
    /// Its stdout.
    pub stdout: String,
    /// Its stderr.
    pub stderr: String,
}

/// Run `<engine> <args>`; with `check`, a nonzero exit is a failure.
///
/// # Errors
/// The engine cannot run, or `check` and it exits nonzero.
pub async fn engine(name: &str, args: &[&str], check: bool) -> Res<Out> {
    let o = tokio::process::Command::new(name)
        .args(args)
        .output()
        .await
        .map_err(|e| fail!("{name} {}: {e}", args.join(" ")))?;
    let out = Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    };
    if check && out.code != 0 {
        return Err(fail!(
            "{name} {}: exit {}: {}",
            args.join(" "),
            out.code,
            out.stderr.trim()
        ));
    }
    Ok(out)
}

/// One container of the image: started, reached, stopped, and removed at the end.
pub struct Run {
    engine: String,
    image: String,
    /// The container's name.
    pub name: String,
    state: String,
    work: String,
    /// The host port (the identity map).
    pub port: u16,
    /// The Host a browser sends.
    pub authority: String,
    /// The Origin a browser page sends.
    pub origin: String,
}

impl Run {
    /// A run of `image` on the named volumes, on a free port.
    #[must_use]
    pub fn new(engine: &str, image: &str, name: &str, state: &str, work: &str) -> Self {
        let port = free_port();
        Self {
            engine: engine.into(),
            image: image.into(),
            name: name.into(),
            state: state.into(),
            work: work.into(),
            port,
            authority: authority_for(port),
            origin: origin_for(port),
        }
    }

    /// `<engine> run` of this container.
    ///
    /// # Errors
    /// The engine refuses.
    pub async fn start(&self) -> Res<()> {
        let argv = run_argv(
            &self.engine,
            &self.image,
            &self.name,
            self.port,
            &self.state,
            &self.work,
        )
        .map_err(Fail)?;
        log(&format!(
            "{} run {} (127.0.0.1:{}, the browser's {})",
            self.engine, self.name, self.port, self.authority
        ));
        let args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        engine(&self.engine, &args, true).await.map(|_| ())
    }

    /// SIGTERM, then the engine's own wait; the elapsed seconds.
    ///
    /// # Errors
    /// The engine refuses.
    pub async fn stop(&self, timeout: f64) -> Res<f64> {
        let t0 = Instant::now();
        engine(
            &self.engine,
            &["stop", "--time", &format!("{}", timeout as i64), &self.name],
            true,
        )
        .await?;
        Ok(t0.elapsed().as_secs_f64())
    }

    /// The container's exit code.
    ///
    /// # Errors
    /// The engine refuses, or answers a non-number.
    pub async fn exit_code(&self) -> Res<i64> {
        parse_exit_code(
            &engine(
                &self.engine,
                &["inspect", "--format", "{{.State.ExitCode}}", &self.name],
                true,
            )
            .await?
            .stdout,
        )
    }

    /// docker's health status: starting, healthy or unhealthy ('' with no HEALTHCHECK).
    ///
    /// # Errors
    /// The engine refuses.
    pub async fn health_status(&self) -> Res<String> {
        Ok(engine(
            &self.engine,
            &[
                "inspect",
                "--format",
                "{{.State.Health.Status}}",
                &self.name,
            ],
            true,
        )
        .await?
        .stdout
        .trim()
        .to_string())
    }

    /// The marker's text as the container sees it now ('' when it is not there).
    ///
    /// # Errors
    /// The engine cannot run.
    pub async fn home_marker(&self) -> Res<String> {
        Ok(engine(
            &self.engine,
            &[
                "exec",
                &self.name,
                "cat",
                &format!("{STATE_DIR}/{HOME_MARKER}"),
            ],
            false,
        )
        .await?
        .stdout)
    }

    /// `<engine> logs`: the kernel's output, kept beside the checker's log.
    pub async fn save_logs(&self, out: &Path) {
        if let Ok(o) = engine(&self.engine, &["logs", &self.name], false).await {
            let _ = std::fs::write(
                out.join(format!("{}.log", self.name)),
                format!("{}{}", o.stdout, o.stderr),
            );
        }
    }

    async fn page(&self, path: &str, marker: &str) -> bool {
        page_served(self.port, path, marker, self.port, Some(&self.authority)).await
    }

    async fn call(&self, target: &str, payload: Value) -> Result<Value, CallError> {
        page_call(
            self.port,
            target,
            payload,
            10.0,
            self.port,
            Some(&self.authority),
            Some(&self.origin),
        )
        .await
    }
}

// ── the steps ────────────────────────────────────────────────────────────────

async fn step_start(run: &Run, step_s: f64) -> Res<()> {
    at("1");
    run.start().await?;
    until(
        None,
        &format!("GET {CANVAS_PAGE} through the port map (200, the canvas title)"),
        || async { Ok(run.page(CANVAS_PAGE, CANVAS_TITLE).await.then_some(())) },
        step_s,
        1.0,
    )
    .await?;
    log(&format!("step 1: the page answers at {}", run.authority));
    step_health(run, step_s).await
}

/// Step 1, the image's HEALTHCHECK: docker runs it on its interval, so the status
/// is waited for; podman runs the check command once, which exits 0 when it passes.
async fn step_health(run: &Run, step_s: f64) -> Res<()> {
    if run.engine == "docker" {
        until(
            None,
            "the image's HEALTHCHECK reports healthy",
            || async { Ok(health_ready(&run.health_status().await?)?.then_some(())) },
            step_s,
            1.0,
        )
        .await?;
    } else {
        engine(&run.engine, &["healthcheck", "run", &run.name], true).await?;
    }
    log(&format!(
        "step 1: the image's HEALTHCHECK passes under {}",
        run.engine
    ));
    Ok(())
}

/// A call that retries a transport error and fails on the kernel's own.
async fn retried(run: &Run, what: &str, target: &str, payload: Value) -> Res<Option<Value>> {
    match run.call(target, payload).await {
        Ok(v) => Ok(Some(v)),
        Err(CallError::Transport(e)) => {
            retrying(what, &e);
            Ok(None)
        }
        Err(CallError::Fail(e)) => Err(Fail(e)),
    }
}

/// Step 2: a call to the main canvas answers over the page's socket, through the port map.
async fn step_kernel(run: &Run, step_s: f64) -> Res<()> {
    at("2");
    let reply = until(
        None,
        "the main canvas answers reflect over /canvas_ws/ws",
        || retried(run, "reflect", CANVAS, json!({"type": "reflect"})),
        step_s,
        1.0,
    )
    .await?;
    if let Some(e) = reply.get("error") {
        return Err(fail!("reflect on {CANVAS} answered an error: {e}"));
    }
    let mut keys: Vec<&String> = reply
        .as_object()
        .map(|o| o.keys().collect())
        .unwrap_or_default();
    keys.sort();
    keys.truncate(8);
    log(&format!("step 2: {CANVAS} reflects: {keys:?}"));
    Ok(())
}

/// Step 3: the canvas document and its bundle.
async fn step_canvas(run: &Run, step_s: f64) -> Res<()> {
    at("3");
    until(
        None,
        &format!("GET {CANVAS_BOOT} through the port map (200)"),
        || async { Ok(run.page(CANVAS_BOOT, "").await.then_some(())) },
        step_s,
        1.0,
    )
    .await?;
    log(&format!(
        "step 3: the canvas page and its bundle are served ({CANVAS_TITLE:?})"
    ));
    Ok(())
}

/// Step 4: a PTY job runs the login shell; the shell evaluates the line.
async fn step_terminal(run: &Run, step_s: f64) -> Res<String> {
    at("4");
    let call = |target: &str, payload: Value| {
        let target = target.to_string();
        async move {
            let ty = payload["type"].as_str().unwrap_or("").to_string();
            run.call(&target, payload)
                .await
                .map_err(|e| fail!("{ty} on {target} over /canvas_ws/ws: {e}"))
        }
    };
    // a terminal is a cell of the main canvas, as the page makes one
    let made = call(ROOT, json!({
        "type": "create_agent", "parent_id": CANVAS, "handler_module": "exec_bridge.tools", "id": TERM_ID,
        "shell": true, "cwd": WORK_DIR, "inherit_env": ["*"],
    })).await?;
    if let Some(e) = made.get("error") {
        return Err(fail!("create_agent {TERM_ID} answered {e}"));
    }
    let started = call(
        TERM_ID,
        json!({"type": "start", "pty": {"cols": 100, "rows": 30}}),
    )
    .await?;
    let Some(job) = started["job_id"].as_i64() else {
        return Err(fail!("start on {TERM_ID} answered {started}, not a job"));
    };
    // the marker first: the shell runs its lines in order, so `smoke-42` printed after it
    // means the marker is written
    // `data` is the text a `write` takes (the old check sent it as `bytes`, which the exec bridge
    // now reads as the raw binary slot, and refuses beside `data`)
    call(
        TERM_ID,
        json!({"type": "write", "job_id": job, "data": home_marker_line()}),
    )
    .await?;
    call(
        TERM_ID,
        json!({"type": "write", "job_id": job, "data": SMOKE_LINE}),
    )
    .await?;
    // the terminal's output so far; a transient websocket error is retried by the wait
    let printed = || async {
        match run
            .call(TERM_ID, json!({"type": "output", "job_id": job}))
            .await
        {
            Ok(v) => {
                let text = v["output"].as_str().unwrap_or("").to_string();
                Ok(terminal_printed(&text).then_some(text))
            }
            Err(CallError::Transport(e)) => {
                retrying("output", &e);
                Ok(None)
            }
            Err(CallError::Fail(e)) => Err(Fail(e)),
        }
    };
    let text = until(
        None,
        &format!("the terminal prints {SMOKE_OUTPUT:?}"),
        printed,
        step_s,
        1.0,
    )
    .await?;
    let tail: String = text
        .chars()
        .rev()
        .take(80)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    log(&format!(
        "step 4: the terminal (job {job}) printed {SMOKE_OUTPUT:?}: {tail:?}"
    ));
    Ok(TERM_ID.into())
}

/// Step 5: SIGTERM, the kernel drains and exits 0 well inside the timeout.
async fn step_stop(run: &Run, timeout: f64) -> Res<()> {
    at("5");
    let elapsed = run.stop(timeout).await?;
    let verdict = stop_verdict(run.exit_code().await?, elapsed, timeout)?;
    log(&format!("step 5: stop: {verdict}"));
    Ok(())
}

/// Step 6: a new container on the same volumes answers; the agents and the marker are still there.
async fn step_restart(run2: &Run, term: &str, step_s: f64) -> Res<()> {
    at("6");
    run2.start().await?;
    until(
        None,
        &format!("GET {CANVAS_PAGE} after the restart (200, the canvas title)"),
        || async { Ok(run2.page(CANVAS_PAGE, CANVAS_TITLE).await.then_some(())) },
        step_s,
        1.0,
    )
    .await?;
    let listed = || async {
        Ok(retried(run2, "reflect", CANVAS, json!({"type": "reflect"}))
            .await?
            .filter(|r| (r.is_object() || r.is_array()) && r.to_string().contains(term)))
    };
    until(
        None,
        &format!("{term} listed after the restart (the /work volume kept it)"),
        listed,
        step_s,
        1.0,
    )
    .await?;
    until(
        None,
        &format!(
            "{HOME_MARKER} kept under $FANTASTIC_HOME after the restart (the state volume kept it)"
        ),
        || async { Ok(marker_kept(&run2.home_marker().await?).then_some(())) },
        step_s,
        1.0,
    )
    .await?;
    log(&format!(
        "step 6: the restarted container answers, {term} is still there, and {HOME_MARKER} is kept"
    ));
    Ok(())
}

async fn steps(first: &Run, second: &Run, step_s: f64, stop_s: f64) -> Res<()> {
    step_start(first, step_s).await?;
    step_kernel(first, step_s).await?;
    step_canvas(first, step_s).await?;
    let term = step_terminal(first, step_s).await?;
    step_stop(first, stop_s).await?;
    step_restart(second, &term, step_s).await?;
    second.stop(stop_s).await?;
    Ok(())
}

/// Removes the containers and the volumes of a run when it ends, however it ends.
struct Cleanup {
    engine: String,
    containers: Vec<String>,
    volumes: Vec<String>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let run = |args: &[&str]| {
            let _ = std::process::Command::new(&self.engine).args(args).output();
        };
        for c in &self.containers {
            run(&["rm", "--force", c]);
        }
        for v in &self.volumes {
            run(&["volume", "rm", "--force", v]);
        }
    }
}

/// `fantastic-e2e container-check …`: 0 on PASS, 1 on a failed step, 2 on a bad command line.
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    let parsed = Args::parse(
        "container-check",
        argv,
        &["engine", "image", "arch", "out", "step", "stop"],
    )
    .and_then(|a| {
        Ok((
            a.choice("engine", &["docker", "podman"])?,
            a.need("image")?,
            a.choice("arch", &["amd64", "arm64"])?,
            PathBuf::from(a.need("out")?),
            a.num("step", 90.0)?,
            a.num("stop", 30.0)?,
        ))
    });
    let (eng, image, arch, out, step_s, stop_s) = match parsed {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    super::run(async move {
        if let Err(e) = std::fs::create_dir_all(&out) {
            eprintln!("container-check: {}: {e}", out.display());
            return 2;
        }
        set_log_file(out.join(format!("container_check-{eng}-{arch}.log")));
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let tag = format!("fantastic-smoke-{eng}-{arch}-{stamp}");
        let (state, work) = (format!("{tag}-state"), format!("{tag}-work"));
        let first = Run::new(&eng, &image, &format!("{tag}-1"), &state, &work);
        let second = Run::new(&eng, &image, &format!("{tag}-2"), &state, &work);
        // whatever ends this run (a failed step, a panic, a cancel), the containers and volumes go
        let _cleanup = Cleanup {
            engine: eng.clone(),
            containers: vec![first.name.clone(), second.name.clone()],
            volumes: vec![state.clone(), work.clone()],
        };
        let result = steps(&first, &second, step_s, stop_s).await;
        // the kernel's own output first: a failed step is debugged from it
        for r in [&first, &second] {
            r.save_logs(&out).await;
        }
        match result {
            Ok(()) => {
                log("PASS");
                0
            }
            Err(e) => {
                log(&format!("FAIL at step {}: {e}", step()));
                1
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_run_maps_loopback_only() {
        let argv = run_argv("docker", "img:t", "n1", 40123, "st", "wk").unwrap();
        assert_eq!(&argv[..2], ["docker", "run"]);
        assert!(argv.contains(&"127.0.0.1:40123:40123".to_string()));
        assert!(
            !argv
                .iter()
                .any(|a| a.starts_with("0.0.0.0") || a == "40123:40123"),
            "never published on a public interface"
        );
    }

    #[test]
    fn the_port_map_is_an_identity_map_and_the_server_listens_on_it() {
        let argv = run_argv("podman", "img:t", "n1", 40123, "st", "wk").unwrap();
        let at = |flag: &str| argv[argv.iter().position(|a| a == flag).unwrap() + 1].clone();
        assert_eq!(at("--env"), "FANTASTIC_PORT=40123");
        assert_eq!(at("--publish"), "127.0.0.1:40123:40123");
    }

    #[test]
    fn both_state_volumes_and_the_image_last() {
        let argv = run_argv("podman", "img:t", "n1", 1, "st", "wk").unwrap();
        assert!(argv.contains(&format!("st:{STATE_DIR}")));
        assert!(argv.contains(&format!("wk:{WORK_DIR}")));
        assert_eq!(argv.last().unwrap(), "img:t");
        assert!(argv.contains(&"--detach".to_string()));
        assert_eq!(
            argv[argv.iter().position(|a| a == "--name").unwrap() + 1],
            "n1"
        );
    }

    #[test]
    fn unknown_engine_is_refused() {
        assert!(run_argv("nerdctl", "img", "n", 1, "s", "w")
            .unwrap_err()
            .contains("docker or podman"));
    }

    #[test]
    fn the_browser_authority_and_origin() {
        assert_eq!(authority_for(40123), "localhost:40123");
        assert_eq!(origin_for(40123), "http://localhost:40123");
        let run = Run::new("docker", "img", "n", "s", "w");
        assert_eq!(run.authority, format!("localhost:{}", run.port));
        assert_eq!(run.origin, format!("http://localhost:{}", run.port));
        // the guard admits localhost on a wildcard bind, and not a LAN name (#158 decision 4)
        let run = Run::new("podman", "img", "n", "s", "w");
        assert_eq!(authority_for(run.port), format!("localhost:{}", run.port));
        assert_ne!(authority_for(run.port), format!("192.168.1.5:{}", run.port));
    }

    #[test]
    fn stop_verdicts() {
        assert!(stop_verdict(0, 1.5, 30.0).unwrap().contains("exited 0"));
        assert!(stop_verdict(137, 10.0, 30.0)
            .unwrap_err()
            .0
            .contains("exited 137 on stop"));
        assert!(stop_verdict(0, 30.0, 30.0)
            .unwrap_err()
            .0
            .contains("at or past"));
        assert!(stop_verdict(2, 1.0, 30.0)
            .unwrap_err()
            .0
            .contains("exited 2"));
    }

    #[test]
    fn exit_codes() {
        assert_eq!(parse_exit_code("0\n").unwrap(), 0);
        assert_eq!(parse_exit_code(" 137 ").unwrap(), 137);
        assert!(parse_exit_code("<no value>")
            .unwrap_err()
            .0
            .contains("not a number"));
    }

    #[test]
    fn the_terminal_output_matcher() {
        assert!(
            terminal_printed("$ echo smoke-$((6*7))\r\nsmoke-42\r\n$ "),
            "the expansion counts"
        );
        assert!(
            !terminal_printed("$ echo smoke-$((6*7))\r\n"),
            "the typed line alone does not"
        );
        assert!(!terminal_printed(""));
    }

    #[test]
    fn the_state_marker() {
        let line = home_marker_line();
        assert!(line.contains(&format!("\"$FANTASTIC_HOME/{HOME_MARKER}\"")));
        assert!(line.ends_with('\n'), "a shell line");
        assert!(marker_kept(&format!("{HOME_MARKER_TEXT}\n")));
        assert!(!marker_kept(""), "no file: cat printed nothing");
        assert!(!marker_kept("something else"));
    }

    #[test]
    fn health_statuses() {
        assert!(health_ready("healthy").unwrap());
        assert!(!health_ready("starting").unwrap());
        assert!(!health_ready("").unwrap());
        assert!(health_ready("unhealthy")
            .unwrap_err()
            .0
            .contains("reports unhealthy"));
    }

    #[test]
    fn a_free_port_is_a_loopback_port_number() {
        assert!(free_port() >= 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_cleanup_removes_containers_and_volumes_when_dropped() {
        let d = std::env::temp_dir().join(format!("cc-clean-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (eng, log) = (d.join("fake-engine2"), d.join("calls.txt"));
        std::fs::write(
            &eng,
            format!("#!/bin/sh\necho \"$@\" >> {}\n", log.display()),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&eng, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        drop(Cleanup {
            engine: eng.to_str().unwrap().into(),
            containers: vec!["c1".into(), "c2".into()],
            volumes: vec!["v1".into()],
        });
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "rm --force c1\nrm --force c2\nvolume rm --force v1\n"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn each_containers_output_is_kept_in_the_out_dir() {
        // a stand-in engine: `<engine> logs <name>` prints its two streams
        let d = std::env::temp_dir().join(format!("cc-logs-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let eng = d.join("fake-engine");
        std::fs::write(&eng, "#!/bin/sh\n[ \"$1\" = logs ] || exit 1\n[ \"$2\" = fantastic-smoke-x-1 ] || exit 1\necho 'kernel line'\necho warn >&2\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&eng, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let run = Run::new(
            eng.to_str().unwrap(),
            "img",
            "fantastic-smoke-x-1",
            "s",
            "w",
        );
        run.save_logs(&d).await;
        assert_eq!(
            std::fs::read_to_string(d.join("fantastic-smoke-x-1.log")).unwrap(),
            "kernel line\nwarn\n"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
