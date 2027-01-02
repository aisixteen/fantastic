import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { leaf, members } from "../src/bundles/canvas/dock.js";
import { GROUP, bookWith, columnLeaf, columnsOf, columnsRead, dockedOf, dragOver, dropSteps, isGroup, marksOf, onlyAgent, outSteps, pickTarget, releaseSteps, shownAs, swept } from "../src/bundles/canvas/dock_state.js";

// THE DOCK'S PAGE STATE (#1099): which cells a group hides, where a drop lands and what it does.

const cell = (id, o = {}) => ({ id, display_name: id, handler_module: o.handler_module ?? "", has_renderer: true, delete_lock: false, place: { x: 10, y: 20, w: 300, h: 200, hidden: false, min: false, max: false } });
const cells = (...ids) => new Map(ids.map((id) => [id, id.startsWith("g") ? cell(id, { handler_module: GROUP }) : cell(id)]));
const tabs = (ids, active = 0) => ({ kind: "tabs", active, items: ids.map(leaf) });

test("a press on a cell that lies over another docks nothing until the pointer moved (#1516)", () => {
  const dnd = { over: () => "zone", hit: () => ({ id: "under", zone: "right" }) };
  const at = (clientX, clientY) => ({ clientX, clientY });
  const still = dragOver(at(50, 50), dnd, "a");
  assert.deepEqual([still.over(at(50, 50)), still.hit(at(53, 52))], [null, null], "a click");
  const drag = dragOver(at(50, 50), dnd, "a");
  assert.equal(drag.over(at(60, 50)), "zone");
  assert.deepEqual(drag.hit(at(51, 50)), { id: "under", zone: "right" }, "a drag that came back is a drag");
});

test("a group hides its members' cells; one with a single member left hides none", () => {
  const book = bookWith(new Map(), "g1", tabs(["a", "b"]));
  const docked = dockedOf(book, cells("g1", "a", "b", "c"));
  assert.deepEqual([...docked], [["a", "g1"], ["b", "g1"]]);
  assert.equal(shownAs(docked, "a"), "g1");
  assert.equal(shownAs(docked, "c"), "c");
  assert.deepEqual(marksOf(docked), { a: "g1", b: "g1" });
  assert.deepEqual([...dockedOf(bookWith(new Map(), "g1", leaf("a")), cells("g1", "a"))], [], "one member: no group");
  assert.deepEqual([...dockedOf(book, cells("a", "b"))], [], "no cell of the group: nothing hidden");
  assert.deepEqual([...dockedOf(bookWith(book, "g1", null), cells("g1", "a", "b"))], [], "the group's record gone");
});

test("a member deleted elsewhere is swept out of the layout", () => {
  const book = new Map([["g1", tabs(["a", "b", "c"], 1)], ["g2", leaf("x")]]);
  const out = swept(book, cells("g1", "g2", "a", "c", "x"));
  assert.deepEqual(out, [["g1", tabs(["a", "c"], 0)]]);
  assert.deepEqual(swept(book, new Map()), [], "no cell known yet: nothing swept");
  const gone = swept(new Map([["g1", tabs(["a", "b"])]]), cells("g1"));
  assert.deepEqual(gone, [["g1", null]], "no member left");
});

test("the target under a point: the smallest box holding it, never the dragged one, with its zone", () => {
  const big = { id: "big", rect: { x: 0, y: 0, width: 1000, height: 600 } };
  const small = { id: "small", rect: { x: 100, y: 100, width: 200, height: 100 } };
  assert.deepEqual(pickTarget([big, small], { x: 200, y: 150 }, null), { id: "small", rect: small.rect, zone: "center" });
  assert.equal(pickTarget([big, small], { x: 200, y: 150 }, "small").id, "big");
  assert.equal(pickTarget([big, small], { x: 105, y: 150 }, null).zone, "left");
  assert.equal(pickTarget([big, small], { x: 2000, y: 2000 }, null), null);
  assert.equal(pickTarget([{ id: "z", rect: { x: 0, y: 0, width: 0, height: 5 } }], { x: 0, y: 0 }, null), null);
});

const PRESET = { handler_module: GROUP, display_name: "group" };

test("a first drop of one cell on another makes a group at the target's place; the members are named, not moved", () => {
  const steps = dropSteps(new Map(), cells("a", "b"), "a", "b", "right", PRESET);
  assert.equal(steps.length, 1);
  const [s] = steps;
  assert.equal(s.kind, "create");
  assert.deepEqual(s.payload.record.handler_module, GROUP);
  assert.deepEqual(s.payload.meta, { x: 10, y: 20, w: 300, h: 200 });
  assert.deepEqual(s.layout, { kind: "split", dir: "row", sizes: [0.5, 0.5], items: [leaf("b"), leaf("a")] });
  assert.deepEqual(members(s.layout), ["b", "a"]);
  assert.equal(s.payload.record.layout, s.layout);
  assert.equal(s.payload.type, "create");
  assert.equal(s.payload.record.display_name, "group", "the record is the preset's");
});

test("with no group preset a first drop makes nothing and says why", () => {
  const steps = dropSteps(new Map(), cells("a", "b"), "a", "b", "right", null);
  assert.deepEqual(steps.map((s) => s.kind), ["say"]);
});

