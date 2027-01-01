import { test } from "node:test";
import assert from "node:assert/strict";
import {
  BESIDE_MIN_WIDTH,
  DROP_SLOT,
  EMPTY,
  NOTHING,
  NO_PRESETS,
  ZOOM_MAX,
  ZOOM_MIN,
  centreOn,
  closedOf,
  deleted,
  besideCells,
  dropSteps,
  historyStep,
  poppedStep,
  escapes,
  fileRecord,
  fitPicked,
  fullCell,
  guestOf,
  FAR, isNextKey, nextAsker, revealed, headOf,
  heard,
  keyOf,
  layoutCamera,
  listTold,
  dockShown,
  makeOf,
  mcpMake,
  menuAt,
  modelOf,
  moveToOf,
  namedAs,
  openedOf,
  planOf,
  pressedOf,
  presetsOf,
  groupPresetOf,
  remade,
  cellsCame,
  showsItem,
  sideHidden,
  listsLabel,
  sideOverlayOf,
  stateOf,
  stillOpened,
  switchOf,
  titleOf,
  viewOf,
  viewedOf,
  wentWith,
  wheelZoom,
  zoomStep,
} from "../src/bundles/canvas/canvas_state.js";
import { VIEW_MODES } from "../src/bundles/canvas/view_mode.js";
import { navOf } from "../src/bundles/files/files_vm.js";

// THE CANVAS PAGE'S STATE (#923): the logic `canvas.js` binds to the DOM, as pure functions. The state
// space is here (milliseconds); the browser e2e checks one wiring per control.

const PANE = { width: 1000, height: 600 };

const cell = (id, place = {}, more = {}) => ({
  id,
  display_name: "",
  handler_module: "h",
  has_renderer: true,
  delete_lock: false,
  place: { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false, ...place },
  ...more,
});

const model = (cells, o = {}) => ({ ...EMPTY, cells: new Map(cells.map((c) => [c.id, c])), order: cells.map((c) => c.id), ...o });

// ─── the wire ─────────────────────────────────────────────────────

test("a state reply becomes the model; fit's pick is carried over, not read from the reply", () => {
  const s = stateOf({ canvas: "c", display_name: "C", cells: [{ id: "a" }, { id: "b" }], order: ["b"], terminal_renderer: "dom" }, "c");
  const m = modelOf(s, "guest");
  assert.deepEqual([...m.cells.keys()], ["a", "b"]);
  assert.deepEqual(m.order, ["b"]);
  assert.equal(m.terminal, "dom");
  assert.equal(m.picked, "guest");
  assert.equal(modelOf(s, null).picked, null);
  assert.throws(() => stateOf(null, "c"), /answered no state/);
});

test("the presets reply: records only with both a terminal and a file record; a refusal or nothing is null", () => {
  const terminal = { handler_module: "exec" };
  const file = { handler_module: "file" };
  assert.deepEqual(presetsOf({ records: { terminal, file }, sidebar: "side", programs: "find" }), { records: { terminal, file }, sidebar: "side", programs: "find" });
  const group = { handler_module: "view_group.tools", display_name: "group" };
  assert.deepEqual(presetsOf({ records: { terminal, file, group } }), { records: { terminal, file, group } }, "the view group's record rides along");
  assert.deepEqual(presetsOf({ records: { terminal, file, group: "x" } }), { records: { terminal, file } }, "a group that is no record is left out");
  assert.deepEqual(groupPresetOf(presetsOf({ records: { terminal, file, group } })), group);
  assert.equal(groupPresetOf(presetsOf({ records: { terminal, file } })), null);
  assert.equal(groupPresetOf(null), null);
  assert.deepEqual(presetsOf({ records: { terminal } }), {}, "no file record: no records");
  assert.deepEqual(presetsOf({ records: { terminal, file: [] } }), {}, "an array is no record");
  assert.deepEqual(presetsOf({ sidebar: 3, programs: null }), {});
  assert.equal(presetsOf({ error: "denied" }), null);
  assert.equal(presetsOf(null), null);
  assert.equal(presetsOf("x"), null);
});


// ─── the canvas's events ──────────────────────────────────────────

test("frame: a new cell is added at the order's end and drawn; a known one is replaced in place", () => {
  const m = model([cell("a")]);
  const r = heard(m, { type: "frame", cell: { id: "b" } });
  assert.equal(r.draw, true);
  assert.equal(r.remount, null);
  assert.deepEqual(r.model.order, ["a", "b"]);
  assert.ok(r.model.cells.has("b"));
  assert.equal(m.cells.has("b"), false, "the old model is not changed");
  const again = heard(r.model, { type: "frame", cell: { id: "a", display_name: "A" } });
  assert.deepEqual(again.model.order, ["a", "b"], "a known cell keeps its place");
  assert.equal(again.model.cells.get("a").display_name, "A");
});

test("frame: a row that is no cell changes nothing and draws nothing", () => {
  const m = model([cell("a")]);
  for (const bad of [undefined, null, {}, { id: "" }, { id: 3 }]) {
    const r = heard(m, { type: "frame", cell: bad });
    assert.equal(r.model, m);
    assert.equal(r.draw, false);
  }
});

test("redraw: a late renderer makes the frame again; a cell with one, or an agent that is no cell, mounts again in place", () => {
  const m = model([cell("a", {}, { has_renderer: false }), cell("b")]);
  const late = heard(m, { type: "redraw", id: "a" });
  assert.equal(late.draw, true);
  assert.equal(late.remount, null);
  assert.equal(late.model.cells.get("a").has_renderer, true);
  const has = heard(m, { type: "redraw", id: "b" });
  assert.deepEqual([has.draw, has.remount, has.model], [false, "b", m]);
  const guest = heard(m, { type: "redraw", id: "elsewhere" });
  assert.deepEqual([guest.draw, guest.remount], [false, "elsewhere"]);
  const none = heard(m, { type: "redraw" });
  assert.deepEqual([none.draw, none.remount, none.model], [false, null, m]);
});

test("drop: the cell leaves the cells and the order; fit's pick goes only when it was that cell", () => {
  const m = model([cell("a"), cell("b")], { picked: "a" });
  const r = heard(m, { type: "drop", id: "a" });
  assert.equal(r.draw, true);
  assert.deepEqual([...r.model.cells.keys()], ["b"]);
  assert.deepEqual(r.model.order, ["b"]);
  assert.equal(r.model.picked, null);
  assert.equal(heard(m, { type: "drop", id: "b" }).model.picked, "a", "another pick stays");
  assert.equal(heard(m, { type: "drop" }).model, m, "no id: nothing");
});

