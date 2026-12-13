import { test } from "node:test";
import assert from "node:assert/strict";
import {
  DROP_SLOT,
  EMPTY,
  NOTHING,
  NO_PRESETS,
  ZOOM_MAX,
  ZOOM_MIN,
  bgOf,
  bgSourceOf,
  centreOn,
  columnCamera,
  deleted,
  dropSteps,
  escapes,
  fileRecord,
  fitPicked,
  fullCell,
  guestOf,
  headOf,
  heard,
  keptBox,
  keyOf,
  layoutCamera,
  listTold,
  makeOf,
  mcpMake,
  menuAt,
  modelOf,
  moveToOf,
  pinnedBox,
  planOf,
  pressedOf,
  presetsOf,
  refitOf,
  remade,
  reordered,
  sideHidden,
  stateOf,
  switchOf,
  titleOf,
  viewOf,
  viewedOf,
  wheelZoom,
  zoomStep,
} from "../src/bundles/canvas/canvas_state.ts";
import type { Cell, Model, Place } from "../src/bundles/canvas/canvas_state.ts";
import { DEFAULT_BG_SOURCE } from "../src/bundles/canvas/default_bg.ts";
import { COLUMN } from "../src/bundles/canvas/layout.ts";
import { SWITCH_H, VIEW_MODES } from "../src/bundles/canvas/view_mode.ts";
import type { ViewMode } from "../src/bundles/canvas/view_mode.ts";

// THE CANVAS PAGE'S STATE (#923): the logic `canvas.ts` binds to the DOM, as pure functions. The state
// space is here (milliseconds); the browser e2e checks one wiring per control.

const PANE = { width: 1000, height: 600 };

const cell = (id: string, place: Partial<Place> = {}, more: Partial<Cell> = {}): Cell => ({
  id,
  display_name: "",
  handler_module: "h",
  has_renderer: true,
  delete_lock: false,
  place: { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false, pin: false, ...place },
  ...more,
});

const model = (cells: Cell[], o: Partial<Model> = {}): Model => ({ ...EMPTY, cells: new Map(cells.map((c) => [c.id, c])), order: cells.map((c) => c.id), ...o });

// ─── the wire ─────────────────────────────────────────────────────

test("a state reply becomes the model; fit's pick is carried over, not read from the reply", () => {
  const s = stateOf({ canvas: "c", display_name: "C", cells: [{ id: "a" }, { id: "b" }], order: ["b"], bg: { source: "x" }, skin: "dark", terminal_renderer: "dom" }, "c");
  const m = modelOf(s, "guest");
  assert.deepEqual([...m.cells.keys()], ["a", "b"]);
  assert.deepEqual(m.order, ["b"]);
  assert.deepEqual(m.bg, { source: "x" });
  assert.equal(m.skin, "dark");
  assert.equal(m.terminal, "dom");
  assert.equal(m.picked, "guest");
  assert.equal(modelOf(s, null).picked, null);
  assert.throws(() => stateOf(null, "c"), /answered no state/);
});

test("the presets reply: records only with both a terminal and a file record; a refusal or nothing is null", () => {
  const terminal = { handler_module: "exec" };
  const file = { handler_module: "file" };
  assert.deepEqual(presetsOf({ records: { terminal, file }, sidebar: "side", programs: "find" }), { records: { terminal, file }, sidebar: "side", programs: "find" });
  assert.deepEqual(presetsOf({ records: { terminal } }), {}, "no file record: no records");
  assert.deepEqual(presetsOf({ records: { terminal, file: [] } }), {}, "an array is no record");
  assert.deepEqual(presetsOf({ sidebar: 3, programs: null }), {});
  assert.equal(presetsOf({ error: "denied" }), null);
  assert.equal(presetsOf(null), null);
  assert.equal(presetsOf("x"), null);
});

