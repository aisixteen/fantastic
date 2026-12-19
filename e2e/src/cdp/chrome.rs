//! The one launcher for every Chrome the e2e harness starts (#97).
//!
//! A Chrome that never opens its debugging port says nothing about why. So each
//! launch keeps Chrome's output in a file, and each poll checks the process: a
//! Chrome that has exited fails at once, with its status and the tail of its
//! output; a Chrome still running at the deadline fails with the last poll's
//! error and that same tail. No deadline changes and nothing is retried twice.
//!
//! THE PORT IS CHROME'S OWN CHOICE: it is started on `--remote-debugging-port=0` and
//! binds a free port itself, so no port the run picked can be taken by another lane
//! between the pick and Chrome's bind. Once it listens, Chrome writes the port into
//! `DevToolsActivePort` in its user-data dir: that file's event is the wake
//! ([`Chrome::listening`]), never a poll of a port that may not be open yet.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The lines of Chrome's own output a failure quotes.
pub const TAIL: usize = 40;

/// Chrome's path on macOS, used there when `CHROME` is unset.
pub const MAC_CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

/// The e2e browser is a DESKTOP with a mouse on every OS: a machine with no
/// pointing device (a Linux CI runner) makes Chrome report `(hover: none)`, and
/// the canvas then rightly shows every cell's chrome, as on a phone.
pub const DESKTOP_POINTER: &str = "--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4";

/// The file Chrome writes in its user-data dir once its debugging port listens: the
/// port on the first line.
pub const ACTIVE_PORT: &str = "DevToolsActivePort";

/// One Chrome the harness started: its process, its command line, its port,
/// and the file that holds its stdout and stderr.
pub struct Chrome {
    /// The command line it was started with.
    pub argv: Vec<String>,
    /// The file holding its stdout and stderr.
    pub out: PathBuf,
    /// Its remote-debugging port: 0 until [`Chrome::listening`] read it.
    pub port: u16,
    /// Its user-data dir, where it writes [`ACTIVE_PORT`].
    user_data: PathBuf,
    child: Option<Child>,
}

/// The port an [`ACTIVE_PORT`] file names (its first line, ended: a file read while
/// Chrome writes it may hold part of the line), if it names one yet.
#[must_use]
pub fn active_port(text: &str) -> Option<u16> {
    text.split_once('\n')?
        .0
        .trim()
        .parse()
        .ok()
        .filter(|p| *p != 0)
}

/// The Chrome names looked up on `PATH` on Linux, in order.
pub const LINUX_CHROMES: [&str; 4] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
];

/// The Chrome to run: `CHROME` when set, else the one for this OS (the macOS
/// app path; on Linux the first of [`LINUX_CHROMES`] found on `PATH`).
///
/// # Errors
/// No Chrome found: set `CHROME`.
pub fn chrome_path() -> crate::Result<String> {
    find_chrome(
        std::env::var("CHROME").ok().as_deref(),
        std::env::consts::OS,
        std::env::var_os("PATH").as_deref(),
        |p| p.is_file(),
    )
}

/// [`chrome_path`] with its inputs given: the `CHROME` value, the OS name
/// (`std::env::consts::OS`), the `PATH` value and the file test.
///
/// # Errors
/// An override that is not a file, or no Chrome for `os`: set `CHROME`.
pub fn find_chrome(
    env: Option<&str>,
    os: &str,
    path: Option<&std::ffi::OsStr>,
    is_file: impl Fn(&Path) -> bool,
) -> crate::Result<String> {
    if let Some(exe) = env.filter(|s| !s.is_empty()) {
        if !is_file(Path::new(exe)) {
            return Err(format!("CHROME={exe} is missing").into());
        }
        return Ok(exe.to_string());
    }
    let found = match os {
        "macos" => is_file(Path::new(MAC_CHROME)).then(|| MAC_CHROME.to_string()),
        "linux" => path.and_then(|p| {
            LINUX_CHROMES
                .iter()
                .find_map(|name| {
                    std::env::split_paths(p)
                        .map(|d| d.join(name))
                        .find(|c| is_file(c.as_path()))
                })
                .map(|c| c.display().to_string())
        }),
        _ => None,
    };
    found.ok_or_else(|| {
        let looked = match os {
            "macos" => MAC_CHROME.to_string(),
            "linux" => format!("{} on PATH", LINUX_CHROMES.join(", ")),
            _ => format!("nothing (no default Chrome for {os})"),
        };
        format!("no Chrome found (looked for {looked}); set CHROME").into()
    })
}

