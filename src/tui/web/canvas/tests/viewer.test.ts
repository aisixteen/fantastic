import { test } from "node:test";
import assert from "node:assert/strict";
import { isFocusClick } from "../src/bundles/canvas/viewer.ts";

test("focus is ⌘-click on macOS, Ctrl-click elsewhere — Ctrl-click is the Mac's right click", () => {
  assert.ok(isFocusClick({ metaKey: true, ctrlKey: false }, true));
  assert.ok(!isFocusClick({ metaKey: false, ctrlKey: true }, true));
  assert.ok(isFocusClick({ metaKey: false, ctrlKey: true }, false));
  assert.ok(!isFocusClick({ metaKey: true, ctrlKey: false }, false));
});