test("canvas: each field changes only when the event carries it; it is always drawn", () => {
  const m = model([cell("a"), cell("b")], { terminal: "dom" });
  const order = heard(m, { type: "canvas", order: ["b", "a", 3] });
  assert.deepEqual(order.model.order, ["b", "a"]);
  assert.equal(order.model.terminal, "dom");
  assert.equal(order.draw, true);
  assert.equal(heard(m, { type: "canvas", terminal_renderer: "webgl" }).model.terminal, "webgl");
  assert.equal(heard(m, { type: "canvas", terminal_renderer: null }).model.terminal, "dom");
  assert.deepEqual(heard(m, { type: "canvas", order: "nope" }).model.order, ["a", "b"]);
});

test("an event of another type changes nothing", () => {
  const m = model([cell("a")]);
  for (const type of ["state", "", undefined, 3]) {
    const r = heard(m, { type });
    assert.deepEqual([r.model, r.draw, r.remount], [m, false, null]);
  }
});

// ─── fit's pick, delete and Esc ───────────────────────────────────

test("a pick from the list: a new one is kept in every mode and drawn only in fit; the same one changes nothing", () => {
  const m = model([cell("a"), cell("b")]);
  for (const mode of VIEW_MODES) {
    const r = fitPicked(m, "b", mode);
    assert.equal(r.model.picked, "b");
    assert.equal(r.draw, mode === "fit", mode);
  }
  const same = model([cell("a")], { picked: "a" });
  assert.deepEqual(fitPicked(same, "a", "fit"), { model: same, draw: false });
});

test("delete: a locked cell is refused with its toast; a cell is sent and keeps the pick", () => {
  const m = model([cell("a", {}, { delete_lock: true }), cell("b")], { picked: "b" });
  assert.deepEqual(deleted(m, "a", "fit"), { refuse: "✕ a is locked — unlock it to delete" });
  assert.deepEqual(deleted(m, "b", "fit"), { model: m, draw: false }, "a cell's drop event unpicks it, not the delete");
});

test("delete: a picked guest is picked no more, drawn again in fit and, under 768px, col (where it was drawn); an unpicked guest changes nothing", () => {
  const m = model([cell("a")], { picked: "g" });
  for (const mode of VIEW_MODES) {
    const r = deleted(m, "g", mode, true);
    assert.ok(!("refuse" in r));
    assert.equal(r.model.picked, null);
    assert.equal(r.draw, mode !== "spatial", mode);
  }
  // wide, col never drew the guest: nothing to draw again
  assert.equal(deleted(m, "g", "col", false).draw, false);
  assert.deepEqual(deleted(m, "other", "fit"), { model: m, draw: false });
  const unpicked = model([cell("a")]);
  assert.deepEqual(deleted(unpicked, "g", "fit"), { model: unpicked, draw: false }, "nothing picked: nothing to drop");
});

test("col under 768px (#1288): a guest picked is drawn again; a cell picked after a guest is too, a cell after a cell or none is not", () => {
  const cells = [cell("a"), cell("b")];
  assert.equal(fitPicked(model(cells), "g", "col", true).draw, true, "a guest opens as the column");
  assert.equal(fitPicked(model(cells, { picked: "g" }), "a", "col", true).draw, true, "a cell after a guest: the dock comes back");
  assert.equal(fitPicked(model(cells, { picked: "g" }), "h", "col", true).draw, true, "another guest");
  assert.equal(fitPicked(model(cells, { picked: "a" }), "b", "col", true).draw, false);
  assert.equal(fitPicked(model(cells), "g", "spatial", true).draw, false, "spatial draws no pick");
  // wide, col keeps its dock: a pick draws nothing
  assert.equal(fitPicked(model(cells), "g", "col", false).draw, false, "wide: a guest does not open as the column");
});

test("the cell viewed full is a maximized shown one; Esc returns from it except in fit, over the popup or while typing", () => {
  const m = model([cell("hid", { max: true, hidden: true }), cell("a"), cell("full", { max: true })]);
  assert.equal(fullCell(m)?.id, "full");
  assert.equal(escapes(m, "spatial", false, false), "full");
  assert.equal(escapes(m, "col", false, false), "full");
  assert.equal(escapes(m, "fit", false, false), null);
  assert.equal(escapes(m, "spatial", true, false), null);
  assert.equal(escapes(m, "spatial", false, true), null);
  assert.equal(escapes(model([cell("a"), cell("h", { max: true, hidden: true })]), "spatial", false, false), null, "a hidden maximized cell is not full");
});

test("what the page shows: fit's agent, else the cell viewed full, else the canvas", () => {
  const full = model([cell("a", { max: true })]);
  assert.equal(viewedOf(full, "f", "c"), "f");
  assert.equal(viewedOf(full, null, "c"), "a");
  assert.equal(viewedOf(model([cell("a")]), null, "c"), "c");
});

// ─── the frame's head ─────────────────────────────────────────────

test("the head: the name, its id as the tip; what the agent's view says, else its kind; the lock both ways", () => {
  assert.equal(titleOf(cell("a")), "a");
  assert.equal(titleOf(cell("a", {}, { display_name: "Alpha" })), "Alpha");
  const chat = { handler_module: "ai_chat.tools" };
  assert.deepEqual(headOf(cell("a", {}, chat)), { name: "a", tip: "", sub: "Idle", state: "", chat: true, locked: false, lockTitle: "lock (refuse delete)" });
  const said = { state: "asks", label: "asks you · 4 min" };
  assert.deepEqual(headOf(cell("a", {}, { ...chat, display_name: "Alpha", delete_lock: true }), said), { name: "Alpha", tip: "a", sub: "Asks you · 4 min", state: "asks", chat: true, locked: true, lockTitle: "unlock (allow delete)" });
  assert.equal(headOf(cell("a", {}, { handler_module: "exec_bridge.tools" })).sub, "terminal");
});

test("the next question: of the agents that ask, the longest waiting first; after the one at hand the next, then from the first (#1260)", () => {
  const heads = new Map([["a", { state: "asks", since: 30 }], ["b", { state: "working" }], ["c", { state: "asks", since: 10 }], ["d", { state: "asks", since: 20 }]]);
  assert.deepEqual(["b", "c", "d", "a", undefined].map((at) => nextAsker(heads, at)), ["c", "d", "a", "c", "c"]);
  assert.equal(nextAsker(new Map([["b", { state: "done" }]]), "b"), null, "nobody asks");
  const key = (more) => ({ altKey: true, metaKey: false, ctrlKey: false, code: "KeyN", ...more });
  assert.deepEqual([key(), key({ code: "KeyM" }), key({ ctrlKey: true }), key({ altKey: false })].map((e) => isNextKey(e, false)), [true, false, false, false]);
  assert.equal(isNextKey(key(), true), false, "in a terminal the key is the terminal's");
});

