//! THE SEMANTIC UI DRIVER (#921): the ONLY code of the harness that knows the page's
//! markup. A probe says what it does in the system's words — `canvas.set_view_mode("col")`,
//! `cell(id).text()`, `agents_list.selected()`, `popup.choose("terminal")` — and the driver
//! finds the page's elements by their semantic ids alone:
//!
//! * `data-agent="<id>"` — the element stands for that agent (its frame, its row in a list);
//! * `data-part="<name>"` — what the element is; a part that is one of a set keyed by a value
//!   is `<name>:<key>` (`view:fit`, `tile:terminal`, `file:<path>`).
//!
//! The parts are declared by the renderer that draws them (its `PARTS`; see [`PAGE_PARTS`]),
//! and the driver never queries an element type, a class or a nesting ([`Q`]).
//!
//! An ACTION (a click, a choice, typed text) fails at once when it cannot do its job, and the
//! error names the step: the element is missing, the click target is not the top element at
//! its centre, the typed text does not read back. A click first checks that the element is
//! drawn, inside the viewport and the top element at its centre (`elementFromPoint`, through
//! shadow roots), then clicks there with a real mouse event. A READ answers what the page
//! shows now; what can be absent is an `Option` (`None`: not on the page).

pub mod bus;
pub mod chat;
pub mod dock;
pub mod facts;
pub mod files;
pub mod js;
pub mod markdown;
pub mod panel;
pub mod states;
pub mod term;
pub mod tree;

use std::future::Future;

use serde_json::{json, Value};

use crate::cdp::{Page, Rect};

/// How long an action waits for the page to show what it did (the failure guard).
pub const ACT_S: f64 = 10.0;

/// THE PARTS THE DRIVER ADDRESSES, by the page source that declares them (its `PARTS`), the
/// path relative to the repo. A keyed part is listed as its name and a colon.
pub const PAGE_PARTS: &[(&str, &[&str])] = &[
    (
        "src/tui/web/canvas/src/bundles/canvas/canvas.js",
        &[
            "canvas",
            "world",
            "view-switch",
            "view:",
            "theme",
            "side-open",
            "side-scrim",
            "full-hint",
            "frame",
            "cell-menu",
            "menu:",
        ],
    ),
    (
        "src/tui/web/canvas/src/bundles/canvas/cell_frame.js",
        &[
            "frame-head",
            "frame-face",
            "frame-title",
            "frame-line",
            "controls",
            "frame-body",
            "far-card",
            "resize:",
            "close",
        ],
    ),
    (
        "src/tui/web/canvas/src/bundles/canvas/canvas_light.js",
        &["canvas-empty"],
    ),
    (
        "src/tui/web/canvas/src/bundles/canvas/add_here.js",
        &["add-here"],
    ),
    (
        "src/tui/web/canvas/src/bundles/canvas/action_popup.js",
        &["action-popup", "action-input", "tile:", "tile-label"],
    ),
    (
        "src/tui/web/canvas/src/bundles/terminal_view/terminal_view.js",
        &[
            "terminal",
            "terminal-input",
            "terminal-stopped",
            "terminal-start",
            "terminal.again",
            "terminal.auto",
            "terminal.last",
        ],
    ),
    (
        "src/tui/bundles/fantastic-agents/src/agents_renderer.js",
        &[
            "agents-list",
            "agents-scroll",
            "agent-row:",
            "row-main",
            "row-open",
            "row-line",
            "row-badge",
            "row-face",
            "row-word",
            "file:",
            "files-switch",
            "full-switch",
            "in-group",
            "row.fold",
            "waiting.row",
        ],
    ),
    (
        "src/tui/web/canvas/src/bundles/canvas/dock_view.js",
        &[
            "dock",
            "leaf",
            "leaf-head",
            "leaf-title",
            "leaf-line",
            "leaf-body",
            "tab:",
            "dock-handle",
        ],
    ),
    (
        "src/tui/web/canvas/src/bundles/canvas/dock_dnd.js",
        &["dock-overlay"],
    ),
    (
        "src/tui/bundles/fantastic-kernels/src/kernels_renderer.js",
        &["kernels-list", "kernel:"],
    ),
    (
        "src/tui/bundles/fantastic-sidebar/src/sidebar_renderer.js",
        &["show-hide", "slot", "side-edge"],
    ),
    (
        "src/tui/web/canvas/src/bundles/canvas/cut_text.js",
        &["cut-text"],
    ),
    (
        "src/tui/web/canvas/src/bundles/files/tree_panel.js",
        &[
            "tree-view",
            "tree-filter",
            "tree-list",
            "tree-row:",
            "tree-twisty",
            "tree-glyph",
        ],
    ),
    (
        "src/tui/web/canvas/src/bundles/preview/preview_view.js",
        &[
            "preview-code",
            "preview-markdown",
            "preview.source",
            "preview.back",
            "preview.prev",
            "preview.next",
            "preview.pos",
        ],
    ),
    (
        "src/tui/web/canvas/src/client/agent_view.js",
        &[
            "agent-view",
            "view-title",
            "pill:",
            "fact:",
            "section:",
            "section-count",
            "right:",
            "view-empty",
            "view-refused",
        ],
    ),
    ("src/tui/web/canvas/src/client/pick_view.js", &["pick:"]),
    (
        "src/tui/bundles/fantastic-skin/src/skin_renderer.js",
        &["sample:"],
    ),
    (
        "src/lib/rust/crates/bundles/fantastic-file/src/bridge_renderer.js",
        &["entry:", "more:"],
    ),
    (
        "src/tui/bundles/fantastic-web-mcp/src/leg_renderer.js",
        &["config:"],
    ),
    (
        "src/lib/rust/crates/bundles/fantastic-core/src/kernel_state_renderer.js",
        &["kind:", "kind-count"],
    ),
    (
        "src/tui/bundles/fantastic-canvas-page/src/page_renderer.js",
        &["canvas:", "canvas-name", "canvas-main"],
    ),
    (
        "src/lib/rust/crates/fantastic-ai/src/provider_renderer.js",
        &["model:", "model-images"],
    ),
    (
        "src/lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js",
        &[
            "card",
            "card-remove",
            "dialog",
            "msg:",
            "sender",
            "sender-face",
            "tools",
            "tools-name",
            "tools-verbs",
            "tool-call",
            "tool-text",
            "think",
            "think-body",
            "inquiry",
            "inquiry-question",
            "inquiry-option",
            "inquiry-text",
            "inquiry-answer",
            "inquiry-status",
            "state",
            "badge",
            "name",
            "text",
            "send",
            "code",
            "send-now",
            "waiting",
            "waiting-send",
            "stop",
            "earlier",
            "setup",
            "clear",
            "down",
            "jobs",
            "jobs-line",
            "file-open",
            "files-file",
            "files-thumb",
            "rewind",
            "rewind-ask",
            "rewind-no",
            "aside-line",
            "aside-rows",
        ],
    ),
];

/// A read of an element: whether it holds the page's focus.
const IS_FOCUSED: &str = "(e) => e === focused()";

/// The Shift bit of a CDP mouse event's modifiers.
const SHIFT: u32 = 8;

/// The frame controls a cell's head carries (parts of `cell_frame.js`).
pub const FRAME_CONTROLS: &[&str] = &["lock", "reload", "min", "max", "close"];

/// ONE STEP OF A QUERY: an agent, a part, or both on one element. Its selector holds the two
/// semantic attributes and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Q {
    agent: Option<String>,
    part: Option<String>,
    /// `part` is a prefix (`view:` reaches every `view:<mode>`)
    prefix: bool,
}

impl Q {
    /// The element that stands for agent `id`.
    #[must_use]
    pub fn agent(id: &str) -> Self {
        Q {
            agent: Some(id.to_string()),
            part: None,
            prefix: false,
        }
    }

    /// The part `name`.
    #[must_use]
    pub fn part(name: &str) -> Self {
        Q {
            agent: None,
            part: Some(name.to_string()),
            prefix: false,
        }
    }

    /// Every part of a keyed set: `name:<key>` for any key.
    #[must_use]
    pub fn keyed(name: &str) -> Self {
        Q {
            agent: None,
            part: Some(format!("{name}:")),
            prefix: true,
        }
    }

    /// The part `name` of agent `id` (on one element).
    #[must_use]
    pub fn of(id: &str, name: &str) -> Self {
        Q {
            agent: Some(id.to_string()),
            part: Some(name.to_string()),
            prefix: false,
        }
    }

    /// The CSS selector: the attributes alone.
    #[must_use]
    pub fn css(&self) -> String {
        let mut s = String::new();
        if let Some(a) = &self.agent {
            s.push_str(&format!("[data-agent={}]", css_str(a)));
        }
        if let Some(p) = &self.part {
            s.push_str(&format!(
                "[data-part{}={}]",
                if self.prefix { "^" } else { "" },
                css_str(p)
            ));
        }
        s
    }
}

