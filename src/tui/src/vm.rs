//! THE ONE VIEWMODEL, and nothing that draws on a screen.
//!
//! It owns the `App` — nav state, keys, panels, the kernel's reads — and after
//! every change renders the whole shell into an OFF-SCREEN buffer at the size it
//! was last given; the terminal View draws only from it. (The browser View that
//! drew the same frames is gone: the canvas replaced it, owner 2026-09-30.)
//!
//! Inputs are INTENTS (`VmIn`) from any number of Views — the owner's own
//! terminal and every thin client (`share`): a key or paste event, a resize, a
//! View gone. Nothing else reaches the App. Outputs are [`Frames`] on a
//! `watch` channel: the newest only; a slow View skips to the newest.
//!
//! ONE STATE, A FRAME PER VIEW (owner, 2026-10-02: "show we know MVVM"; "the
//! view is arbitrary"). The shared state is laid out and drawn once per View —
//! a terminal of any size, a thin client, anything that shows the shell — each
//! with ITS OWN derived state (`App::ViewSlots`: its screen, each panel's scroll
//! window and wrap memo), entered before its pass and left after. Every View
//! fits exactly and they all move together. The one thing that cannot have two
//! sizes — a terminal panel's PTY — follows the AUTHORITATIVE View, the latest
//! to resize or type (`effective`, tmux's `latest`); the others draw it as is.
//!
//! There is no default size: nothing is drawn until a View says how big it is.

use std::sync::Arc;
use std::time::Duration;

use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use tokio::sync::{mpsc, watch};

use crate::app::{App, Link};
use crate::env::Paths;
use crate::ev::{Cmd, Ev, Got};
use fantastic_host::Host;

/// 60 Hz: the most often a CHANGE is drawn (requests between ticks coalesce).
const FRAME: Duration = Duration::from_millis(16);
/// An animation alone (the `thinking` flash) redraws at ~30 fps — codex's
/// status line paces itself the same way (`schedule_frame_in(32ms)`).
const ANIM_FRAME: Duration = Duration::from_millis(32);
/// Presence, blink (only while a View is attached).
const TICK: Duration = Duration::from_millis(250);

/// Which View an intent came from: the owner's own terminal is [`LOCAL`];
/// every thin client (`share`) gets its own id.
pub type ViewId = u64;
pub const LOCAL: ViewId = 0;

/// An intent from a View.
#[derive(Debug)]
pub enum VmIn {
    Event(ViewId, crossterm::event::Event),
    Resize(ViewId, u16, u16),
    /// A thin client went away.
    Gone(ViewId),
}

/// Every View's frame: the same state, laid out for each View.
#[derive(Debug, Clone, Default)]
pub struct Frames {
    pub by_view: std::collections::BTreeMap<ViewId, Arc<Frame>>,
}

impl Frames {
    pub fn for_view(&self, v: ViewId) -> Option<Arc<Frame>> {
        self.by_view.get(&v).cloned()
    }
}

/// One rendered screen: the universal view data.
#[derive(Debug, Clone)]
pub struct Frame {
    pub buf: Buffer,
    pub cursor: Option<(u16, u16)>,
    /// Whether clicks are wanted (`App::mouse`): the terminal View captures
    /// the mouse only then, so native copy works when it is off.
    pub mouse: bool,
}

/// How a View reaches the ViewModel.
#[derive(Clone)]
pub struct Handle {
    pub input: mpsc::Sender<VmIn>,
    pub frames: watch::Receiver<Option<Arc<Frames>>>,
}

/// What the ViewModel does once the kernel is up.
#[derive(Debug, Clone)]
pub struct Boot {
    /// Serve the canvas (the `canvas` recipe).
    pub canvas: bool,
    /// `--port`: stored on `web`'s record; a different one overwrites it at boot.
    pub port: Option<u16>,
    /// `--host`: the address `web` binds, stored on its record like `port`.
    pub bind: Option<String>,
    /// `run COMMAND…`: the program the terminal (or a canvas cell) runs.
    pub run: Option<Vec<String>>,
    /// A terminal View is attached (it sizes the ViewModel).
    pub tui: bool,
    /// HEADLESS ONLY: where to say the page's URL, or why there is none. The
    /// process's own stdout from before it was pointed at the kernel log.
    pub announce: Option<Arc<std::fs::File>>,
}

