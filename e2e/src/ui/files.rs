//! The files an agent's answer names (#1374), as one page shows them: expressions over the
//! driver's prelude ([`super::js::wrap`]), so a Chrome page and a WebKitGTK window read the same.

use super::js::lit;
use super::Q;

/// What the page shows: the answer and its buttons, the card, the chat's place and draft, the opened file's preview
/// (`file`: the one preview with a Back that is drawn; of a text its first line, `code`, and the first and the last line in
/// view, `lines`), and the browser's history.
pub const STATE: &str = r#"(() => {
  const q = (s) => opt(() => all([s])) ?? [];
  const vis = (e) => seen(e) === '';
  const msgs = q('[data-part="msg:assistant"]');
  const dlg = q('[data-part="dialog"]')[0] ?? null;
  const text = q('[data-part="text"]')[0] ?? null;
  const back = q('[data-part="preview.back"]').filter(vis);
  const root = back.length ? back[0].getRootNode() : null;
  const img = root ? root.querySelector('.pv-img img') : null;
  const t = (s) => root.querySelector(s)?.textContent ?? '';
  const scroll = root ? root.querySelector('.pv-scroll') : null;
  const code = root ? root.querySelector('[data-part="preview-code"]') : null;
  const row = code ? code.offsetHeight / (code.textContent.split('\n').length - 1) : 0;
  return {
    answer: msgs.length ? msgs.at(-1).textContent : '',
    opens: q('[data-part="file-open"]').map((b) => [b.textContent, b.dataset.path]),
    card: q('[data-part="files-file"]').map((b) => b.dataset.path),
    thumbs: q('[data-part="files-thumb"]').length,
    drawn: q('[data-part="files-thumb"]').filter((i) => i.complete && i.naturalWidth > 0).length,
    chat: dlg ? {seen: vis(dlg), top: Math.round(dlg.scrollTop), box: box(dlg)} : null,
    draft: text ? text.value : null,
    file: root ? {pos: t('[data-part="preview.pos"]'), name: t('.pv-name'), img: !!img && img.naturalWidth > 0, pdf: !!root.querySelector('object.pv-pdf'), md: !!root.querySelector('[data-part="preview-markdown"]'),
      code: code ? code.textContent.split('\n')[0] : null, lines: scroll && row > 0 ? [Math.floor(scroll.scrollTop / row) + 1, Math.ceil((scroll.scrollTop + scroll.clientHeight) / row)] : null,
      says: [...root.querySelectorAll('.pv-card, .pv-note:not([hidden]), .pv-body > div')].map((e) => e.textContent).join(' | ').slice(0, 300), box: box(back[0].closest('.preview-view') ?? back[0])} : null,
    list: {inner: q('[data-part="file:out/inner.txt"]').filter(vis).length, out: q('[data-part="file:out"]').map((e) => e.getAttribute('aria-selected'))[0] ?? null},
    entry: !!(history.state && history.state.fantasticFile === true), len: history.length, width: innerWidth,
  };
})()"#;

/// The agents whose cells the free canvas draws.
pub const CELLS: &str = "(opt(() => all(['[data-part=\"frame\"]'])) ?? []).filter((e) => seen(e) === '').map((e) => e.dataset.agent)";

/// Whether the page that was asked to load again (`window.__before` set on the old one) is drawn.
pub const PAGE_AGAIN: &str =
    "!window.__before && opt(() => one(['[data-part=\"canvas\"]'])) !== null";

/// A click on the `n`th drawn element of part `part`, where a click lands on it.
#[must_use]
pub fn click(part: &str, n: usize) -> String {
    let sel = lit(&Q::part(part).css());
    format!("(() => {{ const e = all([{sel}]).filter((x) => seen(x) === '')[{n}]; if (!e) throw new Error('no drawn {part} #{n}'); hit(e); e.click(); return true; }})()")
}

/// A wheel's turn on `e`: the chat takes a move with no hand in it, right after its rows changed, for the browser's own.
const HAND: &str = "e.dispatchEvent(new WheelEvent('wheel', {bubbles: true, composed: true})); ";

/// The `n`th drawn element of part `part` scrolled into view, where a [`click`] reaches it.
#[must_use]
pub fn into_view(part: &str, n: usize) -> String {
    let sel = lit(&Q::part(part).css());
    format!("(() => {{ const e = all([{sel}]).filter((x) => seen(x) === '')[{n}]; if (!e) throw new Error('no drawn {part} #{n}'); {HAND}e.scrollIntoView({{block: 'center'}}); return true; }})()")
}

/// The chat scrolled to `top`.
#[must_use]
pub fn place(top: i64) -> String {
    let dialog = lit(&Q::part("dialog").css());
    format!("(() => {{ const e = one([{dialog}]); {HAND}e.scrollTop = {top}; return true; }})()")
}

