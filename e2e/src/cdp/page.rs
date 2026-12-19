//! One CDP page: `Page` and `attach` of the canvas rig, over tokio-tungstenite.
//!
//! Every call waits for its own reply (and no call waits unbounded: Chrome must send
//! ANYTHING — a reply or an event — within [`REPLY_S`] seconds); console errors and
//! uncaught exceptions are collected for the verdict. Events are read inside the
//! receive loop of whatever call is pending, as the earlier client did, so a call that
//! runs out has read everything Chrome sent up to its timeout.
//!
//! A `Page` takes `&self` everywhere (one socket, calls serialised by a lock), so a
//! probe shares it freely with its helper functions.

use super::chrome::Chrome;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// How long a CDP call waits for Chrome to send ANYTHING (a reply or an event).
pub const REPLY_S: u64 = 30;
/// What a call that got no reply shows (#88): the page's last console lines kept,
/// and the first characters of the expression it sent and of each line.
pub const CONSOLE_KEPT: usize = 8;
/// See [`CONSOLE_KEPT`].
pub const EXPR_SHOWN: usize = 120;

/// An element's box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Left.
    pub x: f64,
    /// Top.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

impl Rect {
    /// The box's centre.
    #[must_use]
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// Has a size (something shown).
    #[must_use]
    pub fn shown(&self) -> bool {
        self.w > 0.0 && self.h > 0.0
    }
}

/// The in-page wait of [`Page::until`]: a function of the guard in ms; it answers at the
/// next mutation of the document or of any open shadow root, or at the sixth next frame.
const PAGE_EVENT_JS: &str = "((ms) => new Promise((res) => { const mos = []; let done = false, n = 0; const fin = () => { if (done) return; done = true; mos.forEach((m) => m.disconnect()); res(true); }; const seen = new WeakSet(); const walk = (root) => { if (seen.has(root)) return; seen.add(root); const mo = new MutationObserver(fin); mo.observe(root, {subtree: true, childList: true, attributes: true, characterData: true}); mos.push(mo); for (const el of root.querySelectorAll('*')) if (el.shadowRoot) walk(el.shadowRoot); }; walk(document); const tick = () => { if (done) return; if (++n >= 6) fin(); else requestAnimationFrame(tick); }; requestAnimationFrame(tick); setTimeout(fin, ms); }))";

/// The in-page wait of [`Page::settled`].
const SETTLED_JS: &str = "(async () => { const frame = () => new Promise((r) => requestAnimationFrame(r)); await frame(); await frame(); const roots = []; const walk = (root) => { roots.push(root); for (const el of root.querySelectorAll('*')) if (el.shadowRoot) walk(el.shadowRoot); }; walk(document); const anims = roots.flatMap((r) => (r.getAnimations ? r.getAnimations() : [])).filter((a) => { const t = a.effect && a.effect.getComputedTiming ? a.effect.getComputedTiming() : null; return !t || Number.isFinite(t.endTime); }); await Promise.allSettled(anims.map((a) => a.finished)); await frame(); return true; })()";

/// Whether a CDP error says the page's document went away under the call (a navigation).
fn lost_context(e: &str) -> bool {
    [
        "Execution context was destroyed",
        "Cannot find context",
        "Inspected target navigated",
        "Cannot find default execution context",
    ]
    .iter()
    .any(|m| e.contains(m))
}

