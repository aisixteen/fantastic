import { test } from "node:test";
import assert from "node:assert/strict";
import { CanvasVM, TOAST_MS } from "../src/bundles/canvas/canvas_vm.js";
import { followed } from "../src/bundles/canvas/canvas_state.js";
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

test("the tree's moveTo brings the cell into view in spatial, only as far as needed, and picks it in fit", () => {
  const { vm } = make();
  vm.took(STATE);
  assert.equal(vm.moveTo("b"), null);
  assert.equal(vm.model.value.picked, "b");
  vm.setMode("spatial");
  assert.equal(vm.moveTo("a"), "a");
  assert.deepEqual(vm.camera.value, { z: 1, ox: 14, oy: 4 });
  assert.equal(vm.at.value, "a", "the cell the person is at");
});

test("a scroll of the pane by the browser moves the free canvas's camera, and nothing in another view", () => {
  const { vm } = make();
  vm.took(STATE);
  vm.scrolled(100, 20);
  assert.deepEqual(vm.camera.value, { z: 1, ox: 0, oy: 0 }, "fit");
  vm.setMode("spatial");
  vm.scrolled(100, 20);
  assert.deepEqual(vm.camera.value, { z: 1, ox: -100, oy: -20 });
});

test("the camera follows the browser to a field until its whole cell is seen, when the pane has room for it", () => {
  const pane = { width: 1000, height: 800 }, cam = { z: 1, ox: 0, oy: 0 }, r = { x: 900, y: 40, width: 400, height: 500 };
  assert.deepEqual(followed(r, pane, cam, 150, 0), { z: 1, ox: -324, oy: 0 }, "its right edge too");
  assert.deepEqual(followed({ ...r, width: 1200 }, pane, cam, 150, 0), { z: 1, ox: -150, oy: 0 }, "larger than the pane: as far as the browser went");
  assert.deepEqual(followed(undefined, pane, cam, 150, 0), { z: 1, ox: -150, oy: 0 });
});

