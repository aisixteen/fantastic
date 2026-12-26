//! The Unix side of [`crate::sys`]: descriptors, the controlling terminal,
//! signals, the user's shell and the process table.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};

/// The controlling terminal the TUI draws on.
pub(crate) const TTY: &str = "/dev/tty";
/// The sink that discards everything written to it.
pub(crate) const NULL_DEVICE: &str = "/dev/null";

/// The controlling terminal, opened read-write to draw the TUI on.
pub(crate) fn open_tty() -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open(TTY)
}

/// Point stdout and stderr at `file`. The File may drop afterwards; the two
/// descriptors are independent duplicates.
pub(crate) fn redirect_stdio_to(file: &File) -> io::Result<()> {
    let fd = file.as_raw_fd();
    // SAFETY: `fd` is open for the life of this call, and 1/2 are valid targets.
    // dup2 closes the old descriptor atomically, so no write can slip between.
    unsafe {
        if libc::dup2(fd, 1) < 0 || libc::dup2(fd, 2) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// A File of its own on what stdout is now — kept before stdout is redirected.
pub(crate) fn dup_stdout() -> io::Result<File> {
    dup(1)
}

/// A File of its own on what stderr is now — kept before stderr is redirected.
pub(crate) fn dup_stderr() -> io::Result<File> {
    dup(2)
}

fn dup(fd: i32) -> io::Result<File> {
    // SAFETY: plain descriptor duplication of a descriptor open at process start.
    let d = unsafe { libc::dup(fd) };
    if d < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `d` was just duplicated and is owned by this File from here on.
    Ok(unsafe { File::from_raw_fd(d) })
}

/// What [`terminate`] answers: each SIGTERM, from `recv`.
pub(crate) type Terminate = tokio::signal::unix::Signal;
/// What [`interrupt`] answers: each SIGINT, from `recv`.
pub(crate) type Interrupt = tokio::signal::unix::Signal;

/// The termination request (SIGTERM).
pub(crate) fn terminate() -> io::Result<Terminate> {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
}

/// The interrupt (SIGINT).
pub(crate) fn interrupt() -> io::Result<Interrupt> {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
}

/// The hangup (SIGHUP): the terminal this process runs in is gone.
pub(crate) struct Hangup(Option<tokio::signal::unix::Signal>);

impl Hangup {
    /// The next hangup; never, when hangups were ignored as the process started.
    pub(crate) async fn recv(&mut self) {
        match &mut self.0 {
            Some(s) => {
                s.recv().await;
            }
            None => std::future::pending().await,
        }
    }
}

/// The hangup. One that is IGNORED already (`nohup`) stays ignored: whoever started this
/// process asked that it outlive its terminal.
pub(crate) fn hangup() -> io::Result<Hangup> {
    // SAFETY: a null new action only reads the current one into `now`, a plain C struct.
    let ignored = unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut now) == 0
            && now.sa_sigaction == libc::SIG_IGN
    };
    if ignored {
        return Ok(Hangup(None));
    }
    let kind = tokio::signal::unix::SignalKind::hangup();
    tokio::signal::unix::signal(kind).map(|s| Hangup(Some(s)))
}

/// `fantastic __ctrl_break <pid>`: the stop helper exists on Windows only.
pub(crate) fn ctrl_break_main(_argv: &[String]) -> ! {
    eprintln!("fantastic: ctrl-break: Windows only");
    std::process::exit(2)
}

/// `READY=1` to systemd (`sd_notify(3)`), when `NOTIFY_SOCKET` names its socket
/// (a `Type=notify` unit): one datagram to a path (`/…`) or, on Linux, the
/// abstract namespace (`@…`). Unset: nothing. A failed send is said on stderr,
/// and systemd's start timeout fails the unit.
pub(crate) fn notify_ready() {
    let Some(addr) = std::env::var_os("NOTIFY_SOCKET").filter(|v| !v.is_empty()) else {
        return;
    };
    if let Err(e) = notify_to(&addr) {
        eprintln!("fantastic: NOTIFY_SOCKET: {e}");
    }
}

#[cfg(target_os = "linux")]
fn notify_to(addr: &std::ffi::OsStr) -> io::Result<()> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    let bytes = addr.as_bytes();
    let to = match bytes.first() {
        Some(b'/') => SocketAddr::from_pathname(addr)?,
        Some(b'@') => SocketAddr::from_abstract_name(&bytes[1..])?,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "neither a path nor an abstract address",
            ))
        }
    };
    UnixDatagram::unbound()?.send_to_addr(b"READY=1", &to)?;
    Ok(())
}

/// Only systemd sets `NOTIFY_SOCKET`: another Unix has nothing to tell.
#[cfg(not(target_os = "linux"))]
fn notify_to(_addr: &std::ffi::OsStr) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod notify_tests {
    use super::*;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    use std::sync::Mutex;
    use std::time::Duration;

    /// `NOTIFY_SOCKET` is the process's: the tests take turns.
    static ENV: Mutex<()> = Mutex::new(());

    fn heard(sock: &UnixDatagram) -> Option<String> {
        sock.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut buf = [0u8; 64];
        sock.recv(&mut buf)
            .ok()
            .map(|n| String::from_utf8_lossy(&buf[..n]).into_owned())
    }

    #[test]
    fn notify_ready_sends_ready_to_a_bound_datagram() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        // a path
        let dir = std::env::temp_dir().join(format!("fantastic_notify_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notify");
        let sock = UnixDatagram::bind(&path).unwrap();
        std::env::set_var("NOTIFY_SOCKET", &path);
        notify_ready();
        assert_eq!(heard(&sock).as_deref(), Some("READY=1"));
        // the abstract namespace
        let name = format!("fantastic-notify-{}", std::process::id());
        let abs =
            UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(name.as_bytes()).unwrap())
                .unwrap();
        std::env::set_var("NOTIFY_SOCKET", format!("@{name}"));
        notify_ready();
        assert_eq!(heard(&abs).as_deref(), Some("READY=1"));
        // unset sends nothing
        std::env::remove_var("NOTIFY_SOCKET");
        notify_ready();
        assert_eq!(heard(&sock), None);
        assert_eq!(heard(&abs), None);
        // a socket nobody listens on is an error, said, not a panic
        assert!(notify_to(std::ffi::OsStr::new("/nonexistent/fantastic/notify")).is_err());
        assert!(notify_to(std::ffi::OsStr::new("relative")).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// The copy kept of stdout before it is redirected is a file of its own: it still writes
    /// to the same place once the descriptor it was made from is closed.
    #[test]
    fn a_duplicate_outlives_the_descriptor_it_was_made_from() {
        let p = std::env::temp_dir().join(format!("fc-dup-{}", std::process::id()));
        let first = File::create(&p).unwrap();
        let mut copy = dup(first.as_raw_fd()).unwrap();
        assert_ne!(copy.as_raw_fd(), first.as_raw_fd());
        drop(first);
        copy.write_all(b"after").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "after");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_descriptor_that_is_not_open_is_refused() {
        let e = dup(-1).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EBADF), "{e}");
    }
}
