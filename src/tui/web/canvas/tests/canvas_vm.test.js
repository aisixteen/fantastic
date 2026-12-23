import { test } from "node:test";
import assert from "node:assert/strict";
import { CanvasVM, TOAST_MS } from "../src/bundles/canvas/canvas_vm.js";
import { modeKey } from "../src/bundles/canvas/view_mode.js";
import { fakeClock, fakeKernel, flush, memoryStorage } from "./testkit.js";

// THE CANVAS'S VIEW-MODEL (#1100, MVVM): fed by the canvas's `state` reply and its events,
// changed only by commands, its services faked. The rules themselves are `canvas_state.test.js`;
// here is the wiring: what each input changes in the outputs, and what each command sends.

const STATE = {
  canvas: "c",
  display_name: "Main",
  cells: [
    { id: "a", display_name: "A", handler_module: "h", has_renderer: true, place: { x: 10, y: 20, w: 300, h: 200 } },
    { id: "b", display_name: "B", handler_module: "h", has_renderer: true, place: { x: 400, y: 20, w: 300, h: 200 } },
  ],
  order: ["a", "b"],
  terminal_renderer: "dom",
};

const bus = () => {
  const posted = [];
  return { posted, post: (topic, msg) => posted.push({ topic, msg }) };
};

const make = (o = {}) => {
  const kernel = o.kernel ?? fakeKernel();
  const vm = new CanvasVM({ kernel, canvas: "c", storage: o.storage ?? memoryStorage(), clock: o.clock ?? fakeClock(), bus: o.bus ?? null, width: o.width ?? 1280, pane: { width: 1000, height: 600 } });
  return { kernel, vm };
};

test("a state reply is the model and the title; the outputs follow it", () => {
  const { vm } = make();
  vm.took(STATE);
  assert.equal(vm.title.value, "Main");
  assert.deepEqual([...vm.model.value.cells.keys()], ["a", "b"]);
  assert.equal(vm.terminal.value, "dom");
  assert.equal(vm.shownMode.value, "fit");
  assert.equal(vm.plan.value.fitId, "a", "fit shows the first cell");
  assert.equal(vm.viewed.value, "a");
});

test("the canvas's events feed the model; a redraw of a drawn renderer asks for a remount, each time", () => {
  const { kernel, vm } = make();
  vm.took(STATE);
  kernel.emit("c", { type: "drop", id: "a" });
  assert.deepEqual(vm.model.value.order, ["b"]);
  assert.equal(vm.plan.value.fitId, "b");
  kernel.emit("c", { type: "redraw", id: "b" });
  kernel.emit("c", { type: "redraw", id: "b" });
  assert.deepEqual(vm.remount.value, { id: "b", n: 2 });
  kernel.emit("c", { type: "canvas", terminal_renderer: "webgl" });
  assert.equal(vm.terminal.value, "webgl");
  vm.dispose();
  assert.equal(kernel.watching("c"), 0, "dispose closes the watch");
});

test("the mode chosen is kept per canvas and drawn; a narrow tab draws col and keeps the choice", () => {
  const storage = memoryStorage();
  const { vm } = make({ storage });
  vm.took(STATE);
  vm.setMode("spatial");
  assert.equal(storage.getItem(modeKey("c")), "spatial");
  assert.deepEqual([vm.mode.value, vm.shownMode.value, vm.plan.value.layout], ["spatial", "spatial", "free"]);
  vm.setMode("bogus");
  assert.equal(vm.mode.value, "spatial");
  vm.resized(700, { width: 700, height: 600 });
  assert.deepEqual([vm.mode.value, vm.shownMode.value, vm.switchState.value.hidden], ["spatial", "col", true]);
  assert.equal(make({ storage }).vm.mode.value, "spatial", "a reload reads the choice");
});

test("col takes the camera at its top and gives spatial back what it held", () => {
  const { vm } = make();
  vm.took(STATE);
  vm.setMode("spatial");
  vm.panTo(-50, -80);
  vm.setMode("col");
  assert.deepEqual(vm.camera.value, { z: 1, ox: -50, oy: 0 });
  vm.setMode("spatial");
  assert.deepEqual(vm.camera.value, { z: 1, ox: -50, oy: -80 });
});

test("the wheel aims the zoom, and each tick moves the camera toward it about the centre", () => {
  const { vm } = make();
  vm.wheel(100);
  assert.equal(vm.zoomTarget.value, 0.95);
  assert.equal(vm.zoomTick({ x: 500, y: 300 }), true);
  assert.equal(vm.camera.value.z, 0.964);
  let n = 0;
  while (vm.zoomTick({ x: 500, y: 300 })) n++;
  assert.equal(vm.camera.value.z, 0.95);
  assert.equal(n, 3);
});

test("the list picks for fit; a delete of a locked cell is said and not sent", async () => {
  const clock = fakeClock();
  const kernel = fakeKernel({ replies: { delete: { ok: true } } });
  const { vm } = make({ kernel, clock });
  vm.took({ ...STATE, cells: [{ ...STATE.cells[0], delete_lock: true }, STATE.cells[1]] });
  vm.select("b");
  assert.equal(vm.plan.value.fitId, "b");
  vm.remove("a");
  assert.deepEqual(vm.toasts.value.map((t) => t.text), ["✕ a is locked — unlock it to delete"]);
  assert.deepEqual(kernel.sent("c", "delete"), []);
  vm.remove("b");
  assert.deepEqual(kernel.sent("c", "delete"), [{ type: "delete", id: "b" }]);
  clock.tick(TOAST_MS);
  assert.deepEqual(vm.toasts.value, []);
});