test("a hidden cell viewed from the tree is shown full, and the person is at it", () => {
  const { kernel, vm } = make();
  vm.took({ ...STATE, cells: [STATE.cells[0], { ...STATE.cells[1], place: { ...STATE.cells[1].place, hidden: true } }] });
  vm.setMode("spatial");
  vm.view("b", false);
  assert.deepEqual([kernel.sent("c", "show").length, kernel.sent("c", "max").length], [1, 1]);
  kernel.emit("c", { type: "frame", cell: { ...STATE.cells[1], place: { ...STATE.cells[1].place, max: true } } });
  assert.equal(vm.at.value, "b");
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

// #1327: under 768px col draws the cells' dock and fit shows none
test("under 768px the list is told the dock's first cell at the start, once; a pick from the list is not answered", () => {
  const b = bus();
  const { vm } = make({ bus: b, width: 500 });
  vm.took(STATE);
  vm.listReady("side");
  assert.deepEqual(b.posted, [{ topic: "sidebar", msg: { type: "restore", to: "side", state: { selected: vm.plan.value.dock[0] } } }]);
  // the list picks a guest (its first chat): it opens as the column, and the list is told nothing more
  vm.select("guest");
  assert.equal(vm.plan.value.fitId, "guest");
  vm.select(vm.model.value.order[0] ?? "a");
  assert.equal(b.posted.length, 1);
  // a wide tab in col: nothing is told
  const wide = bus();
  const w = make({ bus: wide });
  w.vm.took(STATE);
  w.vm.setMode("col");
  wide.posted.length = 0;
  w.vm.listReady("side");
  assert.deepEqual(wide.posted, []);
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

// ─── a file opened (#1374) ────────────────────────────────────────

/** A canvas whose file views answer their own path, and `open` of a file from a chat or from the list. */
const withFiles = (o = {}) => {
  const b = bus();
  const { kernel, vm } = make({ ...o, bus: b, kernel: fakeKernel({ replies: { reflect: (id) => ({ kind: "file", path: id.slice(5) }), show: { ok: true } } }) });
  vm.took(STATE);
  const came = (path, place = {}) => kernel.emit("c", { type: "frame", cell: { id: `view:${path}`, display_name: path.split("/").pop(), handler_module: "h", has_renderer: true, place } });
  const open = async (path, how) => {
    const p = vm.open({ kind: "file", path }, async (it) => `view:${it.path}`, how);
    await flush();
    came(path);
    return p;
  };
  return { kernel, vm, bus: b, open, came };
};
/** The frames the person sees: one that an opened file is drawn over is still there, unseen. */
const shown = (vm) => vm.plan.value.frames.filter((f) => !f.covered).map((f) => f.id);
const mounted = (vm) => vm.plan.value.frames.map((f) => f.id);

test("a file opened from a chat stands beside the chat in a wide pane; Back shows the chat alone, and fit's pick never moved", async () => {
  const { vm, open } = withFiles();
  vm.select("chat");
  const among = ["plots/a.png", "plots/b.png"];
  await open("plots/a.png", { beside: true, among });
  assert.deepEqual(shown(vm), ["chat", "view:plots/a.png"]);
  assert.equal(vm.model.value.picked, "chat");
  assert.equal(vm.viewed.value, "chat");
  assert.deepEqual([vm.opened.value.path, vm.opened.value.at, vm.opened.value.before.picked], ["plots/a.png", 0, "chat"]);
  // the next file of the card: the same chat beside it, the same Back
  await open("plots/b.png", { beside: true, among });
  assert.deepEqual(shown(vm), ["chat", "view:plots/b.png"]);
  assert.deepEqual([vm.opened.value.at, vm.opened.value.before.picked], [1, "chat"]);
  assert.equal(vm.back(), true);
  assert.deepEqual(shown(vm), ["chat"]);
  assert.equal(vm.opened.value, null);
  assert.equal(vm.back(), false, "none is open");
});

test("the window made narrower while a file is open: the file takes the chat's place; wider again, the chat is beside it", async () => {
  const { vm, open } = withFiles();
  vm.select("chat");
  await open("a.md", { beside: true });
  assert.deepEqual(shown(vm), ["chat", "view:a.md"]);
  vm.resized(900, { width: 600, height: 600 });
  assert.deepEqual(shown(vm), ["view:a.md"], "under the breakpoint of the pane: in place of the chat");
  assert.deepEqual(mounted(vm), ["chat", "view:a.md"], "the chat's frame stays under the file: nothing of it is made again");
  assert.equal(vm.model.value.picked, "chat");
  vm.resized(500, { width: 500, height: 600 });
  assert.equal(vm.shownMode.value, "col");
  assert.deepEqual(shown(vm), ["view:a.md"], "under 768px: the column");
  assert.deepEqual(mounted(vm), ["chat", "view:a.md"]);
  vm.resized(1280, { width: 1000, height: 600 });
  assert.deepEqual(shown(vm), ["chat", "view:a.md"]);
  vm.back();
  assert.deepEqual(shown(vm), ["chat"]);
});

test("under 768px a file opened from a chat is the column and the lists over it close; Back gives the chat back", async () => {
  const { vm, open } = withFiles({ width: 500 });
  vm.select("chat");
  vm.toggleSide();
  await open("a.md", { beside: true });
  assert.deepEqual(shown(vm), ["view:a.md"]);
  assert.equal(vm.sideOpen.value, false);
  vm.back();
  assert.deepEqual(shown(vm), ["chat"]);
});

test("a file opened from the list fills the pane as before; Back picks what was shown and the list selects it again", async () => {
  const { vm, bus: b, open } = withFiles();
  vm.listReady("agents");
  vm.select("chat");
  await open("a.md");
  assert.deepEqual(shown(vm), ["view:a.md"]);
  assert.equal(vm.model.value.picked, "view:a.md");
  await open("b.md");
  assert.equal(vm.opened.value.before.picked, "chat", "what was shown before the first file");
  b.posted.length = 0;
  vm.back();
  assert.deepEqual(shown(vm), ["chat"]);
  assert.deepEqual(b.posted, [{ topic: "sidebar", msg: { type: "restore", to: "agents", state: { selected: "chat" } } }]);
});

test("the person goes elsewhere: a pick in the list, another view mode, the view deleted or hidden end the opened file", async () => {
  const { kernel, vm, open, came } = withFiles();
  vm.select("chat");
  await open("a.md", { beside: true });
  vm.select("b");
  assert.equal(vm.opened.value, null);
  assert.deepEqual(shown(vm), ["b"]);
  await open("a.md", { beside: true });
  vm.setMode("spatial");
  assert.equal(vm.opened.value, null);
  vm.setMode("fit");
  await open("a.md", { beside: true });
  kernel.emit("c", { type: "drop", id: "view:a.md" });
  assert.equal(vm.opened.value, null);
  // in the columns a view hidden by anyone is opened no more, and is shown again when its file is opened
  vm.setMode("col");
  await open("b.md", { beside: true });
  came("b.md", { hidden: true });
  assert.equal(vm.opened.value, null);
  await vm.open({ kind: "file", path: "b.md" }, async () => "never", { beside: true });
  assert.equal(vm.opened.value.path, "b.md");
  assert.ok(kernel.calls.some((c) => c.payload.type === "show" && c.payload.id === "view:b.md"));
});

test("spatial: an opened file is centred as before, and Back gives the camera back", async () => {
  const { vm, came } = withFiles();
  vm.setMode("spatial");
  vm.panTo(-50, -70);
  came("a.md");
  const flashed = await vm.open({ kind: "file", path: "a.md" }, async () => "never", { beside: true });
  assert.equal(flashed, "view:a.md");
  assert.notDeepEqual(vm.camera.value, { z: 1, ox: -50, oy: -70 });
  vm.back();
  assert.deepEqual(vm.camera.value, { z: 1, ox: -50, oy: -70 });
});

test("while a file is open the list is not told that fit shows the file", async () => {
  const { vm, bus: b, open } = withFiles();
  vm.listReady("agents");
  b.posted.length = 0;
  // nothing picked: fit shows the first cell; the file opened from a chat takes its place in a narrow pane
  vm.resized(900, { width: 600, height: 600 });
  await open("a.md", { beside: true });
  assert.deepEqual(shown(vm), ["view:a.md"]);
  assert.deepEqual(b.posted, []);
});

test("a renderer asks to open a path: a file opens beside the chat with its card's files; a folder is shown in the file list, which under 768px opens over the column", async () => {
  const { vm, bus: b, came } = withFiles({ width: 500 });
  vm.listReady("agents");
  vm.select("chat");
  b.posted.length = 0;
  assert.equal(await vm.openPath({ path: "plots/out", dir: true }, async () => "never"), null);
  assert.deepEqual(b.posted, [{ topic: "sidebar", msg: { type: "show_dir", to: "agents", path: "plots/out" } }]);
  assert.equal(vm.sideOpen.value, true);
  assert.equal(vm.opened.value, null, "a folder is no opened file");
  came("plots/a.png");
  await vm.openPath({ path: "plots/a.png", among: ["plots/a.png", "plots/b.png", 7] }, async () => "never");
  assert.deepEqual([vm.opened.value.path, vm.opened.value.beside, vm.opened.value.among], ["plots/a.png", true, ["plots/a.png", "plots/b.png"]]);
  assert.equal(vm.sideOpen.value, false, "the lists close so the file shows");
  // the next file of the card, as the preview's `›` asks for it
  came("plots/b.png");
  await vm.openAmong("plots/b.png", async () => "never");
  assert.deepEqual([vm.opened.value.path, vm.opened.value.at, vm.opened.value.beside], ["plots/b.png", 1, true]);
  vm.back();
  assert.equal(await vm.openAmong("plots/a.png", async () => "never"), null, "no file is open: nothing to go through");
  assert.equal(vm.opened.value, null);
});

test("a path opened with a line: the opened file holds it; the same line asked for again is a new open; the card's next file has none", async () => {
  const { vm, came } = withFiles();
  vm.select("chat");
  came("src/run.py");
  came("notes.md");
  const among = ["src/run.py", "notes.md"];
  await vm.openPath({ path: "src/run.py", among, line: 42 }, async () => "never");
  const first = vm.opened.value;
  assert.deepEqual([first.path, first.line], ["src/run.py", 42]);
  await vm.openPath({ path: "src/run.py", among, line: 42 }, async () => "never");
  assert.equal(vm.opened.value.line, 42);
  assert.notEqual(vm.opened.value, first, "asked for again: its preview is told again");
  await vm.openAmong("notes.md", async () => "never");
  assert.equal("line" in vm.opened.value, false);
  // opened again with no line
  await vm.openPath({ path: "src/run.py", among }, async () => "never");
  assert.equal("line" in vm.opened.value, false);
});

test("wide, a folder shown in the file list opens no overlay: the lists are beside the canvas", async () => {
  const { vm } = withFiles();
  await vm.openPath({ path: "plots", dir: true }, async () => "never");
  assert.equal(vm.sideOpen.value, false);
});

test("the view a card's small pictures are read through: the folder view the canvas has, else one made from the presets and hidden at once", async () => {
  const b = bus();
  const replies = { reflect: (id) => (id === "view:plots" ? { kind: "folder", path: "plots" } : { kind: "file", path: id.slice(5) }), create: { id: "made" }, hide: { ok: true } };
  const { kernel, vm } = make({ bus: b, kernel: fakeKernel({ replies }) });
  vm.took(STATE);
  const presets = async () => ({ records: { file: { handler_module: "file_bridge.tools", bridge: "files" } } });
  const sent = () => kernel.calls.filter((c) => c.payload.type === "create" || c.payload.type === "hide").map((c) => c.payload);
  assert.equal(await vm.readerOf("out", presets), "made");
  assert.deepEqual(sent(), [
    { type: "create", record: { handler_module: "file_bridge.tools", bridge: "files", view: "folder", path: "out", display_name: "out" } },
    { type: "hide", id: "made" },
  ]);
  // a folder view that is here is used as it is: nothing is made, nothing hidden
  kernel.emit("c", { type: "frame", cell: { id: "view:plots", display_name: "plots", handler_module: "h", has_renderer: true, place: {} } });
  assert.equal(await vm.readerOf("plots", presets), "view:plots");
  assert.equal(sent().length, 2);
  // no presets, or a create that is refused: none, and nothing is said
  assert.equal(await vm.readerOf("x", async () => null), null);
  replies.create = { error: "refused" };
  assert.equal(await vm.readerOf("x", presets), null);
  assert.deepEqual(vm.toasts.value, []);
});

test("the agents list is waited for until it says it is ready; after that its id is answered at once", async () => {
  const { vm } = withFiles();
  let got = null;
  void vm.whenList().then((id) => (got = id));
  await flush();
  assert.equal(got, null);
  vm.listReady("agents");
  await flush();
  assert.equal(got, "agents");
  assert.equal(await vm.whenList(), "agents");
});

test("under 768px Back hides the views the opened file showed, so the column's dock is as it was before the file", async () => {
  const { vm, open, kernel } = withFiles({ width: 500 });
  vm.select("a");
  const dock = vm.plan.value.dock;
  const among = ["x/a.png", "x/b.png"];
  await open("x/a.png", { beside: true, among });
  await open("x/b.png", { beside: true, among });
  assert.deepEqual([vm.plan.value.dock, vm.plan.value.overId], [dock, "view:x/b.png"], "the dock under the file is as it was");
  vm.back();
  assert.deepEqual(vm.plan.value.dock, dock);
  assert.deepEqual(kernel.sent("c", "hide").map((p) => p.id), ["view:x/a.png", "view:x/b.png"]);
});

// ONE LEAVES THE CANVAS ALONE (#1515): a file opened in One is hidden for the canvas from the start, however it is left.
const visible = (vm) => [...vm.model.value.cells.values()].filter((c) => !c.place.hidden).map((c) => c.id);

test("a file opened in One never stands on the free canvas: not after Back, a pick in the list, the view switched or its view deleted", async () => {
  const ways = {
    back: ({ vm }) => vm.back(),
    pick: ({ vm }) => vm.select("b"),
    switch: ({ vm }) => vm.setMode("spatial"),
    deleted: ({ kernel }) => kernel.emit("c", { type: "drop", id: "view:b.md" }),
  };
  for (const beside of [true, false]) {
    for (const [way, leave] of Object.entries(ways)) {
      const w = withFiles();
      w.vm.select("chat");
      const before = visible(w.vm);
      await w.open("a.md", { beside });
      await w.open("b.md", { beside });
      assert.ok(shown(w.vm).includes("view:b.md"), `${way}: One shows it`);
      assert.deepEqual(w.kernel.sent("c", "hide").map((p) => p.id), ["view:a.md", "view:b.md"], `${way}: hidden for the canvas while it is open`);
      // the canvas's own word of the hide does not close it here
      if (way !== "deleted") w.came("b.md", { hidden: true });
      assert.equal(w.vm.opened.value?.path, "b.md", way);
      leave(w);
      assert.equal(w.vm.opened.value, null, way);
      assert.deepEqual(visible(w.vm), before, `${way}: the canvas as it was`);
      w.vm.setMode("spatial");
      assert.deepEqual(w.vm.plan.value.frames.map((f) => f.id), before, `${way}: and so in Free`);
      assert.deepEqual(w.kernel.sent("c", "show"), [], `${way}: nothing was shown there`);
      w.vm.setMode("fit");
      assert.ok(!shown(w.vm).some((id) => id.startsWith("view:")), `${way}: One again shows no closed file`);
    }
  }
});

test("a file that stands on the canvas already stays there when it was opened in One too; one hidden there stays hidden", async () => {
  const w = withFiles();
  w.came("a.md");
  w.came("b.md", { hidden: true });
  const before = visible(w.vm);
  w.vm.select("chat");
  for (const path of ["a.md", "b.md"]) {
    await w.vm.open({ kind: "file", path }, async () => "never", { beside: true });
    assert.ok(shown(w.vm).includes(`view:${path}`));
    w.vm.back();
  }
  assert.deepEqual(visible(w.vm), before);
  assert.deepEqual([w.kernel.sent("c", "hide"), w.kernel.sent("c", "show")], [[], []]);
});

test("a file opened in One is closed by Hide; one that another page shows meanwhile stays on the canvas", async () => {
  const w = withFiles();
  w.vm.select("chat");
  const before = visible(w.vm);
  await w.open("a.md", { beside: true });
  w.came("a.md", { hidden: true });
  w.vm.hide("view:a.md");
  assert.equal(w.vm.opened.value, null);
  assert.deepEqual(visible(w.vm), before);
  await w.open("b.md", { beside: true });
  w.came("b.md", { hidden: true });
  w.came("b.md", { hidden: false });
  w.vm.back();
  assert.deepEqual(visible(w.vm), [...before, "view:b.md"]);
  // any other cell is hidden on the canvas
  w.vm.hide("b");
  assert.equal(w.kernel.sent("c", "hide").at(-1).id, "b");
});

test("a state read again while a file is open in One keeps it open", async () => {
  const w = withFiles();
  w.vm.select("chat");
  await w.open("a.md", { beside: true });
  w.vm.took({ ...STATE, cells: [...STATE.cells, { id: "view:a.md", display_name: "a.md", handler_module: "h", has_renderer: true, place: { hidden: true } }], order: [...STATE.order, "view:a.md"] });
  assert.equal(w.vm.opened.value?.path, "a.md");
  assert.ok(shown(w.vm).includes("view:a.md"));
});

test("a file opened in One that another page shows stays on the canvas though an older state says hidden; its ✕ hides it", async () => {
  const cell = (hidden) => ({ id: "view:a.md", display_name: "a.md", handler_module: "h", has_renderer: true, place: { hidden } });
  const older = { ...STATE, cells: [...STATE.cells, cell(true)], order: [...STATE.order, "view:a.md"] };
  for (const close of ["back", "hide"]) {
    const w = withFiles();
    w.vm.select("chat");
    await w.open("a.md", { beside: true });
    w.vm.took(older, [{ type: "frame", cell: cell(false) }]);
    w.vm[close]("view:a.md");
    assert.equal(w.vm.opened.value, null);
    if (close === "back") assert.ok(visible(w.vm).includes("view:a.md"));
    // the first was sent when it was opened
    assert.equal(w.kernel.sent("c", "hide").length, close === "hide" ? 2 : 1, close);
  }
});

// A HIDDEN VIEW OPENED WHILE OLDER NEWS IS STILL ON ITS WAY: the page sent `show`, and a `state` asked for before it, or
// a `frame` of the hide before it, still says hidden.
const HIDDEN = { ...STATE, cells: [...STATE.cells, { id: "view:run.py", display_name: "run.py", handler_module: "h", has_renderer: true, place: { hidden: true } }], order: ["a", "b", "view:run.py"] };
const withHidden = () => {
  const kernel = fakeKernel({ replies: { reflect: (id) => ({ kind: "file", path: id.slice(5) }) } });
  const { vm } = make({ kernel, width: 500 });
  vm.took(HIDDEN);
  const frame = (hidden) => kernel.emit("c", { type: "frame", cell: { ...HIDDEN.cells[2], place: { hidden } } });
  const open = () => vm.openPath({ path: "run.py", among: ["run.py"] }, async () => "never");
  return { kernel, vm, frame, open };
};

test("a state asked for before a file was opened does not close it, whichever answer comes first", async () => {
  for (const showFirst of [false, true]) {
    const { kernel, vm, open } = withHidden();
    vm.reload();
    await open();
    assert.equal(vm.opened.value?.path, "run.py");
    if (showFirst) kernel.resolve("show", { ok: true });
    await flush();
    kernel.resolve("state", HIDDEN);
    await flush();
    assert.equal(vm.opened.value?.path, "run.py", `the show answered ${showFirst ? "before" : "after"} the state`);
    assert.equal(vm.model.value.cells.get("view:run.py").place.hidden, false);
  }
});

test("a frame of the hide before it does not close a file opened again; a hide after it does", async () => {
  const { kernel, vm, frame, open } = withHidden();
  await open();
  frame(true);
  assert.equal(vm.opened.value?.path, "run.py");
  frame(false);
  kernel.resolve("show", { ok: true });
  await flush();
  // hidden by someone else, once the show is done
  frame(true);
  assert.equal(vm.opened.value, null);
});

test("a view the person hides while its show is on its way is hidden; a state asked for after the show is taken as it says", async () => {
  const { kernel, vm, frame, open } = withHidden();
  await open();
  vm.controls.close("view:run.py", false);
  frame(true);
  assert.equal(vm.opened.value, null);
  const b = withHidden();
  await b.open();
  b.kernel.resolve("show", { ok: true });
  await flush();
  b.vm.reload();
  b.kernel.resolve("state", HIDDEN);
  await flush();
  assert.equal(b.vm.opened.value, null);
  assert.equal(kernel.sent("c", "hide").length, 1);
});

test("a refused show holds against no news: the state asked for before it is taken as it says", async () => {
  const { kernel, vm, open } = withHidden();
  vm.reload();
  await open();
  kernel.resolve("show", { error: "refused" });
  await flush();
  kernel.resolve("state", HIDDEN);
  await flush();
  assert.equal(vm.opened.value, null);
  assert.equal(vm.toasts.value.at(-1).text, "✕ refused");
});

// WHAT IS HEARD WHILE A STATE READ IS OUT IS NEWER THAN ITS ANSWER: after a reconnect or dropped events the state is
// asked for again, and an answer made before a hide can come after the hide's own `frame` (#1424).
test("a view hidden, dropped or shown while a state read is out stays so when the older answer comes", async () => {
  const { kernel, vm, frame } = withHidden();
  const place = (hidden) => ({ ...HIDDEN, cells: [...STATE.cells, { ...HIDDEN.cells[2], place: { hidden } }] });
  const isHidden = () => vm.model.value.cells.get("view:run.py")?.place.hidden;
  const older = async (hidden, news) => {
    vm.reload();
    news();
    kernel.resolve("state", place(hidden));
    await flush();
  };
  vm.took(place(false));
  await older(false, () => frame(true));
  assert.equal(isHidden(), true, "hidden meanwhile");
  await older(true, () => frame(false));
  assert.equal(isHidden(), false, "shown meanwhile");
  await older(false, () => kernel.emit("c", { type: "drop", id: "view:run.py" }));
  assert.equal(isHidden(), undefined, "deleted meanwhile");
  // nothing heard since it was asked: the answer is taken as it says
  await older(true, () => {});
  assert.equal(isHidden(), true);
});

test("someone else's hide after the person's show holds, a frame of the hide before it does not, with a state read out", async () => {
  for (const after of [false, true]) {
    const { kernel, vm, frame, open } = withHidden();
    vm.reload();
    await open();
    if (!after) frame(true);
    kernel.resolve("show", { ok: true });
    await flush();
    if (after) frame(true);
    kernel.resolve("state", HIDDEN);
    await flush();
    assert.equal(vm.model.value.cells.get("view:run.py").place.hidden, after);
  }
});
