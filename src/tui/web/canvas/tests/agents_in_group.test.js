import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { view } from "@fantastic/client/vm.js";
import { fakeAgent, fakeClock, fakeKernel, flush } from "./testkit.js";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";

// THE AGENTS LIST AND VIEW GROUPS (#1099): a group is one row of its own; its members stay where
// they are in the tree and carry the mark "in group" once the canvas says which are docked.

const src = readFileSync(fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url)), "utf8");
const plain = (v) => JSON.parse(JSON.stringify(v));
const TREE = { id: "root", children: [{ id: "a", children: [] }, { id: "b", children: [] }] };

// an element just deep enough for the list: children, text, class, data; any other call a no-op
class El {
  children = [];
  className = "";
  dataset = {};
  style = { setProperty() {} };
  hidden = false;
  scrollTop = 0;
  title = "";
  text = "";
  get textContent() {
    return this.text + this.children.map((c) => c.textContent).join("");
  }
  set textContent(v) {
    this.text = v;
    this.children = [];
  }
  set innerHTML(_v) {}
  insertBefore(c, at) {
    this.children.splice(at === null ? this.children.length : this.children.indexOf(at), 0, c);
    c.parentNode = this;
    return c;
  }
  appendChild(c) {
    return this.insertBefore(c, null);
  }
  remove() {
    this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
  }
  setAttribute() {}
  addEventListener() {}
}
globalThis.document = { createElement: () => new El() };

test("the canvas's groups message becomes the marks; anything else is not one", () => {
  assert.deepEqual(plain(api.groupsFrom({ type: "groups", marks: { a: "g1", b: "g1", bad: 3 } })), { a: "g1", b: "g1" });
  assert.deepEqual(plain(api.groupsFrom({ type: "groups", marks: {} })), {});
  assert.equal(api.groupsFrom({ type: "restore", state: {} }), null);
  assert.equal(api.groupsFrom({ type: "groups" }), null);
  assert.equal(api.groupsFrom(null), null);
});

test("a docked member's row carries the mark, under its own part; the group is no nested row", async () => {
  const kernel = fakeKernel({ replies: { tree: { id: "root", tree: TREE }, chats: { tree: ["a", "b"] }, inquiries: { inquiries: [] } } });
  const vm = new api.AgentsVM({ agent: fakeAgent(kernel, "agents"), bus: { post() {}, on: () => () => {} }, id: "agents", page: {}, clock: fakeClock(0) });
  const els = {};
  const root = { getElementById: (id) => (els[id] ??= Object.assign(new El(), { parentNode: new El() })) };
  const off = view(root, vm, api.render);
  await flush();
  vm.told({ type: "groups", marks: { a: "g1" } });
  const marks = (id) => {
    const row = els["tree"].children.find((r) => r.dataset.id === id);
    const out = [];
    const walk = (e) => { if (e.dataset.part === "in-group") out.push([e.textContent, e.title]); e.children.forEach(walk); };
    walk(row);
    return out;
  };
  assert.deepEqual(els["tree"].children.map((r) => r.dataset.id), ["a", "b"], "the members stay where they are; no row for the group");
  assert.deepEqual(marks("a"), [["in group", "shown in g1"]]);
  assert.deepEqual(marks("b"), []);
  off();
  vm.dispose();
  assert.match(src.match(/var PARTS = \[[^\]]*\]/)[0], /"in-group"/, "the part is declared");
});
