import { test } from "node:test";
import assert from "node:assert/strict";
import * as chatState from "../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_state.js";
import { ChatVM } from "../../../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_renderer.js";
import { ACTS, MOODS, REST, moodOf } from "../src/bundles/robot/moods.js";
import { Rig } from "../src/bundles/robot/rig.js";
import { COLOURS, FRAGMENT, JOINTS } from "../src/bundles/robot/shader.js";
import { LIGHTS, PAINTS, SKINS, lit, mixed, paintOf } from "../src/bundles/robot/skins.js";
import { SCHEMA_BY_PATH } from "../src/bundles/skin/schema.js";
import { fakeAgent, fakeClock, fakeKernel, flush } from "./testkit.js";

// THE LIVING ROBOT OF A CHAT (#1481): which mood a chat's state is, how the robot goes from one to the next, what its
// skins may hold, and how little a page with robots on it draws.

const FRAME = 1 / 60;
/** Dice that fall the same way each run. */
const dice = (seed) => () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const moods = Object.keys(MOODS);

test("each mood has its signal in the chat's state, the most pressing first", () => {
  const of = (o) => moodOf({ state: "idle", phase: "idle", ...o });
  assert.equal(of({}), "idle");
  assert.equal(of({ state: "done" }), "done");
  assert.equal(of({ state: "failed" }), "failed");
  assert.equal(of({ state: "asks", phase: "streaming" }), "asks", "a question goes before the writing");
  assert.equal(of({ state: "working", phase: "thinking" }), "reading", "nothing came yet");
  assert.equal(of({ state: "working", phase: "thinking", part: "thinking" }), "thinking");
  assert.equal(of({ state: "working", phase: "streaming", part: "thinking" }), "thinking", "a thought streams as well");
  assert.equal(of({ state: "working", phase: "streaming", part: "text" }), "writing");
  assert.equal(of({ state: "working", phase: "retrying" }), "retrying");
  assert.equal(of({ queued: 1 }), "reading", "a message on its way to it");
  assert.equal(of({ state: "working", calls: [{ target: "files", verb: "read" }] }), "tools");
  assert.equal(of({ state: "working", calls: [{ target: "bob", verb: "send" }] }), "waiting", "a message to another agent is out");
  assert.equal(of({ state: "working", calls: [{ target: "bob", verb: "send" }, { target: "files", verb: "read" }] }), "tools");
  assert.equal(of({ jobs: 1 }), "waiting", "a job of its own runs");
  assert.equal(of({ draft: "hel" }), "listening");
  assert.equal(of({ draft: "  " }), "idle");
  assert.equal(of({ state: "failed", draft: "hel" }), "failed");
});

test("the chat's own events lead its mood: it reads, thinks, writes, fails; a tool, another agent, done", async () => {
  const rows = [];
  const kernel = fakeKernel({ replies: { reflect: { id: "lead", display_name: "Lead", provider_id: "p" }, status: { current: null }, inquiries: { inquiries: [] }, rows: { rows: [], next: null }, history: () => ({ rows: rows.slice() }), send: { accepted: true, re: 1 } } });
  let kept;
  const page = { keep: (make) => (kept ??= make()), mount: () => () => {}, onReconnect: () => () => {} };
  const clock = fakeClock(1_000_000);
  const vm = new ChatVM({ agent: fakeAgent(kernel, "lead"), id: "lead", page, state: chatState, clock });
  const settle = async () => { for (let i = 0; i < 6; i++) { clock.tick(300); await flush(); } };
  await settle();
  const seen = [];
  const off = vm.effect(() => { if (seen.at(-1) !== vm.mood.value) seen.push(vm.mood.value); });
  const ev = (p) => kernel.emit("lead", { source: "lead", client_id: kept.me, ...p });
  const status = (phase, detail = {}) => ev({ type: "status", phase, detail: { send_id: "a", ...detail } });
  vm.typed("plan");
  status("thinking");
  ev({ type: "part_start", kind: "thinking", stream_id: "t" });
  ev({ type: "part_delta", stream_id: "t", text: "who first" });
  status("streaming");
  assert.equal(seen.at(-1), "thinking", "while the thought streams");
  ev({ type: "part_end", stream_id: "t" });
  status("retrying", { kind: "call", attempt: 1, of: 2 });
  status("done", { reason: "error: no answer" });
  assert.deepEqual(seen, ["idle", "listening", "reading", "thinking", "writing", "retrying", "failed"]);
  // an answer that is a call: what is out says whether it works or waits
  const call = (target, type) => JSON.stringify({ name: "send", arguments: { routing: { target_id: target }, type } });
  const answers = async (text) => {
    status("thinking");
    rows.push({ id: rows.length + 1, role: "assistant", head: text, kind: "msg" });
    status("done", { reason: "ok" });
    await settle();
  };
  vm.typed("");
  await answers(call("files", "read"));
  assert.equal(vm.mood.value, "tools");
  rows.length = 0;
  await answers(call("bob", "send"));
  assert.equal(vm.mood.value, "waiting");
  rows.length = 0;
  await answers("all is well");
  assert.equal(vm.mood.value, "done");
  off();
  vm.dispose();
});