test("a refused frame control is said as a toast", async () => {
  const kernel = fakeKernel({ replies: { hide: { error: "no cell x" } } });
  const { vm } = make({ kernel });
  vm.controls.hide("x");
  await flush();
  assert.deepEqual(vm.toasts.value.map((t) => t.text), ["✕ no cell x"]);
});

test("Esc sends the cell viewed full back, not in fit, not while typing", () => {
  const { kernel, vm } = make();
  vm.took({ ...STATE, cells: [{ ...STATE.cells[0], place: { ...STATE.cells[0].place, max: true } }, STATE.cells[1]] });
  assert.equal(vm.escape(false, false), false, "fit: Esc does nothing");
  vm.setMode("spatial");
  assert.equal(vm.escape(false, true), false);
  assert.equal(vm.escape(false, false), true);
  assert.deepEqual(kernel.sent("c", "max"), [{ type: "max", id: "a" }]);
});

test("the tree's moveTo centres the cell in spatial and picks it in fit", () => {
  const { vm } = make();
  vm.took(STATE);
  assert.equal(vm.moveTo("b"), null);
  assert.equal(vm.model.value.picked, "b");
  vm.setMode("spatial");
  assert.equal(vm.moveTo("a"), "a");
  assert.deepEqual(vm.camera.value, { z: 1, ox: 340, oy: 180 });
});

test("a file the list opens: its view made once, shown once its cell is here, and not past a later pick", async () => {
  // a view's own reflect: here each is named by the path it shows
  const { kernel, vm } = make({ kernel: fakeKernel({ replies: { reflect: (id) => ({ kind: "file", path: id.slice(5) }) } }) });
  vm.took(STATE);
  const came = (id, name) => kernel.emit("c", { type: "frame", cell: { id, display_name: name, handler_module: "h", has_renderer: true, place: {} } });
  const made = [];
  const file = (path) => vm.open({ kind: "file", path }, async (it) => (made.push(it.path), `view:${it.path}`));
  // the reply before the canvas's event; asked for twice (a double click)
  await Promise.all([file("d/a.md"), file("d/a.md")]);
  assert.deepEqual([made, vm.plan.value.fitId], [["d/a.md"], "a"]);
  came("view:d/a.md", "a.md");
  assert.equal(vm.plan.value.fitId, "view:d/a.md");
  // the event before the reply
  const b = file("b.md");
  came("view:b.md", "b.md");
  assert.equal(vm.plan.value.fitId, "view:d/a.md", "a cell that comes picks nothing by itself");
  await b;
  assert.equal(vm.plan.value.fitId, "view:b.md");
  // an agent picked while a file opens stays
  const c = file("c.md");
  vm.select("b");
  await c;
  came("view:c.md", "c.md");
  assert.equal(vm.plan.value.fitId, "b");
  // the view the canvas has is shown again; a file of the same name in another folder gets its own
  await file("d/a.md");
  assert.equal(vm.plan.value.fitId, "view:d/a.md");
  await file("e/a.md");
  assert.deepEqual(made, ["d/a.md", "b.md", "c.md", "e/a.md"]);
  // spatial: the camera goes to it and it flashes; a refused create shows nothing
  vm.setMode("spatial");
  assert.equal(await file("b.md"), "view:b.md");
  assert.equal(await vm.open({ kind: "dir", path: "src" }, async () => undefined), null);
});

test("the list is told what fit shows once it is ready, and again when that changes", () => {
  const b = bus();
  const { kernel, vm } = make({ bus: b });
  vm.took(STATE);
  vm.listReady("side");
  kernel.emit("c", { type: "drop", id: "a" });
  assert.deepEqual(b.posted, [
    { topic: "sidebar", msg: { type: "restore", to: "side", state: { selected: "a" } } },
    { topic: "sidebar", msg: { type: "restore", to: "side", state: { selected: "b" } } },
  ]);
});

test("the socket back: the state is asked again and taken", async () => {
  const kernel = fakeKernel({ replies: { state: { ...STATE, display_name: "Again" } } });
  const { vm } = make({ kernel });
  vm.reload();
  await flush();
  assert.equal(vm.title.value, "Again");
});

test("under 768px the lists open over the column; a guest picked closes them and opens as the column (#1288)", () => {
  const { vm } = make({ width: 500 });
  vm.took(STATE);
  assert.equal(vm.narrow.value, true);
  assert.equal(vm.shownMode.value, "col");
  vm.toggleSide();
  assert.equal(vm.sideOpen.value, true, "the button opens the lists");
  vm.select("files");
  assert.equal(vm.plan.value.fitId, "files", "a guest opens as the column");
  assert.equal(vm.sideOpen.value, false, "and the lists close, so it shows");
  // a cell picked: the dock again; the lists stay as the person left them
  vm.toggleSide();
  vm.select("a");
  assert.equal(vm.plan.value.fitId, null, "a cell: the dock");
  assert.equal(vm.sideOpen.value, true);
  // a wider tab closes them, and there the button opens nothing
  vm.resized(1280, { width: 1000, height: 600 });
  assert.equal(vm.sideOpen.value, false);
  vm.toggleSide();
  assert.equal(vm.sideOpen.value, false, "wide: the lists are beside the canvas, no overlay");
});

test("wide, col keeps its dock when a guest is picked (#1288: the column is for under 768px)", () => {
  const { vm } = make({ width: 1280 });
  vm.setMode("col");
  vm.took(STATE);
  assert.equal(vm.shownMode.value, "col");
  vm.select("files");
  assert.equal(vm.plan.value.fitId, null, "no guest column on a wide tab");
  assert.ok(Array.isArray(vm.plan.value.dock), "the dock stays");
});
