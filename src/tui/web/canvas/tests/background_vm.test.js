import { test } from "node:test";
import assert from "node:assert/strict";
import { BackgroundVM, bgOf, pickedOf } from "../src/bundles/backgrounds/background_vm.js";
import { BACKGROUNDS, DEFAULT_BACKGROUND, named } from "../src/bundles/backgrounds/stock.js";
import { readOnOpen } from "../src/client/boot.js";
import { fakeKernel, flush } from "./testkit.js";

// THE PAGE'S BACKGROUND (#1100; its agent #845): the background agent's record picks a name; the
// page draws that name from its one embedded list (a GL source, or an image file by css), under a
// web backdrop. No DOM.

test("the list: the light first, then each stock scene in each colour set, then the plain shaders, then the images; the light is the default", () => {
  assert.equal(BACKGROUNDS.length, 21);
  assert.deepEqual(BACKGROUNDS.slice(0, 3).map((b) => b.name), ["light", "isoline-ember", "isoline-lagoon"]);
  assert.deepEqual(BACKGROUNDS.slice(17).map((b) => b.name), ["raymarch-rings", "plasma-waves", "violet-pulse", "halftone"]);
  assert.equal(DEFAULT_BACKGROUND, "light");
  assert.equal(named("light").source, undefined, "drawn by css: no GL");
  assert.ok(named("isoline-ember").source.startsWith('const SET = ["#050506","#8a8884","#6b1d08","#ff6a1f"]; // ── shared prelude'));
  assert.equal(named("isoline-ember").source.length, 8324, "the source the page drew before");
  assert.ok(named("raymarch-rings").source.startsWith("const m = new THREE.ShaderMaterial("));
  // an image: a file of the page's, by URL, and no GL source
  assert.ok(named("halftone").image.endsWith("/bundles/backgrounds/images/halftone.webp"), named("halftone").image);
  assert.equal(named("halftone").source, undefined);
  assert.equal(named("blue-gradient"), null);
});

test("the background: drawn once there is one (its source, or its image), none before it and none under a native backdrop", () => {
  assert.deepEqual(bgOf(true, { source: "s" }), { background: "drawn", source: "s", image: "", light: false });
  assert.deepEqual(bgOf(true, { image: "u" }), { background: "drawn", source: "", image: "u", light: false });
  assert.deepEqual(bgOf(true, { light: true }), { background: "drawn", source: "", image: "", light: true });
  assert.deepEqual(bgOf(true, null), { background: "none", source: "", image: "", light: false });
  assert.deepEqual(bgOf(false, { source: "s" }), { background: "none", source: "", image: "", light: false });
  assert.equal(pickedOf({ background: "plasma-waves" }), "plasma-waves");
  assert.equal(pickedOf({ background: null }), "light", "none picked: the default");
  assert.equal(pickedOf({ error: "no such agent", reason: "not_found" }), null);
  assert.equal(pickedOf(null), null);
});

test("the view-model draws the picked name's source once the agent answers, none under a native backdrop", async () => {
  const kernel = fakeKernel({ replies: { reflect: { background: "violet-pulse" } } });
  const vm = new BackgroundVM({ kernel, id: "background" });
  assert.deepEqual(vm.shown.value, { background: "none", source: "", image: "", light: false }, "nothing before the agent answers");
  assert.equal(await vm.read(), null);
  assert.deepEqual(kernel.sent("background", "reflect"), [{ type: "reflect" }]);
  assert.deepEqual(vm.shown.value, { background: "drawn", source: named("violet-pulse").source, image: "", light: false });
  vm.backdrop(false);
  assert.deepEqual(vm.shown.value, { background: "none", source: "", image: "", light: false });
  vm.backdrop(true);
  assert.equal(vm.shown.value.background, "drawn");
});

test("an image picked is drawn by its URL, with no GL source", async () => {
  const kernel = fakeKernel({ replies: { reflect: { background: "halftone" } } });
  const vm = new BackgroundVM({ kernel, id: "background" });
  assert.equal(await vm.read(), null);
  assert.deepEqual(vm.shown.value, { background: "drawn", source: "", image: named("halftone").image, light: false });
});

test("the agent's record changed: read again; a name the list lacks, or no reply, is said and the one drawn stays", async () => {
  let reply = { background: null };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new BackgroundVM({ kernel, id: "background" });
  await vm.read();
  assert.equal(vm.name.value, "light");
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
  assert.equal(vm.name.value, "light");
  // the pick changed while the socket was down: the reconnect reads it
  reply = { background: "plasma-waves" };
  for (const fn of opened) fn();
  await flush();
  assert.equal(kernel.sent("background", "reflect").length, 2);
  assert.deepEqual(vm.shown.value, { background: "drawn", source: named("plasma-waves").source, image: "", light: false });
});

test("a read the socket cut off, or a draining kernel refused, keeps what is drawn and says no refusal", async () => {
  let reply = { background: "plasma-waves" };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new BackgroundVM({ kernel, id: "background" });
  assert.equal(await vm.read(), null);
  for (const r of [{ error: "cut", reason: "transport_error" }, { error: "send: the kernel is draining for shutdown", reason: "draining" }]) {
    reply = r;
    assert.equal(await vm.read(), null, r.reason);
    assert.deepEqual(vm.shown.value, { background: "drawn", source: named("plasma-waves").source, image: "", light: false });
  }
});
