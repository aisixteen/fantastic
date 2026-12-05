import { test } from "node:test";
import assert from "node:assert/strict";
import { canvasFromPath } from "../src/client/boot.ts";

// One canvas per tab, opened by URL: `/<canvas id>/`, else `canvas_root`. No picker, no list.

test("the_canvas_comes_from_the_path_default_canvas_root", () => {
  assert.equal(canvasFromPath("/"), "canvas_root");
  assert.equal(canvasFromPath(""), "canvas_root");
  assert.equal(canvasFromPath("/canvas_second/"), "canvas_second");
  assert.equal(canvasFromPath("/canvas_a%5Fb/"), "canvas_a_b");
  assert.equal(canvasFromPath("//"), "canvas_root", "empty: the root");
  assert.equal(canvasFromPath("/%20/"), "canvas_root", "blank: the root");
});
