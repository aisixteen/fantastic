// WHERE EACH SCROLLER STANDS (#1470): an element the page moves to another box loses its scroll place, and so
// does every scroller inside it (a chat's messages, a file, a list, in the shadow roots of the views too).
// Whoever moves elements does it in [`inPlace`]: the places are read before and put back after, in the same step, so
// no view sees itself at its top.

/** Do `move`, which takes `els` out of the page and in again, and leave every scroller in them where it stood.
 *  @param {any[]} els
 *  @param {() => void} move */
export function inPlace(els, move) {
  const places = els.flatMap(placesOf);
  move();
  for (const [e, top, left] of places) {
    e.scrollTop = top;
    e.scrollLeft = left;
  }
}

/** The scrolled elements in `el` and in the shadow roots under it: `[element, top, left]` each.
 *  @param {any} el */
function placesOf(el) {
  const out = /** @type {[any, number, number][]} */ ([]);
  const walk = (/** @type {any} */ e) => {
    if (e.scrollTop || e.scrollLeft) out.push([e, e.scrollTop, e.scrollLeft]);
    for (const c of e.children) walk(c);
    for (const c of e.shadowRoot?.children ?? []) walk(c);
  };
  walk(el);
  return out;
}