test("the background: the stock one when none is set, nothing for an empty source, none under a native backdrop", () => {
  assert.equal(bgSourceOf({ source: null }), DEFAULT_BG_SOURCE);
  assert.equal(bgSourceOf({ source: "" }), "");
  assert.equal(bgSourceOf({ source: "s" }), "s");
  assert.deepEqual(bgOf(true, { source: null }), { background: "drawn", source: DEFAULT_BG_SOURCE });
  assert.deepEqual(bgOf(true, { source: "s" }), { background: "drawn", source: "s" });
  assert.deepEqual(bgOf(false, { source: "s" }), { background: "none", source: "" });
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
  assert.equal(again.model.cells.get("a")!.display_name, "A");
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
  assert.equal(late.model.cells.get("a")!.has_renderer, true);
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
  const m = model([cell("a"), cell("b")], { skin: "dark", terminal: "dom", bg: { source: "x" } });
  const order = heard(m, { type: "canvas", order: ["b", "a", 3] });
  assert.deepEqual(order.model.order, ["b", "a"]);
  assert.equal(order.model.skin, "dark");
  assert.equal(order.model.terminal, "dom");
  assert.deepEqual(order.model.bg, { source: "x" });
  assert.equal(order.draw, true);
  assert.deepEqual(heard(m, { type: "canvas", bg: { source: "y" } }).model.bg, { source: "y" });
  assert.deepEqual(heard(m, { type: "canvas", bg: {} }).model.bg, { source: null }, "a bg with no source: the stock one");
  assert.deepEqual(heard(m, { type: "canvas", bg: null }).model.bg, { source: "x" }, "no bg object: kept");
  assert.deepEqual(heard(m, { type: "canvas", bg: [] }).model.bg, { source: "x" });
  assert.equal(heard(m, { type: "canvas", skin: "light" }).model.skin, "light");
  assert.equal(heard(m, { type: "canvas", skin: null }).model.skin, null, "null clears the skin");
  assert.equal(heard(m, { type: "canvas" }).model.skin, "dark", "no skin field: kept");
  assert.equal(heard(m, { type: "canvas", skin: 3 }).model.skin, "dark");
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

test("delete: a picked guest is picked no more, drawn again only in fit; an unpicked guest changes nothing", () => {
  const m = model([cell("a")], { picked: "g" });
  for (const mode of VIEW_MODES) {
    const r = deleted(m, "g", mode);
    assert.ok(!("refuse" in r));
    assert.equal(r.model.picked, null);
    assert.equal(r.draw, mode === "fit", mode);
  }
  assert.deepEqual(deleted(m, "other", "fit"), { model: m, draw: false });
  const unpicked = model([cell("a")]);
  assert.deepEqual(deleted(unpicked, "g", "fit"), { model: unpicked, draw: false }, "nothing picked: nothing to drop");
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

test("the head: the id alone when there is no name; the name, a dot and the id beside it otherwise; the lock both ways", () => {
  assert.equal(titleOf(cell("a")), "a");
  assert.equal(titleOf(cell("a", {}, { display_name: "Alpha" })), "Alpha");
  assert.deepEqual(headOf(cell("a")), { name: "a", id: null, locked: false, lock: "🔓", lockTitle: "lock (refuse delete)" });
  assert.deepEqual(headOf(cell("a", {}, { display_name: "Alpha", delete_lock: true })), { name: "Alpha · ", id: "a", locked: true, lock: "🔒", lockTitle: "unlock (allow delete)" });
  assert.deepEqual(headOf(cell("a", {}, { display_name: "a" })).id, null, "a name equal to the id shows once");
});

test("a frame's key: the id for a cell, guest:<id> otherwise; a guest has a renderer and the default place", () => {
  const m = model([cell("a")]);
  assert.equal(keyOf(m, "a"), "a");
  assert.equal(keyOf(m, "g"), "guest:g");
  const g = guestOf("g");
  assert.equal(g.has_renderer, true);
  assert.deepEqual(g.place, { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false, pin: false });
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

const ids = (p: ReturnType<typeof planOf>): string[] => p.frames.map((f) => f.id);

test("fit: the first shown cell alone, sized to the pane less the switch, with no hint and no hash", () => {
  const m = model([cell("h", { hidden: true }), cell("a", { max: true, x: 50 }), cell("b")]);
  const p = planOf(m, "fit", PANE);
  assert.deepEqual(ids(p), ["a"]);
  assert.equal(p.fitId, "a");
  assert.equal(p.fullId, "a");
  assert.deepEqual(p.frames[0]!.rect, { x: 0, y: SWITCH_H, width: 1000, height: 600 - SWITCH_H });
  assert.equal(p.fit, true);
  assert.equal(p.fullView, false, "fit is not the full view, even of a maximized cell");
  assert.equal(p.frames[0]!.full, false);
  assert.equal(p.hash, "");
  assert.equal(p.hint, null);
  assert.equal(p.column, false);
  assert.equal(p.layout, "free");
});

test("fit: the picked cell; a picked agent that is no cell is drawn as a guest; nothing shown: no frame", () => {
  const m = model([cell("a"), cell("b")], { picked: "b" });
  assert.deepEqual(ids(planOf(m, "fit", PANE)), ["b"]);
  const g = planOf(model([cell("a")], { picked: "g" }), "fit", PANE);
  assert.deepEqual(ids(g), ["g"]);
  assert.equal(g.frames[0]!.key, "guest:g");
  assert.equal(g.frames[0]!.cell.has_renderer, true);
  assert.deepEqual(g.frames[0]!.rect, { x: 0, y: SWITCH_H, width: 1000, height: 600 - SWITCH_H });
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
  assert.deepEqual(p.frames[1]!.rect, { x: 10, y: 20, width: 300, height: 200 });
  assert.equal(p.frames[0]!.minimized, true);
  assert.equal(p.frames[1]!.minimized, false);
  assert.equal(p.column, false);
  assert.equal(p.pinnedId, null);
  assert.equal(p.columnBottom, 0);
  assert.equal(p.fullView, false);
  assert.equal(p.hash, "");
  assert.ok(p.frames.every((f) => f.max === "⤢"));
});

test("col: the shown cells stacked at the column's x and width; a minimized one is its head alone; the pinned cell is held", () => {
  const m = model([cell("a", { h: 100 }), cell("b", { h: 200, min: true, pin: true }), cell("c", { h: 50, pin: true })]);
  const p = planOf(m, "col", PANE, false);
  assert.equal(p.column, true);
  assert.equal(p.layout, "column");
  assert.deepEqual(p.frames.map((f) => f.rect), [
    { x: COLUMN.x, y: COLUMN.top, width: COLUMN.width, height: 100 },
    { x: COLUMN.x, y: COLUMN.top + 100 + COLUMN.gap, width: COLUMN.width, height: 200 },
    { x: COLUMN.x, y: COLUMN.top + 100 + 2 * COLUMN.gap, width: COLUMN.width, height: 50 },
  ]);
  assert.equal(p.columnBottom, COLUMN.top + 100 + 2 * COLUMN.gap + 50);
  assert.equal(p.pinnedId, "b", "the first pinned cell in order");
  assert.deepEqual(p.frames.map((f) => [f.pinned, f.pinOn]), [[false, false], [true, true], [false, true]]);
  assert.deepEqual(p.frames.map((f) => f.minimized), [false, true, false]);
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
  assert.equal(p.column, false, "the old stacked column is not drawn");
  assert.equal(planOf(m, "spatial", PANE).dock, null);
  const full = planOf(model([cell("a"), cell("b", { max: true })]), "col", PANE);
  assert.equal(full.dock, null, "viewed full: the one cell alone");
  assert.deepEqual(ids(full), ["b"]);
  assert.equal(planOf(m, "col", PANE, false).column, true, "the switch point: false is the old column");
  assert.equal(planOf(m, "col", PANE, false).dock, null);
});

test("the head controls a frame shows pressed: its pin on, minimized, full; each both ways", () => {
  const col = planOf(model([cell("a", { pin: true }), cell("b", { min: true })]), "col", PANE, false);
  assert.deepEqual(col.frames.map((f) => pressedOf(f)), [
    [["pin", true], ["min", false], ["max", false]],
    [["pin", false], ["min", true], ["max", false]],
  ]);
  const full = planOf(model([cell("a"), cell("b", { max: true })]), "spatial", PANE);
  assert.deepEqual(full.frames.map((f) => [f.id, pressedOf(f)]), [["b", [["pin", false], ["min", false], ["max", true]]]]);
  const fit = planOf(model([cell("a", { max: true })]), "fit", PANE);
  assert.deepEqual(pressedOf(fit.frames[0]!), [["pin", false], ["min", false], ["max", false]], "fit is not the full view");
});

test("full view (spatial or col): the maximized cell alone at its own place; the hint names it; the hash is its id", () => {
  for (const mode of ["spatial", "col"] as const) {
    const m = model([cell("a"), cell("b c", { max: true, min: true, pin: true, x: 7 }, { display_name: "Bee" })]);
    const p = planOf(m, mode, PANE);
    assert.deepEqual(ids(p), ["b c"], mode);
    assert.equal(p.fullId, "b c");
    assert.equal(p.column, false, "the column is not drawn behind a full cell");
    assert.equal(p.pinnedId, null);
    assert.equal(p.fullView, true);
    assert.equal(p.fit, false);
    assert.equal(p.frames[0]!.full, true);
    assert.equal(p.frames[0]!.minimized, false, "a full cell is not minimized");
    assert.equal(p.frames[0]!.max, "⤡");
    assert.equal(p.frames[0]!.rect!.x, 7);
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
  const want: Record<ViewMode, string[]> = { fit: ["a"], col: ["b"], spatial: ["b"] };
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

test("a refit: a new mode at the new width draws; fit's frame refits; otherwise nothing", () => {
  assert.equal(refitOf("spatial", "col", false), "draw");
  assert.equal(refitOf("fit", "col", true), "draw");
  assert.equal(refitOf("fit", "fit", true), "fit");
  assert.equal(refitOf("spatial", "spatial", false), "none");
  assert.equal(refitOf(null, "fit", true), "fit", "before the first draw there is no mode to compare");
  assert.equal(refitOf(null, "col", false), "none");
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

test("the column's camera: centred at its zoom, its top at most 0, its bottom kept above the pinned cell", () => {
  const phone = { width: 390, height: 800 };
  const top = columnCamera(phone, 50, false, null, 1000);
  assert.equal(top.z, 390 / COLUMN.width, "a phone-wide pane fills the column");
  assert.equal(top.ox, 390 / 2 - (COLUMN.x + COLUMN.width / 2) * top.z);
  assert.equal(top.oy, 0, "never above its top");
  const low = columnCamera(phone, -99999, false, null, 1000);
  assert.equal(low.oy, 800 - (1000 + COLUMN.gap) * low.z, "its bottom reachable, no further");
  const pinned = columnCamera(phone, -99999, false, 300, 1000);
  assert.equal(pinned.oy, 800 - (300 * pinned.z + 16) - (1000 + COLUMN.gap) * pinned.z, "the pinned cell's height kept free");
  const tall = columnCamera(phone, -99999, false, 5000, 1000);
  assert.equal(tall.oy, 800 - (400 * tall.z + 16) - (1000 + COLUMN.gap) * tall.z, "the pinned cell is half the pane at most");
  assert.equal(columnCamera({ width: 1500, height: 800 }, 0, true, null, 10).z, 1, "a wide pane never scales the column up");
  assert.equal(columnCamera(phone, -10, false, null, 10).oy, 0, "a short column stays at its top");
});

test("the pinned cell's box: full width less 8px a side, on the pane's bottom, at screen scale", () => {
  const b = pinnedBox(200, { width: 400, height: 800 }, { z: 2, ox: 10, oy: 20 });
  assert.deepEqual(b, { scale: 0.5, left: (8 - 10) / 2, top: (800 - 200 - 8 - 20) / 2, width: 384, height: 200 });
  assert.equal(pinnedBox(undefined, { width: 400, height: 800 }, { z: 1, ox: 0, oy: 0 }).height, 320, "not drawn: 320");
  assert.equal(pinnedBox(900, { width: 400, height: 800 }, { z: 1, ox: 0, oy: 0 }).height, 400, "half the pane at most");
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

test("a resize in the column keeps the cell's own x, y, w and takes the new h; elsewhere the box as dragged", () => {
  const place = cell("a", { x: 1, y: 2, w: 3, h: 4 }).place;
  const b = { x: 9, y: 9, w: 99, h: 77 };
  assert.deepEqual(keptBox("column", place, b), { x: 1, y: 2, w: 3, h: 77 });
  assert.deepEqual(keptBox("free", place, b), b);
  assert.deepEqual(keptBox(null, place, b), b);
  assert.deepEqual(keptBox("column", undefined, b), b);
});

test("a column reorder: a new order, or null when the cell lands where it was", () => {
  const m = model([cell("a", { h: 100 }), cell("b", { h: 100 })]);
  const drawn = planOf(m, "col", PANE, false).rects;
  assert.deepEqual(reordered(m, drawn, "b", 0), ["b", "a"]);
  assert.equal(reordered(m, drawn, "b", drawn["b"]!.y), null);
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

// ─── revealing an agent ───────────────────────────────────────────

test("moveTo: fit picks the agent; elsewhere the camera centres the drawn cell, shown first when hidden; no cell: nothing", () => {
  const m = model([cell("a", { x: 1, y: 2, w: 3, h: 4 }), cell("h", { hidden: true })]);
  assert.deepEqual(moveToOf(m, "fit", "anything", {}), { kind: "pick", id: "anything" });
  assert.deepEqual(moveToOf(m, "spatial", "nope", {}), { kind: "none" });
  assert.deepEqual(moveToOf(m, "spatial", "a", {}), { kind: "centre", id: "a", show: false, rect: { x: 1, y: 2, width: 3, height: 4 } });
  const drawn = { a: { x: 0, y: 32, width: 400, height: 4 } };
  assert.deepEqual(moveToOf(m, "col", "a", drawn), { kind: "centre", id: "a", show: false, rect: drawn.a });
  assert.equal((moveToOf(m, "spatial", "h", {}) as { show: boolean }).show, true);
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
  for (const p of [{ kind: "terminal" }, { kind: "files" }, { kind: "coding", name: "c", path: "/c" }] as const) assert.deepEqual(makeOf(p, AT, undefined), { refuse: NO_PRESETS });
});

test("an MCP connector: no endpoint makes nothing; an empty key is none; both trimmed", () => {
  assert.equal(mcpMake(null, null), null);
  assert.equal(mcpMake(undefined, "k"), null);
  assert.equal(mcpMake("  ", "k"), null);
  assert.deepEqual(mcpMake(" http://x ", null), { type: "add_mcp", url: "http://x" });
  assert.deepEqual(mcpMake("http://x", "  "), { type: "add_mcp", url: "http://x" });
  assert.deepEqual(mcpMake("http://x", " k "), { type: "add_mcp", url: "http://x", key: "k" });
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
    { item: { kind: "file", path: "r.md" }, x: 1.4, y: 2.6 },
  ], RECORDS);
  assert.deepEqual(steps, [
    { kind: "move", id: "a", show: false, box: { x: 5, y: 6, w: 300, h: 200 } },
    { kind: "move", id: "h", show: true, box: { x: 7, y: 8, w: 10, h: 20 } },
    { kind: "say", text: "gone is not on this canvas" },
    { kind: "make", payload: { type: "create", record: fileRecord(RECORDS.file, "file", "r.md"), meta: { x: 1, y: 3, w: DROP_SLOT.width, h: DROP_SLOT.height } } },
  ]);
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
  const flags = ["hidden", "min", "max", "pin"] as const;
  for (const mode of ["spatial", "col"] as ViewMode[]) {
    const base = model([cell("a"), cell("b")]);
    const before = planOf(base, mode, PANE, false);
    for (const f of flags) {
      const on = model([cell("a", { [f]: true }), cell("b")]);
      const off = model([cell("a", { [f]: false }), cell("b")]);
      assert.notDeepEqual(planOf(on, mode, PANE, false), before, `${mode}: ${f} on`);
      assert.deepEqual(planOf(off, mode, PANE, false), before, `${mode}: ${f} off again`);
    }
  }
});

test("the agents list's open button asks for a file or folder; anything else, or another tab's, is no ask", async () => {
  const { openedItems } = await import("../src/bundles/files/drag.ts");
  assert.deepEqual(openedItems({ type: "open_file", path: "notes.md" }, false), [{ kind: "file", path: "notes.md" }]);
  assert.deepEqual(openedItems({ type: "open_dir", path: "docs" }, false), [{ kind: "dir", path: "docs" }]);
  assert.deepEqual(openedItems({ type: "open_file", path: "notes.md" }, true), [], "another tab's list opens nothing here");
  for (const m of [null, {}, { type: "open_file" }, { type: "open_file", path: "" }, { type: "select_file", path: "a" }, { type: "open_dir", path: 3 }]) {
    assert.deepEqual(openedItems(m, false), [], JSON.stringify(m));
  }
});

test("a landing with nothing in it asks the canvas for no presets; one with an item does", async () => {
  const { landSteps } = await import("../src/bundles/canvas/canvas_state.ts");
  let asked = 0;
  const presets = async () => (asked++, NO_PRESETS);
  assert.deepEqual(await landSteps(EMPTY, [], presets), []);
  assert.equal(asked, 0, "no item, no call");
  await landSteps(EMPTY, [{ item: { kind: "file", path: "a.md" }, x: 0, y: 0 }], presets);
  assert.equal(asked, 1);
});
