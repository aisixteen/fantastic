//! `fantastic mcp` — THE MCP FACE: the kernel of this directory, driven by an
//! MCP client (a coding CLI) over stdio. It takes `--statedir DIR` and
//! `--workdir DIR` and nothing else.
//!
//! ONE COMMAND, TWO SHAPES, decided by the directory's lock (never a fallback):
//!
//! - A LIVE KERNEL HOLDS THE LOCK (the terminal UI, the canvas, `--headless`,
//!   or another `fantastic mcp`): this process ATTACHES — it relays stdio to
//!   that kernel's MCP channel, the user-only socket named by its state folder
//!   (`local`), and runs no kernel. A `--workdir` given here cannot
//!   change a running kernel, so it is refused.
//! - NO LIVE KERNEL: this process RUNS IT — boots (the launcher has already seeded
//!   a fresh state folder: `starts_kernel`, `seed_dir_with`), serves stdio, and opens the channel so other
//!   clients can attach.
//!
//! Every process that owns a kernel serves the channel ([`listen`]); what MCP
//! means lives in the `fantastic-web-mcp` crate. Each connection, stdio or
//! channel, is served the same way ([`serve_conn`]).
//!
//! THE LEG. The coding CLI's everyday leg (`mcp`, found by its bundle) is a persisted, first-class agent under `web`, the blueprint's
//! record with its lines: it holds one `create` line on the user space
//! (`canvas_root`), naming file bridges and MCP servers only, and nothing else. No
//! code creates it or writes its lines (lines that code writes for other agents —
//! a chat cell's, an MCP agent's key line, a new canvas's — are the canvas's own
//! hand-outs, `kern/backend`, `kern/web`).
//!
//! THE LEG OF A SETUP (#1479). While a chat is set up through `Expose MCP`, its setup backend
//! holds an MCP agent of its own: a client that connects then is that one's, is told how to do
//! the setup, and is disconnected when that agent goes. The choice is made once per connection,
//! at its `initialize`: a client that was there before stays with the everyday leg, and
//! `fantastic send` always takes that one.
//!
//! STDIO HYGIENE (running the kernel): stdout is the protocol. Before anything
//! boots, the real stdout is duplicated into a private descriptor only the
//! writer uses, and fds 1 and 2 are pointed at the kernel log — so no
//! `println!` anywhere in the process can corrupt a frame. The SHAPE (what this
//! is, how to register it) goes to the ORIGINAL stderr on start, so a coding
//! CLI that runs `fantastic mcp` in a shell reads it.
//!
//! SHUTDOWN, in the kernel's order: `Kernel::shutdown` (drain, shutdown verbs,
//! cancel what remains, final ledger flush), then the lock release — on stdin
//! EOF, SIGTERM or SIGINT (Ctrl-Break or Ctrl-C on Windows), and the process
//! does not exit before both finish.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fantastic_kernel::{AgentId, Kernel, TaskId};
use fantastic_web_mcp::{McpCore, INSTRUCTIONS, SHAPE};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, Notify, OnceCell};

use crate::env::Paths;
use fantastic_host::Host;

/// The flags `fantastic mcp` takes: `--statedir DIR` and `--workdir DIR`, as
/// `(statedir, workdir)`. Its lines live in the `mcp` record, not on the line.
pub(crate) fn flags(argv: &[String]) -> Result<(Option<PathBuf>, Option<PathBuf>), String> {
    let (mut statedir, mut workdir) = (None, None);
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--statedir" => &mut statedir,
            "--workdir" => &mut workdir,
            other => {
                return Err(crate::text(
                    "mcp.argument",
                    &[("other", &other.to_string())],
                ))
            }
        };
        match it.next().filter(|v| !v.is_empty()) {
            Some(v) => *slot = Some(PathBuf::from(v)),
            None => return Err(crate::text("mcp.no_folder", &[("a", &a.to_string())])),
        }
    }
    Ok((statedir, workdir))
}

