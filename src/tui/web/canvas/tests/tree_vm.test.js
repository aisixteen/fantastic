import { test } from "node:test";
import assert from "node:assert/strict";
import { TreeVM } from "../src/bundles/files/tree_vm.js";
import { FilesVM } from "../src/bundles/files/files_vm.js";
import { WatchHub } from "../src/bundles/files/file_bridge.js";
import { FakeBridge, settle } from "./fake_bridge.js";

// THE TREE KEEPS ITS OPEN FOLDERS (#222): the view-model saves which folders are open on the
// cell's record, and a new view-model started from that record opens the same folders.

/** root: src (with deep, one.ts), docs, a.txt */
function disk() {
  const b = new FakeBridge();
  b.put("src/one.ts", "x\n");
  b.put("src/deep/two.ts", "y\n");
  b.put("docs/readme.md", "z\n");
  b.put("a.txt", "a\n");
  return b;
}

function controller(b) {
  const saved = [];
  const ctl = new TreeVM({
    bridge: b,
    hub: new WatchHub(b, b.subscribe),
    selfId: "files1",
    persist: (s) => saved.push(s),
    publish: () => {},
  });
  return { ctl, saved };
}

test("start opens the saved folders and saves the record once, when the restore is done", async () => {
  const b = disk();
  const { ctl, saved } = controller(b);
  await ctl.start({ expanded: ["src", "src/deep"], selected: "src/one.ts" });
  assert.ok(ctl.model.isOpen("src") && ctl.model.isOpen("src/deep"));
  assert.equal(ctl.model.isOpen("docs"), false);
  assert.deepEqual(saved, [{ expanded: ["src", "src/deep"], selected: "src/one.ts" }], "no half-restored record is saved");
  ctl.dispose();
});

test("a saved folder that went away is dropped from the record", async () => {
  const { ctl, saved } = controller(disk());
  await ctl.start({ expanded: ["gone", "src", "gone/deeper"], selected: null });
  assert.deepEqual(saved, [{ expanded: ["src"], selected: null }]);
  ctl.dispose();
});

test("open and close are saved, and a reload from the saved record opens the same folders", async () => {
  const b = disk();
  const first = controller(b);
  await first.ctl.start({});
  await first.ctl.expand("docs");
  await first.ctl.expand("src");
  await first.ctl.expand("src/deep");
  await first.ctl.collapse("docs");
  const last = first.saved[first.saved.length - 1];
  assert.deepEqual(last.expanded, ["src", "src/deep"]);
  first.ctl.dispose();

  const again = controller(b);
  await again.ctl.start(last);
  assert.ok(again.ctl.model.isOpen("src") && again.ctl.model.isOpen("src/deep"));
  assert.equal(again.ctl.model.isOpen("docs"), false, "the closed folder stays closed");
  assert.deepEqual(again.saved, [{ expanded: ["src", "src/deep"], selected: null }]);
  again.ctl.dispose();
});

test("an open folder deleted on disk is saved closed", async () => {
  const b = disk();
  const { ctl, saved } = controller(b);
  await ctl.start({ expanded: ["src", "src/deep"] });
  b.remove("src/deep");
  await settle();
  assert.equal(ctl.model.isOpen("src/deep"), false);
  assert.deepEqual(saved[saved.length - 1].expanded, ["src"]);
  ctl.dispose();
});

// ─── WHAT THE TREE SHOWS, AND ITS COMMANDS (#1100) ──────────────────────

/** the canvas's wiring, faked: one agent cell `a1` and what the page was told */
function page(extra = {}) {
  const told = { views: [], opens: [], deleted: [] };
  const deps = {
    hostRecords: () => [{ id: "a1", parent_id: "canvas_root", handler_module: "ai_chat.tools", display_name: "Chat" }],
    reflectParent: async () => ({ id: "canvas_root", tree: { id: "canvas_root", children: [] } }),
    cellsFor: (id) => (id === "a1" ? ["a1"] : []),
    isHidden: () => false,
    viewed: () => null,
    fresh: () => false,
    freshIds: () => [],
    mac: false,
    view: (id, focus) => told.views.push([id, focus]),
    open: (id) => told.opens.push(id),
    deleteAgent: (id) => told.deleted.push(id),
    ...extra,
  };
  return { files: new FilesVM(deps), told };
}

function shownTree(b = disk()) {
  const { files, told } = page();
  const picked = [];
  const saved = [];
  const vm = new TreeVM({
    bridge: b,
    hub: new WatchHub(b, b.subscribe),
    selfId: "files1",
    persist: (s) => saved.push(s),
    publish: (s) => {
      picked.push(s);
      files.select(s);
    },
    files,
  });
  return { vm, files, told, picked, saved };
}

const keysOf = (rows) => rows.map((r) => r.key);

test("the tree's rows come from the listing: folders first, an opened folder's children below it", async () => {
  const { vm } = shownTree();
  await vm.start({});
  assert.deepEqual(keysOf(vm.views([]).rows), ["", "docs", "src", "a.txt"]);
  await vm.expand("src");
  assert.deepEqual(keysOf(vm.views([]).rows), ["", "docs", "src", "src/deep", "src/one.ts", "a.txt"]);
  vm.setFilter("one");
  assert.deepEqual(keysOf(vm.views([]).rows), ["", "src", "src/one.ts"]);
  vm.dispose();
});

