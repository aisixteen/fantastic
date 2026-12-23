import { wheelBy } from "./preview_model.js";

// THE TOUCHPAD'S PINCH over a picture or a PDF zooms it, not the page. Chrome and Firefox send a
// pinch as `wheel` with `ctrlKey`; Safari as gesture events whose `scale` counts from the start.
// A PDF is drawn by the browser's own viewer: Chrome's and Firefox's take the pinch themselves (it
// never reaches the page), Safari's does not, and draws a page at a size of its own, whatever room
// it has: there the whole viewer is drawn larger or smaller.

/** Tell each step of a pinch over `el`: `zoomBy(by, e)`, `by` times what it was, `e` holds the pointer. */
export function onPinch(el, zoomBy) {
  const step = (e, by) => {
    e.preventDefault();
    if (by !== 1) zoomBy(by, e);
  };
  const wheel = (e) => {
    if (e.ctrlKey) step(e, wheelBy(e.deltaY));
  };
  el.addEventListener("wheel", wheel, { passive: false });
  // the scale Safari said last
  let scale = 1;
  el.addEventListener("gesturestart", (e) => {
    step(e, 1);
    scale = e.scale;
  });
  el.addEventListener("gesturechange", (e) => {
    step(e, e.scale / scale);
    scale = e.scale;
  });
  el.addEventListener("gestureend", (e) => step(e, 1));
}

/** Size what the scrolling `box` holds by `size(item)`: the spot of it under the pointer of `e` stays there. */
export function zoomAbout(box, e, size) {
  const item = box.firstElementChild;
  const was = item.getBoundingClientRect();
  size(item);
  const now = item.getBoundingClientRect();
  // the box scrolls in its own pixels, the canvas may draw them at another zoom
  const k = now.width / item.offsetWidth;
  const left = box.scrollLeft + (now.left + ((e.clientX - was.left) / was.width) * now.width - e.clientX) / k;
  const top = box.scrollTop + (now.top + ((e.clientY - was.top) / was.height) * now.height - e.clientY) / k;
  // to the nearest pixel: Safari cuts the rest off, which adds up over a pinch
  box.scrollTo(Math.round(left), Math.round(top));
}
