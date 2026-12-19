import { test } from "node:test";
import assert from "node:assert/strict";
import { canvasFromQuery } from "../src/client/boot.js";

// One canvas per tab, opened by URL: `?canvas=<id>`. No picker, no list, and no default:
// the shell serves the URL of the canvas the root names (`canvas_id`, #1125).

test("the_canvas_comes_from_the_query_and_none_named_is_none", () => {
  assert.equal(canvasFromQuery("?canvas=canvas_second"), "canvas_second");
  assert.equal(canvasFromQuery("?x=1&canvas=canvas_a%5Fb"), "canvas_a_b");
  assert.equal(canvasFromQuery(""), null, "no query: no canvas");
  assert.equal(canvasFromQuery("?canvas="), null, "empty: none");
  assert.equal(canvasFromQuery("?canvas=%20"), null, "blank: none");
});