/** The tokens a paint is made of; it is made of nothing else. */
function tokensOf(paint) {
  if (paint.hue === undefined) return paint.slice(0, 2);
  assert.deepEqual(Object.keys(paint).sort(), ["full", "hue", "light"]);
  return [paint.hue];
}

test("every mood, act and skin is whole: its joints, acts, lights and theme colours are there", () => {
  for (const [name, m] of Object.entries(MOODS)) {
    for (const k of Object.keys(m.pose)) assert.ok(k in REST, `${name}: joint ${k}`);
    for (const a of [...(m.acts ?? []).map((x) => x[0]), ...(m.enter ? [m.enter] : [])]) assert.ok(a in ACTS, `${name}: act ${a}`);
    assert.ok(m.glow in LIGHTS, `${name}: light ${m.glow}`);
    assert.ok(m.label !== "", name);
    assert.ok(m.then === undefined || m.then[0] in MOODS, name);
  }
  for (const [name, steps] of Object.entries(ACTS)) {
    assert.equal(steps[0][0], 0, `${name} begins at once`);
    assert.deepEqual(steps.at(-1)[1], {}, `${name} ends where the mood is`);
    for (const [, add] of steps) for (const k of Object.keys(add)) assert.ok(k in REST, `${name}: joint ${k}`);
  }
  for (const name of Object.keys(SKINS)) {
    for (const p of PAINTS) for (const c of tokensOf(paintOf(name)[p])) assert.ok(SCHEMA_BY_PATH.has(c), `${name}: ${c}`);
  }
  for (const l of Object.values(LIGHTS)) for (const c of l.filter((x) => typeof x === "string")) assert.ok(SCHEMA_BY_PATH.has(c), c);
  for (const nobody of ["nobody", "constructor"]) assert.deepEqual(paintOf(nobody), SKINS.generic, "a skin nobody made is the generic one");
});

test("the drawing takes what the rig gives: each joint and colour it reads", () => {
  const rig = new Rig(dice(1));
  rig.wear(Array.from({ length: COLOURS }, () => [0, 0, 0]));
  const p = rig.pose();
  for (const k of JOINTS) assert.equal(typeof p[k], "number", k);
  assert.equal(PAINTS.length + 1, COLOURS, "the paints and the light");
  assert.equal(p.paints.length, COLOURS * 3);
  for (const m of FRAGMENT.matchAll(/\bj_(\w+)/g)) assert.ok(JOINTS.includes(m[1]), `the shader reads ${m[0]}`);
});

test("a light shines on dark glass in every theme: a dark ink is lifted, a bright one stays", () => {
  assert.deepEqual(lit([1, 0.5, 0]), [1, 0.5, 0]);
  const c = lit([0.1, 0.4, 0.2]);
  assert.equal(c[1], 1);
  assert.ok(c[0] < c[2] && c[2] < c[1], "its hue is kept");
  assert.deepEqual(mixed(["a", "b", 0.5], (t) => (t === "a" ? [0, 0, 0] : [1, 1, 1])), [0.5, 0.5, 0.5]);
  const blue = mixed({ hue: "a", full: 0.5, light: 0.4 }, () => [0.7, 0.8, 1]).map((v) => Math.round(v * 1000) / 1000);
  assert.deepEqual(blue, [0.2, 0.333, 0.6], "the hue of the theme's, at a depth of its own");
  assert.deepEqual(mixed({ hue: "a", full: 0.5, light: 0.4 }, () => [0.3, 0.3, 0.3]), [0.4, 0.4, 0.4], "a grey has no hue");
});

/** The joints that are places of the whole head: a jump in one is a jump on the screen. */
const PLACES = ["yaw", "pitch", "roll", "x", "y", "lean", "open", "big", "joy", "cross", "shield", "horns", "splay", "jaw", "pads", "lid", "low", "eyes", "visor", "tips", "halo"];

