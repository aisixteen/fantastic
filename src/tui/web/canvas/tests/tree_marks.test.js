import { test } from "node:test";
import assert from "node:assert/strict";
import { clicked, dragStarted } from "../src/bundles/files/tree_marks.js";

const order = ["a", "b", "c", "d"];
const plain = { shift: false, focusClick: false };

test("a plain click marks the row alone, moves the anchor and selects", () => {
  const r = clicked({ marks: ["a", "b"], anchor: "a" }, "c", order, plain);
  assert.deepEqual(r, { next: { marks: ["c"], anchor: "c" }, effect: "select" });
});

test("shift marks the range from the anchor, either direction, and keeps the anchor", () => {
  assert.deepEqual(clicked({ marks: ["b"], anchor: "b" }, "d", order, { shift: true, focusClick: false }).next, { marks: ["b", "c", "d"], anchor: "b" });
  assert.deepEqual(clicked({ marks: ["c"], anchor: "c" }, "a", order, { shift: true, focusClick: false }).next, { marks: ["a", "b", "c"], anchor: "c" });
  assert.equal(clicked({ marks: ["b"], anchor: "b" }, "d", order, { shift: true, focusClick: false }).effect, "none");
});

test("shift with no anchor is a plain click; a key outside the order marks itself alone", () => {
  assert.equal(clicked({ marks: [], anchor: null }, "b", order, { shift: true, focusClick: false }).effect, "select");
  assert.deepEqual(clicked({ marks: ["a"], anchor: "a" }, "zz", order, { shift: true, focusClick: false }).next.marks, ["zz"]);
});

test("the focus click toggles the row in and out and moves the anchor, without selecting", () => {
  const on = clicked({ marks: ["a"], anchor: "a" }, "c", order, { shift: false, focusClick: true });
  assert.deepEqual(on, { next: { marks: ["a", "c"], anchor: "c" }, effect: "none" });
  assert.deepEqual(clicked(on.next, "a", order, { shift: false, focusClick: true }).next, { marks: ["c"], anchor: "a" });
});

test("a drag keeps the marks when it starts on a marked row, else takes the row alone", () => {
  const m = { marks: ["a", "b"], anchor: "a" };
  assert.equal(dragStarted(m, "b"), m);
  assert.deepEqual(dragStarted(m, "d"), { marks: ["d"], anchor: "d" });
});
