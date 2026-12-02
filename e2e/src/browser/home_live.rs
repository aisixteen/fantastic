//! THE HOME TEST FIXTURE — [`HomeRig`], the canvas rig's world ([`super::rig::Rig`]: its
//! artifacts dir, its private copy of `fantastic`, its throwaway home) with the HOME in it:
//! the test-only host `fantastic-home-host` (the home kernel, in-process — the desktop app
//! is its only real host), the `fantastic canvas` processes it lists, and headless Chrome
//! tabs on the Home page 
//!
//! Every process of a run shares ONE home dir, `<art>/home`, so every fantastic writes the
//! registry the home reads. The home kernel creates that dir itself (`ensure_private_dir`),
//! as the E24 runner does: its strict check then judges a dir the kernel made, never one
//! the harness did. So [`HomeRig::start_home`] runs before any fantastic does.
//!
//! ```ignore
//! let mut rig = HomeRig::new(&ctx.dir)?; rig.build(&[]).await?; rig.start_home().await?;
//! rig.fantastic("alpha", true).await?;    // running, registered
//! rig.fantastic("beta", false).await?;    // registered, stopped cleanly
//! let pg = rig.page(1400, 900, None).await?; // Chrome on the Home
//! rig.close_page(pg).await?;
//! rig.stop_all().await?;
//! ```

use super::builds::build_home_host;
use super::canvas::{host_call, tail_of, yaml_of as yaml_file};
use crate::oslayer::{read_lossy, stop_one};
use super::rig::Rig;
use crate::cdp::chrome::{chrome_path, launch_argv};
use crate::cdp::{attach, Chrome, Page};
use crate::host::free_port;
use crate::oslayer;
use futures_util::{SinkExt, StreamExt};
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

/// What the home host prints when it serves.
pub const ANNOUNCE: &str = "fantastic-home-host: the home: ";

/// A folder as a kernel running there names it: links resolved on POSIX; on Windows
/// absolute, as its `current_dir()` reports it.
#[must_use]
pub fn canonical(p: &Path) -> String {
    let r = if cfg!(windows) { std::path::absolute(p).ok() } else { p.canonicalize().ok() };
    r.unwrap_or_else(|| p.to_path_buf()).to_string_lossy().into_owned()
}

/// The registry's `path` (and a row's) for the fantastic run in `folder`: its state folder,
/// `<canonical folder>/.fantastic`.
#[must_use]
pub fn state_of(folder: &Path) -> String {
    Path::new(&canonical(folder)).join(".fantastic").to_string_lossy().into_owned()
}

/// A YAML file as a value (`{}` when empty).
///
/// # Errors
/// Unreadable or not YAML.
pub fn yaml_of(p: &Path) -> crate::Result<Value> {
    yaml_file(p)
}

/// The live pid in `folder`'s lock file (a clean stop removes the file).
#[must_use]
pub fn lock_pid(folder: &Path) -> Option<u32> {
    let doc = yaml_of(&folder.join(".fantastic").join("lock.yaml")).ok()?;
    let pid = u32::try_from(doc["pid"].as_u64()?).ok()?;
    oslayer::pid_alive(pid).then_some(pid)
}

/// `(os, webview)` of this machine, as a native shell's flag names them.
#[must_use]
pub fn os_shell() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("windows", "webview2")
    } else if cfg!(target_os = "macos") {
        ("macos", "wkwebview")
    } else {
        ("linux", "webkitgtk")
    }
}

/// Is this a Mac?
pub const IS_MAC: bool = cfg!(target_os = "macos");
/// CDP `Input.dispatchKeyEvent` modifiers for the Home's mod key: Meta (4) on a Mac, Ctrl (2) elsewhere.
pub const MOD: u32 = if IS_MAC { 4 } else { 2 };

/// Ask the fantastic `pid` to stop, the way the home does: SIGTERM to the group it leads
/// on POSIX; on Windows `<binary> __ctrl_break <pid>` with no console of its own.
pub fn stop_fantastic(binary: &Path, pid: u32) {
    #[cfg(not(windows))]
    {
        let _ = binary;
        oslayer::stop_group(pid);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new(binary)
            .args(["__ctrl_break", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0000_0008)
            .status();
    }
}

/// Who may reach `path`, as the OS says it, for a failure's report: its mode on POSIX.
#[must_use]
pub fn describe_access(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map(|m| m.permissions().mode() & 0o777).unwrap_or(0);
        format!("{}: mode {:#o}", path.display(), mode)
    }
    #[cfg(windows)]
    {
        let acl = Command::new("icacls").arg(path).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        format!("{acl}\n  owner: (see Get-Acl)")
    }
}

