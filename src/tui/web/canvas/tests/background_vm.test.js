import { test } from "node:test";
import assert from "node:assert/strict";
import { BackgroundVM, bgOf, pickedOf } from "../src/bundles/backgrounds/background_vm.js";
import { BACKGROUNDS, DEFAULT_BACKGROUND, sourceNamed } from "../src/bundles/backgrounds/stock.js";
import { readOnOpen } from "../src/client/boot.js";
import { fakeKernel, flush } from "./testkit.js";

// THE PAGE'S BACKGROUND (#1100; its agent #845): the background agent's record picks a name; the
// page draws that name's source from its one embedded list, under a web backdrop. No DOM.

test("the list: each stock scene in each colour set, then the plain shaders; the first is the default", () => {
  assert.equal(BACKGROUNDS.length, 20);
  assert.deepEqual(BACKGROUNDS.slice(0, 2).map((b) => b.name), ["isoline-ember", "isoline-lagoon"]);
  assert.deepEqual(BACKGROUNDS.slice(16).map((b) => b.name), ["raymarch-rings", "plasma-waves", "violet-pulse", "halftone"]);
  assert.equal(DEFAULT_BACKGROUND, "isoline-ember");
  assert.ok(sourceNamed("isoline-ember").startsWith('const SET = ["#050506","#8a8884","#6b1d08","#ff6a1f"]; // ── shared prelude'));
  assert.equal(sourceNamed("isoline-ember").length, 8324, "the source the page drew before");
  assert.ok(sourceNamed("raymarch-rings").startsWith("const m = new THREE.ShaderMaterial("));
  assert.equal(sourceNamed("blue-gradient"), null);
});

test("the background: drawn once there is a source, none before it and none under a native backdrop", () => {
  assert.deepEqual(bgOf(true, "s"), { background: "drawn", source: "s" });
  assert.deepEqual(bgOf(true, ""), { background: "none", source: "" });
  assert.deepEqual(bgOf(false, "s"), { background: "none", source: "" });
  assert.equal(pickedOf({ background: "plasma-waves" }), "plasma-waves");
  assert.equal(pickedOf({ background: null }), "isoline-ember", "none picked: the default");
  assert.equal(pickedOf({ error: "no such agent", reason: "not_found" }), null);
  assert.equal(pickedOf(null), null);
});

test("the view-model draws the picked name's source once the agent answers, none under a native backdrop", async () => {
  const kernel = fakeKernel({ replies: { reflect: { background: "violet-pulse" } } });
  const vm = new BackgroundVM({ kernel, id: "background" });
  assert.deepEqual(vm.shown.value, { background: "none", source: "" }, "nothing before the agent answers");
  assert.equal(await vm.read(), null);
  assert.deepEqual(kernel.sent("background", "reflect"), [{ type: "reflect" }]);
  assert.deepEqual(vm.shown.value, { background: "drawn", source: sourceNamed("violet-pulse") });
  vm.backdrop(false);
  assert.deepEqual(vm.shown.value, { background: "none", source: "" });
  vm.backdrop(true);
  assert.equal(vm.shown.value.background, "drawn");
});

test("the agent's record changed: read again; a name the list lacks, or no reply, is said and the one drawn stays", async () => {
  let reply = { background: null };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new BackgroundVM({ kernel, id: "background" });
  await vm.read();
  assert.equal(vm.name.value, "isoline-ember");
  reply = { background: "moire-cloud" };
  kernel.emit("background", { type: "agent_updated", id: "background" });
  await flush();
  assert.equal(vm.name.value, "moire-cloud");
  assert.equal(vm.took({ background: "blue-gradient" }), "no background blue-gradient in the page's list");
  assert.equal(vm.took({ error: "gone", reason: "not_found" }), 'the background agent background answered no pick: "gone"');
  assert.equal(vm.name.value, "moire-cloud");
  vm.dispose();
  assert.equal(kernel.watching("background"), 0);
});

test("the page's socket came back: the background agent is read again, and what it picks now is drawn", async () => {
  let reply = { background: null };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const opened = new Set();
  const ws = Object.assign(kernel, { onOpen: (fn) => (opened.add(fn), () => opened.delete(fn)) });
  const vm = new BackgroundVM({ kernel: ws, id: "background" });
  const skin = { read: () => Promise.resolve(null) };
  readOnOpen(ws, skin, vm);
  for (const fn of opened) fn();
  await flush();
  assert.equal(vm.name.value, "isoline-ember");
  // the pick changed while the socket was down: the reconnect reads it
  reply = { background: "plasma-waves" };
  for (const fn of opened) fn();
  await flush();
  assert.equal(kernel.sent("background", "reflect").length, 2);
  assert.deepEqual(vm.shown.value, { background: "drawn", source: sourceNamed("plasma-waves") });
});

test("a read the socket cut off, or a draining kernel refused, keeps what is drawn and says no refusal", async () => {
  let reply = { background: "plasma-waves" };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new BackgroundVM({ kernel, id: "background" });
  assert.equal(await vm.read(), null);
  for (const r of [{ error: "cut", reason: "transport_error" }, { error: "send: the kernel is draining for shutdown", reason: "draining" }]) {
    reply = r;
    assert.equal(await vm.read(), null, r.reason);
    assert.deepEqual(vm.shown.value, { background: "drawn", source: sourceNamed("plasma-waves") });
  }
});