/// Whether agent `id` has its column in the page's columns view.
#[must_use]
pub fn in_columns(id: &str) -> String {
    format!(
        "opt(() => all([{}]))?.some((e) => e.dataset.agent === {}) ?? false",
        lit(&Q::part("leaf").css()),
        lit(id)
    )
}

/// The agents with a row in the agents list, in its order: a JS expression.
pub const AGENT_ROWS: &str =
    r#"(opt(() => all(['[data-part^="agent-row:"]'])) ?? []).map((e) => e.dataset.agent)"#;

/// A press on agent `id`'s row in the agents list, brought into view first.
#[must_use]
pub fn press_agent_row(id: &str) -> String {
    format!(
        r#"(() => {{ const row = all(['[data-part^="agent-row:"]']).find((e) => e.dataset.agent === {}); const b = row.querySelector('[data-part="row-main"]') ?? row; b.scrollIntoView({{block: 'center'}}); hit(b); b.click(); return true; }})()"#,
        lit(id)
    )
}

/// What the page's frame of agent `id` shows: null until its view is drawn, else `text`, how much it says, and `refused`,
/// the refusal it shows ("" for none).
#[must_use]
pub fn opened(id: &str) -> String {
    format!(
        r#"(() => {{
  const frame = (opt(() => all(['.agent-frame'])) ?? []).find((e) => e.dataset.agent === {} && e.offsetWidth > 0);
  const root = [...(frame?.querySelectorAll('*') ?? [])].map((e) => e.shadowRoot).find(Boolean);
  const drawn = root?.querySelector('.view, .name-only');
  // what it shows, the views inside it too (a file is drawn by a view of its own)
  const deep = (n) => [...(n?.childNodes ?? [])].map((e) => e.nodeType === 3 ? e.data : /^(STYLE|SCRIPT)$/.test(e.nodeName) ? '' : deep(e.shadowRoot) + deep(e)).join('');
  const text = deep(root);
  return drawn ? {{refused: root.querySelector('.refused-why')?.textContent ?? text.match(/holds no .{{1,60}}/)?.[0] ?? '', text: text.length}} : null;
}})()"#,
        lit(id)
    )
}

/// The newest message of the chat the page shows: whether the person sees it (`seen`), and how many there are.
pub const NEWEST_SEEN: &str = r#"(() => {
  const box = (opt(() => all(['[data-part="dialog"]'])) ?? []).filter((e) => seen(e) === '')[0];
  const rows = [...(box?.querySelectorAll('[data-part^="msg:"]') ?? [])];
  const b = box?.getBoundingClientRect(), m = rows.at(-1)?.getBoundingClientRect();
  return {n: rows.length, seen: !!m && m.height > 0 && m.bottom <= b.bottom + 1 && m.bottom > b.top};
})()"#;

/// From here on the page notes every light that runs over a call of the chat it shows: how it moves, by name.
pub const NOTE_SWEEPS: &str = r#"(() => {
  const roots = new Set((opt(() => all(['[data-part="dialog"]'])) ?? []).map((e) => e.getRootNode()));
  window.__sweeps = [];
  for (const root of roots) root.addEventListener('animationstart', (e) => {
    if (e.pseudoElement !== '::after' || !/^m-(done|fail)$/.test(e.animationName)) return;
    const a = e.target.getAnimations({subtree: true}).find((x) => x.animationName === e.animationName);
    const t = a?.effect.getTiming() ?? {}, k = a?.effect.getKeyframes() ?? [];
    window.__sweeps.push({name: e.animationName, ms: t.duration ?? 0, moves: new Set(k.map((f) => f.transform)).size > 1, shown: k[0]?.opacity === '1'});
  });
  return true;
})()"#;

/// What [`NOTE_SWEEPS`] noted.
pub const SWEEPS: &str = "window.__sweeps ?? []";

/// The strip over the exec agent's terminal: what it says, and whether the terminal starts above its end (`over`).
#[must_use]
pub fn exec_strip() -> String {
    r#"(() => {
  const strip = one(['.jobs-head']), term = one(['.term-host']);
  return {text: seen(strip) === '' ? strip.querySelector('.n').textContent : null, over: term.getBoundingClientRect().top < strip.getBoundingClientRect().bottom - 1};
})()"#
        .into()
}

/// The chat scrolled to `top`, with `draft` typed in its input and not sent.
#[must_use]
pub fn place_and_draft(top: i64, draft: &str) -> String {
    let (dialog, text, draft) = (
        lit(&Q::part("dialog").css()),
        lit(&Q::part("text").css()),
        lit(draft),
    );
    format!("(() => {{ const e = one([{dialog}]); {HAND}e.scrollTop = {top}; const t = one([{text}]); t.value = {draft}; t.dispatchEvent(new Event('input', {{bubbles: true}})); return true; }})()")
}