/// A CSS string: double quotes, with `\` and `"` escaped (and a newline as its code point).
fn css_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\a "),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What the driver drives (#926): Chrome's page over CDP, or a WebKitGTK window over WebDriver.
/// Every read is the page's own JS, the same in both; a click is each one's own real click.
/// Input only CDP makes (a wheel, a drag, a key, a press at a point) is an error that says so
/// in a WebKitGTK window: a probe runs those steps in its Chrome runs.
#[derive(Clone, Copy)]
enum Under<'p> {
    Chrome(&'p Page),
    WebKit(&'p crate::webdriver::WebKitGtk),
}

impl<'p> Under<'p> {
    /// Chrome's page, for input only CDP makes (`what`).
    fn chrome(&self, what: &str) -> crate::Result<&'p Page> {
        match self {
            Under::Chrome(pg) => Ok(pg),
            Under::WebKit(_) => Err(format!(
                "ui step `{what}` failed: it is Chrome's input (CDP), not made in a WebKitGTK window"
            )
            .into()),
        }
    }

    async fn js(&self, expr: &str) -> crate::Result<Value> {
        match self {
            Under::Chrome(pg) => pg.js(expr).await,
            Under::WebKit(wk) => wk.js(expr).await,
        }
    }

    async fn until_fn<F, Fut>(&self, secs: f64, mut pred: F) -> crate::Result<bool>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = crate::Result<bool>>,
    {
        let Under::WebKit(_) = self else {
            return self.chrome("until")?.until_fn(secs, pred).await;
        };
        let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs);
        loop {
            if pred().await? {
                return Ok(true);
            }
            if std::time::Instant::now() >= end {
                return Ok(false);
            }
            // NO EVENT: WebDriver pushes no page change; the page is asked again on this grain
            // (as `WebKitGtk::until`)
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    async fn cdp(&self, method: &str, params: Value) -> crate::Result<Value> {
        self.chrome(method)?.cdp(method, params).await
    }

    async fn mouse(
        &self,
        typ: &str,
        x: f64,
        y: f64,
        clicks: u32,
        modifiers: u32,
    ) -> crate::Result<()> {
        self.chrome(typ)?.mouse(typ, x, y, clicks, modifiers).await
    }

    async fn click_at(&self, x: f64, y: f64) -> crate::Result<()> {
        self.chrome("a press at a point")?.click_at(x, y).await
    }

    async fn enter(&self) -> crate::Result<()> {
        self.chrome("Enter")?.enter().await
    }
}

/// THE DRIVER over one page.
#[derive(Clone, Copy)]
pub struct Ui<'p> {
    pg: Under<'p>,
}

impl<'p> Ui<'p> {
    /// The driver of `pg`.
    #[must_use]
    pub fn new(pg: &'p Page) -> Self {
        Ui {
            pg: Under::Chrome(pg),
        }
    }

    /// The driver of a WebKitGTK window (#926): the reads and the clicks; a step that needs
    /// Chrome's input fails, naming itself.
    #[must_use]
    pub fn webkit(wk: &'p crate::webdriver::WebKitGtk) -> Self {
        Ui {
            pg: Under::WebKit(wk),
        }
    }

