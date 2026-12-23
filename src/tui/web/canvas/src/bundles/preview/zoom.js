import { wheelBy } from "./preview_model.js";

// THE TOUCHPAD'S PINCH over a picture or a PDF zooms it, not the page. Chrome and Firefox send a
// pinch as `wheel` with `ctrlKey`; Safari as gesture events whose `scale` counts from the start.
// A PDF is drawn by the browser's own viewer: Chrome's and Firefox's take the pinch themselves (it
// never reaches the page), Safari's does not, and fits its pages to the box it is given.

/** Tell each step of a pinch over `el`: `zoomBy(by, e)`, `by` times what it was, `e` holds the pointer. */
export function onPinch(el, zoomBy) {
  // Safari's pinch under way: the scale it said last
  let scale = null;
  const step = (e, by) => {
    e.preventDefault();
    if (by !== 1) zoomBy(by, e);
  };
  const wheel = (e) => {
    if (e.ctrlKey) step(e, scale === null ? wheelBy(e.deltaY) : 1);
  };
  el.addEventListener("wheel", wheel, { passive: false });
  el.addEventListener("gesturestart", (e) => {
    step(e, 1);
    scale = e.scale;
  });
  el.addEventListener("gesturechange", (e) => {
    step(e, e.scale / (scale ?? 1));
    scale = e.scale;
  });
  el.addEventListener("gestureend", (e) => {
    step(e, 1);
    scale = null;
  });
}

/** Size what the scrolling `box` holds by `size(item)`: the spot of it under the pointer of `e` stays there. */
export function zoomAbout(box, e, size) {
  const item = box.firstElementChild;
  const was = item.getBoundingClientRect();
  size(item);
  const now = item.getBoundingClientRect();
  // the box scrolls in its own pixels, the canvas may draw them at another zoom
  const k = now.width / item.offsetWidth;
  box.scrollLeft += (now.left + ((e.clientX - was.left) / was.width) * now.width - e.clientX) / k;
  box.scrollTop += (now.top + ((e.clientY - was.top) / was.height) * now.height - e.clientY) / k;
}
