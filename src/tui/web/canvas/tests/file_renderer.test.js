import { test, before } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { fakeAgent, fakeKernel, fakePage, flush } from "./testkit.js";

// THE FILE VIEW'S RENDERER (#1100): `FileVM` holds what a file or folder view shows, fed by the
// view's own `read` / `list` replies and its change events; on a page with the file services it only
// chooses the service. No DOM. The crate serves the module with its header logic and the view's
// kind and path filled in (`views.rs`); the test fills them the same way and imports the result.

const SRC = new URL("../../../../lib/rust/crates/bundles/fantastic-file/src/", import.meta.url);
let FileVM;
let openFolders;

before(async () => {
  const head = readFileSync(new URL("file_head.mjs", SRC), "utf8").replaceAll("export ", "");
  const code = readFileSync(new URL("file_renderer.js", SRC), "utf8").replace("/*{{head}}*/", head).replace("{{kind}}", '"file"').replace("{{path}}", '"src/a.txt"');
  const file = join(mkdtempSync(join(tmpdir(), "file_renderer_")), "file_renderer.mjs");
  writeFileSync(file, code);
  ({ FileVM, openFolders } = await import(pathToFileURL(file).href));
});

const lines = (from, n, total) => ({ lines: Array.from({ length: n }, (_, i) => ({ n: from + i + 1, text: `l${from + i + 1}` })), total });

function make({ kind = "file", path = "src/a.txt", replies = {}, page } = {}) {
  const kernel = fakeKernel({ replies: { watch: { ok: true }, kernel_reflect: { tree: { id: "root", children: [] } }, ...replies } });
  const vm = new FileVM({ agent: fakeAgent(kernel, "v1"), kind, path, page });
  return { kernel, vm };
}

test("a file view: the name, its meta and its lines, read from line 0", async () => {
  const { kernel, vm } = make({ replies: { read: lines(0, 2, 2) } });
  await vm.start();
  assert.deepEqual(kernel.sent("v1").map((p) => p.type), ["watch", "kernel_reflect", "read"]);
  assert.deepEqual(kernel.sent("v1", "read"), [{ type: "read", path: "src/a.txt", offset: 0, limit: 200 }]);
  assert.deepEqual(vm.head.value, { crumbs: ["src", "a.txt"], kind: "file", name: "a.txt", meta: "2 lines · txt" });
  assert.deepEqual(vm.body.value, {
    region: "a.txt",
    items: [
      { t: "line", n: 1, text: "l1" },
      { t: "line", n: 2, text: "l2" },
    ],
  });
});

test("a long file shows 200 lines and a button for the next page, then all of them", async () => {
  const { kernel, vm } = make({ replies: { read: (_t, p) => lines(p.offset, Math.min(200, 450 - p.offset), 450) } });
  await vm.start();
  assert.equal(vm.body.value.items.length, 202, "200 lines, the note, the button");
  assert.deepEqual(vm.body.value.items.slice(-2), [
    { t: "note", title: "Too large to show whole.", line: "Showing the first 200 of 450 lines.", cls: "" },
    { t: "more", label: "Show 200 more lines" },
  ]);
  await vm.more();
  await vm.more();
  assert.deepEqual(kernel.sent("v1", "read").map((p) => p.offset), [0, 200, 400]);
  assert.equal(vm.body.value.items.length, 450);
  assert.equal(vm.head.value.meta, "450 lines · txt");
});

test("a change of its own path reads again, keeping the lines held; another path's change does not", async () => {
  const { kernel, vm } = make({ replies: { read: lines(0, 1, 1) } });
  await vm.start();
  kernel.emit("v1", { type: "changed", path: "src/other.txt" });
  kernel.emit("v1", { type: "added", path: "src/a.txt" });
  await flush();
  assert.equal(kernel.sent("v1", "read").length, 1);
  kernel.emit("v1", { type: "changed", path: "src/a.txt" });
  await flush();
  assert.equal(kernel.sent("v1", "read").length, 2);
});

test("a file that is empty, not text, gone or refused says so", async () => {
  const cases = [
    [{ lines: [], total: 0 }, { t: "note", title: "This file is empty.", line: "", cls: "" }],
    [{ error: "x", reason: "bad_arg", arg: "path" }, { t: "note", title: "Not a text file.", line: "Its content is not shown here.", cls: "" }],
    [{ error: "x", reason: "not_found" }, { t: "note", title: "a.txt was deleted on disk", line: "It shows again if it comes back.", cls: "" }],
    [{ error: "denied" }, { t: "note", title: "The file could not be read.", line: "denied", cls: "err" }],
  ];
  for (const [reply, note] of cases) {
    const { vm } = make({ replies: { read: reply } });
    await vm.start();
    assert.deepEqual(vm.body.value.items, [note]);
  }
});