/// Entry point, called from `main` before any runtime exists.
pub fn main(argv: &[String]) -> ! {
    let (statedir, workdir) = match flags(argv) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e} — its lines live in its leg's record (the `web_mcp.tools` agent)");
            std::process::exit(2);
        }
    };
    let paths = match Paths::resolve(statedir.as_deref(), workdir.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("fantastic mcp: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = paths.refuse_the_home() {
        eprintln!("fantastic mcp: {e}");
        std::process::exit(2);
    }
    // the OS lock, not the pid in the file: a stale lock.yaml naming a reused pid is not held
    match fantastic_kernel::lock::held(&paths.store) {
        Ok(Some(pid)) if pid != std::process::id() => {
            if workdir.is_some() {
                eprintln!("fantastic mcp: a kernel (pid {pid}) already runs on this state folder — this command cannot change it while it runs");
                std::process::exit(2);
            }
            attach(pid, &paths.cli)
        }
        Ok(_) => own(paths),
        Err(e) => {
            eprintln!("fantastic mcp: {e}");
            std::process::exit(1);
        }
    }
}

/// ATTACH: relay stdio to the running kernel's MCP channel until it closes.
fn attach(pid: u32, cli: &Path) -> ! {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("fantastic mcp: no runtime: {e}");
            std::process::exit(1);
        }
    };
    let code = rt.block_on(async move {
        let sock = match crate::local::connect(cli, crate::local::MCP).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("fantastic mcp: a kernel (pid {pid}) runs on this state folder, but its MCP channel `{}` does not answer: {e}", crate::local::address(cli, crate::local::MCP).display());
                return 1;
            }
        };
        let _ = std::io::stderr().write_all(shape().as_bytes());
        let (mut r, mut w) = sock.into_split();
        // up: the client's requests; when stdin ends, the channel's write half
        // closes and the kernel finishes what is in flight, then closes.
        let up = tokio::spawn(async move {
            let _ = tokio::io::copy(&mut tokio::io::stdin(), &mut w).await;
            let _ = w.shutdown().await;
        });
        let mut out = tokio::io::stdout();
        let _ = tokio::io::copy(&mut r, &mut out).await;
        let _ = out.flush().await;
        up.abort();
        0
    });
    std::process::exit(code);
}

/// RUN THE KERNEL: boot it here, serve stdio, and open the channel.
fn own(paths: Paths) -> ! {
    // ── stdio hygiene ────────────────────────────────────────────────────────
    let (std_out, mut err_out) = match (crate::sys::dup_stdout(), crate::sys::dup_stderr()) {
        (Ok(o), Ok(e)) => (o, e),
        _ => {
            eprintln!("fantastic mcp: could not duplicate stdout/stderr");
            std::process::exit(1);
        }
    };
    let _ = err_out.write_all(shape().as_bytes());
    if let Err(e) = crate::tty::redirect_std_to(&paths.cli.join("kernel.log")) {
        let _ = writeln!(err_out, "fantastic mcp: {e}");
        std::process::exit(1);
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    match crate::run_to_end(serve(paths, std_out, &mut err_out)) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            let _ = writeln!(err_out, "fantastic mcp: no runtime: {e}");
            std::process::exit(1);
        }
    }
}

/// What a coding CLI that runs `fantastic mcp` in a shell reads on stderr: how
/// to register the server, then what a connected client is told in `initialize`.
fn shape() -> String {
    format!("{SHAPE}{INSTRUCTIONS}\n\n")
}

/// Say a fatal reason where the MCP client logs it (the ORIGINAL stderr) and in
/// the kernel log. Returns the exit code.
fn fatal(err_out: &mut std::fs::File, msg: &str) -> i32 {
    let _ = writeln!(err_out, "fantastic mcp: {msg}");
    tracing::error!("{msg}");
    1
}

