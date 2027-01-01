import test from "node:test";
import assert from "node:assert/strict";
import { mountRobot } from "../src/bundles/robot/robot.js";
import { JOINTS } from "../src/bundles/robot/shader.js";

// A CHAT HAS ONE ROBOT, however many pictures of it a page shows: the agents list's leads, the chat's own follows.

const s = { now: 0, frames: [], waits: new Map(), pose: null, sizes: null, eyes: null };
const put = (k, v) => Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true });
const gl = new Proxy({}, { get: (_, k) => (k === "uniform1fv" ? (_l, v) => (s.pose = v) : k === "getUniformLocation" ? () => ({}) : k === "isContextLost" ? () => false : k === "getExtension" ? () => null : () => true) });
/** A canvas; `drew`: the poses it was given, one a drawing. */
function canvas() {
  const c = { width: 1, height: 1, drew: [], isConnected: true, dataset: {}, classList: { toggle() {} } };
  c.getContext = (kind) => (kind === "webgl2" ? gl : { fillRect() {}, getImageData: () => ({ data: [9, 9, 9, 255] }), drawImage: () => c.drew.push(s.pose) });
  return c;
}
put("document", { hidden: false, documentElement: {}, createElement: canvas, addEventListener() {} });
put("matchMedia", () => ({ matches: false, addEventListener() {} }));
put("getComputedStyle", () => ({ getPropertyValue: () => "red" }));
put("MutationObserver", class { observe() {} });
put("IntersectionObserver", class { constructor(f) { s.eyes = f; } observe() {} unobserve() {} });
put("ResizeObserver", class { constructor(f) { s.sizes = f; } observe() {} unobserve() {} });
put("requestAnimationFrame", (f) => s.frames.push(f));
put("cancelAnimationFrame", () => (s.frames = []));
put("setTimeout", (f, ms) => (s.waits.set(f, s.now + ms), f));
put("clearTimeout", (f) => s.waits.delete(f));
put("performance", { now: () => s.now });
/** `ms` of the page go by, a frame each 40. */
function pass(ms) {
  for (const end = s.now + ms; s.now < end; ) {
    s.now += 40;
    for (const [f, at] of [...s.waits]) if (at <= s.now) (s.waits.delete(f), f());
    s.frames.splice(0).forEach((f) => f(s.now));
  }
}
/** A picture of chat `of`, on the screen. */
function shown(of, o) {
  const c = canvas();
  const r = mountRobot(c, { of, told: (m) => (c.mood = m), ...o });
  s.sizes([{ target: c, contentRect: { width: o.list ? 20 : 40 } }]);
  c.first = c.drew.length;
  s.eyes([{ target: c, isIntersecting: true }]);
  return { c, ...r };
}

test("switched to, a chat's robot is in the middle of what the list's does, and the two move as one", () => {
  const a = shown("a", { list: true, mood: "thinking" }), b = shown("b", { list: true, mood: "writing" });
  pass(2000);
  for (const [of, row] of [["a", a], ["b", b], ["a", a]]) {
    // the chat's own view opens and has not read how the chat does
    const head = shown(of, { mood: "idle" });
    assert.equal(head.c.first, 1, "there before the page is drawn");
    assert.deepEqual(head.c.drew[0], row.c.drew.at(-1), "as the list's stands now");
    assert.equal(head.c.mood, row.c.mood);
    const n = row.c.drew.length;
    pass(1500);
    assert.ok(row.c.drew.length > n + 20, "it moves");
    assert.deepEqual(head.c.drew.slice(1), row.c.drew.slice(n), "every frame of the one is the other's");
    assert.notDeepEqual(head.c.drew[1], head.c.drew.at(-1));
    head.off();
    const m = row.c.drew.length;
    pass(400);
    assert.ok(row.c.drew.length > m, "the list's goes on");
  }
  assert.equal(a.c.drew[0].length, JOINTS.length);
  a.off();
  b.off();
});

test("the list says how the chat does, the chat's view only says it finer; alone it speaks for itself", () => {
  const row = shown("c", { list: true, mood: "idle" }), head = shown("c", { mood: "idle" });
  const both = () => (pass(800), assert.equal(head.c.mood, row.c.mood), row.c.mood);
  head.feel("listening");
  assert.equal(both(), "listening", "the person writes");
  row.feel("thinking");
  head.feel("tools");
  assert.equal(both(), "tools");
  head.feel("done");
  assert.equal(both(), "thinking", "the list's word");
  row.feel("waiting");
  assert.equal(both(), "waiting", "a reply is out");
  head.feel("tools");
  assert.equal(both(), "tools", "the chat knows which call");
  row.feel("asks");
  head.feel("tools");
  assert.equal(both(), "asks");
  row.off();
  pass(800);
  assert.equal(head.c.mood, "tools");
  head.off();
});

test("a still picture and another chat's robot are their own", () => {
  const row = shown("d", { list: true, mood: "writing" }), still = shown("d", { still: true }), other = shown("e", { mood: "writing" });
  pass(1000);
  other.feel("failed");
  pass(200);
  assert.deepEqual([row.c.mood, other.c.mood], ["writing", "failed"]);
  assert.deepEqual([still.c.mood, still.c.drew.length], ["idle", 1]);
  assert.notDeepEqual(other.c.drew.at(-1), row.c.drew.at(-1));
  [row, still, other].forEach((r) => r.off());
});
