//! A FAKE LOGIND on the private bus: the manager, the user 1000 with a `Display`
//! the test moves, and the sessions the test adds. It records the calls the
//! tests read back. Each test file uses a part of it.
#![allow(dead_code)]

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath};

use crate::bus::Bus;

const NAME: &str = "org.freedesktop.login1";
const MANAGER: &str = "/org/freedesktop/login1";
const USER: &str = "/org/freedesktop/login1/user/1000";

fn session_path(id: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(format!("/org/freedesktop/login1/session/{id}")).unwrap()
}

/// An inhibitor somebody took: what it blocks, who took it, and our end of its fd.
struct Inhibitor {
    what: String,
    who: String,
    ours: UnixStream,
}

impl Inhibitor {
    /// Held until every copy of the other end is closed.
    fn is_held(&self) -> bool {
        match (&self.ours).read(&mut [0]) {
            Ok(n) => n > 0,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(e) => panic!("an inhibitor's fd: {e}"),
        }
    }
}

/// What the fake answers and what it was asked.
struct State {
    can_suspend: String,
    /// The file `SetBrightness` writes its level to, as the kernel's device file.
    brightness_file: Option<PathBuf>,
    inhibitors: Vec<Inhibitor>,
    /// `Suspend`: each call's `interactive`.
    suspends: Vec<bool>,
    /// `SetLockedHint`: the session and `locked`.
    locked_hints: Vec<(String, bool)>,
    /// `SetBrightness`: the session, and the subsystem, the device and the level.
    brightness: Vec<(String, (String, String, u32))>,
}

type Shared = Arc<Mutex<State>>;

struct Manager(Shared);

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    fn can_power_off(&self) -> &str {
        "yes"
    }
    fn can_reboot(&self) -> &str {
        "yes"
    }
    fn can_suspend(&self) -> String {
        self.0.lock().unwrap().can_suspend.clone()
    }
    fn can_hibernate(&self) -> &str {
        "yes"
    }
    fn suspend(&self, interactive: bool) {
        self.0.lock().unwrap().suspends.push(interactive);
    }
    #[zbus(name = "GetUserByPID")]
    fn get_user_by_pid(&self, _pid: u32) -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked(USER).into()
    }
    fn inhibit(&self, what: String, who: String, _why: String, _mode: String) -> OwnedFd {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        self.0
            .lock()
            .unwrap()
            .inhibitors
            .push(Inhibitor { what, who, ours });
        std::os::fd::OwnedFd::from(theirs).into()
    }
    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

struct User {
    display: (String, OwnedObjectPath),
}

#[zbus::interface(name = "org.freedesktop.login1.User")]
impl User {
    #[zbus(property)]
    fn display(&self) -> (String, OwnedObjectPath) {
        self.display.clone()
    }
}

struct Session {
    id: String,
    state: Shared,
}

#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl Session {
    fn set_locked_hint(&self, locked: bool) {
        let mut s = self.state.lock().unwrap();
        s.locked_hints.push((self.id.clone(), locked));
    }
    fn set_brightness(&self, subsystem: String, name: String, brightness: u32) {
        let mut s = self.state.lock().unwrap();
        if let Some(file) = &s.brightness_file {
            std::fs::write(file, brightness.to_string()).unwrap();
        }
        s.brightness
            .push((self.id.clone(), (subsystem, name, brightness)));
    }
    #[zbus(signal)]
    async fn lock(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// The arguments of the calls made on session `id`.
fn of_session<T: Clone>(calls: &[(String, T)], id: &str) -> Vec<T> {
    let of_id = calls.iter().filter(|(session, _)| session == id);
    of_id.map(|(_, args)| args.clone()).collect()
}

pub struct Logind {
    conn: zbus::Connection,
    state: Shared,
}

impl Logind {
    /// logind with no session, its name owned; it can do everything.
    pub async fn start(bus: &Bus) -> Logind {
        let conn = bus.connect().await;
        let state = Arc::new(Mutex::new(State {
            can_suspend: "yes".into(),
            brightness_file: None,
            inhibitors: vec![],
            suspends: vec![],
            locked_hints: vec![],
            brightness: vec![],
        }));
        let server = conn.object_server();
        server.at(MANAGER, Manager(state.clone())).await.unwrap();
        let nowhere = ObjectPath::from_static_str_unchecked("/").into();
        let user = User {
            display: (String::new(), nowhere),
        };
        server.at(USER, user).await.unwrap();
        conn.request_name(NAME).await.unwrap();
        Logind { conn, state }
    }

    pub async fn add_session(&self, id: &str) {
        let session = Session {
            id: id.into(),
            state: self.state.clone(),
        };
        let server = self.conn.object_server();
        assert!(server.at(session_path(id), session).await.unwrap());
    }

    /// Make the user's `Display` name session `id`; `PropertiesChanged` says so.
    pub async fn set_display(&self, id: &str) {
        let server = self.conn.object_server();
        let user = server.interface::<_, User>(USER).await.unwrap();
        let mut u = user.get_mut().await;
        u.display = (id.into(), session_path(id));
        u.display_changed(user.signal_emitter()).await.unwrap();
    }

    /// What `CanSuspend` answers from now on.
    pub fn set_can_suspend(&self, answer: &str) {
        self.state.lock().unwrap().can_suspend = answer.into();
    }

    /// `SetBrightness` writes its level to this file from now on.
    pub fn set_brightness_file(&self, file: PathBuf) {
        self.state.lock().unwrap().brightness_file = Some(file);
    }

    /// Emit session `id`'s `Lock`, as `loginctl lock-session` does.
    pub async fn lock(&self, id: &str) {
        let emitter = SignalEmitter::new(&self.conn, session_path(id)).unwrap();
        Session::lock(&emitter).await.unwrap();
    }

    /// Emit `PrepareForSleep`.
    pub async fn prepare_for_sleep(&self, start: bool) {
        let emitter = SignalEmitter::new(&self.conn, MANAGER).unwrap();
        Manager::prepare_for_sleep(&emitter, start).await.unwrap();
    }

    /// The inhibitors held now: what each blocks and who took it.
    pub fn inhibitors(&self) -> Vec<(String, String)> {
        let state = self.state.lock().unwrap();
        let held = state.inhibitors.iter().filter(|i| i.is_held());
        held.map(|i| (i.what.clone(), i.who.clone())).collect()
    }

    /// The `Suspend` calls: each one's `interactive`.
    pub fn suspends(&self) -> Vec<bool> {
        self.state.lock().unwrap().suspends.clone()
    }

    /// The `SetLockedHint` calls on session `id`: each one's `locked`.
    pub fn locked_hints(&self, id: &str) -> Vec<bool> {
        of_session(&self.state.lock().unwrap().locked_hints, id)
    }

    /// The `SetBrightness` calls on session `id`: subsystem, device, level.
    pub fn brightness(&self, id: &str) -> Vec<(String, String, u32)> {
        of_session(&self.state.lock().unwrap().brightness, id)
    }
}
