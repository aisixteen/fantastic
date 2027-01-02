//! THE TERMINAL INSTRUMENTS in the driver (#921): the page-side reads the load, fidelity,
//! renderer and zoom probes take of terminals (their screen text, renderer, grid, pixels, the
//! WebGL counters, the frame rate). A terminal is the frame body's xterm; its parts are xterm's
//! own markup, so this file is the one place that names it. The reads are plain JS expressions
//! (`*_expr`), so a probe can run them on any lane (a CDP page, a WebKitGTK window); `Ui`
//! wraps the ones a CDP page asks for.

use serde_json::Value;

use super::{js, Ui, Q};

/// Shared page-side definitions: the terminal frames, a screen's text, one frame by agent.
fn defs() -> String {
    format!(
        r#"const FR = {fr}, BD = {bd}, CV = {cv};
const T = () => [...document.querySelectorAll(FR)].map((f) => ({{f, id: f.dataset.agent, b: f.querySelector(BD)}})).filter((x) => x.b && x.b.xterm);
const scr = (t) => {{ const b = t.buffer.active; let s = ''; for (let i = 0; i < t.rows; i++) {{ const l = b.getLine(b.viewportY + i); if (l) s += l.translateToString(true) + '\n'; }} return s; }};
const by = (id) => T().find((x) => x.id === id);
const sr = (x) => x.b.shadowRoot;
const vis = () => T().filter((x) => {{ const r = x.f.getBoundingClientRect(); return r.right > 0 && r.bottom > 0 && r.left < innerWidth && r.top < innerHeight; }});
const pix = (x) => sr(x)?.querySelector('.xterm-screen canvas:not(.xterm-link-layer)');"#,
        fr = js::lit(&Q::part("frame").css()),
        bd = js::lit(&Q::part("frame-body").css()),
        cv = js::lit(&Q::part("canvas").css())
    )
}

/// `body` (an expression over the shared definitions) as one self-contained expression.
fn x(body: &str) -> String {
    format!("(() => {{ {} return ({body}); }})()", defs())
}

/// The canvas has mounted.
#[must_use]
pub fn canvas_up_expr() -> String {
    x("!!document.querySelector(CV)")
}

/// How many frames the page draws.
#[must_use]
pub fn frames_expr() -> String {
    x("document.querySelectorAll(FR).length")
}

/// `n` terminals, each with something on its screen.
#[must_use]
pub fn up_expr(n: usize) -> String {
    x(&format!(
        "T().length === {n} && T().every((t) => scr(t.b.xterm).trim().length > 0)"
    ))
}

/// Every terminal's screen shows a ticker line (`1234.567890`).
#[must_use]
pub fn ticking_expr() -> String {
    x(r"T().every((t) => /\d+\.\d{6}/.test(scr(t.b.xterm)))")
}

/// The renderer each terminal draws with (`webgl`, `dom`), in page order.
#[must_use]
pub fn renderers_expr() -> String {
    x("T().map((t) => t.b.dataset.renderer ?? null)")
}

/// `n` terminals, all drawing with `mode`.
#[must_use]
pub fn on_expr(n: usize, mode: &str) -> String {
    x(&format!(
        "T().length === {n} && T().every((t) => t.b.dataset.renderer === {})",
        js::lit(mode)
    ))
}

/// All drawing with the DOM renderer, completely: no live WebGL addon, and xterm's own rows hold the text.
#[must_use]
pub fn dom_complete_expr(n: usize) -> String {
    x(&format!(
        "T().length === {n} && T().every((t) => t.b.dataset.renderer === 'dom' && t.b.webgl === undefined && (sr(t)?.querySelector('.xterm-rows')?.textContent ?? '').trim().length > 0)"
    ))
}

