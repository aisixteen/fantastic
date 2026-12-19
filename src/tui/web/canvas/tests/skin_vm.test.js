import { test } from "node:test";
import assert from "node:assert/strict";
import { SkinVM, colorSchemeOf } from "../src/bundles/skin/skin_vm.js";
import { STOCK_SKINS } from "../src/bundles/skin/stock.js";

// THE PAGE'S SKIN (#1100): the skin view-model starts with the backdrop's stock skin, picks
// another by name, and refuses a name it lacks or a skin that does not compile, keeping the one
// shown. No DOM.

test("the backdrop picks the first skin: dark on the web, glass under a native material", () => {
  const web = new SkinVM({ backdrop: "web" });
  assert.deepEqual([web.name.value, web.backdrop.value, web.colorScheme.value], ["dark", "web", "dark"]);
  assert.match(web.text.value, /^:root \{\n  --fc-color-page-bg: rgb\(6 6 12\);/);
  const native = new SkinVM({ backdrop: "native" });
  assert.deepEqual([native.name.value, native.backdrop.value], ["glass", "native"]);
});

test("pick shows the stock skin named; the browser's widgets follow it", () => {
  const vm = new SkinVM();
  assert.equal(vm.pick("day"), null);
  assert.deepEqual([vm.name.value, vm.colorScheme.value, vm.backdrop.value], ["day", "light", "web"]);
  assert.equal(vm.values.value.get("color.page.bg").hex !== undefined, true);
});

test("an unknown name or a skin that does not compile is refused, and the skin shown stays", () => {
  const broken = [...STOCK_SKINS, { name: "broken", note: "", tokens: { color: {} } }];
  const vm = new SkinVM({ stock: broken });
  const before = vm.text.value;
  assert.equal(vm.pick("paper"), "no stock skin paper");
  assert.match(vm.pick("broken"), /^the skin broken does not compile: skin: /);
  assert.deepEqual([vm.name.value, vm.text.value], ["dark", before]);
});

test("a stock list without the backdrop's skin cannot start", () => {
  assert.throws(() => new SkinVM({ stock: [] }), /no stock skin dark/);
});

test("the browser's widgets follow the skin: dark and glass are dark, day is light", () => {
  assert.deepEqual(["dark", "glass", "day"].map(colorSchemeOf), ["dark", "dark", "light"]);
});
