import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { REST_MS, WHOLE_MS, cutOn, mountCutText, pathAt, placeAt } from "../src/bundles/canvas/cut_text.js";
import { fakeClock } from "./testkit.js";

// A CUT TEXT READ WHOLE (#1364): the pointer resting on a text that ends in "…" shows all of it;
// a text that fits shows nothing.

const text = (o) => ({ nodeType: 1, textContent: "a", clientWidth: 100, scrollWidth: 100, isConnected: true, css: { textOverflow: "clip" }, getBoundingClientRect: () => ({ left: 40, top: 50, bottom: 66 }), ...o });
const cut = (o) => text({ textContent: "a_very_long_file_name.md", scrollWidth: 240, css: { textOverflow: "ellipsis" }, ...o });
const styleOf = (el) => el.css;

test("the text the pointer is on is cut when it is wider than its place", () => {
  const name = cut();
  assert.deepEqual(cutOn([name, text(), { nodeType: 11 }, text()], styleOf), { el: name, text: "a_very_long_file_name.md", rest: REST_MS });
  assert.deepEqual(cutOn([text(), name], styleOf)?.el, name, "a piece of it (a crumb) is on it too");
  assert.equal(cutOn([cut({ scrollWidth: 100 }), text()], styleOf), null, "it fits");
  assert.equal(cutOn([cut({ css: { textOverflow: "clip" } })], styleOf), null, "a box that scrolls is no cut text");
  assert.equal(cutOn([cut({ textContent: "  " })], styleOf), null);
  assert.equal(cutOn([], styleOf), null);
});

test("a text whose own hover text says it whole is left to the browser; one that says something else is not", () => {
  assert.equal(cutOn([cut(), text({ title: "Open a_very_long_file_name.md" })], styleOf), null);
  assert.notEqual(cutOn([cut(), text({ title: "Hide agents" })], styleOf), null);
});

test("an element that says more than its name shows that: with the cut name at once, else when the pointer rests longer", () => {
  const row = (whole) => text({ dataset: { whole } });
  const file = row("docs/a_very_long_file_name.md");
  const agent = row("worker_a1b2c3");
  assert.deepEqual(cutOn([text(), file], styleOf), { el: file, text: "docs/a_very_long_file_name.md", rest: WHOLE_MS }, "a name that fits");
  const name = cut();
  assert.deepEqual(cutOn([name, file], styleOf), { el: name, text: "docs/a_very_long_file_name.md", rest: REST_MS }, "the path holds the name");
  assert.equal(cutOn([name, agent], styleOf).text, "a_very_long_file_name.md\nworker_a1b2c3");
  assert.equal(cutOn([text({ title: "shown in a group" }), agent], styleOf), null, "a mark with a hover text of its own");
  assert.equal(cutOn([text(), row("")], styleOf), null, "nothing more to say");
});

test("what stands at a point is read through the shadow roots, innermost first", () => {
  const doc = { nodeType: 9 };
  const host = { nodeType: 1, parentNode: doc };
  const name = { nodeType: 1 };
  const root = { nodeType: 11, host, elementFromPoint: () => name };
  name.parentNode = root;
  host.shadowRoot = root;
  doc.elementFromPoint = () => host;
  assert.deepEqual(pathAt(doc, 5, 5), [name, root, host, doc]);
  root.elementFromPoint = () => null;
  assert.deepEqual(pathAt(doc, 5, 5), [host, doc], "nothing in it there: the host");
  doc.elementFromPoint = () => null;
  assert.deepEqual(pathAt(doc, 5, 5), [], "out of the page");
});

test("the box stands under the text, over it at the page's foot, and never out of the page", () => {
  const pane = { width: 800, height: 600 };
  const box = { width: 300, height: 40 };
  assert.deepEqual(placeAt({ left: 40, top: 50, bottom: 66 }, box, pane), { left: 40, top: 70 });
  assert.deepEqual(placeAt({ left: 40, top: 570, bottom: 586 }, box, pane), { left: 40, top: 526 });
  assert.deepEqual(placeAt({ left: 700, top: 50, bottom: 66 }, box, pane), { left: 492, top: 70 });
  assert.equal(placeAt({ left: -20, top: 50, bottom: 66 }, box, pane).left, 8);
});