/// Per terminal, what [`dom_complete_expr`] looks at (a failure's evidence).
#[must_use]
pub fn dom_detail_expr() -> String {
    x("T().map((t) => ({renderer: t.b.dataset.renderer ?? null, webgl: t.b.webgl !== undefined, rows: (sr(t)?.querySelector('.xterm-rows')?.textContent ?? '').trim().length, canvases: sr(t)?.querySelectorAll('.xterm-screen canvas').length ?? 0}))")
}

/// The WebGL renderer's render counter.
#[must_use]
pub fn webgl_renders_expr() -> String {
    x("((globalThis.__fantasticWebgl || {}).renders || 0)")
}

/// The WebGL counters `{u, px, r}` (uploads, uploaded pixels, renders).
#[must_use]
pub fn webgl_counters_expr() -> String {
    x("({u: (globalThis.__fantasticWebgl || {}).uploads || 0, px: (globalThis.__fantasticWebgl || {}).uploadPx || 0, r: (globalThis.__fantasticWebgl || {}).renders || 0})")
}

/// One second of animation frames, counted: the frame rate.
#[must_use]
pub fn fps_expr() -> String {
    "new Promise((res) => { let n = 0; const t = performance.now(); const f = () => { n++; if (performance.now() - t < 1000) requestAnimationFrame(f); else res(n); }; requestAnimationFrame(f); })".to_string()
}

/// The frame rate over a window of `ms` (the frames counted over the measured time).
#[must_use]
pub fn fps_over_expr(ms: u32) -> String {
    format!("new Promise((res) => {{ let n = 0; const t = performance.now(); const f = () => {{ n++; const e = performance.now() - t; if (e < {ms}) requestAnimationFrame(f); else res(n * 1000 / e); }}; requestAnimationFrame(f); }})")
}

/// Start the frame-rate window of `ms` (kept in `window.__fps`): ends when [`fps_await_expr`] is read.
#[must_use]
pub fn fps_start_expr(ms: u32) -> String {
    format!("(window.__fps = new Promise((res) => {{ let n = 0; const t = performance.now(); const f = () => {{ n++; const e = performance.now() - t; if (e < {ms}) requestAnimationFrame(f); else res(n * 1000 / e); }}; requestAnimationFrame(f); }}), null)")
}

/// The window [`fps_start_expr`] began.
#[must_use]
pub fn fps_await_expr() -> String {
    "window.__fps".to_string()
}

/// The measurement E88 polls: per marker, the first render that shows its echo (`__ren[mk]`)
/// and that render presented, two animation frames later (`__lat[mk]`). Install it, then
/// [`measure_expr`] types a marker.
#[must_use]
pub fn measure_install_expr() -> String {
    x(r"(() => {
window.__lat = window.__lat || {};
window.__ren = window.__ren || {};
window.__measure = (cid, mk) => {
  const f = by(cid), t = f?.b.xterm;
  if (!t) return false;
  const shows = () => { const b = t.buffer.active; for (let i = 0; i < t.rows; i++) { const l = b.getLine(b.viewportY + i); if (l && l.translateToString(true).includes(mk)) return true; } return false; };
  const t0 = performance.now();
  const d = t.onRender(() => { if (!shows()) return; d.dispose(); window.__ren[mk] = performance.now() - t0;
    requestAnimationFrame(() => requestAnimationFrame(() => { window.__lat[mk] = performance.now() - t0; })); });
  t.input(': ' + mk + '\r', true);
  return true;
};
return true;
})()")
        .replace("by(cid)", "T().find((x) => x.id === cid)")
}

/// Type `: mk` into terminal `cid` as the keys do, timing its echo (see [`measure_install_expr`]).
#[must_use]
pub fn measure_expr(cid: &str, mk: &str) -> String {
    format!("window.__measure({}, {})", js::lit(cid), js::lit(mk))
}

/// `[__ren, __lat]`: the two maps the measurement fills.
#[must_use]
pub fn measure_seen_expr() -> String {
    "[window.__ren, window.__lat]".to_string()
}

/// The terminals on screen, as `[vis, up]`: how many are in the viewport, and how many of those show text.
#[must_use]
pub fn visible_up_expr() -> String {
    x("[vis().length, vis().filter((t) => scr(t.b.xterm).trim().length > 0).length]")
}

