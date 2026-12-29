import { test } from "node:test";
import assert from "node:assert/strict";
import { decodeDrag, dropPlan, encodeDrag, layoutAround } from "../src/bundles/files/drag.js";
import { TreeVM } from "../src/bundles/files/tree_vm.js";
import { FilesVM } from "../src/bundles/files/files_vm.js";
import { WatchHub } from "../src/bundles/files/file_bridge.js";
import { DROP_SLOT, dropSteps, modelOf, stateOf } from "../src/bundles/canvas/canvas_state.js";
import { FakeBridge, settle } from "./fake_bridge.js";

// A DRAG FROM THE FILE TREE ONTO THE CANVAS (#134, #135), from the marked rows to what the canvas
// does: the tree's view-model gives the items, the drag carries them as text, the canvas lays them
// out round the drop point and takes one step for each. No DOM and no drag event: the browser's own
// part is E90's.

/** A canvas with its box off the page's corner, zoomed and panned. */
const RECT = { left: 300, top: 40, width: 1000, height: 600 };
const VIEW = { z: 0.5, ox: 60, oy: -20 };
/** The screen point of world point (x, y) there. */
const onScreen = (x, y) => [RECT.left + VIEW.ox + x * VIEW.z, RECT.top + VIEW.oy + y * VIEW.z];

const RECORDS = { terminal: { handler_module: "exec" }, file: { handler_module: "file", bridge: "files" } };

/** The canvas's cells: three hidden agents of their own sizes, and one that shows. */
const CELLS = [
  { id: "a1", place: { x: 0, y: 0, w: 300, h: 200, hidden: true } },
  { id: "a2", place: { x: 0, y: 0, w: 480, h: 320, hidden: true } },
  { id: "a3", place: { x: 0, y: 0, w: 480, h: 320, hidden: true } },
  { id: "b1", place: { x: 900, y: 900, w: 200, h: 100 } },
];
const canvas = () => modelOf(stateOf({ cells: CELLS, order: CELLS.map((c) => c.id) }, "c"), null);

/** The file tree of a project (src/one.ts, docs/a.md, notes.md) on that canvas, its agents listed. */
async function tree() {
  const b = new FakeBridge();
  b.put("src/one.ts", "x\n");
  b.put("docs/a.md", "y\n");
  b.put("notes.md", "z\n");
  const place = (id) => CELLS.find((c) => c.id === id).place;
  const files = new FilesVM({
    hostRecords: () => CELLS.map((c) => ({ id: c.id, parent_id: "c", handler_module: "exec_bridge.tools" })),
    reflectParent: async () => ({ id: "c", tree: { id: "c", children: [] } }),
    cellsFor: (id) => [id],
    isHidden: (id) => place(id).hidden === true,
    viewed: () => null,
    fresh: () => false,
    freshIds: () => [],
    mac: false,
  });
  const vm = new TreeVM({ bridge: b, hub: new WatchHub(b, b.subscribe), selfId: "t", persist: () => {}, publish: () => {}, files });
  files.ensureRoster();
  await vm.start({});
  await settle();
  return vm;
}

const PLAIN = { shift: false, focusClick: false };
const CTRL = { shift: false, focusClick: true };
const SHIFT = { shift: true, focusClick: false };
/** A click on the row of agent `id`, of path `p`. */
const clickAgent = (vm, id, mods) => vm.click({ key: `agent:${id}`, path: null, agent: id }, "row", mods);
const clickPath = (vm, p, mods) => vm.click({ key: p, path: p, agent: undefined }, "row", mods);

/** The steps the canvas takes when the drag that starts on row `key` is dropped at world point (x, y). */
function dropped(vm, key, [x, y], m = canvas()) {
  vm.dragStart(key);
  const got = decodeDrag(encodeDrag(vm.dragItems()));
  assert.equal(got.error, undefined);
  return dropSteps(m, dropPlan(got.items, ...onScreen(x, y), RECT, VIEW, DROP_SLOT), RECORDS);
}

/** Whether two slots at `a` and `b` share a point. */
const overlap = (a, b, slot) => Math.abs(a.x - b.x) < slot.width && Math.abs(a.y - b.y) < slot.height;

// ─── where the items land ───────────────────────────────────────────────────

test("one item is centred on the drop point; several stand in a grid centred on it, and no two overlap (#134)", () => {
  const slot = { width: 100, height: 60 };
  assert.deepEqual(layoutAround({ x: 0, y: 0 }, 0, slot), []);
  assert.deepEqual(layoutAround({ x: 500, y: 300 }, 1, slot), [{ x: 450, y: 270 }]);
  assert.deepEqual(layoutAround({ x: 500, y: 300 }, 4, slot, 20), [
    { x: 390, y: 230 },
    { x: 510, y: 230 },
    { x: 390, y: 310 },
    { x: 510, y: 310 },
  ]);
  for (let n = 2; n <= 10; n++) {
    const spots = layoutAround({ x: 0, y: 0 }, n, slot);
    assert.equal(spots.length, n);
    for (let i = 0; i < n; i++) for (let j = 0; j < i; j++) assert.ok(!overlap(spots[i], spots[j], slot), `${n} items: ${j} and ${i} overlap`);
  }
});

