//! A FAKE NETWORKMANAGER on the private bus: the manager, its saved connections,
//! and the devices and access points the test adds. It keeps the connections it
//! is given, drops the deleted ones, and records the activations.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::ObjectServer;

use crate::bus::Bus;

const NAME: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";

/// A connection's settings: sections of keys (`a{sa{sv}}`).
pub type Settings = HashMap<String, HashMap<String, OwnedValue>>;

fn copy(settings: &Settings) -> Settings {
    let keys = |section: &HashMap<String, OwnedValue>| {
        let pairs = section.iter();
        pairs
            .map(|(k, v)| (k.clone(), v.try_clone().unwrap()))
            .collect()
    };
    settings
        .iter()
        .map(|(name, section)| (name.clone(), keys(section)))
        .collect()
}

fn path(text: String) -> OwnedObjectPath {
    OwnedObjectPath::try_from(text).unwrap()
}

/// The path that names no object.
fn nothing() -> OwnedObjectPath {
    ObjectPath::from_static_str_unchecked("/").into()
}

#[derive(Default)]
struct State {
    devices: Vec<OwnedObjectPath>,
    access_points: Vec<OwnedObjectPath>,
    connections: Vec<OwnedObjectPath>,
    /// How many connections there ever were: a path is not used twice.
    saved: usize,
    /// `ActivateConnection`: the connection, the device, the specific object.
    activated: Vec<(OwnedObjectPath, OwnedObjectPath, OwnedObjectPath)>,
    /// `AddAndActivateConnection`: the settings, the device, the specific object.
    added: Vec<(Settings, OwnedObjectPath, OwnedObjectPath)>,
}

type Shared = Arc<Mutex<State>>;

/// Save a connection: its object, its place in the list, `NewConnection`.
async fn save(
    server: &ObjectServer,
    conn: &zbus::Connection,
    state: &Shared,
    settings: Settings,
) -> OwnedObjectPath {
    let at = {
        let mut s = state.lock().unwrap();
        s.saved += 1;
        path(format!("{SETTINGS}/{}", s.saved))
    };
    let saved = SavedConnection {
        at: at.clone(),
        settings,
        state: state.clone(),
    };
    assert!(server.at(at.clone(), saved).await.unwrap());
    state.lock().unwrap().connections.push(at.clone());
    let emitter = SignalEmitter::new(conn, SETTINGS).unwrap();
    SettingsRoot::new_connection(&emitter, at.as_ref())
        .await
        .unwrap();
    at
}

struct Manager(Shared);

#[zbus::interface(name = "org.freedesktop.NetworkManager")]
impl Manager {
    fn get_devices(&self) -> Vec<OwnedObjectPath> {
        self.0.lock().unwrap().devices.clone()
    }
    fn activate_connection(
        &self,
        connection: OwnedObjectPath,
        device: OwnedObjectPath,
        specific_object: OwnedObjectPath,
    ) -> OwnedObjectPath {
        let mut s = self.0.lock().unwrap();
        s.activated.push((connection, device, specific_object));
        path(format!("{ROOT}/ActiveConnection/1"))
    }
    async fn add_and_activate_connection(
        &self,
        mut connection: Settings,
        device: OwnedObjectPath,
        specific_object: OwnedObjectPath,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        let call = (copy(&connection), device, specific_object);
        self.0.lock().unwrap().added.push(call);
        // a connection that comes without a uuid is given one
        connection
            .entry("connection".into())
            .or_default()
            .entry("uuid".into())
            .or_insert_with(|| Value::from("uuid-added").try_into().unwrap());
        let saved = save(server, conn, &self.0, connection).await;
        (saved, path(format!("{ROOT}/ActiveConnection/1")))
    }
    /// 70: connected, global.
    #[zbus(property)]
    fn state(&self) -> u32 {
        70
    }
    /// 4: full.
    #[zbus(property)]
    fn connectivity(&self) -> u32 {
        4
    }
    #[zbus(property)]
    fn wireless_enabled(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn wireless_hardware_enabled(&self) -> bool {
        true
    }
}

struct SettingsRoot(Shared);

#[zbus::interface(name = "org.freedesktop.NetworkManager.Settings")]
impl SettingsRoot {
    fn list_connections(&self) -> Vec<OwnedObjectPath> {
        self.0.lock().unwrap().connections.clone()
    }
    #[zbus(signal)]
    async fn new_connection(
        emitter: &SignalEmitter<'_>,
        connection: ObjectPath<'_>,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn connection_removed(
        emitter: &SignalEmitter<'_>,
        connection: ObjectPath<'_>,
    ) -> zbus::Result<()>;
}

struct SavedConnection {
    at: OwnedObjectPath,
    settings: Settings,
    state: Shared,
}

#[zbus::interface(name = "org.freedesktop.NetworkManager.Settings.Connection")]
impl SavedConnection {
    fn get_settings(&self) -> Settings {
        copy(&self.settings)
    }
    async fn delete(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] conn: &zbus::Connection,
    ) {
        let mine = |at: &OwnedObjectPath| *at == self.at;
        self.state.lock().unwrap().connections.retain(|c| !mine(c));
        server.remove::<Self, _>(self.at.clone()).await.unwrap();
        let emitter = SignalEmitter::new(conn, SETTINGS).unwrap();
        SettingsRoot::connection_removed(&emitter, self.at.as_ref())
            .await
            .unwrap();
    }
}