    /// The page under the driver (its waits, logs and keyboard).
    ///
    /// # Panics
    /// The driver is over a WebKitGTK window ([`Ui::webkit`]): it has no CDP page.
    #[must_use]
    pub fn page(&self) -> &'p Page {
        match self.pg {
            Under::Chrome(pg) => pg,
            Under::WebKit(_) => panic!("a WebKitGTK window has no CDP page"),
        }
    }

    /// Run `body` (an expression over [`js::PRELUDE`]) as step `step`.
    async fn run(&self, step: &str, body: &str) -> crate::Result<Value> {
        js::answer(step, self.pg.js(&js::wrap(body)).await?)
    }

    /// Ask the page again at each of its changes until `pred` holds, at most `secs`: whether it did.
    ///
    /// # Errors
    /// `pred`'s own, or the page's.
    pub async fn until<F, Fut>(&self, secs: f64, pred: F) -> crate::Result<bool>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = crate::Result<bool>>,
    {
        self.pg.until_fn(secs, pred).await
    }

    /// [`Ui::until`] as a step: an error that names `step` when `pred` never held.
    ///
    /// # Errors
    /// `pred` did not hold in `secs`, or as [`Ui::until`].
    pub async fn expect<F, Fut>(&self, step: &str, secs: f64, pred: F) -> crate::Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = crate::Result<bool>>,
    {
        if self.until(secs, pred).await? {
            Ok(())
        } else {
            Err(format!("ui step `{step}` failed: it did not happen in {secs} s").into())
        }
    }

    /// The element a path of steps reaches (the first, when many).
    #[must_use]
    pub fn at(&self, path: &[Q]) -> Part<'p> {
        Part {
            ui: *self,
            path: path.to_vec(),
            name: path.iter().map(Q::css).collect::<Vec<_>>().join(" "),
        }
    }

    /// The canvas: its view switch, its frames, its camera.
    #[must_use]
    pub fn canvas(&self) -> Canvas<'p> {
        Canvas { ui: *self }
    }

    /// The dock the canvas draws (the column view, or a view group's cell): its first element.
    #[must_use]
    pub fn dock(&self) -> Part<'p> {
        self.at(&[Q::part("dock")])
    }

    /// Agent `id`'s leaf in a dock (a column of the column view, or a part of a group).
    #[must_use]
    pub fn leaf(&self, id: &str) -> Part<'p> {
        self.at(&[Q::of(id, "leaf")])
    }

    /// The agents drawn as leaves of the docks, in page order.
    ///
    /// # Errors
    /// The page's.
    pub async fn leaves(&self) -> crate::Result<Vec<String>> {
        let v = self
            .run(
                "dock.leaves",
                &format!(
                    "opt(() => all({}).map((f) => f.dataset.agent)) ?? []",
                    js_path(&[Q::part("leaf")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The agents whose tab is drawn, in page order (a tab strip's items).
    ///
    /// # Errors
    /// The page's.
    pub async fn tabs(&self) -> crate::Result<Vec<String>> {
        let v = self
            .run(
                "dock.tabs",
                &format!(
                    "opt(() => all({}).map((t) => t.dataset.part.slice(4))) ?? []",
                    js_path(&[Q::keyed("tab")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// Agent `id`'s frame on the canvas.
    #[must_use]
    pub fn cell(&self, id: &str) -> Cell<'p> {
        Cell {
            ui: *self,
            id: id.to_string(),
        }
    }

    /// The action popup (a double-click on empty canvas).
    #[must_use]
    pub fn popup(&self) -> Popup<'p> {
        Popup { ui: *self }
    }

    /// The agents list (the sidebar's `agents` renderer): its agent rows and its file rows.
    #[must_use]
    pub fn agents_list(&self) -> AgentsList<'p> {
        AgentsList { ui: *self }
    }

    /// The files the agents list shows (its file rows).
    #[must_use]
    pub fn files(&self) -> Files<'p> {
        Files { ui: *self }
    }

    /// The kernels list (the sidebar's `kernels` renderer).
    #[must_use]
    pub fn kernels_list(&self) -> KernelsList<'p> {
        KernelsList { ui: *self }
    }

    /// The sidebar: a show/hide control per child.
    #[must_use]
    pub fn sidebar(&self) -> Sidebar<'p> {
        Sidebar { ui: *self }
    }

    /// The box that shows a cut text whole while the pointer rests on it (#1364).
    #[must_use]
    pub fn cut_text(&self) -> Part<'p> {
        self.at(&[Q::part("cut-text")])
    }

    /// The terminal in agent `id`'s frame.
    #[must_use]
    pub fn terminal(&self, id: &str) -> Terminal<'p> {
        Terminal {
            ui: *self,
            id: id.to_string(),
            dock: false,
        }
    }

    /// Terminal `id` as a column of a dock (the column view draws no frame: the renderer's host is the leaf).
    #[must_use]
    pub fn column_terminal(&self, id: &str) -> Terminal<'p> {
        Terminal {
            ui: *self,
            id: id.to_string(),
            dock: true,
        }
    }

    /// The skin the page wears (the document's `data-skin`); `None` before one is set.
    ///
    /// # Errors
    /// The page's.
    pub async fn skin(&self) -> crate::Result<Option<String>> {
        Ok(self
            .run("skin", "document.documentElement.dataset.skin ?? null")
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// The page's SEMANTIC STATE (#922), read through the debug page hook `window.__fantastic`:
    /// the selected agent, the view mode chosen and drawn, the cells and their flags, the frames,
    /// the open files, the skin, the viewport class. What is not visual is asserted here; the DOM
    /// reads above check only that a value reached the screen.
    ///
    /// # Errors
    /// The page has no hook (a release build's page has none: the error says so), or its answer
    /// is not the page's `PageState` shape.
    pub async fn state(&self) -> crate::Result<crate::browser::page_hook::PageState> {
        match self.pg {
            Under::Chrome(pg) => crate::browser::page_hook::page_state(pg).await,
            Under::WebKit(wk) => {
                let v = wk
                    .js("window.__fantastic ? window.__fantastic.state() : null")
                    .await?;
                if v.is_null() {
                    return Err("ui step `the page state` failed: no window.__fantastic in the WebKitGTK window".into());
                }
                crate::browser::page_hook::PageState::parse(&v)
            }
        }
    }

    /// The frames the page draws now, read from the debug page hook (#922: not the DOM), sorted.
    ///
    /// # Errors
    /// As [`Ui::hooked`] and [`Ui::state`].
    pub async fn frames(&self) -> crate::Result<Vec<String>> {
        self.hooked(30.0).await?;
        Ok(self.state().await?.frames)
    }

    /// Whether the canvas has chosen view mode `mode` and draws it, read from the debug page hook (#922).
    ///
    /// # Errors
    /// As [`Ui::hooked`] and [`Ui::state`].
    pub async fn mode_is(&self, mode: &str) -> crate::Result<bool> {
        self.hooked(30.0).await?;
        let m = self.state().await?.view_mode;
        Ok(m.chosen == mode && m.shown == mode)
    }

    /// Wait, at most `secs` s, for the debug page hook that [`Ui::state`] reads (the canvas
    /// installs it at the end of its mount).
    ///
    /// # Errors
    /// The hook never came (the error says why it may be missing), or the page's.
    pub async fn hooked(&self, secs: f64) -> crate::Result<()> {
        match self.pg {
            Under::Chrome(pg) => crate::browser::page_hook::hooked(pg, secs).await,
            Under::WebKit(_) => {
                let there = || async {
                    Ok(crate::value::truthy(
                        &self.pg.js(crate::browser::page_hook::PRESENT).await?,
                    ))
                };
                if self.pg.until_fn(secs, there).await? {
                    Ok(())
                } else {
                    Err(format!("ui step `the page hook` failed: no window.__fantastic after {secs} s in the WebKitGTK window").into())
                }
            }
        }
    }

    /// Answer the page's own questions (`window.prompt`) with `answers`, in order, and keep each question asked ([`Ui::prompts_asked`]); once the answers are used up, a question is answered with nothing (cancelled).
    ///
    /// # Errors
    /// The page's.
    pub async fn answer_prompts(&self, answers: &[&str]) -> crate::Result<()> {
        let a = serde_json::to_string(answers)?;
        self.run("answer_prompts", &format!("(() => {{ window.__asked = []; const a = {a}; window.prompt = (q) => {{ window.__asked.push(String(q)); return a.length ? a.shift() : null; }}; return true; }})()")).await.map(|_| ())
    }

    /// The questions the page asked since [`Ui::answer_prompts`].
    ///
    /// # Errors
    /// The page's.
    pub async fn prompts_asked(&self) -> crate::Result<Vec<String>> {
        Ok(strings(
            &self.run("prompts_asked", "window.__asked || []").await?,
        ))
    }

    /// The page's own background colour (the document body's computed `background-color`).
    ///
    /// # Errors
    /// The page's.
    pub async fn backdrop(&self) -> crate::Result<String> {
        Ok(self
            .run(
                "backdrop",
                "getComputedStyle(document.body).backgroundColor",
            )
            .await?
            .as_str()
            .unwrap_or("")
            .to_string())
    }

    /// The pointer onto the centre of what `path` reaches, no button held, once that stopped
    /// moving: a control only a hovered cell shows is shown by it, and it need not take the
    /// pointer yet.
    async fn onto(&self, step: &str, path: &[Q]) -> crate::Result<()> {
        let body = format!("rest(() => one({}))", js_path(path));
        let at = self.run(step, &body).await?;
        let n = |k: &str| at[k].as_f64().unwrap_or(f64::NAN);
        let (x, y) = (n("x") + n("w") / 2.0, n("y") + n("h") / 2.0);
        if !x.is_finite() || !y.is_finite() {
            return Err(format!("ui step `{step}` failed: no point ({at})").into());
        }
        // a move with a button held is a drag (`Page::mouse` holds the left)
        self.pg
            .cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseMoved", "x": x, "y": y}),
            )
            .await?;
        Ok(())
    }

    /// A real left click at the centre of what `path` reaches, once [`js::PRELUDE`]'s `hit`
    /// says the click lands on it.
    async fn click(&self, step: &str, path: &[Q]) -> crate::Result<()> {
        // a WebKitGTK window: the same `hit`, then the window's own element click
        if let Under::WebKit(wk) = self.pg {
            return wk.click(step, path).await;
        }
        self.onto(step, path).await?;
        let at = self
            .run(step, &format!("still(() => one({}))", js_path(path)))
            .await?;
        let (x, y) = (
            at["x"].as_f64().unwrap_or(f64::NAN),
            at["y"].as_f64().unwrap_or(f64::NAN),
        );
        if !x.is_finite() || !y.is_finite() {
            return Err(format!("ui step `{step}` failed: no point to click ({at})").into());
        }
        self.pg.click_at(x, y).await
    }

    /// The icon the page's head links, asked for by the page itself: `{href, status, type, width, height}`, its
    /// link as written, the answer's status and content type, and the size of the image the browser decoded from
    /// it (0 when it is none); `null` when the head links no icon.
    ///
    /// # Errors
    /// The request failed, or the page's.
    pub async fn page_icon(&self) -> crate::Result<Value> {
        self.run(
            "page_icon",
            r#"(async () => {
              const l = document.head.querySelector('link[rel~="icon"]');
              if (!l) return null;
              const r = await fetch(l.href);
              const i = await createImageBitmap(await r.blob()).catch(() => null);
              return {href: l.getAttribute('href'), status: r.status, type: r.headers.get('content-type') || '', width: i ? i.width : 0, height: i ? i.height : 0};
            })()"#,
        )
        .await
    }
}

/// A path as the JS array of its selectors.
pub(super) fn js_path(path: &[Q]) -> String {
    js::path(&path.iter().map(Q::css).collect::<Vec<_>>())
}

/// A read of `e` (JS over the element `e`) that answers `null` when the path reaches nothing.
fn read_body(path: &[Q], expr: &str) -> String {
    format!(
        "opt(() => {{ const e = one({}); return ({expr}); }})",
        js_path(path)
    )
}

/// ONE ELEMENT a path reaches: its reads and its actions.
#[derive(Clone)]
pub struct Part<'p> {
    ui: Ui<'p>,
    path: Vec<Q>,
    name: String,
}

