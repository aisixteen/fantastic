import { test } from "node:test";
import assert from "node:assert/strict";
import { flagsMarked } from "../src/bundles/files/tree_view.js";

test("a row's flags take `marked` on and off, the others kept", () => {
  assert.equal(flagsMarked("dir open", true), "dir open marked");
  assert.equal(flagsMarked("dir marked open", false), "dir open");
  assert.equal(flagsMarked("", true), "marked");
  assert.equal(flagsMarked("marked", true), "marked");
});