/// Some terminal is on screen and every one on screen shows text.
#[must_use]
pub fn visible_all_up_expr() -> String {
    x("vis().length > 0 && vis().every((t) => scr(t.b.xterm).trim().length > 0)")
}

/// The agent ids of the terminals on screen.
#[must_use]
pub fn visible_ids_expr() -> String {
    x("vis().map((t) => t.id)")
}

/// Whether each terminal's grid sits inside its visible area (one bool per terminal drawn).
#[must_use]
pub fn fit_expr() -> String {
    x("T().filter((t) => sr(t)?.querySelector('.xterm-screen')).map((t) => { const b = t.b, r = sr(t), xe = r.querySelector('.xterm'), s = r.querySelector('.xterm-screen'), cs = getComputedStyle(xe); return s.offsetWidth <= b.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight) + 0.5 && s.offsetHeight <= b.clientHeight - parseFloat(cs.paddingTop) - parseFloat(cs.paddingBottom) + 0.5; })")
}

/// `canvas` when some terminal draws to a canvas, else `dom`.
#[must_use]
pub fn drawn_by_expr() -> String {
    x("(T().map((t) => sr(t)?.querySelector('.xterm-screen canvas')).find(Boolean) ? 'canvas' : 'dom')")
}

/// Arm a timer in the page: the first render after which `mk` is on terminal `cid`'s screen is stamped in `window.__lat[mk]`.
#[must_use]
pub fn arm_expr(cid: &str, mk: &str) -> String {
    x(&format!(
        "(() => {{ window.__lat = window.__lat || {{}}; const f = T().find((x) => x.id === {cid}); const t = f && f.b.xterm; if (!t) return false; const t0 = performance.now(); const d = t.onRender(() => {{ if (scr(t).includes({mk})) {{ window.__lat[{mk}] = performance.now() - t0; d.dispose(); }} }}); return true; }})()",
        cid = js::lit(cid),
        mk = js::lit(mk)
    ))
}

/// The stamp [`arm_expr`] left for `mk` (null until drawn).
#[must_use]
pub fn lat_expr(mk: &str) -> String {
    format!("(window.__lat && window.__lat[{}]) ?? null", js::lit(mk))
}

/// What terminal `cid` shows, and whether the keys go to it: `{text, typed_into}`.
#[must_use]
pub fn screen_expr(cid: &str) -> String {
    x(&format!(
        "(() => {{ const f = T().find((x) => x.id === {}); const t = f && f.b.xterm; if (!t) return null; let a = document.activeElement; while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement; return {{text: scr(t), typed_into: a === t.textarea}}; }})()",
        js::lit(cid)
    ))
}

/// Add a style sheet to the page.
#[must_use]
pub fn css_expr(css: &str) -> String {
    format!("(() => {{ const s = document.createElement('style'); s.textContent = {}; document.head.appendChild(s); return true; }})()", js::lit(css))
}

/// A terminal's grid as the screen draws it, a JS function of the element its xterm sits on (a
/// frame body, a dock leaf's body): the screen's box, its scale, the grid size; null when not drawn.
const GRID_OF: &str = "(b) => { const t = b && b.xterm; const s = b && b.shadowRoot?.querySelector('.xterm-screen'); if (!t || !s || !s.offsetWidth) return null; const r = s.getBoundingClientRect(); return {x: r.x, y: r.y, w: r.width, h: r.height, scale: r.width / s.offsetWidth, cols: t.cols, rows: t.rows}; }";

/// A point on the canvas background (no cell, no chrome under it); null when there is none.
#[must_use]
pub fn background_point_expr() -> String {
    x("(() => { for (const [px, py] of [[innerWidth - 30, innerHeight - 30], [30, innerHeight - 30], [innerWidth / 2, innerHeight - 30], [innerWidth - 30, innerHeight / 2]]) { const e = document.elementFromPoint(px, py); if (e && e.closest(CV) && !e.closest(FR)) return [px, py]; } return null; })()")
}