impl<'p> Part<'p> {
    /// The part `name` inside this one.
    #[must_use]
    pub fn part(&self, name: &str) -> Part<'p> {
        let mut path = self.path.clone();
        path.push(Q::part(name));
        self.ui.at(&path)
    }

    async fn read(&self, what: &str, expr: &str) -> crate::Result<Value> {
        self.ui
            .run(
                &format!("{} {what}", self.name),
                &read_body(&self.path, expr),
            )
            .await
    }

    /// Whether the page has it.
    ///
    /// # Errors
    /// The page's.
    pub async fn present(&self) -> crate::Result<bool> {
        Ok(self.read("present", "true").await?.as_bool() == Some(true))
    }

    /// Whether it is drawn: a box, and visible.
    ///
    /// # Errors
    /// The page's.
    pub async fn shown(&self) -> crate::Result<bool> {
        Ok(self.read("shown", "seen(e) === ''").await?.as_bool() == Some(true))
    }

    /// The text it shows (its shadow root's included); `None` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn text(&self) -> crate::Result<Option<String>> {
        Ok(self
            .read("text", "txt(e)")
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// Its box on the screen; `None` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn rect(&self) -> crate::Result<Option<Rect>> {
        Ok(crate::cdp::page::rect_of(
            &self.read("rect", "box(e)").await?,
        ))
    }

    /// Its attribute `name` (a state it says: `aria-pressed`, `aria-expanded`); `None` when
    /// absent or unset.
    ///
    /// # Errors
    /// The page's.
    pub async fn attr(&self, name: &str) -> crate::Result<Option<String>> {
        Ok(self
            .read(
                &format!("attr {name}"),
                &format!("e.getAttribute({})", js::lit(name)),
            )
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// Its computed style `prop` (`display`, `color`); `None` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn style(&self, prop: &str) -> crate::Result<Option<String>> {
        Ok(self
            .read(
                &format!("style {prop}"),
                &format!("getComputedStyle(e).getPropertyValue({})", js::lit(prop)),
            )
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// An input's value; `None` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn value(&self) -> crate::Result<Option<String>> {
        Ok(self
            .read("value", "e.value ?? null")
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// `f` (a JS function of the element, `(e) => …`) on it; `Null` when absent. For a state
    /// the page holds as no attribute (a scroll size, a property a renderer sets).
    ///
    /// # Errors
    /// The page's.
    pub async fn eval(&self, f: &str) -> crate::Result<Value> {
        self.read("eval", &format!("({f})(e)")).await
    }

    /// The robot that stands in it (#1481): `{mood, skin, label, colours, box}`: its mood, its skin, its accessible label, how many
    /// colours its picture has (one: nothing is drawn), and where it stands (`{x, y, w, h}`). `Null` when none does.
    ///
    /// # Errors
    /// The page's.
    pub async fn robot(&self) -> crate::Result<Value> {
        self.eval("(e) => { const c = e.querySelector('canvas'); if (!c) return null; const b = c.getBoundingClientRect(); const px = new Uint32Array(c.getContext('2d').getImageData(0, 0, c.width, c.height).data.buffer); return {mood: c.dataset.mood, skin: c.dataset.skin, label: c.getAttribute('aria-label'), colours: new Set(px).size, box: {x: b.x, y: b.y, w: b.width, h: b.height}}; }")
            .await
    }

    /// How many robots are drawn in the view it belongs to (its shadow root), hidden ones not counted.
    ///
    /// # Errors
    /// The page's.
    pub async fn robots_in_its_view(&self) -> crate::Result<u64> {
        self.eval("(e) => [...e.getRootNode().querySelectorAll('canvas')].filter((c) => c.getBoundingClientRect().width > 0).length")
            .await
            .map(|n| n.as_u64().unwrap_or(0))
    }

    /// Keep, from now on, each mood its robot comes to and count its drawings; [`Part::robot_seen`] reads them.
    ///
    /// # Errors
    /// The page's.
    pub async fn watch_robot(&self) -> crate::Result<()> {
        self.eval("(e) => { const c = e.querySelector('canvas'), w = c.watched = {moods: [c.dataset.mood], draws: 0}; const pen = c.getContext('2d'), draw = pen.drawImage; pen.drawImage = function (...a) { w.draws++; return draw.apply(this, a); }; new MutationObserver((all) => { all.slice(1).forEach((m) => w.moods.push(m.oldValue)); w.moods.push(c.dataset.mood); }).observe(c, {attributes: true, attributeFilter: ['data-mood'], attributeOldValue: true}); return true; }")
            .await
            .map(|_| ())
    }

    /// What [`Part::watch_robot`] kept: the moods in their order, and the drawings so far.
    ///
    /// # Errors
    /// The page's.
    pub async fn robot_seen(&self) -> crate::Result<(Vec<String>, u64)> {
        let v = self
            .eval("(e) => e.querySelector('canvas').watched")
            .await?;
        let moods = v["moods"].as_array().into_iter().flatten();
        Ok((
            moods
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect(),
            v["draws"].as_u64().unwrap_or(0),
        ))
    }

    /// Click it, as a person does: it must be drawn, in the viewport and the top element at
    /// its centre.
    ///
    /// # Errors
    /// Absent, not drawn, outside the viewport or covered (the error names the step and why).
    pub async fn click(&self) -> crate::Result<()> {
        self.ui
            .click(&format!("click {}", self.name), &self.path)
            .await
    }

    /// Click it with Shift held (a Shift-click is a different intent: Shift+close deletes).
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn click_shift(&self) -> crate::Result<()> {
        self.press("click_shift", 1, SHIFT).await
    }

    /// Double-click it, as a person does: two presses at its centre, the second one counted
    /// as the second click (the page gets two clicks, then a `dblclick`).
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn double_click(&self) -> crate::Result<()> {
        self.press("double_click", 2, 0).await
    }

    /// `clicks` presses of the left button at its centre with `modifiers` held, once `hit`
    /// says a press there lands on it.
    async fn press(&self, step: &str, clicks: u32, modifiers: u32) -> crate::Result<()> {
        let (x, y) = self.point(step).await?;
        for n in 1..=clicks {
            self.ui.pg.mouse("mousePressed", x, y, n, modifiers).await?;
            self.ui
                .pg
                .mouse("mouseReleased", x, y, n, modifiers)
                .await?;
        }
        Ok(())
    }

    /// Right-click its centre (a context menu).
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn right_click(&self) -> crate::Result<()> {
        let at = self
            .ui
            .run(
                &format!("right_click {}", self.name),
                &format!("hit(one({}))", js_path(&self.path)),
            )
            .await?;
        let (x, y) = (
            at["x"].as_f64().unwrap_or(f64::NAN),
            at["y"].as_f64().unwrap_or(f64::NAN),
        );
        if !x.is_finite() || !y.is_finite() {
            return Err(format!(
                "ui step `right_click {}` failed: no point ({at})",
                self.name
            )
            .into());
        }
        for typ in ["mousePressed", "mouseReleased"] {
            self.ui
                .pg
                .cdp(
                    "Input.dispatchMouseEvent",
                    json!({"type": typ, "x": x, "y": y, "button": "right", "clickCount": 1}),
                )
                .await?;
        }
        Ok(())
    }

    /// Drag it with the left button by (`dx`, `dy`) screen pixels: pressed at its centre, moved,
    /// released there (a cell's head moves the cell; the page sends the move as the drag ends).
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn drag_by(&self, dx: f64, dy: f64) -> crate::Result<()> {
        let (x, y) = self.point("drag_by").await?;
        self.ui.pg.mouse("mousePressed", x, y, 1, 0).await?;
        self.ui
            .pg
            .cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseMoved", "x": x + dx, "y": y + dy, "button": "left", "buttons": 1}),
            )
            .await?;
        self.ui
            .pg
            .mouse("mouseReleased", x + dx, y + dy, 1, 0)
            .await
    }

    /// The wheel turned `dy` px over its middle (a scrolling box: a list, a terminal, a dialog).
    ///
    /// # Errors
    /// Absent, or the page's.
    pub async fn wheel(&self, dy: f64) -> crate::Result<()> {
        let r = self
            .rect()
            .await?
            .ok_or_else(|| format!("ui step `wheel {}` failed: it is absent", self.name))?;
        self.ui
            .pg
            .cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseWheel", "x": r.x + r.w / 2.0, "y": r.y + r.h / 2.0, "deltaX": 0, "deltaY": dy}),
            )
            .await?;
        Ok(())
    }

    /// A touchpad's pinch over its middle: `times` 2 spreads the fingers to twice, 0.5 closes them
    /// to half. A page that does not take it is zoomed as a whole (`visualViewport.scale`). It is
    /// sent as the page gets it, eight turns of the wheel with Ctrl held, each taken before the
    /// next: the browser's own gesture joins its events when it is busy, and its size is not exact.
    ///
    /// # Errors
    /// Absent, or the page's.
    pub async fn pinch(&self, times: f64) -> crate::Result<()> {
        const TURNS: u32 = 8;
        let r = self
            .rect()
            .await?
            .ok_or_else(|| format!("ui step `pinch {}` failed: it is absent", self.name))?;
        for _ in 0..TURNS {
            self.ui
                .pg
                .cdp(
                    "Input.dispatchMouseEvent",
                    json!({"type": "mouseWheel", "x": r.x + r.w / 2.0, "y": r.y + r.h / 2.0, "deltaX": 0, "deltaY": -100.0 * times.ln() / f64::from(TURNS), "modifiers": 2}),
                )
                .await?;
        }
        Ok(())
    }

    /// Where a pointer action `act` on it lands: its centre, once [`js::PRELUDE`]'s `hit` says
    /// the action lands on it.
    async fn point(&self, act: &str) -> crate::Result<(f64, f64)> {
        let step = format!("{act} {}", self.name);
        self.ui.onto(&step, &self.path).await?;
        let at = self
            .ui
            .run(&step, &format!("still(() => one({}))", js_path(&self.path)))
            .await?;
        let (x, y) = (
            at["x"].as_f64().unwrap_or(f64::NAN),
            at["y"].as_f64().unwrap_or(f64::NAN),
        );
        if !x.is_finite() || !y.is_finite() {
            return Err(format!("ui step `{step}` failed: no point ({at})").into());
        }
        Ok((x, y))
    }

    /// The pointer onto its centre, as a user's comes before a click (hover-only controls show).
    ///
    /// # Errors
    /// Absent, or the page's.
    pub async fn hover(&self) -> crate::Result<()> {
        // a WebKitGTK window: the window's own pointer move onto it
        if let Under::WebKit(wk) = self.ui.pg {
            return wk.hover(&format!("hover {}", self.name), &self.path).await;
        }
        self.ui
            .onto(&format!("hover {}", self.name), &self.path)
            .await
    }

    /// Focus it; the page's focus (through shadow roots) must then be it.
    ///
    /// # Errors
    /// Absent, or the focus went elsewhere.
    pub async fn focus(&self) -> crate::Result<()> {
        self.ui
            .run(
                &format!("focus {}", self.name),
                &format!("(() => {{ const e = one({}); e.focus(); if (focused() !== e) throw new Error(`the focus is on ${{named(focused())}}`); return true; }})()", js_path(&self.path)),
            )
            .await
            .map(|_| ())
    }

    /// Type `text` into it (focused first) and read it back: its value must then be `text`.
    ///
    /// # Errors
    /// As [`Part::focus`], or the value does not read back exactly.
    pub async fn type_text(&self, text: &str) -> crate::Result<()> {
        self.focus().await?;
        self.ui
            .pg
            .cdp("Input.insertText", json!({"text": text}))
            .await?;
        let got = self.value().await?;
        if got.as_deref() != Some(text) {
            return Err(format!(
                "ui step `type into {}` failed: it reads back {got:?}, typed {text:?}",
                self.name
            )
            .into());
        }
        Ok(())
    }

    /// Mark this very element, unseen on the page: an element drawn in its place later has no mark
    /// ([`Part::marked`]). False when it is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn mark(&self) -> crate::Result<bool> {
        let v = self
            .eval("(e) => { e.__e2e_mark = true; return true; }")
            .await?;
        Ok(v.as_bool() == Some(true))
    }

    /// Whether the element there now is the one [`Part::mark`] marked; false when it is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn marked(&self) -> crate::Result<bool> {
        Ok(self.eval("(e) => e.__e2e_mark === true").await?.as_bool() == Some(true))
    }
}

