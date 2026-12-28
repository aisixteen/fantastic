//! THE LOCAL CHANNELS (MCP, the shared terminal view): a channel only this user
//! can open, named by its state folder and its name.
//!
//! - **Unix:** a Unix socket `fantastic-<hash>-<name>`, mode `0o600`, in this user's
//!   own folder `/tmp/fantastic-<uid>` (mode `0o700`, its owner checked). A short folder
//!   keeps every state path within a socket address's length. Only this user can
//!   connect; no token, no port.
//! - **Windows:** a named pipe `\\.\pipe\fantastic-<hash>-<name>` whose security
//!   descriptor grants its owner alone, refusing remote clients.
//!
//! `<hash>` is FNV-1a of the state folder's canonical path, lowercased: the kernel
//! and every client of the same state folder name the same channel. No environment
//! variable is read: a kernel started by a service or cron and a client in a login
//! shell have different ones, and a login's runtime folder goes away with it.
//!
//! A socket file whose listener is gone is STALE: `bind` replaces it, and
//! `connect` says so. Closing removes the socket file. The file appears already
//! listening (bound under another name, then linked to its own): who waits for it can connect.

use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};

/// The MCP channel's name.
pub const MCP: &str = "mcp.sock";
/// The shared terminal view's channel name.
pub const TUI: &str = "tui.sock";

/// Anything a channel connection is: bytes both ways.
trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// One connection on a local channel, either end.
pub(crate) struct Stream(Box<dyn Duplex>);

impl Stream {
    /// Its read and write halves.
    pub(crate) fn into_split(self) -> (ReadHalf<Stream>, WriteHalf<Stream>) {
        tokio::io::split(self)
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_shutdown(cx)
    }
}

/// Where the channel `name` of `cli` (`<state>/cli`) lives: its socket file (Unix) or
/// its pipe name (Windows).
pub fn address(cli: &Path, name: &str) -> PathBuf {
    sys::address(cli, name)
}

/// The channel's file name: `fantastic-<hash of the state folder>-<name>`.
fn channel_name(cli: &Path, name: &str) -> String {
    let state = cli.parent().unwrap_or(cli);
    let canonical = std::fs::canonicalize(state).unwrap_or_else(|_| state.to_path_buf());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in canonical.to_string_lossy().to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("fantastic-{h:016x}-{name}")
}

/// Serve the channel `name` in `cli`; a stale socket file is replaced, a live one
/// (another process serves it) refuses.
pub(crate) fn bind(cli: &Path, name: &str) -> io::Result<Listener> {
    sys::bind(cli, name)
}

/// Connect to the channel `name` in `cli`. A socket file with no listener is
/// reported stale.
pub(crate) async fn connect(cli: &Path, name: &str) -> io::Result<Stream> {
    sys::connect(cli, name).await
}

/// Close a channel: remove its socket file.
pub(crate) fn close(cli: &Path, name: &str) {
    sys::close(cli, name);
}

pub(crate) use sys::Listener;

#[cfg(unix)]
mod sys {
    use super::{channel_name, Duplex, Stream};
    use std::io;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use tokio::net::{UnixListener, UnixStream};

    /// This user's own folder for channels, the same in every environment.
    fn folder() -> PathBuf {
        // SAFETY: getuid has no preconditions and cannot fail
        let uid = unsafe { libc::getuid() };
        PathBuf::from(format!("/tmp/fantastic-{uid}"))
    }