/// A home host this fixture or the E24 runner starts: `--fantastic <bin> --port P`, its
/// announce line read from its log. Returns the child and the url.
///
/// # Errors
/// It exited, or never announced its url in 60 s.
pub async fn start_host(binary: &Path, fantastic: &Path, port: u16, log: &Path, env: &[(String, String)], access: &[PathBuf]) -> crate::Result<(Child, String)> {
    {
        use std::io::Write;
        std::fs::OpenOptions::new().create(true).append(true).open(log)?.write_all(b"\n=== start\n")?;
    }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let err = out.try_clone()?;
    let mut cmd = Command::new(binary);
    cmd.args(["--fantastic", &fantastic.to_string_lossy(), "--port", &port.to_string()]).envs(env.iter().cloned()).stdin(Stdio::null()).stdout(out).stderr(err);
    oslayer::group_std(&mut cmd);
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if let Some(st) = child.try_wait()? {
            // a refused home names its dir's access: print how the OS sees it
            let acc: Vec<String> = access.iter().filter(|p| p.exists()).map(|p| describe_access(p)).collect();
            return Err(format!("the home host exited {}:\n{}\n── access of the home's levels:\n{}", st.code().unwrap_or(-1), tail_of(&read_lossy(log), 2000), acc.join("\n")).into());
        }
        let text = read_lossy(log);
        let run = text.rsplit("=== start").next().unwrap_or("");
        if let Some(u) = run.lines().find_map(|l| l.strip_prefix(ANNOUNCE)) {
            return Ok((child, u.trim().to_string()));
        }
        // NO EVENT: the host announces its url only in its log file
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = child.kill();
    Err(format!("the home host never announced its url:\n{}", tail_of(&read_lossy(log), 2000)).into())
}

/// Stop a host child with its SIGTERM; its exit code.
///
/// # Errors
/// It did not stop in 30 s (its group is killed).
pub async fn stop_host(child: &mut Child) -> crate::Result<i32> {
    // the exit is a SIGCHLD: the wait moves on it; 30 s is the guard before the kill
    let mut exits = oslayer::ChildExits::arm();
    stop_one(child.id());
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok(st.code().unwrap_or(-1));
        }
        let now = Instant::now();
        if now > end {
            oslayer::kill_group(child.id());
            let _ = child.wait();
            return Err("the home host did not stop when asked".into());
        }
        exits.next(end - now).await;
    }
}

/// The state a probe waited for did not come in time (the one error of [`HomeRig::until_state`]
/// a probe may take as a failed check; a refused call is another error).
#[derive(Debug)]
pub struct StateTimeout(pub String);

impl std::fmt::Display for StateTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StateTimeout {}

/// One test's world, with the home host in it.
pub struct HomeRig {
    /// The canvas rig underneath.
    pub rig: Rig,
    /// The home host's port.
    pub home_port: u16,
    /// Its log.
    pub home_log: PathBuf,
    /// The home host binary (after [`HomeRig::build`]).
    pub host_bin: PathBuf,
    home_proc: Option<Child>,
    /// The Home's url once started.
    pub home_url: String,
    /// name → its folder.
    pub folders: Vec<(String, PathBuf)>,
    procs: Vec<Child>,
    tabs: u32,
    /// Each tab's missed clicks, kept past the tab.
    pub click_logs: Vec<Arc<Mutex<Vec<Value>>>>,
}

impl std::ops::Deref for HomeRig {
    type Target = Rig;
    fn deref(&self) -> &Rig {
        &self.rig
    }
}

impl std::ops::DerefMut for HomeRig {
    fn deref_mut(&mut self) -> &mut Rig {
        &mut self.rig
    }
}

impl HomeRig {
    /// A rig for the test in `test_dir`.
    ///
    /// # Errors
    /// As [`Rig::new`].
    pub fn new(test_dir: &Path) -> crate::Result<Self> {
        let rig = Rig::new(test_dir, false)?;
        let home_log = rig.art.join("home-host.log");
        Ok(Self { rig, home_port: free_port()?, home_log, host_bin: PathBuf::new(), home_proc: None, home_url: String::new(), folders: Vec::new(), procs: Vec::new(), tabs: 0, click_logs: Vec::new() })
    }

