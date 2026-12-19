import { test } from "node:test";
import assert from "node:assert/strict";
import { PopupVM, layout } from "../src/bundles/canvas/action_popup.js";
import { flush } from "./testkit.js";

// THE ACTION POPUP'S VIEW-MODEL (#1100, MVVM): what is typed, the tiles it filters, the one the
// arrows chose, and what a pick or a close tells the page. The tiles' rules are
// `action_popup.test.js`.

const make = (o = {}) => {
  const picked = [];
  const closed = [];
  const vm = new PopupVM({ presets: o.presets, programs: o.programs, onPick: (p) => picked.push(p), onClose: () => closed.push(true) });
  return { vm, picked, closed };
};
const labels = (vm) => vm.tiles.value.map((t) => t.label);
const CLAUDE = { name: "claude", path: "/opt/bin/claude" };

test("typing filters the tiles and chooses the first; an exact kind offers only itself", () => {
  const { vm } = make({});
  assert.deepEqual(labels(vm), ["terminal", "python agent", "mcp connector", "file tree"]);
  vm.sel.value = 2;
  vm.type("t");
  assert.deepEqual(labels(vm), ["terminal"]);
  assert.equal(vm.selected.value, 0);
  vm.type("mcp connector");
  assert.deepEqual(vm.tiles.value.map((t) => t.pick), [{ kind: "mcp" }]);
});

test("the coding agents the finder found land later: tiles added, the chosen one kept", async () => {
  const { vm } = make({ programs: Promise.resolve([CLAUDE]) });
  assert.equal(labels(vm).includes("claude"), false);
  await flush();
  assert.deepEqual(labels(vm).slice(-1), ["claude"]);
  assert.deepEqual(vm.tiles.value.at(-1).pick, { kind: "coding", name: "claude", path: "/opt/bin/claude" });
});

test("the finder answering after the popup is closed changes nothing", async () => {
  let land;
  const { vm } = make({ programs: new Promise((r) => (land = r)) });
  vm.close();
  land([CLAUDE]);
  await flush();
  assert.equal(labels(vm).includes("claude"), false);
});

test("arrows move by grid position; ← → only while the field is empty", () => {
  const { vm } = make({ presets: { coding: [CLAUDE] } });
  const cells = layout([4, 1]);
  assert.equal(vm.arrow("ArrowRight", cells), true);
  assert.equal(vm.selected.value, 1);
  assert.equal(vm.arrow("ArrowDown", cells), true);
  assert.equal(vm.selected.value, 4);
  assert.equal(vm.arrow("ArrowUp", cells), true);
  assert.equal(vm.selected.value, 0, "up from column 0 of row 1 is column 0 of row 0");
  assert.equal(vm.arrow("a", cells), false);
  vm.type("t");
  assert.equal(vm.arrow("ArrowRight", cells), false, "the field has text: the arrow edits it");
  assert.equal(vm.selected.value, 0);
});

test("go picks the chosen tile: the popup is closed first, then the page hears the pick", () => {
  const { vm, picked, closed } = make({});
  vm.arrow("ArrowRight", layout([4]));
  vm.go();
  assert.deepEqual(picked, [{ kind: "bundle", starter: "python_agent" }]);
  assert.deepEqual(closed, [true]);
  assert.equal(vm.done.value, true);
});

test("a close is once; a pick of no tile does nothing", () => {
  const { vm, picked, closed } = make({});
  vm.pick(undefined);
  assert.equal(vm.done.value, false);
  vm.close();
  vm.close();
  assert.deepEqual(closed, [true]);
  assert.deepEqual(picked, []);
});

test("a filter that leaves no tile: go picks nothing", () => {
  const { vm, picked } = make({});
  vm.type("zzz");
  assert.deepEqual(labels(vm), []);
  vm.go();
  assert.deepEqual(picked, []);
});