test("a drop on a member of a group docks into that group; from another group it leaves that first", () => {
  const docked = dockedOf(new Map([["g1", tabs(["a", "b"])], ["g2", tabs(["x", "y"])]]), cells("g1", "g2", "a", "b", "x", "y", "c"));
  assert.deepEqual(dropSteps(docked, cells("g1", "g2", "a", "b", "x", "y", "c"), "c", "a", "center"), [{ kind: "dock", group: "g1", id: "c", target: "a", zone: "center" }]);
  assert.deepEqual(dropSteps(docked, cells("g1", "g2", "a", "b", "x", "y", "c"), "x", "a", "left"), [
    { kind: "undock", group: "g2", id: "x" },
    { kind: "dock", group: "g1", id: "x", target: "a", zone: "left" },
  ]);
  assert.deepEqual(dropSteps(docked, cells("g1", "g2", "a", "b", "x", "y", "c"), "b", "a", "center"), [{ kind: "dock", group: "g1", id: "b", target: "a", zone: "center" }], "within one group: only the dock");
});

test("a drop on itself, on a stranger, or involving a group cell says why or does nothing", () => {
  assert.deepEqual(dropSteps(new Map(), cells("a"), "a", "a", "center"), []);
  assert.match(dropSteps(new Map(), cells("a"), "a", "zz", "center")[0].text, /zz is not on this canvas/);
  assert.match(dropSteps(new Map(), cells("a", "g1"), "a", "g1", "center")[0].text, /not docked into another/);
  assert.equal(isGroup(cells("g1").get("g1")), true);
  assert.equal(isGroup(undefined), false);
});

test("dragging a member out onto empty canvas: it leaves its group, then its own cell lands at the point", () => {
  const docked = new Map([["a", "g1"]]);
  assert.deepEqual(outSteps(docked, "a", { x: 5, y: 6 }), [{ kind: "undock", group: "g1", id: "a" }, { kind: "land", id: "a", x: 5, y: 6 }]);
  assert.deepEqual(outSteps(docked, "q", { x: 5, y: 6 }), []);
  const items = [{ kind: "agent", id: "a" }, { kind: "agent", id: "q" }, { kind: "file", path: "x" }];
  assert.deepEqual(releaseSteps(docked, items), [{ kind: "undock", group: "g1", id: "a" }]);
  assert.equal(onlyAgent([{ kind: "agent", id: "a" }]), "a");
  assert.equal(onlyAgent(items), null);
  assert.equal(onlyAgent([{ kind: "file", path: "x" }]), null);
});

test("the column view: every shown cell a column of one split row; tabs the browser kept stay; gone cells go; new ones join at the end", () => {
  assert.deepEqual(columnsOf(null, ["a", "b", "c"]), { kind: "split", dir: "col", sizes: [1 / 3, 1 / 3, 1 / 3], items: [leaf("a"), leaf("b"), leaf("c")] });
  assert.deepEqual(columnsOf(null, ["a"]), leaf("a"));
  assert.equal(columnsOf(null, []), null);
  const kept = { kind: "split", dir: "col", sizes: [0.5, 0.5], items: [tabs(["a", "b"], 1), leaf("c")] };
  assert.deepEqual(columnsOf(kept, ["a", "b", "c"]), kept);
  const grown = columnsOf(kept, ["a", "b", "c", "d"]);
  assert.deepEqual(members(grown), ["a", "b", "c", "d"]);
  assert.equal(grown.items[0].kind, "tabs", "the column with tabs stays");
  assert.ok(Math.abs(grown.sizes.reduce((x, y) => x + y, 0) - 1) < 1e-9);
  assert.deepEqual(members(columnsOf(kept, ["c"])), ["c"], "the cells it names that are not shown go");
  assert.deepEqual(columnsOf(tabs(["a", "b"], 1), ["a", "b", "c"]).items.map((n) => n.kind), ["tabs", "leaf"], "a lone tree is the first of them");
  const beside = { kind: "split", dir: "row", sizes: [0.5, 0.5], items: [leaf("a"), leaf("b")] }, more = columnsOf(beside, ["a", "b", "c"]);
  assert.deepEqual([more.dir, more.items[0].dir, more.items[1]], ["col", "row", leaf("c")], "two put side by side stay so, the next comes under them");
});

test("the browser's column tree is read back or is none", () => {
  assert.deepEqual(columnsRead(JSON.stringify(tabs(["a", "b"]))), tabs(["a", "b"]));
  assert.equal(columnsRead("not json"), null);
  assert.equal(columnsRead(""), null);
});

test("the dock's style names no colour of its own: every one is a skin token", () => {
  const css = readFileSync(new URL("../src/bundles/canvas/dock_styles.js", import.meta.url), "utf8").replace(/^\s*\/\/.*$/gm, "").replace(/\(#\d+\)/g, "");
  assert.equal(/#[0-9a-fA-F]{3,8}\b|\brgba?\(|\bhsla?\(/.test(css), false);
  assert.ok(css.includes('tint("color.ink"') && css.includes('tok("color.surface.cell-lit")'));
});

test("a_column_whose_cell_is_deleted_is_taken_down_gone_and_a_hidden_one_is_not", () => {
  // the column view mounts each column with the page's `embed`, whose way out takes `gone`
  const outs = [];
  const embed = (id) => (gone = false) => outs.push([id, gone]);
  let now = cells("a", "b", "c");
  const mount = columnLeaf(embed, () => now);
  const [a, b, c] = ["a", "b", "c"].map((id) => mount(id, {}));
  // `a` deleted (no cell any more), `b` hidden (still a cell): both columns go
  now = new Map([...now].filter(([id]) => id !== "a"));
  now.get("b").place.hidden = true;
  a();
  b();
  // the view leaves col: every column goes, its cell still there
  c();
  assert.deepEqual(outs, [["a", true], ["b", false], ["c", false]], "only the deleted cell's view is taken down gone");
});