test("a drop lands at its point in the canvas's world, whatever the canvas's box, zoom and pan are", () => {
  const items = [{ kind: "agent", id: "a1" }];
  const slot = { width: 100, height: 60 };
  assert.deepEqual(dropPlan(items, ...onScreen(500, 300), RECT, VIEW, slot), [{ item: items[0], x: 450, y: 270 }]);
  assert.deepEqual(dropPlan(items, 500, 300, { left: 0, top: 0 }, { z: 1, ox: 0, oy: 0 }, slot), [{ item: items[0], x: 450, y: 270 }]);
});

// ─── what the drag carries ──────────────────────────────────────────────────

test("a drag's items come back from its text as they went in; a payload with one bad item is refused whole", () => {
  const items = [{ kind: "agent", id: "a1" }, { kind: "file", path: "src/one.ts" }, { kind: "dir", path: "" }];
  assert.deepEqual(decodeDrag(encodeDrag(items)), { items });
  assert.match(decodeDrag("a1").error, /not JSON/);
  assert.match(decodeDrag("{}").error, /no items/);
  for (const bad of [null, { kind: "agent" }, { kind: "agent", id: "" }, { kind: "file" }, { kind: "link", path: "x" }]) {
    const got = decodeDrag(encodeDrag([items[0], bad]));
    assert.equal(got.items, undefined, JSON.stringify(bad));
    assert.match(got.error, /not a file tree item/);
  }
});

// ─── agents (#134) ──────────────────────────────────────────────────────────

test("one hidden agent dragged onto the canvas is shown at the drop point, as the cell it was", async () => {
  const vm = await tree();
  assert.deepEqual(dropped(vm, "agent:a1", [1000, 800]), [
    { kind: "move", id: "a1", show: true, box: { x: 1000 - DROP_SLOT.width / 2, y: 800 - DROP_SLOT.height / 2, w: 300, h: 200 } },
  ]);
  vm.dispose();
});

test("several agents marked together are dragged at once: each is moved, only a hidden one is shown, none is made anew", async () => {
  const vm = await tree();
  clickAgent(vm, "a1", PLAIN);
  clickAgent(vm, "a2", CTRL);
  clickAgent(vm, "b1", CTRL);
  // the drag starts on one of the marked rows and takes them all
  const steps = dropped(vm, "agent:a2", [0, 0]);
  assert.deepEqual(steps.map((s) => [s.kind, s.id, s.show]), [["move", "a1", true], ["move", "a2", true], ["move", "b1", false]]);
  assert.deepEqual(steps.map((s) => [s.box.w, s.box.h]), [[300, 200], [480, 320], [200, 100]], "each keeps its own size");
  for (const [i, j] of [[0, 1], [0, 2], [1, 2]]) assert.ok(!overlap(steps[i].box, steps[j].box, DROP_SLOT), `${steps[i].id} and ${steps[j].id} overlap`);
  // from a row that is not marked, that row alone
  assert.deepEqual(dropped(vm, "agent:a3", [0, 0]).map((s) => s.id), ["a3"]);
  vm.dispose();
});

test("Shift marks every agent row from the first click to this one, and the drag takes them all", async () => {
  const vm = await tree();
  clickAgent(vm, "a1", PLAIN);
  clickAgent(vm, "a3", SHIFT);
  assert.deepEqual(vm.marks.value, ["agent:a1", "agent:a2", "agent:a3"]);
  assert.deepEqual(dropped(vm, "agent:a3", [0, 0]).map((s) => s.id), ["a1", "a2", "a3"]);
  vm.dispose();
});

// ─── files and folders (#135) ───────────────────────────────────────────────

test("a file dragged onto the canvas is made as a file view of its path, a folder as a folder view, each in its slot", async () => {
  const vm = await tree();
  await vm.expand("src");
  const at = { x: 1000 - DROP_SLOT.width / 2, y: 800 - DROP_SLOT.height / 2, w: DROP_SLOT.width, h: DROP_SLOT.height };
  assert.deepEqual(dropped(vm, "src/one.ts", [1000, 800]), [
    { kind: "make", payload: { type: "create", record: { ...RECORDS.file, view: "file", path: "src/one.ts", display_name: "one.ts" }, meta: at } },
  ]);
  assert.deepEqual(dropped(vm, "docs", [1000, 800]), [
    { kind: "make", payload: { type: "create", record: { ...RECORDS.file, view: "folder", path: "docs", display_name: "docs" }, meta: at } },
  ]);
  // the project's own row is the folder the bridge calls `.`
  const [root] = dropped(vm, "", [1000, 800]);
  assert.deepEqual([root.payload.record.view, root.payload.record.path], ["folder", "."]);
  vm.dispose();
});

test("a file, a folder and an agent marked together land side by side in one drop", async () => {
  const vm = await tree();
  clickPath(vm, "docs", PLAIN);
  clickPath(vm, "notes.md", CTRL);
  clickAgent(vm, "a1", CTRL);
  const steps = dropped(vm, "notes.md", [0, 0]);
  assert.deepEqual(steps.map((s) => (s.kind === "make" ? `${s.payload.record.view} ${s.payload.record.path}` : `${s.kind} ${s.id}`)), ["folder docs", "file notes.md", "move a1"]);
  const spots = steps.map((s) => (s.kind === "make" ? s.payload.meta : s.box));
  for (const [i, j] of [[0, 1], [0, 2], [1, 2]]) assert.ok(!overlap(spots[i], spots[j], DROP_SLOT), `items ${i} and ${j} overlap`);
  vm.dispose();
});
