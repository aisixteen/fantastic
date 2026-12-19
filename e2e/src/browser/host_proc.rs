//! A PROCESS THE PROBE SPAWNED AS A GROUP LEADER (#779 wave 5b): polled, timed, stopped,
//! never leaked. One guard for every host a probe starts itself: `fantastic canvas` from
//! [`Rig::launch`], `--headless`, the CLI senders. It sits on `tokio::process` with
//! `kill_on_drop`; dropping it signals the whole group and waits for nothing.

use crate::oslayer;
use std::time::Duration;
use tokio::process::{Child, Command};

/// A spawned group leader.
pub struct Proc {
    child: Child,
    gone: bool,
}

impl Proc {
    /// Spawn `cmd` as a group leader that dies with this guard.
    ///
    /// # Errors
    /// The spawn failed.
    pub fn spawn(cmd: &mut Command) -> crate::Result<Self> {
        oslayer::group_tokio(cmd);
        cmd.kill_on_drop(true);
        Ok(Self {
            child: cmd.spawn()?,
            gone: false,
        })
    }

    /// The pid.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id().unwrap_or(0)
    }

    /// Its exit code once it has exited (a signal as a negative number), else `None`.
    pub fn exited(&mut self) -> Option<i32> {
        if self.gone {
            return Some(0);
        }
        match self.child.try_wait() {
            Ok(Some(st)) => {
                self.gone = true;
                Some(crate::mcp::client::exit_code(st))
            }
            _ => None,
        }
    }

    /// Wait up to `secs` for it to exit: its code, or `None`.
    pub async fn wait(&mut self, secs: f64) -> Option<i32> {
        if let Some(c) = self.exited() {
            return Some(c);
        }
        // the exit is the event: the runtime's own wait on the child; `secs` is the guard
        match tokio::time::timeout(Duration::from_secs_f64(secs), self.child.wait()).await {
            Ok(Ok(st)) => {
                self.gone = true;
                Some(crate::mcp::client::exit_code(st))
            }
            _ => self.exited(),
        }
    }

    /// Resume when it exits: its code. The runtime's own wait on the child is the event.
    pub async fn exit(&mut self) -> i32 {
        if let Some(c) = self.exited() {
            return c;
        }
        match self.child.wait().await {
            Ok(st) => {
                self.gone = true;
                crate::mcp::client::exit_code(st)
            }
            Err(_) => -1,
        }
    }

    /// Ask this one process to stop (its SIGTERM).
    pub fn term(&self) {
        oslayer::stop_one(self.pid());
    }

    /// Stop the whole group and wait for it, 30 s, then kill it.
    pub async fn stop(&mut self) {
        if self.exited().is_some() {
            return;
        }
        oslayer::stop_group(self.pid());
        if self.wait(30.0).await.is_none() {
            oslayer::kill_group(self.pid());
            let _ = self.child.wait().await;
            self.gone = true;
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        // the group goes at once; `kill_on_drop` and the runtime reap the leader
        if !self.gone && matches!(self.child.try_wait(), Ok(None)) {
            oslayer::kill_group(self.pid());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_dropped_proc_takes_its_group_with_it() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & sleep 30; wait"]);
        let p = Proc::spawn(&mut cmd).unwrap();
        let pid = p.pid();
        assert!(oslayer::pid_alive(pid));
        drop(p);
        for _ in 0..100 {
            if !oslayer::pid_alive(pid) {
                return;
            }
            // NO EVENT: the dropped guard's leader is reaped by the runtime, not by this test
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the group leader outlived its guard");
    }

    #[tokio::test]
    async fn a_stopped_proc_reports_its_exit() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let mut p = Proc::spawn(&mut cmd).unwrap();
        assert!(p.exited().is_none());
        p.stop().await;
        assert!(p.exited().is_some());
    }
}