test("the agents' group lists the cells the page holds, with the head's labels", async () => {
  const { vm, files } = shownTree();
  files.ensureRoster();
  await vm.start({});
  await settle();
  const { group } = vm.views([]);
  assert.equal(group.rows.length, 1);
  assert.equal(group.rows[0].key, "agent:a1");
  assert.equal(group.rows[0].agent, "a1");
  assert.equal(vm.shown.value.hostLabel, "◆ host · a1");
  assert.deepEqual(vm.shown.value.badge, { hidden: true, text: "0 new" });
  vm.dispose();
});

test("a plain click marks the row alone and selects it; the page hears the selection", async () => {
  const { vm, files, picked } = shownTree();
  await vm.start({});
  vm.click({ key: "a.txt", path: "a.txt", agent: undefined }, "row", { shift: false, focusClick: false });
  assert.deepEqual(vm.marks.value, ["a.txt"]);
  assert.equal(vm.model.selected, "a.txt");
  assert.deepEqual(picked, [{ path: "a.txt", agent: null }]);
  assert.deepEqual(files.selection.value, { path: "a.txt", agent: null });
  vm.dispose();
});

test("shift marks the range over the rows as shown, ctrl toggles one, neither selects", async () => {
  const { vm, picked } = shownTree();
  await vm.start({});
  vm.click({ key: "docs", path: "docs", agent: undefined }, "row", { shift: false, focusClick: false });
  picked.length = 0;
  vm.click({ key: "a.txt", path: "a.txt", agent: undefined }, "row", { shift: true, focusClick: false });
  assert.deepEqual(vm.marks.value, ["docs", "src", "a.txt"]);
  vm.click({ key: "src", path: "src", agent: undefined }, "row", { shift: false, focusClick: true });
  assert.deepEqual(vm.marks.value, ["docs", "a.txt"]);
  assert.deepEqual(picked, [], "no selection from a range or a toggle");
  vm.dispose();
});

test("a click on a twisty opens the folder; on an agent's row it selects the agent by id", async () => {
  const { vm, files, picked } = shownTree();
  await vm.start({});
  vm.click({ key: "src", path: "src", agent: undefined }, "tw", { shift: false, focusClick: false });
  await settle();
  assert.equal(vm.model.isOpen("src"), true);
  vm.click({ key: "agent:a1", path: null, agent: "a1" }, "row", { shift: false, focusClick: false });
  assert.deepEqual(picked[picked.length - 1], { path: null, agent: "a1" });
  assert.deepEqual(files.selection.value, { path: null, agent: "a1" });
  vm.dispose();
});

test("the go button views the agent's cell, the delete button deletes the agent, a double click activates", async () => {
  const { vm, told } = shownTree();
  await vm.start({});
  const row = { key: "agent:a1", path: null, agent: "a1" };
  vm.click(row, "go", { shift: false, focusClick: false });
  vm.dblClick(row);
  vm.click(row, "del", { shift: false, focusClick: false });
  assert.deepEqual(told.views, [["a1", false], ["a1", false]]);
  assert.deepEqual(told.deleted, ["a1"]);
  vm.dispose();
});

test("a drag takes the marked rows that can be dragged, or the row it starts on", async () => {
  const { vm } = shownTree();
  await vm.start({});
  vm.click({ key: "docs", path: "docs", agent: undefined }, "row", { shift: false, focusClick: false });
  vm.click({ key: "a.txt", path: "a.txt", agent: undefined }, "row", { shift: false, focusClick: true });
  vm.dragStart("a.txt");
  assert.deepEqual(vm.dragItems(), [{ kind: "dir", path: "docs" }, { kind: "file", path: "a.txt" }], "the marks stay when the row is among them");
  vm.dragStart("src");
  assert.deepEqual(vm.dragItems(), [{ kind: "dir", path: "src" }], "else the row alone");
  vm.dispose();
});

test("the keys move the cursor, expand and collapse, select; others are not the tree's", async () => {
  const { vm, picked } = shownTree();
  await vm.start({});
  assert.equal(vm.key("x", false), false);
  assert.equal(vm.key("ArrowDown", false), true);
  assert.equal(vm.model.cursor, "docs");
  assert.equal(vm.key("ArrowRight", false), true);
  await settle();
  assert.equal(vm.model.isOpen("docs"), true);
  vm.key("ArrowLeft", false);
  await settle();
  assert.equal(vm.model.isOpen("docs"), false);
  vm.key("End", false);
  vm.key("Enter", false);
  assert.deepEqual(picked, [{ path: "a.txt", agent: null }]);
  vm.dispose();
});

test("the page draws the trees again on a rev, and reflects the canvas again only when its cells changed", async () => {
  let cells = ["a1"];
  const reflects = [];
  const { files } = page({
    hostRecords: () => cells.map((id) => ({ id, parent_id: "canvas_root" })),
    reflectParent: async () => {
      reflects.push(1);
      return { id: "canvas_root", tree: { id: "canvas_root", children: [] } };
    },
  });
  files.ensureRoster();
  await settle();
  assert.equal(reflects.length, 1);
  const rev = files.rev.value;
  files.renderAll();
  await settle();
  assert.equal(reflects.length, 2, "the first render sees a new set of cells");
  files.renderAll();
  await settle();
  assert.equal(reflects.length, 2, "the same cells: no new reflect");
  cells = ["a1", "a2"];
  files.renderAll();
  await settle();
  assert.equal(reflects.length, 3);
  assert.ok(files.rev.value > rev);
  files.dispose();
});