    /// Make this user's folder (mode `0o700`), refusing one another user owns or
    /// others may enter.
    fn own_folder() -> io::Result<PathBuf> {
        let dir = folder();
        match std::fs::create_dir(&dir) {
            Ok(()) => std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", dir.display()))),
        }
        let m = std::fs::symlink_metadata(&dir)?;
        // SAFETY: getuid has no preconditions and cannot fail
        let uid = unsafe { libc::getuid() };
        if !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} is not this user's own folder (mode 0700)",
                    dir.display()
                ),
            ));
        }
        Ok(dir)
    }

    pub(crate) fn address(cli: &Path, name: &str) -> PathBuf {
        folder().join(channel_name(cli, name))
    }

    /// The listener: a user-only Unix socket.
    pub(crate) struct Listener {
        unix: UnixListener,
    }

    impl Listener {
        /// The next connection.
        pub(crate) async fn accept(&self) -> io::Result<Stream> {
            let (s, _) = self.unix.accept().await?;
            Ok(Stream(Box::new(s) as Box<dyn Duplex>))
        }

        /// The path the socket was bound under.
        #[cfg(test)]
        pub(crate) fn bound_at(&self) -> Option<PathBuf> {
            let at = self.unix.local_addr().ok()?;
            at.as_pathname().map(Path::to_path_buf)
        }
    }

    pub(crate) fn bind(cli: &Path, name: &str) -> io::Result<Listener> {
        let path = own_folder()?.join(channel_name(cli, name));
        if std::fs::symlink_metadata(&path).is_ok() {
            if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("{} is served by a running process", path.display()),
                ));
            }
            // stale: its listener is gone
            std::fs::remove_file(&path)?;
        }
        Ok(Listener {
            unix: name_listening(&path)?,
        })
    }

    /// A socket listening at `path`, a name already there refused (`AddrInUse`).
    pub(crate) fn name_listening(path: &Path) -> io::Result<UnixListener> {
        // THE FILE APPEARS LISTENING: the socket is bound, and made this user's alone, under a
        // name no client looks for, then given the channel's name (a hard link, which a name
        // already taken refuses as `bind(2)` does: of two processes starting at once one
        // serves). `bind(2)` makes the file and `listen(2)` comes after it: a client the
        // file's arrival wakes between the two is refused, which reads as a stale channel.
        let mut unborn = path.as_os_str().to_owned();
        unborn.push(format!(".{}", std::process::id()));
        let unborn = PathBuf::from(unborn);
        let _ = std::fs::remove_file(&unborn);
        let unix = UnixListener::bind(&unborn)
            .and_then(|unix| {
                std::fs::set_permissions(&unborn, std::fs::Permissions::from_mode(0o600))?;
                std::fs::hard_link(&unborn, path).map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => io::Error::new(io::ErrorKind::AddrInUse, e),
                    _ => e,
                })?;
                Ok(unix)
            })
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())));
        let _ = std::fs::remove_file(&unborn);
        unix
    }

    pub(crate) async fn connect(cli: &Path, name: &str) -> io::Result<Stream> {
        // the folder's owner is checked here too: `/tmp` is everyone's, and what a client
        // sends (a key) must reach this user's kernel alone
        let path = own_folder()?.join(channel_name(cli, name));
        match UnixStream::connect(&path).await {
            Ok(s) => Ok(Stream(Box::new(s) as Box<dyn Duplex>)),
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("stale: nothing listens on {}", path.display()),
            )),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn close(cli: &Path, name: &str) {
        let _ = std::fs::remove_file(address(cli, name));
    }
}

