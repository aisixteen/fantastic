import { test } from "node:test";
import assert from "node:assert/strict";
import { CELL_MENU, closeIntent, exportCall } from "../src/bundles/canvas/cell_menu.ts";

// #133: ✕ hides a cell, Shift+✕ deletes it; the head's menu offers both.

test("✕ hides; Shift+✕ deletes", () => {
  assert.equal(closeIntent(false), "hide");
  assert.equal(closeIntent(true), "delete");
});

test("the head menu offers Hide, Delete and Export…, in that order", () => {
  assert.deepEqual(
    CELL_MENU.map((m) => [m.intent, m.label]),
    [
      ["hide", "Hide"],
      ["delete", "Delete"],
      ["export", "Export…"],
    ],
  );
});

test("the head menu offers Export… with a title", () => {
  const e = CELL_MENU.find((m) => m.intent === "export");
  assert.equal(e?.label, "Export…");
  assert.match(e?.title ?? "", /blueprint folder/);
});

test("exportCall is the canvas's export web_call with the agent id and the path", () => {
  assert.deepEqual(exportCall("worker", "out/team"), { type: "export", id: "worker", path: "out/team" });
});