/// A bound in seconds in its shortest form (`10`, `0.5`).
fn g(x: f64) -> String {
    let s = format!("{x}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

fn squeeze(s: &str, n: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(n)
        .collect()
}

/// What a probe may ask the page to keep, and what it kept (the `hasattr` extras of
/// the page).
#[derive(Default)]
struct Shared {
    logs: Vec<String>,
    misses: Vec<String>,
    console: VecDeque<String>,
    loading: HashMap<String, Instant>,
    main_frame: Option<String>,
    main_url: String,
    /// every received ws frame's payload, whole (`Network` enabled before the page opens)
    ws_received: Option<Vec<String>>,
    trace: Option<Vec<Value>>,
    trace_done: bool,
    /// a boot trace: every ws frame's head, each way
    ws_log: Option<Vec<String>>,
    /// frames and payload bytes, `[in, out]`
    ws_frames: Option<[(u64, u64); 2]>,
    navigations: Option<Vec<String>>,
    nested_navigations: Option<Vec<String>>,
    main_frame_id: Option<String>,
    mark: Option<Arc<dyn Fn() -> String + Send + Sync>>,
}

/// One attached CDP page target.
pub struct Page {
    ws: tokio::sync::Mutex<Ws>,
    n: std::sync::atomic::AtomicU64,
    t0: Instant,
    st: Mutex<Shared>,
}

/// A probe's CDP session: the page's top session only, or a flattened child session.
fn frame_id(m: &Value) -> Option<u64> {
    m.get("id").and_then(Value::as_u64)
}

impl Page {
    /// Connect to a page target's debugger socket (`ws://…/devtools/page/<id>`).
    ///
    /// # Errors
    /// A refused connection.
    pub async fn connect(url: &str) -> crate::Result<Self> {
        let cfg = WebSocketConfig {
            max_message_size: None,
            max_frame_size: None,
            ..WebSocketConfig::default()
        };
        let (ws, _) = tokio::time::timeout(
            Duration::from_secs(10),
            tokio_tungstenite::connect_async_with_config(url, Some(cfg), false),
        )
        .await
        .map_err(|_| format!("no upgrade on {url} in 10 s"))??;
        Ok(Self {
            ws: tokio::sync::Mutex::new(ws),
            n: std::sync::atomic::AtomicU64::new(0),
            t0: Instant::now(),
            st: Mutex::new(Shared::default()),
        })
    }

    /// Close the socket.
    pub async fn close(&self) {
        let _ = self.ws.lock().await.close(None).await;
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.st.lock().expect("page state")
    }

    // ── what the page kept ────────────────────────────────────────────────────
    /// The console errors and uncaught exceptions so far (`ERR …`, `EXC …`).
    #[must_use]
    pub fn logs(&self) -> Vec<String> {
        self.shared().logs.clone()
    }

    /// Forget them (`page.logs.clear()`).
    pub fn clear_logs(&self) {
        self.shared().logs.clear();
    }

    /// Every `until` that ran out, as it happened (a failure's timeline).
    #[must_use]
    pub fn misses(&self) -> Vec<String> {
        self.shared().misses.clone()
    }

    /// Where the host's log stands, for `misses` (`pg.mark = rig.log_at`).
    pub fn set_mark(&self, f: impl Fn() -> String + Send + Sync + 'static) {
        self.shared().mark = Some(Arc::new(f));
    }

    /// Seconds since the page opened.
    #[must_use]
    pub fn age(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    /// Start keeping every received ws frame's payload (`pg.ws_received = []`).
    pub fn keep_ws_received(&self) {
        self.shared().ws_received = Some(Vec::new());
    }

    /// The received ws payloads kept, left in place.
    #[must_use]
    pub fn ws_received(&self) -> Vec<String> {
        self.shared().ws_received.clone().unwrap_or_default()
    }

    /// Start keeping a trace (`Tracing.dataCollected` values).
    pub fn keep_trace(&self) {
        let mut s = self.shared();
        s.trace = Some(Vec::new());
        s.trace_done = false;
    }

    /// The trace events so far, and whether `Tracing.tracingComplete` arrived.
    #[must_use]
    pub fn trace(&self) -> (Vec<Value>, bool) {
        let s = self.shared();
        (s.trace.clone().unwrap_or_default(), s.trace_done)
    }

    /// Start keeping a boot trace of every ws frame's head, each way (`CANVAS_WS_LOG`).
    pub fn keep_ws_log(&self) {
        self.shared().ws_log = Some(Vec::new());
    }

    /// The boot trace kept.
    #[must_use]
    pub fn ws_log(&self) -> Option<Vec<String>> {
        self.shared().ws_log.clone()
    }

    /// Start counting the page's ws traffic: `[in, out]` of `(frames, payload bytes)`.
    pub fn count_ws_frames(&self) {
        self.shared().ws_frames = Some([(0, 0), (0, 0)]);
    }

    /// The ws traffic counted: `[in, out]` of `(frames, payload bytes)`.
    #[must_use]
    pub fn ws_frames(&self) -> [(u64, u64); 2] {
        self.shared().ws_frames.unwrap_or_default()
    }

    /// The page's own child frames' navigations (urls).
    #[must_use]
    pub fn navigations(&self) -> Vec<String> {
        self.shared().navigations.clone().unwrap_or_default()
    }

    /// The navigations of frames nested inside those.
    #[must_use]
    pub fn nested_navigations(&self) -> Vec<String> {
        self.shared().nested_navigations.clone().unwrap_or_default()
    }

    // ── the call ──────────────────────────────────────────────────────────────
    /// One CDP command on the top session.
    ///
    /// # Errors
    /// Chrome's error answer, or no word from Chrome in [`REPLY_S`] s (with the page's
    /// state), or the socket closing.
    pub async fn cdp(&self, method: &str, params: Value) -> crate::Result<Value> {
        self.call(method, params, None, Duration::from_secs(REPLY_S))
            .await
    }

    /// One CDP command on a flattened child SESSION (an out-of-process frame) when
    /// `session` is named, bounded by `timeout` per read.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn call(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> crate::Result<Value> {
        let me = self.n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let sent = Instant::now();
        let mut msg = json!({"id": me, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let mut ws = self.ws.lock().await;
        // the whole call is bounded too: a page that keeps logging never starves the
        // deadline (each read is bounded by `timeout`, the call by four of them)
        let overall = Instant::now() + timeout * 4;
        tokio::time::timeout(timeout, ws.send(Message::Text(msg.to_string())))
            .await
            .map_err(|_| {
                self.no_reply(
                    method,
                    &params,
                    sent.elapsed().as_secs_f64(),
                    timeout.as_secs_f64(),
                )
            })??;
        loop {
            let left = overall.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(self
                    .no_reply(
                        method,
                        &params,
                        sent.elapsed().as_secs_f64(),
                        timeout.as_secs_f64(),
                    )
                    .into());
            }
            let raw = match tokio::time::timeout(timeout.min(left), ws.next()).await {
                Err(_) => {
                    return Err(self
                        .no_reply(
                            method,
                            &params,
                            sent.elapsed().as_secs_f64(),
                            timeout.as_secs_f64(),
                        )
                        .into())
                }
                Ok(None) => return Err(format!("{method}: the page's socket closed").into()),
                Ok(Some(Err(e))) => return Err(format!("{method}: {e}").into()),
                Ok(Some(Ok(m))) => m,
            };
            let text = match raw {
                Message::Text(t) => t,
                Message::Close(_) => {
                    return Err(format!("{method}: the page's socket closed").into())
                }
                _ => continue,
            };
            let Ok(m) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            self.observe(&m);
            if frame_id(&m) == Some(me) && m.get("sessionId").and_then(Value::as_str) == session {
                if let Some(e) = m.get("error") {
                    return Err(format!("{method}: {e}").into());
                }
                return Ok(m.get("result").cloned().unwrap_or_else(|| json!({})));
            }
        }
    }

    /// One event: what the verdict and the extras keep, and what `no_reply` quotes.
    fn observe(&self, m: &Value) {
        let Some(ev) = m.get("method").and_then(Value::as_str) else {
            return;
        };
        let p = &m["params"];
        let at = format!("+{:.1}s", self.t0.elapsed().as_secs_f64());
        let arg_text = |args: &Value| -> String {
            args.as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    let v = a.get("value").or_else(|| a.get("description"));
                    match v {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Null) | None => String::new(),
                        Some(other) => other.to_string(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut s = self.shared();
        match ev {
            "Network.webSocketFrameReceived"
            | "Network.webSocketFrameSent"
            | "Network.webSocketClosed"
            | "Network.webSocketCreated" => {
                let pd = p["response"]["payloadData"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                if ev == "Network.webSocketFrameReceived" {
                    if let Some(v) = s.ws_received.as_mut() {
                        v.push(pd.clone());
                    }
                }
                if let Some(v) = s.ws_log.as_mut() {
                    let head: String = pd.chars().take(160).collect();
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0.0, |d| d.as_secs_f64());
                    v.push(format!(
                        "{now:.3} {} {} {head}",
                        ev.rsplit('.').next().unwrap_or(ev),
                        pd.chars().count()
                    ));
                } else if let Some(f) = s.ws_frames.as_mut() {
                    if ev.ends_with("Received") || ev.ends_with("Sent") {
                        let way = usize::from(!ev.ends_with("Received"));
                        f[way].0 += 1;
                        f[way].1 += pd.chars().count() as u64;
                    }
                }
            }
            "Runtime.exceptionThrown" => {
                let d = &p["exceptionDetails"];
                let text = d["exception"]["description"]
                    .as_str()
                    .or_else(|| d["text"].as_str())
                    .unwrap_or("");
                s.logs.push(format!("EXC {text}"));
                s.console
                    .push_back(format!("{at} exception {}", squeeze(text, EXPR_SHOWN)));
            }
            "Tracing.dataCollected" => {
                if let Some(t) = s.trace.as_mut() {
                    t.extend(p["value"].as_array().cloned().unwrap_or_default());
                }
            }
            "Tracing.tracingComplete" => {
                if s.trace.is_some() {
                    s.trace_done = true;
                }
            }
            "Page.frameStartedLoading" => {
                if let Some(id) = p["frameId"].as_str() {
                    s.loading.insert(id.to_string(), Instant::now());
                }
            }
            "Page.frameStoppedLoading" => {
                if let Some(id) = p["frameId"].as_str() {
                    s.loading.remove(id);
                }
            }
            "Page.frameNavigated" => {
                let fr = &p["frame"];
                match fr["parentId"].as_str() {
                    None => {
                        s.main_frame = fr["id"].as_str().map(str::to_string);
                        s.main_url = fr["url"].as_str().unwrap_or("").to_string();
                    }
                    Some(parent) => {
                        let url = fr["url"].as_str().unwrap_or("").to_string();
                        let own = s.main_frame_id.as_deref().is_none_or(|id| id == parent);
                        if own {
                            if let Some(v) = s.navigations.as_mut() {
                                v.push(url);
                            }
                        } else if let Some(v) = s.nested_navigations.as_mut() {
                            v.push(url);
                        }
                    }
                }
            }
            "Runtime.consoleAPICalled" => {
                let text = arg_text(&p["args"]);
                if p["type"] == "error" {
                    s.logs.push(format!("ERR {text}"));
                }
                s.console.push_back(format!(
                    "{at} {} {}",
                    p["type"].as_str().unwrap_or(""),
                    squeeze(&text, EXPR_SHOWN)
                ));
            }
            _ => {}
        }
        while s.console.len() > CONSOLE_KEPT {
            s.console.pop_front();
        }
    }

    /// What a call that got no reply says: the call, how long it waited, the main
    /// frame's load state and the page's last console lines.
    fn no_reply(&self, method: &str, params: &Value, waited: f64, quiet: f64) -> String {
        let s = self.shared();
        let expr = squeeze(params["expression"].as_str().unwrap_or(""), EXPR_SHOWN);
        let main_loading = s.main_frame.as_ref().and_then(|f| s.loading.get(f));
        let frame = match (&s.main_frame, main_loading) {
            (None, _) => "no main-frame navigation seen".to_string(),
            (Some(_), Some(since)) => format!(
                "main frame STILL LOADING {} (since +{:.1}s)",
                s.main_url,
                since.saturating_duration_since(self.t0).as_secs_f64()
            ),
            (Some(_), None) => format!("main frame loaded {}", s.main_url),
        };
        // the main frame's FIRST load starts before it commits (and is named)
        let others = s.loading.len() - usize::from(main_loading.is_some());
        let lines = if s.console.is_empty() {
            "(none)".to_string()
        } else {
            s.console.iter().cloned().collect::<Vec<_>>().join("\n  ")
        };
        format!(
            "CDP {method} got no reply in {waited:.1} s (nothing from Chrome for {} s) at +{:.1}s{}\n{frame}; {others} other frame(s) loading\nlast console lines:\n  {lines}",
            g(quiet),
            self.t0.elapsed().as_secs_f64(),
            if expr.is_empty() { String::new() } else { format!(": {expr}") }
        )
    }

    // ── the page ──────────────────────────────────────────────────────────────
    /// `Runtime.evaluate` of `expr` by value, promises awaited: the value (`null` when none).
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn js(&self, expr: &str) -> crate::Result<Value> {
        let r = self
            .cdp(
                "Runtime.evaluate",
                json!({"expression": expr, "returnByValue": true, "awaitPromise": true}),
            )
            .await?;
        Ok(r["result"]["value"].clone())
    }

    /// [`Page::js`] as a truth value (`if await pg.js(...)`): null, false, 0, "" and empty are false.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn js_true(&self, expr: &str) -> crate::Result<bool> {
        Ok(crate::value::truthy(&self.js(expr).await?))
    }

    /// Wait until `expr` is true, at most `timeout` s (the failure guard around the wait).
    /// The wait itself is the PAGE's own events: after a read that says no, the page is
    /// asked to answer at its next DOM change (any open shadow root included) or, when
    /// nothing changes, its sixth next animation frame (state that is no DOM, a value a
    /// script moved). No timer of the run sits in the path. A wait that runs out is kept
    /// in [`Page::misses`] (a probe's pause, `false`, and a beat under a second are not).
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn until(&self, expr: &str, timeout: f64) -> crate::Result<bool> {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout);
        loop {
            match self.js_true(expr).await {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                // a page that is navigating has no context to read: the next thing Chrome
                // says (its new document) is the event to read again on
                Err(e) if lost_context(&e.to_string()) => {}
                Err(e) => return Err(e),
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match self.changed(left).await {
                Ok(()) => {}
                Err(e) if lost_context(&e.to_string()) => self.next_message(left).await,
                Err(e) => return Err(e),
            }
        }
        if expr.trim() == "false" || timeout < 1.0 {
            return Ok(false); // a probe's pause, or one beat of its own polling loop
        }
        let mark = self.shared().mark.clone();
        let at = mark.map(|f| f()).unwrap_or_default();
        let line = format!(
            "+{:.1}s {}s {}{}",
            self.t0.elapsed().as_secs_f64(),
            g(timeout),
            squeeze(expr, 160),
            if at.is_empty() {
                String::new()
            } else {
                format!(" @ {at}")
            }
        );
        // a wait that ran out is said at once: it is the one place a test spends its guard
        println!("  wait ran out: {line}");
        self.shared().misses.push(line);
        Ok(false)
    }

    /// Resume at the page's next DOM change (the document and every open shadow root under
    /// it), or its sixth next animation frame; `within` bounds the wait on a page that
    /// draws nothing.
    pub async fn changed(&self, within: Duration) -> crate::Result<()> {
        let ms = within.as_millis().min(20_000);
        let script = format!("{PAGE_EVENT_JS}({ms})");
        self.call(
            "Runtime.evaluate",
            json!({"expression": script, "returnByValue": true, "awaitPromise": true}),
            None,
            Duration::from_secs(REPLY_S) + within.min(Duration::from_secs(20)),
        )
        .await
        .map(|_| ())
    }

    /// Read `pred` (a read the run makes by its own means: a frame's value, a host call)
    /// again at each change of the page, until it holds or `secs` (the failure guard) run out.
    ///
    /// # Errors
    /// `pred`'s own, or as [`Page::cdp`].
    pub async fn until_fn<F, Fut>(&self, secs: f64, mut pred: F) -> crate::Result<bool>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = crate::Result<bool>>,
    {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        loop {
            if pred().await? {
                return Ok(true);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            self.changed(left).await?;
        }
    }

    /// Resume when the page has SETTLED after an input: two frames drawn, every CSS transition
    /// and finite animation (the document's and every open shadow root's) finished, then one
    /// frame more. The transition's own `finished` is the event a hover or a class change
    /// ends on; an animation that never ends (a loop) is not waited for.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn settled(&self) -> crate::Result<()> {
        self.js(SETTLED_JS).await?;
        Ok(())
    }

    /// Resume after the page has drawn `n` more frames: the one event a test has for "the
    /// page has had its turn" where nothing says "nothing more will happen" (an absence
    /// check, a handler that must have run).
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn frames(&self, n: u32) -> crate::Result<()> {
        self.js(&format!("new Promise((r) => {{ let n = 0; const t = () => (++n >= {n} ? r(true) : requestAnimationFrame(t)); requestAnimationFrame(t); }})")).await?;
        Ok(())
    }

    /// Take the next message Chrome sends (an event), reading it as a call would; waits at
    /// most `within`.
    async fn next_message(&self, within: Duration) {
        let mut ws = self.ws.lock().await;
        if let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout(within, ws.next()).await {
            if let Ok(m) = serde_json::from_str::<Value>(&t) {
                self.observe(&m);
            }
        }
    }

    /// The page AT `url`, loaded. A navigation the host refused (its server a moment
    /// from listening) leaves Chrome's own error page — complete, with a body — so the
    /// check is the page's origin, and a miss navigates again.
    ///
    /// # Errors
    /// The page never loaded the url.
    pub async fn open(&self, url: &str) -> crate::Result<()> {
        let origin = serde_json::to_string(&origin_of(url))?;
        // the NEW document: the one in the tab is marked first, so its own
        // `complete` (a reload's outgoing page) is never taken for the load
        let loaded = format!(
            "document.readyState === 'complete' && location.origin === {origin} && !window.__e2e_left && !!document.querySelector('#status, .status, body')"
        );
        let mut why = String::new();
        for _ in 0..10 {
            self.js("window.__e2e_left = true").await?;
            let nav = self.cdp("Page.navigate", json!({"url": url})).await?;
            why = nav["errorText"].as_str().unwrap_or("").to_string();
            if why.is_empty() && self.until(&loaded, 15.0).await? {
                return Ok(());
            }
            // NO EVENT: a refused open is retried after a beat (the page's server shows no readiness)
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Err(format!(
            "the page never loaded {url}: {}",
            if why.is_empty() {
                "not at its origin"
            } else {
                &why
            }
        )
        .into())
    }

    /// The page's viewport AT LEAST `width` x `height` — what the window size gives on
    /// macOS and Linux (where a headless window is never narrower than ~500px, which
    /// the phone-wide probes are drawn for). Windows takes its frame out of the window
    /// and a probe's points near the bottom fell off the page: there, and only there, it is set.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn viewport(&self, width: i64, height: i64) -> crate::Result<()> {
        let have = self.js("[innerWidth, innerHeight]").await?;
        let (hw, hh) = (have[0].as_i64().unwrap_or(0), have[1].as_i64().unwrap_or(0));
        let (w, h) = (width.max(hw), height.max(hh));
        if (w, h) != (hw, hh) {
            self.cdp(
                "Emulation.setDeviceMetricsOverride",
                json!({"width": w, "height": h, "deviceScaleFactor": 0, "mobile": false}),
            )
            .await?;
        }
        Ok(())
    }

    /// One left-button mouse event (`mousePressed`, `mouseReleased`, `mouseMoved`).
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn mouse(
        &self,
        typ: &str,
        x: f64,
        y: f64,
        clicks: u32,
        modifiers: u32,
    ) -> crate::Result<()> {
        self.cdp("Input.dispatchMouseEvent", json!({"type": typ, "x": x, "y": y, "button": "left", "clickCount": clicks, "modifiers": modifiers}))
            .await?;
        Ok(())
    }

    /// Press then release the left button at (x, y), once, no modifier.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn click_at(&self, x: f64, y: f64) -> crate::Result<()> {
        self.mouse("mousePressed", x, y, 1, 0).await?;
        self.mouse("mouseReleased", x, y, 1, 0).await
    }

    /// Type a line into the terminal and press Enter.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn type_line(&self, text: &str) -> crate::Result<()> {
        self.js("document.querySelector('.xterm-helper-textarea')?.focus()")
            .await?;
        self.cdp("Input.insertText", json!({"text": text})).await?;
        self.enter().await
    }

    /// The Enter key, down then up (`windowsVirtualKeyCode` 13, text `\r` on the press).
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn enter(&self) -> crate::Result<()> {
        self.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": "\r"}))
            .await?;
        self.cdp(
            "Input.dispatchKeyEvent",
            json!({"type": "keyUp", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13}),
        )
        .await?;
        Ok(())
    }

    /// The first element matching `sel`'s box, or `None` when there is none.
    ///
    /// # Errors
    /// As [`Page::cdp`].
    pub async fn rect(&self, sel: &str) -> crate::Result<Option<Rect>> {
        let v = self
            .js(&format!(
                "(()=>{{const e=document.querySelector({}); if(!e) return null;const r=e.getBoundingClientRect(); return {{x:r.x,y:r.y,w:r.width,h:r.height}};}})()",
                serde_json::to_string(sel)?
            ))
            .await?;
        Ok(rect_of(&v))
    }
}

/// A `{x, y, w, h}` value as a [`Rect`].
#[must_use]
pub fn rect_of(v: &Value) -> Option<Rect> {
    let f = |k: &str| v.get(k).and_then(Value::as_f64);
    Some(Rect {
        x: f("x")?,
        y: f("y")?,
        w: f("w")?,
        h: f("h")?,
    })
}

/// `scheme://host[:port]` of a url (the page's origin).
#[must_use]
pub fn origin_of(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    format!("{scheme}://{host}")
}

/// Chrome's page target, CONNECTED: a fresh Chrome lists its debugging port before
/// its page, and can refuse the page's socket (HTTP 404) for a moment after listing it —
/// retry both until `timeout`, then fail saying which. A runner's first Chrome (cold
/// disk) has taken past 10 s to listen. Chrome is checked on every poll.
///
/// # Errors
/// Chrome exited, or no page attached in `timeout`: the evidence.
pub async fn attach(chrome: &mut Chrome, timeout: Duration) -> crate::Result<Page> {
    let deadline = Instant::now() + timeout;
    chrome.listening(timeout).await?;
    let mut why = "no poll yet".to_string();
    loop {
        chrome.check(&why)?;
        match list_pages(chrome.port).await {
            Ok(tabs) => match tabs.into_iter().next() {
                None => why = "it listed no page target".to_string(),
                Some(u) => match Page::connect(&u).await {
                    Ok(p) => return Ok(p),
                    Err(e) => why = e.to_string(),
                },
            },
            Err(e) => why = e.to_string(),
        }
        if Instant::now() > deadline {
            chrome.check(&why)?;
            return Err(chrome
                .evidence(
                    &format!(
                        "Chrome on port {}: not attached in {:.0} s",
                        chrome.port,
                        timeout.as_secs_f64()
                    ),
                    Some(&why),
                )
                .into());
        }
        // NO EVENT: Chrome lists a new target with no event to an unattached client
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// One request to Chrome's DevTools HTTP server. Chrome keeps the connection open after
/// its answer whatever `Connection:` says, so the body is read by its `Content-Length`,
/// never to the end of the stream.
///
/// # Errors
/// A refused port, no answer in 10 s, or a non-200 answer.
pub async fn devtools(port: u16, method: &str, path: &str) -> crate::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let go = async {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await?;
        s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").as_bytes()).await?;
        let mut raw: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut hs = [httparse::EMPTY_HEADER; 32];
            let mut r = httparse::Response::new(&mut hs);
            if let httparse::Status::Complete(n) = r.parse(&raw)? {
                if r.code != Some(200) {
                    return Err(format!("{method} :{port}{path}: HTTP {:?}", r.code).into());
                }
                let want = r
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("content-length"))
                    .and_then(|h| {
                        std::str::from_utf8(h.value)
                            .ok()?
                            .trim()
                            .parse::<usize>()
                            .ok()
                    });
                let mut body = raw[n..].to_vec();
                while want.is_none_or(|w| body.len() < w) {
                    let k = s.read(&mut buf).await?;
                    if k == 0 {
                        break;
                    }
                    body.extend_from_slice(&buf[..k]);
                }
                return crate::Result::Ok(body);
            }
            let k = s.read(&mut buf).await?;
            if k == 0 {
                return Err(format!(
                    "{method} :{port}{path}: the connection closed before an answer"
                )
                .into());
            }
            raw.extend_from_slice(&buf[..k]);
        }
    };
    tokio::time::timeout(Duration::from_secs(10), go)
        .await
        .map_err(|_| format!("{method} :{port}{path}: no answer in 10s"))?
}

/// The debugger socket urls of Chrome's page targets, `/json/list`.
///
/// # Errors
/// A refused port or an answer that is not the list.
pub async fn list_pages(port: u16) -> crate::Result<Vec<String>> {
    let body = devtools(port, "GET", "/json/list").await?;
    let tabs: Value = serde_json::from_slice(&body)?;
    Ok(tabs
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["type"] == "page")
        .filter_map(|t| t["webSocketDebuggerUrl"].as_str().map(str::to_string))
        .collect())
}

