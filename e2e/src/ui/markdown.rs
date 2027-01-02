//! A DRAWN MARKDOWN TEXT in the driver (#1353): what the page made of it (`bundles/markdown`), in a
//! chat's bubble or in the previewer. Each function answers a JS expression over the driver's
//! prelude ([`js::wrap`]), which runs the same in a Chrome page and in a WebKitGTK window; `path`
//! reaches the element that holds the text, the last one where it reaches several.

use super::{js, Q};

/// The agents' bubbles of the one chat the page shows (a cell docked in the column has no frame of its own).
#[must_use]
pub fn in_chat() -> Vec<Q> {
    vec![Q::part("msg:assistant")]
}

/// The Markdown file the one previewer the page shows has drawn.
#[must_use]
pub fn in_preview() -> Vec<Q> {
    vec![Q::part("preview-markdown")]
}

/// `body` over `held`, the element the path reaches, and `md`, the drawn text in it; null before it is drawn.
fn over(path: &[Q], body: &str) -> String {
    let sels: Vec<String> = path.iter().map(Q::css).collect();
    format!(
        "opt(() => {{ const held = all({}).at(-1); const md = held.querySelector('.md'); if (!md) return null; {body} }})",
        js::path(&sels)
    )
}

/// What was made of the text: `made` counts the elements by kind (`wrong`: the formulas shown as
/// their source, `foreign`: elements only markup in the text could have made), `text` is the words
/// with the formulas left out, `fonts` the formula fonts the page has loaded, `wide` the boxes
/// that scroll sideways and `out` how far each kind reaches past the text's box (px).
#[must_use]
pub fn drawn(path: &[Q]) -> String {
    over(
        path,
        r#"
  const n = (s) => md.querySelectorAll(s).length;
  const words = md.cloneNode(true);
  for (const e of words.querySelectorAll('.katex')) e.remove();
  const room = held.getBoundingClientRect(), boxes = {table: '.md-scroll', math: '.md-block', code: 'pre'};
  const wide = [], out = {};
  for (const [k, s] of Object.entries(boxes)) for (const e of md.querySelectorAll(s)) {
    if (e.scrollWidth > e.clientWidth + 1) { e.scrollLeft = 40; if (e.scrollLeft > 0 && !wide.includes(k)) wide.push(k); e.scrollLeft = 0; }
    out[k] = Math.max(out[k] ?? 0, Math.round(e.getBoundingClientRect().right - room.right));
  }
  return {
    made: {heading: n('h1, h2'), strong: n('strong'), em: n('em'), del: n('del'), item: n('li'), task: n('li > input'), quote: n('blockquote'), link: n('a'), row: n('tr'), pre: n('pre'),
      colored: n('pre [class^="tk-"]'), math: n('.md-math:not(.md-wrong) .katex-html'), block: n('.md-block .katex-html'), wrong: n('.md-wrong'), foreign: n('script, iframe, object, b, img, style')},
    text: words.textContent, fonts: [...document.fonts].filter((f) => f.family.includes('KaTeX') && f.status === 'loaded').length,
    styled: getComputedStyle(md.querySelector('.katex') ?? md).fontFamily, wide, out, column: held.scrollWidth <= held.clientWidth, ran: window.__ran ?? null,
  };"#,
    )
}

/// How each kind of text reads against what stands behind it: its contrast ratio (WCAG), by kind.
#[must_use]
pub fn contrast(path: &[Q]) -> String {
    over(
        path,
        r#"
  const g = document.createElement('canvas').getContext('2d', {willReadFrequently: true});
  const rgba = (c) => { g.clearRect(0, 0, 1, 1); g.fillStyle = c; g.fillRect(0, 0, 1, 1); const [r, gr, b, a] = g.getImageData(0, 0, 1, 1).data; return [r, gr, b, a / 255]; };
  const over = (top, under) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
  const behind = (e) => {
    const layers = [];
    for (let x = e; x; x = x.parentNode ?? x.host) if (x.nodeType === 1) { const c = rgba(getComputedStyle(x).backgroundColor); if (c[3] > 0) layers.push(c); if (c[3] === 1) break; }
    return layers.reverse().reduce((u, c) => over(c, u), layers.length && layers[0][3] === 1 ? layers[0] : [128, 128, 128, 1]);
  };
  const lum = (c) => { const [r, gr, b] = c.map((v) => { const s = v / 255; return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * gr + 0.0722 * b; };
  const ratio = (e) => { const b = behind(e), a = lum(over(rgba(getComputedStyle(e).color), b)), z = lum(b); return Math.round(10 * (Math.max(a, z) + 0.05) / (Math.min(a, z) + 0.05)) / 10; };
  const kinds = {heading: 'h1', words: 'p', quote: 'blockquote p', link: 'a', cell: 'td', head: 'th', code: 'p code', block: 'pre code', math: '.katex-html', wrong: '.md-wrong'};
  return Object.fromEntries(Object.entries(kinds).map(([k, s]) => [k, md.querySelector(s)]).filter(([, e]) => e).map(([k, e]) => [k, ratio(e)]));"#,
    )
}

/// Select the text: all of it, or from the first word set in bold to the end of the first formula; and take what a copy event then
/// puts on the clipboard. `key`: the event comes from a pressed key ([`COPIED`] answers it); else it is made here and answered at once.
#[must_use]
pub fn copy(path: &[Q], all: bool, key: bool) -> String {
    let ends = if all {
        "[md, 0, md, md.childNodes.length]"
    } else {
        "[md.querySelector('strong').firstChild, 0, md.querySelector('.md-math'), 1]"
    };
    let then = if key {
        "window.__copied = null; window.addEventListener('copy', (e) => { window.__copied = e.clipboardData.getData('text/plain'); }, {once: true}); return true;"
    } else {
        "const e = new ClipboardEvent('copy', {bubbles: true, cancelable: true, composed: true, clipboardData: new DataTransfer()}); md.dispatchEvent(e); return e.clipboardData.getData('text/plain');"
    };
    over(
        path,
        &format!("getSelection().setBaseAndExtent(...{ends}); {then}"),
    )
}

/// What the copy key of [`copy`] put on the clipboard; null before the event came.
pub const COPIED: &str = "window.__copied ?? null";

/// From now on, note each state the last text of the one chat the page shows takes as it grows: the formulas, tables, code blocks
/// and list items drawn, its words, and which node is the first coloured word of its code (`word`: each node has its number).
/// [`GROWN`] reads the notes.
#[must_use]
pub fn watch() -> String {
    format!(
        r#"(() => {{
  const d = one({}), seen = window.__grown = [], words = [];
  const had = deep(d, {}).length;
  new MutationObserver(() => {{
    const all = deep(d, {}), md = all.length > had ? all.at(-1).querySelector('.md') : null;
    if (!md) return;
    const n = (s) => md.querySelectorAll(s).length;
    const s = {{math: n('.katex-html'), tables: n('table'), code: n('pre'), items: n('li'), text: md.textContent}};
    const first = md.querySelector('pre [class^="tk-"]');
    if (first && !words.includes(first)) words.push(first);
    if (first) s.word = words.indexOf(first);
    if (seen.at(-1)?.text !== s.text) seen.push(s);
  }}).observe(d, {{childList: true, subtree: true, characterData: true}});
  return true;
}})()"#,
        js::path(&[Q::part("dialog").css()]),
        js::lit(&Q::part("msg:assistant").css()),
        js::lit(&Q::part("msg:assistant").css()),
    )
}

/// The states [`watch`] noted, in order.
pub const GROWN: &str = "window.__grown ?? []";
