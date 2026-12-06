import { test } from "node:test";
import assert from "node:assert/strict";
import { CELL_MENU, closeIntent } from "../src/bundles/canvas/cell_menu.ts";

// #133: ✕ hides a cell, Shift+✕ deletes it; the head's menu offers both.

test("✕ hides; Shift+✕ deletes", () => {
  assert.equal(closeIntent(false), "hide");
  assert.equal(closeIntent(true), "delete");
});

test("the head menu offers Hide and Delete, in that order", () => {
  assert.deepEqual(
    CELL_MENU.map((m) => [m.intent, m.label]),
    [
      ["hide", "Hide"],
      ["delete", "Delete"],
    ],
  );
});