test("the camera goes only as far as a cell needs to be seen whole; one larger than the pane shows its start; from far it comes near (#1366)", () => {
  const pane = { width: 1000, height: 700 };
  const at = (x, y, width = 300, height = 200) => ({ x, y, width, height });
  const cam = { z: 1, ox: 0, oy: 0 };
  assert.deepEqual(revealed(at(100, 100), pane, cam), cam, "in view: it stays");
  const right = revealed(at(1200, 100), pane, cam);
  assert.deepEqual([right.z, right.oy, 1200 + 300 + right.ox < 1000, 1200 + right.ox > 600], [1, 0, true, true]);
  const large = revealed(at(0, 2000, 3000, 2000), pane, cam);
  assert.ok(large.oy + 2000 * large.z >= 0 && large.oy + 2000 * large.z < 60, JSON.stringify(large));
  assert.ok(revealed(at(100, 100), pane, { z: 0.2, ox: 0, oy: 0 }).z >= FAR, "a card is no view of it");
});

test("a frame's key: the id for a cell, guest:<id> otherwise; a guest has a renderer and the default place", () => {
  const m = model([cell("a")]);
  assert.equal(keyOf(m, "a"), "a");
  assert.equal(keyOf(m, "g"), "guest:g");
  const g = guestOf("g");
  assert.equal(g.has_renderer, true);
  assert.deepEqual(g.place, { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false });
});

test("a frame is made again when its key changes, its renderer comes or goes, or a name-only frame's name changes", () => {
  const a = cell("a");
  assert.equal(remade(a, "a", a, "a"), false);
  assert.equal(remade(a, "a", a, "guest:a"), true, "a cell became a guest");
  assert.equal(remade(a, "a", { ...a, has_renderer: false }, "a"), true, "the renderer went");
  assert.equal(remade({ ...a, has_renderer: false }, "a", a, "a"), true, "the renderer came");
  const bare = { ...a, has_renderer: false };
  assert.equal(remade(bare, "a", { ...bare, display_name: "A" }, "a"), true, "the name a name-only frame shows");
  assert.equal(remade(a, "a", { ...a, display_name: "A" }, "a"), false, "a renderer draws its own name");
  assert.equal(remade(bare, "a", { ...bare, place: { ...bare.place, x: 9 } }, "a"), false, "a move is drawn in place");
});

// ─── the drawing ──────────────────────────────────────────────────

const ids = (p) => p.frames.map((f) => f.id);

test("fit: the first shown cell alone, sized to the pane, with no hint and no hash", () => {
  const m = model([cell("h", { hidden: true }), cell("a", { max: true, x: 50 }), cell("b")]);
  const p = planOf(m, "fit", PANE);
  assert.deepEqual(ids(p), ["a"]);
  assert.equal(p.fitId, "a");
  assert.equal(p.fullId, "a");
  assert.deepEqual(p.frames[0].rect, { x: 0, y: 0, width: 1000, height: 600 });
  assert.equal(p.fit, true);
  assert.equal(p.fullView, false, "fit is not the full view, even of a maximized cell");
  assert.equal(p.frames[0].full, false);
  assert.equal(p.hash, "");
  assert.equal(p.hint, null);
  assert.equal(p.layout, "free");
});

test("fit: the picked cell; a picked agent that is no cell is drawn as a guest; nothing shown: no frame", () => {
  const m = model([cell("a"), cell("b")], { picked: "b" });
  assert.deepEqual(ids(planOf(m, "fit", PANE)), ["b"]);
  const g = planOf(model([cell("a")], { picked: "g" }), "fit", PANE);
  assert.deepEqual(ids(g), ["g"]);
  assert.equal(g.frames[0].key, "guest:g");
  assert.equal(g.frames[0].cell.has_renderer, true);
  assert.deepEqual(g.frames[0].rect, { x: 0, y: 0, width: 1000, height: 600 });
  const empty = planOf(model([cell("h", { hidden: true })]), "fit", PANE);
  assert.deepEqual(ids(empty), []);
  assert.equal(empty.fitId, null);
  assert.equal(empty.fit, false);
  assert.equal(planOf(model([cell("a")], { picked: "a" }), "spatial", PANE).fitId, null, "a pick shows only in fit");
});

test("spatial: every shown cell at its own place, in the canvas's order; hidden ones are not drawn", () => {
  const m = model([cell("a", { x: 10, y: 20, w: 300, h: 200 }), cell("h", { hidden: true }), cell("b", { x: 500, min: true })], { order: ["b", "a"] });
  const p = planOf(m, "spatial", PANE);
  assert.deepEqual(ids(p), ["b", "a"], "the order first, the rest by id; h hidden");
  assert.deepEqual(p.frames[1].rect, { x: 10, y: 20, width: 300, height: 200 });
  assert.equal(p.frames[0].minimized, true);
  assert.equal(p.frames[1].minimized, false);
  assert.equal(p.fullView, false);
  assert.equal(p.hash, "");
  assert.ok(p.frames.every((f) => f.max === "⤢"));
});

// ─── view groups and the column dock (#1099) ──────────────────────

test("a docked cell has no frame of its own: the group draws it; fit's pick of it is its group", () => {
  const docked = new Map([["a", "g"], ["b", "g"]]);
  const m = model([cell("a"), cell("b"), cell("g"), cell("c")], { docked });
  assert.deepEqual(ids(planOf(m, "spatial", PANE)), ["g", "c"], "the members are not frames");
  assert.equal(planOf({ ...m, picked: "a" }, "fit", PANE).fitId, "g", "fit shows the group of a docked pick");
  assert.equal(planOf({ ...m, picked: "c" }, "fit", PANE).fitId, "c");
  assert.equal(moveToOf(m, "fit", "b", {}).kind, "pick");
  assert.deepEqual(moveToOf(m, "spatial", "b", {}), moveToOf(m, "spatial", "g", {}), "the tree's move to a member goes to its group");
});

test("col is one dock of every shown cell: no frames, the ids in the canvas's order; a cell viewed full is drawn alone", () => {
  const m = model([cell("a"), cell("h", { hidden: true }), cell("b")], { order: ["b", "a", "h"] });
  const p = planOf(m, "col", PANE);
  assert.deepEqual(p.dock, ["b", "a"]);
  assert.deepEqual(p.frames, []);
  assert.equal(planOf(m, "spatial", PANE).dock, null);
  const full = planOf(model([cell("a"), cell("b", { max: true })]), "col", PANE);
  assert.equal(full.dock, null, "viewed full: the one cell alone");
  assert.deepEqual(ids(full), ["b"]);
});

