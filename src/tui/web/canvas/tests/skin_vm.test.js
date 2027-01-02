import { test } from "node:test";
import assert from "node:assert/strict";
import { SkinVM, colorSchemeOf, stockOf, turnedFrom } from "../src/bundles/skin/skin_vm.js";
import { compileSkin } from "../src/bundles/skin/tokens.js";
import { STOCK_SKINS, skinShown, stockSkin } from "./skin_stock.js";
import { readOnOpen } from "../src/client/boot.js";
import { fakeKernel, flush } from "./testkit.js";

// THE PAGE'S SKIN (#1100; its agent #845): the skin view-model shows what the skin agent says:
// its stock list and the name its record picks, or the backdrop's stock skin when it picks none;
// it picks another by name, and refuses a name it lacks or a skin that does not compile, keeping
// the one shown. No DOM.

test("the record picks none: the backdrop's stock skin, dark on the web, glass under a native material", () => {
  const web = skinShown({ backdrop: "web" });
  assert.deepEqual([web.name.value, web.backdrop.value, web.colorScheme.value], ["dark", "web", "dark"]);
  assert.match(web.text.value, /^:root \{\n  --fc-color-page-bg: rgb\(18 7 38\);/);
  const native = skinShown({ backdrop: "native" });
  assert.deepEqual([native.name.value, native.backdrop.value], ["glass", "native"]);
});

test("the record's pick wins over the backdrop's", () => {
  const vm = skinShown({ backdrop: "web", skin: "day" });
  assert.deepEqual([vm.name.value, vm.colorScheme.value], ["day", "light"]);
});

test("pick shows the stock skin named; the browser's widgets follow it", () => {
  const vm = skinShown();
  assert.equal(vm.pick("day"), null);
  assert.deepEqual([vm.name.value, vm.colorScheme.value, vm.backdrop.value], ["day", "light", "web"]);
  assert.equal(vm.values.value.get("color.page.bg").hex !== undefined, true);
});

test("an unknown name or a skin that does not compile is refused, and the skin shown stays", () => {
  const broken = [...STOCK_SKINS, { name: "broken", note: "", tokens: { color: {} } }];
  const vm = skinShown({ stock: broken });
  const before = vm.text.value;
  assert.equal(vm.pick("paper"), "no stock skin paper");
  assert.match(vm.pick("broken"), /^the skin broken does not compile: skin: /);
  assert.deepEqual([vm.name.value, vm.text.value], ["dark", before]);
});

test("a reply with no stock list, or a stock list without the skin to show, is said and nothing is shown", () => {
  const vm = new SkinVM({ kernel: fakeKernel(), id: "skin" });
  assert.equal(vm.took({ error: "no such agent skin", reason: "not_found" }), 'the skin agent skin answered no stock list: "no such agent skin"');
  assert.equal(vm.took({ skin: null, stock: [] }), "no stock skin dark");
  assert.deepEqual([vm.name.value, vm.text.value], ["", ""]);
  assert.equal(stockOf(null), null);
  assert.deepEqual(stockOf({ stock: [{ name: "x" }, { tokens: {} }, null] }), [], "an entry without a name or tokens is left out");
});

test("it reads the skin agent, and reads it again when the agent says its record changed", async () => {
  let reply = { skin: null, stock: STOCK_SKINS };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new SkinVM({ kernel, id: "skin", backdrop: "web" });
  assert.equal(kernel.watching("skin"), 1);
  assert.equal(await vm.read(), null);
  assert.equal(vm.name.value, "dark");
  kernel.emit("skin", { type: "something_else" });
  assert.equal(kernel.sent("skin", "reflect").length, 1, "only its record's change is read again");
  // the person picked day on the agent: the record says so, and the page shows it
  reply = { skin: "day", stock: STOCK_SKINS };
  kernel.emit("skin", { type: "agent_updated", id: "skin" });
  assert.equal(kernel.sent("skin", "reflect").length, 2);
  await flush();
  assert.equal(vm.name.value, "day");
  vm.dispose();
  assert.equal(kernel.watching("skin"), 0);
});

test("the browser's widgets follow the skin: dark and glass are dark, day is light", () => {
  assert.deepEqual(["dark", "glass", "day"].map(colorSchemeOf), ["dark", "dark", "light"]);
});

test("the page's socket came back: the skin agent is read again, and what it picks now shows", async () => {
  let reply = { skin: null, stock: STOCK_SKINS };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const opened = new Set();
  const ws = Object.assign(kernel, { onOpen: (fn) => (opened.add(fn), () => opened.delete(fn)) });
  const vm = new SkinVM({ kernel: ws, id: "skin" });
  const background = { read: () => Promise.resolve(null) };
  readOnOpen(ws, vm, background);
  for (const fn of opened) fn();
  await flush();
  assert.equal(vm.name.value, "dark");
  // the pick changed while the socket was down: the reconnect reads it
  reply = { skin: "day", stock: STOCK_SKINS };
  for (const fn of opened) fn();
  await flush();
  assert.equal(kernel.sent("skin", "reflect").length, 2);
  assert.equal(vm.name.value, "day");
});

test("a first read the socket cut off draws the backdrop's stock skin, not a refusal; the re-read corrects it", async () => {
  let reply = { error: "the page's socket closed before the answer came", reason: "transport_error" };
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new SkinVM({ kernel, id: "skin", backdrop: "web" });
  assert.equal(await vm.read(), null, "the page draws: no 'could not open' box");
  assert.equal(vm.name.value, "dark", "the web backdrop's stock skin, from the page's own copy");
  assert.match(vm.text.value, /--fc-color-page-bg:/);
  // the reconnect reads the agent again: its pick shows
  reply = { skin: "day", stock: STOCK_SKINS };
  assert.equal(await vm.read(), null);
  assert.equal(vm.name.value, "day");
  // a later cut-off read keeps the skin shown
  reply = { error: "cut", reason: "transport_error" };
  assert.equal(await vm.read(), null);
  assert.equal(vm.name.value, "day");
});

test("a read a draining kernel refuses is a cut, not a refusal: the skin shown stays, the reconnect reads it again", async () => {
  const draining = { error: "send: the kernel is draining for shutdown", reason: "draining" };
  let reply = draining;
  const kernel = fakeKernel({ replies: { reflect: () => reply } });
  const vm = new SkinVM({ kernel, id: "skin", backdrop: "web" });
  assert.equal(await vm.read(), null, "the page draws: no 'could not open' box");
  assert.equal(vm.name.value, "dark");
  reply = { skin: "day", stock: STOCK_SKINS };
  assert.equal(await vm.read(), null);
  reply = draining;
  assert.equal(await vm.read(), null);
  assert.equal(vm.name.value, "day");
  // any other refusal is said
  assert.match(vm.took({ error: "gone", reason: "not_found" }), /answered no stock list/);
});

test("the switch: day turns to night and night to day; from a dark skin of another name the day is next", async () => {
  assert.deepEqual(["day", "night", "dark", "ember", "glass"].map(turnedFrom), ["night", "day", "day", "day", "day"]);
  let reply = { skin: null, stock: STOCK_SKINS };
  let refuse = "";
  const kernel = fakeKernel({ replies: { reflect: () => reply, update_agent: (_t, p) => (refuse === "" ? ((reply = { ...reply, skin: p.skin }), { ok: true }) : { error: refuse }) } });
  const vm = new SkinVM({ kernel, id: "skin", backdrop: "web" });
  await vm.read();
  const press = async () => {
    const why = await vm.turn();
    kernel.emit("skin", { type: "agent_updated", id: "skin" });
    await flush();
    return [why, vm.name.value];
  };
  assert.deepEqual(await press(), [null, "day"]);
  assert.deepEqual(await press(), [null, "night"]);
  assert.deepEqual(await press(), [null, "day"]);
  assert.deepEqual(kernel.sent("kernel", "update_agent").map((p) => [p.id, p.skin]), [["skin", "day"], ["skin", "night"], ["skin", "day"]]);
  refuse = "no line";
  assert.deepEqual(await press(), ["no line", "day"], "refused: said, and the skin stays");
});

test("the night skin reads well: every text of it on its page, its cells and its popups", () => {
  const night = compileSkin(stockSkin("night").tokens).skin.values;
  const light = (path) => {
    const c = night.get(path).components.map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  };
  const contrast = (a, b) => (Math.max(light(a), light(b)) + 0.05) / (Math.min(light(a), light(b)) + 0.05);
  const grounds = ["color.page.bg", "color.surface.cell", "color.surface.cell-lit", "color.surface.popup"];
  for (const [least, texts] of [
    [12, ["bright", "primary", "cool"].map((t) => `color.text.${t}`)],
    [7, ["color.text.muted", "color.text.subtle", "color.accent.text", "color.status.ok", "color.status.warn", "color.status.info"]],
    [4.5, ["color.text.faint", "color.text.dim", "color.accent.base", "color.status.error", ...["keyword", "string", "comment", "number", "type", "punct"].map((t) => `color.syntax.${t}`)]],
  ])
    for (const t of texts) for (const g of grounds) assert.ok(contrast(t, g) >= least, `${t} on ${g}: ${contrast(t, g).toFixed(1)}`);
});