test("a folder view: its entries, folders first, with sizes and a count", async () => {
  const { kernel, vm } = make({
    kind: "folder",
    path: "src",
    replies: {
      list: {
        files: [
          { name: "b.txt", type: "file", size: 612 },
          { name: "z", type: "dir" },
          { name: "a.txt", type: "file", size: 5 },
        ],
      },
    },
  });
  await vm.start();
  assert.deepEqual(kernel.sent("v1", "list"), [{ type: "list", path: "src" }]);
  assert.deepEqual(vm.head.value, { crumbs: ["src"], kind: "folder", name: "src", meta: "3 entries" });
  assert.deepEqual(vm.body.value, {
    region: null,
    items: [
      { t: "entry", name: "z/", size: null },
      { t: "entry", name: "a.txt", size: "5 bytes" },
      { t: "entry", name: "b.txt", size: "612 bytes" },
    ],
  });
  kernel.emit("v1", { type: "changed", path: "src/a.txt" });
  await flush();
  assert.equal(kernel.sent("v1", "list").length, 1, "an entry changed in place is no new listing");
  kernel.emit("v1", { type: "added", path: "src/c.txt" });
  await flush();
  assert.equal(kernel.sent("v1", "list").length, 2);
});

test("the breadcrumb names the agent whose folder holds the path", async () => {
  const tree = { id: "root", children: [{ id: "ag", display_name: "Notes", children: [] }] };
  const { vm } = make({ path: "agents/ag/x.txt", replies: { kernel_reflect: { tree }, read: lines(0, 1, 1) } });
  await vm.start();
  assert.deepEqual(vm.head.value.crumbs, ["Notes", "x.txt"]);
});

test("on a page with the file services it chooses them: the previewer for a file, the tree for a folder", () => {
  const preview = () => () => {};
  const files = () => () => {};
  assert.equal(make({ page: { preview, files } }).vm.service, preview);
  assert.deepEqual(make({ page: { preview, files } }).vm.serviceOptions, { pinned: "src/a.txt" });
  const folder = make({ kind: "folder", path: ".", page: { preview, files } }).vm;
  assert.equal(folder.service, files);
  assert.deepEqual(folder.serviceOptions, { root: "" });
  assert.equal(make({ page: {} }).vm.service, null, "without them it draws the view itself");
});

test("disposed, a reply that lands later changes nothing", async () => {
  const { kernel, vm } = make({ replies: { kernel_reflect: undefined } });
  const started = vm.start();
  await flush();
  kernel.resolve("kernel_reflect", { tree: { id: "root", children: [] } });
  vm.dispose();
  await started;
  assert.equal(kernel.sent("v1", "read").length, 0);
  assert.equal(vm.state.value, null);
});

test("the page's socket came back: the file is read again", async () => {
  const page = fakePage();
  const { kernel, vm } = make({ replies: { read: lines(0, 2, 2) }, page });
  await vm.start();
  page.reconnect();
  await flush();
  assert.equal(kernel.sent("v1", "read").length, 2);
  vm.dispose();
  assert.equal(page.listening(), 0);
});

// #1327: the kernel keeps the view's change relay in memory only
test("a reconnect asks for the view's change relay again, before the read; on a page with the file services too", async () => {
  const page = fakePage();
  const { kernel, vm } = make({ replies: { read: lines(0, 1, 1) }, page });
  await vm.start();
  page.reconnect();
  await flush();
  assert.deepEqual(kernel.sent("v1").map((p) => p.type), ["watch", "kernel_reflect", "read", "watch", "read"]);
  const served = make({ page: { ...fakePage(), ...page, preview: () => () => {} } });
  served.vm.relay();
  page.reconnect();
  assert.equal(served.kernel.sent("v1", "watch").length, 2);
});

// #222: the tree's open folders are the browser's, per folder view
test("the open folders of a folder view are kept in the browser, per view, and brought back", () => {
  const held = new Map();
  const store = { getItem: (k) => held.get(k) ?? null, setItem: (k, v) => held.set(k, v) };
  const first = openFolders(store, "tree_a");
  assert.deepEqual(first.state, { expanded: [] });
  first.persist({ expanded: ["docs", "src"], selected: "src/a.txt" });
  assert.deepEqual(openFolders(store, "tree_a").state, { expanded: ["docs", "src"] });
  assert.deepEqual(openFolders(store, "tree_b").state, { expanded: [] }, "another view has its own");
});

test("a browser that keeps nothing, or holds nonsense, starts with every folder closed", () => {
  const refuses = () => {
    throw new Error("denied");
  };
  for (const store of [null, { getItem: refuses, setItem: refuses }, { getItem: () => "{no json", setItem: refuses }, { getItem: () => '{"a":1}', setItem: refuses }]) {
    const kept = openFolders(store, "t");
    assert.deepEqual(kept.state, { expanded: [] });
    kept.persist({ expanded: ["src"] });
  }
});