#[cfg(windows)]
mod sys {
    use super::{channel_name, Duplex, Stream};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_PIPE_BUSY};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    /// The owner alone, full access; no inherited entries.
    const OWNER_ONLY: &str = "D:P(A;;GA;;;OW)";

    /// The pipe name: the channel's name under the pipe namespace.
    pub(crate) fn address(cli: &Path, name: &str) -> PathBuf {
        PathBuf::from(format!(r"\\.\pipe\{}", channel_name(cli, name)))
    }

    /// A pipe instance that only its owner may open.
    fn instance(addr: &Path, first: bool) -> io::Result<NamedPipeServer> {
        let sddl: Vec<u16> = OWNER_ONLY
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: a NUL-terminated SDDL string and an out pointer the call fills
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        // SAFETY: `sa` and the descriptor it points at live through the call
        let made = unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(
                    addr,
                    (&mut sa as *mut SECURITY_ATTRIBUTES).cast(),
                )
        };
        // SAFETY: the descriptor was allocated by the conversion above
        unsafe { LocalFree(sd) };
        made
    }

    /// The listener: the next pipe instance, waiting for its client.
    pub(crate) struct Listener {
        addr: PathBuf,
        next: tokio::sync::Mutex<NamedPipeServer>,
    }

    impl Listener {
        /// The next connection; a fresh instance takes its place.
        pub(crate) async fn accept(&self) -> io::Result<Stream> {
            let mut next = self.next.lock().await;
            next.connect().await?;
            let fresh = instance(&self.addr, false)?;
            let connected = std::mem::replace(&mut *next, fresh);
            Ok(Stream(Box::new(connected) as Box<dyn Duplex>))
        }
    }

    pub(crate) fn bind(cli: &Path, name: &str) -> io::Result<Listener> {
        let addr = address(cli, name);
        let first = instance(&addr, true)?;
        Ok(Listener {
            addr,
            next: tokio::sync::Mutex::new(first),
        })
    }

    pub(crate) async fn connect(cli: &Path, name: &str) -> io::Result<Stream> {
        let addr = address(cli, name);
        loop {
            match ClientOptions::new().open(&addr) {
                Ok(c) => return Ok(Stream(Box::new(c) as Box<dyn Duplex>)),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("stale: nothing listens on {}", addr.display()),
                    ));
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub(crate) fn close(_cli: &Path, _name: &str) {}
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fc-local-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_connection_round_trips() {
        let cli = scratch("good").join("cli");
        rt().block_on(async {
            let l = bind(&cli, "x.sock").unwrap();
            let c = connect(&cli, "x.sock").await.unwrap();
            let s = l.accept().await.unwrap();
            let (mut cr, mut cw) = c.into_split();
            let (mut sr, mut sw) = s.into_split();
            cw.write_all(b"ping").await.unwrap();
            let mut got = [0u8; 4];
            sr.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"ping");
            sw.write_all(b"pong").await.unwrap();
            cr.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"pong");
        });
        close(&cli, "x.sock");
        assert!(!address(&cli, "x.sock").exists());
    }

    /// Only this user may open it: the socket is `0o600` and its folder `0o700`, so
    /// another user's connect is refused by the file system.
    #[test]
    fn the_socket_and_its_folder_are_this_users_alone() {
        let cli = scratch("mode").join("cli");
        rt().block_on(async {
            let _l = bind(&cli, "x.sock").unwrap();
            let at = address(&cli, "x.sock");
            assert_eq!(mode(&at), 0o600);
            assert_eq!(mode(at.parent().unwrap()), 0o700);
        });
        close(&cli, "x.sock");
    }

    /// A state folder of any length has a channel: its address is short.
    #[test]
    fn a_deep_state_folder_still_binds() {
        let deep = scratch("deep")
            .join("d".repeat(90))
            .join("e".repeat(90))
            .join("state");
        std::fs::create_dir_all(&deep).unwrap();
        let cli = deep.join("cli");
        rt().block_on(async {
            let l = bind(&cli, "x.sock").unwrap();
            let _c = connect(&cli, "x.sock").await.unwrap();
            let _s = l.accept().await.unwrap();
        });
        close(&cli, "x.sock");
    }

    /// The channel's file is never there before it listens: the socket is bound under another
    /// name and then given the channel's. (Bound under the channel's own name, the file is
    /// there between `bind(2)` and `listen(2)`, and a client that waits for the file is woken
    /// by it and refused: a start under load read as "Connection refused", team #488.)
    #[test]
    fn the_channel_file_appears_listening() {
        let cli = scratch("born").join("cli");
        rt().block_on(async {
            let l = bind(&cli, "x.sock").unwrap();
            let at = address(&cli, "x.sock");
            let bound = l.bound_at().expect("a path");
            assert_ne!(bound, at, "bound under the name clients wait for");
            assert_eq!(bound.parent(), at.parent(), "a link within one folder");
            assert!(!bound.exists(), "the other name is gone");
            assert_eq!(mode(&at), 0o600);
            let _c = connect(&cli, "x.sock").await.unwrap();
            let _s = l.accept().await.unwrap();
            // the name is taken as `bind(2)` takes it: a second socket is not put over it
            let e = sys::name_listening(&at).expect_err("the name is taken");
            assert_eq!(e.kind(), std::io::ErrorKind::AddrInUse, "{e}");
            assert!(
                connect(&cli, "x.sock").await.is_ok(),
                "the first one still serves"
            );
        });
        close(&cli, "x.sock");
        assert!(!address(&cli, "x.sock").exists());
    }

    #[test]
    fn a_stale_socket_is_reported_and_replaced() {
        let cli = scratch("stale").join("cli");
        rt().block_on(async {
            let l = bind(&cli, "x.sock").unwrap();
            drop(l);
            assert!(
                address(&cli, "x.sock").exists(),
                "the file outlives its listener"
            );
            let e = connect(&cli, "x.sock")
                .await
                .err()
                .expect("nothing listens");
            assert!(e.to_string().contains("stale"), "{e}");
            let l = bind(&cli, "x.sock").expect("a stale file is replaced");
            let c = connect(&cli, "x.sock").await;
            assert!(c.is_ok());
            let _s = l.accept().await.unwrap();
        });
    }

    /// The kernel and a client of one state folder may run in different environments (a
    /// service, cron, another login): the address is the same in each.
    #[test]
    fn a_client_of_another_environment_reaches_the_channel() {
        let d = scratch("env");
        let cli = d.join("cli");
        let had = std::env::var_os("XDG_RUNTIME_DIR");
        rt().block_on(async {
            std::env::remove_var("XDG_RUNTIME_DIR");
            let _l = bind(&cli, "x.sock").unwrap();
            std::env::set_var("XDG_RUNTIME_DIR", &d);
            let c = connect(&cli, "x.sock").await;
            match had {
                Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
                None => std::env::remove_var("XDG_RUNTIME_DIR"),
            }
            assert!(c.is_ok(), "{:?}", c.err());
        });
        close(&cli, "x.sock");
    }

    #[test]
    fn a_live_socket_is_not_taken_over() {
        let cli = scratch("live").join("cli");
        rt().block_on(async {
            let _l = bind(&cli, "x.sock").unwrap();
            let e = bind(&cli, "x.sock")
                .err()
                .expect("another process serves it");
            assert_eq!(e.kind(), io::ErrorKind::AddrInUse, "{e}");
        });
        close(&cli, "x.sock");
    }

    /// A channel nobody ever served: there is no file, so it is not called stale; and one
    /// whose name cannot be a file says where it was to be.
    #[test]
    fn a_channel_that_is_not_there_and_one_that_cannot_be_are_refused() {
        let cli = scratch("none").join("cli");
        rt().block_on(async {
            let e = connect(&cli, "x.sock")
                .await
                .err()
                .expect("no such channel");
            assert_eq!(e.kind(), io::ErrorKind::NotFound, "{e}");
            assert!(!e.to_string().contains("stale"), "{e}");
            let e = bind(&cli, "no/x.sock").err().expect("no such folder");
            assert_eq!(e.kind(), io::ErrorKind::NotFound, "{e}");
            let at = address(&cli, "no/x.sock");
            assert!(e.to_string().starts_with(&at.display().to_string()), "{e}");
        });
        close(&cli, "x.sock");
        assert!(!address(&cli, "x.sock").exists());
    }
}
