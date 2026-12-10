import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE AGENT LIST (#999): a repaint keeps the row the reader is looking at at the same offset.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");
const ctx = vm.createContext({});
vm.runInContext(`${src}\nthis.api = { rebuilt };`, ctx);
const api = (ctx as unknown as { api: { rebuilt(box: unknown, build: () => void): void } }).api;

const H = 20;
const VIEW = 100;

// A scrolling box of fixed-height rows: `ids` is the list now, `build` swaps it, as the real list does.
function fake(ids: string[]) {
  const box = {
    ids,
    st: 0,
    get scrollTop() { return this.st; },
    set scrollTop(v: number) { this.st = Math.max(0, Math.min(v, this.ids.length * H - VIEW)); },
    getBoundingClientRect() { return { top: 0 }; },
    querySelectorAll() { return this.ids.map((id, i) => ({ dataset: { id }, getBoundingClientRect: () => ({ top: i * H - box.st }) })); },
  };
  return box;
}
const off = (box: ReturnType<typeof fake>, id: string) => box.ids.indexOf(id) * H - box.scrollTop;
const ids = (n: number) => Array.from({ length: n }, (_, i) => "r" + String(i).padStart(2, "0"));

test("rows added above and below the reader's row: it stays at the same offset", () => {
  const box = fake(ids(30));
  box.scrollTop = 7 * H + 5; // r08 is the first row wholly in view
  const before = off(box, "r08");
  api.rebuilt(box, () => { box.ids = ["r00a", ...ids(30), "r99"]; });
  assert.equal(off(box, "r08"), before);
  api.rebuilt(box, () => { box.ids = box.ids.slice(); }); // a status change: the same rows
  assert.equal(off(box, "r08"), before);
});

test("the anchor row removed: the nearest row above it is kept", () => {
  const box = fake(ids(30));
  box.scrollTop = 7 * H + 5;
  api.rebuilt(box, () => { box.ids = ids(30).filter((i) => i !== "r08"); });
  assert.equal(off(box, "r07"), 0);
});

test("a list at the top stays at the top when rows are added", () => {
  const box = fake(ids(30));
  api.rebuilt(box, () => { box.ids = ["a", "b", ...ids(30)]; });
  assert.equal(box.scrollTop, 0);
});
