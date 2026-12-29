//! The public in-process boot (issue #580): `seed_dir_with`, `boot_kernel`, `stop_kernel`.
//!
//! Its own integration binary and ONE test: the bundles clamp against the process cwd and
//! the user home is an env var, both process-global (see `seed_dir_with_boot.rs`).

use std::path::PathBuf;
use std::sync::Arc;

use fantastic_kernel::{AgentId, BundleRegistry, Kernel};
use fantastic_tui::{boot_kernel, seed_dir_with, stop_kernel, Extra};
use serde_json::{json, Value};

const PROBE: &str = "boot_probe.tools";

struct Probe;

fantastic_kernel::stand_in_verbs!(probe_verbs { Ping "ping" {} });

#[async_trait::async_trait]
impl fantastic_kernel::bundle::Handler for Probe {
    type Call = probe_verbs::Call;

    fn name(&self) -> &str {
        "boot_probe"
    }

    fn man(&self) -> &'static str {
        "A test stand-in an embedder registers."
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        probe_verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        fantastic_kernel::fixture_record!()
    }

    async fn handle(
        &self,
        _id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Option<Value>, fantastic_kernel::bundle::BundleError> {
        Ok(match call {
            probe_verbs::Call::Ping(_) => Some(json!({"probe": "pong"})),
            probe_verbs::Call::Reflect(_) => None,
        })
    }
}

fn probe_extra(reg: &mut BundleRegistry) {
    reg.register(PROBE, Probe);
}

const EXTRAS: &[Extra] = &[probe_extra];

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fc-boot-kernel-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn seeded(name: &str, blueprint: &str) -> PathBuf {
    let d = folder(name);
    assert_eq!(seed_dir_with(&d.join(".fantastic"), &[blueprint]), Ok(true));
    d
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    l.local_addr().unwrap().port()
}

async fn accepts(port: u16) -> bool {
    for _ in 0..50 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    false
}

/// The port the running kernel's `web` record holds.
fn recorded_port(k: &Arc<Kernel>) -> Option<u64> {
    k.resolve_target("web")?
        .record()
        .meta
        .get("port")
        .and_then(Value::as_u64)
        .filter(|p| *p > 0)
}

