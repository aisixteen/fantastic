import { test } from "node:test";
import assert from "node:assert/strict";
import { BackgroundVM, bgOf, sourceOf } from "../src/bundles/backgrounds/background_vm.js";
import { fakeKernel, flush } from "./testkit.js";

// THE PAGE'S BACKGROUND (#1100; its agent #845): what the background canvas draws, from the
// background agent's source and the skin's backdrop. No DOM.

test("the background: drawn once there is a source, none before it and none under a native backdrop", () => {
  assert.deepEqual(bgOf(true, "s"), { background: "drawn", source: "s" });
  assert.deepEqual(bgOf(true, ""), { background: "none", source: "" });
  assert.deepEqual(bgOf(false, "s"), { background: "none", source: "" });
  assert.equal(sourceOf({ background: null, source: "s" }), "s");
  assert.equal(sourceOf({ error: "no such agent", reason: "not_found" }), null);
  assert.equal(sourceOf(null), null);
});

test("the view-model draws the agent's source once it answers, none under a native backdrop", async () => {
  const kernel = fakeKernel({ replies: { reflect: { background: "moire-cloud", source: "void main(){}" } } });
  const vm = new BackgroundVM({ kernel });
  assert.deepEqual(vm.shown.value, { background: "none", source: "" }, "nothing before the agent answers");
  assert.equal(await vm.read(), null);
  assert.deepEqual(kernel.sent("background", "reflect"), [{ type: "reflect" }]);
  assert.deepEqual(vm.shown.value, { background: "drawn", source: "void main(){}" });
  vm.backdrop(false);
  assert.deepEqual(vm.shown.value, { background: "none", source: "" });
  vm.backdrop(true);
  assert.deepEqual(vm.shown.value, { background: "drawn", source: "void main(){}" });
});

test("the agent's record changed: read again; a reply with no source is said and the one drawn stays", async () => {
  let reply = { source: "a" };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new BackgroundVM({ kernel });
  await vm.read();
  reply = { source: "b" };
  kernel.emit("background", { type: "agent_updated", id: "background" });
  await flush();
  assert.equal(vm.source.value, "b");
  assert.equal(vm.took({ error: "gone", reason: "not_found" }), 'the background agent background answered no source: "gone"');
  assert.equal(vm.source.value, "b");
  vm.dispose();
  assert.equal(kernel.watching("background"), 0);
});
