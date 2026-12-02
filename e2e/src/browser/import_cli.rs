//! `fantastic import` driven the way a person runs it (E132, #779 wave 5b): with no
//! terminal on any end, or on a pseudo-terminal answering its `approve? [y/N]`.
//!
//! * [`cli`] / [`Cli`] — the plain run and what it printed;
//! * [`ids_in`] — the ids of its `imported N: …` line;
//! * [`on_terminal`] — the run on a pseudo-terminal.

use super::rig::Rig;
use regex::Regex;
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What `fantastic import …` printed and how it ended.
#[derive(Debug, Clone)]
pub struct Cli {
    /// Exit code (`-1` when killed by a signal).
    pub code: i32,
    /// Its stdout.
    pub stdout: String,
    /// Its stderr.
    pub stderr: String,
}

impl Cli {
    /// `[code, stdout, stderr]` as the Python probe logs it.
    #[must_use]
    pub fn info(&self) -> Value {
        json!([self.code, self.stdout, self.stderr])
    }
}

/// `fantastic import …` with no terminal on any end, in `cwd` (the project by default).
///
/// # Errors
/// It could not start, or ran past 60 s.
pub async fn cli(rig: &Rig, args: &[&str], cwd: Option<&Path>) -> crate::Result<Cli> {
    let mut cmd = tokio::process::Command::new(&rig.binary);
    cmd.arg("import").args(args).current_dir(cwd.unwrap_or(&rig.proj)).envs(rig.env()).stdin(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output()).await.map_err(|_| "fantastic import: no end in 60 s")??;
    Ok(Cli { code: out.status.code().unwrap_or(-1), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() })
}

/// The ids of an `imported N: a, b, c` line.
#[must_use]
pub fn ids_in(stdout: &str) -> Vec<String> {
    let re = Regex::new(r"(?m)^imported \d+: (.+)$").expect("a fixed pattern");
    re.captures(stdout).map(|m| m[1].split(',').map(|x| x.trim().to_string()).collect()).unwrap_or_default()
}

/// `fantastic import …` on a pseudo-terminal: wait for `approve? [y/N]`, type `answer`.
/// Returns (exit code, everything it printed, whether it asked).
///
/// # Errors
/// No pseudo-terminal, or the spawn failed.
#[cfg(unix)]
pub async fn on_terminal(rig: &Rig, answer: &str, args: &[&str]) -> crate::Result<(i32, String, bool)> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: plain libc calls on descriptors this function owns.
    let (master, slave) = unsafe {
        let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        if m < 0 || libc::grantpt(m) != 0 || libc::unlockpt(m) != 0 {
            return Err("no pseudo-terminal".into());
        }
        let name = libc::ptsname(m);
        if name.is_null() {
            return Err("no pseudo-terminal name".into());
        }
        let s = libc::open(name, libc::O_RDWR | libc::O_NOCTTY);
        if s < 0 {
            return Err("the pseudo-terminal's other end would not open".into());
        }
        let fl = libc::fcntl(m, libc::F_GETFL);
        libc::fcntl(m, libc::F_SETFL, fl | libc::O_NONBLOCK);
        (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s))
    };
    let mut cmd = Command::new(&rig.binary);
    cmd.arg("import").args(args).current_dir(&rig.proj).envs(rig.env());
    cmd.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave.try_clone()?));
    let mut child = cmd.spawn()?;
    drop(cmd);
    drop(slave); // the child holds the only other end
    let (mut out, mut asked, mut sent) = (Vec::<u8>::new(), false, false);
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        let mut buf = [0u8; 4096];
        // SAFETY: `buf` is a live 4096-byte buffer.
        let n = unsafe { libc::read(master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        let ready = n > 0;
        if n > 0 {
            out.extend_from_slice(&buf[..n as usize]);
        } else if n == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN) {
            break; // the child closed its end
        }
        if !sent && String::from_utf8_lossy(&out).contains("approve? [y/N]") {
            asked = true;
            let line = format!("{answer}\n");
            // SAFETY: `line` is a live buffer.
            unsafe { libc::write(master.as_raw_fd(), line.as_ptr().cast(), line.len()) };
            sent = true;
        }
        if !ready {
            if child.try_wait()?.is_some() {
                break;
            }
            // NO EVENT: the pty has nothing to read yet; its next bytes or the exit are
            // read on this grain
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    let wait_end = Instant::now() + Duration::from_secs(30);
    // the exit is a SIGCHLD: the wait moves on it; 30 s is the guard before the kill
    let mut exits = crate::oslayer::ChildExits::arm();
    let code = loop {
        if let Some(st) = child.try_wait()? {
            break st.code().unwrap_or(-1);
        }
        let now = Instant::now();
        if now > wait_end {
            let _ = child.kill();
            let _ = child.wait();
            break -9;
        }
        exits.next(wait_end - now).await;
    };
    Ok((code, String::from_utf8_lossy(&out).into_owned(), asked))
}

/// There is no pseudo-terminal off POSIX; the probe skips the check there.
///
/// # Errors
/// Always.
#[cfg(not(unix))]
pub async fn on_terminal(_rig: &Rig, _answer: &str, _args: &[&str]) -> crate::Result<(i32, String, bool)> {
    Err("a pseudo-terminal needs a POSIX system".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ids_of_an_imported_line_are_split_and_trimmed() {
        assert_eq!(ids_in("x\nimported 3: squad_1, lead_1,scout_1\n"), vec!["squad_1", "lead_1", "scout_1"]);
        assert!(ids_in("would create 3 agents:").is_empty());
        assert!(ids_in("an imported 3: a").is_empty());
    }

    #[test]
    fn a_cli_line_is_code_then_the_two_streams() {
        let c = Cli { code: 2, stdout: "o".into(), stderr: "e".into() };
        assert_eq!(c.info(), json!([2, "o", "e"]));
    }
}