test("whatever comes, and in the middle of whatever, the robot goes on from where it is", () => {
  const rig = new Rig(dice(7)), throwOf = dice(11);
  rig.wear([[0.5, 0.5, 0.5]]);
  const places = () => PLACES.map((k) => rig.joints[k].at);
  const speeds = () => PLACES.map((k) => rig.joints[k].v);
  for (let n = 0; n < 600; n++) {
    // a new mood, sometimes a new skin, after a few frames or many
    const was = places(), fast = speeds();
    rig.feel(moods[Math.floor(throwOf() * moods.length)]);
    if (n % 5 === 0) rig.wear([[throwOf(), throwOf(), throwOf()]]);
    assert.deepEqual([places(), speeds()], [was, fast], "a change moves nothing by itself");
    for (let i = Math.ceil(throwOf() * 40); i > 0; i--) {
      const at = places();
      rig.step(FRAME);
      places().forEach((v, j) => assert.ok(Math.abs(v - at[j]) < 0.62, `${PLACES[j]} jumped from ${at[j]} to ${v} going to ${rig.mood}`));
      for (const s of Object.values(rig.joints)) assert.ok(Number.isFinite(s.at) && Math.abs(s.at) < 4, "no spring runs away");
    }
  }
});

test("from any mood it comes to any other and looks as if it had always been there", () => {
  for (const from of moods) {
    for (const to of moods) {
      const rig = new Rig(dice(3), from);
      rig.calm = true;
      rig.feel(to, true);
      for (let i = 0; i < 2.5 / FRAME; i++) rig.step(FRAME);
      const there = new Rig(dice(3), rig.mood);
      for (const k of PLACES) assert.ok(Math.abs(rig.joints[k].at - there.joints[k].at) < 0.02, `${from} to ${to}: ${k}`);
    }
  }
});

test("left alone it blinks and looks about, then sleeps, and asleep nothing of it moves", () => {
  const rig = new Rig(dice(5));
  let frames = 0, t = 0;
  while (t < 90) {
    frames += rig.step(FRAME) ? 1 : 0;
    t += FRAME;
  }
  assert.ok(frames * FRAME > 5 && frames * FRAME < 45, `it moved ${(frames * FRAME).toFixed(0)} s of 90`);
  for (let i = 0; i < 180; i++) rig.step(FRAME);
  assert.equal(rig.mood, "asleep");
  assert.equal(rig.moving(), false);
  assert.equal(rig.rest(), Infinity, "and nothing will come by itself");
});

test("a mood that may last for hours ends its acts; it does not sleep", () => {
  for (const mood of ["asks", "waiting", "failed", "listening"]) {
    const rig = new Rig(dice(9), mood);
    for (let i = 0; i < 700 * 60; i++) rig.step(FRAME);
    assert.deepEqual([rig.mood, rig.moving(), rig.rest()], [mood, false, Infinity]);
  }
});

// ── the stage: a page with robots on it, its clock, frames and WebGL counted ──────────────────────