test("col under 768px (#1288): a picked guest opens as the column, drawn as fit draws it; a picked cell or none keeps the dock", () => {
  const m = model([cell("a"), cell("b")], { order: ["b", "a"] });
  const g = planOf({ ...m, picked: "g" }, "col", PANE, true);
  assert.deepEqual(ids(g), ["g"]);
  assert.equal(g.dock, null, "no dock while the guest is the column");
  assert.equal(g.fitId, "g");
  assert.equal(g.fit, true);
  assert.equal(g.layout, "column");
  assert.equal(g.frames[0].key, "guest:g");
  assert.deepEqual(g.frames[0].rect, { x: 0, y: 0, width: 1000, height: 600 });
  assert.equal(g.fullView, false);
  assert.equal(g.hash, "");
  const picked = planOf({ ...m, picked: "a" }, "col", PANE, true);
  assert.deepEqual(picked.dock, ["b", "a"], "a picked cell: the dock, as before");
  assert.equal(picked.fitId, null);
  assert.deepEqual(planOf(m, "col", PANE, true).dock, ["b", "a"], "nothing picked: the dock");
  // wide (a person who chose col on a wide tab): a picked guest leaves the dock as it is
  const wide = planOf({ ...m, picked: "g" }, "col", PANE, false);
  assert.equal(wide.fitId, null, "wide: no guest column");
  assert.deepEqual(wide.dock, ["b", "a"], "wide: the dock stays");
  const docked = new Map([["a", "grp"], ["b", "grp"]]);
  const withGroup = model([cell("a"), cell("b"), cell("grp")], { docked, picked: "a" });
  assert.equal(planOf(withGroup, "col", PANE, true).fitId, null, "a docked member is a cell, never a guest");
  assert.equal(planOf({ ...m, picked: "g" }, "spatial", PANE, true).fitId, null, "spatial draws no guest");
});

test("the head controls a frame shows pressed: minimized, full; each both ways", () => {
  const col = planOf(model([cell("a"), cell("b", { min: true })]), "spatial", PANE);
  assert.deepEqual(col.frames.map((f) => pressedOf(f)), [
    [["min", false], ["max", false]],
    [["min", true], ["max", false]],
  ]);
  const full = planOf(model([cell("a"), cell("b", { max: true })]), "spatial", PANE);
  assert.deepEqual(full.frames.map((f) => [f.id, pressedOf(f)]), [["b", [["min", false], ["max", true]]]]);
  const fit = planOf(model([cell("a", { max: true })]), "fit", PANE);
  assert.deepEqual(pressedOf(fit.frames[0]), [["min", false], ["max", false]], "fit is not the full view");
});

test("full view (spatial or col): the maximized cell alone at its own place; the hint names it; the hash is its id", () => {
  for (const mode of ["spatial", "col"]) {
    const m = model([cell("a"), cell("b c", { max: true, min: true, x: 7 }, { display_name: "Bee" })]);
    const p = planOf(m, mode, PANE);
    assert.deepEqual(ids(p), ["b c"], mode);
    assert.equal(p.fullId, "b c");
    assert.equal(p.fullView, true);
    assert.equal(p.fit, false);
    assert.equal(p.frames[0].full, true);
    assert.equal(p.frames[0].minimized, false, "a full cell is not minimized");
    assert.equal(p.frames[0].max, "⤡");
    assert.equal(p.frames[0].rect.x, 7);
    assert.equal(p.hash, "#b%20c");
    assert.equal(p.hint, "Bee");
  }
});

test("no cell at all: nothing drawn in any mode", () => {
  for (const mode of VIEW_MODES) {
    const p = planOf(EMPTY, mode, PANE);
    assert.deepEqual(ids(p), [], mode);
    assert.equal(p.fullId, null);
    assert.equal(p.hint, null);
  }
});

test("every mode pair: the second mode draws its own frames, and the camera follows the layout change", () => {
  const m = model([cell("a", { x: 3 }), cell("b", { max: true })], { picked: "a" });
  const want = { fit: ["a"], col: ["b"], spatial: ["b"] };
  const start = { z: 2, ox: 30, oy: -40 };
  for (const from of VIEW_MODES) {
    for (const to of VIEW_MODES) {
      // as `draw` does: the first plan's layout change from none, then the second's from the first
      const one = planOf(m, from, PANE);
      const a = layoutCamera(null, one.layout, start, null);
      const two = planOf(m, to, PANE);
      const b = layoutCamera(one.layout, two.layout, a.view, a.before);
      const tag = `${from} → ${to}`;
      assert.deepEqual(two.frames.map((f) => f.id), want[to], tag);
      if (two.layout === "column") assert.equal(b.view.oy, 0, `${tag}: col at its top`);
      if (one.layout === "column" && two.layout === "free") assert.deepEqual(b.view, { ...start }, `${tag}: spatial's camera back`);
      if (one.layout === "free" && two.layout === "free") assert.deepEqual(b.view, start, `${tag}: the camera kept`);
      if (two.layout === "column") assert.deepEqual(b.before, one.layout === "column" ? a.before : start, `${tag}: what spatial held is kept`);
    }
  }
});

test("the switch: the chosen mode is pressed; under 768px it is hidden and col is drawn, the choice kept", () => {
  for (const chosen of VIEW_MODES) {
    const wide = switchOf(chosen, 1200);
    assert.deepEqual(Object.entries(wide.pressed).filter(([, on]) => on).map(([k]) => k), [chosen]);
    assert.equal(wide.hidden, false);
    assert.equal(wide.view, chosen);
    const narrow = switchOf(chosen, 767);
    assert.equal(narrow.hidden, true);
    assert.equal(narrow.view, "col");
    assert.equal(narrow.pressed[chosen], true);
  }
  assert.equal(switchOf("fit", 768).hidden, false, "768px is wide");
});

test("the sidebar shows once mounted, and never under 768px", () => {
  assert.equal(sideHidden(false, 1200), true);
  assert.equal(sideHidden(true, 1200), false);
  assert.equal(sideHidden(true, 500), true);
  assert.equal(sideHidden(false, 500), true);
});

test("under 768px the sidebar opens over the column by its button (#1288), on any pointer", () => {
  // opened under 768px: drawn; not mounted yet: never
  assert.equal(sideHidden(true, 500, true), false);
  assert.equal(sideHidden(false, 500, true), true);
  // wide, it is beside the canvas whatever the button says
  assert.equal(sideHidden(true, 1200, false), false);
  // the button: only under 768px, once mounted; pressed while open
  assert.deepEqual(sideOverlayOf(true, 390, false), { over: true, scrim: false, button: { hidden: false, pressed: false } });
  assert.deepEqual(sideOverlayOf(true, 767, true), { over: true, scrim: true, button: { hidden: false, pressed: true } });
  assert.deepEqual(sideOverlayOf(false, 390, true), { over: true, scrim: false, button: { hidden: true, pressed: true } });
  assert.deepEqual(sideOverlayOf(true, 768, true), { over: false, scrim: false, button: { hidden: true, pressed: false } });
});

test("the lists' button says how many questions are open", () => {
  assert.equal(listsLabel(0), "kernels and agents");
  assert.equal(listsLabel(1), "kernels and agents, 1 open question");
  assert.equal(listsLabel(3), "kernels and agents, 3 open questions");
});

