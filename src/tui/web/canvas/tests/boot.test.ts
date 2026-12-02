import { test } from "node:test";
import assert from "node:assert/strict";
import { canvasFromQuery } from "../src/client/boot.ts";

// One canvas per tab, opened by URL: `?canvas=<id>`, else `canvas_root`. No picker, no list.

test("the_canvas_comes_from_the_query_default_canvas_root", () => {
  assert.equal(canvasFromQuery(""), "canvas_root");
  assert.equal(canvasFromQuery("?canvas=canvas_second"), "canvas_second");
  assert.equal(canvasFromQuery("?x=1&canvas=canvas_a%5Fb"), "canvas_a_b");
  assert.equal(canvasFromQuery("?canvas="), "canvas_root", "empty: the root");
  assert.equal(canvasFromQuery("?canvas=%20"), "canvas_root", "blank: the root");
});