/** A window with a document that takes listeners and keeps what is appended to it. */
function fakeWindow() {
  const clock = fakeClock(0);
  const ears = {};
  const made = [];
  const holder = () => ({ children: [], appendChild(c) { this.children.push(c); c.gone = false; } });
  const listens = { addEventListener: (ev, fn) => (ears[ev] = fn), removeEventListener: (ev) => delete ears[ev] };
  const at = { el: null };
  const document = {
    ...listens,
    elementFromPoint: () => at.el,
    documentElement: listens,
    head: holder(),
    body: holder(),
    createElement: () => {
      const el = { dataset: {}, style: {}, setAttribute() {}, getBoundingClientRect: () => ({ width: 200, height: 26 }), remove() { this.gone = true; } };
      made.push(el);
      return el;
    },
  };
  const win = { document, innerWidth: 800, innerHeight: 600, getComputedStyle: styleOf, setTimeout: clock.setTimeout.bind(clock), clearTimeout: clock.clearTimeout.bind(clock) };
  const on = (path, o = {}) => {
    at.el = path[0];
    ears.pointermove({ pointerType: "mouse", buttons: 0, clientX: 45, clientY: 58, composedPath: () => path, ...o });
  };
  return { win, clock, ears, on, at, box: () => made[1], made };
}

test("the pointer resting on a cut text shows it whole; off it, a press or a key takes it away", () => {
  const w = fakeWindow();
  const off = mountCutText(w.win);
  const name = cut();
  w.on([name]);
  assert.equal(w.box().hidden, true, "not before it rests");
  w.clock.tick(REST_MS);
  assert.deepEqual([w.box().hidden, w.box().textContent, w.box().style.left, w.box().style.top], [false, "a_very_long_file_name.md", "40px", "70px"]);
  w.on([name]);
  assert.equal(w.box().hidden, false, "moving on it leaves it");
  w.on([text()]);
  assert.equal(w.box().hidden, true, "a text that fits shows nothing");
  for (const ev of ["pointerdown", "keydown", "wheel", "pointerleave"]) {
    w.on([name]);
    w.clock.tick(REST_MS);
    assert.equal(w.box().hidden, false);
    w.ears[ev]({});
    assert.equal(w.box().hidden, true, ev);
    w.on([text()]);
  }
  off();
  assert.deepEqual(w.ears, {});
  assert.ok(w.made.every((el) => el.gone));
});

test("a list that draws its rows anew under a pointer at rest: the new row's name shows, and stays", () => {
  const w = fakeWindow();
  mountCutText(w.win);
  const row = cut();
  w.on([row]);
  row.isConnected = false;
  w.at.el = cut();
  w.clock.tick(REST_MS);
  assert.equal(w.box().hidden, false);
  w.at.el.isConnected = false;
  w.on([cut()]);
  assert.equal(w.box().hidden, false, "the same name again: it does not blink");
});

test("a pointer that passes, a touch, a drag and a row that is gone show nothing", () => {
  const w = fakeWindow();
  mountCutText(w.win);
  w.on([cut()]);
  w.on([text()]);
  w.clock.tick(REST_MS);
  assert.equal(w.box().hidden, true, "it passed");
  w.on([cut()], { pointerType: "touch" });
  w.on([cut()], { buttons: 1 });
  w.clock.tick(REST_MS);
  assert.equal(w.box().hidden, true);
  w.on([cut()]);
  w.at.el = text();
  w.clock.tick(REST_MS);
  assert.equal(w.box().hidden, true, "its row is gone");
});

// A row's hover text that only says its name, id or path again would show beside the box, and on a name that fits.
test("the agents list's rows have no hover text of their own that says the name, the line or the path again", () => {
  const src = readFileSync(fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url)), "utf8");
  assert.doesNotMatch(src, /\.title = (row|vm)\./);
});

// the path's box let a white picture under it through (#1510)
test("the box covers what is under it: its ground is one the stock skins draw solid", async () => {
  const { CUT_TEXT_CSS } = await import("../src/bundles/canvas/cut_text.js");
  const { tok } = await import("../src/bundles/skin/css.js");
  assert.ok(CUT_TEXT_CSS.includes(`background: ${tok("color.surface.popup")}`));
  for (const name of ["dark", "day"]) {
    const skin = Object.values(await import(`../src/bundles/skin/stock/${name}.js`))[0];
    assert.equal(skin.color.surface.popup.$value.alpha ?? 1, 1, name);
  }
});