// ─── the camera ───────────────────────────────────────────────────

test("the wheel: 5% a notch, within the bounds, back to 1 exactly near it or across it", () => {
  assert.equal(wheelZoom(2, 1), 2 * 0.95);
  assert.equal(wheelZoom(2, -1), 2 * 1.05);
  assert.equal(wheelZoom(ZOOM_MIN, 1), ZOOM_MIN, "the floor");
  assert.equal(wheelZoom(ZOOM_MAX, -1), ZOOM_MAX, "the ceiling");
  assert.equal(wheelZoom(1, 1), 0.95, "away from 1");
  assert.equal(wheelZoom(1.03, 1), 1, "across 1: 1");
  assert.equal(wheelZoom(0.97, -1), 1, "across 1 upward: 1");
  assert.equal(wheelZoom(1.06, 1), 1, "within 0.02 of 1: 1");
});

test("the zoom animation steps toward its target and lands on it", () => {
  assert.equal(zoomStep(1, 2), 1 + 0.72);
  assert.equal(zoomStep(1.9999, 2), 2, "within 0.0005: the target");
  let z = 1;
  for (let i = 0; i < 20 && z !== 3; i++) z = zoomStep(z, 3);
  assert.equal(z, 3);
});

test("the camera on a layout change: col keeps spatial's camera and starts at its top; leaving col gives it back", () => {
  const spatial = { z: 2, ox: 30, oy: -40 };
  const into = layoutCamera("free", "column", spatial, null);
  assert.deepEqual(into, { view: { z: 2, ox: 30, oy: 0 }, before: spatial, zoom: null });
  const back = layoutCamera("column", "free", { z: 0.9, ox: 1, oy: -500 }, into.before);
  assert.deepEqual(back, { view: spatial, before: null, zoom: 2 });
  assert.deepEqual(layoutCamera("column", "free", { z: 0.9, ox: 1, oy: 2 }, null), { view: { z: 1, ox: 0, oy: 0 }, before: null, zoom: 1 }, "nothing held: the plain camera");
  assert.deepEqual(layoutCamera(null, "column", spatial, null).view.oy, 0, "the first draw in col starts at its top");
  assert.deepEqual(layoutCamera(null, "free", spatial, null), { view: spatial, before: null, zoom: null }, "the first draw free keeps the camera");
  assert.deepEqual(layoutCamera("free", "free", spatial, null), { view: spatial, before: null, zoom: null });
  const held = { z: 3, ox: 0, oy: 0 };
  assert.deepEqual(layoutCamera("column", "column", { z: 1, ox: 0, oy: -9 }, held), { view: { z: 1, ox: 0, oy: -9 }, before: held, zoom: null }, "no change: the column keeps its scroll");
});

test("centring a rect in the pane at a zoom", () => {
  assert.deepEqual(centreOn({ x: 100, y: 50, width: 200, height: 100 }, { width: 1000, height: 600 }, 2), { ox: 500 - 200 * 2, oy: 300 - 100 * 2 });
});

test("the head menu sits at the click, kept 4px inside the window", () => {
  const menu = { width: 100, height: 50 };
  const win = { width: 800, height: 600 };
  assert.deepEqual(menuAt(10, 20, menu, win), { left: 10, top: 20 });
  assert.deepEqual(menuAt(790, 590, menu, win), { left: 696, top: 546 });
  assert.deepEqual(menuAt(-5, -5, menu, win), { left: 0, top: 0 });
});

// ─── the agents list ──────────────────────────────────────────────

test("the list is told what fit shows once, when fit was not picked from it", () => {
  const m = model([cell("a")]);
  assert.deepEqual(listTold(m, "a", true, ""), { selected: "a", told: "a" });
  assert.deepEqual(listTold(m, "a", true, "a"), { selected: null, told: "a" }, "told once");
  assert.deepEqual(listTold(m, "b", true, "a"), { selected: "b", told: "b" }, "a new one is told");
  assert.deepEqual(listTold(m, "", true, ""), { selected: null, told: "" }, "a frame with no id: nothing");
  assert.deepEqual(listTold(model([cell("a")], { picked: "a" }), "a", true, ""), { selected: null, told: "" }, "picked from the list: it knows");
});

test("fit with nothing to show: the list is told once to select its first agent; outside fit, nothing", () => {
  assert.deepEqual(listTold(EMPTY, null, true, ""), { selected: "", told: NOTHING });
  assert.deepEqual(listTold(EMPTY, null, true, NOTHING), { selected: null, told: NOTHING });
  assert.deepEqual(listTold(EMPTY, null, false, ""), { selected: null, told: "" });
});

// #1327: under 768px the page says what its column would show, so the list can start on its first chat
test("under 768px, at the start, the list is told the dock's first cell; told once, and not in a wide tab or another mode", () => {
  const plan = { mode: "col", dock: ["g", "h"] };
  assert.equal(dockShown(plan, true, ""), "g");
  assert.equal(dockShown(plan, true, "g"), null, "the list was told already");
  assert.equal(dockShown(plan, false, ""), null, "a wide tab");
  assert.equal(dockShown({ mode: "col", dock: [] }, true, ""), null, "no cell");
  assert.equal(dockShown({ mode: "col", dock: null }, true, ""), null, "a guest is the column");
  assert.equal(dockShown({ mode: "fit", dock: null }, true, ""), null);
  // told as fit's cell is: once, and never over a pick
  assert.deepEqual(listTold(model([cell("g")]), "g", true, ""), { selected: "g", told: "g" });
  assert.deepEqual(listTold(model([cell("g")], { picked: "x" }), "g", true, ""), { selected: null, told: "" });
});

// ─── revealing an agent ───────────────────────────────────────────

test("moveTo: fit picks the agent; elsewhere the camera centres the drawn cell, shown first when hidden; no cell: nothing", () => {
  const m = model([cell("a", { x: 1, y: 2, w: 3, h: 4 }), cell("h", { hidden: true })]);
  assert.deepEqual(moveToOf(m, "fit", "anything", {}), { kind: "pick", id: "anything" });
  assert.deepEqual(moveToOf(m, "spatial", "nope", {}), { kind: "none" });
  assert.deepEqual(moveToOf(m, "spatial", "a", {}), { kind: "centre", id: "a", show: false, rect: { x: 1, y: 2, width: 3, height: 4 } });
  const drawn = { a: { x: 0, y: 32, width: 400, height: 4 } };
  assert.deepEqual(moveToOf(m, "col", "a", drawn), { kind: "centre", id: "a", show: false, rect: drawn.a });
  assert.equal((moveToOf(m, "spatial", "h", {})).show, true);
});