    // ── the binaries ────────────────────────────────────────────────────────
    /// Build the CLI and the home host.
    ///
    /// # Errors
    /// A build or copy failed.
    pub async fn build(&mut self, features: &[&str]) -> crate::Result<()> {
        self.rig.build(features, None).await?;
        self.host_bin = build_home_host(&self.rig.art).await?;
        Ok(())
    }

    // ── the home host ───────────────────────────────────────────────────────
    /// Boot the home host on its port.
    ///
    /// # Errors
    /// As [`start_host`].
    pub async fn start_home(&mut self) -> crate::Result<()> {
        let (child, url) = start_host(&self.host_bin, &self.rig.binary, self.home_port, &self.home_log, &self.rig.env(), &[self.rig.art.clone(), self.rig.home.clone()]).await?;
        self.home_proc = Some(child);
        self.home_url = url;
        Ok(())
    }

    /// The running host's pid, when it is up.
    #[must_use]
    pub fn home_pid(&self) -> Option<u32> {
        self.home_proc.as_ref().map(Child::id)
    }

    /// Stop the host; an error when it would not stop or exited non-zero.
    ///
    /// # Errors
    /// See above.
    pub async fn stop_home(&mut self) -> crate::Result<()> {
        let Some(mut p) = self.home_proc.take() else { return Ok(()) };
        let code = stop_host(&mut p).await?;
        if code != 0 {
            return Err(format!("the home host exited {code}:\n{}", tail_of(&read_lossy(&self.home_log), 2000)).into());
        }
        Ok(())
    }

    /// Stop the host and boot it again, on the same port.
    ///
    /// # Errors
    /// As the two.
    pub async fn restart_home(&mut self) -> crate::Result<()> {
        self.stop_home().await?;
        self.start_home().await
    }

    /// A `home` call the way the page makes one (`user.forward`).
    ///
    /// # Errors
    /// As [`host_call`].
    pub async fn home_call(&self, payload: Value) -> crate::Result<Value> {
        host_call(self.home_port, "home", payload).await
    }

    /// The home's state once `ok(state)` holds — or an error naming the last one.
    ///
    /// # Errors
    /// Not within `timeout` s.
    pub async fn until_state(&self, what: &str, ok: impl Fn(&Value) -> bool, timeout: f64) -> crate::Result<Value> {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout);
        let mut state = json!({});
        while Instant::now() < deadline {
            state = self.home_call(json!({"type": "list"})).await?;
            if state["type"] == "state" && ok(&state) {
                return Ok(state);
            }
            // NO EVENT: the home kernel pushes no change of its `list` to this rig (it
            // holds no watch); the call is the read
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(Box::new(StateTimeout(format!("{what}: not within {timeout:.0} s — last state {}", state.to_string().chars().take(1500).collect::<String>()))))
    }