async fn serve(paths: Paths, std_out: std::fs::File, err_out: &mut std::fs::File) -> i32 {
    // THE STOP SIGNALS, BEFORE THE BOOT: one that comes while it runs is held, and the kernel
    // it started is stopped in its own order
    let (mut term, mut int, mut hup) = match (
        crate::sys::terminate(),
        crate::sys::interrupt(),
        crate::sys::hangup(),
    ) {
        (Ok(t), Ok(i), Ok(h)) => (t, i, h),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            return fatal(
                err_out,
                &crate::text("mcp.no_signals", &[("why", &e.to_string())]),
            )
        }
    };
    let mut signal = std::pin::pin!(async {
        tokio::select! {
            _ = term.recv() => tracing::info!("SIGTERM — shutting down"),
            _ = int.recv() => tracing::info!("SIGINT — shutting down"),
            _ = hup.recv() => tracing::info!("SIGHUP — shutting down"),
        }
    });
    // ── boot / rehydrate ─────────────────────────────────────────────────────
    // THE ONE BOOT (`kern::host::boot_all`): the kernel and the grant watch.
    // the web boot's settle is not taken (#920): nothing here reads its port
    let served =
        fantastic_host::cps::done(|_: Result<Option<crate::kern::web::Urls>, String>| async {});
    // the kernel up is a message (#920: the boot does not wait for it); this process has
    // nothing to serve before it
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    let started = fantastic_host::cps::done(
        move |r: Result<Arc<fantastic_host::Host>, String>| async move {
            let _ = tx.send(r);
        },
    );
    crate::kern::host::boot_all(&paths, crate::extras(), None, None, false, started, served).await;
    // a signal now is kept until the boot answers, inside the stop's own budget
    let mut stopping = false;
    let answer = tokio::select! {
        r = &mut rx => r,
        () = &mut signal => {
            stopping = true;
            match tokio::time::timeout(crate::kern::host::STOP_GRACE, rx).await {
                Ok(r) => r,
                Err(_) => return fatal(err_out, &crate::text("mcp.stop_cut", &[])),
            }
        }
    };
    let host = match answer {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => return fatal(err_out, &e),
        Err(_) => return fatal(err_out, &crate::text("mcp.no_start", &[])),
    };
    let served = Served::new(Arc::clone(&host));
    // The leg now, not on the first request: a refusal is said at start.
    if let Err(e) = served.core().await {
        let code = fatal(err_out, &e);
        crate::kern::host::stop(&host.kernel, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
        return code;
    }
    if let Err(e) = listen(Arc::clone(&served), &paths.cli) {
        let code = fatal(err_out, &e);
        crate::kern::host::stop(&host.kernel, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
        return code;
    }

    if !stopping {
        tokio::select! {
            _ = serve_conn(served, tokio::io::stdin(), tokio::fs::File::from_std(std_out)) => tracing::info!("stdin closed — shutting down"),
            () = &mut signal => {}
        }
    }

    // ── shutdown, in the kernel's order ──────────────────────────────────────
    crate::kern::host::stop(&host.kernel, fantastic_kernel::kernel::QUIET_TIMEOUT).await;
    close(&host.kernel, &paths.cli).await;
    0
}

/// What every connection to one kernel shares: the host, and the MCP core —
/// made on the first connection, which is when the leg is checked.
pub struct Served {
    host: Arc<Host>,
    core: OnceCell<Arc<McpCore>>,
}

impl Served {
    pub fn new(host: Arc<Host>) -> Arc<Self> {
        Arc::new(Self {
            host,
            core: OnceCell::new(),
        })
    }

    async fn core(&self) -> Result<Arc<McpCore>, String> {
        self.core
            .get_or_try_init(|| async {
                let leg = check_leg(&self.host)?;
                Ok::<_, String>(Arc::new(McpCore::new(
                    Arc::clone(&self.host.kernel),
                    AgentId::from(leg.as_str()),
                    env!("CARGO_PKG_VERSION"),
                )))
            })
            .await
            .cloned()
    }
}

/// The leg one connection has.
struct Leg {
    core: Arc<McpCore>,
    /// A setup's leg: told once that agent is gone.
    gone: Option<Gone>,
}

/// Tells one connection that its leg was deleted, until it is dropped.
struct Gone {
    kernel: Arc<Kernel>,
    token: fantastic_kernel::SubscriberToken,
    told: Arc<Notify>,
}

impl Gone {
    /// For leg `id`; `None` when it is gone already.
    fn of(kernel: &Arc<Kernel>, id: &str) -> Option<Self> {
        let told = Arc::new(Notify::new());
        let (tell, leg) = (Arc::clone(&told), id.to_string());
        let token = kernel.add_lifecycle_subscriber(Arc::new(move |ev: &Value, _body| {
            if ev["kind"] == "removed" && ev["agent_id"] == leg.as_str() {
                tell.notify_one();
            }
        }));
        let gone = Self {
            kernel: Arc::clone(kernel),
            token,
            told,
        };
        kernel.exists(id).then_some(gone)
    }
}

impl Drop for Gone {
    fn drop(&mut self) {
        self.kernel.remove_state_subscriber(self.token);
    }
}

/// Once the leg is gone; never for one that stays.
async fn gone(leg: Option<&Leg>) {
    match leg.and_then(|l| l.gone.as_ref()) {
        Some(g) => g.told.notified().await,
        None => std::future::pending().await,
    }
}

impl Served {
    /// The leg of a connection whose first request is `msg`.
    async fn leg(&self, msg: &Value) -> Result<Leg, String> {
        let client = msg["params"]["clientInfo"]["name"].as_str();
        if msg["method"] == "initialize" && client != Some(crate::send::CLIENT) {
            if let Some(leg) = self.of_setup() {
                return Ok(leg);
            }
        }
        let core = self.core().await?;
        Ok(Leg { core, gone: None })
    }

    /// The leg a setup put up, while it is there, with what it tells its client.
    #[cfg(feature = "setup")]
    fn of_setup(&self) -> Option<Leg> {
        let kernel = &self.host.kernel;
        let (leg, of) = fantastic_host::find::setup_leg(kernel)?;
        let gone = Some(Gone::of(kernel, &leg)?);
        let told = fantastic_setup_backend::mcp::told(kernel, &AgentId::from(of.as_str()));
        let core = McpCore::new(
            Arc::clone(kernel),
            AgentId::from(leg.as_str()),
            env!("CARGO_PKG_VERSION"),
        );
        let core = Arc::new(core.telling(told));
        Some(Leg { core, gone })
    }

    /// No setup backend is linked: no setup puts a leg up.
    #[cfg(not(feature = "setup"))]
    fn of_setup(&self) -> Option<Leg> {
        None
    }
}

/// The loop that serves a kernel's MCP channel, kept on that kernel: [`close`] ends it.
fn accepting(kernel: &Kernel) -> Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> {
    kernel.extension("mcp.channel")
}

/// Serve the kernel's MCP channel until [`close`]: every process that owns a kernel calls
/// this once it has booted. The caller holds the state folder's lock, so a socket
/// file already there is stale (`local::bind` replaces it).
pub fn listen(served: Arc<Served>, cli: &Path) -> Result<(), String> {
    let l = crate::local::bind(cli, crate::local::MCP).map_err(|e| {
        crate::text(
            "mcp.channel",
            &[
                (
                    "path",
                    &crate::local::address(cli, crate::local::MCP)
                        .display()
                        .to_string(),
                ),
                ("why", &e.to_string()),
            ],
        )
    })?;
    let slot = accepting(&served.host.kernel);
    let task = tokio::spawn(async move {
        // the connections are the loop's own: they end with it
        let mut conns = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                next = l.accept() => match next {
                    Ok(s) => {
                        let (r, w) = s.into_split();
                        conns.spawn(serve_conn(Arc::clone(&served), r, w));
                    }
                    Err(e) => {
                        tracing::warn!("mcp channel: {e}");
                        break;
                    }
                },
                Some(_) = conns.join_next() => {}
            }
        }
        while conns.join_next().await.is_some() {}
    });
    *slot.lock().expect("mcp channel poisoned") = Some(task);
    Ok(())
}