impl Chrome {
    /// Start `argv` (its user-data dir `user_data`) with its output kept in `out`. A
    /// port file a Chrome before it left in `user_data` is removed first: it names a
    /// port that is not this Chrome's.
    ///
    /// # Errors
    /// The output file cannot be made or the process cannot start.
    pub fn launch(argv: Vec<String>, out: &Path, user_data: &Path) -> crate::Result<Self> {
        match std::fs::remove_file(user_data.join(ACTIVE_PORT)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        let fh = std::fs::File::create(out)?;
        let fh2 = fh.try_clone()?;
        let child = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .stdout(fh)
            .stderr(fh2)
            .spawn()?;
        Ok(Self {
            argv,
            out: out.to_path_buf(),
            port: 0,
            user_data: user_data.to_path_buf(),
            child: Some(child),
        })
    }

    /// Chrome's debugging port, once it listens: read from [`ACTIVE_PORT`], woken by that
    /// file's event in the user-data dir, or by Chrome's exit; `timeout` is the guard.
    ///
    /// # Errors
    /// Chrome exited, or wrote no port in `timeout`: the evidence.
    pub async fn listening(&mut self, timeout: Duration) -> crate::Result<u16> {
        if self.port != 0 {
            return Ok(self.port);
        }
        let file = self.user_data.join(ACTIVE_PORT);
        // the watch and the exit wake are up BEFORE the first read: nothing between is lost
        let w = crate::fswatch::Watch::tree(&self.user_data);
        let mut exits = crate::oslayer::ChildExits::arm();
        let deadline = Instant::now() + timeout;
        let last = "no port file yet";
        loop {
            if let Some(p) = std::fs::read_to_string(&file)
                .ok()
                .as_deref()
                .and_then(active_port)
            {
                self.port = p;
                return Ok(p);
            }
            self.check(last)?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(self
                    .evidence(
                        &format!(
                            "Chrome never opened its debugging port in {:.0} s (no {ACTIVE_PORT})",
                            timeout.as_secs_f64()
                        ),
                        Some(last),
                    )
                    .into());
            }
            tokio::select! {
                () = w.event() => {}
                () = exits.next(left) => {}
            }
        }
    }

    /// Fail at once if Chrome has exited.
    ///
    /// # Errors
    /// Chrome's exit status and the tail of its output.
    pub fn check(&mut self, last: &str) -> crate::Result<()> {
        if let Some(c) = self.child.as_mut() {
            if let Ok(Some(st)) = c.try_wait() {
                return Err(self
                    .evidence(
                        &format!(
                            "Chrome exited with status {st} before opening its debugging port"
                        ),
                        Some(last),
                    )
                    .into());
            }
        }
        Ok(())
    }

    /// `headline`, how Chrome was launched, the last poll's error, and the tail of its output.
    #[must_use]
    pub fn evidence(&self, headline: &str, last: Option<&str>) -> String {
        let tail: Vec<String> = match std::fs::read(&self.out) {
            Ok(raw) => {
                let all: Vec<String> = String::from_utf8_lossy(&raw)
                    .lines()
                    .map(str::to_string)
                    .collect();
                all[all.len().saturating_sub(TAIL)..].to_vec()
            }
            Err(e) => vec![format!("(output unreadable: {e})")],
        };
        let mut lines = vec![
            headline.to_string(),
            format!("  command: {}", self.argv.join(" ")),
        ];
        if let Some(l) = last {
            lines.push(format!("  last poll error: {l}"));
        }
        lines.push(format!(
            "  output: {} (last {} lines)",
            self.out.display(),
            tail.len()
        ));
        lines.extend(tail.iter().map(|l| format!("    {l}")));
        lines.join("\n")
    }

    /// `probe()` until it answers, at most `timeout`: once Chrome listens
    /// ([`Chrome::listening`]), then on each poll. Chrome is checked on every poll.
    ///
    /// # Errors
    /// Chrome exited, or never answered in `timeout`: the evidence.
    pub async fn wait_port<T, F, Fut>(
        &mut self,
        timeout: Duration,
        interval: Duration,
        mut probe: F,
    ) -> crate::Result<T>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = crate::Result<T>>,
    {
        let deadline = Instant::now() + timeout;
        self.listening(timeout).await?;
        let mut last = "no poll yet".to_string();
        loop {
            self.check(&last)?;
            match probe().await {
                Ok(v) => return Ok(v),
                Err(e) => last = e.to_string(),
            }
            if Instant::now() > deadline {
                self.check(&last)?;
                return Err(self
                    .evidence(
                        &format!(
                            "Chrome never opened its debugging port {} in {:.0} s",
                            self.port,
                            timeout.as_secs_f64()
                        ),
                        Some(&last),
                    )
                    .into());
            }
            // NO EVENT: the port opens with no notice to the run; a refused probe is
            // the only read of it
            tokio::time::sleep(interval).await;
        }
    }

