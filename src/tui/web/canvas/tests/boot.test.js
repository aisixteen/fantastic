import { test } from "node:test";
import assert from "node:assert/strict";
import { canvasFromQuery, canvasesIn, findCanvas, lookOf, pageLook } from "../src/client/boot.js";

// One canvas per tab, opened by URL: `?canvas=<id>`. No picker; a bare URL opens the canvas
// found by bundle (#920).

test("the_canvas_comes_from_the_query_and_none_named_is_none", () => {
  assert.equal(canvasFromQuery("?canvas=canvas_second"), "canvas_second");
  assert.equal(canvasFromQuery("?x=1&canvas=canvas_a%5Fb"), "canvas_a_b");
  assert.equal(canvasFromQuery(""), null, "no query: no canvas");
  assert.equal(canvasFromQuery("?canvas="), null, "empty: none");
  assert.equal(canvasFromQuery("?canvas=%20"), null, "blank: none");
});

// #920: a bare URL finds its canvas by bundle: the canvases in the reflected tree, then the
// list one gives, the `main` one first, else the first; none when the tree holds no canvas
test("a bare URL opens the main canvas found by bundle, else the first", async () => {
  const tree = {
    id: "kernel_state",
    handler_module: "kernel_state.tools",
    children: [
      { id: "web", handler_module: "web.tools", children: [] },
      { id: "board", handler_module: "canvas.tools", children: [{ id: "inner", handler_module: "canvas.tools", children: [] }] },
      { id: "home_canvas", handler_module: "canvas.tools", children: [] },
    ],
  };
  assert.deepEqual(canvasesIn(tree), ["board", "inner", "home_canvas"]);
  const asked = [];
  const calls = (list) => ({
    reflect: async (id, args) => (asked.push([id, args]), tree),
    call: async (id, p) => (asked.push([id, p]), { canvases: list }),
  });
  const main = [{ id: "board", main: false }, { id: "home_canvas", main: true }];
  assert.equal(await findCanvas(calls(main)), "home_canvas");
  assert.deepEqual(asked[0], ["kernel", { tree: "all" }]);
  assert.deepEqual(asked[1], ["board", { type: "canvases" }]);
  assert.equal(await findCanvas(calls([{ id: "board", main: false }, { id: "inner", main: false }])), "board");
  const empty = { reflect: async () => ({ id: "k", children: [] }), call: async () => assert.fail("no canvas to ask") };
  assert.equal(await findCanvas(empty), null);
});

// #920: the page's skin and background are the agents the opened canvas's record names (its
// reflect's `skin_id`, `background_id`); an agent page shows the look of the canvas a bare URL
// opens; a reply that is not a canvas's names none
test("the page's look is the one the opened canvas names", async () => {
  const board = { handler_module: "canvas.tools", skin_id: "look", background_id: "backdrop" };
  assert.deepEqual(lookOf(board), { skin: "look", background: "backdrop" });
  assert.deepEqual(lookOf({ handler_module: "canvas.tools" }), { skin: null, background: null });
  assert.deepEqual(lookOf({ handler_module: "exec_bridge.tools", skin_id: "x" }), { skin: null, background: null });
  assert.deepEqual(lookOf({ error: "no such agent" }), { skin: null, background: null });
  assert.deepEqual(lookOf(null), { skin: null, background: null });
  const never = { reflect: async () => assert.fail("a canvas's own look is read off its reply"), call: async () => assert.fail("no list") };
  assert.deepEqual(await pageLook(never, board), { skin: "look", background: "backdrop" });
  const tree = { id: "k", children: [{ id: "board", handler_module: "canvas.tools", children: [] }] };
  const calls = {
    reflect: async (id) => (id === "kernel" ? tree : id === "board" ? board : assert.fail(`asked ${id}`)),
    call: async () => ({ canvases: [{ id: "board", main: true }] }),
  };
  assert.deepEqual(await pageLook(calls, { handler_module: "exec_bridge.tools" }), { skin: "look", background: "backdrop" });
});
