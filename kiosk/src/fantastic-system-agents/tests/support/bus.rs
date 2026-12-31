//! A PRIVATE D-BUS (Linux; needs `dbus-daemon`): one daemon on a temp config
//! that allows everything. The fake services (`logind.rs`, `network_manager.rs`,
//! `upower.rs`) are zbus object servers of the test process, each on its own
//! connection. The daemon is killed on drop.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Makes each bus of a test binary its own directory (tests run in parallel).
static COUNT: AtomicUsize = AtomicUsize::new(0);

pub struct Bus {
    daemon: Child,
    address: String,
    dir: PathBuf,
}

impl Bus {
    /// Start the daemon; it listens when this returns.
    pub fn start() -> Bus {
        let dir = std::env::temp_dir().join(format!(
            "fantastic_bus_{}_{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.display()
            ),
        )
        .unwrap();
        let mut daemon = Command::new("dbus-daemon")
            .arg("--config-file")
            .arg(&config)
            .arg("--nofork")
            .arg("--print-address=1")
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon is installed");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let bus = Bus {
            daemon,
            address: address.trim().to_string(),
            dir,
        };
        assert!(
            bus.address.starts_with("unix:"),
            "dbus-daemon printed {address:?}"
        );
        bus
    }

    /// A connection to the private bus.
    pub async fn connect(&self) -> zbus::Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .expect("a bus address")
            .build()
            .await
            .expect("connects to the private bus")
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