test("view: a focus or fit is moveTo; otherwise the cell is viewed full, shown when hidden, maximized unless it is", () => {
  const m = model([cell("a"), cell("h", { hidden: true }), cell("x", { max: true })]);
  assert.deepEqual(viewOf(m, "fit", "a", false, {}), { kind: "pick", id: "a" });
  assert.equal(viewOf(m, "spatial", "a", true, {}).kind, "centre");
  assert.deepEqual(viewOf(m, "spatial", "a", false, {}), { kind: "full", id: "a", show: false, max: true });
  assert.deepEqual(viewOf(m, "col", "h", false, {}), { kind: "full", id: "h", show: true, max: true });
  assert.deepEqual(viewOf(m, "spatial", "x", false, {}), { kind: "full", id: "x", show: false, max: false });
  assert.deepEqual(viewOf(m, "spatial", "nope", false, {}), { kind: "none" });
});

// ─── making agents ────────────────────────────────────────────────

const RECORDS = { terminal: { handler_module: "exec", line: "t" }, file: { handler_module: "file", bridge: "b" } };
const AT = { x: 10.4, y: 20.6 };

test("a pick makes its record at the rounded point, its own size; a terminal starts, a coding agent starts its program", () => {
  assert.deepEqual(makeOf({ kind: "terminal" }, AT, RECORDS), { payload: { type: "create", record: RECORDS.terminal, meta: { x: 10, y: 21, w: 480, h: 320 } }, argv: [] });
  const coding = makeOf({ kind: "coding", name: "claude", path: "/bin/claude" }, AT, RECORDS);
  assert.deepEqual(coding, { payload: { type: "create", record: { ...RECORDS.terminal, display_name: "claude", allowed: ["/bin/claude"] }, meta: { x: 10, y: 21, w: 760, h: 480 } }, argv: ["/bin/claude"] });
  assert.deepEqual(makeOf({ kind: "files" }, AT, RECORDS), { payload: { type: "create", record: { ...RECORDS.file, view: "folder", path: ".", display_name: "file tree" }, meta: { x: 10, y: 21, w: 360, h: 560 } }, argv: null });
  assert.deepEqual(makeOf({ kind: "bundle", starter: "py" }, AT, undefined), { payload: { type: "spawn", bundle: "py", meta: { x: 10, y: 21, w: 480, h: 360 } }, argv: null }, "a bundle needs no presets");
  assert.deepEqual(makeOf({ kind: "mcp" }, AT, undefined), { kind: "mcp" });
});

test("a pick that needs the presets' records is refused without them", () => {
  for (const p of [{ kind: "terminal" }, { kind: "files" }, { kind: "coding", name: "c", path: "/c" }]) assert.deepEqual(makeOf(p, AT, undefined), { refuse: NO_PRESETS });
});

test("an MCP connector: no endpoint makes nothing; the endpoint trimmed", () => {
  assert.equal(mcpMake(null), null);
  assert.equal(mcpMake(undefined), null);
  assert.equal(mcpMake("  "), null);
  assert.deepEqual(mcpMake(" http://x "), { type: "add_mcp", url: "http://x" });
});

test("a dropped file or folder: the presets' file record, its view, its path and its name", () => {
  assert.deepEqual(fileRecord({ a: 1 }, "file", "src/x.ts"), { a: 1, view: "file", path: "src/x.ts", display_name: "x.ts" });
  assert.deepEqual(fileRecord({ a: 1 }, "dir", ""), { a: 1, view: "folder", path: ".", display_name: "project" });
});

test("a drop: an agent here moves (shown first when hidden), one elsewhere is said, a file is made in its slot", () => {
  const m = model([cell("a", { w: 300, h: 200 }), cell("h", { hidden: true, w: 10, h: 20 })]);
  const steps = dropSteps(m, [
    { item: { kind: "agent", id: "a" }, x: 5, y: 6 },
    { item: { kind: "agent", id: "h" }, x: 7, y: 8 },
    { item: { kind: "agent", id: "gone" }, x: 0, y: 0 },
    { item: { kind: "file", path: "r.md" }, x: 901.4, y: 2.6 },
  ], RECORDS);
  assert.deepEqual(steps, [
    { kind: "move", id: "a", show: false, box: { x: 5, y: 6, w: 300, h: 200 } },
    { kind: "move", id: "h", show: true, box: { x: 7, y: 8, w: 10, h: 20 } },
    { kind: "say", text: "gone is not on this canvas" },
    { kind: "make", payload: { type: "create", record: fileRecord(RECORDS.file, "file", "r.md"), meta: { x: 901, y: 3, w: DROP_SLOT.width, h: DROP_SLOT.height } } },
  ]);
});

test("a cell made where another lies is put beside it, so neither covers the other whole", () => {
  const cells = new Map();
  const made = [];
  for (let n = 0; n < 12; n++) {
    const p = besideCells(cells, 100.4, 50);
    made.push(p);
    cells.set(`f${n}`, cell(`f${n}`, { x: p.x, y: p.y, hidden: n === 1 }));
  }
  assert.deepEqual(made.slice(0, 3), [{ x: 100, y: 50 }, { x: 132, y: 82 }, { x: 164, y: 114 }]);
  assert.equal(new Set(made.slice(0, 10).map((p) => p.x)).size, 10);
  assert.ok(made.every((p) => p.x <= 100 + 9 * 32), "the row starts again: no cell wanders off");
  assert.deepEqual(besideCells(cells, 900, 50), { x: 900, y: 50 });
});

test("a drop with no presets: agents still move; the first file stops the drop", () => {
  const m = model([cell("a")]);
  const steps = dropSteps(m, [
    { item: { kind: "agent", id: "a" }, x: 1, y: 1 },
    { item: { kind: "dir", path: "src" }, x: 2, y: 2 },
    { item: { kind: "agent", id: "a" }, x: 3, y: 3 },
  ], undefined);
  assert.deepEqual(steps.map((s) => s.kind), ["move", "stop"]);
  assert.deepEqual(steps[1], { kind: "stop", text: NO_PRESETS });
});

// ─── every toggle both ways ───────────────────────────────────────

test("every place flag both ways changes the plan and back", () => {
  for (const mode of ["spatial", "col"]) {
    // col is one dock of the shown cells: a minimized cell is no different there
    const flags = mode === "col" ? (["hidden", "max"]) : (["hidden", "min", "max"]);
    const base = model([cell("a"), cell("b")]);
    const before = planOf(base, mode, PANE);
    for (const f of flags) {
      const on = model([cell("a", { [f]: true }), cell("b")]);
      const off = model([cell("a", { [f]: false }), cell("b")]);
      assert.notDeepEqual(planOf(on, mode, PANE), before, `${mode}: ${f} on`);
      assert.deepEqual(planOf(off, mode, PANE), before, `${mode}: ${f} off again`);
    }
  }
});

