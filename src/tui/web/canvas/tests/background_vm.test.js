import { test } from "node:test";
import assert from "node:assert/strict";
import { BackgroundVM, bgOf, bgSourceOf } from "../src/bundles/backgrounds/background_vm.js";
import { DEFAULT_BG_SOURCE } from "../src/bundles/backgrounds/default_bg.js";

// THE PAGE'S BACKGROUND (#1100): what the background canvas draws, from the canvas's `bg.source`
// and the skin's backdrop. No DOM.

test("the background: the stock one when none is set, nothing for an empty source, none under a native backdrop", () => {
  assert.equal(bgSourceOf({ source: null }), DEFAULT_BG_SOURCE);
  assert.equal(bgSourceOf({ source: "" }), "");
  assert.equal(bgSourceOf({ source: "s" }), "s");
  assert.deepEqual(bgOf(true, { source: null }), { background: "drawn", source: DEFAULT_BG_SOURCE });
  assert.deepEqual(bgOf(true, { source: "s" }), { background: "drawn", source: "s" });
  assert.deepEqual(bgOf(false, { source: "s" }), { background: "none", source: "" });
});

test("the view-model shows the stock background at first, the canvas's source once told, none under a native backdrop", () => {
  const vm = new BackgroundVM();
  assert.deepEqual(vm.shown.value, { background: "drawn", source: DEFAULT_BG_SOURCE });
  vm.show("void main(){}");
  assert.deepEqual(vm.shown.value, { background: "drawn", source: "void main(){}" });
  vm.backdrop(false);
  assert.deepEqual(vm.shown.value, { background: "none", source: "" });
  vm.backdrop(true);
  vm.show("");
  assert.deepEqual(vm.shown.value, { background: "drawn", source: "" }, "an empty source draws nothing");
});