/// THE CANVAS (`canvas.js`).
#[derive(Clone, Copy)]
pub struct Canvas<'p> {
    ui: Ui<'p>,
}

impl<'p> Canvas<'p> {
    fn root(&self) -> Part<'p> {
        self.ui.at(&[Q::part("canvas")])
    }

    /// Whether the canvas is on the page.
    ///
    /// # Errors
    /// The page's.
    pub async fn present(&self) -> crate::Result<bool> {
        self.root().present().await
    }

    /// Its pane (the canvas element).
    #[must_use]
    pub fn pane(&self) -> Part<'p> {
        self.root()
    }

    /// The view switch's modes, in its order.
    ///
    /// # Errors
    /// The page's.
    pub async fn view_modes(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "canvas.view_modes",
                &format!(
                    "opt(() => all({}).map((b) => b.dataset.part.slice(5))) ?? []",
                    js_path(&[Q::keyed("view")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The view switch's button for `mode`.
    #[must_use]
    pub fn switch(&self, mode: &str) -> Part<'p> {
        self.ui.at(&[Q::part(&format!("view:{mode}"))])
    }

    /// The view switch itself (hidden where the column is forced).
    #[must_use]
    pub fn view_switch(&self) -> Part<'p> {
        self.ui.at(&[Q::part("view-switch")])
    }

    /// The day and night switch.
    #[must_use]
    pub fn theme_switch(&self) -> Part<'p> {
        self.ui.at(&[Q::part("theme")])
    }

    /// The mode the switch shows pressed; `None` when no button is.
    ///
    /// # Errors
    /// The page's.
    pub async fn view_mode(&self) -> crate::Result<Option<String>> {
        let v = self
            .ui
            .run("canvas.view_mode", &format!("opt(() => all({}).find((b) => b.getAttribute('aria-pressed') === 'true')?.dataset.part.slice(5) ?? null)", js_path(&[Q::keyed("view")])))
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// The mode the canvas draws (a narrow page draws the column, whatever is chosen).
    ///
    /// # Errors
    /// The page's.
    pub async fn shown_mode(&self) -> crate::Result<Option<String>> {
        self.root().attr("data-view").await
    }

    /// Whether the canvas draws `mode` with its button pressed.
    ///
    /// # Errors
    /// The page's.
    pub async fn is_mode(&self, mode: &str) -> crate::Result<bool> {
        Ok(self.shown_mode().await?.as_deref() == Some(mode)
            && self.view_mode().await?.as_deref() == Some(mode))
    }

    /// Click the switch's `mode`, then wait for the canvas to draw it. On a page just opened the
    /// agents column comes after the canvas and pushes it, its switch too: the click is made once
    /// the list is there, so it does not land where the switch was.
    ///
    /// # Errors
    /// The agents list never came, the button is not clickable, or the canvas did not draw
    /// `mode` in [`ACT_S`].
    pub async fn set_view_mode(&self, mode: &str) -> crate::Result<()> {
        let list = self
            .ui
            .at(&[Q::of("agents", "slot"), Q::part("agents-list")]);
        self.ui
            .expect("the agents list beside the canvas", 30.0, || list.shown())
            .await?;
        self.switch(mode).click().await?;
        self.ui
            .expect(&format!("canvas.set_view_mode({mode})"), ACT_S, || {
                self.is_mode(mode)
            })
            .await
    }

    /// The free canvas, as a person has it: a page with no lists shows it alone (#1366); one with
    /// lists opens in fit, and it is picked with the view switch.
    ///
    /// # Errors
    /// As [`Canvas::set_view_mode`], or the page does not draw it in [`ACT_S`].
    pub async fn free(&self) -> crate::Result<()> {
        if self.view_switch().shown().await? {
            return self.set_view_mode("spatial").await;
        }
        self.ui
            .expect("the free canvas", ACT_S, || async {
                Ok(self.shown_mode().await?.as_deref() == Some("spatial"))
            })
            .await
    }

    /// A spot on the bare canvas near (x, y) (page coordinates): nothing but the canvas under it, with room for a cell to the right and below it. `None` when there is none.
    ///
    /// # Errors
    /// The page's.
    pub async fn free_spot(&self, x: f64, y: f64) -> crate::Result<Option<(f64, f64)>> {
        let body = format!(
            "(() => {{ const pane = one({}); const inFrame = (e) => {{ for (let n = e; n; n = n.parentNode || n.host) if (n.dataset && n.dataset.part === 'frame') return true; return false; }}; \
             const ok = (x, y) => {{ if (x < 20 || y < 20 || x > innerWidth - 520 || y > innerHeight - 420) return false; const t = top(x, y); return !!t && within(pane, t) && !inFrame(t); }}; \
             const pts = []; for (let gx = 20; gx < innerWidth - 520; gx += 40) for (let gy = 20; gy < innerHeight - 420; gy += 40) pts.push([gx, gy]); \
             pts.sort((a, b) => Math.hypot(a[0] - {x}, a[1] - {y}) - Math.hypot(b[0] - {x}, b[1] - {y})); \
             if (ok({x}, {y})) return [{x}, {y}]; return pts.find((p) => ok(p[0], p[1])) || null; }})()",
            js_path(&[Q::part("canvas")])
        );
        let v = self.ui.run("canvas.free_spot", &body).await?;
        Ok(v.as_array()
            .and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))))
    }

    /// The agents with a frame on the canvas, in page order.
    ///
    /// # Errors
    /// The page's.
    pub async fn cells(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "canvas.cells",
                &format!(
                    "opt(() => all({}).map((f) => f.dataset.agent)) ?? []",
                    js_path(&[Q::part("frame")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The agents whose frame is drawn visible, in page order.
    ///
    /// # Errors
    /// The page's.
    pub async fn shown_cells(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run("canvas.shown_cells", &format!("opt(() => all({}).filter((f) => getComputedStyle(f).visibility === 'visible').map((f) => f.dataset.agent)) ?? []", js_path(&[Q::part("frame")])))
            .await?;
        Ok(strings(&v))
    }

    /// The agents whose frame holds a terminal, in page order.
    ///
    /// # Errors
    /// The page's.
    pub async fn terminals(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "canvas.terminals",
                &format!("opt(() => all({}).filter((f) => deep(f, {}).length > 0).map((f) => f.dataset.agent)) ?? []", js_path(&[Q::part("frame")]), js::lit(&Q::part("terminal").css())),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The world's transform (the camera: `translate(x, y) scale(z)`).
    ///
    /// # Errors
    /// The page's.
    pub async fn camera(&self) -> crate::Result<Option<String>> {
        Ok(self
            .ui
            .at(&[Q::part("world")])
            .eval("(e) => e.style.transform")
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// The hint shown while an agent is viewed full.
    #[must_use]
    pub fn full_hint(&self) -> Part<'p> {
        self.ui.at(&[Q::part("full-hint")])
    }

    /// Whether an agent is viewed full (its hint is up).
    ///
    /// # Errors
    /// The page's.
    pub async fn full_view(&self) -> crate::Result<bool> {
        Ok(self.full_hint().eval("(e) => !e.hidden").await?.as_bool() == Some(true))
    }

    /// Pick `agent` as the one the canvas shows: its row in the agents list, clicked; the list
    /// then says it is selected.
    ///
    /// # Errors
    /// As [`AgentsList::click`], or the list did not select it in [`ACT_S`].
    pub async fn select(&self, agent: &str) -> crate::Result<()> {
        let list = self.ui.agents_list();
        list.click(agent).await?;
        self.ui
            .expect(&format!("canvas.select({agent})"), ACT_S, || async {
                Ok(list.selected().await?.as_deref() == Some(agent))
            })
            .await
    }
}

/// AN AGENT'S FRAME on the canvas.
#[derive(Clone)]
pub struct Cell<'p> {
    ui: Ui<'p>,
    id: String,
}

impl<'p> Cell<'p> {
    fn path(&self) -> Vec<Q> {
        vec![Q::of(&self.id, "frame")]
    }

    /// The frame itself.
    #[must_use]
    pub fn frame(&self) -> Part<'p> {
        self.ui.at(&self.path())
    }

    /// A part of the frame or of its renderer (`frame-head`, `max`, a part the renderer declares).
    #[must_use]
    pub fn part(&self, name: &str) -> Part<'p> {
        self.frame().part(name)
    }

    /// The frame's body: the renderer's shadow host.
    #[must_use]
    pub fn body(&self) -> Part<'p> {
        self.part("frame-body")
    }

    /// Whether the frame is on the page.
    ///
    /// # Errors
    /// The page's.
    pub async fn present(&self) -> crate::Result<bool> {
        self.frame().present().await
    }

    /// Whether the renderer has drawn into the body (its shadow root holds an element).
    ///
    /// # Errors
    /// The page's.
    pub async fn drawn(&self) -> crate::Result<bool> {
        Ok(self
            .body()
            .eval("(e) => (e.shadowRoot?.childElementCount ?? 0) > 0")
            .await?
            .as_bool()
            == Some(true))
    }

    /// What the body shows; `None` when the frame is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn text(&self) -> crate::Result<Option<String>> {
        self.body().text().await
    }

    /// The renderer's markup (the body's shadow root); `None` when the frame is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn html(&self) -> crate::Result<Option<String>> {
        Ok(self
            .body()
            .eval("(e) => e.shadowRoot ? e.shadowRoot.innerHTML : ''")
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// Where the canvas placed the frame, in world units `[x, y, w, h]`; `None` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn placed(&self) -> crate::Result<Option<[f64; 4]>> {
        let v = self
            .frame()
            .eval(
                "(e) => [e.style.left, e.style.top, e.style.width, e.style.height].map(parseFloat)",
            )
            .await?;
        let n: Vec<f64> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        Ok(<[f64; 4]>::try_from(n).ok())
    }

    /// The frame's drawn size `[w, h]` (layout pixels); `None` when absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn size(&self) -> crate::Result<Option<[f64; 2]>> {
        let v = self
            .frame()
            .eval("(e) => [e.offsetWidth, e.offsetHeight]")
            .await?;
        let n: Vec<f64> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        Ok(<[f64; 2]>::try_from(n).ok())
    }

    /// Whether the body's content overflows it `[across, down]`; `None` when absent or not drawn.
    ///
    /// # Errors
    /// The page's.
    pub async fn overflows(&self) -> crate::Result<Option<[bool; 2]>> {
        let v = self.body().eval("(d) => d.shadowRoot ? [d.scrollWidth > d.clientWidth + 1, d.scrollHeight > d.clientHeight + 1] : null").await?;
        let n: Vec<bool> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_bool)
            .collect();
        Ok(<[bool; 2]>::try_from(n).ok())
    }

    /// Whether the head's control `name` (`min`, `max`) shows pressed: the frame minimized, the frame viewed full. `None` when the frame is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn pressed(&self, name: &str) -> crate::Result<Option<bool>> {
        Ok(self
            .part(name)
            .attr("aria-pressed")
            .await?
            .map(|v| v == "true"))
    }

    /// Whether it is minimized to its bar.
    ///
    /// # Errors
    /// The page's.
    pub async fn minimized(&self) -> crate::Result<bool> {
        Ok(self.pressed("min").await? == Some(true))
    }

    /// Whether it is viewed full (not fit).
    ///
    /// # Errors
    /// The page's.
    pub async fn full(&self) -> crate::Result<bool> {
        Ok(self.pressed("max").await? == Some(true))
    }

    /// Click one of the head's controls ([`FRAME_CONTROLS`]).
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn control(&self, name: &str) -> crate::Result<()> {
        self.part(name).click().await
    }
}

