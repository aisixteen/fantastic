import { test } from "node:test";
import assert from "node:assert/strict";
import { dropZone, zoneRect, insert, remove, normalize, resize, select, show, members, leaf } from "../src/bundles/canvas/dock.js";

// THE DOCK MODEL (#1099): zones, insert per zone, remove, normalize, resize, select, round trip.

const R = { x: 100, y: 50, width: 400, height: 200 };
const tabs = (ids, active = 0) => ({ kind: "tabs", active, items: ids.map(leaf) });
const row = (items, sizes = items.map(() => 1 / items.length)) => ({ kind: "split", dir: "row", sizes, items });
const col = (items, sizes = items.map(() => 1 / items.length)) => ({ kind: "split", dir: "col", sizes, items });

test("a point is in the centre or in the edge strip it is nearest, and none outside", () => {
  assert.equal(dropZone(R, { x: 300, y: 150 }), "center");
  assert.equal(dropZone(R, { x: 110, y: 150 }), "left");
  assert.equal(dropZone(R, { x: 490, y: 150 }), "right");
  assert.equal(dropZone(R, { x: 300, y: 55 }), "top");
  assert.equal(dropZone(R, { x: 300, y: 245 }), "bottom");
  assert.equal(dropZone(R, { x: 99, y: 150 }), null);
  assert.equal(dropZone(R, { x: 300, y: 251 }), null);
  assert.equal(dropZone({ x: 0, y: 0, width: 0, height: 10 }, { x: 0, y: 0 }), null, "an empty rect has no zone");
  // a corner takes the side it is nearer to
  assert.equal(dropZone(R, { x: 105, y: 52 }), "top");
  assert.equal(dropZone(R, { x: 102, y: 70 }), "left");
});

test("the preview of a zone: the whole rect for a tab, a half for a split", () => {
  assert.deepEqual(zoneRect(R, "center"), R);
  assert.deepEqual(zoneRect(R, "left"), { x: 100, y: 50, width: 200, height: 200 });
  assert.deepEqual(zoneRect(R, "right"), { x: 300, y: 50, width: 200, height: 200 });
  assert.deepEqual(zoneRect(R, "top"), { x: 100, y: 50, width: 400, height: 100 });
  assert.deepEqual(zoneRect(R, "bottom"), { x: 100, y: 150, width: 400, height: 100 });
});

test("insert on a lone leaf: centre is tabs with the new one shown, an edge is a split on that side", () => {
  assert.deepEqual(insert(leaf("a"), "a", "center", "b"), tabs(["a", "b"], 1));
  assert.deepEqual(insert(leaf("a"), "a", "left", "b"), row([leaf("b"), leaf("a")], [0.5, 0.5]));
  assert.deepEqual(insert(leaf("a"), "a", "right", "b"), row([leaf("a"), leaf("b")], [0.5, 0.5]));
  assert.deepEqual(insert(leaf("a"), "a", "top", "b"), col([leaf("b"), leaf("a")], [0.5, 0.5]));
  assert.deepEqual(insert(leaf("a"), "a", "bottom", "b"), col([leaf("a"), leaf("b")], [0.5, 0.5]));
});

test("insert onto itself or onto a stranger changes nothing", () => {
  const t = tabs(["a", "b"]);
  assert.deepEqual(insert(t, "a", "center", "a"), t);
  assert.deepEqual(insert(t, "zz", "left", "c"), t);
});

test("an id already among the target's tabs is selected, never a second tab", () => {
  assert.deepEqual(insert(tabs(["a", "b", "c"], 0), "a", "center", "c"), tabs(["a", "b", "c"], 2));
});

test("a drop on a tab's edge splits that tab's content; on its centre adds a tab after it", () => {
  const t = insert(tabs(["a", "b"], 0), "b", "right", "c");
  assert.deepEqual(t, { kind: "tabs", active: 1, items: [leaf("a"), row([leaf("b"), leaf("c")], [0.5, 0.5])] });
  assert.deepEqual(insert(tabs(["a", "b"], 0), "a", "center", "c"), tabs(["a", "c", "b"], 1));
});

test("a split of the same direction merges, sizes summing to one", () => {
  const t = insert(row([leaf("a"), leaf("b")], [0.5, 0.5]), "b", "right", "c");
  assert.deepEqual(t.items.map((x) => x.id), ["a", "b", "c"]);
  assert.deepEqual(t.sizes, [0.5, 0.25, 0.25]);
  const other = insert(row([leaf("a"), leaf("b")]), "b", "bottom", "c");
  assert.equal(other.kind, "split");
  assert.equal(other.items[1].kind, "split", "another direction nests");
});

test("an agent dropped from one part to another leaves the first and its tabs collapse", () => {
  const t = row([tabs(["a", "b"]), leaf("c")]);
  const next = insert(t, "c", "center", "b");
  assert.deepEqual(members(next), ["a", "c", "b"]);
  assert.deepEqual(next.items[0], leaf("a"), "a tabs of one is the item");
  assert.deepEqual(next.items[1], tabs(["c", "b"], 1));
});

