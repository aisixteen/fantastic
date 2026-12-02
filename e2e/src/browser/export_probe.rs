//! Pieces the export/import and headless probes share (#779 wave 5b): a recorded project
//! served by `fantastic --headless`, a call on one of its web legs (E138, E139), and the
//! "nothing was created" read of an import's landing folder (E125, E129).
//!
//! The headless host is the probe's own child (the rig's `stop` only knows the `canvas` host
//! it started): [`Headless`] kills its whole group when stopped or dropped.

use super::canvas::{call_on, tail_of};
use super::host_proc::Proc;
use super::rig::{http_get, Rig};
use crate::oslayer;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// The marker line the log gets before the headless run: what follows is that run's output.
pub const MARK: &str = "=== headless";

/// One `fantastic --headless` host over the rig's project.
pub struct Headless {
    proc: Proc,
}

impl Headless {
    /// Mark the log, start `--headless` in the project, and wait (30 s) until the canvas page
    /// answers 200 on the rig's port. Returns the host with the last `(status, body)` read.
    ///
    /// # Errors
    /// The host exited first, or the log cannot be written.
    pub async fn serve(rig: &Rig) -> crate::Result<(Self, u16, String)> {
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&rig.log)?;
            writeln!(f, "\n{MARK}")?;
        }
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&rig.log)?;
        let err = out.try_clone()?;
        let mut cmd = Command::new(&rig.binary);
        cmd.arg("--headless").current_dir(&rig.proj).envs(rig.env()).stdin(Stdio::null()).stdout(out).stderr(err);
        let mut host = Self { proc: Proc::spawn(&mut cmd)? };
        let (mut status, mut body) = (0, String::new());
        for _ in 0..150 {
            if let Some(code) = host.proc.exited() {
                return Err(format!("headless exited {code}: {}", tail_of(&oslayer::read_lossy(&rig.log), 800)).into());
            }
            (status, body) = http_get(&format!("http://127.0.0.1:{}/canvas_page/file/index.html", rig.port), 5.0).await;
            if status == 200 {
                break;
            }
            // NO EVENT: the headless host serves its page with no notice to the run; a refused GET is the only read
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Ok((host, status, body))
    }

    /// Stop the host's whole group (30 s, then a kill).
    pub async fn stop(&mut self) {
        self.proc.stop().await;
    }
}

/// A folder that is missing or empty: an import that was refused made nothing under it.
#[must_use]
pub fn nothing_in(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).map_or(true, |mut d| d.next().is_none())
}

/// What the headless run printed: the log after the last [`MARK`].
#[must_use]
pub fn after_mark(log: &str) -> &str {
    log.rsplit(MARK).next().unwrap_or("")
}

/// A call on the socket at `path`, the answer to THIS frame's id (the `reply` is the ack, the
/// answer is the settle after it).
///
/// # Errors
/// The socket refused, closed, or gave no answer in 10 s.
pub async fn leg_call(port: u16, path: &str, target: &str, payload: Value) -> crate::Result<Value> {
    let frame = json!({"type": "call", "target": target, "payload": payload, "id": crate::ws::token("leg-call")});
    call_on(port, path, frame, Some(&format!("http://127.0.0.1:{port}")), Duration::from_secs(10)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_follows_the_last_mark_is_the_headless_run() {
        assert_eq!(after_mark("boot\n=== headless\nserving\n"), "\nserving\n");
        assert_eq!(after_mark("no mark"), "no mark");
    }

    #[test]
    fn a_missing_or_empty_folder_holds_nothing() {
        let d = crate::oslayer::mkdtemp("e2e-unit-nothing-").unwrap();
        assert!(nothing_in(&d.join("absent")) && nothing_in(&d));
        std::fs::write(d.join("f"), "x").unwrap();
        assert!(!nothing_in(&d));
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_closed_port_is_an_error_not_a_hang() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert!(leg_call(port, "/x/ws", "x", json!({"type": "reflect"})).await.is_err());
    }
}