test("the agents list asks for a file or folder to open; anything else, or another tab's, is no ask", async () => {
  const { openedItems } = await import("../src/bundles/files/drag.js");
  assert.deepEqual(openedItems({ type: "open_file", path: "notes.md" }, false), [{ kind: "file", path: "notes.md" }]);
  assert.deepEqual(openedItems({ type: "open_dir", path: "docs" }, false), [{ kind: "dir", path: "docs" }]);
  assert.deepEqual(openedItems({ type: "open_file", path: "notes.md" }, true), [], "another tab's list opens nothing here");
  for (const m of [null, {}, { type: "open_file" }, { type: "open_file", path: "" }, { type: "select", id: "a" }, { type: "open_dir", path: 3 }]) {
    assert.deepEqual(openedItems(m, false), [], JSON.stringify(m));
  }
});

test("the view of a file or folder: a cell with its name, whose own reflect names its kind and path", () => {
  const m = model([cell("v", {}, { display_name: "a.md" }), cell("w", {}, { display_name: "a.md" }), cell("p", {}, { display_name: "project" }), cell("x")]);
  assert.deepEqual([namedAs(m, "docs/a.md"), namedAs(m, ""), namedAs(m, "b.md")], [["v", "w"], ["p"], []]);
  const shows = (r) => showsItem(r, { kind: "file", path: "docs/a.md" });
  assert.deepEqual([{ kind: "file", path: "docs/a.md" }, { kind: "file", path: "a.md" }, { kind: "folder", path: "docs/a.md" }, { error: "gone" }, null].map(shows), [true, false, false, false, false]);
  assert.ok(showsItem({ kind: "folder", path: "." }, { kind: "dir", path: "" }));
});

test("a landing with nothing in it asks the canvas for no presets; one with an item does", async () => {
  const { landSteps } = await import("../src/bundles/canvas/canvas_state.js");
  let asked = 0;
  const presets = async () => (asked++, NO_PRESETS);
  assert.deepEqual(await landSteps(EMPTY, [], presets), []);
  assert.equal(asked, 0, "no item, no call");
  await landSteps(EMPTY, [{ item: { kind: "file", path: "a.md" }, x: 0, y: 0 }], presets);
  assert.equal(asked, 1);
});

// #1327: a frame that only leaves the page keeps what its view held; one whose agent went does not
test("a frame goes with its agent only when its cell left the canvas: not on a switch in fit, not a guest", () => {
  const m = model([cell("a"), cell("b", { hidden: true })], { picked: "guest_1" });
  assert.deepEqual([["a", "a"], ["b", "b"], ["guest_1", keyOf(m, "guest_1")], ["went", "went"]].map(([id, key]) => wentWith(m, id, key)), [false, false, false, true]);
});

// ─── a file opened (#1374) ────────────────────────────────────────

const BEFORE = { picked: "chat", camera: { z: 1, ox: 0, oy: 0 } };
const opened = (m, id, path, how = {}) => openedOf(m, id, path, how, { picked: m.picked, camera: { z: 1, ox: 0, oy: 0 } });

// STEP 0 of #1374, the fault as it is without the rule below: under 768px the tree's `moveTo` of a cell does not pick
// (it centres the camera, and col has no camera), and a picked guest alone is the column: a file opened while a team
// chat is shown is not drawn at all.
test("under 768px, without `opened`: a file's view is not drawn while a guest chat is the column", () => {
  const m = model([cell("f")], { picked: "chat" });
  assert.equal(moveToOf(m, "col", "f", {}).kind, "centre", "col does not pick: the pick stays the chat");
  assert.deepEqual(ids(planOf(m, "col", { width: 390, height: 800 }, true)), ["chat"], "the file's view is no frame");
});

test("under 768px an opened file is drawn over the column, which stays under it: the guest chat's frame, or the dock; Back shows the column again", () => {
  const pane = { width: 390, height: 800 };
  const m = opened(model([cell("a"), cell("f")], { picked: "chat" }), "f", "plots/a.png", { beside: true });
  const p = planOf(m, "col", pane, true);
  assert.deepEqual(p.frames.map((f) => [f.id, f.covered]), [["chat", true], ["f", false]], "the chat's frame stays, covered; the file's is the last, on top");
  assert.equal(p.fitId, "chat");
  assert.equal(p.overId, "f");
  assert.equal(p.besideId, null);
  assert.equal(p.dock, null);
  assert.equal(p.fit, true);
  assert.deepEqual(p.frames[1].rect, { x: 0, y: 0, width: 390, height: 800 });
  assert.deepEqual(p.frames[0].key, "guest:chat", "the same frame as before the file: it is not made again");
  const back = planOf(closedOf(m), "col", pane, true);
  assert.deepEqual(back.frames.map((f) => [f.id, f.covered]), [["chat", false]]);
  assert.equal(back.overId, null);
  // a picked cell, whose col is the dock of the cells: the dock stays as it was, less the file's own view
  const cells = opened(model([cell("a"), cell("f", { min: true })], { picked: "a" }), "f", "plots/a.png", { beside: true });
  const d = planOf(cells, "col", pane, true);
  assert.deepEqual([ids(d), d.dock, d.overId, d.fit], [["f"], ["a"], "f", true]);
  assert.equal(d.frames[0].minimized, false);
  assert.deepEqual(planOf(closedOf(cells), "col", pane, true).dock, ["a", "f"], "a view that was a column before is one again");
  // views made or shown for the file (and for the files opened in its place before it) are no columns while it is open,
  // and Back hides them: the column is as it was before the file
  const one = opened(model([cell("a"), cell("f"), cell("g")], { picked: "a" }), "f", "plots/a.png", { beside: true, fresh: true });
  const two = opened(one, "g", "plots/b.png", { beside: true, fresh: true });
  assert.deepEqual(two.opened.showed, ["f", "g"]);
  assert.deepEqual([planOf(two, "col", pane, true).dock, planOf(two, "col", pane, true).overId], [["a"], "g"]);
  const tidy = closedOf(two, true);
  assert.deepEqual(planOf(tidy, "col", pane, true).dock, ["a"]);
  assert.deepEqual([tidy.cells.get("f").place.hidden, tidy.cells.get("g").place.hidden, tidy.cells.get("a").place.hidden], [true, true, false]);
  assert.deepEqual(planOf(closedOf(two), "col", pane, true).dock, ["a", "f", "g"], "not tidied (a wide pane): they stay cells");
  // wide, col chosen: the dock stays, the file's view is one of its cells
  const wide = planOf(cells, "col", PANE, false);
  assert.deepEqual([wide.dock, wide.overId, ids(wide)], [["a", "f"], null, []]);
});