/// THE ACTION POPUP (`action_popup.js`).
#[derive(Clone, Copy)]
pub struct Popup<'p> {
    ui: Ui<'p>,
}

impl<'p> Popup<'p> {
    /// Its input.
    #[must_use]
    pub fn input(&self) -> Part<'p> {
        self.ui
            .at(&[Q::part("action-popup"), Q::part("action-input")])
    }

    /// Whether it is open.
    ///
    /// # Errors
    /// The page's.
    pub async fn open(&self) -> crate::Result<bool> {
        self.ui.at(&[Q::part("action-popup")]).present().await
    }

    /// Open it with a double-click at (x, y) (empty canvas there); its input then holds the focus.
    ///
    /// # Errors
    /// It did not open with the focus in its input in [`ACT_S`].
    pub async fn open_at(&self, x: f64, y: f64) -> crate::Result<()> {
        for c in [1, 2] {
            self.ui.pg.mouse("mousePressed", x, y, c, 0).await?;
            self.ui.pg.mouse("mouseReleased", x, y, c, 0).await?;
        }
        let input = self.input();
        self.ui
            .expect(&format!("popup.open_at({x}, {y})"), ACT_S, || async {
                Ok(input.eval(IS_FOCUSED).await?.as_bool() == Some(true))
            })
            .await
    }

    /// Where a person adds a cell on a phone: the middle of the strip after the last cell, scrolled to. A double tap
    /// there opens it.
    ///
    /// # Errors
    /// The page draws no such strip (a wide page, or one with lists).
    pub async fn end_of_phone(&self) -> crate::Result<(f64, f64)> {
        let end = self.ui.at(&[Q::part("add-here")]);
        end.eval("(e) => (e.scrollIntoView({block: 'end'}), true)")
            .await?;
        let r = end
            .rect()
            .await?
            .ok_or("the page has no strip after its last cell")?;
        Ok((r.x + r.w / 2.0, r.y + r.h / 2.0))
    }

    /// Open it with the keyboard, Ctrl+K (the page takes Ctrl or Cmd): it opens at the pointer,
    /// its input then holds the focus.
    ///
    /// # Errors
    /// It did not open with the focus in its input in [`ACT_S`].
    pub async fn open_with_key(&self) -> crate::Result<()> {
        for typ in ["keyDown", "keyUp"] {
            self.ui
                .pg
                .cdp(
                    "Input.dispatchKeyEvent",
                    json!({"type": typ, "key": "k", "code": "KeyK", "windowsVirtualKeyCode": 75, "modifiers": 2}),
                )
                .await?;
        }
        let input = self.input();
        self.ui
            .expect("popup.open_with_key", ACT_S, || async {
                Ok(input.eval(IS_FOCUSED).await?.as_bool() == Some(true))
            })
            .await
    }

    /// The tile kinds it offers, in its order.
    ///
    /// # Errors
    /// The page's.
    pub async fn tiles(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "popup.tiles",
                &format!(
                    "opt(() => all({}).map((t) => t.dataset.part.slice(5))) ?? []",
                    js_path(&[Q::part("action-popup"), Q::keyed("tile")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The labels of the tiles it offers, in its order (a coding agent's tile is labelled by its name).
    ///
    /// # Errors
    /// The page's.
    pub async fn labels(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "popup.labels",
                &format!(
                    "opt(() => all({}).map((t) => txt(deep(t, {})[0]))) ?? []",
                    js_path(&[Q::part("action-popup"), Q::keyed("tile")]),
                    js::lit(&Q::part("tile-label").css())
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The hover text (`title`) of the tile labelled `label`; `None` when there is none.
    ///
    /// # Errors
    /// The page's.
    pub async fn title_of(&self, label: &str) -> crate::Result<Option<String>> {
        let v = self
            .ui
            .run(
                "popup.title_of",
                &format!(
                    "opt(() => all({}).find((t) => txt(deep(t, {})[0]) === {})?.title ?? null)",
                    js_path(&[Q::part("action-popup"), Q::keyed("tile")]),
                    js::lit(&Q::part("tile-label").css()),
                    js::lit(label)
                ),
            )
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// Open it at (x, y) and pick the tile labelled `label` with a click.
    ///
    /// # Errors
    /// As [`Popup::open_at`]; no such tile in [`ACT_S`]; the tile is covered.
    pub async fn pick(&self, x: f64, y: f64, label: &str) -> crate::Result<()> {
        self.open_at(x, y).await?;
        self.ui
            .expect(&format!("popup.pick({label})"), ACT_S, || async {
                Ok(self.labels().await?.iter().any(|l| l == label))
            })
            .await?;
        let i = self
            .labels()
            .await?
            .iter()
            .position(|l| l == label)
            .ok_or("popup.pick: the tile went")?;
        let at = self
            .ui
            .run(
                &format!("popup.pick({label})"),
                &format!(
                    "hit(all({})[{i}])",
                    js_path(&[Q::part("action-popup"), Q::keyed("tile")])
                ),
            )
            .await?;
        let (px, py) = (
            at["x"].as_f64().unwrap_or(f64::NAN),
            at["y"].as_f64().unwrap_or(f64::NAN),
        );
        if !px.is_finite() || !py.is_finite() {
            return Err(
                format!("ui step `popup.pick({label})` failed: no point to click ({at})").into(),
            );
        }
        self.ui.pg.click_at(px, py).await
    }

    /// Dismiss it with Escape; it must then be gone.
    ///
    /// # Errors
    /// It stayed in [`ACT_S`].
    pub async fn close(&self) -> crate::Result<()> {
        self.ui.pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27})).await?;
        self.ui
            .expect("popup.close", ACT_S, || async { Ok(!self.open().await?) })
            .await
    }

    /// Type `text` into its input (it must read back).
    ///
    /// # Errors
    /// As [`Part::type_text`].
    pub async fn type_text(&self, text: &str) -> crate::Result<()> {
        self.input().type_text(text).await
    }

    /// Go with what is selected: Enter in its input.
    ///
    /// # Errors
    /// The page's.
    pub async fn enter(&self) -> crate::Result<()> {
        self.ui.pg.cdp("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13})).await?;
        Ok(())
    }

    /// Choose the tile `kind` with a click.
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn choose(&self, kind: &str) -> crate::Result<()> {
        self.ui
            .at(&[Q::part("action-popup"), Q::part(&format!("tile:{kind}"))])
            .click()
            .await
    }

    /// Double-click at (x, y), type `text`, Enter: what the popup offers first for it is placed there.
    ///
    /// # Errors
    /// As [`Popup::open_at`] and [`Popup::type_text`].
    pub async fn spot(&self, x: f64, y: f64, text: &str) -> crate::Result<()> {
        self.open_at(x, y).await?;
        self.type_text(text).await?;
        self.enter().await
    }
}

/// THE AGENTS LIST (`agents_renderer.js`).
#[derive(Clone, Copy)]
pub struct AgentsList<'p> {
    ui: Ui<'p>,
}

impl<'p> AgentsList<'p> {
    fn root() -> Q {
        Q::part("agents-list")
    }

    /// Whether the list is on the page.
    ///
    /// # Errors
    /// The page's.
    pub async fn present(&self) -> crate::Result<bool> {
        self.ui.at(&[Self::root()]).present().await
    }

    /// Whether the list is drawn (its column shown).
    ///
    /// # Errors
    /// The page's.
    pub async fn shown(&self) -> crate::Result<bool> {
        self.ui.at(&[Self::root()]).shown().await
    }

    /// An agent row: `agent-row:chat` for a chat agent, `agent-row:tool` for any other.
    fn any_row(id: Option<&str>) -> Q {
        Q {
            agent: id.map(str::to_string),
            part: Some("agent-row:".into()),
            prefix: true,
        }
    }

    /// The agent rows, in their order.
    ///
    /// # Errors
    /// The page's.
    pub async fn rows(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "agents_list.rows",
                &format!(
                    "opt(() => all({}).map((r) => r.dataset.agent)) ?? []",
                    js_path(&[Self::root(), Self::any_row(None)])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The chat agents' rows (`agent-row:chat`), in their order.
    ///
    /// # Errors
    /// The page's.
    pub async fn chats(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "agents_list.chats",
                &format!(
                    "opt(() => all({}).map((r) => r.dataset.agent)) ?? []",
                    js_path(&[Self::root(), Q::part("agent-row:chat")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// The selected agent row; `None` when none is.
    ///
    /// # Errors
    /// The page's.
    pub async fn selected(&self) -> crate::Result<Option<String>> {
        let v = self
            .ui
            .run("agents_list.selected", &format!("opt(() => all({}).find((r) => r.getAttribute('aria-selected') === 'true')?.dataset.agent ?? null)", js_path(&[Self::root(), Self::any_row(None)])))
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// Agent `id`'s row.
    #[must_use]
    pub fn row(&self, id: &str) -> Part<'p> {
        self.ui.at(&[Self::root(), Self::any_row(Some(id))])
    }

    /// The line (`line_summary`) agent `id`'s row shows under its name; `None` when the row shows none.
    ///
    /// # Errors
    /// The page's.
    pub async fn line_of(&self, id: &str) -> crate::Result<Option<String>> {
        self.row(id).part("row-line").text().await
    }

    /// Click agent `id`'s row.
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn click(&self, id: &str) -> crate::Result<()> {
        self.row(id).part("row-main").click().await
    }

    /// The fold twisty of agent `id`'s row (a row with something under it has one).
    #[must_use]
    pub fn twisty(&self, id: &str) -> Part<'p> {
        self.row(id).part("row.fold")
    }

    /// Whether agent `id`'s branch is folded (its twisty says so); `None` when the row has no twisty.
    ///
    /// # Errors
    /// The page's.
    pub async fn folded(&self, id: &str) -> crate::Result<Option<bool>> {
        Ok(self
            .twisty(id)
            .attr("aria-expanded")
            .await?
            .map(|v| v == "false"))
    }

    /// The row of the Waiting for you box that stands for the open question of `asker`.
    #[must_use]
    pub fn waiting_row(&self, asker: &str) -> Part<'p> {
        self.ui.at(&[
            Self::root(),
            Q::part("waiting"),
            Q::of(asker, "waiting.row"),
        ])
    }

    /// Whether the list has its filter box.
    ///
    /// # Errors
    /// The page's.
    pub async fn has_filter(&self) -> crate::Result<bool> {
        self.ui
            .at(&[Self::root(), Q::part("filter")])
            .present()
            .await
    }

    /// Whether the Waiting for you box is drawn (something asks).
    ///
    /// # Errors
    /// The page's.
    pub async fn waiting_shown(&self) -> crate::Result<bool> {
        self.ui
            .at(&[Self::root(), Q::part("waiting")])
            .shown()
            .await
    }

    /// Whether the Full switch is on.
    ///
    /// # Errors
    /// The page's.
    pub async fn full_on(&self) -> crate::Result<bool> {
        Ok(self
            .ui
            .at(&[Self::root(), Q::part("full-switch")])
            .attr("aria-checked")
            .await?
            .as_deref()
            == Some("true"))
    }

    /// Whether the Files switch is on.
    ///
    /// # Errors
    /// The page's.
    pub async fn files_on(&self) -> crate::Result<bool> {
        Ok(self
            .ui
            .at(&[Self::root(), Q::part("files-switch")])
            .attr("aria-checked")
            .await?
            .as_deref()
            == Some("true"))
    }

    /// Type `text` into the filter, replacing what it held (`""` clears it).
    ///
    /// # Errors
    /// As [`Part::type_text`].
    pub async fn set_filter(&self, text: &str) -> crate::Result<()> {
        let f = self.ui.at(&[Self::root(), Q::part("filter")]);
        f.eval("(i) => { i.value = ''; i.dispatchEvent(new Event('input', {bubbles: true})); return true; }").await?;
        if text.is_empty() {
            return Ok(());
        }
        f.type_text(text).await
    }

    /// The ring around the focused search box: `{drawn, cut}`, `cut` the px of it that an area
    /// which clips what it holds leaves out, on the side it leaves out most.
    ///
    /// # Errors
    /// The search box is absent.
    pub async fn filter_ring(&self) -> crate::Result<Value> {
        let f = self.ui.at(&[Self::root(), Q::part("filter")]);
        f.eval(
            r"(i) => {
  const box = i.parentElement, s = getComputedStyle(box).boxShadow, out = s === 'none' || s.includes('inset') ? 0 : Math.max(...[...s.matchAll(/(-?[\d.]+)px/g)].map((m) => +m[1]));
  const b = box.getBoundingClientRect();
  let cut = 0;
  for (let e = box; e; e = e.parentElement ?? e.getRootNode().host) {
    if (e === box || getComputedStyle(e).overflowX === 'visible') continue;
    const r = e.getBoundingClientRect();
    cut = Math.max(cut, r.left - (b.left - out), b.right + out - r.right, r.top - (b.top - out));
  }
  return {drawn: s !== 'none', cut};
}",
        )
        .await
    }

    /// Set the Full switch (the whole kernel tree), then wait for it to say so.
    ///
    /// # Errors
    /// As [`Part::click`], or it did not turn in [`ACT_S`].
    pub async fn set_full(&self, on: bool) -> crate::Result<()> {
        self.set_switch("full-switch", on).await
    }

    /// Set the Files switch (files in the tree), then wait for it to say so.
    ///
    /// # Errors
    /// As [`AgentsList::set_full`].
    pub async fn set_files(&self, on: bool) -> crate::Result<()> {
        self.set_switch("files-switch", on).await
    }

    async fn set_switch(&self, part: &str, on: bool) -> crate::Result<()> {
        let sw = self.ui.at(&[Self::root(), Q::part(part)]);
        let want = on.to_string();
        if sw.attr("aria-checked").await?.as_deref() == Some(want.as_str()) {
            return Ok(());
        }
        // the list redraws after a switch: the next one is clicked once it has its box again
        self.ui
            .expect(&format!("agents_list.{part} shown"), ACT_S, || async {
                sw.shown().await
            })
            .await?;
        sw.click().await?;
        self.ui
            .expect(&format!("agents_list.{part}({on})"), ACT_S, || async {
                Ok(sw.attr("aria-checked").await?.as_deref() == Some(want.as_str()))
            })
            .await
    }
}

/// THE FILES the agents list shows (its `file:<path>` rows).
#[derive(Clone, Copy)]
pub struct Files<'p> {
    ui: Ui<'p>,
}

impl<'p> Files<'p> {
    /// The file rows' paths, in their order.
    ///
    /// # Errors
    /// The page's.
    pub async fn rows(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "files.rows",
                &format!(
                    "opt(() => all({}).map((r) => r.dataset.part.slice(5))) ?? []",
                    js_path(&[AgentsList::root(), Q::keyed("file")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// `path`'s row.
    #[must_use]
    pub fn row(&self, path: &str) -> Part<'p> {
        self.ui
            .at(&[AgentsList::root(), Q::part(&format!("file:{path}"))])
    }

    /// Open `path` on the canvas: the pointer onto its row (the open button shows on hover),
    /// then its open button.
    ///
    /// # Errors
    /// As [`Part::hover`] and [`Part::click`].
    pub async fn open(&self, path: &str) -> crate::Result<()> {
        let row = self.row(path);
        row.hover().await?;
        row.part("row-open").click().await
    }
}

/// THE KERNELS LIST (`kernels_renderer.js`).
#[derive(Clone, Copy)]
pub struct KernelsList<'p> {
    ui: Ui<'p>,
}

impl<'p> KernelsList<'p> {
    /// The kernel rows' keys (`here` for this kernel, else the kernel's guid), in their order.
    ///
    /// # Errors
    /// The page's.
    pub async fn rows(&self) -> crate::Result<Vec<String>> {
        let v = self
            .ui
            .run(
                "kernels_list.rows",
                &format!(
                    "opt(() => all({}).map((r) => r.dataset.part.slice(7))) ?? []",
                    js_path(&[Q::part("kernels-list"), Q::keyed("kernel")])
                ),
            )
            .await?;
        Ok(strings(&v))
    }

    /// Unfold the connected kernels: a press on this kernel's line, when they are folded.
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn unfold(&self) -> crate::Result<()> {
        let here = self
            .ui
            .at(&[Q::part("kernels-list"), Q::part("kernel:here")]);
        if here.attr("aria-expanded").await?.as_deref() == Some("false") {
            here.click().await?;
        }
        Ok(())
    }

    /// Click kernel `key`'s row.
    ///
    /// # Errors
    /// As [`Part::click`].
    pub async fn click(&self, key: &str) -> crate::Result<()> {
        self.ui
            .at(&[Q::part("kernels-list"), Q::part(&format!("kernel:{key}"))])
            .click()
            .await
    }
}

/// THE SIDEBAR (`sidebar_renderer.js`): the page's lists in one column, and the one control that hides and shows them.
#[derive(Clone, Copy)]
pub struct Sidebar<'p> {
    ui: Ui<'p>,
}

impl<'p> Sidebar<'p> {
    /// The control that hides the lists and shows them again.
    #[must_use]
    pub fn toggle(&self) -> Part<'p> {
        self.ui.at(&[Q::part("show-hide")])
    }

    /// The slot child `id`'s list is drawn in.
    #[must_use]
    pub fn slot(&self, id: &str) -> Part<'p> {
        self.ui.at(&[Q::of(id, "slot")])
    }

    /// The column's edge, dragged to resize it (#1364).
    #[must_use]
    pub fn edge(&self) -> Part<'p> {
        self.ui.at(&[Q::part("side-edge")])
    }

    /// Whether the lists are shown; `None` when there is no control.
    ///
    /// # Errors
    /// The page's.
    pub async fn shown(&self) -> crate::Result<Option<bool>> {
        Ok(self
            .toggle()
            .attr("aria-expanded")
            .await?
            .map(|v| v == "true"))
    }

    /// Show or hide the lists with their control, then wait for it to say so.
    ///
    /// # Errors
    /// As [`Part::click`], or it did not turn in [`ACT_S`].
    pub async fn set_shown(&self, on: bool) -> crate::Result<()> {
        if self.shown().await? == Some(on) {
            return Ok(());
        }
        self.toggle().click().await?;
        self.ui
            .expect(&format!("sidebar.set_shown({on})"), ACT_S, || async {
                Ok(self.shown().await? == Some(on))
            })
            .await
    }
}

/// THE TERMINAL in an agent's frame (`terminal_view.js`): its xterm sits on the frame body.
#[derive(Clone)]
pub struct Terminal<'p> {
    ui: Ui<'p>,
    id: String,
    /// drawn as a leaf of a dock, not as a frame
    dock: bool,
}

impl<'p> Terminal<'p> {
    /// The element the terminal's renderer is mounted on: a frame's body, or a dock's leaf.
    fn body(&self) -> Part<'p> {
        if self.dock {
            self.ui.leaf(&self.id).part("leaf-body")
        } else {
            self.ui.cell(&self.id).body()
        }
    }

    /// The element a part of the terminal is under: its frame, or its leaf.
    fn host(&self) -> Part<'p> {
        if self.dock {
            self.ui.leaf(&self.id)
        } else {
            self.ui.cell(&self.id).frame()
        }
    }

    /// The box xterm reads keys from.
    #[must_use]
    pub fn input(&self) -> Part<'p> {
        self.host().part("terminal-input")
    }

    /// Whether the frame holds a terminal.
    ///
    /// # Errors
    /// The page's.
    pub async fn present(&self) -> crate::Result<bool> {
        self.host().part("terminal").present().await
    }

    /// The first `lines` lines of its buffer (all with `None`), one `\n` after each; `None`
    /// when the frame holds no terminal.
    ///
    /// # Errors
    /// The page's.
    pub async fn text(&self, lines: Option<usize>) -> crate::Result<Option<String>> {
        let n = lines.map_or_else(|| "Infinity".to_string(), |n| n.to_string());
        let v = self
            .body()
            .eval(&format!(
                "(f) => {{ const t = f.xterm; if (!t) return null; const b = t.buffer.active; let s = ''; for (let i = 0; i < Math.min(b.length, {n}); i++) {{ const l = b.getLine(i); if (l) s += l.translateToString(true) + '\\n'; }} return s; }}"
            ))
            .await?;
        Ok(v.as_str().map(str::to_string))
    }

    /// Its first line, trimmed; `None` when it holds no terminal.
    ///
    /// # Errors
    /// The page's.
    pub async fn first_line(&self) -> crate::Result<Option<String>> {
        Ok(self.text(Some(1)).await?.map(|s| s.trim().to_string()))
    }

    /// Type `line` and press Enter: the terminal is clicked (it takes the keys), and the line
    /// must then show in its buffer.
    ///
    /// # Errors
    /// The terminal is not clickable, the focus is not its input, or the line did not show in [`ACT_S`].
    pub async fn type_line(&self, line: &str) -> crate::Result<()> {
        self.host().part("terminal").click().await?;
        let on = self.input().eval(IS_FOCUSED).await?;
        if on.as_bool() != Some(true) {
            return Err(format!(
                "ui step `terminal({}).type_line` failed: the focus is not the terminal's input",
                self.id
            )
            .into());
        }
        let before = self.text(None).await?.unwrap_or_default();
        self.ui
            .pg
            .cdp("Input.insertText", json!({"text": line}))
            .await?;
        self.ui.pg.enter().await?;
        self.ui
            .expect(
                &format!("terminal({}).type_line({line:?})", self.id),
                ACT_S,
                || async {
                    Ok(self
                        .text(None)
                        .await?
                        .is_some_and(|after| line_is_new(&before, &after, line)))
                },
            )
            .await
    }
}

/// Whether `line` shows in `after` more times than in `before`: text that was already in the
/// buffer does not count as the typed line.
fn line_is_new(before: &str, after: &str, line: &str) -> bool {
    after.matches(line).count() > before.matches(line).count()
}

/// A JSON array of strings as a `Vec` (anything else is left out).
pub(super) fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests;
