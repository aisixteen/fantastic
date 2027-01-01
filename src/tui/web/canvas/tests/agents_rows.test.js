import { test } from "node:test";
import assert from "node:assert/strict";
import { view } from "@fantastic/client/vm.js";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";
import { fakeAgent, fakeClock, fakeKernel, flush } from "./testkit.js";

// THE ROWS OF THE AGENTS LIST (#1522): a change draws the rows it changed, and no other. A file's row stays the
// element it is while chats work, so a drag, the focus and a motion on it go on.

let made = 0;
// an element with children and a place among them; any other call is a no-op
class El {
  children = [];
  className = "";
  dataset = {};
  style = { setProperty() {} };
  hidden = false;
  scrollTop = 0;
  innerHTML = "";
  title = "";
  text = "";
  parentNode = null;
  get textContent() {
    return this.text + this.children.map((c) => c.textContent).join("");
  }
  set textContent(v) {
    this.text = v;
    for (const c of this.children) c.parentNode = null;
    this.children = [];
  }
  insertBefore(n, at) {
    n.remove();
    this.children.splice(at === null ? this.children.length : this.children.indexOf(at), 0, n);
    n.parentNode = this;
    return n;
  }
  appendChild(n) {
    return this.insertBefore(n, null);
  }
  remove() {
    const p = this.parentNode;
    if (p !== null && p.children.includes(this)) p.children.splice(p.children.indexOf(this), 1);
    this.parentNode = null;
  }
  setAttribute() {}
  addEventListener() {}
}
globalThis.document = { createElement: () => (made++, new El()) };

const FILES = 3000;
const TREE = { id: "root", children: [{ id: "a", children: [{ id: "tool", children: [] }] }, { id: "b", children: [] }, { id: "files", children: [] }] };
const listing = (n) => Array.from({ length: n }, (_, i) => ({ name: `f${String(i).padStart(4, "0")}`, path: `f${String(i).padStart(4, "0")}`, type: "file" }));

/** the list drawn with its files shown */
async function shown(files = listing(FILES)) {
  const now = { tree: TREE };
  const kernel = fakeKernel({
    replies: {
      tree: () => ({ id: "root", tree: now.tree }),
      chats: { tree: ["a", "b"] },
      inquiries: { inquiries: [] },
      reflect: { files_id: "files", files_root: "/work/project" },
      list: () => ({ files }),
      watch_path: {},
    },
  });
  const clock = fakeClock(100_000);
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: { post() {}, on: () => () => {} }, id: "agents", page: {}, clock });
  const els = {};
  const root = { getElementById: (id) => (els[id] ??= Object.assign(new El(), { parentNode: new El() })) };
  const off = view(root, vm, api.render);
  await flush();
  vm.setFiles(true);
  for (let i = 0; i < 4; i++) await flush();
  const row = (id) => [...els["tree"].children, ...els["pins"].children].find((r) => (r.dataset.id ?? r.dataset.path) === id);
  return { vm, clock, row, now, rows: () => [...els["tree"].children, ...els["pins"].children], end: () => { off(); vm.dispose(); } };
}
/** the rows that are new elements since `before` */
const fresh = (before, now) => now.filter((r) => !before.includes(r)).map((r) => r.dataset.id ?? r.dataset.path ?? "project");

test("a chat's status and line draw its row alone, whatever the files shown (#1522)", async () => {
  const l = await shown();
  assert.ok(l.rows().length > FILES, "the files are shown");
  for (const ev of [
    { type: "status_changed", agent: "b", phase: "thinking" },
    { type: "line_summary_changed", agent: "b", text: "reading", ts: 99 },
  ]) {
    const before = l.rows();
    made = 0;
    l.vm.heard(ev);
    assert.ok(made < 30, `${ev.type}: ${made} elements made`);
    assert.deepEqual(fresh(before, l.rows()), ["b"]);
    assert.equal(l.rows().length, before.length);
  }
  assert.match(l.row("b").textContent, /thinking.*reading/);
  l.end();
});

test("a pick draws the row left and the row picked; the clock's minute draws none (#1522)", async () => {
  const l = await shown(listing(5));
  l.vm.select("a");
  let before = l.rows();
  l.vm.select("b");
  assert.deepEqual(fresh(before, l.rows()), ["a", "b"]);
  assert.ok(l.row("b").className.includes("sel") && !l.row("a").className.includes("sel"));
  before = l.rows();
  l.vm.openOnCanvas("f0002", false);
  assert.deepEqual(fresh(before, l.rows()), ["b", "f0002"]);
  before = l.rows();
  l.clock.tick(60_000);
  assert.deepEqual(fresh(before, l.rows()), []);
  l.end();
});

test("rows that come and go leave the others in place, in the order of the list (#1522)", async () => {
  const files = listing(5);
  const l = await shown(files);
  const names = () => l.rows().map((r) => r.dataset.id ?? r.dataset.path ?? "project");
  const all = names();
  let before = l.rows();
  files.splice(2, 1, { name: "f0002a", path: "f0002a", type: "file" }, { name: "f0002b", path: "f0002b", type: "file" });
  l.vm.heard({ type: "files_changed", path: "f0002a", change: "added" });
  await flush();
  await flush();
  assert.deepEqual(fresh(before, l.rows()), ["f0002a", "f0002b"]);
  const at = all.indexOf("f0002");
  assert.deepEqual(names(), [...all.slice(0, at), "f0002a", "f0002b", ...all.slice(at + 1)]);
  before = l.rows();
  l.vm.setFilter("f0002");
  assert.ok(!names().includes("f0001") && names().includes("f0002b"));
  l.vm.setFilter("");
  before = l.rows();
  const [a, b, rest] = TREE.children;
  l.now.tree = { ...TREE, children: [b, a, rest] };
  l.vm.heard({ type: "tree_changed" });
  await flush();
  await flush();
  assert.deepEqual(names().slice(0, 3), ["b", "a", "tool"], "a new order is drawn");
  assert.deepEqual(fresh(before, l.rows()), [], "with the same rows");
  l.now.tree = TREE;
  l.vm.heard({ type: "tree_changed" });
  await flush();
  await flush();
  assert.deepEqual(names(), [...all.slice(0, at), "f0002a", "f0002b", ...all.slice(at + 1)]);
  l.end();
});
