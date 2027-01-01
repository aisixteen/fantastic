//! A SECOND TERMINAL ATTACHED TO A RUNNING KERNEL (#1318, #1328), through the real binary, each
//! in a terminal of its own: two quick Ctrl-C there end that client alone, with its goodbye; the
//! kernel runs on and takes the next client.
#![cfg(unix)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

/// `fantastic` in a terminal of its own.
struct Term {
    child: Box<dyn Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    /// everything the program wrote to its terminal
    out: Arc<Mutex<Vec<u8>>>,
    _master: Box<dyn MasterPty + Send>,
}

impl Term {
    fn open(t: &Path) -> Self {
        let pty = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a terminal");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_fantastic"));
        cmd.cwd(t.join("w"));
        cmd.env("FANTASTIC_HOME", t.join("home"));
        cmd.env("TERM", "xterm-256color");
        let child = pty.slave.spawn_command(cmd).expect("fantastic starts");
        drop(pty.slave);
        let mut screen = pty.master.try_clone_reader().expect("its output");
        let out: Arc<Mutex<Vec<u8>>> = Arc::default();
        let kept = Arc::clone(&out);
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n @ 1..) = screen.read(&mut buf) {
                kept.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        Self {
            child,
            keys: pty.master.take_writer().expect("its keys"),
            out,
            _master: pty.master,
        }
    }

    fn said(&self, what: &str) -> bool {
        String::from_utf8_lossy(&self.out.lock().unwrap()).contains(what)
    }

    fn runs(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    fn two_ctrl_c(&mut self) {
        self.keys.write_all(b"\x03\x03").unwrap();
        self.keys.flush().unwrap();
    }

    /// Wait until `ready`; a panic shows what the terminal holds.
    fn until(&mut self, what: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !ready(self) {
            if Instant::now() > end {
                let _ = self.child.kill();
                let out = String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned();
                panic!("{what} never came: {out:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!("fc-attached-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for sub in ["home", "w"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
    }
    // the real path: a channel's name is made from it, and macOS's temp folder is a link
    d.canonicalize().unwrap()
}

#[test]
fn two_quick_ctrl_c_end_the_attached_client_and_the_kernel_takes_the_next_one() {
    const ATTACHED: &str = "thin client";
    let t = scratch();
    let at = fantastic_tui::local::address(&t.join("w/.fantastic/cli"), fantastic_tui::local::TUI);
    let mut owner = Term::open(&t);
    owner.until("the kernel's channel", |_| at.exists());

    let mut client = Term::open(&t);
    client.until("the first client's view", |c| c.said(ATTACHED));
    client.two_ctrl_c();
    client.until("the first client's end", |c| !c.runs());
    client.until("its goodbye", |c| {
        c.said("detached; the kernel keeps running")
    });
    assert!(owner.runs(), "a client's Ctrl-C ended the kernel");

    let mut next = Term::open(&t);
    next.until("the next client's view", |c| c.said(ATTACHED));
    // in the kernel's own terminal the same keys stop it, and its client with it
    owner.two_ctrl_c();
    owner.until("the kernel's end", |o| !o.runs());
    next.until("the next client's end", |c| !c.runs());
    let left = t.join("w/.fantastic/lock.yaml").exists();
    let _ = std::fs::remove_dir_all(&t);
    assert!(!left, "the lock file stayed: no clean stop");
}