    // ── fantastics ──────────────────────────────────────────────────────────
    /// `<art>/<name>` running `fantastic canvas`, its home switch on (so it registers); with
    /// `running` false, then stopped cleanly.
    ///
    /// # Errors
    /// It never announced, its switch was refused, or it would not stop.
    pub async fn fantastic(&mut self, name: &str, running: bool) -> crate::Result<PathBuf> {
        let folder = self.rig.art.join(name);
        std::fs::create_dir_all(&folder)?;
        self.folders.push((name.to_string(), folder.clone()));
        let log = self.rig.art.join(format!("{name}.log"));
        let port = free_port()?;
        {
            use std::io::Write;
            std::fs::OpenOptions::new().create(true).append(true).open(&log)?.write_all(b"\n=== start\n")?;
        }
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&log)?;
        let err = out.try_clone()?;
        let mut cmd = Command::new(&self.rig.binary);
        cmd.args(["canvas", "--port", &port.to_string()]).current_dir(&folder).envs(self.rig.env()).stdin(Stdio::null()).stdout(out).stderr(err);
        oslayer::group_std(&mut cmd);
        let mut proc = cmd.spawn()?;
        let announce = Regex::new(r"(?m)^fantastic: the canvas: (\S+)")?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let text = read_lossy(&log);
            if announce.is_match(text.rsplit("=== start").next().unwrap_or("")) {
                break;
            }
            let exited = proc.try_wait()?;
            if exited.is_some() || Instant::now() > deadline {
                return Err(format!("fantastic canvas in {} never announced its canvas ({}):\n{}", folder.display(), exited.map_or("None".into(), |s| s.code().unwrap_or(-1).to_string()), tail_of(&text, 2000)).into());
            }
            // NO EVENT: the canvas announces itself only in its log file
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let pid = proc.id();
        self.procs.push(proc);
        let r = host_call(port, "user_store", json!({"type": "register_home_folder", "value": true})).await?;
        if r.get("error").is_some_and(crate::value::truthy) {
            return Err(format!("{name}'s home switch: {r}").into());
        }
        if !running {
            // the exit is a SIGCHLD: the wait moves on it; 30 s is the guard
            let mut exits = oslayer::ChildExits::arm();
            stop_one(pid);
            let end = Instant::now() + Duration::from_secs(30);
            let me = self.procs.last_mut().expect("just pushed");
            while me.try_wait()?.is_none() {
                let now = Instant::now();
                if now > end {
                    return Err(format!("{name} did not stop when asked").into());
                }
                exits.next(end - now).await;
            }
            let deadline = Instant::now() + Duration::from_secs(20);
            while folder.join(".fantastic").join("lock.yaml").exists() {
                if Instant::now() > deadline {
                    return Err(format!("{name}'s lock was never freed").into());
                }
                // NO EVENT: the lock file goes from the disk with no notice to the run
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        Ok(folder)
    }

    // ── the disk ────────────────────────────────────────────────────────────
    /// `<home>/fantastics/*/fantastic.yaml`, sorted.
    #[must_use]
    pub fn registry_files(&self) -> Vec<PathBuf> {
        registry_files_of(&self.rig.home)
    }

    /// The registry entry of `guid` (`<home>/fantastics/*/fantastic.yaml`).
    #[must_use]
    pub fn registry(&self, guid: &str) -> Option<Value> {
        for f in self.registry_files() {
            // rewritten between the listing and the read
            let Ok(doc) = yaml_of(&f) else { continue };
            if doc["guid"] == guid || f.parent().and_then(|p| p.file_name()).is_some_and(|n| n == guid) {
                return Some(doc);
            }
        }
        None
    }

    /// The registry's guids in the home's order: `(stored_at, folder)`.
    #[must_use]
    pub fn registry_order(&self) -> Vec<String> {
        let mut rows: Vec<(f64, String, String)> = self
            .registry_files()
            .iter()
            .map(|f| {
                let d = yaml_of(f).unwrap_or_else(|_| json!({}));
                let folder = f.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let guid = d["guid"].as_str().filter(|s| !s.is_empty()).map_or_else(|| folder.clone(), str::to_string);
                (d["stored_at"].as_f64().unwrap_or(0.0), folder, guid)
            })
            .collect();
        rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
        rows.into_iter().map(|r| r.2).collect()
    }

    // ── the browser ─────────────────────────────────────────────────────────
    /// A Chrome tab on the Home, once `#home` is drawn; `before_load` runs in every
    /// document before its scripts (`Page.addScriptToEvaluateOnNewDocument`).
    ///
    /// # Errors
    /// Chrome or the page failed, or the Home never drew `#home`.
    pub async fn page(&mut self, width: u32, height: u32, before_load: Option<&str>) -> crate::Result<HomePage> {
        self.tabs += 1;
        let tab = self.tabs;
        let cdp = free_port()?;
        let headful = std::env::var("CANVAS_HEADFUL").as_deref() == Ok("1");
        let argv = launch_argv(&chrome_path()?, headful, width, height, cdp, &self.rig.art.join(format!("chrome-{tab}")), &[]);
        let mut chrome = Chrome::launch(argv, &self.rig.art.join(format!("chrome-{tab}.log")), cdp)?;
        let go = async {
            let pg = attach(&mut chrome, Duration::from_secs(30)).await?;
            pg.cdp("Runtime.enable", json!({})).await?;
            pg.cdp("Page.enable", json!({})).await?;
            // the page behaves as the focused window's, as it is for a user: a CI runner's
            // Chrome window is not the OS's key window (macOS), and an unfocused page takes no key events
            pg.cdp("Emulation.setFocusEmulationEnabled", json!({"enabled": true})).await?;
            pg.viewport(i64::from(width), i64::from(height)).await?;
            // every keydown the Home's window sees, for `key`'s log
            pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": KEY_RECORDER})).await?;
            if let Some(src) = before_load {
                pg.cdp("Page.addScriptToEvaluateOnNewDocument", json!({"source": src})).await?;
            }
            crate::Result::Ok(pg)
        };
        let pg = match go.await {
            Ok(p) => p,
            Err(e) => {
                chrome.stop().await;
                return Err(e);
            }
        };
        let click_log: Arc<Mutex<Vec<Value>>> = Arc::default();
        self.click_logs.push(click_log.clone());
        let hp = HomePage { pg, chrome, tab, key_log: Mutex::default(), click_log, misses: Mutex::default() };
        self.open_home(&hp).await?;
        Ok(hp)
    }

    /// Navigate `pg` to the Home (again) and wait until it is drawn.
    ///
    /// # Errors
    /// The Home never drew `#home`.
    pub async fn open_home(&self, pg: &Page) -> crate::Result<()> {
        pg.open(&self.home_url).await?;
        if !pg.until("!!document.getElementById('home')", 30.0).await? {
            let text = pg.js("document.body.innerText").await?;
            let logs = pg.logs();
            return Err(format!("the Home never drew #home: {text} · {:?}", &logs[..logs.len().min(3)]).into());
        }
        Ok(())
    }

    /// Close a tab: its final DOM and errors written, its Chrome stopped.
    ///
    /// # Errors
    /// A file cannot be written.
    pub async fn close_page(&mut self, mut hp: HomePage) -> crate::Result<()> {
        let html = hp.pg.js("document.documentElement.outerHTML").await?;
        std::fs::write(self.rig.art.join(format!("page-{}.html", hp.tab)), html.as_str().unwrap_or(""))?;
        std::fs::write(self.rig.art.join(format!("page_errors-{}.json", hp.tab)), serde_json::to_string_pretty(&hp.pg.logs())?)?;
        self.rig.misses = hp.misses();
        hp.pg.close().await;
        hp.chrome.stop().await;
        Ok(())
    }

    // ── the end ─────────────────────────────────────────────────────────────
    /// Every fantastic stopped (its lock holder, the way the home stops one), then the host.
    ///
    /// # Errors
    /// As [`HomeRig::stop_home`].
    pub async fn stop_all(&mut self) -> crate::Result<()> {
        let pids: Vec<u32> = self.folders.iter().filter_map(|(_, f)| lock_pid(f)).collect();
        for pid in &pids {
            stop_fantastic(&self.rig.binary, *pid);
        }
        // One this rig started is ITS child: until it is reaped it is a zombie, which
        // `pid_alive` reports alive. The home reaps the ones it started itself.
        let gone = |procs: &mut Vec<Child>, pid: u32| -> bool {
            match procs.iter_mut().find(|p| p.id() == pid) {
                Some(p) => p.try_wait().ok().flatten().is_some(),
                None => !oslayer::pid_alive(pid),
            }
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        // a child's exit is a SIGCHLD; one the home started is not ours, and its end
        // carries NO EVENT here: the guard's grain reads it
        let mut exits = oslayer::ChildExits::arm();
        while Instant::now() < deadline && !pids.iter().all(|p| gone(&mut self.procs, *p)) {
            exits.next(Duration::from_millis(200)).await;
        }
        for pid in &pids {
            if !gone(&mut self.procs, *pid) {
                oslayer::kill_group(*pid);
            }
        }
        for p in &mut self.procs {
            let end = Instant::now() + Duration::from_secs(5);
            while p.try_wait().ok().flatten().is_none() {
                let now = Instant::now();
                if now > end {
                    oslayer::kill_group(p.id());
                    break;
                }
                exits.next(end - now).await;
            }
        }
        let r = self.stop_home().await;
        if let Some(h) = &self.home_proc {
            oslayer::kill_group(h.id());
        }
        r
    }

    /// Record the summary (the home log's tail first on a failure).
    pub fn finish(&mut self, ok: bool, note: &str) -> crate::verdict::Outcome {
        if !ok && self.home_log.exists() {
            let text = read_lossy(&self.home_log);
            let lines: Vec<&str> = text.lines().collect();
            println!("home-host.log (tail):\n{}", lines[lines.len().saturating_sub(40)..].join("\n"));
        }
        self.rig.finish(ok, note)
    }
}

impl Drop for HomeRig {
    fn drop(&mut self) {
        for (_, f) in &self.folders {
            if let Some(pid) = lock_pid(f) {
                oslayer::stop_group(pid);
            }
        }
        if let Some(h) = self.home_proc.take() {
            oslayer::stop_group(h.id());
        }
    }
}

/// `<home>/fantastics/*/fantastic.yaml`, sorted.
#[must_use]
pub fn registry_files_of(home: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(home.join("fantastics")) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("fantastic.yaml")).filter(|p| p.is_file()).collect();
    v.sort();
    v
}

/// A tab on the Home, opened by [`HomeRig::page`]: the CDP page, the Chrome behind it, and
/// what the probes log on it (`pg.key_log`, `pg.click_log`).
pub struct HomePage {
    /// The page.
    pub pg: Page,
    chrome: Chrome,
    tab: u32,
    /// Each [`key`] sent: what held the focus and whether the Home's window saw it.
    pub key_log: Mutex<Vec<Value>>,
    /// Each [`click`] that missed, with every sample taken.
    pub click_log: Arc<Mutex<Vec<Value>>>,
    misses: Mutex<Vec<String>>,
}

impl std::ops::Deref for HomePage {
    type Target = Page;
    fn deref(&self) -> &Page {
        &self.pg
    }
}

impl HomePage {
    /// Every wait that ran out on this tab (the page's own and the clicks').
    #[must_use]
    pub fn misses(&self) -> Vec<String> {
        let mut m = self.pg.misses();
        m.extend(self.misses.lock().expect("misses").iter().cloned());
        m
    }
}

// ── the state stream ─────────────────────────────────────────────────────────
/// Every `state` the home emits, as a page sees it on `/home/ws`: per state its `seq`,
/// `pages`, `selection`, and each row's `[status, canvas url]`. Every `diagnostics` the
/// home emits (a running row's demotion, with the probe that caused it) lands in `demotions`.
pub struct StateLog {
    /// The states, in order.
    pub states: Arc<Mutex<Vec<Value>>>,
    /// The diagnostics, in order.
    pub demotions: Arc<Mutex<Vec<Value>>>,
    sink: futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, Message>,
    task: tokio::task::JoinHandle<()>,
}

impl StateLog {
    /// Open `ws://127.0.0.1:<port>/home/ws` and keep what it says.
    ///
    /// # Errors
    /// A refused upgrade.
    pub async fn open(port: u16) -> crate::Result<Self> {
        let (ws, _) = tokio::time::timeout(Duration::from_secs(30), tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/home/ws")))
            .await
            .map_err(|_| "the home's state stream: no upgrade in 30 s")??;
        let (sink, mut stream) = ws.split();
        let states: Arc<Mutex<Vec<Value>>> = Arc::default();
        let demotions: Arc<Mutex<Vec<Value>>> = Arc::default();
        let (s2, d2) = (states.clone(), demotions.clone());
        let task = tokio::spawn(async move {
            // the socket closing ends the log
            while let Some(Ok(m)) = stream.next().await {
                let Message::Text(t) = m else { continue };
                let Ok(frame) = serde_json::from_str::<Value>(&t) else { continue };
                if let Some(v) = state_record(&frame) {
                    s2.lock().expect("states").push(v);
                } else if frame["type"] == "event" && frame["payload"]["type"] == "diagnostics" {
                    let p = &frame["payload"];
                    d2.lock().expect("demotions").push(json!({"seq": p["seq"], "demotions": p["demotions"]}));
                }
            }
        });
        Ok(Self { states, demotions, sink, task })
    }

    /// Close the socket and let the reader finish.
    pub async fn close(mut self) {
        let _ = self.sink.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), &mut self.task).await;
        self.task.abort();
    }