/// A NEW tab (`/json/new?about:blank`, PUT): its debugger socket url.
///
/// # Errors
/// A refused port or an answer with no socket.
pub async fn new_tab(port: u16) -> crate::Result<String> {
    let body = devtools(port, "PUT", "/json/new?about:blank").await?;
    let t: Value = serde_json::from_slice(&body)?;
    t["webSocketDebuggerUrl"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Chrome's new tab has no debugger socket".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_print_in_their_shortest_form() {
        assert_eq!(g(10.0), "10");
        assert_eq!(g(0.5), "0.5");
        assert_eq!(g(30.0), "30");
    }

    #[test]
    fn an_origin_is_scheme_and_host() {
        assert_eq!(
            origin_of("http://127.0.0.1:18830/x?y#z"),
            "http://127.0.0.1:18830"
        );
        assert_eq!(origin_of("http://h"), "http://h");
    }

    #[test]
    fn a_rect_reads_and_centres() {
        let r = rect_of(&json!({"x": 10.0, "y": 20.0, "w": 100.0, "h": 40.0})).unwrap();
        assert_eq!(r.center(), (60.0, 40.0));
        assert!(r.shown());
        assert!(rect_of(&Value::Null).is_none());
    }

    /// A tiny CDP peer: answers `Runtime.evaluate` with the expression's length, emits an
    /// exception event before it, and stays silent for `Never.answers`.
    async fn peer() -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
                    while let Some(Ok(Message::Text(t))) = ws.next().await {
                        let m: Value = serde_json::from_str(&t).unwrap();
                        match m["method"].as_str().unwrap() {
                            "Never.answers" => {}
                            "Runtime.evaluate" => {
                                let ev = json!({"method": "Runtime.exceptionThrown", "params": {"exceptionDetails": {"text": "boom"}}});
                                ws.send(Message::Text(ev.to_string())).await.unwrap();
                                let ev = json!({"method": "Runtime.consoleAPICalled", "params": {"type": "error", "args": [{"value": "bad"}, {"value": 3}]}});
                                ws.send(Message::Text(ev.to_string())).await.unwrap();
                                let expr = m["params"]["expression"].as_str().unwrap();
                                let n = if expr.starts_with("zero") {
                                    0
                                } else {
                                    expr.len()
                                };
                                let r = json!({"id": m["id"], "result": {"result": {"value": n}}});
                                ws.send(Message::Text(r.to_string())).await.unwrap();
                            }
                            _ => {
                                let r = json!({"id": m["id"], "error": {"message": "nope"}});
                                ws.send(Message::Text(r.to_string())).await.unwrap();
                            }
                        }
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn a_call_gets_its_reply_and_the_events_around_it_are_kept() {
        let port = peer().await;
        let p = Page::connect(&format!("ws://127.0.0.1:{port}/"))
            .await
            .unwrap();
        assert_eq!(p.js("abcd").await.unwrap(), json!(4));
        assert_eq!(
            p.logs(),
            vec!["EXC boom".to_string(), "ERR bad 3".to_string()]
        );
        p.clear_logs();
        assert!(p.logs().is_empty());
        let e = p
            .cdp("Else.method", json!({}))
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("nope"), "{e}");
        assert!(p.until("zero", 0.2).await.is_ok_and(|b| !b));
    }

    #[tokio::test]
    async fn a_wait_that_runs_out_is_kept_and_a_silent_chrome_says_where_it_stood() {
        let port = peer().await;
        let p = Page::connect(&format!("ws://127.0.0.1:{port}/"))
            .await
            .unwrap();
        p.set_mark(|| "log at [7]".to_string());
        assert!(!p.until("zero", 1.1).await.unwrap());
        let m = p.misses();
        assert_eq!(m.len(), 1);
        assert!(
            m[0].contains("1.1s") && m[0].contains("@ log at [7]"),
            "{m:?}"
        );
        let e = p
            .call(
                "Never.answers",
                json!({"expression": "  a   b "}),
                None,
                Duration::from_millis(200),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("got no reply")
                && e.contains(": a b")
                && e.contains("no main-frame navigation seen")
                && e.contains("exception boom"),
            "{e}"
        );
    }
}

#[cfg(test)]
mod http_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Chrome's server: answers with a Content-Length body and keeps the connection OPEN.
    #[tokio::test]
    async fn the_body_is_read_by_its_length_not_to_the_end() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b).await.unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type:application/json\r\nContent-Length:7\r\n\r\n[{\"a\":1").await.unwrap();
            // NOT A WAIT: the test server holds the socket open (the subject: a reply that never ends)
            tokio::time::sleep(Duration::from_secs(30)).await; // never closes
        });
        let t = std::time::Instant::now();
        let body = devtools(port, "GET", "/json/list").await.unwrap();
        assert_eq!(body, b"[{\"a\":1");
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
