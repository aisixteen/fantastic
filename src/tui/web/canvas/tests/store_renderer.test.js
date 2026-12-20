import { test } from "node:test";
import assert from "node:assert/strict";
import { StoreVM, mount, storeRows, storeState } from "../../../../lib/rust/crates/bundles/fantastic-ram-store/src/store_renderer.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE STORE RENDERER (ram_store, #1100): it reads the store through its own `dump`, and a write
// the store publishes (`appended`) reads it again by itself. An append has no page route, so the
// live redraw is held here, not in the canvas e2e. No DOM for the view-model.

const texts = (vm) => vm.rows.value.map((r) => `${"  ".repeat(r.depth ?? 0)}${r.text}`);

test("an appended row the store publishes is drawn by itself, read again through dump", async () => {
  let rows = [];
  const kernel = fakeKernel({ replies: { dump: () => ({ tables: { rows: rows.slice(), fold_refs: [] } }) } });
  const vm = new StoreVM({ agent: fakeAgent(kernel, "r") });
  await flush();
  assert.deepEqual(texts(vm).slice(0, 2), ["OWNERS · 0 · 0 rows", "  no rows yet"]);
  rows = [{ owner: "chat_a" }, { owner: "chat_a" }];
  kernel.emit("r", { type: "appended" });
  await flush();
  assert.equal(texts(vm)[0], "OWNERS · 1 · 2 rows");
  assert.equal(texts(vm)[1], "  chat_a  2 rows  0 folds");
  // an event the view does not name reads nothing
  const before = kernel.calls.length;
  kernel.emit("r", { type: "boot" });
  await flush();
  assert.equal(kernel.calls.length, before);
  vm.dispose();
  assert.equal(kernel.watching("r"), 0, "disposing stops the live reads");
});

test("owners count their rows and folds; a refusal says the owners are not readable", () => {
  const s = storeState({ tables: { rows: [{ owner: "b" }, { owner: "a" }, { owner: "a" }], fold_refs: [{ owner: "a" }] } });
  assert.deepEqual(storeRows(s, null).map((r) => r.text), ["OWNERS · 2 · 3 rows", "a  2 rows  1 folds", "b  1 rows  0 folds", "SEARCH", "search your own rows"]);
  assert.equal(storeRows(storeState({ error: "denied" }), null)[0].text, "owners not readable: denied");
});

test("a search shows its hits; an empty query asks nothing; a refusal is shown", async () => {
  const kernel = fakeKernel({
    replies: {
      dump: { tables: { rows: [], fold_refs: [] } },
      search: (_t, p) => (p.query === "bad" ? { error: "no" } : { matches: [{ id: 3, line: 7, text: "hi" }], total: 5, truncated: true }),
    },
  });
  const vm = new StoreVM({ agent: fakeAgent(kernel, "r") });
  await flush();
  await vm.search("   ");
  assert.equal(kernel.sent("r", "search").length, 0);
  await vm.search(" hello ");
  assert.deepEqual(kernel.sent("r", "search"), [{ type: "search", query: "hello" }]);
  assert.deepEqual(texts(vm).slice(-2), ['  "hello" · 5 hits (truncated)', "  3:7  hi"]);
  await vm.search("bad");
  assert.equal(texts(vm).at(-1), "refused: no");
});

class El {
  children = [];
  attrs = {};
  className = "";
  textContent = "";
  listeners = {};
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
  addEventListener(t, fn) {
    this.listeners[t] = fn;
  }
}

test("mount draws into its body, Enter in the box searches, unmounting stops the live reads", async () => {
  const kernel = fakeKernel({ replies: { dump: { tables: { rows: [], fold_refs: [] } }, search: { matches: [], total: 0 } } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, agent: fakeAgent(kernel, "r") });
    await flush();
    const [, ctl, view] = body.children[0].children;
    assert.equal(view.children[0].textContent, "OWNERS · 0 · 0 rows");
    const [input] = ctl.children;
    input.value = "q";
    let stopped = false;
    input.listeners.keydown({ key: "Enter", stopPropagation: () => (stopped = true) });
    await flush();
    assert.ok(stopped, "a key typed in the box is not the canvas's");
    assert.deepEqual(kernel.sent("r", "search"), [{ type: "search", query: "q" }]);
    unmount();
    assert.equal(kernel.watching("r"), 0);
  } finally {
    delete globalThis.document;
  }
});

test("the page's socket came back: dump is read again", async () => {
  const kernel = fakeKernel({ replies: { dump: { tables: { rows: [], fold_refs: [] } } } });
  const page = fakePage();
  const vm = new StoreVM({ agent: fakeAgent(kernel, "r"), page });
  await flush();
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("r", "dump").length, 2);
  vm.dispose();
  assert.equal(page.listening(), 0);
});
