import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE STORE RENDERER (ram_store): it reads the store through its own `dump`, and a write the
// store publishes (`appended`) reads it again by itself. An append has no page route, so the
// live redraw is held here, not in the canvas e2e.

const JS = fileURLToPath(new URL("../../../../lib/rust/crates/bundles/fantastic-ram-store/src/store_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

class El {
  children = [];
  attrs = {};
  className = "";
  textContent = "";
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  append(...cs) {
    this.children.push(...cs);
  }
  replaceChildren() {
    this.children = [];
  }
  remove() {}
  setAttribute(k, v) {
    this.attrs[k] = v;
  }
  addEventListener() {}
}
const find = (el, cls) => {
  if (el.className.split(" ").includes(cls)) return el;
  for (const c of el.children) {
    const f = find(c, cls);
    if (f) return f;
  }
  return undefined;
};
const texts = (el) => el.children.map((c) => c.textContent);
const settle = () => new Promise((r) => setTimeout(r, 0));

test("an appended row the store publishes is drawn by itself, read again through dump", async () => {
  const ctx = vm.createContext({ document: { createElement: () => new El() } });
  vm.runInContext(`${src}\nthis.mount = mount;`, ctx);
  const mount = ctx.mount;
  let rows = [];
  const calls = [];
  let listener = null;
  const body = new El();
  const unmount = mount({
    root: new El(),
    body,
    agent: {
      call: async (p) => {
        calls.push(p);
        return p.type === "dump" ? { tables: { rows: rows.slice(), fold_refs: [] } } : {};
      },
      on: (fn) => {
        listener = fn;
        return () => (listener = null);
      },
    },
  });
  await settle();
  const view = find(body, "body");
  assert.deepEqual(texts(view).slice(0, 2), ["OWNERS · 0 · 0 rows", "  no rows yet"]);
  rows = [{ owner: "chat_a" }, { owner: "chat_a" }];
  listener({ type: "appended" });
  await settle();
  assert.equal(texts(view)[0], "OWNERS · 1 · 2 rows");
  assert.equal(texts(view)[1], "  chat_a  2 rows  0 folds");
  // an event the view does not name reads nothing
  const before = calls.length;
  listener({ type: "boot" });
  await settle();
  assert.equal(calls.length, before);
  unmount();
  assert.equal(listener, null, "unmounting stops the live reads");
});
