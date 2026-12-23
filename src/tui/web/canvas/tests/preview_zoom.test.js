import { test } from "node:test";
import assert from "node:assert/strict";
import { onPinch, zoomAbout } from "../src/bundles/preview/zoom.js";

// THE PINCH over a picture or a PDF: what each browser sends for it, and the spot under the pointer.

function pinched() {
  const el = new EventTarget();
  const steps = [];
  onPinch(el, (by, e) => steps.push([Math.round(by * 100) / 100, e.clientX]));
  /** Send one event; true when the page took it (the browser does not zoom the whole page). */
  const send = (type, props) => !el.dispatchEvent(Object.assign(new Event(type, { cancelable: true }), { clientX: 7, ...props }));
  return { steps, send };
}

test("Chrome's and Firefox's pinch, a wheel with ctrlKey, is a step each and is not the page's; a scroll is left alone", () => {
  const { steps, send } = pinched();
  assert.equal(send("wheel", { ctrlKey: true, deltaY: -10 }), true);
  assert.equal(send("wheel", { ctrlKey: true, deltaY: 10 }), true);
  assert.equal(send("wheel", { ctrlKey: false, deltaY: 10 }), false);
  assert.deepEqual(steps, [[1.11, 7], [0.9, 7]]);
});

test("Safari's pinch says its scale from the start: each step is what it grew by, the next pinch starts again", () => {
  const { steps, send } = pinched();
  const pinch = (...scales) => {
    assert.equal(send("gesturestart", { scale: 1 }), true);
    for (const scale of scales) assert.equal(send("gesturechange", { scale }), true);
    // a wheel sent beside it counts for nothing, and is not the page's either
    assert.equal(send("wheel", { ctrlKey: true, deltaY: -10 }), true);
    assert.equal(send("gestureend", { scale: scales.at(-1) }), true);
  };
  pinch(1.5, 3);
  pinch(0.5);
  assert.deepEqual(steps.map(([by]) => by), [1.5, 2, 0.5]);
});

test("the spot under the pointer stays there, in a canvas drawn at half its size too", () => {
  for (const k of [1, 0.5]) {
    // a box at 100,50 that scrolls an item 400x200 of its own pixels, the canvas drawing both `k` times
    const box = { scrollLeft: 30, scrollTop: 10 };
    const item = {
      offsetWidth: 400,
      offsetHeight: 200,
      getBoundingClientRect: () => ({ left: 100 - box.scrollLeft * k, top: 50 - box.scrollTop * k, width: item.offsetWidth * k, height: item.offsetHeight * k }),
    };
    box.firstElementChild = item;
    const e = { clientX: 160, clientY: 90 };
    const spot = () => {
      const r = item.getBoundingClientRect();
      return [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height];
    };
    const was = spot();
    zoomAbout(box, e, (it) => Object.assign(it, { offsetWidth: 1000, offsetHeight: 500 }));
    assert.deepEqual(spot().map((v) => v.toFixed(9)), was.map((v) => v.toFixed(9)));
  }
});
