import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// #989: a repaint of the agent list must not restart a running animation. A status_changed that
// repeats the agent's phase draws nothing; a row rebuilt for another reason takes its spin and
// ray position from one shared clock (a negative animation-delay), so it carries on where it was.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

class El {
  id = "";
  hidden = false;
  value = "";
  innerHTML = "";
  dataset = {};
  style = { setProperty() {} };
  clears = 0;
  set textContent(v: string) { if (v === "") this.clears++; }
  get textContent() { return ""; }
  appendChild(c: unknown) { return c; }
  setAttribute() {}
  addEventListener() {}
  getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0 }; }
}

const ctx = vm.createContext({ document: { createElement: () => new El() }, Date, setInterval, clearInterval });
vm.runInContext(`${src}\nthis.api = { sameStatus, animDelay, mount };`, ctx);
const api = (ctx as unknown as { api: { sameStatus(p: unknown, a: string, ph: string): boolean; animDelay(now: number, period: number): string; mount(c: unknown): () => void } }).api;

test("sameStatus: the agent's current phase again is the same; idle is the same as no phase", () => {
  assert.equal(api.sameStatus({ a: "working" }, "a", "working"), true);
  assert.equal(api.sameStatus({ a: "working" }, "a", "paused"), false);
  assert.equal(api.sameStatus({ a: "working" }, "b", "working"), false);
  assert.equal(api.sameStatus({}, "a", "idle"), true);
  assert.equal(api.sameStatus({ a: "working" }, "a", "idle"), false);
});

test("a status_changed with the phase the agent already has repaints nothing", async () => {
  const els: Record<string, El> = {};
  const get = (id: string) => (els[id] ??= Object.assign(new El(), { id }));
  let hear: (ev: unknown) => void = () => assert.fail("the view heard nothing");
  const ev = (phase: string) => ({ type: "status_changed", agent: "chat_1", phase });
  const unmount = api.mount({
    root: { appendChild() {}, getElementById: get },
    body: new El(),
    id: "agents_1",
    page: { skin: "" },
    agent: { call: () => Promise.resolve(null), reflect: () => Promise.resolve({}), on: (f: (ev: unknown) => void) => { hear = f; return () => {}; } },
    bus: { post() {}, on: () => () => {} },
  });
  await new Promise((r) => setTimeout(r, 10));
  const tree = get("tree");
  let n = tree.clears;
  hear(ev("working"));
  assert.equal(tree.clears, n + 1, "a new phase repaints");
  n = tree.clears;
  hear(ev("working"));
  hear(ev("working"));
  assert.equal(tree.clears, n, "the same phase again repaints nothing");
  hear(ev("paused"));
  assert.equal(tree.clears, n + 1, "another phase repaints");
  n = tree.clears;
  hear({ type: "status_changed", agent: "chat_2", phase: "idle" });
  assert.equal(tree.clears, n, "idle for an agent at rest repaints nothing");
  unmount();
});

test("animDelay: a negative delay from the shared clock, the same for every row built at that moment", () => {
  assert.equal(api.animDelay(1100 * 7 + 300, 1100), "-300ms");
  assert.equal(api.animDelay(1600 * 3 + 400, 1600), "-400ms");
  // one clock: a row rebuilt a moment later is that much further on
  assert.equal(api.animDelay(10250, 1100), "-350ms");
});

test("a rebuilt row sets the delay on the badge and the ray, and the styles read it", () => {
  assert.match(src, /\.badge\.active\{[^}]*animation:spin 1100ms linear infinite;animation-delay:var\(--sd,0ms\)\}/);
  assert.match(src, /\.r \.gl\.ol\.ray::before\{[^}]*animation:ray 1\.6s linear infinite;animation-delay:var\(--rd,0ms\)\}/);
  assert.match(src, /setProperty\("--sd", animDelay\(now, 1100\)\)/);
  assert.match(src, /setProperty\("--rd", animDelay\(now, 1600\)\)/);
});
