// A TEXT THAT IS CUT, READ WHOLE (#1364). A name wider than its place ends in "…"; the pointer resting on
// it shows all of it in a small box under it. One listener for the whole page: it reads what the pointer
// is on through the renderers' shadow roots, so every view that cuts a text with `text-overflow: ellipsis`
// has this with nothing of its own. A text that fits shows nothing, and so does one whose own hover text
// (`title`) says it whole already. A touch has no hover.
//
// AN ELEMENT THAT SAYS MORE THAN ITS NAME carries that in `data-whole` (a row of the agents list: the
// agent's id, the file's path): resting on it longer shows that, cut or not, and one that is cut shows
// it in the same box.

import { tint, tok } from "../skin/css.js";

/** The parts this page piece draws (`data-part`, #921). */
export const PARTS = ["cut-text"];

/** How long the pointer rests on a cut text before the box shows, ms. */
export const REST_MS = 300;

/** The same on an element whose name is not cut but which says more (`data-whole`): long enough that a
 *  pointer going down a list shows none. */
export const WHOLE_MS = 900;

export const CUT_TEXT_CSS = `
  .cut-text { position: fixed; z-index: 1200; box-sizing: border-box; max-width: min(560px, calc(100vw - 16px)); max-height: 50vh; overflow: hidden;
    padding: 4px 8px; border-radius: ${tok("radius.control")}; border: 1px solid ${tint("color.ink", 10)}; background: ${tok("color.surface.raised")};
    color: ${tok("color.text.primary")}; font: 12px/1.45 ${tok("font.family.sans")}; box-shadow: ${tok("shadow.toast")}; white-space: pre-wrap; overflow-wrap: anywhere; pointer-events: none; }
  .cut-text[hidden] { display: none; }
`;

/** What stands at (`x`, `y`) on the page, innermost first, through the renderers' shadow roots. */
export function pathAt(doc, x, y) {
  let at = doc.elementFromPoint(x, y);
  while (at?.shadowRoot) {
    const inner = at.shadowRoot.elementFromPoint(x, y);
    if (inner === null || inner === at) break;
    at = inner;
  }
  const path = [];
  for (let n = at; n; n = n.parentNode ?? n.host) path.push(n);
  return path;
}

/** What the box shows for what the pointer is on: {el, text, rest}, or null. A cut text, what the
 *  element says beside its name (`data-whole`), or both; `rest` is how long the pointer rests first.
 *  `path` is what it is on (innermost first), `styleOf` the browser's `getComputedStyle`. */
export function cutOn(path, styleOf) {
  const els = path.filter((n) => n.nodeType === 1);
  const at = els.findIndex((el) => el.scrollWidth > el.clientWidth && styleOf(el).textOverflow === "ellipsis");
  const text = at < 0 ? "" : els[at].textContent.trim();
  const cut = text !== "" && !els.slice(at).some((el) => (el.title ?? "").includes(text));
  const more = els.findIndex((el) => el.dataset?.whole);
  // a mark on it with a hover text of its own is left to the browser
  const whole = more < 0 || els.slice(0, more).some((el) => el.title) ? "" : els[more].dataset.whole;
  if (whole === "") return cut ? { el: els[at], text, rest: REST_MS } : null;
  if (!cut) return { el: els[more], text: whole, rest: WHOLE_MS };
  return { el: els[at], text: whole.includes(text) ? whole : `${text}\n${whole}`, rest: REST_MS };
}

/** Where the box goes: under the text, over it when there is no room below, always inside the page. */
export function placeAt(rect, box, pane) {
  const below = rect.bottom + 4;
  const top = below + box.height <= pane.height ? below : Math.max(0, rect.top - 4 - box.height);
  return { left: Math.max(8, Math.min(rect.left, pane.width - 8 - box.width)), top };
}

/** Listens on `win`'s document and draws the one box; returns the way out. */
export function mountCutText(win) {
  const doc = win.document;
  const style = doc.createElement("style");
  style.textContent = CUT_TEXT_CSS;
  const box = doc.createElement("div");
  box.className = "cut-text";
  box.dataset["part"] = "cut-text";
  box.setAttribute("role", "tooltip");
  box.hidden = true;
  doc.head.appendChild(style);
  doc.body.appendChild(box);
  const styleOf = (el) => win.getComputedStyle(el);
  let on = null; // the innermost element the pointer is on
  let at = null; // where it is
  let shown = null; // the cut text it is on, waiting for its rest or shown
  let timer;
  const hide = () => {
    win.clearTimeout(timer);
    shown = null;
    box.hidden = true;
  };
  // READ AGAIN after the rest: a list may have drawn its rows anew under a pointer that did not move
  const show = () => {
    shown = cutOn(pathAt(doc, at.x, at.y), styleOf);
    if (shown === null) return hide();
    box.textContent = shown.text;
    box.hidden = false;
    const place = placeAt(shown.el.getBoundingClientRect(), box.getBoundingClientRect(), { width: win.innerWidth, height: win.innerHeight });
    box.style.left = `${place.left}px`;
    box.style.top = `${place.top}px`;
  };
  // MOVES, not `pointerover`: one inside a shadow root is never heard outside it
  const move = (e) => {
    if (e.pointerType === "touch" || e.buttons !== 0) return hide();
    at = { x: e.clientX, y: e.clientY };
    const path = e.composedPath();
    if (path[0] === on) return;
    on = path[0];
    const cut = cutOn(path, styleOf);
    if (cut !== null && shown !== null && (cut.el === shown.el || (!shown.el.isConnected && cut.text === shown.text))) return;
    hide();
    if (cut === null) return;
    shown = cut;
    timer = win.setTimeout(show, cut.rest);
  };
  const left = () => {
    on = null;
    hide();
  };
  const ears = [
    ["pointermove", move],
    ["pointerdown", hide],
    ["keydown", hide],
    ["wheel", left],
  ];
  for (const [ev, fn] of ears) doc.addEventListener(ev, fn, { capture: true, passive: true });
  doc.documentElement.addEventListener("pointerleave", left);
  return () => {
    hide();
    for (const [ev, fn] of ears) doc.removeEventListener(ev, fn, { capture: true });
    doc.documentElement.removeEventListener("pointerleave", left);
    box.remove();
    style.remove();
  };
}