test("fit: a file opened from a chat stands beside it from the breakpoint on, each half of the pane; narrower, over it, in its place", () => {
  const m = opened(model([cell("f")], { picked: "chat" }), "f", "plots/a.png", { beside: true });
  const wide = planOf(m, "fit", { width: BESIDE_MIN_WIDTH, height: 600 });
  assert.deepEqual(ids(wide), ["chat", "f"]);
  assert.equal(wide.fitId, "chat");
  assert.equal(wide.besideId, "f");
  assert.equal(wide.overId, null);
  assert.deepEqual(wide.frames.map((f) => f.rect), [
    { x: 0, y: 0, width: 384, height: 600 },
    { x: 384, y: 0, width: 384, height: 600 },
  ]);
  assert.equal(wide.frames[0].key, "guest:chat");
  assert.deepEqual(wide.frames.map((f) => [f.full, f.minimized, f.covered]), [[false, false, false], [false, false, false]]);
  // an odd width: the two still fill it
  assert.deepEqual(planOf(m, "fit", { width: 1001, height: 600 }).frames.map((f) => [f.rect.x, f.rect.width]), [[0, 500], [500, 501]]);
  // one pixel under the breakpoint (the window was made narrower while the file is open): the file over the chat, the
  // whole pane each, the chat's frame still there under it
  const tight = planOf(m, "fit", { width: BESIDE_MIN_WIDTH - 1, height: 600 });
  assert.deepEqual(tight.frames.map((f) => [f.id, f.covered, f.rect.width]), [["chat", true, BESIDE_MIN_WIDTH - 1], ["f", false, BESIDE_MIN_WIDTH - 1]]);
  assert.deepEqual([tight.fitId, tight.besideId, tight.overId], ["chat", null, "f"]);
  // a chat that is a cell of the canvas stands beside its file the same way
  const own = opened(model([cell("c"), cell("f")], { picked: "c" }), "f", "plots/a.png", { beside: true });
  assert.deepEqual(ids(planOf(own, "fit", PANE)), ["c", "f"]);
  // Back: the chat alone, the whole pane
  assert.deepEqual(planOf(closedOf(m), "fit", PANE).frames.map((f) => [f.id, f.rect.width, f.covered]), [["chat", 1000, false]]);
});

test("fit: a file opened from the file list fills the pane as it did, and Back picks what was shown before", () => {
  const m0 = model([cell("f")], { picked: "chat" });
  const m = { ...opened(m0, "f", "a.md", {}), picked: "f" };
  assert.deepEqual(ids(planOf(m, "fit", PANE)), ["f"]);
  assert.deepEqual([planOf(m, "fit", PANE).besideId, planOf(m, "fit", PANE).overId], [null, null]);
  // a file opened from the list while fit's pick is still the chat (never beside): over it
  assert.deepEqual(planOf(opened(m0, "f", "a.md", {}), "fit", PANE).frames.map((f) => [f.id, f.covered]), [["chat", true], ["f", false]]);
  assert.equal(closedOf(m).picked, "chat");
  assert.equal(closedOf(m).opened, null);
  assert.equal(closedOf(m0), null, "none is open: Back does nothing");
});

test("an opened file keeps what was before it over the next and the previous one; its place among the card's files", () => {
  const m0 = model([cell("f"), cell("g")], { picked: "chat" });
  const among = ["a.png", "b.png", "c.png"];
  const first = openedOf(m0, "f", "a.png", { beside: true, among }, BEFORE);
  assert.deepEqual(first.opened, { id: "f", path: "a.png", beside: true, before: BEFORE, among, at: 0, showed: [] });
  const second = openedOf({ ...first, picked: "elsewhere" }, "g", "b.png", { beside: true, among }, { picked: "elsewhere", camera: null });
  assert.equal(second.opened.before, BEFORE, "the first open's");
  assert.equal(second.opened.at, 1);
  assert.deepEqual(navOf(first.opened, "a.png"), { label: "1 of 3", prev: null, next: "b.png" });
  assert.deepEqual(navOf(second.opened, "b.png"), { label: "2 of 3", prev: "a.png", next: "c.png" });
  assert.equal(navOf(second.opened, "a.png"), null, "another file's preview shows no Back");
  assert.equal(navOf(null, "a.png"), null);
  assert.equal(navOf(second.opened, null), null);
  // a file that is not among the card's, or opened alone: no place, Back only
  const alone = openedOf(m0, "f", "x.md", { among: ["a.png"] }, BEFORE);
  assert.deepEqual(alone.opened.among, ["x.md"]);
  assert.deepEqual(navOf(alone.opened, "x.md"), { label: "", prev: null, next: null });
});

test("an opened file is opened no more once its view is deleted or hidden; a state reply without it too", () => {
  const m = opened(model([cell("f")], { picked: "chat" }), "f", "a.md", { beside: true });
  assert.equal(heard(m, { type: "drop", id: "f" }).model.opened, null);
  assert.equal(heard(m, { type: "frame", cell: { id: "f", place: { hidden: true } } }).model.opened, null);
  assert.equal(heard(m, { type: "frame", cell: { id: "f", place: { x: 5 } } }).model.opened, m.opened);
  assert.equal(heard(m, { type: "drop", id: "other" }).model.opened, m.opened);
  const s = stateOf({ cells: [{ id: "a" }] }, "c");
  assert.equal(modelOf(s, "chat", EMPTY.docked, m.opened).opened, null);
  assert.equal(modelOf(stateOf({ cells: [{ id: "f" }] }, "c"), "chat", EMPTY.docked, m.opened).opened, m.opened);
  assert.equal(stillOpened(new Map(), null), null);
  // a hidden view is not drawn as the opened file
  const hidden = { ...m, cells: new Map([["f", cell("f", { hidden: true })]]) };
  assert.deepEqual(ids(planOf(hidden, "fit", PANE)), ["chat"]);
});

test("one history entry while a file is open: pushed when a file opens, stepped off when the page closed it, and never left dead", () => {
  assert.equal(historyStep(true, false), "push", "a file opened");
  assert.equal(historyStep(true, true), null, "another file opened in its place: the same entry");
  assert.equal(historyStep(false, true), "back", "closed by the button, or a reload on the entry: stepped off it");
  assert.equal(historyStep(false, false), null);
  assert.equal(poppedStep(true, false), "close", "the browser's own Back closes the file");
  assert.equal(poppedStep(false, true), "back", "a step forward onto the entry with no file open: off it again");
  assert.equal(poppedStep(true, true), null);
  assert.equal(poppedStep(false, false), null);
});

test("cellsCame: a cell not shown at the last drawing came; none did in the first one; a frame made again for a cell that was shown is no news", () => {
  const cells = (o) => new Map(Object.entries(o).map(([id, hidden]) => [id, { id, place: { hidden } }]));
  const first = cellsCame(null, cells({ a: false, b: true }));
  assert.deepEqual([[...first.shown], [...first.came]], [["a"], []]);
  const next = cellsCame(first.shown, cells({ a: false, b: false, c: false }));
  assert.deepEqual([...next.came], ["b", "c"], "one shown again, and a new one");
  assert.deepEqual([...cellsCame(next.shown, cells({ a: false, b: false, c: false })).came], []);
});