/// Every rendered element under the canvas, pseudo-elements included, read for a backdrop blur;
/// `.term-stopped` (the veil that blurs a dead terminal on purpose) is exempt.
#[must_use]
pub fn blur_walk_expr() -> String {
    x(r#"(() => {
  const out = {n: 0, heads: 0, exempt: 0, bad: []};
  // every element under the canvas, the shadow roots of its hosts (the column view's dock) included
  const all = (r) => [...r.querySelectorAll('*')].flatMap((e) => (e.shadowRoot ? [e, ...all(e.shadowRoot)] : [e]));
  const root = document.querySelector(CV);
  for (const el of [root, ...all(root)]) {
    if (!el.getClientRects().length) continue;
    if (el.closest('.term-stopped')) { out.exempt++; continue; }
    if (el.matches('[data-part="frame-head"], [data-part="leaf-head"]')) out.heads++;
    for (const p of ['', '::before', '::after']) {
      out.n++;
      const bf = getComputedStyle(el, p || null).backdropFilter;
      if (bf !== 'none') out.bad.push(`${el.tagName.toLowerCase()}.${el.getAttribute('class') || ''}${p}=${bf}`);
    }
  }
  return out;
})()"#)
}

/// Count every draw call the background's canvas makes (install before the page loads, or run once now).
pub const COUNT_DRAWS: &str = "(() => { window.__draws = 0; for (const C of [window.WebGLRenderingContext, window.WebGL2RenderingContext]) { if (!C) continue; for (const f of ['drawArrays', 'drawElements']) { const o = C.prototype[f]; C.prototype[f] = function (...a) { if (this.canvas && this.canvas.id === 'bg') window.__draws++; return o.apply(this, a); }; } } })()";

/// From now: one sample per animation frame, 120 of them, in `window.__s`: `[draws so far, cells on screen, full view]`.
#[must_use]
pub fn watch_cells_expr() -> String {
    x("(() => { window.__s = []; const w = document.querySelector('[data-part=\"world\"]'); const tick = () => { const shown = [...document.querySelectorAll(FR)].filter((f) => getComputedStyle(f).visibility === 'visible').length; window.__s.push([window.__draws, getComputedStyle(w).visibility === 'visible' ? shown : 0, (() => { const h = document.querySelector('[data-part=\"full-hint\"]'); return !!h && !h.hidden; })()]); if (window.__s.length < 120) requestAnimationFrame(tick); }; requestAnimationFrame(tick); return window.__draws; })()")
}

