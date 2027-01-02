import test from "node:test";
import assert from "node:assert/strict";
import { COLOURS, FPS, WIDEST, mountFlow, sizeOf } from "../src/bundles/backgrounds/flow.js";
import { FRAGMENT, VERTEX, fragmentOf } from "../src/bundles/backgrounds/flow_shader.js";
import { SKIN_SCHEMA } from "../src/bundles/skin/schema.js";

// a page's graphics and clock, each step taken by hand
function stage({ calm = false, chip = true, skin = "day" } = {}) {
  const was = {}, set = (k, v) => { was[k] = Object.getOwnPropertyDescriptor(globalThis, k); Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true }); };
  const s = { draws: 0, sources: [], at: [], frames: [], waits: [], heard: new Map(), put: null, lost: 0 };
  const on = (k, f) => s.heard.set(k, f);
  const gl = new Proxy({}, { get: (_, k) => (k === "drawArrays" ? () => s.draws++ : k === "uniform1f" ? (_l, v) => s.at.push(v) : k === "getExtension" ? () => ({ loseContext: () => s.lost++ }) : k === "getProgramParameter" ? () => true : k === "shaderSource" ? (_s, text) => s.sources.push(text) : () => ({})) });
  const canvas = (ctx) => ({ style: {}, setAttribute() {}, addEventListener: on, remove: () => (s.put = null), getContext: (kind) => (kind === "webgl2" ? ctx : { fillRect() {}, getImageData: () => ({ data: [1, 2, 3, 255] }) }) });
  set("document", { hidden: false, documentElement: { dataset: { skin } }, createElement: () => canvas(chip ? gl : null), addEventListener: on, removeEventListener: (k) => s.heard.delete(k) });
  set("matchMedia", () => ({ matches: calm, addEventListener() {}, removeEventListener() {} }));
  set("getComputedStyle", () => ({ getPropertyValue: () => "red" }));
  set("MutationObserver", class { constructor(f) { s.skin = f; } observe() {} disconnect() {} });
  set("requestAnimationFrame", (f) => s.frames.push(f));
  set("cancelAnimationFrame", () => (s.frames = []));
  set("setTimeout", (f) => s.waits.push(f));
  set("clearTimeout", () => (s.waits = []));
  set("addEventListener", on);
  set("removeEventListener", (k) => s.heard.delete(k));
  set("innerWidth", 1600);
  set("innerHeight", 900);
  s.el = { before: (n) => (s.put = n) };
  s.step = (ms) => { s.waits.splice(0).forEach((f) => f()); s.frames.splice(0).forEach((f) => f(ms)); };
  s.end = () => Object.entries(was).forEach(([k, d]) => (d ? Object.defineProperty(globalThis, k, d) : delete globalThis[k]));
  return s;
}

test("the moving light is a small drawing, a few times a second, in colours the skins have", () => {
  assert.deepEqual(sizeOf(1000, 600), [500, 300]);
  assert.deepEqual(sizeOf(3840, 2160), [960, 540]);
  assert.ok(Math.max(...sizeOf(900, 9000)) <= WIDEST && FPS <= 30);
  const has = new Set(SKIN_SCHEMA.map((t) => t.path));
  assert.deepEqual(COLOURS.filter((c) => !has.has(c)), []);
  for (const name of ["day", "night"]) assert.ok(fragmentOf(name).includes(`uniform vec3 C[${COLOURS.length}]`), name);
});

test("it moves with the clock, rests while the page is not seen, takes a new skin, and goes with its graphics", () => {
  const s = stage();
  let gone = 0;
  try {
    const off = mountFlow(s.el, () => gone++);
    s.step(1000);
    s.step(2000);
    assert.equal(s.draws, 2);
    assert.ok(Math.abs(s.at[1] - s.at[0] - 1) < 1e-6, "one second of the page is one second of the light");
    document.hidden = true;
    s.heard.get("visibilitychange")();
    s.step(3000);
    assert.equal(s.draws, 2, "unseen: nothing is drawn");
    document.hidden = false;
    s.heard.get("visibilitychange")();
    s.step(4000);
    assert.equal(s.draws, 3);
    s.skin();
    s.step(5000);
    assert.equal(s.draws, 4);
    off();
    s.step(6000);
    assert.deepEqual([s.draws, s.put, s.lost], [4, null, 1]);
    // giving its graphics back is told as a loss: the page has another background by now
    s.heard.get("webglcontextlost")();
    assert.equal(gone, 0);
  } finally {
    s.end();
  }
});

test("less motion asked for: one still picture; no graphics chip: none, and the css light stays", () => {
  const s = stage({ calm: true });
  try {
    mountFlow(s.el, () => {});
    s.step(1000);
    s.step(2000);
    assert.equal(s.draws, 1);
  } finally {
    s.end();
  }
  const none = stage({ chip: false });
  try {
    assert.equal(mountFlow(none.el, () => {}), null);
    assert.equal(none.put, null);
  } finally {
    none.end();
  }
});

test("the night skin has a drawing of its own: turning the page changes it, a skin that shares one does not", () => {
  const s = stage();
  const fragments = () => s.sources.filter((t) => t !== VERTEX);
  const wear = (name) => {
    document.documentElement.dataset.skin = name;
    s.skin();
    s.step(1000);
  };
  try {
    mountFlow(s.el, () => {});
    wear("ember");
    assert.deepEqual(fragments(), [FRAGMENT]);
    wear("night");
    wear("day");
    assert.deepEqual(fragments(), [FRAGMENT, fragmentOf("night"), FRAGMENT]);
    assert.notEqual(fragmentOf("night"), FRAGMENT);
    assert.equal(s.draws, 3);
  } finally {
    s.end();
  }
});