/// End the channel, after the kernel has shut down: its loop and every connection (they
/// hold the kernel), then its socket file. As at the process's end, a client sees its
/// connection closed.
pub async fn close(kernel: &Kernel, cli: &Path) {
    let task = accepting(kernel)
        .lock()
        .expect("mcp channel poisoned")
        .take();
    if let Some(task) = task {
        task.abort();
        // the abort's own JoinError (cancelled) is the expected end
        let _ = task.await;
    }
    crate::local::close(cli, crate::local::MCP);
}

/// One MCP connection: JSON-RPC lines in, replies and settle notifications out, until
/// the reader ends — then the writer closes once the last reply is written (a settle
/// still owed to a gone session is dropped). It ends from this side when its leg goes (a
/// setup's, [`Gone`]): the client reads the end of the output, and what it still writes is
/// read and dropped until its own end.
async fn serve_conn<R, W>(served: Arc<Served>, reader: R, writer: W)
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    // the writer: the ONLY thing that touches this connection's output
    let (tx, mut rx) = mpsc::channel::<Option<Value>>(256);
    let out = tokio::spawn(async move {
        let mut w = writer;
        // `None`: nothing more is said on this connection
        while let Some(Some(v)) = rx.recv().await {
            let mut line = v.to_string();
            line.push('\n');
            if w.write_all(line.as_bytes()).await.is_err() || w.flush().await.is_err() {
                break;
            }
        }
        let _ = w.shutdown().await;
    });

    // request id → the task running it, so a cancel from the client finds it.
    let inflight: Arc<Mutex<HashMap<String, TaskId>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut work = tokio::task::JoinSet::new();
    let mut lines = BufReader::new(reader).lines();
    let mut leg: Option<Leg> = None;
    let mut over = false;
    loop {
        let next = tokio::select! {
            next = lines.next_line() => next,
            () = gone(leg.as_ref()) => {
                over = true;
                break;
            }
        };
        let line = match next {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                tracing::warn!("mcp: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.send(Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":crate::text("mcp.parse", &[("why", &e.to_string())])}}))).await;
                continue;
            }
        };
        if leg.is_none() {
            leg = match served.leg(&msg).await {
                Ok(l) => Some(l),
                Err(e) => {
                    if let Some(id) = msg.get("id") {
                        let e =
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":e}});
                        let _ = tx.send(Some(e)).await;
                    }
                    continue;
                }
            };
        }
        let Some(core) = leg.as_ref().map(|l| Arc::clone(&l.core)) else {
            continue;
        };
        // Cancellation is a notification naming the request.
        if msg.get("method").and_then(Value::as_str) == Some("notifications/cancelled") {
            let rid = msg
                .pointer("/params/requestId")
                .map(|v| v.to_string())
                .unwrap_or_default();
            let task = inflight.lock().expect("inflight poisoned").remove(&rid);
            if let Some(t) = task {
                let r = core.cancel(&t).await;
                tracing::info!("cancelled request {rid} → task {}: {r}", t.get());
            }
            continue;
        }
        let tx = tx.clone();
        let inflight = Arc::clone(&inflight);
        work.spawn(async move {
            let rid = msg.get("id").map(|v| v.to_string());
            let map = Arc::clone(&inflight);
            let key = rid.clone();
            // a tool call answers its ack now; its settle comes later as a
            // notification on this session, and until then the request names the
            // call a client's `notifications/cancelled` cancels
            let (settle_tx, settle_map, settle_key) =
                (tx.clone(), Arc::clone(&inflight), rid.clone());
            let reply = core
                .handle(
                    &msg,
                    move |t| {
                        if let Some(k) = key {
                            map.lock().expect("inflight poisoned").insert(k, t);
                        }
                    },
                    move |note| async move {
                        if let Some(k) = settle_key {
                            settle_map.lock().expect("inflight poisoned").remove(&k);
                        }
                        let _ = settle_tx.send(Some(note)).await;
                    },
                )
                .await;
            if let Some(r) = reply {
                let _ = tx.send(Some(r)).await;
            }
        });
    }
    while work.join_next().await.is_some() {}
    drop(leg);
    if over {
        let _ = tx.send(None).await;
    }
    drop(tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), out).await;
    while over && matches!(lines.next_line().await, Ok(Some(_))) {}
}