/// The terminal pixel instrument E66 drives (`window.__fid`): each terminal's canvas drawn
/// into a 2D canvas, hashed, compared with a kept copy, and a per-frame watch for placeholder red.
#[must_use]
pub fn fidelity_expr() -> String {
    x(r"(window.__fid = (() => {
  const frames = () => T();
  const scratch = document.createElement('canvas'); const sx = scratch.getContext('2d', { willReadFrequently: true });
  const pixels = (f) => { const c = pix(f); if (!c || !c.width) return null;
    scratch.width = c.width; scratch.height = c.height; sx.clearRect(0, 0, c.width, c.height); sx.drawImage(c, 0, 0);
    return sx.getImageData(0, 0, c.width, c.height).data; };
  const hash = (d) => { let h = 2166136261 >>> 0; for (let i = 0; i < d.length; i += 4) { h ^= d[i] | (d[i+1] << 8) | (d[i+2] << 16) | (d[i+3] << 24); h = Math.imul(h, 16777619) >>> 0; } return h; };
  const reds = (d) => { let n = 0; for (let i = 0; i < d.length; i += 4) if (d[i] > 235 && d[i+1] < 25 && d[i+2] < 25 && d[i+3] > 235) n++; return n; };
  const lit = (d) => { let n = 0; for (let i = 3; i < d.length; i += 4) if (d[i] > 0) n++; return n; };
  const state = { frames: 0, redFrames: 0, redMax: 0, redWhere: [], watching: false };
  const watch = () => { if (!state.watching) return; state.frames++;
    for (const f of frames()) { const d = pixels(f); if (!d) continue; const r = reds(d);
      if (r > 0) { state.redFrames++; state.redMax = Math.max(state.redMax, r); if (state.redWhere.length < 20) state.redWhere.push(`${f.id}:${r}`); } }
    requestAnimationFrame(watch); };
  return {
    ids: () => frames().map((f) => f.id),
    snap: () => Object.fromEntries(frames().map((f) => { const d = pixels(f); return [f.id, d ? { h: hash(d), lit: lit(d), red: reds(d) } : null]; })),
    text: (id) => { const f = frames().find((x) => x.id === id); const t = f?.b.xterm; return t ? scr(t) : ''; },
    quiet: () => { for (const f of frames()) { const t = f.b.xterm; t.options.cursorBlink = false; t.options.cursorInactiveStyle = 'none'; t.blur?.(); } },
    clearAtlas: (id) => { const f = frames().find((x) => x.id === id); f?.b.webgl?.clearTextureAtlas(); },
    watchStart: () => { state.watching = true; requestAnimationFrame(watch); },
    watchStop: () => { state.watching = false; return state; },
    gl: () => ({ ...(globalThis.__fantasticWebgl || {}) }),
    keep: () => { window.__kept = Object.fromEntries(frames().map((f) => [f.id, pixels(f)?.slice() ?? null])); return true; },
    changed: () => Object.fromEntries(frames().map((f) => { const a = (window.__kept || {})[f.id], b = pixels(f);
      if (!a || !b || a.length !== b.length) return [f.id, -1];
      let n = 0; for (let i = 0; i < a.length; i += 4) if (a[i] !== b[i] || a[i+1] !== b[i+1] || a[i+2] !== b[i+2] || a[i+3] !== b[i+3]) n++; return [f.id, n]; })),
  };
})(), true)")
}

/// Remember each terminal's WebGL addon (`window.__glBefore`); the count of those that have one.
#[must_use]
pub fn webgl_remember_expr() -> String {
    x("(window.__glBefore = T().map((t) => t.b.webgl)).filter(Boolean).length")
}

/// Every terminal that had a WebGL addon has a new one (the page rebuilt it after a lost context).
#[must_use]
pub fn webgl_rebuilt_expr() -> String {
    x("(() => { const b = window.__glBefore; const now = T().map((t) => t.b.webgl); return now.length === b.length && now.every((w, i) => !b[i] || (w && w !== b[i])); })()")
}

impl<'p> Ui<'p> {
    /// Run one of this module's expressions.
    ///
    /// # Errors
    /// As [`crate::cdp::Page::js`].
    pub async fn term_js(&self, expr: &str) -> crate::Result<Value> {
        self.pg.js(expr).await
    }

    /// Whether `expr` (one of this module's) holds, polling at each page change for at most `secs`.
    ///
    /// # Errors
    /// As [`Ui::until`].
    pub async fn term_until(&self, secs: f64, expr: &str) -> crate::Result<bool> {
        self.until(secs, || async {
            Ok(crate::value::truthy(&self.pg.js(expr).await?))
        })
        .await
    }
}

impl<'p> super::Terminal<'p> {
    /// Its grid as the screen draws it: `{x, y, w, h, scale, cols, rows}`; `None` when not drawn.
    ///
    /// # Errors
    /// The page's.
    pub async fn grid(&self) -> crate::Result<Option<Value>> {
        let v = self.body().eval(GRID_OF).await?;
        Ok((!v.is_null()).then_some(v))
    }

