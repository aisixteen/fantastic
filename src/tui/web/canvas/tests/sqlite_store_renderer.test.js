import { test } from "node:test";
import assert from "node:assert/strict";
import { SqliteStoreVM, filesShape, mount, size } from "../../../../lib/rust/crates/bundles/fantastic-sqlite-store/src/store_renderer.js";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE SQLITE STORE'S VIEW-MODEL (#1100): the files its `query` may read, from the store's plain
// reflect, read again (one read at a time) on the store's published writes. No DOM.

const REFLECT = { query_allow: [{ file: "data.db", size: 2048 }, { file: "gone.db" }, { file: "big.db", size: 5 * 1048576 }] };

const make = (replies = { reflect: REFLECT }) => {
  const kernel = fakeKernel({ replies });
  const vm = new SqliteStoreVM({ agent: fakeAgent(kernel, "q"), id: "q" });
  return { kernel, vm };
};

test("the allowed files with their sizes; a missing file says missing", async () => {
  const { kernel, vm } = make();
  assert.equal(vm.shown.value, null, "nothing before the first read");
  await flush();
  assert.deepEqual(kernel.sent("q"), [{ type: "reflect" }]);
  assert.deepEqual(vm.shown.value, {
    sub: "q · 3 files",
    files: [
      { file: "data.db", size: "2.0 KB" },
      { file: "gone.db", size: "missing" },
      { file: "big.db", size: "5.0 MB" },
    ],
  });
  assert.equal(size(10), "10 B");
});

test("an empty allow-list, a refusal and a failed read", async () => {
  assert.deepEqual(filesShape({ query_allow: [] }, "q"), { sub: "q · 0 files", files: [] });
  assert.equal(filesShape({ query_allow: [{ file: "a", size: 1 }] }, "q").sub, "q · 1 file");
  assert.deepEqual(filesShape({ error: "no" }, "q"), { error: true });
  const { vm } = make({ reflect: () => Promise.reject(new Error("down")) });
  await flush();
  assert.deepEqual(vm.shown.value, { error: true });
});

test("a write the store publishes reads again; others read nothing; reads do not overlap", async () => {
  const { kernel, vm } = make({});
  kernel.emit("q", { type: "appended" });
  kernel.emit("q", { type: "pruned" });
  kernel.emit("q", { type: "boot" });
  kernel.emit("q", { type: "injected", error: "x" });
  assert.equal(kernel.sent("q", "reflect").length, 1, "one read is running");
  kernel.resolve("reflect", { query_allow: [] });
  await flush();
  assert.equal(kernel.sent("q", "reflect").length, 2, "the events heard meanwhile ask for ONE more");
  kernel.resolve("reflect", { query_allow: [{ file: "a", size: 1 }] });
  await flush();
  assert.equal(vm.shown.value.sub, "q · 1 file");
  assert.equal(kernel.sent("q", "reflect").length, 2);
});

test("a reply after dispose changes nothing; dispose ends the watch", async () => {
  const { kernel, vm } = make({});
  vm.dispose();
  assert.equal(kernel.watching("q"), 0);
  kernel.resolve("reflect", REFLECT);
  await flush();
  assert.equal(vm.shown.value, null);
});

class El {
  children = [];
  className = "";
  textContent = "";
  id = "";
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  append(...cs) {
    this.children.push(...cs);
  }
  replaceChildren(...cs) {
    this.children = cs;
  }
  remove() {}
}

test("mount draws the table into its body and unmounting ends the watch", async () => {
  const kernel = fakeKernel({ replies: { reflect: REFLECT } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, id: "q", agent: fakeAgent(kernel, "q") });
    await flush();
    const [, sub, out] = body.children[0].children;
    assert.equal(sub.textContent, "q · 3 files");
    assert.equal(out.children[0].children.length, 4, "a header row and three file rows");
    unmount();
    assert.equal(kernel.watching("q"), 0);
  } finally {
    delete globalThis.document;
  }
});

test("the page's socket came back: the store's reflect is read again", async () => {
  const kernel = fakeKernel({ replies: { reflect: { query_allow: [] } } });
  const page = fakePage();
  const vm = new SqliteStoreVM({ agent: fakeAgent(kernel, "q"), id: "q", page });
  await flush();
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("q", "reflect").length, 2);
  vm.dispose();
  assert.equal(page.listening(), 0);
});