/// The coding CLI's leg, found by its bundle (#920: no id the shell knows; the blueprint
/// seeds it under `web`). Returns its id, or why there is none (or several).
pub(crate) fn check_leg(host: &Host) -> Result<String, String> {
    fantastic_host::find::mcp_leg(&host.kernel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_host::ClientCfg;
    use fantastic_kernel::bootstrap::{bootstrap, BootstrapOptions};
    use fantastic_kernel::bundle::{BundleError, Handler};
    use fantastic_kernel::{BundleRegistry, Item, Reply};
    use fantastic_web_mcp::HANDLER_MODULE;
    use tokio::io::{Lines, ReadHalf, WriteHalf};

    fantastic_kernel::stand_in_verbs!(held_verbs { Hold "hold" {} });

    /// An agent whose `hold` never answers: a call that runs until it is cancelled.
    struct Held;

    #[async_trait::async_trait]
    impl Handler for Held {
        type Call = held_verbs::Call;
        fn name(&self) -> &str {
            "held"
        }
        fn man(&self) -> &'static str {
            "A test stand-in that never answers `hold`."
        }
        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            held_verbs::VERBS
        }
        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            fantastic_kernel::fixture_record!()
        }
        async fn handle(
            &self,
            _id: &AgentId,
            call: Self::Call,
            _k: &Arc<Kernel>,
        ) -> Result<Reply, BundleError> {
            match call {
                held_verbs::Call::Hold(_) => std::future::pending().await,
                held_verbs::Call::Reflect(_) => Ok(Some(json!({"sentence": "held"}))),
            }
        }
    }

    /// Create an agent under the root, as the operator; `can`: its lines, if it gets any.
    async fn create(host: &Host, id: &str, bundle: &str, can: Option<Value>) {
        let mut spec = json!({"type": "create_agent", "parent_id": host.root, "id": id,
            "handler_module": bundle});
        if let Some(can) = can {
            spec["can"] = can;
        }
        let item = Item::new(AgentId::from(host.root.as_str()), spec);
        let out = fantastic_kernel::test_support::send_settled(&host.kernel, vec![item])
            .await
            .remove(0)
            .result;
        assert!(out.get("error").is_none(), "create {id}: {out}");
    }

    /// A host with an agent `held` and one MCP leg per id in `legs`.
    async fn host(legs: &[&str]) -> Arc<Host> {
        let mut reg = BundleRegistry::new();
        reg.register(HANDLER_MODULE, fantastic_web_mcp::WebMcpBundle);
        reg.register("held.tools", Held);
        let booted = bootstrap(reg, BootstrapOptions::in_memory()).expect("boots");
        let kernel = Arc::clone(&booted.kernel);
        let root = kernel.root().expect("root").id.0.clone();
        let host = Host {
            kernel,
            cfg: ClientCfg::here(),
            root,
        };
        create(&host, "held", "held.tools", None).await;
        for leg in legs {
            leg_on(&host, leg).await;
        }
        Arc::new(host)
    }

    async fn leg_on(host: &Host, id: &str) {
        let can = json!({"held": {"call": ["*"]}});
        create(host, id, HANDLER_MODULE, Some(can)).await;
    }

    /// The client's end of one connection.
    struct Client<S> {
        lines: Lines<BufReader<ReadHalf<S>>>,
        w: WriteHalf<S>,
    }

    impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
        fn on(stream: S) -> Self {
            let (r, w) = tokio::io::split(stream);
            Self {
                lines: BufReader::new(r).lines(),
                w,
            }
        }

        async fn say(&mut self, line: &str) {
            self.w
                .write_all(format!("{line}\n").as_bytes())
                .await
                .expect("write");
        }

        /// The next line, or `None` at the end of the connection.
        async fn hear(&mut self) -> Option<Value> {
            tokio::time::timeout(Duration::from_secs(20), self.lines.next_line())
                .await
                .expect("a line, or the end (hang guard)")
                .expect("read")
                .map(|l| serde_json::from_str(&l).expect("a JSON line"))
        }
    }

    /// A connection [`serve_conn`] serves on `host`.
    fn connection(host: &Arc<Host>) -> Client<tokio::io::DuplexStream> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let (r, w) = tokio::io::split(server);
        tokio::spawn(serve_conn(Served::new(Arc::clone(host)), r, w));
        Client::on(client)
    }

    fn ping(id: i64) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": "ping"}).to_string()
    }

    fn pong(id: i64) -> Option<Value> {
        Some(json!({"jsonrpc": "2.0", "id": id, "result": {}}))
    }

    #[test]
    fn the_flags_are_two_folders_and_nothing_else() {
        let f = |line: &[&str]| flags(&line.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(f(&[]), Ok((None, None)));
        assert_eq!(
            f(&["--workdir", "w", "--statedir", "s"]),
            Ok((Some("s".into()), Some("w".into())))
        );
        for (line, why) in [
            (
                &["--port", "1"][..],
                "fantastic mcp: takes only --statedir and --workdir (got `--port`)",
            ),
            (
                &["--statedir", "s", "--workdir"][..],
                "fantastic mcp: --workdir needs a folder",
            ),
            (
                &["--statedir", ""][..],
                "fantastic mcp: --statedir needs a folder",
            ),
        ] {
            assert_eq!(f(line), Err(why.to_string()), "{line:?}");
        }
    }

    /// A line that is no JSON is answered with the protocol's parse error, an empty one not
    /// at all, and the session goes on.
    #[tokio::test]
    async fn a_line_that_is_not_json_does_not_end_the_session() {
        let host = host(&["mcp"]).await;
        let mut c = connection(&host);
        c.say("  ").await;
        c.say("{nope").await;
        let e = c.hear().await.expect("an answer");
        assert_eq!(
            (&e["id"], &e["error"]["code"]),
            (&Value::Null, &json!(-32700))
        );
        // the parser's own words follow, whatever they are
        let why = e["error"]["message"].as_str().unwrap();
        let what = why.strip_prefix("Parse error: ").unwrap_or_default();
        assert!(!what.is_empty(), "{why}");
        c.say(&ping(2)).await;
        assert_eq!(c.hear().await, pong(2));
    }

    /// Without its one leg a kernel refuses every request with the reason, and takes them
    /// once the leg is there.
    #[tokio::test]
    async fn requests_are_refused_until_the_kernel_has_its_one_leg() {
        let two = host(&["a", "b"]).await;
        assert_eq!(
            check_leg(&two),
            Err("the tree holds 2 `web_mcp.tools` agents (a, b): name one".to_string())
        );
        let host = host(&[]).await;
        let mut c = connection(&host);
        // a notification is never answered: the next line is the request's
        c.say(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .await;
        c.say(&ping(1)).await;
        assert_eq!(
            c.hear().await,
            Some(json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32603,
                "message": "the tree holds no `web_mcp.tools` agent"}}))
        );
        leg_on(&host, "mcp").await;
        assert_eq!(check_leg(&host), Ok("mcp".to_string()));
        c.say(&ping(2)).await;
        assert_eq!(c.hear().await, pong(2));
    }

    /// A setup backend `setup` whose record names `names`, with the MCP agent `setup_mcp`
    /// under it; both as records alone.
    #[cfg(feature = "setup")]
    fn setup_on(host: &Host, names: &str) {
        let put = |id: &str, module: &str, parent: &str, meta: Value| {
            fantastic_kernel::test_support::register(
                &host.kernel,
                fantastic_kernel::Agent::new(
                    AgentId::from(id),
                    Some(module.to_string()),
                    Some(AgentId::from(parent)),
                    meta.as_object().cloned().unwrap(),
                    std::env::temp_dir(),
                    false,
                ),
            );
        };
        let module = fantastic_setup_backend::HANDLER_MODULE;
        let record = json!({"mcp_setup_id": names, "credential_store_id": "keys"});
        put("setup", module, &host.root, record);
        put("setup_mcp", HANDLER_MODULE, "setup", json!({}));
    }

    fn hello(name: &str) -> String {
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-11-25",
            "capabilities": {}, "clientInfo": {"name": name, "version": "1"}}})
        .to_string()
    }

    /// #1479: while a setup's MCP agent is there, a client that connects is its own and is told
    /// how to do the setup; a client that was there before, `fantastic send` and every client
    /// after it are the everyday leg's. When it goes, its clients alone are disconnected.
    #[cfg(feature = "setup")]
    #[tokio::test]
    async fn a_client_is_the_setups_while_its_agent_is_there() {
        let host = host(&["mcp"]).await;
        let told = |hi: &Value| hi["result"]["instructions"].as_str().unwrap().to_string();
        let mut early = connection(&host);
        early.say(&hello("cli")).await;
        assert_eq!(told(&early.hear().await.unwrap()), INSTRUCTIONS);

        setup_on(&host, "setup_mcp");
        assert_eq!(check_leg(&host), Ok("mcp".to_string()), "the everyday one");
        let mut mine = connection(&host);
        mine.say(&hello("cli")).await;
        let text = told(&mine.hear().await.unwrap());
        for part in [
            "\"parent_id\": \"setup\"",
            "\"store\": \"keys\"",
            "mcp (web_mcp)",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let mut send = connection(&host);
        send.say(&hello(crate::send::CLIENT)).await;
        assert_eq!(told(&send.hear().await.unwrap()), INSTRUCTIONS);
        // the setup's leg holds no line on `held`: whose call it is shows
        let call = |id: i64| {
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "send",
                "arguments": {"items": [{"target": "held", "payload": {"type": "nothing"}}]}}})
            .to_string()
        };
        for (c, refused) in [(&mut early, false), (&mut mine, true)] {
            c.say(&call(1)).await;
            c.hear().await.expect("the ack");
            let note = c.hear().await.expect("the settle").to_string();
            assert_eq!(
                note.contains("not_allowed") || note.contains("unknown_agent"),
                refused,
                "{note}"
            );
        }

        let gone = json!({"type": "delete_agent", "id": "setup_mcp"});
        let item = Item::new(AgentId::from(host.root.as_str()), gone);
        fantastic_kernel::test_support::send_settled(&host.kernel, vec![item]).await;
        assert_eq!(mine.hear().await, None, "its client is disconnected");
        mine.say(&ping(3)).await;
        early.say(&ping(2)).await;
        assert_eq!(early.hear().await, pong(2), "another client is not");
        let mut late = connection(&host);
        late.say(&hello("cli")).await;
        assert_eq!(told(&late.hear().await.unwrap()), INSTRUCTIONS);
    }

    /// An MCP agent its parent does not name is an everyday one: two of them are refused.
    #[cfg(feature = "setup")]
    #[tokio::test]
    async fn an_agent_no_record_names_is_no_setups() {
        let host = host(&["mcp"]).await;
        setup_on(&host, "");
        let e = check_leg(&host).unwrap_err();
        assert!(
            e.contains("2 `web_mcp.tools` agents (mcp, setup_mcp)"),
            "{e}"
        );
    }

    /// A client's `notifications/cancelled` ends the call its request started; one that
    /// names no running request changes nothing.
    #[tokio::test]
    async fn a_client_cancels_its_running_call_by_its_request() {
        let host = host(&["mcp"]).await;
        let mut c = connection(&host);
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "send",
            "arguments": {"items": [{"target": "held", "payload": {"type": "hold"}}]}}});
        let cancel = |id: i64| {
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}})
                .to_string()
        };
        c.say(&call.to_string()).await;
        let ack = c.hear().await.expect("the ack");
        let ack: Value =
            serde_json::from_str(ack["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ack["status"], "accepted", "{ack}");

        c.say(&cancel(9)).await;
        c.say(&ping(2)).await;
        assert_eq!(
            c.hear().await,
            pong(2),
            "another request's cancel is not this one's"
        );

        c.say(&cancel(1)).await;
        let note = c.hear().await.expect("the settle");
        assert_eq!(note["method"], fantastic_web_mcp::SETTLE_METHOD);
        assert_eq!(
            (&note["params"]["re"], &note["params"]["status"]),
            (&ack["pid"], &json!("cancelled")),
            "{note}"
        );
    }

    /// When the client's side ends, what it asked is still answered, then the connection ends.
    #[tokio::test]
    async fn the_last_reply_is_written_before_the_connection_ends() {
        let host = host(&["mcp"]).await;
        let mut c = connection(&host);
        c.say(&ping(1)).await;
        c.w.shutdown().await.expect("end of input");
        assert_eq!(c.hear().await, pong(1));
        assert_eq!(c.hear().await, None);
    }

    /// The channel serves until [`close`], which ends its connections too; while it is
    /// served no other kernel can take it.
    #[tokio::test]
    async fn the_channel_is_one_kernels_until_it_is_closed() {
        let dir = std::env::temp_dir().join(format!("fc-mcp-channel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cli = dir.join("cli");
        std::fs::create_dir_all(&cli).unwrap();
        let connect = || crate::local::connect(&cli, crate::local::MCP);

        let first = host(&["mcp"]).await;
        listen(Served::new(Arc::clone(&first)), &cli).expect("listen");
        let mut c = Client::on(connect().await.expect("connect"));
        c.say(&ping(1)).await;
        assert_eq!(c.hear().await, pong(1));

        let second = host(&["mcp"]).await;
        let e = listen(Served::new(Arc::clone(&second)), &cli).unwrap_err();
        assert!(e.starts_with("could not open the MCP channel `"), "{e}");
        c.say(&ping(2)).await;
        assert_eq!(c.hear().await, pong(2), "the first one still serves");

        close(&first.kernel, &cli).await;
        assert_eq!(c.hear().await, None, "a client sees its connection closed");
        assert!(connect().await.is_err(), "nothing listens any more");
        listen(Served::new(Arc::clone(&second)), &cli).expect("free for the next kernel");
        close(&second.kernel, &cli).await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