    /// The states so far.
    #[must_use]
    pub fn states(&self) -> Vec<Value> {
        self.states.lock().expect("states").clone()
    }
}

impl Drop for StateLog {
    fn drop(&mut self) {
        // a log dropped without `close` (an error path) still stops its reader
        self.task.abort();
    }
}

/// A `state` event frame as the log keeps it: `seq`, `pages`, `selection`, and
/// `rows: {id: [status, canvas url]}`; `None` for any other frame.
#[must_use]
pub fn state_record(frame: &Value) -> Option<Value> {
    let p = &frame["payload"];
    if frame["type"] != "event" || p["type"] != "state" {
        return None;
    }
    let rows: serde_json::Map<String, Value> = p["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| (r["id"].as_str().map_or_else(|| r["id"].to_string(), str::to_string), json!([r["status"], r["canvas"]["url"]])))
        .collect();
    Some(json!({"seq": p["seq"], "pages": p["pages"], "selection": p["selection"], "rows": rows}))
}

// ── page helpers ─────────────────────────────────────────────────────────────
/// `document.querySelector(sel)` as a JS expression.
#[must_use]
pub fn q(sel: &str) -> String {
    format!("document.querySelector({})", serde_json::to_string(sel).expect("a string is JSON"))
}

/// Records every keydown the top window sees (`window.__keys`).
pub const KEY_RECORDER: &str = "if (window.top === window) { window.__keys = []; window.addEventListener('keydown', (e) => window.__keys.push(e.key + (e.metaKey ? '+meta' : '') + (e.ctrlKey ? '+ctrl' : '')), true); }";

/// Give the Home's document the focus: a canvas frame that holds it keeps the keys
/// (shortcuts inside a frame are out of scope, #47). What was focused, and whether the
/// document has the focus now.
pub const FOCUS_HOME: &str = "(()=>{const a=document.activeElement; const was=a?a.tagName+(a.className?'.'+a.className:''):null; if(a&&a.tagName==='IFRAME') a.blur(); window.focus(); return {was, has_focus: document.hasFocus(), active: document.activeElement?.tagName ?? null, seen: (window.__keys||[]).length};})()";

/// The JS that samples `sel`'s box and what is at its middle (see [`click`]).
#[must_use]
pub fn click_probe(sel: &str) -> String {
    format!(
        "(()=>{{const e={}; if(!e) return null; const r=e.getBoundingClientRect(); const shown=r.width>0&&r.height>0&&r.left>=0&&r.right<=innerWidth; const h=shown?document.elementFromPoint(r.x+r.width/2, r.y+r.height/2):null; return {{x:r.x, y:r.y, w:r.width, h:r.height, shown, hits: !!h&&(h===e||e.contains(h)), hit: h ? h.tagName+(h.className&&typeof h.className==='string'?'.'+h.className.split(' ').join('.'):'') : null}};}})()",
        q(sel)
    )
}

/// A real mouse click at the middle of `sel`, once it is shown, STILL (the carousel slides
/// a page in, and a click mid-slide lands beside it) and the top element at that point is
/// `sel` itself (nothing covers it). A miss is logged with EVERY sample taken (rect, what
/// the point hit, shown), not just the last (`pg.click_log`).
///
/// # Errors
/// As [`Page::cdp`].
pub async fn click(pg: &HomePage, sel: &str, timeout: f64) -> crate::Result<bool> {
    let probe = click_probe(sel);
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    let mut samples: Vec<Value> = Vec::new();
    let mut last = Value::Null;
    let mut r = Value::Null;
    let mut hit = false;
    while Instant::now() < deadline {
        r = pg.js(&probe).await?;
        samples.push(r.clone());
        let same = ["x", "y", "w", "h"].iter().all(|k| r[*k] == last[*k]);
        if !r.is_null() && crate::value::truthy(&r["shown"]) && crate::value::truthy(&r["hits"]) && !last.is_null() && same {
            hit = true;
            break;
        }
        last = r.clone();
        // NO EVENT: "still" is two equal reads of the target's box a beat apart
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if !hit {
        pg.click_log.lock().expect("click log").push(json!({"click": sel, "last": r, "samples": samples}));
        pg.misses.lock().expect("misses").push(format!("click {sel}: not shown, still and on top within {timeout}s — {r}"));
        return Ok(false);
    }
    let (x, y) = (r["x"].as_f64().unwrap_or(0.0) + r["w"].as_f64().unwrap_or(0.0) / 2.0, r["y"].as_f64().unwrap_or(0.0) + r["h"].as_f64().unwrap_or(0.0) / 2.0);
    pg.mouse("mousePressed", x, y, 1, 0).await?;
    pg.mouse("mouseReleased", x, y, 1, 0).await?;
    Ok(true)
}

/// A key with the Home's mod held (`Input.dispatchKeyEvent`), sent once the Home's document
/// has the focus; logged (`pg.key_log`) with what held the focus before and whether the
/// Home's window saw the keydown. `k` is a single character.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn key(pg: &HomePage, k: &str, modifiers: u32) -> crate::Result<()> {
    let focus = pg.js(FOCUS_HOME).await?;
    let focus = if focus.is_null() { json!({}) } else { focus };
    let code = if k.chars().all(|c| c.is_ascii_digit()) { format!("Digit{k}") } else { format!("Key{}", k.to_uppercase()) };
    let vk = k.to_uppercase().chars().next().map_or(0, |c| c as u32);
    for t in ["keyDown", "keyUp"] {
        pg.cdp("Input.dispatchKeyEvent", json!({"type": t, "key": k, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers})).await?;
    }
    let keys = pg.js("window.__keys || []").await?;
    let keys = if keys.is_null() { json!([]) } else { keys };
    let from = focus["seen"].as_u64().unwrap_or(0) as usize;
    let mut entry = json!({"key": k});
    for (kk, v) in focus.as_object().into_iter().flatten() {
        entry[kk] = v.clone();
    }
    entry["seen_now"] = json!(keys.as_array().map_or_else(Vec::new, |a| a.iter().skip(from).cloned().collect()));
    pg.key_log.lock().expect("key log").push(entry);
    Ok(())
}

/// The page's `EXC` / `ERR` log lines.
#[must_use]
pub fn page_errors(pg: &Page) -> Vec<String> {
    pg.logs().into_iter().filter(|e| e.starts_with("EXC") || e.starts_with("ERR")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_frame_keeps_seq_pages_selection_and_rows_by_id() {
        let f = json!({"type": "event", "payload": {"type": "state", "seq": 3, "pages": ["a"], "selection": "a",
            "rows": [{"id": "a", "status": "running", "canvas": {"url": "http://x"}}, {"id": "b", "status": "stopped"}]}});
        assert_eq!(
            state_record(&f).unwrap(),
            json!({"seq": 3, "pages": ["a"], "selection": "a", "rows": {"a": ["running", "http://x"], "b": ["stopped", null]}})
        );
        assert!(state_record(&json!({"type": "event", "payload": {"type": "diagnostics"}})).is_none());
        assert!(state_record(&json!({"type": "reply"})).is_none());
    }

    #[test]
    fn the_registry_is_read_in_the_homes_order() {
        let d = oslayer::mkdtemp("e2e-unit-home-").unwrap();
        for (dir, doc) in [("g2", "guid: g2\nstored_at: 5\n"), ("g1", "guid: g1\nstored_at: 5\n"), ("g0", "stored_at: 9\n"), ("g3", "guid: g3\n")] {
            std::fs::create_dir_all(d.join("fantastics").join(dir)).unwrap();
            std::fs::write(d.join("fantastics").join(dir).join("fantastic.yaml"), doc).unwrap();
        }
        std::fs::create_dir_all(d.join("fantastics/empty")).unwrap();
        assert_eq!(registry_files_of(&d).len(), 4);
        let t = oslayer::mkdtemp("e2e-unit-homet-").unwrap();
        std::fs::write(t.join("test.yaml"), "id: unit_home_rig\ngroup: home\n").unwrap();
        let mut rig = HomeRig::new(&t).unwrap();
        rig.rig.home = d.clone();
        assert_eq!(rig.registry_order(), vec!["g3", "g1", "g2", "g0"]);
        assert_eq!(rig.registry("g1").unwrap()["stored_at"], 5);
        assert_eq!(rig.registry("g0").unwrap()["stored_at"], 9, "found by folder name");
        assert!(rig.registry("nope").is_none());
        let _ = std::fs::remove_dir_all(rig.rig.art.clone());
        let _ = std::fs::remove_dir_all(d);
        let _ = std::fs::remove_dir_all(t);
    }

    #[test]
    fn a_lock_holder_is_the_live_pid_in_the_lock_file() {
        let d = oslayer::mkdtemp("e2e-unit-lock-").unwrap();
        assert_eq!(lock_pid(&d), None);
        std::fs::create_dir_all(d.join(".fantastic")).unwrap();
        std::fs::write(d.join(".fantastic/lock.yaml"), format!("pid: {}\n", std::process::id())).unwrap();
        assert_eq!(lock_pid(&d), Some(std::process::id()));
        std::fs::write(d.join(".fantastic/lock.yaml"), "pid: 4294967\n").unwrap();
        assert_eq!(lock_pid(&d), None);
        assert!(state_of(&d).ends_with("/.fantastic") || cfg!(windows));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_click_probe_and_keys_are_the_pythons() {
        assert_eq!(q("a\"b"), "document.querySelector(\"a\\\"b\")");
        assert!(click_probe("#x").contains("document.querySelector(\"#x\")") && click_probe("#x").contains("hit: h ? h.tagName+"));
        assert_eq!(MOD, if cfg!(target_os = "macos") { 4 } else { 2 });
    }
}