/// Set when the ViewModel stopped because it could not serve at all (the
/// kernel did not boot, or a headless page could not be set up): the process
/// then exits non-zero.
pub static FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn failed() {
    FAILED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// The boot step the command line asked for (`run COMMAND…`) ended: said on the announce
/// line and in the notes; one that cannot be done is a loud stop, like no page.
fn booted(app: &mut App, boot: &Boot, ev: &Ev) {
    let Ev::Boot { result } = ev else {
        return;
    };
    let what = "run";
    match result {
        Ok(said) => {
            boot.say(&format!("fantastic: {said}"));
            app.note(said.clone());
        }
        Err(e) => {
            boot.say(&format!("fantastic: {what}: {e}"));
            app.note(format!("{what}: {e}"));
            failed();
            app.quit = true;
        }
    }
}

/// THE WEB SERVED (`Ev::Served`, the `web` boot's settle; #920): with the canvas asked for,
/// its URL is said and `home` told (a call: its refusal comes back as a note); no page is a
/// loud stop, like a boot step that cannot be done. True once served.
async fn served(
    app: &mut App,
    boot: &Boot,
    host: Option<&Arc<Host>>,
    tx: &mpsc::Sender<Ev>,
    ev: &Ev,
) -> bool {
    let Ev::Served(r) = ev else { return false };
    match r {
        // the web host is up and no canvas recipe ran (it names its own URL below). In a
        // `--headless` run the page is still served, so its URL is said too (#1296); in the
        // terminal UI nothing is said, as before. `/` is not touched: it stays 404 (owner, 2026-12-20).
        Ok(None) => {
            if let Some(h) = host.filter(|_| boot.headless()) {
                say_the_page(h, boot).await;
            }
            true
        }
        Ok(Some(urls)) => {
            boot.say(&format!("fantastic: the canvas: {}", urls.canvas));
            app.note(format!("the canvas: {}", urls.canvas));
            if let Some(h) = host {
                let tx2 = tx.clone();
                crate::kern::user_store::set_canvas(
                    h,
                    &urls.canvas,
                    fantastic_host::cps::done(move |r: Result<(), String>| async move {
                        if let Err(e) = r {
                            let _ = tx2.send(Ev::Note(e)).await;
                        }
                    }),
                )
                .await;
            }
            true
        }
        Err(e) => {
            boot.say(&format!("fantastic: {e}"));
            app.note(e.clone());
            failed();
            app.quit = true;
            false
        }
    }
}

/// `--headless` WITHOUT THE CANVAS RECIPE (#1296): the web host it boots still serves the
/// main canvas's page, so its URL is said on the announce line as `canvas` says it
/// ([`crate::kern::web::ensure`]: the canvas the tree holds, its page under the web host it
/// names). Said only once that web host answers that it is running: a web boot that failed
/// (its port taken) settles the same way, and its record still names the port it asked for.
/// No page there is no stop: why goes to the kernel log. Nothing waits for it.
async fn say_the_page(h: &Arc<Host>, boot: &Boot) {
    let web = fantastic_host::find::canvas(&h.kernel)
        .and_then(|c| fantastic_canvas::link::web_of(&h.kernel, &c));
    let web = match web {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("--headless: no page to name: {e}");
            return;
        }
    };
    let (h2, b) = (Arc::clone(h), boot.clone());
    let asked = web.clone();
    h.operator_then(
        &asked,
        serde_json::json!({"type": "reflect"}),
        move |out| async move {
            let running = Host::read(out)
                .ok()
                .and_then(|r| r.get("running").and_then(serde_json::Value::as_bool));
            if running != Some(true) {
                tracing::warn!("--headless: the web host `{web}` is not serving: no page to name");
                return;
            }
            let say = b.clone();
            crate::kern::web::ensure(
                &h2,
                b.port,
                b.bind.as_deref(),
                fantastic_host::cps::done(
                    move |r: Result<crate::kern::web::Urls, String>| async move {
                        match r {
                            Ok(urls) => say.say(&format!("fantastic: the canvas: {}", urls.canvas)),
                            Err(e) => tracing::warn!("--headless: no page to name: {e}"),
                        }
                    },
                ),
            )
            .await;
        },
    )
    .await;
}

/// Set when the stop was cut (a hang past `STOP_GRACE`; a second stop signal hurries
/// the stop, it does not cut it): the process then exits 1 (#562).
pub static CUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Boot {
    /// `--headless` (the canvas recipe included): no terminal View, the process's own stdout
    /// is the announce line and the message stream.
    fn headless(&self) -> bool {
        self.announce.is_some() && !self.tui
    }

    /// One line, written whole: the stream task and the boot share this file, and
    /// `writeln!` would write the text and its newline apart, so one line could land
    /// inside another (the announce glued to a stream line).
    fn say(&self, line: &str) {
        use std::io::Write;
        if let Some(mut f) = self.announce.as_deref() {
            let _ = f.write_all(format!("{line}\n").as_bytes());
        }
    }
}

/// The ViewModel, created but not yet running.
pub struct Vm {
    input: mpsc::Receiver<VmIn>,
    /// The same input, for the thin clients' Views (`share`).
    input_tx: mpsc::Sender<VmIn>,
    frames: watch::Sender<Option<Arc<Frames>>>,
}

