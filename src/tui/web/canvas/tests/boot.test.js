import { test } from "node:test";
import assert from "node:assert/strict";
import { canvasAbove, canvasFromQuery, lookOf, pageLook } from "../src/client/boot.js";

// One canvas per tab, opened by URL: `?canvas=<id>`. No picker; a bare URL is refused (#1271).

test("the_canvas_comes_from_the_query_and_none_named_is_none", () => {
  assert.equal(canvasFromQuery("?canvas=canvas_second"), "canvas_second");
  assert.equal(canvasFromQuery("?x=1&canvas=canvas_a%5Fb"), "canvas_a_b");
  assert.equal(canvasFromQuery(""), null, "no query: no canvas");
  assert.equal(canvasFromQuery("?canvas="), null, "empty: none");
  assert.equal(canvasFromQuery("?canvas=%20"), null, "blank: none");
});

// #1271: an agent page's canvas is the nearest one above its agent, read up its `parent_id`s
// while the leg may read them: a canvas found, else none (a read refused, the root reached)
test("the canvas above an agent is the nearest one its parents reach", async () => {
  const replies = {
    group: { id: "group", handler_module: "view_group.tools", parent_id: "board" },
    board: { id: "board", handler_module: "canvas.tools", parent_id: "kernel_state", skin_id: "look" },
    kernel_state: { error: "canvas_ws holds no line on kernel_state" },
  };
  const asked = [];
  const calls = { reflect: async (id, args) => (asked.push([id, args]), replies[id] ?? assert.fail(`asked ${id}`)) };
  const store = { id: "store", handler_module: "ram_store.tools", parent_id: "group" };
  assert.equal(await canvasAbove(calls, store), replies.board);
  assert.deepEqual(asked, [["group", { tree: "none" }], ["board", { tree: "none" }]], "it stops at the first canvas");
  const outside = { id: "x", handler_module: "ram_store.tools", parent_id: "kernel_state" };
  assert.equal(await canvasAbove(calls, outside), null, "a read refused: none");
  assert.equal(await canvasAbove(calls, { id: "top", handler_module: "ram_store.tools" }), null, "no parent: none");
  const loop = { reflect: async () => ({ id: "a", handler_module: "view_group.tools", parent_id: "a" }) };
  assert.equal(await canvasAbove(loop, { parent_id: "a" }), null, "a parent seen again: none");
});

// #920: the page's skin and background are the agents the opened canvas's record names (its
// reflect's `skin_id`, `background_id`); an agent page shows the look of the nearest canvas
// above its agent (#1271); a reply that is not a canvas's names none
test("the page's look is the one the opened canvas names", async () => {
  const board = { handler_module: "canvas.tools", skin_id: "look", background_id: "backdrop" };
  assert.deepEqual(lookOf(board), { skin: "look", background: "backdrop" });
  assert.deepEqual(lookOf({ handler_module: "canvas.tools" }), { skin: null, background: null });
  assert.deepEqual(lookOf({ handler_module: "exec_bridge.tools", skin_id: "x" }), { skin: null, background: null });
  assert.deepEqual(lookOf({ error: "no such agent" }), { skin: null, background: null });
  assert.deepEqual(lookOf(null), { skin: null, background: null });
  const never = { reflect: async () => assert.fail("a canvas's own look is read off its reply") };
  assert.deepEqual(await pageLook(never, board), { skin: "look", background: "backdrop" });
  const calls = { reflect: async (id) => (id === "board" ? board : assert.fail(`asked ${id}`)) };
  assert.deepEqual(await pageLook(calls, { handler_module: "exec_bridge.tools", parent_id: "board" }), { skin: "look", background: "backdrop" });
});