    /// SIGTERM (a plain kill on Windows): `proc.terminate()`.
    pub fn terminate(&mut self) {
        let Some(c) = self.child.as_mut() else { return };
        #[cfg(unix)]
        {
            if let Ok(p) = libc::pid_t::try_from(c.id()) {
                // SAFETY: signalling our own child by pid.
                unsafe {
                    libc::kill(p, libc::SIGTERM);
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = c.kill();
        }
    }

    /// Wait for the process to exit, at most `secs`; kill it past that.
    pub async fn reap(&mut self, secs: u64) {
        let end = Instant::now() + Duration::from_secs(secs);
        // the exit is a SIGCHLD: the wait moves on it; `secs` is the guard before the kill
        let mut exits = crate::oslayer::ChildExits::arm();
        while let Some(c) = self.child.as_mut() {
            if matches!(c.try_wait(), Ok(Some(_))) {
                break;
            }
            let now = Instant::now();
            if now > end {
                let _ = c.kill();
                let _ = c.wait();
                break;
            }
            exits.next(end - now).await;
        }
        self.child = None;
    }

    /// Terminate, then reap (10 s, then kill).
    pub async fn stop(&mut self) {
        self.terminate();
        self.reap(10).await;
    }

    /// Whether the process is still running.
    pub fn running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        // SIGTERM, a bounded wait, then the kill
        self.terminate();
        if let Some(mut c) = self.child.take() {
            // the exit is the event: a thread blocks in `wait` and says so; 3 s is the
            // guard before the kill
            let pid = c.id();
            let (tx, rx) = std::sync::mpsc::channel();
            let waiter = std::thread::spawn(move || {
                let _ = c.wait();
                let _ = tx.send(());
            });
            if rx.recv_timeout(Duration::from_secs(3)).is_err() {
                crate::oslayer::kill_one(pid);
            }
            let _ = waiter.join();
        }
    }
}

/// The launch line every e2e Chrome shares: headless on software WebGL
/// (SwiftShader) unless `headful`, the desktop pointer, the window, the debugging
/// port Chrome picks itself (`0`: read back by [`Chrome::listening`]) and a user-data
/// dir of its own.
#[must_use]
pub fn launch_argv(
    exe: &str,
    headful: bool,
    width: u32,
    height: u32,
    user_data: &Path,
    extra: &[String],
) -> Vec<String> {
    let mut v = vec![exe.to_string()];
    if !headful {
        v.extend(
            [
                "--headless=new",
                "--use-angle=swiftshader",
                "--enable-unsafe-swiftshader",
            ]
            .map(str::to_string),
        );
    }
    v.push(DESKTOP_POINTER.to_string());
    v.push(format!("--window-size={width},{height}"));
    v.push("--remote-debugging-port=0".to_string());
    v.push(format!("--user-data-dir={}", user_data.display()));
    v.extend(["--no-first-run", "--password-store=basic"].map(str::to_string));
    v.extend(extra.iter().cloned());
    v.push("about:blank".to_string());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chrome_that_exits_fails_at_once_with_its_output() {
        let d = crate::oslayer::mkdtemp("e2e-unit-chrome-").unwrap();
        let out = d.join("c.log");
        let mut c = Chrome::launch(
            vec!["sh".into(), "-c".into(), "echo boom; exit 3".into()],
            &out,
            &d,
        )
        .unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let e = rt
            .block_on(c.wait_port(
                Duration::from_secs(5),
                Duration::from_millis(20),
                || async { Err::<(), _>("refused".into()) },
            ))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("exited with status") && e.contains("boom") && e.contains("last poll error"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_chrome_whose_port_never_answers_fails_at_the_deadline() {
        let d = crate::oslayer::mkdtemp("e2e-unit-chrome-").unwrap();
        let mut c =
            Chrome::launch(vec!["sleep".into(), "30".into()], &d.join("c.log"), &d).unwrap();
        std::fs::write(d.join(ACTIVE_PORT), "7\n/devtools/browser/x\n").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let e = rt
            .block_on(c.wait_port(
                Duration::from_millis(300),
                Duration::from_millis(50),
                || async { Err::<(), _>("nope".into()) },
            ))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("never opened its debugging port 7") && e.contains("nope"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_port_is_the_one_chrome_writes_after_launch_never_a_stale_one() {
        let d = crate::oslayer::mkdtemp("e2e-unit-chrome-").unwrap();
        // a Chrome before this one left its port behind
        std::fs::write(d.join(ACTIVE_PORT), "1111\n/devtools/browser/old\n").unwrap();
        let mut c =
            Chrome::launch(vec!["sleep".into(), "30".into()], &d.join("c.log"), &d).unwrap();
        assert!(
            !d.join(ACTIVE_PORT).exists(),
            "the stale port file is gone at launch"
        );
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let f = d.join(ACTIVE_PORT);
        let port = rt.block_on(async {
            let writer = tokio::spawn(async move {
                tokio::task::yield_now().await;
                std::fs::write(f, "4321\n/devtools/browser/new\n").unwrap();
            });
            let p = c.listening(Duration::from_secs(10)).await;
            writer.await.unwrap();
            p
        });
        assert_eq!(port.unwrap(), 4321);
        assert_eq!(c.port, 4321);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_chrome_that_writes_no_port_fails_at_the_deadline_naming_the_file() {
        let d = crate::oslayer::mkdtemp("e2e-unit-chrome-").unwrap();
        let mut c =
            Chrome::launch(vec!["sleep".into(), "30".into()], &d.join("c.log"), &d).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let e = rt
            .block_on(c.listening(Duration::from_millis(300)))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("never opened its debugging port") && e.contains(ACTIVE_PORT),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_port_file_names_its_port_on_the_first_line() {
        assert_eq!(active_port("9222\n/devtools/browser/abc\n"), Some(9222));
        assert_eq!(active_port(""), None);
        assert_eq!(active_port("0\n"), None);
        // a line still being written is no port yet
        assert_eq!(active_port("92"), None);
    }

    fn has(files: &'static [&'static str]) -> impl Fn(&Path) -> bool {
        move |p| files.iter().any(|f| Path::new(f) == p)
    }

    #[test]
    fn chrome_is_found_per_os_and_chrome_overrides() {
        let path = std::ffi::OsString::from("/opt/bin:/usr/bin");
        let p = Some(path.as_os_str());
        // CHROME wins on every OS, and must exist
        assert_eq!(
            find_chrome(
                Some("/x/chrome"),
                "linux",
                p,
                has(&["/x/chrome", "/usr/bin/google-chrome"])
            )
            .unwrap(),
            "/x/chrome"
        );
        let e = find_chrome(Some("/x/chrome"), "macos", p, has(&[MAC_CHROME]))
            .unwrap_err()
            .to_string();
        assert!(e.contains("CHROME=/x/chrome"), "{e}");
        // an empty CHROME is unset
        assert_eq!(
            find_chrome(Some(""), "macos", p, has(&[MAC_CHROME])).unwrap(),
            MAC_CHROME
        );
        // Linux: names in order, PATH dirs in order
        assert_eq!(
            find_chrome(None, "linux", p, has(&["/usr/bin/google-chrome"])).unwrap(),
            "/usr/bin/google-chrome"
        );
        assert_eq!(
            find_chrome(
                None,
                "linux",
                p,
                has(&["/usr/bin/chromium", "/opt/bin/chromium-browser"])
            )
            .unwrap(),
            "/usr/bin/chromium"
        );
        assert_eq!(
            find_chrome(
                None,
                "linux",
                p,
                has(&["/usr/bin/chromium", "/opt/bin/chromium"])
            )
            .unwrap(),
            "/opt/bin/chromium"
        );
        // Linux never takes the macOS path; nothing found names what it looked for
        let e = find_chrome(None, "linux", p, has(&[MAC_CHROME]))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("google-chrome") && e.contains("set CHROME"),
            "{e}"
        );
        assert!(find_chrome(None, "linux", None, has(&["/usr/bin/google-chrome"])).is_err());
        let e = find_chrome(None, "windows", p, has(&[]))
            .unwrap_err()
            .to_string();
        assert!(e.contains("windows") && e.contains("set CHROME"), "{e}");
    }

    #[test]
    fn the_launch_line_is_headless_desktop() {
        let v = launch_argv("chrome", false, 1500, 950, Path::new("/u"), &["--x".into()]);
        assert_eq!(v[1], "--headless=new");
        assert!(
            v.contains(&DESKTOP_POINTER.to_string())
                && v.contains(&"--window-size=1500,950".to_string())
                && v.contains(&"--remote-debugging-port=0".to_string())
        );
        assert_eq!(v.last().unwrap(), "about:blank");
        assert!(launch_argv("c", true, 1, 1, Path::new("/u"), &[])
            .iter()
            .all(|a| a != "--headless=new"));
    }
}