/// #1335: STOP AND LET GO: once `stop_kernel` has returned and the caller drops the kernel,
/// nothing in this process holds it.
async fn stopped(k: Arc<Kernel>) {
    stop_kernel(&k, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
    let held = Arc::downgrade(&k);
    drop(k);
    for _ in 0..250 {
        if held.strong_count() == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!(
        "a stopped kernel is still held {} times",
        held.strong_count()
    );
}

/// Nothing beside the stock tree, whose `web` carries no port.
const STOCK: &str = "agents: []\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn boot_kernel_boots_and_stops_a_folder_in_process() {
    let home = folder("home");
    std::env::set_var("FANTASTIC_HOME", &home);

    // 1. a seeded record naming an extra bundle is a live agent
    let a = seeded(
        "a",
        "agents:\n  - id: probe\n    handler_module: boot_probe.tools\n",
    );
    std::env::set_current_dir(&a).unwrap();
    let k = booted(
        &a.join(".fantastic"),
        &a,
        EXTRAS,
        None,
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .expect("boots");
    assert!(k.exists("probe"), "the extra's record is a live agent");

    // 4. a second boot of the same folder while the first runs is refused with the lock error
    let again = booted(
        &a.join(".fantastic"),
        &a,
        EXTRAS,
        None,
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .err()
    .expect("refused");
    assert!(again.to_lowercase().contains("lock"), "{again}");

    // 6. the booted kernel serves its MCP channel (`fantastic send` / `fantastic mcp` reach it)
    #[cfg_attr(not(unix), allow(unused_variables))]
    let channel =
        fantastic_tui::local::address(&a.join(".fantastic").join("cli"), fantastic_tui::local::MCP);
    #[cfg(unix)]
    assert!(
        std::os::unix::net::UnixStream::connect(&channel).is_ok(),
        "the MCP channel answers at {}",
        channel.display()
    );

    // 3. stop releases the lock and the channel; boot, stop, boot again works. A client still
    // connected to the channel sees its connection end, as at the process's end
    #[cfg(unix)]
    let mut client = {
        use std::io::{BufRead, Write};
        let mut c = std::os::unix::net::UnixStream::connect(&channel).unwrap();
        c.set_read_timeout(Some(std::time::Duration::from_secs(60)))
            .unwrap();
        c.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n")
            .unwrap();
        let mut c = std::io::BufReader::new(c);
        let mut line = String::new();
        c.read_line(&mut line).unwrap();
        assert!(line.contains("\"id\":1"), "the channel answers: {line}");
        c
    };
    stopped(k).await;
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut rest = String::new();
        client
            .read_to_string(&mut rest)
            .expect("the connection ended");
        assert!(!channel.exists(), "stop removed the MCP channel's socket");
    }
    let k = booted(
        &a.join(".fantastic"),
        &a,
        EXTRAS,
        None,
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .expect("boots again");
    #[cfg(unix)]
    assert!(
        std::os::unix::net::UnixStream::connect(&channel).is_ok(),
        "the second boot serves the channel again"
    );
    stopped(k).await;

    // 7. #1328: a boot whose MCP channel cannot open answers why and leaves no kernel behind:
    // the next boot of the folder takes its lock
    #[cfg(unix)]
    {
        let held = std::os::unix::net::UnixListener::bind(&channel).unwrap();
        let state = a.join(".fantastic");
        let boot = || {
            let served = fantastic_tui::done(|_| async {});
            booted(&state, &a, EXTRAS, None, None, served)
        };
        let why = boot().await.err().expect("the channel is taken");
        assert!(why.contains("MCP channel"), "{why}");
        drop(held);
        let k = boot().await.expect("no kernel holds the folder");
        stopped(k).await;
    }

    // 2. the stock `web` given a port listens on it; stop releases the port
    let b = seeded("b", STOCK);
    std::env::set_current_dir(&b).unwrap();
    let port = free_port();
    let k = booted(
        &b.join(".fantastic"),
        &b,
        &[],
        Some(port),
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .expect("boots");
    assert!(
        accepts(port).await,
        "the web host listens on the given port"
    );
    stopped(k).await;
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", port)).is_ok(),
        "stop released the port"
    );

    // 9. #1443: a port another program holds: `served` says why no page is served, in the web
    // host's words. What answers on that port is the other program
    let other = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let taken = other.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let served = fantastic_tui::done(move |r: Result<(), String>| async move {
        let _ = tx.send(r);
    });
    let k = booted(&b.join(".fantastic"), &b, &[], Some(taken), None, served)
        .await
        .expect("the kernel runs on");
    let why = tokio::time::timeout(std::time::Duration::from_secs(60), rx)
        .await
        .expect("served (hang guard)")
        .expect("served once")
        .expect_err("another program holds the port");
    assert!(why.contains(&format!("127.0.0.1:{taken}")), "{why}");
    stopped(k).await;
    drop(other);

    // 5. the stock port-less `web`, no port given: it listens, the record holds the port, a
    // second boot reuses it. NOTHING WAITS FOR THE LISTENER (#920): the boot returns, and
    // the port is learned from `served`, the web boot's settle
    let c = seeded("c", STOCK);
    std::env::set_current_dir(&c).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let served = fantastic_tui::done(move |r: Result<(), String>| async move {
        let _ = tx.send(r);
    });
    let k = booted(&c.join(".fantastic"), &c, &[], None, None, served)
        .await
        .expect("boots");
    tokio::time::timeout(std::time::Duration::from_secs(60), rx)
        .await
        .expect("served (hang guard)")
        .expect("served once")
        .expect("it serves");
    let picked = recorded_port(&k).expect("by the web's settle the record holds a port");
    assert!(
        accepts(picked as u16).await,
        "it listens on the picked port"
    );
    stopped(k).await;
    let k = booted(
        &c.join(".fantastic"),
        &c,
        &[],
        None,
        None,
        fantastic_tui::done(|_| async {}),
    )
    .await
    .expect("boots again");
    assert_eq!(recorded_port(&k), Some(picked), "a later run reuses it");
    assert!(accepts(picked as u16).await);
    stopped(k).await;

    // 8. the fantastic home is never a kernel's folder: the boot is refused before it starts,
    // and nothing is written there
    let before = std::fs::read_dir(&home).unwrap().count();
    let served = fantastic_tui::done(|_| async { panic!("nothing was served") });
    let why = booted(&home, &c, &[], None, None, served)
        .await
        .err()
        .expect("refused");
    assert!(why.contains("is never a kernel's state folder"), "{why}");
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), before);

    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    for p in [&a, &b, &c, &home] {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// [`boot_kernel`], its start taken: the kernel once it is up and its agents booted, or why
/// not (#920: the boot does not wait; this test is the host that takes the message).
async fn booted(
    state: &std::path::Path,
    work: &std::path::Path,
    extras: &[fantastic_tui::Extra],
    port: Option<u16>,
    bind: Option<String>,
    served: fantastic_tui::Done<Result<(), String>>,
) -> Result<std::sync::Arc<fantastic_kernel::Kernel>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let started = fantastic_tui::done(
        move |r: Result<std::sync::Arc<fantastic_kernel::Kernel>, String>| async move {
            let _ = tx.send(r);
        },
    );
    boot_kernel(state, work, extras, port, bind, started, served).await;
    tokio::time::timeout(std::time::Duration::from_secs(120), rx)
        .await
        .expect("started (hang guard)")
        .expect("started once")
}