    /// The part `name` the terminal draws on its frame or leaf (`terminal-start`, `terminal.again`,
    /// `terminal.auto`, `terminal.last`), to read and to press.
    #[must_use]
    pub fn part(&self, name: &str) -> super::Part<'p> {
        self.host().part(name)
    }

    /// Turn the mouse wheel by `dy` over the middle of the terminal (a negative `dy` scrolls up), as a person scrolls it.
    ///
    /// # Errors
    /// The terminal is not drawn, or the page's.
    pub async fn scroll(&self, dy: f64) -> crate::Result<()> {
        self.part("terminal").wheel(dy).await
    }

    /// Whether it shows the bottom of its buffer (the newest lines); `None` when it holds no terminal.
    ///
    /// # Errors
    /// The page's.
    pub async fn at_bottom(&self) -> crate::Result<Option<bool>> {
        let v = self
            .body()
            .eval("(f) => { const b = f.xterm?.buffer.active; return b ? b.viewportY >= b.baseY : null; }")
            .await?;
        Ok(v.as_bool())
    }

    /// Focus the terminal's input and type `text` then Enter as the keys do (no wait for the echo).
    ///
    /// # Errors
    /// The input is absent, or the page's.
    pub async fn type_raw(&self, text: &str) -> crate::Result<()> {
        self.input().focus().await?;
        self.ui
            .pg
            .cdp("Input.insertText", serde_json::json!({"text": text}))
            .await?;
        self.ui.pg.enter().await
    }
}

impl<'p> Ui<'p> {
    /// The page body's computed background colour.
    ///
    /// # Errors
    /// The page's.
    pub async fn body_color(&self) -> crate::Result<Value> {
        self.pg
            .js("getComputedStyle(document.body).backgroundColor")
            .await
    }

    /// The skin's accent token (`--fc-color-accent-base`), as the page computes it.
    ///
    /// # Errors
    /// The page's.
    pub async fn accent(&self) -> crate::Result<Value> {
        self.pg.js("getComputedStyle(document.documentElement).getPropertyValue('--fc-color-accent-base').trim()").await
    }

    /// What the canvas's background says it drew (`drawn`, `none`); null when it has no background element.
    ///
    /// # Errors
    /// The page's.
    pub async fn bg_drawn(&self) -> crate::Result<Value> {
        self.pg
            .js("document.getElementById('bg')?.dataset.background ?? null")
            .await
    }

    /// The css background of the page's background canvas (the light, or an image); empty when a scene of the page's GL is drawn.
    ///
    /// # Errors
    /// The page's.
    pub async fn bg_css(&self) -> crate::Result<String> {
        let v = self
            .pg
            .js("document.getElementById('bg')?.style.background ?? ''")
            .await?;
        Ok(v.as_str().unwrap_or("").to_string())
    }

    /// Whether the moving light is drawn behind the page's background canvas.
    ///
    /// # Errors
    /// The page's.
    pub async fn bg_flow(&self) -> crate::Result<bool> {
        let v = self
            .pg
            .js("(document.querySelector('canvas.bg-flow')?.width ?? 0) > 1")
            .await?;
        Ok(v.as_bool() == Some(true))
    }

    /// The colour the page itself is painted with.
    ///
    /// # Errors
    /// The page's.
    pub async fn ground(&self) -> crate::Result<Value> {
        self.pg
            .js("getComputedStyle(document.body).backgroundColor")
            .await
    }

    /// The colours the plate of agent `id`'s frame is painted with (its `::before`'s gradient); null when it is absent.
    ///
    /// # Errors
    /// The page's.
    pub async fn bezel(&self, id: &str) -> crate::Result<Value> {
        let f = js::lit(&Q::of(id, "frame").css());
        self.pg.js(&format!("(() => {{ const f = document.querySelector({f}); return f ? getComputedStyle(f, '::before').backgroundImage.match(/rgba?\\([^)]*\\)/g) : null; }})()")).await
    }

    /// The foreground colour terminal `id` draws with (its xterm theme); null until it has one.
    ///
    /// # Errors
    /// The page's.
    pub async fn terminal_foreground(&self, id: &str) -> crate::Result<Value> {
        self.pg
            .js(&x(&format!(
                "by({})?.b.xterm?.options?.theme?.foreground ?? null",
                js::lit(id)
            )))
            .await
    }
}