test("remove: the last member leaves nothing, a pair collapses, the shown tab passes to its neighbour", () => {
  assert.equal(remove(leaf("a"), "a"), null);
  assert.deepEqual(remove(tabs(["a", "b"], 1), "b"), leaf("a"));
  assert.deepEqual(remove(tabs(["a", "b", "c"], 2), "c"), tabs(["a", "b"], 1));
  assert.deepEqual(remove(tabs(["a", "b", "c"], 2), "a"), tabs(["b", "c"], 1), "the shown tab stays shown");
  assert.deepEqual(remove(row([leaf("a"), leaf("b"), leaf("c")], [0.5, 0.25, 0.25]), "a").sizes, [0.5, 0.5]);
  assert.deepEqual(remove(tabs(["a", "b"]), "zz"), tabs(["a", "b"]));
});

test("normalize: the repeat, the absent, the empty and the malformed go; the active tab is clamped", () => {
  assert.deepEqual(normalize({ kind: "tabs", active: 9, items: [leaf("a"), leaf("a"), leaf("b")] }), tabs(["a", "b"], 0), "an active tab that is none is the first");
  assert.deepEqual(normalize({ kind: "tabs", active: 2, items: [leaf("a"), leaf("a"), leaf("b")] }), tabs(["a", "b"], 1), "the shown one stays shown when a repeat before it goes");
  assert.deepEqual(normalize(tabs(["a", "b", "c"], 1), new Set(["a", "c"])), tabs(["a", "c"], 0), "a member deleted elsewhere is dropped");
  assert.equal(normalize(tabs(["a", "b"]), new Set(["a"])).id, "a");
  assert.equal(normalize(tabs(["a", "b"]), new Set()), null);
  assert.equal(normalize({ kind: "nope" }), null);
  assert.equal(normalize(null), null);
  assert.equal(normalize({ kind: "split", dir: "row", sizes: [1], items: [] }), null);
  assert.deepEqual(normalize({ kind: "split", dir: "row", sizes: [3, 1], items: [leaf("a"), leaf("b")] }).sizes, [0.75, 0.25]);
  assert.deepEqual(normalize({ kind: "split", dir: "row", items: [leaf("a"), leaf("b")] }).sizes, [0.5, 0.5], "no sizes: equal parts");
  const nested = normalize({ kind: "tabs", active: 0, items: [tabs(["a", "b"], 1), leaf("c")] });
  assert.deepEqual(nested, tabs(["a", "b", "c"], 1), "tabs in tabs merge, the shown one still shown");
});

test("resize moves the boundary, never under the least share, and only in a split", () => {
  const t = row([leaf("a"), leaf("b"), leaf("c")], [0.4, 0.3, 0.3]);
  assert.deepEqual(resize(t, [], 0, 0.1).sizes.map((s) => Math.round(s * 100) / 100), [0.5, 0.2, 0.3]);
  assert.deepEqual(resize(t, [], 0, 5).sizes.map((s) => Math.round(s * 100) / 100), [0.65, 0.05, 0.3]);
  assert.deepEqual(resize(t, [], 1, -5).sizes.map((s) => Math.round(s * 100) / 100), [0.4, 0.05, 0.55]);
  assert.equal(resize(t, [], 2, 0.1), t, "no boundary after the last");
  const nested = col([leaf("x"), row([leaf("a"), leaf("b")], [0.5, 0.5])]);
  assert.deepEqual(resize(nested, [1], 0, 0.25).items[1].sizes, [0.75, 0.25]);
  assert.equal(resize(tabs(["a", "b"]), [], 0, 0.1).kind, "tabs");
});

test("select shows an agent on every tabs above it; show picks a tab by place", () => {
  const t = row([tabs(["a", "b"], 0), tabs(["c", "d"], 0)]);
  const s = select(t, "d");
  assert.equal(s.items[0].active, 0);
  assert.equal(s.items[1].active, 1);
  assert.equal(show(t, [0], 1).items[0].active, 1);
  assert.equal(show(t, [0], 7).items[0].active, 0, "no such tab");
  assert.deepEqual(select(t, "zz"), t);
});

test("a round trip: dock three, undock them again, and the lone agent is a lone leaf", () => {
  let t = leaf("t1");
  t = insert(t, "t1", "center", "t2");
  t = insert(t, "t2", "right", "t3");
  assert.deepEqual(members(t).sort(), ["t1", "t2", "t3"]);
  t = remove(t, "t3");
  assert.deepEqual(t, tabs(["t1", "t2"], 1));
  t = remove(t, "t2");
  assert.deepEqual(t, leaf("t1"));
  // JSON survives what the record holds
  const big = insert(insert(leaf("a"), "a", "left", "b"), "b", "center", "c");
  assert.deepEqual(JSON.parse(JSON.stringify(big)), big);
  assert.deepEqual(normalize(big), big, "a tree this module makes is already in its one form");
});