/** A page's globals for the stage: `run(seconds)` lets time pass at 60 frames a second. */
async function page({ calm = false, webgl = true } = {}) {
  let now = 0, ids = 0;
  const frames = new Map(), timers = new Map(), count = { contexts: 0, draws: 0, frames: 0, copies: 0, freed: 0, asked: 0 };
  const heard = {}, watched = new Set();
  const gl = () => new Proxy({ isContextLost: () => false, getProgramParameter: () => true, getExtension: () => ({ loseContext: () => count.freed++ }), drawArrays: () => count.draws++ }, { get: (o, k) => o[k] ?? (/^[A-Z_]+$/.test(String(k)) ? 1 : () => ({})) });
  const pen = () => ({ fillRect() {}, getImageData: () => ({ data: [120, 90, 200, 255] }), drawImage: () => count.copies++ });
  const canvas = () => ({
    width: 1, height: 1, isConnected: true, dataset: {}, classList: { on: new Set(), toggle(c, on) { on ? this.on.add(c) : this.on.delete(c); } },
    getContext(kind) {
      if (kind !== "webgl2") return pen();
      count.contexts++;
      return webgl ? gl() : null;
    },
  });
  const told = new Set();
  Object.assign(globalThis, {
    document: { hidden: false, documentElement: {}, createElement: canvas, addEventListener: (k, fn) => (heard[k] = fn) },
    getComputedStyle: () => (count.asked++, { getPropertyValue: () => "" }),
    matchMedia: () => ({ matches: calm, addEventListener() {} }),
    MutationObserver: class { observe() {} },
    IntersectionObserver: class {
      constructor(fn) { this.fn = fn; told.add(this); }
      observe(el) { watched.add(el); this.fn([{ target: el, isIntersecting: true }]); }
      unobserve(el) { watched.delete(el); }
    },
    ResizeObserver: class {
      constructor(fn) { this.fn = fn; }
      observe(el) { this.fn([{ target: el, contentRect: { width: 72 } }]); }
      unobserve() {}
    },
    requestAnimationFrame: (fn) => (frames.set(++ids, fn), ids),
    cancelAnimationFrame: (id) => frames.delete(id),
  });
  const real = [globalThis.setTimeout, globalThis.clearTimeout];
  const nowWas = performance.now;
  performance.now = () => now;
  globalThis.setTimeout = (fn, ms) => (timers.set(++ids, { fn, at: now + ms }), ids);
  globalThis.clearTimeout = (id) => timers.delete(id);
  const { mountRobot } = await import(`../src/bundles/robot/robot.js?page=${Math.random()}`);
  return {
    count, canvas, mountRobot,
    see(el, on) { for (const o of told) o.fn([{ target: el, isIntersecting: on }]); },
    hide(on) { document.hidden = on; heard.visibilitychange(); },
    run(secs) {
      for (const end = now + secs * 1000; now < end; ) {
        now += 1000 / 60;
        for (const [id, t] of [...timers]) if (t.at <= now && timers.delete(id)) t.fn();
        if (document.hidden) continue;
        const due = [...frames.values()];
        frames.clear();
        due.forEach((fn) => { count.frames++; fn(now); });
      }
    },
    off() {
      [globalThis.setTimeout, globalThis.clearTimeout] = real;
      performance.now = nowWas;
      for (const k of ["document", "getComputedStyle", "matchMedia", "MutationObserver", "IntersectionObserver", "ResizeObserver", "requestAnimationFrame", "cancelAnimationFrame"]) delete globalThis[k];
    },
  };
}
/** What `do_` drew: {draws, frames}. */
const during = (p, do_) => {
  const was = { ...p.count };
  do_();
  return { draws: p.count.draws - was.draws, frames: p.count.frames - was.frames };
};

test("a change of the chat asks the browser nothing: the colours are read in the robot's own frame, once", async () => {
  const p = await page();
  try {
    const r = p.mountRobot(p.canvas());
    r.feel("asks");
    r.wear("lead");
    assert.equal(p.count.asked, 0, "a question in the middle of a change would lay the page out");
    p.run(1);
    r.feel("failed");
    p.run(1);
    assert.equal(p.count.asked, 1);
    r.off();
  } finally {
    p.off();
  }
});

test("twenty chats have one WebGL context between them, given back with the last one", async () => {
  const p = await page();
  try {
    const all = Array.from({ length: 20 }, () => p.mountRobot(p.canvas()));
    p.run(5);
    assert.equal(p.count.contexts, 1);
    assert.ok(p.count.copies >= 20, "each has its picture");
    all.forEach((r) => r.off());
    assert.equal(p.count.freed, 1);
    assert.deepEqual(during(p, () => p.run(60)), { draws: 0, frames: 0 }, "nothing goes on after them");
  } finally {
    p.off();
  }
});

test("a robot at rest draws in short bursts and then nothing; at work at most 30 a second", async () => {
  const p = await page();
  try {
    const el = p.canvas(), said = [], r = p.mountRobot(el, { told: (m) => said.push(m) });
    const idle = during(p, () => p.run(60));
    assert.ok(idle.draws > 30 && idle.draws < 900, `${idle.draws} drawings in an idle minute`);
    assert.ok(idle.frames < 1900, `${idle.frames} frames asked for in an idle minute`);
    p.run(40);
    assert.equal(said.at(-1), "asleep");
    assert.deepEqual(during(p, () => p.run(3600)), { draws: 0, frames: 0 }, "an hour asleep");
    r.wake();
    p.run(1);
    assert.equal(said.at(-1), "idle", "a person came near");
    r.feel("writing");
    p.run(1);
    const busy = during(p, () => p.run(60));
    assert.ok(busy.draws > 1500 && busy.draws <= 1801, `${busy.draws} drawings in a busy minute`);
    r.off();
  } finally {
    p.off();
  }
});

test("what another robot does does not keep a resting one awake", async () => {
  const p = await page();
  try {
    const said = [], a = p.mountRobot(p.canvas(), { told: (m) => said.push(m) }), b = p.mountRobot(p.canvas());
    for (let i = 0; i < 50; i++) {
      b.feel(i % 2 === 0 ? "listening" : "failed");
      p.run(1.9);
    }
    assert.deepEqual(said, ["idle", "asleep"]);
    a.off();
    b.off();
  } finally {
    p.off();
  }
});

