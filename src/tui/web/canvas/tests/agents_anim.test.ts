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

// a fake element that keeps its children, clears them on `textContent = ""` and records every
// style.setProperty
class El {
  id = "";
  className = "";
  hidden = false;
  value = "";
  innerHTML = "";
  dataset: Record<string, string> = {};
  children: El[] = [];
  parentNode: El | null = null;
  scrollTop = 0;
  clears = 0;
  props: [string, string][] = [];
  style = { setProperty: (k: string, v: string) => { this.props.push([k, v]); } };
  set textContent(v: string) { if (v === "") { this.clears++; this.children = []; } }
  get textContent() { return ""; }
  appendChild(c: El) { this.children.push(c); return c; }
  setAttribute() {}
  addEventListener() {}
  getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0 }; }
}

// the shared clock the renderer reads (`Date.now()`), moved by the tests
let clock = 0;
const ctx = vm.createContext({ document: { createElement: () => new El() }, Date: { now: () => clock }, setInterval: () => 0, clearInterval: () => {} });
vm.runInContext(`${src}\nthis.api = { sameStatus, animDelay, mount };`, ctx);
const api = (ctx as unknown as { api: { sameStatus(p: unknown, a: string, ph: string): boolean; animDelay(now: number, period: number): string; mount(c: unknown): () => void } }).api;

const node = (id: string) => ({ id, children: [] });
const TREE = { id: "root", children: [{ id: "chat_a", children: [node("notes")] }, node("chat_b")] };

// mounts the view on a tree of two chats (chat_a thinking, chat_b at rest) and a tool; resolves
// once its first rows are drawn
async function mounted() {
  const els: Record<string, El> = {};
  const get = (id: string) => (els[id] ??= Object.assign(new El(), { id, parentNode: new El() }));
  let hear: (ev: unknown) => void = () => assert.fail("the view heard nothing");
  const replies: Record<string, unknown> = { tree: { tree: TREE }, chats: { tree: ["chat_a", "chat_b"] }, inquiries: { inquiries: [] } };
  const unmount = api.mount({
    root: { appendChild() {}, getElementById: get },
    body: new El(),
    id: "agents_1",
    page: { skin: "" },
    agent: {
      call: (p: { type: string }) => Promise.resolve(replies[p.type] ?? null),
      reflect: () => Promise.resolve({ phases: { chat_a: "thinking" } }),
      on: (f: (ev: unknown) => void) => { hear = f; return () => {}; },
    },
    bus: { post() {}, on: () => () => {} },
  });
  const tree = get("tree");
  for (let i = 0; i < 1000 && tree.children.length < 3; i++) await new Promise((r) => setImmediate(r));
  assert.equal(tree.children.length, 3, "the first rows are drawn");
  return { tree, hear: (ev: unknown) => hear(ev), unmount };
}

// the tile (`.gl`) of an agent's row
function glyphOf(tree: El, id: string): El {
  const row = tree.children.find((r) => r.dataset.id === id);
  assert.ok(row, "a row for " + id);
  const find = (e: El): El | undefined => e.className.split(" ").includes("gl") ? e : e.children.map(find).find((x) => x !== undefined);
  const g = find(row);
  assert.ok(g, "a tile in the row of " + id);
  return g;
}

test("sameStatus: the agent's current phase again is the same; idle is the same as no phase", () => {
  assert.equal(api.sameStatus({ a: "working" }, "a", "working"), true);
  assert.equal(api.sameStatus({ a: "working" }, "a", "paused"), false);
  assert.equal(api.sameStatus({ a: "working" }, "b", "working"), false);
  assert.equal(api.sameStatus({}, "a", "idle"), true);
  assert.equal(api.sameStatus({ a: "working" }, "a", "idle"), false);
});

test("a status_changed with the phase the agent already has repaints nothing", async () => {
  const { tree, hear, unmount } = await mounted();
  const ev = (agent: string, phase: string) => ({ type: "status_changed", agent, phase });
  let n = tree.clears;
  hear(ev("chat_a", "thinking"));
  hear(ev("chat_a", "thinking"));
  assert.equal(tree.clears, n, "the phase chat_a already has repaints nothing");
  hear(ev("chat_a", "paused"));
  assert.equal(tree.clears, n + 1, "another phase repaints");
  n = tree.clears;
  hear(ev("chat_a", "paused"));
  assert.equal(tree.clears, n, "the same phase again repaints nothing");
  hear(ev("chat_b", "idle"));
  assert.equal(tree.clears, n, "idle for an agent at rest repaints nothing");
  hear(ev("chat_b", "thinking"));
  assert.equal(tree.clears, n + 1, "a first phase repaints");
  unmount();
});

test("animDelay: a negative delay from the shared clock, the same for every row built at that moment", () => {
  assert.equal(api.animDelay(1100 * 7 + 300, 1100), "-300ms");
  assert.equal(api.animDelay(1600 * 3 + 400, 1600), "-400ms");
  // one clock: a row rebuilt a moment later is that much further on
  assert.equal(api.animDelay(10250, 1100), "-350ms");
});

test("a rebuilt row keeps its animation: --sd and --rd from the shared clock, on a working chat's tile only", async () => {
  clock = 123456;
  const { tree, hear, unmount } = await mounted();
  const want = (now: number) => [["--sd", api.animDelay(now, 1100)], ["--rd", api.animDelay(now, 1600)]];
  assert.deepEqual(glyphOf(tree, "chat_a").props, want(123456), "the working chat's tile");
  assert.deepEqual(glyphOf(tree, "chat_b").props, [], "a chat at rest has no delay");
  assert.deepEqual(glyphOf(tree, "notes").props, [], "a tool has no delay");
  // the clock moved and another event repaints the list: the rebuilt tile is further on, by the clock
  clock = 123456 + 5000;
  const n = tree.clears;
  hear({ type: "line_summary_changed", agent: "chat_b", text: "hello", ts: 1 });
  assert.equal(tree.clears, n + 1, "the line repainted the list");
  assert.deepEqual(glyphOf(tree, "chat_a").props, want(123456 + 5000), "the rebuilt tile takes the clock's position");
  assert.deepEqual(glyphOf(tree, "chat_b").props, [], "still none at rest");
  unmount();
});

test("the styles read the delays on the spinner and the ray", () => {
  assert.match(src, /\.badge\.active\{[^}]*animation:spin 1100ms linear infinite;animation-delay:var\(--sd,0ms\)\}/);
  assert.match(src, /\.r \.gl\.ol\.ray::before\{[^}]*animation:ray 1\.6s linear infinite;animation-delay:var\(--rd,0ms\)\}/);
});