struct Device {
    interface: String,
    device_type: u32,
    state: u32,
}

#[zbus::interface(name = "org.freedesktop.NetworkManager.Device")]
impl Device {
    #[zbus(property)]
    fn interface(&self) -> &str {
        &self.interface
    }
    #[zbus(property)]
    fn device_type(&self) -> u32 {
        self.device_type
    }
    #[zbus(property)]
    fn state(&self) -> u32 {
        self.state
    }
    #[zbus(property)]
    fn active_connection(&self) -> OwnedObjectPath {
        nothing()
    }
    #[zbus(property)]
    fn ip4_config(&self) -> OwnedObjectPath {
        nothing()
    }
}

/// The Wi-Fi side of the one Wi-Fi device: it sees every access point.
struct Wireless(Shared);

#[zbus::interface(name = "org.freedesktop.NetworkManager.Device.Wireless")]
impl Wireless {
    fn get_all_access_points(&self) -> Vec<OwnedObjectPath> {
        self.0.lock().unwrap().access_points.clone()
    }
    #[zbus(property)]
    fn active_access_point(&self) -> OwnedObjectPath {
        nothing()
    }
}

/// An access point, as its properties.
pub struct AccessPoint {
    pub ssid: &'static str,
    pub strength: u8,
    pub flags: u32,
    pub wpa_flags: u32,
    pub rsn_flags: u32,
}

#[zbus::interface(name = "org.freedesktop.NetworkManager.AccessPoint")]
impl AccessPoint {
    #[zbus(property)]
    fn ssid(&self) -> Vec<u8> {
        self.ssid.into()
    }
    #[zbus(property)]
    fn strength(&self) -> u8 {
        self.strength
    }
    #[zbus(property)]
    fn flags(&self) -> u32 {
        self.flags
    }
    #[zbus(property)]
    fn wpa_flags(&self) -> u32 {
        self.wpa_flags
    }
    #[zbus(property)]
    fn rsn_flags(&self) -> u32 {
        self.rsn_flags
    }
    #[zbus(property)]
    fn frequency(&self) -> u32 {
        2437
    }
}

pub struct NetworkManager {
    conn: zbus::Connection,
    state: Shared,
}

impl NetworkManager {
    /// NetworkManager with wireless on and nothing else, its name owned.
    pub async fn start(bus: &Bus) -> NetworkManager {
        let conn = bus.connect().await;
        let state = Shared::default();
        let server = conn.object_server();
        server.at(ROOT, Manager(state.clone())).await.unwrap();
        server
            .at(SETTINGS, SettingsRoot(state.clone()))
            .await
            .unwrap();
        conn.request_name(NAME).await.unwrap();
        NetworkManager { conn, state }
    }

    async fn add_device(&self, device: Device) -> OwnedObjectPath {
        let at = path(format!("{ROOT}/Devices/{}", device.interface));
        let server = self.conn.object_server();
        assert!(server.at(at.clone(), device).await.unwrap());
        self.state.lock().unwrap().devices.push(at.clone());
        at
    }

    /// An activated ethernet device.
    pub async fn add_ethernet(&self, interface: &str) {
        self.add_device(Device {
            interface: interface.into(),
            device_type: 1,
            state: 100,
        })
        .await;
    }

    /// The Wi-Fi device, disconnected.
    pub async fn add_wifi(&self, interface: &str) -> OwnedObjectPath {
        let device = Device {
            interface: interface.into(),
            device_type: 2,
            state: 30,
        };
        let at = self.add_device(device).await;
        let server = self.conn.object_server();
        let wireless = Wireless(self.state.clone());
        assert!(server.at(at.clone(), wireless).await.unwrap());
        at
    }

    /// An access point in the Wi-Fi device's sight.
    pub async fn add_access_point(&self, ap: AccessPoint) -> OwnedObjectPath {
        let at = path(format!("{ROOT}/AccessPoint/{}", ap.ssid));
        let server = self.conn.object_server();
        assert!(server.at(at.clone(), ap).await.unwrap());
        self.state.lock().unwrap().access_points.push(at.clone());
        at
    }

    /// A saved connection.
    pub async fn add_connection(&self, settings: Settings) -> OwnedObjectPath {
        save(self.conn.object_server(), &self.conn, &self.state, settings).await
    }

    /// The `ActivateConnection` calls: the connection, the device, the specific object.
    pub fn activated(&self) -> Vec<(OwnedObjectPath, OwnedObjectPath, OwnedObjectPath)> {
        self.state.lock().unwrap().activated.clone()
    }

    /// The `AddAndActivateConnection` calls: the settings, the device, the specific object.
    pub fn added(&self) -> Vec<(Settings, OwnedObjectPath, OwnedObjectPath)> {
        let state = self.state.lock().unwrap();
        let calls = state.added.iter();
        calls
            .map(|(settings, device, on)| (copy(settings), device.clone(), on.clone()))
            .collect()
    }
}