/// Create the ViewModel and the handle every View uses.
pub fn new() -> (Handle, Vm) {
    let (in_tx, input) = mpsc::channel(1024);
    let (frames, f_rx) = watch::channel(None);
    let h = Handle {
        input: in_tx.clone(),
        frames: f_rx,
    };
    (
        h,
        Vm {
            input,
            input_tx: in_tx,
            frames,
        },
    )
}

impl Vm {
    /// Run until the human quits. INLINE, on the caller's task: the `App`'s
    /// panels are not `Send`, so the ViewModel stays on one task and the
    /// Views (which are) are the ones spawned. Returns the final `App`, whose
    /// notes the caller says after restoring its screen.
    pub async fn run(self, app: App, paths: Paths, boot: Boot) -> App {
        run(app, paths, boot, self.input, self.input_tx, self.frames).await
    }
}

async fn run(
    mut app: App,
    paths: Paths,
    boot: Boot,
    mut input: mpsc::Receiver<VmIn>,
    input_tx: mpsc::Sender<VmIn>,
    frames: watch::Sender<Option<Arc<Frames>>>,
) -> App {
    let (tx, mut rx) = mpsc::channel::<Ev>(1024);
    let mut frame = tokio::time::interval(FRAME);
    let mut tick = tokio::time::interval(TICK);
    for i in [&mut frame, &mut tick] {
        i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    }
    // One off-screen terminal per View, and each View's own derived state.
    let mut terms: std::collections::BTreeMap<ViewId, Terminal<TestBackend>> = Default::default();
    let mut slots: std::collections::BTreeMap<ViewId, crate::app::ViewSlots> = Default::default();
    let mut last_drawn = std::time::Instant::now();
    // Every View's size, and the one the screen follows (`effective`).
    let mut sizes: std::collections::BTreeMap<ViewId, (u16, u16)> = Default::default();
    let mut latest: Option<ViewId> = None;
    let mut share: Option<Arc<crate::share::Share>> = None;

    let mut host: Option<Arc<Host>> = None;
    let mut cmds: Option<mpsc::Sender<Cmd>> = None;
    let mut booting = false;
    // the boot's start (`Ev::Started`), taken at the top of the loop, and a web settle that
    // came before it
    let mut up: Option<Result<Arc<Host>, String>> = None;
    let mut held: Vec<Ev> = Vec::new();
    // the MCP channel listens, and the web served: each half of `notify_ready`
    let mut mcp_up = false;
    let mut web_up = false;
    // A SIGNAL IS A QUIT, the same quit a key makes: the kernel shuts down in
    // its own order and the lock is released. Without this, `kill` on a
    // headless `fantastic canvas` left the lock file behind (measured).
    let mut term_sig = crate::sys::terminate().expect("SIGTERM handler");
    let mut int_sig = crate::sys::interrupt().expect("SIGINT handler");
    let mut hup_sig = crate::sys::hangup().expect("SIGHUP handler");
    // the boot's answer (`Ev::Started`) is still to come
    let mut starting = true;

    loop {
        // BOOT, once, as soon as the directory is seeded — BEFORE the wait: with
        // nothing attached (headless) no branch fires, so it must not wait for one (see `run.rs` history:
        // the order is the kernel daemon's own).
        if host.is_none() && !booting {
            booting = true;
            if let Err(e) = crate::tty::redirect_std_to(&paths.cli.join("kernel.log")) {
                app.note(format!("{e}"));
            }
            // THE ONE BOOT (`kern::host::boot_all`): the kernel, the canvas when asked, the
            // grant watch. No page is fatal: a served-but-dead page is worse than a loud
            // stop; the reason is said on the way out.
            // the web boot's settle comes later, as `Ev::Served` (#920: nothing waits for it)
            // Without the canvas no page was asked for: the run goes on with no web, and the
            // refusal is in the kernel log.
            let tx_served = tx.clone();
            let canvas = boot.canvas;
            let served = fantastic_host::cps::done(
                move |r: Result<Option<crate::kern::web::Urls>, String>| async move {
                    let r = if canvas { r } else { r.or(Ok(None)) };
                    let _ = tx_served.send(Ev::Served(r)).await;
                },
            );
            // the kernel up and its agents booted comes later too, as `Ev::Started`
            let tx_started = tx.clone();
            let started =
                fantastic_host::cps::done(move |r: Result<Arc<Host>, String>| async move {
                    let _ = tx_started
                        .send(Ev::Started(r.map(crate::ev::Started)))
                        .await;
                });
            crate::kern::host::boot_all(
                &paths,
                crate::extras(),
                boot.port,
                boot.bind.clone(),
                boot.canvas,
                started,
                served,
            )
            .await;
        }
        // THE KERNEL IS UP (`Ev::Started`, taken below): the shell links to it
        if let Some(r) = up.take() {
            match r {
                Ok(h) => {
                    app.cfg = h.cfg.clone();
                    app.link = Link::Up;
                    crate::kern::runner::spawn_row_tail(
                        Arc::clone(&h),
                        tx.clone(),
                        h.kernel.rows.next_id() - 1,
                    );
                    crate::kern::runner::spawn_fork_ends(&h, tx.clone());
                    crate::kern::runner::spawn_row_watch(Arc::clone(&h), tx.clone()).await;
                    crate::kern::runner::subscribe_state(&h, tx.clone());
                    cmds = Some(crate::kern::runner::spawn(Arc::clone(&h), tx.clone()));
                    // `run COMMAND…`: with or without the canvas. One that cannot be done is a
                    // loud stop, like no page. It says how it ended when its calls settled (an
                    // `Ev::Boot`, said below)
                    if let Some(argv) = &boot.run {
                        let tx2 = tx.clone();
                        let line = argv.join(" ");
                        if boot.canvas {
                            crate::kern::terminal::canvas_cell(
                                &h,
                                argv,
                                fantastic_host::cps::done(
                                    move |r: Result<String, String>| async move {
                                        let result = r.map(|cell| {
                                            format!("`{line}` runs in the canvas cell `{cell}`")
                                        });
                                        let _ = tx2.send(Ev::Boot { result }).await;
                                    },
                                ),
                            )
                            .await;
                        } else {
                            let host = Arc::clone(&h);
                            crate::kern::terminal::run_cell(
                                &h,
                                argv,
                                fantastic_host::cps::done(
                                    move |r: Result<String, String>| async move {
                                        // the tree first: it gives the cell its pane
                                        if let (Ok(cell), Some(t)) = (&r, host.tree()) {
                                            let _ = tx2.send(Ev::Got(Got::Tree(t))).await;
                                            let _ =
                                                tx2.send(Ev::Got(Got::RunCell(cell.clone()))).await;
                                        }
                                        let result = r.map(|cell| {
                                            format!("`{line}` runs in the terminal cell `{cell}`")
                                        });
                                        let _ = tx2.send(Ev::Boot { result }).await;
                                    },
                                ),
                            )
                            .await;
                        }
                    }
                    // HEADLESS: the kernel's message stream is the whole output.
                    if boot.headless() {
                        spawn_stream(Arc::clone(&h), boot.clone());
                    }
                    // THE TUI CHANNEL: a second `fantastic` here is a thin client
                    // of THIS ViewModel.
                    match crate::share::listen(
                        input_tx.clone(),
                        frames.subscribe(),
                        boot.tui,
                        &paths.cli,
                    ) {
                        Ok(s) => share = Some(s),
                        Err(e) => {
                            boot.say(&format!("fantastic: {e}"));
                            app.note(e);
                        }
                    }
                    // THE MCP CHANNEL: a coding CLI's `fantastic mcp` attaches here.
                    match crate::mcp::listen(crate::mcp::Served::new(Arc::clone(&h)), &paths.cli) {
                        // the MCP channel listens; ready, for a `Type=notify` unit, once the
                        // web serves too (`Ev::Served`)
                        Ok(_) => mcp_up = true,
                        Err(e) => {
                            boot.say(&format!("fantastic: {e}"));
                            app.note(e);
                        }
                    }
                    host = Some(h);
                    for c in [Cmd::RootReflect, Cmd::Tree, Cmd::Agents, Cmd::Ps] {
                        app.push(c);
                    }
                    dispatch(&mut app, &cmds);
                }
                Err(e) => {
                    boot.say(&format!("fantastic: {e}"));
                    app.note(e.to_string());
                    failed();
                    app.quit = true;
                }
            }
            // a web settle that came before the start is said now, with the host
            for ev in std::mem::take(&mut held) {
                web_up |= served(&mut app, &boot, host.as_ref(), &tx, &ev).await;
                app.apply(ev);
            }
            if mcp_up && web_up {
                crate::sys::notify_ready();
                mcp_up = false;
            }
            dispatch(&mut app, &cmds);
        }
        // A REFUSED START ENDS HERE: with no View and no kernel nothing below would wake
        if app.quit {
            break;
        }

        tokio::select! {
            biased;

            _ = term_sig.recv() => app.quit = true,
            _ = int_sig.recv() => app.quit = true,
            _ = hup_sig.recv() => app.quit = true,

            // NO IDLE WAKEUPS (owner 2026-10-08): a frame only while a View is
            // attached and something is dirty or animating; the tick (the caret,
            // presence) only while a View is attached. Headless, nothing ticks.
            _ = frame.tick(), if !sizes.is_empty() && (app.dirty || app.animating()) => {
                let anim_due = app.animating() && last_drawn.elapsed() >= ANIM_FRAME;
                if !sizes.is_empty() && (app.dirty || anim_due) {
                    last_drawn = std::time::Instant::now();
                    terms.retain(|v, _| sizes.contains_key(v));
                    slots.retain(|v, _| sizes.contains_key(v));
                    // the authoritative View LAST, so what a key acts on between
                    // passes is the latest View's
                    let mut order: Vec<ViewId> = sizes.keys().copied().filter(|v| Some(*v) != latest).collect();
                    order.extend(latest.filter(|v| sizes.contains_key(v)));
                    let mut by_view = std::collections::BTreeMap::new();
                    for view in order {
                        let (w, h) = sizes[&view];
                        let t = terms
                            .entry(view)
                            .or_insert_with(|| Terminal::new(TestBackend::new(w, h)).expect("off-screen terminal"));
                        if t.size().map(|s| (s.width, s.height)).ok() != Some((w, h)) {
                            t.backend_mut().resize(w, h);
                            let _ = t.clear();
                        }
                        app.enter(slots.remove(&view).unwrap_or_default());
                        // the keys' help says what a quit does in THIS terminal
                        app.remote = view != LOCAL;
                        crate::ui::layout(&mut app, ratatui::layout::Rect::new(0, 0, w, h), latest == Some(view));
                        let buf = t
                            .draw(|f| crate::ui::draw(f, &app))
                            .expect("the off-screen backend cannot fail")
                            .buffer
                            .clone();
                        app.remote = false;
                        slots.insert(view, app.leave());
                        let b = t.backend();
                        let cursor = b.cursor_visible().then(|| {
                            let p = b.cursor_position();
                            (p.x, p.y)
                        });
                        by_view.insert(view, Arc::new(Frame { buf, cursor, mouse: app.mouse }));
                    }
                    frames.send_replace(Some(Arc::new(Frames { by_view })));
                    app.dirty = false;
                    dispatch(&mut app, &cmds);
                }
            }

            maybe = input.recv() => match maybe {
                Some(VmIn::Event(view, e)) => {
                    if !matches!(e, crossterm::event::Event::FocusLost | crossterm::event::Event::FocusGained) && latest != Some(view) {
                        latest = Some(view);
                        app.dirty = true;
                    }
                    // a key acts on what THIS View shows: its own derived state
                    // and layout first, kept again after
                    app.enter(slots.remove(&view).unwrap_or_default());
                    if let Some(&(w, h)) = sizes.get(&view) {
                        crate::ui::layout(&mut app, ratatui::layout::Rect::new(0, 0, w, h), latest == Some(view));
                    }
                    app.remote = view != LOCAL;
                    app.apply(Ev::Term(e));
                    app.pump();
                    app.remote = false;
                    slots.insert(view, app.leave());
                    if std::mem::take(&mut app.detach) {
                        if let Some(s) = &share {
                            s.detach(view, "detached; the kernel keeps running");
                        }
                    }
                    dispatch(&mut app, &cmds);
                }
                Some(VmIn::Resize(view, w, h)) => {
                    let first = sizes.is_empty();
                    sizes.insert(view, (w, h));
                    latest = Some(view);
                    app.dirty = true;
                    // the first View catches up on what went by unread
                    if first {
                        app.pump();
                        dispatch(&mut app, &cmds);
                    }
                }
                Some(VmIn::Gone(view)) => {
                    sizes.remove(&view);
                    if latest == Some(view) {
                        latest = sizes.contains_key(&LOCAL).then_some(LOCAL);
                    }
                    app.dirty = true;
                }
                None => break,
            },

            Some(ev) = rx.recv() => {
                let mut evs = vec![ev];
                while let Ok(more) = rx.try_recv() {
                    evs.push(more);
                }
                for ev in evs {
                    match ev {
                        // the start is taken at the top of the loop
                        Ev::Started(r) => {
                            starting = false;
                            up = Some(r.map(|s| s.0));
                        }
                        // the web served before the start: held until the host is known
                        Ev::Served(_) if host.is_none() => held.push(ev),
                        ev => {
                            web_up |= served(&mut app, &boot, host.as_ref(), &tx, &ev).await;
                            booted(&mut app, &boot, &ev);
                            app.apply(ev);
                        }
                    }
                }
                if mcp_up && web_up {
                    // serving, and the MCP channel listens: ready, once
                    crate::sys::notify_ready();
                    mcp_up = false;
                }
                // what those events made due is read now — only for a View to
                // draw: headless, nothing is shown, so nothing is read (each read
                // is a row-store scan that keystrokes would queue behind); the
                // stamps the events cleared stay cleared until a View attaches
                if !sizes.is_empty() {
                    app.pump();
                }
                dispatch(&mut app, &cmds);
            }

            _ = tick.tick(), if !sizes.is_empty() => {
                app.on_tick();
                dispatch(&mut app, &cmds);
            }

        }

        if app.quit {
            break;
        }
    }

    if let Some(c) = &cmds {
        let _ = c.try_send(Cmd::Quit);
    }
    // A second signal. A hangup is not one: a closing terminal may send several
    let mut second = std::pin::pin!(async {
        tokio::select! { _ = term_sig.recv() => {}, _ = int_sig.recv() => {} }
    });
    // A QUIT DURING THE BOOT: what it started is stopped like any kernel, so its answer is
    // taken first; a second signal, or the stop's own budget, ends the wait
    let mut budget = std::pin::pin!(tokio::time::sleep(crate::kern::host::STOP_GRACE));
    while starting {
        tokio::select! {
            ev = rx.recv() => match ev {
                Some(Ev::Started(r)) => {
                    starting = false;
                    up = Some(r.map(|s| s.0));
                }
                Some(_) => {}
                None => starting = false,
            },
            () = async { tokio::select! { () = &mut second => {}, () = &mut budget => {} } } => {
                app.note("the stop was cut (the kernel was still starting)");
                CUT.store(true, std::sync::atomic::Ordering::SeqCst);
                drop(frames);
                return app;
            }
        }
    }
    match up.take() {
        Some(Ok(h)) => host = Some(h),
        Some(Err(e)) => {
            boot.say(&format!("fantastic: {e}"));
            app.note(e);
            failed();
        }
        None => {}
    }
    if let Some(h) = &host {
        // a person at the TUI waits a short while for running calls, then the stop hurries;
        // a headless stop keeps the full quiet of the 120 s budget (#1153)
        let quiet = if boot.tui {
            fantastic_kernel::kernel::INTERACTIVE_QUIET
        } else {
            fantastic_kernel::kernel::QUIET_TIMEOUT
        };
        match crate::kern::host::stop_bounded(
            &h.kernel,
            crate::kern::host::stop(&h.kernel, quiet),
            second,
            crate::kern::host::STOP_GRACE,
            &paths.store,
        )
        .await
        {
            crate::kern::host::Stopped::Clean => {
                crate::mcp::close(&h.kernel, &paths.cli).await;
                crate::share::close(&paths.cli);
            }
            crate::kern::host::Stopped::Cut => {
                crate::mcp::close(&h.kernel, &paths.cli).await;
                crate::share::close(&paths.cli);
                app.note(format!(
                    "the stop was cut (a hang past {:?})",
                    crate::kern::host::STOP_GRACE
                ));
                CUT.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }
    // Dropping the sender tells every View the ViewModel is gone.
    drop(frames);
    app
}

/// The one place a `Cmd` leaves the app.
fn dispatch(app: &mut App, cmds: &Option<mpsc::Sender<Cmd>>) {
    let out = app.drain_cmds();
    if out.is_empty() {
        return;
    }
    let Some(tx) = cmds else {
        return;
    };
    for c in out {
        if let Err(e) = tx.try_send(c.clone()) {
            if c.is_act() {
                app.note(format!(
                    "{:?} was not sent: the command queue is full ({e})",
                    c.what()
                ));
            }
        }
    }
}

/// `--headless`: one line per row, as it lands. The kernel's execution rows come
/// off its row tail; an agent's own rows come from its row event (the shell
/// sends the `subscribe` of every agent's view, at boot or when it is made) — a digest, so the line names the row and
/// its size, never its content.
fn spawn_stream(h: Arc<Host>, boot: Boot) {
    let tail_boot = boot.clone();
    let hh = Arc::clone(&h);
    tokio::spawn(async move {
        let mut tail = hh.kernel.tail_rows(hh.kernel.rows.next_id() - 1);
        // The row rides the tail: the flusher may drop it from RAM before this
        // task reads a burst, and a read by id would lose the line.
        while let Some((_, row)) = tail.recv_row().await {
            tail_boot.say(&stream_line(&serde_json::Value::Object(row)));
        }
    });
    let w = fantastic_kernel::AgentId::from(format!("{}#stream", h.cfg.client_id).as_str());
    let mut rx = h.kernel.ensure_inbox(&w);
    // the agents made from now on, taken before the ones there are listed, so none is missed
    let (made, mut agents) = mpsc::unbounded_channel();
    let later = made.clone();
    h.kernel
        .add_state_subscriber(Arc::new(move |ev: &serde_json::Value, _body| {
            if ev["kind"] == "added" {
                if let Some(id) = ev["agent_id"].as_str() {
                    let _ = later.send(id.to_string());
                }
            }
        }));
    for agent in h.kernel.agent_ids() {
        let _ = made.send(agent.0);
    }
    tokio::spawn(async move {
        while let Some(agent) = agents.recv().await {
            let (h2, who, watcher) = (Arc::clone(&h), agent.clone(), w.0.clone());
            h.subscribe_then(&agent, move |call| async move {
                if let Some(call) = call {
                    h2.operator_then(&who, call.payload(Some(&watcher)), |_| async {})
                        .await;
                }
            })
            .await;
        }
    });
    tokio::spawn(async move {
        while let Some(item) = rx.recv().await {
            let p = &item.payload;
            if p.get("type").and_then(serde_json::Value::as_str) != Some("row") {
                continue;
            }
            let mut row = p["row"].clone();
            row["agent"] = p["source"].clone();
            boot.say(&stream_line(&row));
        }
    });
}

/// `[<id>] <agent> <kind|role> <verb>? (by <caller>)? · <first line of content>`: a call
/// row names the agent that made it.
pub fn stream_line(row: &serde_json::Value) -> String {
    let s = |k: &str| row.get(k).and_then(serde_json::Value::as_str).unwrap_or("");
    let what = if s("kind").is_empty() {
        s("role")
    } else {
        s("kind")
    };
    let head = crate::tags::head_of(row, s("agent"));
    let mut line = format!(
        "[{}] {} {}",
        row.get("id").map(|v| v.to_string()).unwrap_or_default(),
        s("agent"),
        what
    );
    if !s("verb").is_empty() {
        line.push(' ');
        line.push_str(s("verb"));
    }
    if !s("caller").is_empty() {
        line.push_str(" by ");
        line.push_str(s("caller"));
    }
    if !head.is_empty() {
        line.push_str(" · ");
        line.extend(head.chars().take(160));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stream_line_says_who_what_and_the_first_line() {
        let row =
            json!({"id": 12, "agent": "ai", "role": "assistant", "content": "I'll scan it.\nmore"});
        assert_eq!(stream_line(&row), "[12] ai assistant · I'll scan it.");
        let call = json!({"id": 13, "agent": "files", "kind": "call", "verb": "list"});
        assert_eq!(stream_line(&call), "[13] files call list");
        let by = json!({"id": 14, "agent": "canvas_root", "kind": "call", "verb": "move", "caller": "canvas_ws"});
        assert_eq!(stream_line(&by), "[14] canvas_root call move by canvas_ws");
    }

    /// #1328: an agent made while the stream runs has its own messages in it.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_stream_shows_the_messages_of_an_agent_made_after_its_start() {
        use std::io::BufRead;
        let (host, dir) = crate::kern::runner::channel_tests::world("stream").await;
        let (theirs, ours) = std::os::unix::net::UnixStream::pair().unwrap();
        let (tx, mut lines) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for l in std::io::BufReader::new(theirs)
                .lines()
                .map_while(Result::ok)
            {
                let _ = tx.send(l);
            }
        });
        let boot = Boot {
            canvas: false,
            port: None,
            bind: None,
            run: None,
            tui: false,
            announce: Some(Arc::new(std::os::fd::OwnedFd::from(ours).into())),
        };
        spawn_stream(Arc::clone(&host), boot);
        let mut until = async |what: &str| {
            let seen = async { while !lines.recv().await.expect("the stream").contains(what) {} };
            tokio::time::timeout(Duration::from_secs(10), seen)
                .await
                .unwrap_or_else(|_| panic!("no line with `{what}`"));
        };
        let made = fantastic_host::cps::op(
            &host,
            "kernel",
            json!({"type": "create_agent", "parent_id": "kernel", "id": "later",
                   "handler_module": fantastic_ai_core::chat_bundle::HANDLER_MODULE,
                   "memory_store_id": "memory", "can": {"memory": {"call": ["*"]}}}),
        )
        .await;
        assert!(made.result.get("error").is_none(), "{:?}", made.result);
        until(" later call watch").await;
        // the line says the watch was asked, not that it is in place: a message is sent until
        // the stream has one
        let seen = until(" later user");
        tokio::pin!(seen);
        loop {
            let sent = fantastic_host::cps::op(
                &host,
                "later",
                json!({"type": "send", "text": "hello", "client_id": "t", "to": ["later"]}),
            )
            .await;
            assert_eq!(sent.result["accepted"], json!(true), "{:?}", sent.result);
            if tokio::time::timeout(Duration::from_millis(300), &mut seen)
                .await
                .is_ok()
            {
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lines_said_from_two_threads_never_land_inside_each_other() {
        // the boot's announce and the stream task share one file
        let path = std::env::temp_dir().join(format!("fantastic-say-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        let boot = Boot {
            canvas: false,
            port: None,
            bind: None,
            run: None,
            tui: false,
            announce: Some(Arc::new(file)),
        };
        let threads: Vec<_> = ["[1] ai call write", "fantastic: the canvas: http://x/"]
            .into_iter()
            .map(|line| {
                let boot = boot.clone();
                std::thread::spawn(move || (0..2000).for_each(|_| boot.say(line)))
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(text.lines().count(), 4000);
        assert!(text
            .lines()
            .all(|l| l == "[1] ai call write" || l == "fantastic: the canvas: http://x/"));
    }

    #[test]
    fn each_view_gets_the_frame_laid_out_for_it() {
        let frame = |w| {
            Arc::new(Frame {
                buf: Buffer::empty(ratatui::layout::Rect::new(0, 0, w, 1)),
                cursor: None,
                mouse: false,
            })
        };
        let f = Frames {
            by_view: [(LOCAL, frame(120)), (3, frame(50))].into(),
        };
        let width = |v| f.for_view(v).map(|f| f.buf.area.width);
        assert_eq!((width(LOCAL), width(3)), (Some(120), Some(50)));
        assert_eq!(width(4), None, "a View not laid out yet has no frame");
    }

    /// A boot that announces into a file, and what it said there.
    fn announcing(tag: &str) -> (Boot, impl Fn() -> String) {
        let path = std::env::temp_dir().join(format!("fc-vm-{tag}-{}.log", std::process::id()));
        let boot = Boot {
            canvas: true,
            port: None,
            bind: None,
            run: None,
            tui: false,
            announce: Some(Arc::new(std::fs::File::create(&path).unwrap())),
        };
        (boot, move || {
            let said = std::fs::read_to_string(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            said
        })
    }

    /// The boot's two later answers: what it did is said and the run goes on; what it could
    /// not do is said on the announce line and in the notes, and the process ends as failed.
    #[tokio::test]
    async fn a_boot_step_that_cannot_be_done_is_said_and_stops_the_run() {
        let (tx, _rx) = mpsc::channel(8);
        let (boot, said) = announcing("steps");
        let mut app = App::new();
        booted(
            &mut app,
            &boot,
            &Ev::Boot {
                result: Ok("`htop` runs".into()),
            },
        );
        let urls = crate::kern::web::Urls {
            canvas: "http://127.0.0.1:1/c/".into(),
        };
        assert!(served(&mut app, &boot, None, &tx, &Ev::Served(Ok(Some(urls)))).await);
        assert!(!served(&mut app, &boot, None, &tx, &Ev::Note("x".into())).await);
        assert_eq!(
            app.notes,
            ["`htop` runs", "the canvas: http://127.0.0.1:1/c/"]
        );
        assert_eq!(
            said(),
            "fantastic: `htop` runs\nfantastic: the canvas: http://127.0.0.1:1/c/\n"
        );
        let failed = || FAILED.swap(false, std::sync::atomic::Ordering::SeqCst);
        assert!(!app.quit && !failed());

        let (boot, said) = announcing("refused");
        let no = Ev::Boot {
            result: Err("no canvas".into()),
        };
        booted(&mut app, &boot, &no);
        assert!(app.quit && failed(), "a refused `run` stops the process");
        let mut app = App::new();
        assert!(
            !served(
                &mut app,
                &boot,
                None,
                &tx,
                &Ev::Served(Err("port taken".into()))
            )
            .await
        );
        assert!(app.quit && failed(), "so does a page that is not served");
        assert_eq!(app.notes, ["port taken"]);
        assert_eq!(said(), "fantastic: run: no canvas\nfantastic: port taken\n");
    }

    /// The canvas is served and `home` cannot be told: the refusal comes back as a note, and
    /// the canvas stays served.
    #[tokio::test]
    async fn a_home_that_cannot_be_told_of_the_canvas_is_a_note_not_a_stop() {
        let dir = std::env::temp_dir().join(format!("fc-vm-home-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let host = Arc::new(crate::kern::web::canvas_tree_tests::harness(&dir));
        let (tx, mut rx) = mpsc::channel(8);
        let (boot, said) = announcing("home");
        let mut app = App::new();
        let up = Ev::Served(Ok(Some(crate::kern::web::Urls {
            canvas: "http://127.0.0.1:1/c/".into(),
        })));
        assert!(served(&mut app, &boot, Some(&host), &tx, &up).await);
        let told = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv());
        let Some(Ev::Note(n)) = told.await.expect("the refusal came back (hang guard)") else {
            panic!("no note")
        };
        assert_eq!(n, "the tree holds no `user_store.tools` agent");
        assert!(!app.quit);
        assert_eq!(said(), "fantastic: the canvas: http://127.0.0.1:1/c/\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A full command queue: a person's act that was not sent is said; a read is not (it is
    /// asked again).
    #[test]
    fn an_act_the_queue_has_no_room_for_is_said() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut app = App::new();
        for c in [
            Cmd::Tree,
            Cmd::Ps,
            Cmd::Send {
                target: "ai".into(),
                payload: json!({"type": "send", "text": "hi"}),
                panel: false,
            },
        ] {
            app.push(c);
        }
        dispatch(&mut app, &Some(tx));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Tree)));
        assert!(rx.try_recv().is_err(), "room for one");
        assert_eq!(app.notes.len(), 1, "{:?}", app.notes);
        assert!(app.notes[0].starts_with("Send was not sent: the command queue is full"));
        assert!(app.drain_cmds().is_empty());
    }
}
