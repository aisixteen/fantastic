import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE AGENTS LIST AND VIEW GROUPS (#1099): a group is one row of its own; its members stay where
// they are in the tree and carry the mark "in group" once the canvas says which are docked.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8");
const ctx = vm.createContext({});
vm.runInContext(`${src.replace(/^export function mount/m, "function mount")}\nthis.api = { groupsFrom };`, ctx);
const api = ctx.api;
const plain = (v) => JSON.parse(JSON.stringify(v));

test("the canvas's groups message becomes the marks; anything else is not one", () => {
  assert.deepEqual(plain(api.groupsFrom({ type: "groups", marks: { a: "g1", b: "g1", bad: 3 } })), { a: "g1", b: "g1" });
  assert.deepEqual(plain(api.groupsFrom({ type: "groups", marks: {} })), {});
  assert.equal(api.groupsFrom({ type: "restore", state: {} }), null);
  assert.equal(api.groupsFrom({ type: "groups" }), null);
  assert.equal(api.groupsFrom(null), null);
});

test("a docked member's row carries the mark, under its own part; the group is no nested row", () => {
  assert.match(src, /st\.inGroup\[row\.id\]/);
  assert.match(src, /mark\.dataset\.part = "in-group"/);
  assert.match(src.match(/var PARTS = \[[^\]]*\]/)[0], /"in-group"/, "the part is declared");
});