test("a resting one is drawn for its own acts only, not for each frame of one at work", async () => {
  const p = await page();
  try {
    const working = p.mountRobot(p.canvas(), { mood: "writing" }), alone = during(p, () => p.run(60)).draws;
    const resting = p.mountRobot(p.canvas()), both = during(p, () => p.run(60)).draws;
    assert.ok(both - alone > 0 && both - alone < 900, `${both - alone} drawings more in a minute`);
    working.off();
    resting.off();
  } finally {
    p.off();
  }
});

test("out of sight or in a page behind another it draws nothing, and goes on from there when it is seen", async () => {
  const p = await page();
  try {
    const el = p.canvas(), r = p.mountRobot(el, { mood: "writing" });
    p.run(1);
    p.see(el, false);
    p.run(0.1);
    assert.deepEqual(during(p, () => p.run(60)), { draws: 0, frames: 0 }, "out of sight");
    p.see(el, true);
    assert.ok(during(p, () => p.run(1)).draws > 20);
    p.hide(true);
    assert.equal(during(p, () => p.run(60)).draws, 0, "the page is behind another");
    p.hide(false);
    assert.ok(during(p, () => p.run(1)).draws > 20);
    r.off();
  } finally {
    p.off();
  }
});

test("less motion asked for: one still picture of each mood", async () => {
  const p = await page({ calm: true });
  try {
    const r = p.mountRobot(p.canvas(), { mood: "idle" });
    p.run(1);
    for (const m of ["writing", "asks", "failed"]) {
      r.feel(m);
      assert.equal(during(p, () => p.run(30)).draws, 1, m);
    }
    r.off();
  } finally {
    p.off();
  }
});

test("a still one is one picture and stays it, beside one that lives", async () => {
  const p = await page();
  try {
    const moods = [], still = p.mountRobot(p.canvas(), { still: true, told: (m) => moods.push(m) });
    assert.equal(during(p, () => p.run(300)).draws, 1);
    assert.deepEqual(moods, ["idle"], "it does not fall asleep");
    still.wear("guard");
    assert.equal(during(p, () => p.run(300)).draws, 1, "another colour: another picture");
    const other = p.mountRobot(p.canvas(), { mood: "writing" }), alone = during(p, () => p.run(2)).draws;
    assert.equal(p.count.copies - 2, alone, "the living one moves, and it is not drawn again");
    other.off();
    still.off();
  } finally {
    p.off();
  }
});

test("a picture that left the page is let go, its context with the last one; back and told something, it lives again", async () => {
  const p = await page();
  try {
    const el = p.canvas(), r = p.mountRobot(el);
    p.run(1);
    el.isConnected = false;
    p.see(el, false);
    assert.equal(p.count.freed, 1);
    assert.equal(during(p, () => p.run(30)).draws, 0);
    el.isConnected = true;
    r.feel("writing");
    assert.ok(during(p, () => p.run(1)).draws > 0);
    r.off();
  } finally {
    p.off();
  }
});

test("the same mood told again is no news: one that went on by itself does not go back", async () => {
  const p = await page();
  try {
    const said = [], r = p.mountRobot(p.canvas(), { told: (m) => said.push(m) });
    r.feel("reading");
    p.run(4);
    r.feel("reading");
    p.run(1);
    assert.deepEqual(said, ["idle", "reading", "thinking"]);
    r.off();
  } finally {
    p.off();
  }
});

test("an answer that was a call is no end: it is glad only when nothing follows", async () => {
  const p = await page();
  try {
    const said = [], r = p.mountRobot(p.canvas(), { mood: "writing", told: (m) => said.push(m) });
    r.feel("done");
    p.run(0.3);
    r.feel("tools");
    p.run(2);
    r.feel("done");
    p.run(1);
    r.feel("writing");
    r.feel("done");
    p.run(1);
    assert.deepEqual(said, ["writing", "tools", "done"], "nor is a moment of writing seen");
    r.feel("writing");
    r.feel("done");
    r.off();
    assert.deepEqual(during(p, () => p.run(5)), { draws: 0, frames: 0 }, "gone before it was glad");
  } finally {
    p.off();
  }
});

test("a browser with no WebGL shows no robot, and asks for it once", async () => {
  const p = await page({ webgl: false });
  try {
    const el = p.canvas(), r = p.mountRobot(el);
    p.run(20);
    assert.deepEqual([p.count.contexts, p.count.draws, el.classList.on.has("none")], [1, 0, true]);
    r.off();
  } finally {
    p.off();
  }
});
