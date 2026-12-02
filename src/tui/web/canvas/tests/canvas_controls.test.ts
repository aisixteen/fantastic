import { test } from "node:test";
import assert from "node:assert/strict";
import { dragged, frameControls, trackDrag } from "../src/bundles/canvas/frame_controls.ts";
import { cellOf, stateOf } from "../src/bundles/canvas/canvas.ts";
import { ordered, reorder, stack } from "../src/bundles/canvas/layout.ts";

// EACH FRAME CONTROL is the canvas's own web_call (waves §1.3); a move or a resize is
// sent once, when the drag ends — never per frame.

const sink = (): { sent: Array<Record<string, unknown>>; c: ReturnType<typeof frameControls> } => {
  const sent: Array<Record<string, unknown>> = [];
  return { sent, c: frameControls((p) => sent.push(p)) };
};

const mouse = (type: string, x: number, y: number): Event => Object.assign(new Event(type), { clientX: x, clientY: y });

test("a move is sent on drag end only, not per frame", () => {
  const { sent, c } = sink();
  const win = new EventTarget();
  const drawn: unknown[] = [];
  trackDrag(win, 100, 100, { x: 10, y: 20, w: 480, h: 320 }, 2, null, (b) => drawn.push(b), (b) => c.moved("t1", b));
  for (let i = 1; i <= 5; i++) win.dispatchEvent(mouse("mousemove", 100 + i * 10, 100 + i * 4));
  assert.equal(drawn.length, 5, "every move draws");
  assert.deepEqual(sent, [], "nothing is sent while it drags");
  win.dispatchEvent(mouse("mouseup", 150, 120));
  assert.deepEqual(sent, [{ type: "move", id: "t1", x: 35, y: 30, w: 480, h: 320 }], "the last box, at the zoom, once");
  win.dispatchEvent(mouse("mousemove", 400, 400));
  win.dispatchEvent(mouse("mouseup", 400, 400));
  assert.equal(sent.length, 1, "the drag is over");
});

test("a resize from a corner keeps the opposite one and sends x, y, w, h", () => {
  const { sent, c } = sink();
  const win = new EventTarget();
  trackDrag(win, 0, 0, { x: 100, y: 100, w: 400, h: 300 }, 1, "nw", () => {}, (b) => c.moved("t1", b));
  win.dispatchEvent(mouse("mousemove", 50, 40));
  win.dispatchEvent(mouse("mouseup", 50, 40));
  assert.deepEqual(sent, [{ type: "move", id: "t1", x: 150, y: 140, w: 350, h: 260 }]);
  assert.deepEqual(dragged({ x: 0, y: 0, w: 200, h: 150 }, 1, -500, -500, "se"), { x: 0, y: 0, w: 180, h: 120 }, "never below the minimum");
});

test("each control sends its web_call", () => {
  const { sent, c } = sink();
  c.lock("a", true);
  c.lock("a", false);
  c.close("a", false);
  c.close("a", true);
  c.min("a");
  c.max("a");
  c.pin("a", true);
  c.pin("a", false);
  c.show("a");
  c.order(["b", "a"]);
  c.export("a", "out/a");
  assert.deepEqual(sent, [
    { type: "lock", id: "a", on: true },
    { type: "lock", id: "a", on: false },
    { type: "hide", id: "a" },
    { type: "delete", id: "a" },
    { type: "min", id: "a" },
    { type: "max", id: "a" },
    { type: "pin", id: "a" },
    { type: "unpin", id: "a" },
    { type: "show", id: "a" },
    { type: "order", ids: ["b", "a"] },
    { type: "export", id: "a", path: "out/a" },
  ]);
});

test("the state reply is read defensively; a refusal is thrown", () => {
  const s = stateOf({ canvas: "canvas_root", display_name: "root", cells: [{ id: "t1", display_name: "term", handler_module: "exec_bridge.tools", has_renderer: true, delete_lock: false, place: { x: 5, y: 6, w: 7, h: 8, hidden: false, min: true, max: false, pin: false } }, { nope: 1 }], order: ["t1"], bg: { source: null }, skin: null, terminal_renderer: "dom" }, "canvas_root");
  assert.equal(s.cells.length, 1, "a row with no id is no cell");
  assert.deepEqual(s.cells[0]!.place, { x: 5, y: 6, w: 7, h: 8, hidden: false, min: true, max: false, pin: false });
  assert.equal(s.terminal_renderer, "dom");
  assert.deepEqual(cellOf({ id: "x" })!.place, { x: 0, y: 0, w: 480, h: 320, hidden: false, min: false, max: false, pin: false });
  assert.throws(() => stateOf({ error: "no", reason: "unauthorized" }, "c"), /refused its state: no/);
});

test("the column draws the canvas's order; a reorder is a new order", () => {
  const rects = { a: { x: 0, y: 0, width: 300, height: 100 }, b: { x: 900, y: 50, width: 300, height: 200 } };
  const ids = ordered(["b"], ["a", "b"]);
  assert.deepEqual(ids, ["b", "a"], "the order first, the rest by id");
  const col = stack(ids, rects);
  assert.deepEqual(col["b"], { x: 0, y: 32, width: 400, height: 200 });
  assert.deepEqual(col["a"], { x: 0, y: 264, width: 400, height: 100 });
  assert.deepEqual(reorder(ids, col, "a", 0), ["a", "b"], "a dropped at the top goes first");
  assert.deepEqual(reorder(ids, col, "a", col["a"]!.y), ["b", "a"], "dropped where it was: the same order");
});
