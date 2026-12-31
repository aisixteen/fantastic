//! A FAKE UPOWER on the private bus: the root object and one display device, a
//! battery whose percentage the test moves.

use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use crate::bus::Bus;

const NAME: &str = "org.freedesktop.UPower";
const ROOT: &str = "/org/freedesktop/UPower";
const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

struct Root;

#[zbus::interface(name = "org.freedesktop.UPower")]
impl Root {
    fn get_display_device(&self) -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked(DISPLAY).into()
    }
    #[zbus(property)]
    fn on_battery(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn lid_is_closed(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn lid_is_present(&self) -> bool {
        true
    }
}

/// A discharging battery, two hours from empty.
struct Battery {
    percentage: f64,
}

#[zbus::interface(name = "org.freedesktop.UPower.Device")]
impl Battery {
    #[zbus(property)]
    fn is_present(&self) -> bool {
        true
    }
    /// 2: a battery.
    #[zbus(property, name = "Type")]
    fn kind(&self) -> u32 {
        2
    }
    /// 2: discharging.
    #[zbus(property)]
    fn state(&self) -> u32 {
        2
    }
    #[zbus(property)]
    fn percentage(&self) -> f64 {
        self.percentage
    }
    #[zbus(property)]
    fn time_to_empty(&self) -> i64 {
        7200
    }
    #[zbus(property)]
    fn time_to_full(&self) -> i64 {
        0
    }
    /// 1: none.
    #[zbus(property)]
    fn warning_level(&self) -> u32 {
        1
    }
}

pub struct UPower {
    conn: zbus::Connection,
}

impl UPower {
    /// UPower with its battery at `percentage`, its name owned.
    pub async fn start(bus: &Bus, percentage: f64) -> UPower {
        let conn = bus.connect().await;
        let server = conn.object_server();
        server.at(ROOT, Root).await.unwrap();
        server.at(DISPLAY, Battery { percentage }).await.unwrap();
        conn.request_name(NAME).await.unwrap();
        UPower { conn }
    }

    /// Move the battery's percentage; `PropertiesChanged` says so.
    pub async fn set_percentage(&self, percentage: f64) {
        let battery = self
            .conn
            .object_server()
            .interface::<_, Battery>(DISPLAY)
            .await
            .unwrap();
        let mut b = battery.get_mut().await;
        b.percentage = percentage;
        b.percentage_changed(battery.signal_emitter())
            .await
            .unwrap();
    }
}