impl<'p> Ui<'p> {
    /// Every terminal's whole buffer (its scrollback too), one line to a space, the terminals joined by a space.
    ///
    /// # Errors
    /// The page's.
    pub async fn terminals_text(&self) -> crate::Result<String> {
        let v = self
            .pg
            .js(&x("T().map((t) => { const b = t.b.xterm.buffer.active; let s = ''; for (let i = 0; i < b.length; i++) { const l = b.getLine(i); if (l) s += l.translateToString(true) + ' '; } return s; }).join(' ')"))
            .await?;
        Ok(v.as_str().unwrap_or_default().to_string())
    }

    /// The stopped veils (a dead terminal's cover) still shown, their texts.
    ///
    /// # Errors
    /// The page's.
    pub async fn stopped_veils(&self) -> crate::Result<Vec<String>> {
        let v = self
            .pg
            .js(&x("[...document.querySelectorAll(FR)].flatMap((f) => { const b = f.querySelector(BD); return [f, ...(b && b.shadowRoot ? [b.shadowRoot] : [])].flatMap((r) => [...r.querySelectorAll('.term-stopped')]); }).filter((o) => !o.hidden).map((o) => o.textContent.trim())"))
            .await?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect())
    }
}

/// E65's WebGL suspects, one at a time and cumulative: `(name, css)`; the first is the baseline.
#[must_use]
pub fn webgl_experiments() -> Vec<(&'static str, &'static str)> {
    vec![
        ("baseline", ""),
        ("no scrollbars", ".xterm .scrollbar,.xterm .slider,.xterm-decoration-overview-ruler{display:none!important}"),
        ("no frame chrome", "[data-part=\"frame-head\"],[data-part^=\"resize:\"]{display:none!important}"),
        ("no link layer", ".xterm-screen canvas:not(:first-child){display:none!important}"),
    ]
}

/// E65's CSS suspects for the frame rate, one at a time and cumulative: `(name, css)`; the first is the baseline.
#[must_use]
pub fn css_experiments() -> Vec<(&'static str, &'static str)> {
    vec![
        ("baseline", ""),
        ("frame own layer", "[data-part=\"frame\"]{will-change:transform}"),
        ("rows own layer", ".xterm-rows{will-change:transform}"),
        ("opaque terminal bg", ".xterm .xterm-viewport,.xterm .xterm-screen,.xterm-rows{background:#0b0b10!important}"),
        ("no rounded clip", "[data-part=\"frame\"]{border-radius:0!important;overflow:visible!important}[data-part=\"frame-body\"]{overflow:visible!important}"),
        ("no cursor blink", ".xterm-cursor-blink,.xterm .xterm-cursor{animation:none!important}"),
        ("no backdrop blur", "[data-part=\"frame\"],[data-part=\"frame-head\"]{backdrop-filter:none!important;-webkit-backdrop-filter:none!important}"),
        ("no shadows/transitions", "[data-part=\"frame\"]{box-shadow:none!important;transition:none!important}"),
        ("no world will-change", "[data-part=\"world\"]{will-change:auto!important}"),
        ("frames contained", "[data-part=\"frame\"]{contain:strict}"),
    ]
}

/// Remove every frame's backdrop blur (an experiment).
#[must_use]
pub fn noblur_expr() -> String {
    css_expr("[data-part=\"frame\"],[data-part=\"frame-head\"]{backdrop-filter:none!important;-webkit-backdrop-filter:none!important}")
}

/// Resolves after the page has drawn `n` animation frames: the page's own pace, on any lane.
#[must_use]
pub fn frames_wait_expr(n: u32) -> String {
    format!("new Promise((r) => {{ let n = 0; const t = () => (++n >= {n} ? r(true) : requestAnimationFrame(t)); requestAnimationFrame(t); }})")
}
